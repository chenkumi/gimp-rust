//! 低解析度即時預覽:移動圖層的拖曳,以及尚未套用的變形(旋轉、縮放)。
//!
//! 一般路徑是「第 0 層合成 → 逐層縮小」:移動一個大圖層時整張圖失效,8000×6000 每幀約 150 ms。這裡改成先把各圖層
//! 縮到要求的顯示層級(每次交易每層級一次),再直接在該層級合成,工作量約為原本的 4^level 分之一。
//!
//! 這是**近似值**,只用於交易中的預覽:先縮小再合成在邊緣與半透明處和提交後略有差異,位移四捨五入到該層級的像素
//! (誤差不超過半個顯示像素)。不寫入正式的分塊快取。GIMP 沒有這條路徑:它每次移動都以原解析度重算,再分塊在閒置時
//! 逐步更新畫面(`app/core/gimpprojection.c`)。

use std::collections::HashMap;
use std::sync::Arc;


use gimp_engine::render::{DisplayTileKey, RenderBatch, RenderRequest, RenderedTile, TilePixels, TileVersion};
use gimp_engine::{DisplayFormat, Interpolation, LayerId, Point, Rect, Revision, Size, TileCoord};
use rayon::prelude::*;

use crate::linear::Light;
use crate::apply::intersect;
use crate::composite::{compose_tile, level_dim, next_version, pool, CachedTile, DISPLAY_TILE};
use crate::linear;
use crate::state::{Layer, State, TileData, STORE_TILE};
use crate::transform::{transform_layer, Mask, Matrix};

/// 超過這個層級就不走快速路徑(一個縮小後的像素要能完整落在一個儲存分塊內)。
const MAX_LEVEL: u8 = 6;

/// 交易中的低解析度預覽狀態。
#[derive(Default)]
pub struct MovePreview {
    /// A disposable filter draft samples one pixel per block instead of averaging the whole source.
    sample: bool,
    /// (圖層, 層級) → 縮小後的分塊。只要圖層像素沒變就可重用。
    layers: HashMap<(LayerId, u8), Arc<HashMap<TileCoord, TileData>>>,
    /// 目前位置下合成好的顯示分塊;位置一變就清掉。
    tiles: HashMap<DisplayTileKey, CachedTile>,
    /// 尚未套用的變形(只用於變形預覽);有值時第 0 層也走這條路徑。
    transform: Option<(LayerId, Matrix, Interpolation)>,
    /// 尚未提交的 Warp(位移圖);與 `transform` 一樣讓第 0 層也走這條路徑。
    warp: Option<(LayerId, Arc<gimp_engine::warp::WarpMap>, Interpolation)>,
    /// 不合成的變形預覽:`Some(不透明度)` = 畫在整張影像上面。
    on_top: Option<f32>,
    /// 目前 `tiles` 涵蓋的請求範圍:變形只算看得到的部分,範圍變了要重算。
    viewed: Option<(Rect, Rect, u8)>,
}

/// `pending` 和 `committed` 是否只差在圖層位移(且確實有移動)。
pub fn only_offsets_differ(committed: &State, pending: &State) -> bool {
    committed.size == pending.size
        && committed.blend_space == pending.blend_space
        && committed.layers.len() == pending.layers.len()
        && committed.layers.iter().zip(&pending.layers).all(|(a, b)| {
            a.id == b.id
                && a.visible == b.visible
                && a.opacity == b.opacity
                && a.blend == b.blend
                && a.size == b.size
                && a.tiles.len() == b.tiles.len()
                && a.tiles.iter().all(|(k, t)| b.tiles.get(k).is_some_and(|u| Arc::ptr_eq(t, u)))
        })
        && committed.layers.iter().zip(&pending.layers).any(|(a, b)| a.offset != b.offset)
}

impl MovePreview {
    pub fn supports(level: u8) -> bool {
        (1..=MAX_LEVEL).contains(&level)
    }

    /// 設定要預覽的變形(文件座標,正向矩陣)。
    pub fn set_transform(&mut self, transform: (LayerId, Matrix, Interpolation)) {
        if self.transform != Some(transform) {
            self.transform = Some(transform);
            self.tiles.clear();
        }
    }

