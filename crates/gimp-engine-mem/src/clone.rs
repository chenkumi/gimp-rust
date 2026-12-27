//! 仿製與修復:筆劃的像素取自別處。
//!
//! 移植自 GIMP(GPL-3.0-or-later):
//! - `app/paint/gimpsourcecore.c`:`gimp_source_core_motion`(每個印章的來源偏移)、`gimp_source_core_real_get_source`
//!   (畫在自己身上時取下筆前的像素;超出來源的部分不畫)。
//! - `app/paint/gimpclone.c`:`gimp_clone_motion`(固定對齊用 incremental,其餘 constant)。
//! - `app/paint/gimpheal.c`:`gimp_heal_motion`、`gimp_heal`、`gimp_heal_laplace_loop`(Georgiev 的修復筆刷:
//!   解「目的地 − 來源」的 Laplace 方程,硬邊筆刷遮罩內是未知數,遮罩外是邊界條件,再加回來源)。
//!
//! 遮罩與通道當目標時取樣值轉成灰階(亮度);來源圖層就是目前圖層時,取的是正在編輯的遮罩 / 通道本身。
//!
//! 未對齊:不支援鏡射對稱;
//! 合併取樣的修復,目的地是「下筆前的合成影像,上面疊目前圖層」,不是即時重新合成。

use std::sync::Arc;

use gimp_engine::command::{CloneSource, SourceMap};
use gimp_engine::{Pattern, Point};
use gimp_engine::extension::PixelBuffer;

use crate::linear::{self, Light};
use crate::state::{Layer, STORE_TILE};

/// 下筆時取得的來源像素。
pub(crate) enum Pixels {
    /// 來源圖層下筆前的樣子(分塊以 `Arc` 共享)。
    Layer(Box<Layer>),
    /// 下筆前整張影像的合成(`sample_merged`):RGBA8 非預乘,sRGB 編碼值,原點是文件原點。
    Merged(PixelBuffer),
    /// 圖樣;`origin` 是目標圖層的位置(圖樣座標以圖層為準)。
    Pattern(Arc<Pattern>, Point),
    /// 另一張影像(`ExternalSource::Image`)。
    Image(Arc<PixelBuffer>, Point),
}

/// 一個印章的「目的地 → 來源」對應(文件座標):`src = sign × dst + offset`,兩軸各自。
#[derive(Clone, Copy)]
pub(crate) struct Map {
    pub sign: (i32, i32),
    pub offset: (i32, i32),
}

impl Map {
    pub fn at(self, x: i32, y: i32) -> (i32, i32) {
        (self.sign.0 * x + self.offset.0, self.sign.1 * y + self.offset.1)
    }
}

pub(crate) struct Sampler {
    pub pixels: Pixels,
    pub spec: CloneSource,
    /// 目的地是遮罩或通道的替身:取到的像素轉灰階。
    pub gray: bool,
}

impl Sampler {
    /// 對稱繪畫的複本(`gimp_source_core_motion`):每個複本取**原筆**印章蓋到的同一塊來源,依該軸鏡射
    /// (`gimp_mirror_get_operation`)。`dab` / `origin` 是複本與原筆的印章中心(文件座標),`flip` 是要鏡射的軸。
    pub fn map(&self, dab: (f32, f32), origin: (f32, f32), flip: (bool, bool)) -> Map {
        let (dx, dy) = self.delta(origin);
        let axis = |d: f32, o: f32, delta: i32, flip: bool| {
            let (d, o) = (d.floor() as i32, o.floor() as i32);
            if flip { (-1, o + delta + d) } else { (1, o + delta - d) }
        };
        let (x, y) = (axis(dab.0, origin.0, dx, flip.0), axis(dab.1, origin.1, dy, flip.1));
        Map { sign: (x.0, y.0), offset: (x.1, y.1) }
    }

    /// 原筆印章的「目的地 → 來源」偏移(文件座標)。
    fn delta(&self, dab: (f32, f32)) -> (i32, i32) {
        match self.spec.map {
            SourceMap::Offset(dx, dy) => (dx, dy),
            SourceMap::Fixed(x, y) => (x - dab.0.floor() as i32, y - dab.1.floor() as i32),
            SourceMap::Projective(_) => (0, 0),
        }
    }

