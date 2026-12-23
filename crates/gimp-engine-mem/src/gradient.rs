//! 漸層填充。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/operations/gimpoperationgradient.c` 的 `gradient_render_pixel`(取像素中心、各形狀的
//! `gradient_calc_*_factor`、重複方式)與 `gimp_operation_gradient_validate_cache`(依長度取樣成表,每像素 4 筆、最多 32768 筆,
//! 取表時四捨五入);以 Normal 模式疊上(`gimp_drawable_apply_operation` 的效果)。
//!
//! 未對齊:沒有抖色(Dither,隨機,結果不可重現)與自適應超取樣;陰影爆發(Shapeburst)三種形狀要先算距離圖,沒做。

use std::f64::consts::PI;
use std::sync::Arc;

use gimp_engine::command::{GradientOptions, GradientRepeat, GradientShape};
use gimp_engine::{EngineError, Gradient, LayerId, Rect, Result, Rgba, TileCoord};
use rayon::prelude::*;

use crate::apply::{color_px, intersect};
use crate::flip::paste_mode;
use crate::state::{Layer, State, TileData, STORE_TILE};

const SAMPLES_PER_PIXEL: f64 = 4.0;
const CACHE_MAX: usize = (1 << 20) / (8 * 4);

/// 形狀的混合因子(未套用重複方式);`x`、`y` 是相對起點的位置。
fn factor(shape: GradientShape, o: &GradientOptions, dist: f64, vec: [f64; 2], x: f64, y: f64) -> f64 {
    let offset = o.offset;
    // 半徑式(徑向、方形、雙向):`rat` 是離起點的比例。
    let ratio = |rat: f64| {
        let off = offset / 100.0;
        if rat < off {
            0.0
        } else if off == 1.0 {
            if rat > 1.0 { 2.0 } else if rat == 1.0 { 1.0 } else { 0.0 }
        } else {
            (rat - off) / (1.0 - off)
        }
    };
    if dist == 0.0 {
        return 0.0;
    }
    match shape {
        GradientShape::Linear => {
            let off = offset / 100.0;
            let rat = (vec[0] * x + vec[1] * y) / dist;
            if rat >= 0.0 && rat < off {
                0.0
            } else if off == 1.0 {
                if rat > 1.0 { 2.0 } else if rat < 0.0 { -1.0 } else if rat == 1.0 { 1.0 } else { 0.0 }
            } else if rat < 0.0 {
                rat / (1.0 - off)
            } else {
                (rat - off) / (1.0 - off)
            }
        }
        GradientShape::BiLinear => ratio(((vec[0] * x + vec[1] * y) / dist).abs()),
        GradientShape::Radial => ratio((x * x + y * y).sqrt() / dist),
        GradientShape::Square => ratio(x.abs().max(y.abs()) / dist),
        GradientShape::ConicalSymmetric => {
            if x == 0.0 && y == 0.0 {
                return 0.5;
            }
            let r = (x * x + y * y).sqrt();
            let rat = (vec[0] * (x / r) + vec[1] * (y / r)).clamp(-1.0, 1.0);
            ((rat.acos() / PI).powf(offset / 10.0 + 1.0)).clamp(0.0, 1.0)
        }
        GradientShape::ConicalAsymmetric => {
            if x == 0.0 && y == 0.0 {
                return 0.5;
            }
            let ang0 = vec[0].atan2(vec[1]) + PI;
            let mut ang = x.atan2(y) + PI - ang0;
            if ang < 0.0 {
                ang += 2.0 * PI;
            }
            ((ang / (2.0 * PI)).powf(offset / 10.0 + 1.0)).clamp(0.0, 1.0)
        }
        GradientShape::SpiralClockwise | GradientShape::SpiralAnticlockwise => {
            if x == 0.0 && y == 0.0 {
                return 0.5;
            }
            let ang0 = vec[0].atan2(vec[1]) + PI;
            let ang1 = x.atan2(y) + PI;
            let mut ang = if shape == GradientShape::SpiralClockwise { ang1 - ang0 } else { ang0 - ang1 };
            if ang < 0.0 {
                ang += 2.0 * PI;
            }
            let r = (x * x + y * y).sqrt() / dist;
            (ang / (2.0 * PI) + r + offset / 100.0) % 1.0
        }
    }
}