    /// 預覽的畫法(`Engine::set_preview_style`)。
    pub fn set_style(&mut self, on_top: Option<f32>) {
        if self.on_top != on_top {
            self.on_top = on_top;
            self.tiles.clear();
        }
    }

    /// 尚未套用的變形(圖層、矩陣)。
    pub fn transform(&self) -> Option<(LayerId, Matrix)> {
        self.transform.map(|(layer, m, _)| (layer, m))
    }

    /// 設定要預覽的位移圖;`None` 取消。回傳是否有變。
    pub fn set_warp(&mut self, warp: Option<(LayerId, Arc<gimp_engine::warp::WarpMap>, Interpolation)>) -> bool {
        if self.warp == warp {
            return false;
        }
        self.warp = warp;
        self.tiles.clear();
        true
    }

    /// 沒有任何預覽內容了(可以丟掉整個預覽狀態)。
    pub fn is_idle(&self) -> bool {
        self.transform.is_none() && self.warp.is_none()
    }

    /// 位置改變了:合成好的分塊作廢,縮小過的圖層保留。
    pub fn moved(&mut self) {
        self.tiles.clear();
    }

    /// `bounds`(View > Show All):以這個範圍(文件座標)當畫布,`req.region` 與分塊座標相對於它的左上角。
    pub fn render(&mut self, st: &State, revision: Revision, req: &RenderRequest, known: &[TileVersion], bounds: Option<Rect>) -> RenderBatch {
        let projected = st.projected();
        let st = &*projected;
        let level = req.level;
        let mut batch = RenderBatch { revision, format: DisplayFormat::Bgra8, tiles: vec![], unchanged: vec![], pending: true };
        let canvas = bounds.unwrap_or(Rect::new(0, 0, st.size.w, st.size.h));
        let r = intersect(req.region, Rect::new(0, 0, canvas.w, canvas.h));
        if r.is_empty() {
            return batch;
        }
        if (self.transform.is_some() || self.warp.is_some()) && self.viewed != Some((canvas, r, level)) {
            self.viewed = Some((canvas, r, level));
            self.tiles.clear();
        }
        // 先用縮小後的大小算出要哪些分塊;全部已在快取就不必重建影子狀態與重算變形(同一視口重複拉取時很常見)。
        let (shadow_w, shadow_h) = (level_dim(canvas.w, level), level_dim(canvas.h, level));
        let (tx0, ty0) = (((r.x as u32) >> level) / DISPLAY_TILE, ((r.y as u32) >> level) / DISPLAY_TILE);
        let tx1 = (level_dim(r.x as u32 + r.w, level).min(shadow_w) - 1) / DISPLAY_TILE;
        let ty1 = (level_dim(r.y as u32 + r.h, level).min(shadow_h) - 1) / DISPLAY_TILE;
        let wanted: Vec<DisplayTileKey> =
            (ty0..=ty1).flat_map(|ty| (tx0..=tx1).map(move |tx| DisplayTileKey { level, tx, ty })).collect();

        let missing: Vec<DisplayTileKey> = wanted.iter().copied().filter(|k| !self.tiles.contains_key(k)).collect();
        if !missing.is_empty() {
            let mut shadow = self.shadow(st, level);
            // 變形與位移都在文件座標算,最後才把各圖層移到畫布原點。
            let factor = 1i32 << level;
            let origin = Point { x: (canvas.x + factor / 2).div_euclid(factor), y: (canvas.y + factor / 2).div_euclid(factor) };
            let region = Rect::new(r.x + canvas.x, r.y + canvas.y, r.w, r.h);
            if let Some((layer, m, interpolation)) = self.transform {
                let keep = Rect::new(origin.x, origin.y, shadow_w, shadow_h);
                apply_transform(st, &mut shadow, layer, m, interpolation, level, region, keep, self.on_top);
            }
            if let Some((layer, map, interpolation)) = &self.warp {
                apply_warp(st, &mut shadow, *layer, map, *interpolation, level, region);
            }
            if bounds.is_some() {
                for l in &mut shadow.layers {
                    l.offset = Point { x: l.offset.x - origin.x, y: l.offset.y - origin.y };
                }
                shadow.size = Size { w: shadow_w, h: shadow_h };
                shadow.channels.clear();
            }
            let done: Vec<(DisplayTileKey, CachedTile)> = pool().install(|| {
                missing
                    .par_iter()
                    .map(|&key| {
                        let mut c = compose_tile(&shadow, key.tx, key.ty, false, None, None);
                        crate::channel::overlay_tile(&shadow, key.tx, key.ty, &mut c);
                        (key, CachedTile { version: next_version(), width: c.w, height: c.h, data: c.bgra, used: 0 })
                    })
                    .collect()
            });
            self.tiles.extend(done);
        }

        let known: HashMap<DisplayTileKey, u64> = known.iter().map(|k| (k.key, k.version)).collect();
        for key in wanted {
            let t = &self.tiles[&key];
            if known.get(&key) == Some(&t.version) {
                batch.unchanged.push(key);
            } else {
                batch.tiles.push(RenderedTile {
                    key,
                    tile_size: DISPLAY_TILE,
                    width: t.width,
                    height: t.height,
                    version: t.version,
                    pixels: TilePixels::Cpu(t.data.clone()),
                });
            }
        }
        batch
    }