    /// 目的地 `(x, y)`(文件座標)經 `map` 取到的來源像素。
    pub fn get_mapped(&self, map: Map, x: i32, y: i32, bpp: usize, light: Light) -> Option<[u8; 16]> {
        match self.spec.map {
            SourceMap::Projective(m) => self.projected(&m, x, y, bpp, light),
            _ => {
                let (x, y) = map.at(x, y);
                self.get(x, y, bpp, light)
            }
        }
    }

    /// 目的地像素中心經矩陣投到來源,四個鄰點做預乘的雙線性內插;四個都在來源外回傳 `None`。
    fn projected(&self, m: &[f64; 9], x: i32, y: i32, bpp: usize, light: Light) -> Option<[u8; 16]> {
        let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
        let w = m[6] * x + m[7] * y + m[8];
        if w.abs() < 1e-12 {
            return None;
        }
        let (u, v) = ((m[0] * x + m[1] * y + m[2]) / w - 0.5, (m[3] * x + m[4] * y + m[5]) / w - 0.5);
        let (left, top) = (u.floor(), v.floor());
        let (fx, fy) = ((u - left) as f32, (v - top) as f32);
        let (left, top) = (left as i32, top as i32);
        let mut sum = [0.0f32; 4];
        let mut any = false;
        for (dx, dy, k) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
            if k <= 0.0 {
                continue;
            }
            if let Some(px) = self.get(left + dx, top + dy, bpp, light) {
                let p = perceptual(&px[..bpp], false);
                for c in 0..3 {
                    sum[c] += p[c] * p[3] * k;
                }
                sum[3] += p[3] * k;
                any = true;
            }
        }
        if !any {
            return None;
        }
        let a = sum[3];
        let mut out = [0; 16];
        store(if a > 0.0 { [sum[0] / a, sum[1] / a, sum[2] / a, a] } else { [0.0; 4] }, false, &mut out[..bpp]);
        Some(out)
    }

    /// 文件座標 `(x, y)` 的來源像素,排成目標圖層的儲存格式(`bpp` 位元組,其餘為 0);超出來源回傳 `None`。
    pub fn get(&self, x: i32, y: i32, bpp: usize, light: Light) -> Option<[u8; 16]> {
        let mut out = self.fetch(x, y, bpp, light)?;
        // 替身一律是 8 位元(見 `layermask::stand_in`)。
        if self.gray && bpp == 4 {
            let c = |i: usize| out[i] as f32 / 255.0;
            let v = crate::layermask::gray_u8(gimp_engine::Rgba { r: c(0), g: c(1), b: c(2), a: 1.0 })[0];
            out[..3].fill(v);
        }
        Some(out)
    }

    fn fetch(&self, x: i32, y: i32, bpp: usize, light: Light) -> Option<[u8; 16]> {
        let mut out = [0; 16];
        match &self.pixels {
            Pixels::Layer(l) => {
                let (lx, ly) = (x - l.offset.x, y - l.offset.y);
                if lx < 0 || ly < 0 || lx >= l.size.w as i32 || ly >= l.size.h as i32 {
                    return None;
                }
                if l.bpp == bpp {
                    read(l, lx, ly, &mut out[..bpp]);
                } else {
                    // 來源與目的地的精度不同(例如 16 位元圖層仿製到遮罩的 8 位元替身)。
                    let mut native = [0; 16];
                    read(l, lx, ly, &mut native[..l.bpp]);
                    store(perceptual(&native[..l.bpp], l.raw), false, &mut out[..bpp]);
                }
            }
            Pixels::Merged(p) => from_buffer(p, x, y, bpp, light, &mut out)?,
            Pixels::Image(p, origin) => from_buffer(p, x - origin.x, y - origin.y, bpp, light, &mut out)?,
            Pixels::Pattern(p, origin) => {
                let (w, h) = (p.w as i32, p.h as i32);
                let (px, py) = ((x - origin.x + w / 2).rem_euclid(w), (y - origin.y + h / 2).rem_euclid(h));
                let i = (py * w + px) as usize * 4;
                from_rgba8(&p.rgba[i..i + 4], bpp, light, &mut out);
            }
        }
        Some(out)
    }
}

