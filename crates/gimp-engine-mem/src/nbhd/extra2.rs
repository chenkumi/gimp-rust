//! 第四批:Difference of Gaussians、Image Gradient、Tile Seamless、Bayer Matrix、Sinus、Maze、Softglow、Photocopy。
//!
//! 移植自 GEGL `operations/common/difference-of-gaussians.c`、`image-gradient.c`、`tile-seamless.c`(LGPL-3.0-or-later)與
//! `common-gpl3+/bayer-matrix.c`、`sinus.c`、`maze.c`、`softglow.c`、`photocopy.c`(GPL-3.0-or-later)。
//!
//! 未對齊:
//! - 高斯模糊用與 Gaussian Blur 相同的截斷 FIR。
//! - Image Gradient 只有 Magnitude 與 Direction(沒有 Both);輸出是無色彩模型的數值,這裡照原值寫成灰階。
//! - Maze 只有 Depth first(含 Tileable),沒有 Prim。
//! - Sinus 的 Width / Height 固定用圖層大小。
//! - Photocopy 保留原圖的 alpha(GEGL 的輸出格式沒有 alpha)。

use std::sync::OnceLock;

use super::*;
use crate::gegl_random::GRand;

const LUMA: [f32; 3] = [0.222_488_4, 0.716_903_7, 0.060_607_91];

fn luminance(p: [f32; 4]) -> f32 {
    LUMA[0] * p[0] + LUMA[1] * p[1] + LUMA[2] * p[2]
}

fn color_of(args: &Args, name: &str, default: [f32; 4]) -> [f32; 4] {
    match args.get(name) {
        Some(Value::Color(c)) => [c.r, c.g, c.b, c.a],
        _ => default,
    }
}

fn each(out: Rect, mut f: impl FnMut(i32, i32) -> [f32; 4]) -> Vec<[f32; 4]> {
    let mut v = Vec::with_capacity(out.w as usize * out.h as usize);
    for y in out.y..out.y + out.h as i32 {
        for x in out.x..out.x + out.w as i32 {
            v.push(f(x, y));
        }
    }
    v
}

fn std_dev(args: &Args, name: &str, default: f64) -> f64 {
    arg(args, name, default).max(0.0)
}

fn difference_of_gaussians(a: &Args) -> TileFn {
    let (s1, s2) = (std_dev(a, "radius1", 1.0) as f32, std_dev(a, "radius2", 2.0) as f32);
    let whole = OnceLock::new();
    Box::new(move |win, out| {
        let (one, two): &(Vec<[f32; 4]>, Vec<[f32; 4]>) = whole.get_or_init(|| (super::layer_blur(win, s1), super::layer_blur(win, s2)));
        each(out, |x, y| {
            let at = win.index(x, y);
            let (p, q) = (unpremultiply(one[at]), unpremultiply(two[at]));
            [p[0] - q[0], p[1] - q[1], p[2] - q[2], p[3]]
        })
    })
}

/// 三個通道裡梯度最大的那一個。
fn image_gradient(a: &Args) -> TileFn {
    let direction = arg(a, "output-mode", 0.0) as i64 == 1;
    Box::new(move |win, out| {
        each(out, |x, y| {
            let at = |dx: i32, dy: i32| win.get(x + dx, y + dy, Abyss::Clamp);
            let (l, r, u, d) = (at(-1, 0), at(1, 0), at(0, -1), at(0, 1));
            let g: [(f32, f32, f32); 3] = std::array::from_fn(|c| {
                let (dx, dy) = (l[c] - r[c], u[c] - d[c]);
                ((dx * dx + dy * dy).sqrt(), dx, dy)
            });
            let mut max = usize::from(g[0].0 <= g[1].0);
            if g[max].0 < g[2].0 {
                max = 2;
            }
            let v = if direction { g[max].2.atan2(g[max].1) } else { g[max].0 };
            // GEGL 的輸出是沒有 alpha 的浮點單通道,當線性灰階:換回這裡的非線性空間,alpha 為 1。
            let v = crate::colorprocs::oetf(v.clamp(0.0, 1.0));
            [v, v, v, 1.0]
        })
    })
}