    /// 把整份狀態縮到 `level`,讓一般的分塊合成可以直接用。
    fn shadow(&mut self, st: &State, level: u8) -> State {
        let factor = 1u32 << level;
        let light = st.light();
        let layers = st
            .layers
            .iter()
            .map(|l| {
                let tiles = self
                    .layers
                    .entry((l.id, level))
                    .or_insert_with(|| {
                        Arc::new(match factor {
                            _ if !l.visible => HashMap::new(),
                            1 => l.tiles.clone(),
                            _ => shrink(l, factor, light, self.sample),
                        })
                    })
                    .clone();
                let round = |v: i32| (v + factor as i32 / 2).div_euclid(factor as i32);
                Layer {
                    tiles: (*tiles).clone(),
                    size: Size { w: level_dim(l.size.w, level), h: level_dim(l.size.h, level) },
                    offset: Point { x: round(l.offset.x), y: round(l.offset.y) },
                    ..l.clone()
                }
            })
            .collect();
        State {
            size: Size { w: level_dim(st.size.w, level), h: level_dim(st.size.h, level) },
            layers,
            selection: None,
            // 縮小後的座標與通道遮罩對不上:縮小的預覽不疊通道。
            channels: if level == 0 { st.channels.clone() } else { Vec::new() },
            ..st.clone()
        }
    }
}

/// 把縮小後狀態裡的一個圖層換成變形後的樣子,只算 `region`(文件座標)涵蓋的部分。
fn apply_transform(
    full: &State,
    shadow: &mut State,
    layer: LayerId,
    m: Matrix,
    interpolation: Interpolation,
    level: u8,
    region: Rect,
    keep: Rect,
    on_top: Option<f32>,
) {
    let f = (1u32 << level) as f64;
    let factor = 1i32 << level;
    let light = full.light();
    let clip = Rect::new(region.x.div_euclid(factor), region.y.div_euclid(factor), level_dim(region.w, level) + 1, level_dim(region.h, level) + 1);
    let clip = intersect(clip, keep);
    let Some(at) = shadow.layers.iter().position(|l| l.id == layer) else { return };
    let l = &mut shadow.layers[at];
    // 縮小層級的座標 = 文件座標 / f,所以線性部分不變、平移除以 f。
    let m = [m[0], m[1], m[2], m[3], m[4] / f, m[5] / f, m[6] * f, m[7] * f, m[8]];
    let selection = full.selection.as_deref();
    let row = |x: i32, y: i32, out: &mut [u8]| {
        let Some(s) = selection else { return };
        let half = factor / 2;
        out.iter_mut().enumerate().for_each(|(i, v)| *v = s.get((x + i as i32) * factor + half, y * factor + half));
    };
    let mask = selection.map(|s| {
        let b = s.bounds();
        let (x0, y0) = (b.x.div_euclid(factor), b.y.div_euclid(factor));
        let w = (b.x + b.w as i32 + factor - 1).div_euclid(factor) - x0;
        let h = (b.y + b.h as i32 + factor - 1).div_euclid(factor) - y0;
        Mask { bounds: Rect::new(x0, y0, w as u32, h as u32), row: &row }
    });
    // 失敗(鎖定、退化…)就照原樣顯示;套用時引擎會回報原因。
    // 有選取時,變形後的像素在另一個浮動圖層裡,疊在原圖層正上方(與提交時先浮動再變形相同)。
    let Ok((_, floated)) = transform_layer(l, mask, &m, interpolation, light, Some(clip), Default::default()) else { return };
    if let Some(floated) = floated {
        shadow.layers.insert(at, floated);
    }
    // 不合成的預覽:變形後的像素畫在整張影像上面。
    if let Some(opacity) = on_top {
        let mut top = shadow.layers.remove(at);
        (top.blend, top.opacity, top.parent) = (gimp_engine::BlendMode::Normal, opacity, None);
        shadow.layers.insert(0, top);
    }
}

