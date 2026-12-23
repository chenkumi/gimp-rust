//! Warp 工具提交時的重新取樣:GEGL `gegl:map-relative`(`operations/common/map-relative.c` 與 `map-common.h`)。
//!
//! 位移圖(`gimp_engine::warp::WarpMap`,圖層座標)每個像素給一個相對位移,輸出像素 `(x, y)` 取樣來源的
//! `(x + 0.5 + dx, y + 0.5 + dy)`(`scaling` = 1)。取樣器非 Nearest 時還給取樣器一個反 Jacobian:
//! `coeff00 = (右 − 左的 dx) / 2 + 1`、`coeff10 = (右 − 左的 dy) / 2`、`coeff01 = (下 − 上的 dx) / 2`、
//! `coeff11 = (下 − 上的 dy) / 2 + 1`(`scaling_2` = `scaling / 2`);位移為零且 Jacobian 是單位矩陣的像素原樣複製。
//! 取樣與縮小處理沿用 `transform.rs` 的 `render`(線性、三次的超取樣,NoHalo 與 LoHalo 的 EWA)。來源之外是透明
//! (`GEGL_ABYSS_NONE`,Warp 工具的預設)。
//!
//! 有選取時,結果與原圖層依選取值混合(`GimpDrawableFilter` 的遮罩,`gimp_drawable_filter_apply` 的 `mask` 路徑)。
//!
//! `abyss-policy`(None / Clamp / Loop)放在位移圖上。
//!
//! 未對齊:位移圖超出圖層的部分取最近的位移;通道當編輯目標時不會被變形(圖層遮罩在遮罩編輯中時會,但沒有即時預覽)。

use gimp_engine::warp::WarpMap;
use gimp_engine::{EngineError, Interpolation, Rect, Result, TileCoord};
use rayon::prelude::*;

use crate::apply::{intersect, union};
use crate::flip::paste;
use crate::linear::Light;
use crate::state::{Layer, TileData, STORE_TILE};
use crate::transform::{read_source, render};

/// 位移圖查詢:`(x, y)` → `[dx, dy]`(圖層像素)。預覽時換成縮小層級的版本。
pub(crate) trait Displacement: Sync {
    fn at(&self, x: i32, y: i32) -> [f32; 2];
    /// `r` 範圍內是否一定全零。
    fn zero_in(&self, r: Rect) -> bool;
    fn abyss(&self) -> gimp_engine::warp::Abyss;
}

impl Displacement for WarpMap {
    fn at(&self, x: i32, y: i32) -> [f32; 2] {
        self.get(x, y)
    }
    fn zero_in(&self, r: Rect) -> bool {
        self.is_zero_in(r)
    }
    fn abyss(&self) -> gimp_engine::warp::Abyss {
        self.abyss
    }
}

/// 一個輸出像素的位元組;`None` = 原樣複製(位移為零而且沒有縮放)。
fn warped_pixel(src: &crate::transform::Source, map: &dyn Displacement, x: i32, y: i32, interpolation: Interpolation, light: Light) -> Option<[u8; 16]> {
    let d = map.at(x, y);
    let (l, r, t, b) = (map.at(x - 1, y), map.at(x + 1, y), map.at(x, y - 1), map.at(x, y + 1));
    // `GeglBufferMatrix2`:coeff[0][0]、[0][1]、[1][0]、[1][1]。
    let c00 = ((r[0] - l[0]) as f64) * 0.5 + 1.0;
    let c10 = ((r[1] - l[1]) as f64) * 0.5;
    let c01 = ((b[0] - t[0]) as f64) * 0.5;
    let c11 = ((b[1] - t[1]) as f64) * 0.5 + 1.0;
    let identity = c00 == 1.0 && c10 == 0.0 && c01 == 0.0 && c11 == 1.0;
    if d == [0.0, 0.0] && (identity || interpolation == Interpolation::None) {
        return None;
    }
    let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
    let (sx, sy) = (cx + d[0] as f64, cy + d[1] as f64);
    // `render` 要的是「文件座標 → 來源座標」的仿射矩陣:取樣位置 = m · (cx, cy) + 平移。
    let m = [c00, c10, c01, c11, sx - c00 * cx - c01 * cy, sy - c10 * cx - c11 * cy];
    Some(render(src, &crate::transform::affine(&m), x, y, interpolation, light))
}