/// 與平移半個影像(循環)的自己依位置混合。
fn tile_seamless(_: &Args) -> TileFn {
    Box::new(|win, out| {
        let l = win.layer;
        let (w, h) = (l.w as i32, l.h as i32);
        let (hw, hh) = (w / 2, h / 2);
        each(out, |x, y| {
            let (lx, ly) = (x - l.x, y - l.y);
            let p = win.get(x, y, Abyss::None);
            let q = win.get(l.x + (lx + hw).rem_euclid(w), l.y + (ly + hh).rem_euclid(h), Abyss::None);
            let val = |half: i32, v: i32| ((half - v) as f32 / half.max(1) as f32).clamp(-1.0, 1.0).abs();
            let (vx, vy) = (val(hw, lx), val(hh, ly));
            let m = if (vx - vy).abs() >= 1.0 - 1e-4 { 0.0 } else { vx * vy / (vx * vy + (1.0 - vx) * (1.0 - vy)) };
            let alpha = p[3] * (1.0 - m) + q[3] * m;
            if alpha <= 0.0 {
                return [0.0; 4];
            }
            let (w1, w2) = ((1.0 - m) * p[3] / alpha, m * q[3] / alpha);
            [p[0] * w1 + q[0] * w2, p[1] * w1 + q[1] * w2, p[2] * w1 + q[2] * w2, alpha]
        })
    })
}

const BAYER: [[[[u32; 2]; 2]; 4]; 2] = [
    [[[0, 2], [3, 1]], [[2, 1], [0, 3]], [[1, 3], [2, 0]], [[3, 0], [1, 2]]],
    [[[2, 0], [1, 3]], [[1, 2], [3, 0]], [[3, 1], [0, 2]], [[0, 3], [2, 1]]],
];

fn bayer_matrix(a: &Args) -> TileFn {
    let subdivisions = arg(a, "subdivisions", 1.0).clamp(0.0, 15.0) as u32;
    let (sx, sy) = ((arg(a, "x-scale", 1.0) as i32).max(1), (arg(a, "y-scale", 1.0) as i32).max(1));
    let (ox, oy) = (arg(a, "x-offset", 0.0) as i32, arg(a, "y-offset", 0.0) as i32);
    let lut = &BAYER[arg(a, "reflect", 0.0) as usize & 1][arg(a, "rotation", 0.0) as usize & 3];
    let (amplitude, offset, exponent) = (arg(a, "amplitude", 0.0) as f32, arg(a, "offset", 0.0) as f32, arg(a, "exponent", 0.0) as f32);
    Box::new(move |win, out| {
        each(out, |px, py| {
            let size = 1i32 << subdivisions;
            let mut x = (px - win.layer.x - ox).div_euclid(sx) & (size - 1);
            let mut y = (py - win.layer.y - oy).div_euclid(sy) & (size - 1);
            let mut value = 0u32;
            for _ in 0..subdivisions {
                value = (value << 2) | lut[(y & 1) as usize][(x & 1) as usize];
                (x, y) = (x >> 1, y >> 1);
            }
            let base = offset + amplitude.exp2() * (value as f32 + 0.5) / (1u64 << (2 * subdivisions)) as f32;
            let v = base.signum() * base.abs().powf(exponent.exp2());
            [v, v, v, 1.0]
        })
    })
}