/// 把縮小後狀態裡的一個圖層換成位移後的樣子,只算 `region`(文件座標)涵蓋的部分。縮小層級的位移是原位移除以
/// `2^level`,查詢位置取該縮小像素的中心,所以是近似值;第 0 層與提交的結果相同。
fn apply_warp(full: &State, shadow: &mut State, layer: LayerId, map: &gimp_engine::warp::WarpMap, interpolation: Interpolation, level: u8, region: Rect) {
    let factor = 1i32 << level;
    let light = full.light();
    let Some(original) = full.layers.iter().find(|l| l.id == layer) else { return };
    let Some(l) = shadow.layers.iter_mut().find(|l| l.id == layer) else { return };
    let (shadow_off, orig_off) = (l.offset, original.offset);
    // 縮小圖層的本地座標對到原圖層本地座標:`x' · f + f / 2 + shift`。
    let shift = (shadow_off.x * factor - orig_off.x, shadow_off.y * factor - orig_off.y);
    let clip = Rect::new(region.x.div_euclid(factor) - shadow_off.x, region.y.div_euclid(factor) - shadow_off.y, level_dim(region.w, level) + 2, level_dim(region.h, level) + 2);
    let selection = full.selection.as_deref();
    let half = factor / 2;
    let mask = selection.map(|s| move |x: i32, y: i32| s.get((x + shadow_off.x) * factor + half, (y + shadow_off.y) * factor + half));
    let scaled = crate::warp::Scaled { map, factor, shift };
    // 失敗(鎖定、不可見…)就照原樣顯示;提交時引擎會回報原因。
    let _ = crate::warp::warp_layer(l, &scaled, interpolation, light, mask.as_ref().map(|m| m as crate::warp::MaskFn), Some(clip));
}

/// 圖層的分塊以 `factor`×`factor` 平均縮小(非預乘 RGBA8;顏色依 alpha 加權,線性光文件在線性值上平均)。
fn shrink(layer: &Layer, factor: u32, light: Light, sample: bool) -> HashMap<TileCoord, TileData> {
    let f = factor as i32;
    let mut targets: Vec<TileCoord> = layer.tiles.keys().map(|c| TileCoord { tx: c.tx.div_euclid(f), ty: c.ty.div_euclid(f) }).collect();
    targets.sort_by_key(|c| (c.ty, c.tx));
    targets.dedup();
    let (size, factor) = (STORE_TILE as usize, factor as usize);
    let part = size / factor;
    pool().install(|| {
        targets
            .par_iter()
            .map(|&target| {
                let mut out = vec![0u8; size * size * 4];
                for sy in 0..factor {
                    for sx in 0..factor {
                        let source = TileCoord { tx: target.tx * f + sx as i32, ty: target.ty * f + sy as i32 };
                        let Some(src) = layer.tiles.get(&source) else { continue };
                        for y in 0..part {
                            for x in 0..part {
                                if sample {
                                    let at = ((sy * part + y) * size + sx * part + x) * 4;
                                    let start = (y * factor * size + x * factor) * 4;
                                    out[at..at + 4].copy_from_slice(&src[start..start + 4]);
                                    continue;
                                }
                                let block = (0..factor).flat_map(|j| {
                                    let row = ((y * factor + j) * size + x * factor) * 4;
                                    src[row..row + factor * 4].chunks_exact(4)
                                });
                                let at = ((sy * part + y) * size + sx * part + x) * 4;
                                linear::average_straight(&mut out[at..at + 4], block, factor * factor, light);
                            }
                        }
                    }
                }
                (target, TileData::from(out))
            })
            .collect()
    })
}

