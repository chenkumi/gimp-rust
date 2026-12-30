//! 前景選取:由三分圖(背景 / 未知 / 前景)估計每個未知像素的 alpha。
//!
//! 移植自 GEGL `operations/common/matting-global.c`(GPL-3.0-or-later);三分圖的畫法照 GIMP
//! `app/tools/gimpforegroundselecttool.c`(輪廓內未知、輪廓外背景、筆劃以圓頭線寫入 1 / 0 / 0.5)。
//! GIMP 預設的 Levin 引擎在 `matting_levin.rs`,這裡是可選的 global 引擎與兩者共用的三分圖。
//! 未對齊:global 的亂數種子固定為 0;筆劃邊緣沒有反鋸齒。

use gimp_engine::command::{MattingEngine, TrimapMark, TrimapStroke};
use gimp_engine::{EngineError, Rect, Result, Size};

use crate::clone::{perceptual, read};
use crate::gegl_random::GeglRandom;
use crate::selection::Selection;
use crate::state::Layer;

const BACKGROUND: u8 = 0;
const UNKNOWN: u8 = 128;
const FOREGROUND: u8 = 255;

fn known(t: u8) -> bool {
    t == BACKGROUND || t == FOREGROUND
}

#[derive(Clone, Copy)]
struct Sample {
    color: [f32; 3],
    at: (i32, i32),
}

#[derive(Clone, Copy)]
struct Record {
    fg_distance: f32,
    bg_distance: f32,
    fg: usize,
    bg: usize,
}

fn alpha(f: [f32; 3], b: [f32; 3], i: [f32; 3]) -> f32 {
    let (mut top, mut bottom) = (0.0, 0.0);
    for c in 0..3 {
        top += (i[c] - b[c]) * (f[c] - b[c]);
        bottom += (f[c] - b[c]) * (f[c] - b[c]);
    }
    // 不用 `clamp`:前景等於背景時是 0/0,`max` 把 NaN 收成 0,`clamp` 會保留 NaN。
    #[allow(clippy::manual_clamp)]
    (top / bottom).max(0.0).min(1.0)
}

/// 顏色誤差加上兩個取樣點相對於「目前最近距離」的遠近。
fn cost(f: Sample, b: Sample, color: [f32; 3], at: (i32, i32), record: &mut Record) -> f32 {
    let a = alpha(f.color, b.color, color);
    let error: f32 = (0..3).map(|c| (color[c] - (a * f.color[c] + (1.0 - a) * b.color[c])).powi(2)).sum();
    let distance = |s: Sample, best: &mut f32| {
        let d = (((s.at.0 - at.0).pow(2) + (s.at.1 - at.1).pow(2)) as f32).sqrt();
        if d < *best {
            *best = d;
        }
        d / *best
    };
    error.sqrt() * 255.0 + distance(f, &mut record.fg_distance) + distance(b, &mut record.bg_distance)
}

/// `matting_process`:回傳每個像素的 alpha(已知像素是 0 或 1)。
fn matte(w: i32, h: i32, colors: &[[f32; 3]], trimap: &[u8], iterations: u32, is_cancelled: &dyn Fn() -> bool) -> Result<Vec<f32>> {
    let at = |x: i32, y: i32| (y * w + x) as usize;
    let neighbours = move |x: i32, y: i32| {
        (-1..=1).flat_map(move |dy| (-1..=1).map(move |dx| (x + dx, y + dy))).filter(move |&(x, y)| x >= 0 && y >= 0 && x < w && y < h)
    };
    let (mut fg, mut bg, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
    let mut records = vec![Record { fg_distance: 0.0, bg_distance: 0.0, fg: 0, bg: 0 }; trimap.len()];
    for y in 0..h {
        for x in 0..w {
            let t = trimap[at(x, y)];
            if !known(t) {
                unknown.push((x, y));
            } else if neighbours(x, y).any(|(a, b)| trimap[at(a, b)] != t) {
                let s = Sample { color: colors[at(x, y)], at: (x, y) };
                if t == FOREGROUND { fg.push(s) } else { bg.push(s) }
            }
        }
    }
    if fg.is_empty() || bg.is_empty() {
        return Err(EngineError::NotAllowed("paint some foreground inside the outline first".into()));
    }
    let random = GeglRandom::new(0);
    for &(x, y) in &unknown {
        records[at(x, y)] = Record {
            fg_distance: f32::MAX,
            bg_distance: f32::MAX,
            fg: random.int(x, y, 0) as usize % fg.len(),
            bg: random.int(x, y, 1) as usize % bg.len(),
        };
    }
    let brightness = |s: &Sample| s.color[0] + s.color[1] + s.color[2];
    fg.sort_by(|a, b| brightness(a).total_cmp(&brightness(b)));
    bg.sort_by(|a, b| brightness(a).total_cmp(&brightness(b)));
    for _ in 0..iterations {
        if is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        // 隨機搜尋:範圍每次減半。
        for &(x, y) in &unknown {
            let color = colors[at(x, y)];
            let mut record = records[at(x, y)];
            let (mut reach_f, mut reach_b) = (fg.len(), bg.len());
            let (start_f, start_b) = (record.fg, record.bg);
            let mut best = (cost(fg[start_f], bg[start_b], color, (x, y), &mut record), start_f, start_b);
            let (rf, rb) = (random.int(x, y, 0) as usize, random.int(x, y, 1) as usize);
            while reach_f > 0 || reach_b > 0 {
                let f = (start_f + rf % (reach_f * 2 + 1) + fg.len() - reach_f) % fg.len();
                let b = (start_b + rb % (reach_b * 2 + 1) + bg.len() - reach_b) % bg.len();
                let c = cost(fg[f], bg[b], color, (x, y), &mut record);
                if c < best.0 {
                    best = (c, f, b);
                }
                reach_f /= 2;
                reach_b /= 2;
            }
            (record.fg, record.bg) = (best.1, best.2);
            records[at(x, y)] = record;
        }
        // 傳遞:試鄰近未知像素目前的配對。
        for &(x, y) in &unknown {
            let color = colors[at(x, y)];
            let mut best = f32::MAX;
            for (a, b) in neighbours(x, y) {
                if known(trimap[at(a, b)]) {
                    continue;
                }
                let (f, g) = (records[at(a, b)].fg, records[at(a, b)].bg);
                let c = cost(fg[f], bg[g], color, (x, y), &mut records[at(x, y)]);
                if c < best {
                    (records[at(x, y)].fg, records[at(x, y)].bg) = (f, g);
                    best = c;
                }
            }
        }
    }
    Ok((0..trimap.len())
        .map(|i| match trimap[i] {
            BACKGROUND => 0.0,
            FOREGROUND => 1.0,
            _ => alpha(fg[records[i].fg].color, bg[records[i].bg].color, colors[i]),
        })
        .collect())
}

/// 點到折線的距離是否在 `radius` 內。
fn near(points: &[(f32, f32)], p: (f32, f32), radius: f32) -> bool {
    let within = |a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
        (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy) <= radius
    };
    match points {
        [one] => within(*one, *one),
        _ => points.windows(2).any(|s| within(s[0], s[1])),
    }
}