fn sinus(a: &Args) -> TileFn {
    let (scale_x, scale_y) = (arg(a, "x-scale", 15.0), arg(a, "y-scale", 15.0));
    let complexity = arg(a, "complexity", 1.0);
    let blend = arg(a, "blend-mode", 2.0) as i64;
    let power = arg(a, "blend-power", 0.0).exp();
    let c1 = color_of(a, "color1", [1.0, 1.0, 0.0, 1.0]);
    let c2 = color_of(a, "color2", [0.0, 0.0, 1.0, 1.0]);
    let mut rand = GRand::new_with_seed(arg(a, "seed", 0.0) as u32);
    let turn = std::f64::consts::TAU;
    let mut range = |lo: f64, hi: f64| rand.double() * (hi - lo) + lo;
    let mut c = [[0.0f64; 3]; 3];
    // 沒有扭曲時原始碼仍抽一個整數再乘 0(數列要跟著前進)。
    if arg(a, "perturbation", 1.0) == 0.0 {
        let mut r = GRand::new_with_seed(arg(a, "seed", 0.0) as u32);
        let range = |r: &mut GRand, lo: f64, hi: f64| r.double() * (hi - lo) + lo;
        r.int();
        c[0] = [0.0, range(&mut r, -1.0, 1.0) * scale_y, range(&mut r, 0.0, turn)];
        r.int();
        c[1] = [0.0, range(&mut r, -1.0, 1.0) * scale_y, range(&mut r, 0.0, turn)];
        c[2][0] = range(&mut r, -1.0, 1.0) * scale_x;
        r.int();
        c[2][2] = range(&mut r, 0.0, turn);
    } else {
        for row in &mut c {
            *row = [range(-1.0, 1.0) * scale_x, range(-1.0, 1.0) * scale_y, range(0.0, turn)];
        }
    }
    if arg(a, "tiling", 1.0) != 0.0 {
        for row in &mut c {
            // 原始碼的 `ROUND` 是 `(int) (x + 0.5)`:負數往零截斷,不是四捨五入。
            row[0] = (row[0] / turn + 0.5).trunc() * turn;
            row[1] = (row[1] / turn + 0.5).trunc() * turn;
        }
    }
    let a = a.clone();
    Box::new(move |win, out| {
        let (width, height) = super::custom_size(&a, (win.layer.w, win.layer.h));
        each(out, |px, py| {
            let x = (px - win.layer.x) as f64 / width as f64;
            let y = (py - win.layer.y) as f64 / height as f64;
            let wave = |i: usize| (c[i][0] * x + c[i][1] * y + c[i][2]).sin();
            let mix = 0.5 * wave(2);
            let grey = wave(0) * (0.5 + 0.5 * mix) + wave(1) * (0.5 - 0.5 * mix);
            let v = complexity * (0.5 + 0.5 * grey);
            let frac = {
                let f = v - v.trunc();
                if f < 0.0 { 1.0 + f } else { f }
            };
            let t = match blend {
                0 => frac,
                1 => if frac > 0.5 { 2.0 - 2.0 * frac } else { 2.0 * frac },
                _ => 0.5 - 0.5 * ((v + 0.25) * turn).sin(),
            }
            .powf(power) as f32;
            std::array::from_fn(|k| c1[k] + t * (c2[k] - c1[k]))
        })
    })
}

/// `g_rand_int_range(gr, 0, n)`。
fn int_range(r: &mut GRand, n: u32) -> u32 {
    let mut leftover = (0x8000_0000u32 % n) * 2;
    if leftover >= n {
        leftover -= n;
    }
    loop {
        let v = r.int();
        if v <= u32::MAX - leftover {
            return v % n;
        }
    }
}