/// Best-effort reduced copy for a live filter. Never used by save, commit, or exact rendering.
pub(crate) fn filter_draft(st: &State, cmd: &gimp_engine::Command, env: &crate::apply::Env<'_>, revision: Revision) -> Option<RenderBatch> {
    use crate::apply::{apply, Work};
    use gimp_engine::{Command, Value};

    let (layer, filter) = match cmd {
        Command::ApplyFilter { layer, filter, region: None, .. } | Command::AddEffect { layer, filter, at: None, .. } => (*layer, filter),
        _ => return None,
    };
    // 混合選項不走縮小的草稿(草稿只算濾鏡本身)。
    if filter.args.iter().any(|(k, _)| matches!(k.as_str(), "filter-opacity" | "filter-mode" | "filter-clip")) {
        return None;
    }
    if !st.layer(layer)?.visible || (env.is_cancelled)() {
        return None;
    }
    let level = draft_level(st)?;
    let scale = (1u32 << level) as f64;
    let mut filter = filter.clone();
    match filter.name.as_str() {
        "gimp:brightness-contrast" => {}
        "gimp:gaussian-blur" | "gimp:gaussian-blur-fir" => {
            for (name, value) in &mut filter.args {
                if matches!(name.as_str(), "radius" | "std-dev-x" | "std-dev-y") {
                    let Value::Float(v) = value else { return None };
                    *v /= scale;
                }
            }
        }
        _ => return None,
    }
    let shadow = MovePreview { sample: true, ..Default::default() }.shadow(st, level);
    let doc = env.doc;
    let mut work = Work::new(shadow, Arc::new(std::sync::atomic::AtomicU64::new(1)));
    let cmd = Command::ApplyFilter { doc, layer, filter, region: None };
    let quiet = crate::apply::Env { progress: &|_, _| {}, ..*env };
    apply(&mut work, cmd, &quiet).ok()?;
    render_draft(&work.state, doc, level, revision)
}

fn draft_level(st: &State) -> Option<u8> {
    let area = u64::from(st.size.w) * u64::from(st.size.h);
    if area < 4_000_000 || st.format != gimp_engine::PixelFormat::RGBA8 || st.selection.is_some()
        || !st.channels.is_empty() || st.quick_mask || st.colormap.is_some() || st.layers.len() > 16
        || st.layers.iter().any(|l| l.kind != gimp_engine::LayerKind::Raster || l.mask.is_some() || !l.effects.is_empty()
            || l.size != st.size || l.offset.x != 0 || l.offset.y != 0 || l.floating_of.is_some())
    {
        return None;
    }
    // Bound work across all layers. Only the first frame uses this resolution.
    (2..=MAX_LEVEL).find(|&l| (area >> (2 * l)) * st.layers.len() as u64 <= 2_000_000)
}

pub(crate) fn canvas_draft(st: &State, request: &RenderRequest, revision: Revision) -> Option<RenderBatch> {
    if u64::from(request.region.w) * u64::from(request.region.h) < 4_000_000 {
        return None;
    }
    let level = draft_level(st)?;
    if level <= request.level {
        return None;
    }
    let shadow = MovePreview { sample: true, ..Default::default() }.shadow(st, level);
    render_draft(&shadow, request.doc, level, revision)
}

fn render_draft(st: &State, doc: gimp_engine::DocId, level: u8, revision: Revision) -> Option<RenderBatch> {
    let request = RenderRequest {
        doc, level: 0, region: Rect::new(0, 0, st.size.w, st.size.h),
        output: gimp_engine::ColorSpace::SRGB, format: DisplayFormat::Bgra8, prefer_gpu: false, include_pending: false,
    };
    let mut batch = crate::composite::CompositeCache::default().render(st, revision, &request, &[]).ok()?;
    for tile in &mut batch.tiles {
        tile.key.level = level;
    }
    batch.pending = true;
    Some(batch)
}