/// 緩衝區(RGBA8,原點在左上角)裡的一個像素;外面回傳 `None`。
fn from_buffer(p: &PixelBuffer, x: i32, y: i32, bpp: usize, light: Light, out: &mut [u8; 16]) -> Option<()> {
    if x < 0 || y < 0 || x >= p.size.w as i32 || y >= p.size.h as i32 {
        return None;
    }
    let i = y as usize * p.size.w as usize + x as usize;
    if p.format == gimp_engine::PixelFormat::RGBA_F32 {
        let v = std::array::from_fn(|c| f32::from_le_bytes(p.data[i * 16 + c * 4..i * 16 + c * 4 + 4].try_into().expect("four bytes")));
        store(v, false, &mut out[..bpp]);
        return Some(());
    }
    let i = i * 4;
    from_rgba8(&p.data[i..i + 4], bpp, light, out);
    Some(())
}

/// sRGB 編碼的 RGBA8 排成目標的儲存格式。
fn from_rgba8(px: &[u8], bpp: usize, light: Light, out: &mut [u8; 16]) {
    for c in 0..4 {
        let v = px[c];
        match bpp {
            4 => out[c] = if c < 3 { linear::stored8(light, v) } else { v },
            8 => out[c * 2..c * 2 + 2].copy_from_slice(&if c < 3 { linear::stored16(light, v) } else { v as u16 * 257 }.to_le_bytes()),
            _ => out[c * 4..c * 4 + 4].copy_from_slice(&if c < 3 { crate::fcomp::decode(v as f32 / 255.0) } else { v as f32 / 255.0 }.to_le_bytes()),
        }
    }
}

/// 圖層座標的一個像素;沒有配置的分塊 = 透明。
pub(crate) fn read(l: &Layer, x: i32, y: i32, out: &mut [u8]) {
    let t = STORE_TILE as i32;
    let coord = gimp_engine::TileCoord { tx: x.div_euclid(t), ty: y.div_euclid(t) };
    if let Some(tile) = l.tiles.get(&coord) {
        let k = (y.rem_euclid(t) * t + x.rem_euclid(t)) as usize * out.len();
        out.copy_from_slice(&tile[k..k + out.len()]);
    }
}

/// 儲存格式的像素 → 感知空間的非預乘 RGBA(GIMP 的 `R'G'B'A float`)。
pub(crate) fn perceptual(px: &[u8], raw: bool) -> [f32; 4] {
    std::array::from_fn(|c| {
        let v = match px.len() {
            4 => px[c] as f32 / 255.0,
            8 => u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]) as f32 / 65535.0,
            _ => f32::from_le_bytes([px[c * 4], px[c * 4 + 1], px[c * 4 + 2], px[c * 4 + 3]]),
        };
        // 浮點圖層永遠存線性值。
        if c < 3 && (raw || px.len() == 16) { crate::fcomp::encode_ext(v) } else { v }
    })
}

