//! 塗抹、模糊 / 銳利化、加深 / 加亮:印章的顏色由畫面本身算出來。
//!
//! 移植自 GIMP(GPL-3.0-or-later):
//! - `app/paint/gimpsmudge.c`(`gimp_smudge_start`、`gimp_smudge_motion`)與 `app/gegl/gimp-gegl-loops.cc` 的
//!   `gimp_gegl_smudge_with_paint`:筆刷帶著一塊累積緩衝,每個印章先混入畫面像素再貼回。
//! - `app/paint/gimpconvolve.c`(`gimp_convolve_calculate_matrix`、`gimp_convolve_motion`)與 `gimp_gegl_convolve`:
//!   線性光下的 3 × 3 卷積,依 Alpha 加權,邊界取最近的像素。
//! - `app/paint/gimpdodgeburn.c` 與 `gimp_gegl_dodgeburn`:感知空間(`R'G'B'`)的三條公式;constant 模式從下筆前的
//!   像素算,incremental 從目前的像素算。
//!
//! 貼回都是 `gimp_brush_core_replace_canvas`(取代模式,在線性光內插,顏色預乘)。
//!
//! 鏡射對稱與筆刷動態走與畫筆相同的印章迴圈(`apply.rs`)。
//!
//! 未對齊:遮罩與通道不能當目標。

use std::collections::HashMap;

use gimp_engine::command::{DodgeBurnRange, RetouchEffect};
use gimp_engine::{Rect, TileCoord};

use crate::apply::StrokeTile;
use crate::clone::{perceptual, read, store};
use crate::state::{Layer, STORE_TILE};

type Px = [f32; 4];

/// 一筆的狀態。
pub(crate) struct Retouch {
    pub effect: RetouchEffect,
    /// 動態的速率倍數(模糊 / 銳利化 / 塗抹)。
    pub rate_scale: f32,
    /// 塗抹的累積緩衝(邊長, 像素),第一個印章時建立;鏡射對稱的每個複本一份(`gimpsmudge.c` 每個筆劃各有緩衝)。
    accum: [Option<(usize, Vec<Px>)>; 4],
}

impl Retouch {
    pub fn new(effect: RetouchEffect) -> Self {
        Self { effect, rate_scale: 1.0, accum: Default::default() }
    }
}

fn to_linear(p: Px) -> Px {
    [crate::fcomp::decode_ext(p[0]), crate::fcomp::decode_ext(p[1]), crate::fcomp::decode_ext(p[2]), p[3]]
}

fn to_perceptual(p: Px) -> Px {
    [crate::fcomp::encode_ext(p[0]), crate::fcomp::encode_ext(p[1]), crate::fcomp::encode_ext(p[2]), p[3]]
}

/// 圖層座標的像素,線性光、非預乘。
fn linear_at(layer: &Layer, x: i32, y: i32) -> Px {
    let mut raw = [0; 16];
    read(layer, x, y, &mut raw[..layer.bpp]);
    to_linear(perceptual(&raw[..layer.bpp], layer.raw))
}

fn region(layer: &Layer, area: Rect) -> Vec<Px> {
    let mut out = Vec::with_capacity(area.w as usize * area.h as usize);
    for y in area.y..area.y + area.h as i32 {
        for x in area.x..area.x + area.w as i32 {
            out.push(linear_at(layer, x, y));
        }
    }
    out
}

/// `gimp_gegl_smudge_with_paint_blend`:依 Alpha 加權混合兩個像素;`keep_alpha` = 不讓 `b` 的 Alpha 變小。
fn blend(a: Px, ra: f32, b: Px, rb: f32, keep_alpha: bool) -> Px {
    let (wa, wb) = (ra * a[3], rb * b[3]);
    let sum = wa + wb;
    if sum == 0.0 {
        return [0.0; 4];
    }
    let c = |i: usize| (a[i] * wa + b[i] * wb) / sum;
    [c(0), c(1), c(2), if keep_alpha { sum.max(b[3]) } else { sum }]
}

/// `gimp_convolve_calculate_matrix`:周圍八格為 1,回傳中心權重。`rate` 是 0..100。
fn center_weight(sharpen: bool, rate: f32) -> f32 {
    let p = (rate / 100.0).clamp(0.0, 1.0);
    let (min, max) = if sharpen { (-512.0, -64.0) } else { (64.0, 0.25) };
    min + p * (max - min)
}