/// 把 `gradient` 畫滿圖層 `id`(受選取範圍限制)。回傳改變的文件範圍。
#[allow(clippy::too_many_arguments)]
pub fn gradient_fill(
    state: &mut State,
    id: LayerId,
    gradient: &Gradient,
    start: (f64, f64),
    end: (f64, f64),
    options: &GradientOptions,
    fg: Rgba,
    bg: Rgba,
    opacity: f32,
    mode: gimp_engine::command::PaintMode,
) -> Result<Option<Rect>> {
    let light = state.light();
    let format = state.format;
    let layer = state.layer(id).ok_or_else(|| EngineError::NotAllowed("no such layer".into()))?;
    if layer.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    if !layer.visible {
        return Err(EngineError::NotAllowed("layer is not visible".into()));
    }
    let selection = state.selection.clone();
    let mut area = layer.local_rect();
    if let Some(s) = &selection {
        let b = s.bounds();
        area = intersect(area, Rect::new(b.x - layer.offset.x, b.y - layer.offset.y, b.w, b.h));
    }
    if area.is_empty() {
        return Ok(None);
    }
    let bpp = layer.bpp;

    // 取樣表:每筆是一個像素的儲存位元組(alpha 已乘上不透明度)。
    let (dx, dy) = (end.0 - start.0, end.1 - start.1);
    let dist = match options.shape {
        GradientShape::Square => dx.abs().max(dy.abs()),
        _ => (dx * dx + dy * dy).sqrt(),
    };
    let size = ((dist.ceil() * SAMPLES_PER_PIXEL) as usize).clamp(2, CACHE_MAX);
    let opacity = opacity.clamp(0.0, 1.0);
    let table: Vec<Vec<u8>> = (0..size)
        .map(|i| {
            let mut c = gradient.color_at(i as f64 / (size - 1) as f64, options.reverse, fg, bg);
            c.a *= opacity;
            color_px(format, light, c)
        })
        .collect();
    let vec = if dist > 0.0 && !matches!(options.shape, GradientShape::Radial | GradientShape::Square) { [dx / dist, dy / dist] } else { [0.0, 0.0] };

    let coords: Vec<TileCoord> = Layer::coords_in(area).collect();
    let done: Vec<(TileCoord, TileData, Rect)> = coords
        .par_iter()
        .filter_map(|&c| {
            let t = STORE_TILE as i32;
            let part = intersect(Layer::tile_rect(c), area);
            let tile = Rect::new(c.tx * t + layer.offset.x, c.ty * t + layer.offset.y, STORE_TILE, STORE_TILE);
            let n = (STORE_TILE * STORE_TILE) as usize;
            let mut mask = vec![255u8; n];
            if let Some(s) = &selection {
                s.fill_mask(tile, &mut mask);
            }
            let mut out: Option<Vec<u8>> = None;
            for y in part.y..part.y + part.h as i32 {
                for x in part.x..part.x + part.w as i32 {
                    let i = ((y - c.ty * t) * t + x - c.tx * t) as usize;
                    if mask[i] == 0 {
                        continue;
                    }
                    // 像素中心的文件座標。
                    let (px, py) = ((x + layer.offset.x) as f64 + 0.5 - start.0, (y + layer.offset.y) as f64 + 0.5 - start.1);
                    let mut f = factor(options.shape, options, dist, vec, px, py);
                    match options.repeat {
                        GradientRepeat::None => {}
                        GradientRepeat::Sawtooth => f -= f.floor(),
                        GradientRepeat::Triangular => {
                            f = f.abs();
                            let odd = (f as u32) & 1 == 1;
                            f -= f.floor();
                            if odd {
                                f = 1.0 - f;
                            }
                        }
                        GradientRepeat::Truncate => {
                            if !(0.0..=1.0).contains(&f) {
                                continue;
                            }
                        }
                    }
                    let index = (f.clamp(0.0, 1.0) * (size - 1) as f64).round() as usize;
                    let px = &table[index];
                    let out = out.get_or_insert_with(|| layer.tiles.get(&c).map_or_else(|| vec![0; n * bpp], |d| d.to_vec()));
                    paste_mode(&mut out[i * bpp..i * bpp + bpp], px, mask[i], mode, light);
                }
            }
            let doc = Rect::new(part.x + layer.offset.x, part.y + layer.offset.y, part.w, part.h);
            out.map(|o| (c, Arc::from(o), doc))
        })
        .collect();
    if done.is_empty() {
        return Ok(None);
    }
    let layer = state.layer_mut(id).expect("checked");
    let mut dirty: Option<Rect> = None;
    for (c, data, rect) in done {
        layer.tiles.insert(c, data);
        dirty = crate::apply::union(dirty, rect);
    }
    Ok(dirty)
}