/// 縮小層級的位移:預覽用。`(x, y)` 是縮小後圖層的座標,對到原圖層座標 `(x · f + f / 2 + shift)`,位移也縮小 `f` 倍。
pub(crate) struct Scaled<'a> {
    pub map: &'a WarpMap,
    pub factor: i32,
    pub shift: (i32, i32),
}

impl Displacement for Scaled<'_> {
    fn at(&self, x: i32, y: i32) -> [f32; 2] {
        let f = self.factor;
        let d = self.map.get(x * f + f / 2 + self.shift.0, y * f + f / 2 + self.shift.1);
        [d[0] / f as f32, d[1] / f as f32]
    }
    fn zero_in(&self, r: Rect) -> bool {
        let f = self.factor;
        self.map.is_zero_in(Rect::new(r.x * f + self.shift.0 - f, r.y * f + self.shift.1 - f, r.w * f as u32 + 2 * f as u32, r.h * f as u32 + 2 * f as u32))
    }
    fn abyss(&self) -> gimp_engine::warp::Abyss {
        self.map.abyss
    }
}

/// 選取值(圖層座標)。
pub(crate) type MaskFn<'a> = &'a (dyn Fn(i32, i32) -> u8 + Sync);

/// 把位移圖套到圖層(`gegl:map-relative`),回傳改變的範圍(文件座標;沒有變就是空的)。
/// `clip`(圖層座標)限制要算的範圍(預覽用)。
pub(crate) fn warp_layer(layer: &mut Layer, map: &dyn Displacement, interpolation: Interpolation, light: Light, mask: Option<MaskFn>, clip: Option<Rect>) -> Result<Rect> {
    if layer.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    if !layer.visible {
        return Err(EngineError::NotAllowed("layer is not visible".into()));
    }
    let area = clip.map_or(layer.local_rect(), |c| intersect(c, layer.local_rect()));
    if area.is_empty() {
        return Ok(Rect::new(0, 0, 0, 0));
    }
    let (ox, oy) = (layer.offset.x, layer.offset.y);
    let whole = layer.local_rect();
    let bpp = layer.bpp;
    let t = STORE_TILE as i32;
    // 取樣範圍:位移是零的分塊(外擴一格給 Jacobian)不必算。
    let coords: Vec<TileCoord> = Layer::coords_in(area).filter(|&c| !map.zero_in(Layer::tile_rect(c).inflate(1))).collect();
    if coords.is_empty() {
        return Ok(Rect::new(0, 0, 0, 0));
    }
    // 取樣來源要整個圖層(位移可能把範圍外的像素帶進來)。
    let mut src = read_source(layer, whole, None, light);
    src.abyss = map.abyss();
    let existing = &layer.tiles;
    let done: Vec<(TileCoord, Option<TileData>, bool)> = coords
        .par_iter()
        .map(|&c| {
            let part = intersect(Layer::tile_rect(c), area);
            let old = existing.get(&c);
            let mut tile = old.map_or_else(|| vec![0u8; (t * t) as usize * bpp], |d| d.to_vec());
            let mut changed = false;
            for y in part.y..part.y + part.h as i32 {
                for x in part.x..part.x + part.w as i32 {
                    let Some(px) = warped_pixel(&src, map, x, y, interpolation, light) else { continue };
                    let at = ((y - c.ty * t) * t + x - c.tx * t) as usize * bpp;
                    let s = mask.map_or(255, |m| m(x, y));
                    if s == 0 {
                        continue;
                    }
                    if s == 255 {
                        tile[at..at + bpp].copy_from_slice(&px[..bpp]);
                    } else {
                        paste(&mut tile[at..at + bpp], &px[..bpp], s, s, light);
                    }
                    changed = true;
                }
            }
            let keep = tile.iter().any(|&b| b != 0).then(|| TileData::from(tile));
            (c, keep, changed)
        })
        .collect();
    let mut dirty: Option<Rect> = None;
    for (c, tile, changed) in done {
        if !changed {
            continue;
        }
        match tile {
            Some(tile) => {
                layer.tiles.insert(c, tile);
            }
            None => {
                layer.tiles.remove(&c);
            }
        }
        let r = intersect(Layer::tile_rect(c), area);
        dirty = union(dirty, Some(Rect::new(r.x + ox, r.y + oy, r.w, r.h)));
    }
    Ok(dirty.unwrap_or_else(|| Rect::new(0, 0, 0, 0)))
}