/// `gimp_gegl_convolve` 的 Alpha 加權分支;`src` 是 `w × h` 的線性像素,邊界取最近的像素。
fn convolve(src: &[Px], w: usize, h: usize, center: f32) -> Vec<Px> {
    let divisor = center + 8.0;
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let (mut total, mut weighted) = ([0.0f32; 4], 0.0);
            for j in -1..=1 {
                for i in -1..=1 {
                    let s = src[(y + j).clamp(0, h as i32 - 1) as usize * w + (x + i).clamp(0, w as i32 - 1) as usize];
                    if s[3] != 0.0 {
                        let m = if i == 0 && j == 0 { center } else { 1.0 } * s[3];
                        weighted += m;
                        for c in 0..3 {
                            total[c] += m * s[c];
                        }
                        total[3] += m;
                    }
                }
            }
            let weighted = if weighted == 0.0 { divisor } else { weighted };
            out.push(std::array::from_fn(|c| (total[c] / if c < 3 { weighted } else { divisor }).clamp(0.0, 1.0)));
        }
    }
    out
}

/// `gimp_gegl_dodgeburn`:一個色彩通道(感知空間)。`exposure` 是 -1..1,burn 為負。
fn dodge_burn(v: f32, range: DodgeBurnRange, exposure: f32) -> f32 {
    const THIRD: f32 = 0.333333;
    match range {
        DodgeBurnRange::Highlights => v * (1.0 + exposure * THIRD),
        DodgeBurnRange::Midtones => {
            let factor = if exposure < 0.0 { 1.0 - exposure * THIRD } else { 1.0 / (1.0 + exposure) };
            v.abs().powf(factor).copysign(v)
        }
        DodgeBurnRange::Shadows if exposure >= 0.0 => {
            let f = THIRD * exposure;
            f + v - f * v
        }
        DodgeBurnRange::Shadows => {
            let f = -THIRD * exposure;
            if v < f { 0.0 } else { (v - f) / (1.0 - f) }
        }
    }
}

