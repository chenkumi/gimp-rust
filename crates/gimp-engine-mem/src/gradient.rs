//! 漸層填充。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/operations/gimpoperationgradient.c` 的 `gradient_render_pixel`(取像素中心、各形狀的
//! `gradient_calc_*_factor`、重複方式)與 `gimp_operation_gradient_validate_cache`(依長度取樣成表,每像素 4 筆、最多 32768 筆,
//! 取表時四捨五入);以 Normal 模式疊上(`gimp_drawable_apply_operation` 的效果)。
//!
//! 抖色(`gradient_dither_pixel`)、自適應超取樣(`libgimpcolor/gimpadaptivesupersample.c`)與 Shapeburst 三種形狀
//! (`gimp_drawable_gradient_shapeburst_distmap`,距離圖照 GEGL `distance-transform.cc` 的預設:歐氏距離、區域外算外部、
//! 正規化)也在這裡。
//!
//! 未對齊:抖色的雜訊由像素座標決定(GIMP 用亂數,每次不同),所以預覽與提交一致;Shapeburst 的距離圖區域外一律算外部
//! (GIMP 另可選曼哈頓與棋盤距離)。

use std::f64::consts::PI;
use std::sync::Arc;

use gimp_engine::command::{DistanceMetric, GradientOptions, GradientRepeat, GradientShape};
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
        GradientShape::ShapeburstAngular | GradientShape::ShapeburstSpherical | GradientShape::ShapeburstDimpled => unreachable!("computed from the distance map"),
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

/// `gradient_calc_shapeburst_*_factor`;`value` 是距離圖在該像素的值(0..1)。
fn burst_factor(shape: GradientShape, offset: f64, value: f64) -> f64 {
    if shape == GradientShape::ShapeburstAngular {
        let (off, v) = (offset / 100.0, 1.0 - value);
        return if v < off {
            0.0
        } else if off == 1.0 {
            if v >= 1.0 { 1.0 } else { 0.0 }
        } else {
            (v - off) / (1.0 - off)
        };
    }
    let off = 1.0 - offset / 100.0;
    let v = if value > off {
        1.0
    } else if off == 0.0 {
        if value <= 0.0 { 0.0 } else { 1.0 }
    } else {
        value / off
    };
    if shape == GradientShape::ShapeburstSpherical { 1.0 - (0.5 * PI * v).sin() } else { (0.5 * PI * v).cos() }
}

/// 一列的歐氏距離:`g` 是每一欄的垂直距離,兩端外各當作一個 0。下包絡線法(結果與 GEGL 的 Meijster 相同)。
fn row_distance(g: &[f64], out: &mut [f64]) {
    let n = g.len() + 2;
    let f = |i: usize| if i == 0 || i == n - 1 { 0.0 } else { g[i - 1] * g[i - 1] };
    let mut at = vec![0usize; n];
    let mut from = vec![f64::NEG_INFINITY; n + 1];
    let mut k = 0;
    for q in 1..n {
        let cross = |p: usize| ((f(q) + (q * q) as f64) - (f(p) + (p * p) as f64)) / (2.0 * (q - p) as f64);
        let mut s = cross(at[k]);
        while s <= from[k] {
            k -= 1;
            s = cross(at[k]);
        }
        k += 1;
        at[k] = q;
        from[k] = s;
    }
    from[k + 1] = f64::INFINITY;
    let mut j = 0;
    for (i, d) in out.iter_mut().enumerate() {
        let x = (i + 1) as f64;
        while from[j + 1] < x {
            j += 1;
        }
        let p = at[j];
        *d = ((x - p as f64).powi(2) + f(p)).sqrt();
    }
}

/// `inside`(`w × h`)每個像素到外部的距離,除以最大值。區域外一律算外部。
fn distance_map(inside: &[bool], w: usize, h: usize, metric: DistanceMetric) -> Vec<f64> {
    let mut map = match metric {
        DistanceMetric::Euclidean => distances(inside, w, h),
        DistanceMetric::Manhattan => chamfer(inside, w, h, false),
        DistanceMetric::Chebyshev => chamfer(inside, w, h, true),
    };
    let max = map.iter().copied().fold(1e-12, f64::max);
    map.iter_mut().for_each(|v| *v /= max);
    map
}