/// `depth_first` / `depth_first_tileable`:回傳 `w × h` 的格子,true = 通道。
/// `maze.c` 的 `prim` / `prim_tileable`:從邊緣(frontier)隨機挑一格接進迷宮。
/// 打哪道牆用 GEGL 的線性同餘(`rnd * 57 + 1`,32 位元繞回),挑格子用 `GRand`。
fn prim(w: usize, h: usize, tileable: bool, seed: u32) -> Vec<bool> {
    const OUT: u8 = 0;
    const FRONTIER: u8 = 1;
    const IN: u8 = 2;
    let mut r = GRand::new_with_seed(seed);
    let mut rnd = seed as i32;
    let mut maze = vec![OUT; w * h];
    // 上、下、左、右的鄰格;可拼接時繞回另一側。
    let cells = |pos: usize| -> [Option<usize>; 4] {
        let (col, row) = (pos % w, pos / w);
        if tileable {
            [
                Some(((row + h - 2) % h) * w + col),
                Some(((row + 2) % h) * w + col),
                Some(row * w + (col + w - 2) % w),
                Some(row * w + (col + 2) % w),
            ]
        } else {
            [(pos >= w * 2).then(|| pos - w - w), (pos < w * (h - 2)).then(|| pos + w + w), (col > 1).then(|| pos - 2), (col < w - 2).then(|| pos + 2)]
        }
    };
    let wall = |pos: usize, i: usize| -> usize {
        let (col, row) = (pos % w, pos / w);
        if tileable {
            match i {
                0 => ((row + h - 1) % h) * w + col,
                1 => ((row + 1) % h) * w + col,
                2 => row * w + (col + w - 1) % w,
                _ => row * w + (col + 1) % w,
            }
        } else {
            match i {
                0 => pos - w,
                1 => pos + w,
                2 => pos - 1,
                _ => pos + 1,
            }
        }
    };
    let start = if tileable {
        let row = int_range(&mut r, (h / 2) as u32) as usize;
        let col = int_range(&mut r, (w / 2) as u32) as usize;
        w * 2 * row + 2 * col
    } else {
        w + 1
    };
    maze[start] = IN;
    let mut front = Vec::new();
    for cell in cells(start).into_iter().flatten() {
        maze[cell] = FRONTIER;
        front.push(cell);
    }
    while !front.is_empty() {
        let current = int_range(&mut r, front.len() as u32) as usize;
        let pos = front[current];
        front.retain(|&c| c != pos);
        maze[pos] = IN;
        let mut d = 0i32;
        for (i, cell) in cells(pos).into_iter().enumerate() {
            let Some(cell) = cell else { continue };
            match maze[cell] {
                OUT => {
                    maze[cell] = FRONTIER;
                    // 不可拼接的版本把新格子放在串列前面,可拼接的放在後面。
                    if tileable { front.push(cell) } else { front.insert(0, cell) }
                }
                IN => d |= 1 << i,
                _ => {}
            }
        }
        if d == 0 {
            break;
        }
        let mut pick = None;
        for _ in 0..100 {
            rnd = rnd.wrapping_mul(57).wrapping_add(1);
            let i = 3 & (rnd / d);
            if d & (1 << i) != 0 {
                pick = Some(i as usize);
                break;
            }
        }
        if let Some(i) = pick {
            maze[wall(pos, i)] = IN;
        }
    }
    maze.into_iter().map(|c| c == IN).collect()
}

fn carve(w: usize, h: usize, tileable: bool, seed: u32) -> Vec<bool> {
    let mut r = GRand::new_with_seed(seed);
    let mut maze = vec![false; w * h];
    let start = if tileable { 0 } else { w + 1 };
    maze[start] = true;
    let mut stack = vec![start];
    while let Some(&pos) = stack.last() {
        // (牆, 格子):上、下、右、左。
        let mut open = [(0, 0); 4];
        let mut n = 0;
        let mut add = |wall: usize, cell: usize| {
            if !maze[cell] {
                open[n] = (wall, cell);
                n += 1;
            }
        };
        if tileable {
            let (col, row) = (pos % w, pos / w);
            let at = |c: usize, r: usize| r * w + c;
            add(at(col, (row + h - 1) % h), at(col, (row + h - 2) % h));
            add(at(col, (row + 1) % h), at(col, (row + 2) % h));
            add(at((col + 1) % w, row), at((col + 2) % w, row));
            add(at((col + w - 1) % w, row), at((col + w - 2) % w, row));
        } else {
            if pos > w * 2 {
                add(pos - w, pos - 2 * w);
            }
            if pos < w * (h - 2) {
                add(pos + w, pos + 2 * w);
            }
            if pos % w != w - 2 {
                add(pos + 1, pos + 2);
            }
            if pos % w != 1 {
                add(pos - 1, pos - 2);
            }
        }
        if n == 0 {
            // `g_array_remove_index_fast` 移掉最後一個。
            stack.pop();
        } else {
            let (wall, cell) = open[int_range(&mut r, n as u32) as usize];
            maze[wall] = true;
            maze[cell] = true;
            stack.push(cell);
        }
    }
    maze
}