/// 一個印章。`area` 是筆刷遮罩矩形與圖層的交集;`center` 是指標位置(圖層座標);`cover(x, y)` 是遮罩 × 選取的覆蓋率,
/// `opacity` 是整筆的不透明度;`color(x, y)` 是塗抹的 flow 混入的顏色(感知空間)。
#[allow(clippy::too_many_arguments)]
pub(crate) fn dab(
    layer: &mut Layer,
    state: &mut Retouch,
    slot: usize,
    area: Rect,
    center: (f32, f32),
    brush_size: f32,
    color: impl Fn(i32, i32) -> Px,
    // 塗抹的合併取樣:`area` 內合成影像的像素(線性、非預乘);`None` = 只看目前圖層。
    merged: Option<&[Px]>,
    opacity: f32,
    cover: impl Fn(i32, i32) -> f32,
    // 加深 / 加亮 constant 模式:下筆前的分塊與累積覆蓋率;`None` = incremental 或其他工具。
    mut constant: Option<&mut HashMap<TileCoord, StrokeTile>>,
) {
    let (w, h) = (area.w as usize, area.h as usize);
    // 要貼上去的顏色(線性);加深 / 加亮逐像素算,因為 constant 模式要從下筆前的像素算。
    let paint: Option<Vec<Px>> = match state.effect {
        RetouchEffect::Blur { rate } => Some(convolve(&region(layer, area), w, h, center_weight(false, rate * state.rate_scale))),
        RetouchEffect::Sharpen { rate } => Some(convolve(&region(layer, area), w, h, center_weight(true, rate * state.rate_scale))),
        RetouchEffect::Smudge { rate, flow, no_erasing, .. } => {
            // `gimp_smudge_accumulator_size`。
            let n = (2.0 * (brush_size as f64 + 1.0).powi(2)).sqrt() + 2.0;
            let n = state.accum[slot].as_ref().map_or(n.ceil() as usize, |a| a.0);
            let (ax, ay) = (center.0 as i32 - (n / 2) as i32, center.1 as i32 - (n / 2) as i32);
            let canvas = |x: i32, y: i32| merged.map_or_else(|| linear_at(layer, x, y), |m| m[(y - area.y) as usize * w + (x - area.x) as usize]);
            let (size, accum) = state.accum[slot].get_or_insert_with(|| {
                // 緩衝比印章大:先用指標下的顏色填滿,再把印章範圍抄進來。
                let at = canvas((center.0 as i32).clamp(area.x, area.x + area.w as i32 - 1), (center.1 as i32).clamp(area.y, area.y + area.h as i32 - 1));
                let mut buf = vec![at; n * n];
                for y in area.y..area.y + h as i32 {
                    for x in area.x..area.x + w as i32 {
                        let (i, j) = (x - ax, y - ay);
                        if i >= 0 && j >= 0 && (i as usize) < n && (j as usize) < n {
                            buf[j as usize * n + i as usize] = canvas(x, y);
                        }
                    }
                }
                (n, buf)
            });
            let n = *size;
            let rate = (rate * state.rate_scale / 100.0).clamp(0.0, 1.0);
            let flow = (flow / 100.0).clamp(0.0, 1.0);
            let mut out = Vec::with_capacity(w * h);
            for y in area.y..area.y + h as i32 {
                for x in area.x..area.x + w as i32 {
                    let (i, j) = ((x - ax).clamp(0, n as i32 - 1) as usize, (y - ay).clamp(0, n as i32 - 1) as usize);
                    let k = j * n + i;
                    accum[k] = blend(accum[k], rate, canvas(x, y), 1.0 - rate, no_erasing);
                    let color = if flow > 0.0 { to_linear(color(x, y)) } else { [0.0; 4] };
                    out.push(if flow * color[3] == 0.0 { accum[k] } else { blend(color, flow, accum[k], 1.0 - flow, no_erasing) });
                }
            }
            Some(out)
        }
        RetouchEffect::Dodge { .. } | RetouchEffect::Burn { .. } => None,
    };
    let (bpp, raw) = (layer.bpp, layer.raw);
    for coord in Layer::coords_in(area) {
        let tr = Layer::tile_rect(coord);
        let mut before = constant.as_mut().map(|tiles| {
            tiles.entry(coord).or_insert_with(|| StrokeTile { original: layer.tiles.get(&coord).cloned(), mask: vec![0; (STORE_TILE * STORE_TILE) as usize] })
        });
        let tile = layer.tile_for_write(coord);
        for y in tr.y.max(area.y)..(tr.y + tr.h as i32).min(area.y + h as i32) {
            for x in tr.x.max(area.x)..(tr.x + tr.w as i32).min(area.x + w as i32) {
                let mut k = cover(x, y);
                if k <= 0.0 {
                    continue;
                }
                let at = ((y - tr.y) * STORE_TILE as i32 + (x - tr.x)) as usize;
                let px = at * bpp..at * bpp + bpp;
                // constant:累積覆蓋率,結果永遠是「下筆前」與「下筆前套效果」之間的內插。
                let old = match before.as_mut() {
                    Some(t) => {
                        let done = t.mask[at] as f32 / 65535.0;
                        k = done + (1.0 - done) * k;
                        t.mask[at] = (k * 65535.0 + 0.5) as u16;
                        t.original.as_ref().map_or([0.0; 4], |o| perceptual(&o[px.clone()], raw))
                    }
                    None => perceptual(&tile[px.clone()], raw),
                };
                let new = match (&paint, state.effect) {
                    (Some(p), _) => p[(y - area.y) as usize * w + (x - area.x) as usize],
                    (None, RetouchEffect::Dodge { range, exposure }) => to_linear(std::array::from_fn(|c| if c < 3 { dodge_burn(old[c], range, exposure / 100.0) } else { old[c] })),
                    (None, RetouchEffect::Burn { range, exposure }) => to_linear(std::array::from_fn(|c| if c < 3 { dodge_burn(old[c], range, -exposure / 100.0) } else { old[c] })),
                    (None, _) => unreachable!("only dodge and burn compute per pixel"),
                };
                let k = k * opacity;
                let old = to_linear(old);
                let a = old[3] + (new[3] - old[3]) * k;
                let out = std::array::from_fn(|c| if c == 3 { a } else if a > 0.0 { (old[c] * old[3] + (new[c] * new[3] - old[c] * old[3]) * k) / a } else { 0.0 });
                store(to_perceptual(out), raw, &mut tile[px]);
            }
        }
    }
}