/// 曼哈頓與棋盤距離:兩趟掃描就是精確值(鄰點距離 1,棋盤距離另含斜向)。區域外算外部。
fn chamfer(inside: &[bool], w: usize, h: usize, diagonal: bool) -> Vec<f64> {
    let mut map: Vec<f64> = inside.iter().map(|&i| if i { f64::INFINITY } else { 0.0 }).collect();
    let mut sweep = |order: &mut dyn Iterator<Item = usize>, step: isize| {
        for i in order {
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            let at = |dx: isize, dy: isize, map: &[f64]| {
                let (x, y) = (x + dx, y + dy);
                if x < 0 || y < 0 || x >= w as isize || y >= h as isize { 0.0 } else { map[(y * w as isize + x) as usize] }
            };
            let mut near = at(step, 0, &map).min(at(0, step, &map));
            if diagonal {
                near = near.min(at(step, step, &map)).min(at(-step, step, &map));
            }
            map[i] = map[i].min(near + 1.0);
        }
    };
    sweep(&mut (0..w * h), -1);
    sweep(&mut (0..w * h).rev(), 1);
    map
}

/// `gegl:distance-transform`(歐氏距離,不正規化)。
pub(crate) fn distances(inside: &[bool], w: usize, h: usize) -> Vec<f64> {
    let mut column = vec![0.0f64; w * h];
    for x in 0..w {
        let mut run = 0.0;
        for y in 0..h {
            run = if inside[y * w + x] { run + 1.0 } else { 0.0 };
            column[y * w + x] = run;
        }
        let mut run = 0.0;
        for y in (0..h).rev() {
            run = if inside[y * w + x] { run + 1.0 } else { 0.0 };
            column[y * w + x] = column[y * w + x].min(run);
        }
    }
    let mut map = vec![0.0; w * h];
    map.par_chunks_mut(w).zip(column.par_chunks(w)).for_each(|(out, g)| row_distance(g, out));
    map
}

/// `gimp_adaptive_supersample_area` 的一個像素:四角顏色差超過門檻就切成四塊遞迴。
fn supersample(render: &dyn Fn(f64, f64) -> [f64; 4], x: [f64; 2], y: [f64; 2], depth: u8, max_depth: u8, threshold: f64) -> [f64; 4] {
    let c = [render(x[0], y[0]), render(x[1], y[0]), render(x[0], y[1]), render(x[1], y[1])];
    let differ = |a: usize, b: usize| (0..4).map(|i| (c[a][i] - c[b][i]).abs()).sum::<f64>() >= threshold;
    let c = if depth <= max_depth && [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)].iter().any(|&(a, b)| differ(a, b)) {
        let (mx, my) = ((x[0] + x[1]) / 2.0, (y[0] + y[1]) / 2.0);
        let sub = |x: [f64; 2], y: [f64; 2]| supersample(render, x, y, depth + 1, max_depth, threshold);
        [sub([x[0], mx], [y[0], my]), sub([mx, x[1]], [y[0], my]), sub([x[0], mx], [my, y[1]]), sub([mx, x[1]], [my, y[1]])]
    } else {
        c
    };
    let mut out = [0.0; 4];
    // 有全透明的樣本時顏色只平均不透明的(權重照 GIMP:每多一個就減半)。
    if c.iter().any(|c| c[3] == 0.0) {
        let mut weight = 2.0;
        for s in c.iter().filter(|s| s[3] != 0.0) {
            (0..3).for_each(|i| out[i] += s[i]);
            weight /= 2.0;
        }
        (0..3).for_each(|i| out[i] *= weight);
    } else {
        (0..3).for_each(|i| out[i] = 0.25 * (c[0][i] + c[1][i] + c[2][i] + c[3][i]));
    }
    out[3] = 0.25 * (c[0][3] + c[1][3] + c[2][3] + c[3][3]);
    out
}