fn maze(a: &Args) -> TileFn {
    let (cw, ch) = ((arg(a, "x", 16.0) as i32).max(1), (arg(a, "y", 16.0) as i32).max(1));
    let tileable = arg(a, "tileable", 0.0) != 0.0;
    let seed = arg(a, "seed", 0.0) as u32;
    let use_prim = arg(a, "algorithm-type", 0.0) as u32 == 1;
    let fg = color_of(a, "fg-color", [0.0, 0.0, 0.0, 1.0]);
    let bg = color_of(a, "bg-color", [1.0; 4]);
    // 整張迷宮算一次,各分塊共用。
    let carved: OnceLock<(i32, i32, Vec<bool>)> = OnceLock::new();
    Box::new(move |win, out| {
        let l = win.layer;
        let (width, height) = (l.w as i32, l.h as i32);
        let (mw, mh, cells) = carved.get_or_init(|| {
            let (mut mw, mut mh) = (width / cw, height / ch);
            if mw <= 2 || mh <= 2 {
                return (0, 0, Vec::new());
            }
            // 可拼接的要偶數格,一般的要奇數格。
            let fix = |n: i32| if tileable { n - (n & 1) } else { n - i32::from(n & 1 == 0) };
            (mw, mh) = (fix(mw), fix(mh));
            let (w, h) = (mw as usize, mh as usize);
            (mw, mh, if use_prim { prim(w, h, tileable, seed) } else { carve(w, h, tileable, seed) })
        });
        let (mw, mh) = (*mw, *mh);
        each(out, |x, y| {
            if mw == 0 {
                return bg;
            }
            let (off_x, off_y) = ((width - mw * cw) / 2, (height - mh * ch) / 2);
            let (mut lx, mut ly) = (x - l.x, y - l.y);
            let (right, bottom) = (off_x + mw * cw, off_y + mh * ch);
            let outside_x = lx < off_x || lx >= right;
            let outside_y = ly < off_y || ly >= bottom;
            // 可拼接時,外圍的空隙用迷宮的邊延伸;角落看迷宮對應的角。
            if tileable && (outside_x || outside_y) {
                if outside_x && outside_y {
                    let corner = (if ly < off_y { 0 } else { mh - 1 }) * mw + if lx < off_x { 0 } else { mw - 1 };
                    return if cells[corner as usize] { fg } else { bg };
                }
                if lx < off_x {
                    lx += off_x;
                } else if lx >= right {
                    lx -= cw;
                }
                if ly < off_y {
                    ly += off_y;
                } else if ly >= bottom {
                    ly -= ch;
                }
            } else if outside_x || outside_y {
                return bg;
            }
            let (i, j) = ((lx - off_x).div_euclid(cw).clamp(0, mw - 1), (ly - off_y).div_euclid(ch).clamp(0, mh - 1));
            if cells[(j * mw + i) as usize] { fg } else { bg }
        })
    })
}

/// `softglow.c` 與 `photocopy.c` 由半徑換標準差的式子。
fn glow_sigma(radius: f64) -> f64 {
    let r = radius.abs() + 1.0;
    (-(r * r) / (2.0 * (1.0f64 / 255.0).ln())).sqrt()
}

fn encoded(v: f32) -> f32 {
    convert([v, v, v], Space::Linear, Space::NonLinear)[0]
}

fn softglow(a: &Args) -> TileFn {
    let (brightness, sharpness) = (arg(a, "brightness", 0.3) as f32, arg(a, "sharpness", 0.85) as f32);
    let sigma = glow_sigma(arg(a, "glow-radius", 10.0)) as f32;
    let whole = OnceLock::new();
    Box::new(move |win, out| {
        // 亮度(sRGB 編碼的 Y')經 S 曲線後模糊(`abyss-policy = none`),再以濾色疊回線性的原圖。
        // 模糊節點收到 `Y'` 緩衝時在線性的 `Y` 上運算(`gblur-1d.c` 的 prepare),所以前後各轉一次。
        let glow: &Vec<[f32; 4]> = whole.get_or_init(|| {
            let mut plane: Vec<[f32; 4]> = win
                .px
                .iter()
                .map(|&p| {
                    if p == [0.0; 4] {
                        return [0.0; 4];
                    }
                    let v = encoded(luminance(p));
                    let v = (brightness / (1.0 + (-(2.0 + sharpness * 20.0) * (v - 0.5)).exp())).clamp(0.0, 1.0);
                    [crate::colorprocs::eotf(v), 0.0, 0.0, 0.0]
                })
                .collect();
            super::gblur::blur_abyss_none(&mut plane, win.rect.w as usize, win.rect.h as usize, sigma, sigma);
            plane.iter_mut().for_each(|p| p[0] = encoded(p[0]));
            plane
        });
        each(out, |x, y| {
            let p = win.get(x, y, Abyss::None);
            let g = glow[win.index(x, y)][0];
            let screen = |v: f32| (1.0 - (1.0 - v) * (1.0 - g)).clamp(0.0, 1.0);
            [screen(p[0]), screen(p[1]), screen(p[2]), p[3]]
        })
    })
}