/// 文件座標的輪廓與筆劃 → 圖層上的 matting → 文件大小的選取。
pub(crate) fn select(
    size: Size,
    layer: &Layer,
    outline: &[(f32, f32)],
    strokes: &[TrimapStroke],
    engine: MattingEngine,
    iterations: u32,
    levin: (u32, u32),
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Option<Selection>> {
    let Some(inside) = Selection::polygon(size, outline, false) else { return Ok(None) };
    let (w, h, off, bpp) = (layer.size.w as i32, layer.size.h as i32, layer.offset, layer.bpp);
    let mut trimap = vec![BACKGROUND; (w * h) as usize];
    for (i, t) in trimap.iter_mut().enumerate() {
        let (x, y) = (i as i32 % w + off.x, i as i32 / w + off.y);
        if x >= 0 && y >= 0 && x < size.w as i32 && y < size.h as i32 && inside.get(x, y) >= 128 {
            *t = UNKNOWN;
        }
    }
    for stroke in strokes {
        let value = match stroke.mark {
            TrimapMark::Foreground => FOREGROUND,
            TrimapMark::Background => BACKGROUND,
            TrimapMark::Unknown => UNKNOWN,
        };
        let radius = stroke.width.round().max(1.0) / 2.0;
        let extent = |f: fn(f32, f32) -> f32, pick: fn(&(f32, f32)) -> f32| stroke.points.iter().map(pick).reduce(f).unwrap_or(0.0);
        let x0 = (extent(f32::min, |p| p.0) - radius).floor() as i32 - off.x;
        let x1 = (extent(f32::max, |p| p.0) + radius).ceil() as i32 - off.x;
        let y0 = (extent(f32::min, |p| p.1) - radius).floor() as i32 - off.y;
        let y1 = (extent(f32::max, |p| p.1) + radius).ceil() as i32 - off.y;
        for y in y0.max(0)..(y1 + 1).min(h) {
            for x in x0.max(0)..(x1 + 1).min(w) {
                if near(&stroke.points, ((x + off.x) as f32 + 0.5, (y + off.y) as f32 + 0.5), radius) {
                    trimap[(y * w + x) as usize] = value;
                }
            }
        }
    }
    let colors: Vec<[f32; 3]> = (0..trimap.len())
        .map(|i| {
            let mut px = [0; 16];
            read(layer, i as i32 % w, i as i32 / w, &mut px[..bpp]);
            let p = perceptual(&px[..bpp], layer.raw);
            [p[0], p[1], p[2]]
        })
        .collect();
    let result = match engine {
        MattingEngine::Levin => crate::matting_levin::matte(w as usize, h as usize, &colors, &trimap, levin, is_cancelled)?,
        MattingEngine::Global => matte(w, h, &colors, &trimap, iterations, is_cancelled)?,
    };
    Ok(Selection::from_fn(size, Rect { x: off.x, y: off.y, w: layer.size.w, h: layer.size.h }, |x, y| {
        let (lx, ly) = (x - off.x, y - off.y);
        if lx < 0 || ly < 0 || lx >= w || ly >= h {
            return 0;
        }
        (result[(ly * w + lx) as usize] * 255.0 + 0.5) as u8
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_pixels_take_the_side_their_colour_matches() {
        // 左半黑、右半白;左緣一行已知背景(取黑),右緣一行已知前景(取白),中間未知。
        let (w, h) = (20, 4);
        let colors: Vec<[f32; 3]> = (0..w * h).map(|i| [if i % w < w / 2 { 0.0 } else { 1.0 }; 3]).collect();
        let trimap: Vec<u8> = (0..w * h).map(|i| match i % w { 0 => BACKGROUND, x if x == w - 1 => FOREGROUND, _ => UNKNOWN }).collect();
        let out = matte(w, h, &colors, &trimap, 2, &|| false).unwrap();
        for (i, a) in out.iter().enumerate() {
            assert_eq!(*a, colors[i][0], "pixel {i}");
        }
        assert!(matte(w, h, &colors, &vec![BACKGROUND; (w * h) as usize], 2, &|| false).is_err());
    }
}