/// `gradient_dither_pixel`:加上 ±1/512 的雜訊;灰色三個色版用同一個值,alpha 只在半透明時加。
fn dither(mut c: [f64; 4], x: i32, y: i32) -> [f64; 4] {
    // 座標雜湊(splitmix64),取代 GIMP 的亂數。
    let mut z = ((x as u64) << 32 | y as u32 as u64).wrapping_add(0x9e3779b97f4a7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    let bits = (z ^ (z >> 31)) as u32;
    // 第 `k` 個位元組換成雜訊;灰色只用掉第一個。
    let noise = |k: u32| ((bits >> (8 * k)) & 0xff) as f64 / 65536.0 - 0.5 / 256.0;
    let gray = c[0] == c[1] && c[0] == c[2];
    (0..3).for_each(|i| c[i] += noise(if gray { 0 } else { i as u32 }));
    if c[3] > 0.0 && c[3] < 1.0 {
        c[3] += noise(if gray { 0 } else { 3 });
    }
    c.map(|v| v.clamp(0.0, 1.0))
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
    let colors: Vec<Rgba> = (0..size).map(|i| gradient.color_at_in(i as f64 / (size - 1) as f64, options.reverse, fg, bg, options.blend_space)).collect();
    let storage = |mut c: Rgba| {
        c.a *= opacity;
        color_px(format, light, c)
    };
    let table: Vec<Vec<u8>> = colors.iter().map(|&c| storage(c)).collect();
    let burst = matches!(options.shape, GradientShape::ShapeburstAngular | GradientShape::ShapeburstSpherical | GradientShape::ShapeburstDimpled);
    // 距離圖(圖層座標,範圍 = `area`):有選取時看選取,否則看圖層的 alpha,沒有 alpha 就整個區域。
    let map = burst.then(|| {
        let (w, h) = (area.w as usize, area.h as usize);
        let mut inside = vec![true; w * h];
        if let Some(s) = &selection {
            let mut mask = vec![0u8; w * h];
            s.fill_mask(Rect::new(area.x + layer.offset.x, area.y + layer.offset.y, area.w, area.h), &mut mask);
            inside.iter_mut().zip(&mask).for_each(|(i, &m)| *i = m > 0);
        } else if layer.has_alpha {
            let t = STORE_TILE as i32;
            for (i, v) in inside.iter_mut().enumerate() {
                let (x, y) = (area.x + (i % w) as i32, area.y + (i / w) as i32);
                let at = ((y.rem_euclid(t) * t + x.rem_euclid(t)) as usize) * bpp;
                *v = layer.tiles.get(&TileCoord { tx: x.div_euclid(t) as _, ty: y.div_euclid(t) as _ }).is_some_and(|d| d[at + bpp - bpp / 4..at + bpp].iter().any(|&b| b != 0));
            }
        }
        distance_map(&inside, w, h, options.metric)
    });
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
            let mut dice = crate::blend::Dice::default();
            for y in part.y..part.y + part.h as i32 {
                for x in part.x..part.x + part.w as i32 {
                    let i = ((y - c.ty * t) * t + x - c.tx * t) as usize;
                    if mask[i] == 0 {
                        continue;
                    }
                    // 取樣表的索引;`(dx, dy)` 是文件座標上相對像素左上角的位置。`None` = Truncate 範圍外。
                    let index_at = |dx: f64, dy: f64| {
                        let mut f = match &map {
                            Some(m) => burst_factor(options.shape, options.offset, m[((y - area.y) as u32 * area.w + (x - area.x) as u32) as usize]),
                            None => {
                                let (px, py) = ((x + layer.offset.x) as f64 + dx - start.0, (y + layer.offset.y) as f64 + dy - start.1);
                                factor(options.shape, options, dist, vec, px, py)
                            }
                        };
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
                                    return None;
                                }
                            }
                        }
                        Some((f.clamp(0.0, 1.0) * (size - 1) as f64).round() as usize)
                    };
                    let computed;
                    let px = if options.dither || options.supersample.is_some() {
                        let render = |dx: f64, dy: f64| index_at(dx, dy).map_or([0.0; 4], |i| [colors[i].r, colors[i].g, colors[i].b, colors[i].a].map(f64::from));
                        // 取樣點從像素的左緣到右緣。
                        let mut c = match options.supersample {
                            Some((depth, threshold)) => supersample(&render, [0.0, 1.0], [0.0, 1.0], 1, depth.clamp(1, 9), threshold),
                            None => render(0.5, 0.5),
                        };
                        if options.dither {
                            c = dither(c, x + layer.offset.x, y + layer.offset.y);
                        }
                        if c[3] == 0.0 {
                            continue;
                        }
                        computed = storage(Rgba { r: c[0] as f32, g: c[1] as f32, b: c[2] as f32, a: c[3] as f32 });
                        &computed
                    } else {
                        // 像素中心。
                        let Some(i) = index_at(0.5, 0.5) else { continue };
                        &table[i]
                    };
                    let out = out.get_or_insert_with(|| layer.tiles.get(&c).map_or_else(|| vec![0; n * bpp], |d| d.to_vec()));
                    let roll = mode.blend().map_or(0, |m| dice.roll(m, x, y));
                    paste_mode(&mut out[i * bpp..i * bpp + bpp], px, mask[i], mode, light, roll);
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