const PHOTOCOPY_THRESHOLD: f64 = 0.75;

/// `calculate_threshold`。
fn threshold_of(hist: &[u32], pct: f64, count: u32, under: bool) -> f64 {
    if pct == 0.0 || count == 0 {
        return if under { 1.0 } else { 0.0 };
    }
    let mut sum = 0;
    for (i, &n) in hist.iter().enumerate() {
        sum += n;
        if sum as f64 / count as f64 > pct {
            return if under { PHOTOCOPY_THRESHOLD - i as f64 / 1000.0 } else { i as f64 / 1000.0 - PHOTOCOPY_THRESHOLD };
        }
    }
    if under { 0.0 } else { 1.0 }
}

fn photocopy(a: &Args) -> TileFn {
    let sharpness = arg(a, "sharpness", 0.5);
    let narrow = glow_sigma((10.0 * (1.0 - sharpness)).max(1.0)) as f32;
    let wide = glow_sigma(arg(a, "mask-radius", 10.0)) as f32;
    let (black, white) = (arg(a, "black", 0.2), arg(a, "white", 0.2));
    // 門檻看整個圖層的統計,所以整張算一次。
    let whole: OnceLock<Vec<f32>> = OnceLock::new();
    Box::new(move |win, out| {
        let l = win.layer;
        let result = whole.get_or_init(|| {
            let blurred = |sigma| {
                let mut plane: Vec<[f32; 4]> = win.px.iter().map(|&p| [luminance(p), 0.0, 0.0, 0.0]).collect();
                super::gblur::blur(&mut plane, win.rect.w as usize, win.rect.h as usize, sigma, sigma);
                plane
            };
            let (one, two) = (blurred(narrow), blurred(wide));
            let ratio: Vec<f64> = one.iter().zip(&two).map(|(p, q)| p[0] as f64 / q[0] as f64).collect();
            // 原始碼只統計低於門檻的那一側(另一個直方圖是空的,所以 black 只分 0 與非 0)。
            let (mut hist, mut count) = (vec![0u32; 2000], 0);
            for &d in &ratio {
                if (0.0..PHOTOCOPY_THRESHOLD).contains(&d) {
                    hist[(d * 1000.0) as usize] += 1;
                    count += 1;
                }
            }
            let ramp_down = threshold_of(&[0; 2000], black, count, false);
            let ramp_up = threshold_of(&hist, white, count, true);
            one.iter()
                .zip(ratio)
                .map(|(p, d)| {
                    let v = p[0] as f64;
                    (if d < PHOTOCOPY_THRESHOLD {
                        if ramp_down == 0.0 { 0.0 } else { v * (ramp_down - ramp_down.min(PHOTOCOPY_THRESHOLD - d)) / ramp_down }
                    } else {
                        let mult = if ramp_up == 0.0 { 1.0 } else { ramp_up.min(d - PHOTOCOPY_THRESHOLD) / ramp_up };
                        mult + v - mult * v
                    }) as f32
                })
                .collect()
        });
        each(out, |x, y| {
            let v = result[((y - l.y) * l.w as i32 + x - l.x) as usize];
            // 輸出格式是 `Y float`(沒有 alpha),結果不透明。
            [v, v, v, 1.0]
        })
    })
}

fn color_param(name: &str, label: &str, c: [f32; 3]) -> ParamSpec {
    let color = gimp_engine::Rgba { r: c[0], g: c[1], b: c[2], a: 1.0 };
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(color)), range: None }
}

/// 窗口要整個圖層的運算。
fn whole(_: &Args) -> u32 {
    1 << 20
}