pub(crate) fn store(p: [f32; 4], raw: bool, out: &mut [u8]) {
    for c in 0..4 {
        let v = if c < 3 && (raw || out.len() == 16) { crate::fcomp::decode_ext(p[c]) } else { p[c] };
        match out.len() {
            4 => out[c] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            8 => out[c * 2..c * 2 + 2].copy_from_slice(&((v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_le_bytes()),
            _ => out[c * 4..c * 4 + 4].copy_from_slice(&if c == 3 { v.clamp(0.0, 1.0) } else { v }.to_le_bytes()),
        }
    }
}

/// `gimp_heal_laplace_loop`:紅黑排序的 Gauss-Seidel 超鬆弛,原地解出 `mask` 內的值;`mask` 外的值是邊界條件。
fn laplace(pixels: &mut [[f32; 4]], w: usize, h: usize, mask: &[bool]) {
    // 8 位元下總偏差 0.1 LSB。
    const EPSILON: f32 = 0.1 / 255.0;
    const MAX_ITER: usize = 500;
    let zero = w * h;
    let mut cells: Vec<(f32, [usize; 5])> = Vec::new();
    for parity in 0..2 {
        for i in 0..h {
            for j in (((i & 1) ^ parity)..w).step_by(2) {
                if !mask[j + i * w] {
                    continue;
                }
                let at = |outside: bool, i: usize, j: usize| if outside { zero } else { i * w + j };
                let edges = (i == 0) as u8 + (j == 0) as u8 + (i == h - 1) as u8 + (j == w - 1) as u8;
                cells.push((
                    4.0 - edges as f32,
                    [i * w + j, at(j == w - 1, i, j + 1), at(i == h - 1, i + 1, j), at(j == 0, i, j.wrapping_sub(1)), at(i == 0, i.wrapping_sub(1), j)],
                ));
            }
        }
    }
    let omega = (2.0 - 1.0 / (0.1575 * (cells.len() as f32).sqrt() + 0.8)) * 0.25;
    for c in &mut cells {
        c.0 *= omega;
    }
    for _ in 0..MAX_ITER {
        let mut err = 0.0;
        for &(diag, [j0, j1, j2, j3, j4]) in &cells {
            for k in 0..4 {
                let diff = diag * pixels[j0][k] - omega * (pixels[j1][k] + pixels[j2][k] + pixels[j3][k] + pixels[j4][k]);
                pixels[j0][k] -= diff;
                err += diff * diff;
            }
        }
        if err < EPSILON * EPSILON * omega * omega {
            break;
        }
    }
}

/// 一個修復印章。`area` 是軟邊遮罩矩形與圖層的交集(圖層座標);`hard(x, y)` 是硬邊遮罩是否涵蓋,
/// `soft(x, y)` 是貼回時的覆蓋率(都已含不透明度與選取)。來源沒有涵蓋整個 `area` 時什麼都不做(`gimp_heal_motion`)。
pub(crate) fn heal_dab(
    layer: &mut Layer,
    sampler: &Sampler,
    area: gimp_engine::Rect,
    map: Map,
    hard: impl Fn(i32, i32) -> bool,
    soft: impl Fn(i32, i32) -> f32,
    light: Light,
    // 合併取樣時 `area` 目前的合成(線性光,列優先):修復以它為目的地。
    merged: Option<&[[f32; 4]]>,
) -> bool {
    let (w, h, bpp, raw, off) = (area.w as usize, area.h as usize, layer.bpp, layer.raw, layer.offset);
    let mut src = Vec::with_capacity(w * h);
    let mut dest = Vec::with_capacity(w * h);
    for y in area.y..area.y + h as i32 {
        for x in area.x..area.x + w as i32 {
            let Some(s) = sampler.get_mapped(map, x + off.x, y + off.y, bpp, light) else { return false };
            src.push(perceptual(&s[..bpp], raw));
            let mut here = [0; 16];
            read(layer, x, y, &mut here[..bpp]);
            let mut d = perceptual(&here[..bpp], raw);
            if let Some(m) = merged {
                let p = m[((y - area.y) * w as i32 + (x - area.x)) as usize];
                d = [crate::fcomp::encode(p[0]), crate::fcomp::encode(p[1]), crate::fcomp::encode(p[2]), p[3]];
            }
            dest.push(d);
        }
    }
    let mut diff: Vec<[f32; 4]> = dest.iter().zip(&src).map(|(d, s)| std::array::from_fn(|c| d[c] - s[c])).collect();
    diff.push([0.0; 4]);
    let mask: Vec<bool> = (0..w * h).map(|i| hard(area.x + (i % w) as i32, area.y + (i / w) as i32)).collect();
    laplace(&mut diff, w, h, &mask);
    for coord in Layer::coords_in(area) {
        let tr = Layer::tile_rect(coord);
        let tile = layer.tile_for_write(coord);
        for y in tr.y.max(area.y)..(tr.y + tr.h as i32).min(area.y + h as i32) {
            for x in tr.x.max(area.x)..(tr.x + tr.w as i32).min(area.x + w as i32) {
                let k = soft(x, y);
                if k <= 0.0 {
                    continue;
                }
                let i = (y - area.y) as usize * w + (x - area.x) as usize;
                let at = ((y - tr.y) * STORE_TILE as i32 + (x - tr.x)) as usize * bpp;
                let healed: [f32; 4] = std::array::from_fn(|c| diff[i][c] + src[i][c]);
                // 取代模式(`GIMP_LAYER_MODE_REPLACE`)在線性光內插,顏色預乘。
                let old = perceptual(&tile[at..at + bpp], raw);
                let (oa, ha) = (old[3], healed[3].clamp(0.0, 1.0));
                let a = oa + (ha - oa) * k;
                let mut out = [0.0, 0.0, 0.0, a];
                for c in 0..3 {
                    let (o, n) = (crate::fcomp::decode_ext(old[c]) * oa, crate::fcomp::decode_ext(healed[c]) * ha);
                    out[c] = crate::fcomp::encode_ext(if a > 0.0 { (o + (n - o) * k) / a } else { 0.0 });
                }
                store(out, raw, &mut tile[at..at + bpp]);
            }
        }
    }
    true
}