pub(super) fn procs() -> Vec<NbhdProc> {
    let op = |name: &str, menu: &[&str], params: Vec<ParamSpec>, margin: fn(&Args) -> u32, space: fn(&Args) -> Space, build: fn(&Args) -> TileFn| NbhdProc {
        info: info(name, menu, params),
        margin,
        space,
        build,
    };
    vec![
        op(
            "gimp:difference-of-gaussians",
            &["Edge-Detect", "Difference of Gaussians"],
            vec![float_param("radius1", "Radius 1", 1.0, (0.0, 100.0)), float_param("radius2", "Radius 2", 2.0, (0.0, 100.0))],
            whole,
            |_| Space::Linear,
            difference_of_gaussians,
        ),
        op("gimp:image-gradient", &["Edge-Detect", "Image Gradient"], vec![int_param("output-mode", "Output mode", 0, (0.0, 1.0))], |_| 1, |_| Space::NonLinear, image_gradient),
        op("gimp:tile-seamless", &["Map", "Tile Seamless"], vec![], whole, |_| Space::NonLinear, tile_seamless),
        op(
            "gimp:bayer-matrix",
            &["Render", "Bayer Matrix"],
            vec![
                int_param("subdivisions", "Subdivisions", 1, (0.0, 8.0)),
                int_param("x-scale", "Scale X", 1, (1.0, 256.0)),
                int_param("y-scale", "Scale Y", 1, (1.0, 256.0)),
                int_param("rotation", "Rotation", 0, (0.0, 3.0)),
                bool_param("reflect", "Reflect", false),
                float_param("amplitude", "Amplitude", 0.0, (-4.0, 4.0)),
                float_param("offset", "Offset", 0.0, (-1.0, 1.0)),
                float_param("exponent", "Exponent", 0.0, (-4.0, 4.0)),
                int_param("x-offset", "Offset X", 0, (-256.0, 256.0)),
                int_param("y-offset", "Offset Y", 0, (-256.0, 256.0)),
            ],
            |_| 0,
            |_| Space::NonLinear,
            bayer_matrix,
        ),
        op(
            "gimp:sinus",
            &["Render", "Sinus"],
            [vec![
                float_param("x-scale", "Scale X", 15.0, (0.0001, 100.0)),
                float_param("y-scale", "Scale Y", 15.0, (0.0001, 100.0)),
                float_param("complexity", "Complexity", 1.0, (0.0, 15.0)),
                int_param("seed", "Random seed", 0, (0.0, 1_000_000.0)),
                bool_param("tiling", "Force tiling", true),
                bool_param("perturbation", "Distorted", true),
                color_param("color1", "Color 1", [1.0, 1.0, 0.0]),
                color_param("color2", "Color 2", [0.0, 0.0, 1.0]),
                int_param("blend-mode", "Blend mode", 2, (0.0, 2.0)),
                float_param("blend-power", "Exponent", 0.0, (-7.5, 7.5)),
            ], super::size_params().to_vec()].concat(),
            |_| 0,
            |_| Space::NonLinear,
            sinus,
        ),
        op(
            "gimp:maze",
            &["Render", "Maze"],
            vec![
                int_param("x", "Width", 16, (1.0, 256.0)),
                int_param("y", "Height", 16, (1.0, 256.0)),
                bool_param("tileable", "Tileable", false),
                int_param("seed", "Random seed", 0, (0.0, 1_000_000.0)),
                int_param("algorithm-type", "Algorithm type", 0, (0.0, 1.0)),
                color_param("fg-color", "Foreground color", [0.0, 0.0, 0.0]),
                color_param("bg-color", "Background color", [1.0, 1.0, 1.0]),
            ],
            |_| 0,
            |_| Space::NonLinear,
            maze,
        ),
        op(
            "gimp:softglow",
            &["Artistic", "Softglow"],
            vec![
                float_param("glow-radius", "Glow radius", 10.0, (1.0, 50.0)),
                float_param("brightness", "Brightness", 0.3, (0.0, 1.0)),
                float_param("sharpness", "Sharpness", 0.85, (0.0, 1.0)),
            ],
            whole,
            |_| Space::Linear,
            softglow,
        ),
        op(
            "gimp:photocopy",
            &["Artistic", "Photocopy"],
            vec![
                float_param("mask-radius", "Mask radius", 10.0, (0.0, 50.0)),
                float_param("sharpness", "Sharpness", 0.5, (0.0, 1.0)),
                float_param("black", "Percent black", 0.2, (0.0, 1.0)),
                float_param("white", "Percent white", 0.2, (0.0, 1.0)),
            ],
            whole,
            |_| Space::Linear,
            photocopy,
        ),
    ]
}
