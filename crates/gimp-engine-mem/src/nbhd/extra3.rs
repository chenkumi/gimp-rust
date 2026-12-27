//! Focus Blur、Deinterlace、Neon、Cell / Simplex Noise、Diffraction Patterns、Linear Sinusoid、Spiral。
//!
//! 移植自 GEGL(LGPL-3.0-or-later / GPL-3.0-or-later,依各檔授權):`operations/common-cxx/focus-blur.c`、
//! `common/vignette.c`(只用到它當 Focus Blur 的遮罩)、`common-gpl3+/deinterlace.c`、`common/edge-neon.c`、
//! `common/noise-cell.c`、`noise-simplex.c`、`common-gpl3+/diffraction-patterns.c`、`linear-sinusoid.c`、`spiral.c`。
//! 未對齊:種子預設 0(GEGL 隨機);寬高固定用圖層大小;Focus Blur 半徑上限 200、沒有畫布上的焦點控制。

use std::sync::{Arc, OnceLock};

use gimp_engine::extension::{Args, ParamSpec, ParamType};
use gimp_engine::{Rect, Value};

use super::composer::{lens_blur, variable_blur, Plane};
use super::{arg, bool_param, float_param, info, int_param, pixelwise, NbhdProc, TileFn, Win};
use crate::colorprocs::Space;

fn whole(_: &Args) -> u32 {
    1 << 20
}

fn color(args: &Args, name: &str, default: [f32; 4]) -> [f32; 4] {
    match args.get(name) {
        Some(Value::Color(c)) => [c.r, c.g, c.b, c.a],
        _ => default,
    }
}

fn color_param(name: &str, label: &str, v: f32) -> ParamSpec {
    let c = gimp_engine::Rgba { r: v, g: v, b: v, a: 1.0 };
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(c)), range: None }
}

/// 不讀輸入的產生器:`f` 拿到圖層內座標與圖層寬高。
fn render(f: impl Fn(i32, i32, u32, u32) -> [f32; 4] + Send + Sync + 'static) -> TileFn {
    pixelwise(move |win, x, y| f(x - win.layer.x, y - win.layer.y, win.layer.w, win.layer.h))
}

/// `render`,但寬高可由參數指定。
fn render_sized(args: &Args, f: impl Fn(i32, i32, u32, u32) -> [f32; 4] + Send + Sync + 'static) -> TileFn {
    let args = args.clone();
    render(move |x, y, w, h| {
        let (w, h) = super::custom_size(&args, (w, h));
        f(x, y, w, h)
    })
}

fn gray(v: f64) -> [f32; 4] {
    let v = v.max(0.0) as f32;
    [v, v, v, 1.0]
}

// ───────────── Focus Blur ─────────────

/// `vignette.c`(`proportion` 0、顏色白、底黑)的強度,加上 `focus-blur.c` `update` 給它的參數:線性遮罩值。
fn focus_mask(args: &Args, w: u32, h: u32) -> Vec<f32> {
    use std::f64::consts::{FRAC_PI_2, PI};
    let aspect = arg(args, "aspect-ratio", 0.0);
    let ratio = if aspect >= 0.0 { 1.0 - aspect } else { 1.0 / (1.0 + aspect) };
    let squeeze = if ratio <= 1.0 { 2.0 * (1.0 / ratio - 1.0).atan() / PI } else { -2.0 * (ratio - 1.0).atan() / PI };
    let scale = if squeeze == 0.0 {
        1.0
    } else if squeeze > 0.0 {
        (squeeze * FRAC_PI_2).tan() + 1.0
    } else {
        1.0 / ((-squeeze * FRAC_PI_2).tan() + 1.0)
    };
    let mut length = w as f64 / 2.0;
    if scale > 1.0 {
        length /= scale;
    }
    let radius = arg(args, "radius", 0.75);
    let inner = radius * (1.0 - (1.0 - arg(args, "focus", 0.25)));
    let mut span = radius - inner;
    if span.abs() < 0.0001 {
        span = 0.0001;
    }
    let midpoint = arg(args, "midpoint", 0.5);
    let gamma = if midpoint < 1.0 { (0.5f64.ln() / midpoint.ln()).min(1000.0) } else { 1000.0 }.max(0.0001);
    let shape = arg(args, "shape", 0.0) as i64;
    let (mx, my) = ((w as f64 * arg(args, "x", 0.5)).trunc(), (h as f64 * arg(args, "y", 0.5)).trunc());
    let angle = -(arg(args, "rotation", 0.0) + 360.0).rem_euclid(360.0).to_radians();
    let (sin, cos) = angle.sin_cos();
    let mut mask = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f64 - mx, y as f64 - my);
            let (u, v) = (cos * dx - sin * dy, sin * dx + cos * dy);
            let distance = match shape {
                1 => (u.abs() / scale).max(v.abs()),
                2 => u.abs() / scale + v.abs(),
                3 => v.abs(),
                4 => u.abs() / scale,
                _ => (u / scale).hypot(v),
            };
            let strength = if length == 0.0 { 0.0 } else { ((distance / length - inner) / span).clamp(0.0, 1.0) };
            mask.push(strength.powf(gamma) as f32);
        }
    }
    mask
}

fn focus_blur(args: &Args) -> TileFn {
    let args = args.clone();
    let lens = arg(&args, "blur-type", 0.0) as i64 == 1;
    let inner: OnceLock<TileFn> = OnceLock::new();
    Box::new(move |win: &Win, out: Rect| {
        let f = inner.get_or_init(|| {
            let rect = win.layer;
            let px: Vec<[f32; 4]> = focus_mask(&args, rect.w, rect.h).into_iter().map(|v| [v, v, v, 1.0]).collect();
            let mask = Plane { rect, px: Arc::new(px), linear: true, given: true };
            let mut blur = args.clone();
            blur.insert("radius".into(), Value::Float(arg(&args, "blur-radius", 25.0)));
            blur.insert("linear-mask".into(), Value::Bool(true));
            // `focus-blur.c` 的 `blur-levels` / `blur-gamma`(同樣只在 `MANUAL_CONTROL`)。
            blur.insert("levels".into(), Value::Float(arg(&args, "blur-levels", 0.0)));
            blur.insert("gamma".into(), Value::Float(arg(&args, "blur-gamma", 1.5)));
            if lens { lens_blur(&blur, [mask.clone(), mask]) } else { variable_blur(&blur, [mask.clone(), mask]) }
        });
        f(win, out)
    })
}

// ───────────── Deinterlace ─────────────

fn deinterlace(args: &Args) -> TileFn {
    let keep = arg(args, "keep", 0.0) as i32;
    let vertical = arg(args, "orientation", 0.0) as i64 == 1;
    let size = arg(args, "size", 1.0).max(0.0) as i32;
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let original = win.raw(x, y);
        let (at, length) = if vertical { (x - l.x, l.w as i32) } else { (y - l.y, l.h as i32) };
        if size == 0 || at.rem_euclid(2) != keep {
            return original;
        }
        // 超出右 / 下緣的列、欄是透明的:GEGL 的來源矩形只夾起點,長度超出影像,用 `ABYSS_NONE` 讀。
        let read = |p: i32| {
            if !(0..length).contains(&p) {
                [0.0; 4]
            } else if vertical {
                win.raw(l.x + p, y)
            } else {
                win.raw(x, l.y + p)
            }
        };
        let mut sum = [0.0f32; 3];
        let mut alpha = 0.0f32;
        for i in 0..size {
            let up = if at - i > 0 { at - i } else { keep };
            let low = if at + i + 1 < length {
                at + i + 1
            } else if vertical {
                at + i - 1 + keep
            } else {
                at - 1 + keep
            };
            let (a, b) = (read(up), read(low));
            alpha += a[3] + b[3];
            for c in 0..3 {
                sum[c] += a[c] * a[3] + b[c] * b[3];
            }
        }
        let out_alpha = alpha / (2 * size) as f32;
        if out_alpha == 0.0 {
            return [original[0], original[1], original[2], 0.0];
        }
        [sum[0] / alpha, sum[1] / alpha, sum[2] / alpha, out_alpha]
    })
}

// ───────────── Neon ─────────────

/// Deriche 高斯一階導數的遞迴係數(`find_constants`)。
struct Iir {
    n_p: [f64; 5],
    n_m: [f64; 5],
    d_p: [f64; 5],
    d_m: [f64; 5],
    bd_p: [f64; 5],
    bd_m: [f64; 5],
}

impl Iir {
    fn new(std_dev: f64) -> Self {
        let (a0, a1, b0, b1, c0, c1) = (0.6472, 4.531, 1.527, 1.516, -0.6494, -0.9557);
        let (w0n, w1n) = (0.6719 / std_dev, 2.072 / std_dev);
        let (cos0, cos1, sin0, sin1) = (w0n.cos(), w1n.cos(), w0n.sin(), w1n.sin());
        let (b0n, b1n) = (b0 / std_dev, b1 / std_dev);
        let e = f64::exp;
        let n_p = [
            a0 + c0,
            e(-b1n) * (c1 * sin1 - (c0 + 2.0 * a0) * cos1) + e(-b0n) * (a1 * sin0 - (2.0 * c0 + a0) * cos0),
            2.0 * e(-b0n - b1n) * ((a0 + c0) * cos1 * cos0 - cos1 * a1 * sin0 - cos0 * c1 * sin1) + c0 * e(-2.0 * b0n) + a0 * e(-2.0 * b1n),
            e(-b1n - 2.0 * b0n) * (c1 * sin1 - cos1 * c0) + e(-b0n - 2.0 * b1n) * (a1 * sin0 - cos0 * a0),
            0.0,
        ];
        let d_p = [
            0.0,
            -2.0 * e(-b1n) * cos1 - 2.0 * e(-b0n) * cos0,
            4.0 * cos1 * cos0 * e(-b0n - b1n) + e(-2.0 * b1n) + e(-2.0 * b0n),
            -2.0 * cos0 * e(-b0n - 2.0 * b1n) - 2.0 * cos1 * e(-b1n - 2.0 * b0n),
            e(-2.0 * b0n - 2.0 * b1n),
        ];
        let n_m: [f64; 5] = std::array::from_fn(|i| if i == 0 { 0.0 } else { d_p[i] * n_p[0] - n_p[i] });
        let sum = |v: &[f64; 5]| v.iter().sum::<f64>();
        let (a, b) = (sum(&n_p) / (1.0 + sum(&d_p)), sum(&n_m) / (1.0 + sum(&d_p)));
        Self { n_p, n_m, d_p, d_m: d_p, bd_p: d_p.map(|d| d * a), bd_m: d_p.map(|d| d * b) }
    }

    /// 一行 / 一列:正向加反向,夾在 0–1;alpha 直接相加(GEGL 因此把它加倍)。
    fn run(&self, src: &[[f32; 4]]) -> Vec<[f32; 4]> {
        let n = src.len();
        let pass = |backwards: bool, k: &[f64; 5], d: &[f64; 5], bd: &[f64; 5]| {
            let at = |i: usize| if backwards { n - 1 - i } else { i };
            let initial = src[at(0)];
            let mut val = vec![[0.0f32; 4]; n];
            for row in 0..n {
                let terms = row.min(4);
                for b in 0..3 {
                    let mut v = 0.0f32;
                    for i in 0..=terms {
                        let previous = if i == 0 { v } else { val[at(row - i)][b] };
                        v = (v as f64 + (k[i] * src[at(row - i)][b] as f64 - d[i] * previous as f64)) as f32;
                    }
                    for j in terms + 1..=4 {
                        v = (v as f64 + (k[j] - bd[j]) * initial[b] as f64) as f32;
                    }
                    val[at(row)][b] = v;
                }
                val[at(row)][3] = src[at(row)][3];
            }
            val
        };
        let forward = pass(false, &self.n_p, &self.d_p, &self.bd_p);
        let back = pass(true, &self.n_m, &self.d_m, &self.bd_m);
        forward.iter().zip(&back).map(|(a, b)| std::array::from_fn(|c| (a[c] + b[c]).clamp(0.0, 1.0))).collect()
    }
}

fn neon_image(src: &[[f32; 4]], w: usize, h: usize, radius: f64, amount: f64) -> Vec<[f32; 4]> {
    let radius = radius + 1.0;
    let iir = Iir::new((-(radius * radius) / (2.0 * (1.0f64 / 255.0).ln())).sqrt());
    let mut vertical = vec![[0.0f32; 4]; w * h];
    for x in 0..w {
        let column: Vec<_> = (0..h).map(|y| src[y * w + x]).collect();
        for (y, p) in iir.run(&column).into_iter().enumerate() {
            vertical[y * w + x] = p;
        }
    }
    let scale = 1.0 + 9.0 * amount;
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for (x, p) in iir.run(&src[y * w..(y + 1) * w]).into_iter().enumerate() {
            let v = vertical[y * w + x];
            out.push(std::array::from_fn(|c| ((v[c] as f64).hypot(p[c] as f64) * scale).clamp(0.0, 1.0) as f32));
        }
    }
    out
}

fn neon(args: &Args) -> TileFn {
    let (radius, amount) = (arg(args, "radius", 5.0), arg(args, "amount", 0.0));
    let done: OnceLock<Vec<[f32; 4]>> = OnceLock::new();
    pixelwise(move |win, x, y| {
        let l = win.layer;
        // 整層窗口:`win.px` 就是整個圖層。
        let image = done.get_or_init(|| neon_image(&win.px, l.w as usize, l.h as usize, radius, amount));
        image[(y - l.y) as usize * l.w as usize + (x - l.x) as usize]
    })
}

// ───────────── Noise ─────────────

/// Philox 雜湊(兩個雜訊運算共用)。
fn philox(mut s: u32, mut t: u32, mut k: u32) -> (u32, u32) {
    for _ in 0..3 {
        let p = s as u64 * 0xcd9e_8d57;
        s = (p >> 32) as u32 ^ t ^ k;
        t = p as u32;
        k = k.wrapping_add(0x9e37_79b9);
    }
    (s, t)
}

const POISSON: [u8; 256] = [
    7, 9, 12, 12, 8, 7, 5, 5, 6, 7, 8, 6, 10, 7, 6, 2, 8, 3, 9, 5, 13, 10, 9, 8, 8, 9, 3, 8, 9, 6, 8, 7, 4, 9, 6, 3, 10, 7, 7, 7, 6, 7, 4, 14, 7, 6, 11, 7, 7, 7, 12, 7, 10,
    6, 8, 11, 3, 5, 7, 7, 8, 7, 9, 8, 5, 8, 11, 3, 4, 5, 8, 8, 7, 8, 9, 2, 7, 8, 12, 4, 8, 2, 11, 8, 14, 7, 8, 2, 3, 10, 4, 6, 9, 5, 8, 7, 10, 10, 10, 14, 5, 7, 6, 4, 5, 6,
    11, 8, 7, 3, 11, 5, 5, 2, 9, 7, 7, 7, 9, 2, 7, 6, 9, 7, 6, 5, 12, 5, 3, 11, 9, 12, 8, 6, 8, 6, 8, 5, 5, 7, 5, 2, 9, 5, 5, 8, 11, 8, 8, 10, 6, 4, 7, 14, 7, 3, 10, 7, 7,
    4, 9, 10, 10, 9, 8, 8, 7, 6, 5, 10, 10, 5, 10, 7, 7, 10, 7, 4, 9, 9, 6, 8, 5, 10, 7, 3, 9, 9, 7, 8, 9, 7, 5, 7, 6, 5, 5, 12, 4, 7, 5, 5, 4, 5, 7, 10, 8, 7, 9, 4, 6, 11,
    6, 3, 7, 8, 9, 5, 8, 6, 7, 8, 7, 7, 3, 7, 7, 9, 4, 5, 5, 6, 9, 7, 6, 12, 4, 9, 10, 8, 8, 6, 4, 9, 9, 8, 11, 6, 8, 13, 8, 9, 12, 6, 9, 8,
];

struct Cell {
    shape: f64,
    rank: usize,
    seed: u32,
    closest: [f64; 3],
    feature: u32,
}

impl Cell {
    fn search(&mut self, s: i32, t: i32, x: f64, y: f64) {
        let mut hash = philox(s as u32, t as u32, self.seed).0;
        let n = POISSON[(hash >> 24) as usize];
        let next = |hash: &mut u32| {
            *hash = hash.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *hash as f64 / 4_294_967_296.0
        };
        for _ in 0..n {
            let dx = s as f64 + next(&mut hash) - x;
            let dy = t as f64 + next(&mut hash) - y;
            let d = if self.shape == 2.0 {
                dx * dx + dy * dy
            } else if self.shape == 1.0 {
                dx.abs() + dy.abs()
            } else {
                dx.abs().powf(self.shape) + dy.abs().powf(self.shape)
            };
            let mut j = 0;
            while j < self.rank && d > self.closest[j] {
                j += 1;
            }
            if j < self.rank {
                for k in (j + 1..self.rank).rev() {
                    self.closest[k] = self.closest[k - 1];
                }
                self.closest[j] = d;
                if j == self.rank - 1 {
                    self.feature = hash;
                }
            }
        }
    }

    fn noise(&mut self, x: f64, y: f64, palettize: bool) -> f64 {
        self.closest = [f64::INFINITY; 3];
        let (s, t) = (x.floor() as i32, y.floor() as i32);
        self.search(s, t, x, y);
        let last = self.rank - 1;
        let sq = |v: f64| v * v;
        let (l, r) = (sq(x - s as f64), sq(1.0 - x + s as f64));
        let (b, top) = (sq(y - t as f64), sq(1.0 - y + t as f64));
        if l < self.closest[last] {
            if l + b < self.closest[last] {
                self.search(s - 1, t - 1, x, y);
            }
            self.search(s - 1, t, x, y);
            if l + top < self.closest[last] {
                self.search(s - 1, t + 1, x, y);
            }
        }
        if b < self.closest[last] {
            self.search(s, t - 1, x, y);
        }
        if top < self.closest[last] {
            self.search(s, t + 1, x, y);
        }
        if r < self.closest[last] {
            if r + b < self.closest[last] {
                self.search(s + 1, t - 1, x, y);
            }
            self.search(s + 1, t, x, y);
            if r + top < self.closest[last] {
                self.search(s + 1, t + 1, x, y);
            }
        }
        if palettize { self.feature as f64 / 4_294_967_295.0 } else { self.closest[last].powf(1.0 / self.shape) }
    }
}

fn octaves(scale: f64, iterations: u32, mut noise: impl FnMut(f64) -> f64) -> f64 {
    let (mut c, mut d, mut sum) = (1.0, scale / 50.0, 0.0);
    for _ in 0..iterations {
        sum += noise(d) / c;
        c *= 2.0;
        d *= 2.0;
    }
    sum
}

fn cell_noise(args: &Args) -> TileFn {
    let scale = arg(args, "scale", 1.0);
    let shape = arg(args, "shape", 2.0);
    let rank = (arg(args, "rank", 1.0) as usize).clamp(1, 3);
    let iterations = arg(args, "iterations", 1.0).clamp(1.0, 20.0) as u32;
    let palettize = arg(args, "palettize", 0.0) != 0.0;
    let seed = arg(args, "seed", 0.0) as u32;
    render(move |x, y, _, _| {
        let mut cell = Cell { shape, rank, seed, closest: [0.0; 3], feature: 0 };
        gray(octaves(scale, iterations, |d| cell.noise(x as f64 * d, y as f64 * d, palettize)))
    })
}

fn simplex(x: f64, y: f64, seed: u32) -> f64 {
    let root = 3f64.sqrt();
    let s = (x + y) * (root - 1.0) / 2.0;
    let (i, j) = ((x + s).floor() as i32, (y + s).floor() as i32);
    let s = (i + j) as f64 * (3.0 - root) / 6.0;
    let first = [x - i as f64 + s, y - j as f64 + s];
    let di = i32::from(first[0] >= first[1]);
    let step = (3.0 - root) / 6.0;
    let corners = [
        (first, (i, j)),
        ([first[0] - di as f64 + step, first[1] - (1 - di) as f64 + step], (i + di, j + 1 - di)),
        ([first[0] - 1.0 + 2.0 * step, first[1] - 1.0 + 2.0 * step], (i + 1, j + 1)),
    ];
    let mut n = 0.0;
    for (u, (a, b)) in corners {
        let t = 0.5 - (u[0] * u[0] + u[1] * u[1]);
        if t > 0.0 {
            let (h0, h1) = philox(a as u32, b as u32, seed);
            let g = [h0 as f64 / 2_147_483_648.0 - 1.0, h1 as f64 / 2_147_483_648.0 - 1.0];
            n += t * t * t * t * (g[0] * u[0] + g[1] * u[1]);
        }
    }
    70.0 * n
}

fn simplex_noise(args: &Args) -> TileFn {
    let scale = arg(args, "scale", 1.0);
    let iterations = arg(args, "iterations", 1.0).clamp(1.0, 20.0) as u32;
    let seed = arg(args, "seed", 0.0) as u32;
    render(move |x, y, _, _| gray(octaves(scale, iterations, |d| simplex(x as f64 * d, y as f64 * d, seed))))
}

// ───────────── 圖案 ─────────────

fn diffraction(args: &Args) -> TileFn {
    const ITERATIONS: usize = 100;
    let channel = |name: &str, frequency: f64, contours: f64, edges: f64| {
        (arg(args, &format!("{name}-frequency"), frequency), arg(args, &format!("{name}-contours"), contours), arg(args, &format!("{name}-sedges"), edges))
    };
    let channels = [channel("red", 0.815, 0.821, 0.610), channel("green", 1.221, 0.821, 0.677), channel("blue", 1.123, 0.974, 0.636)];
    let brightness = arg(args, "brightness", 0.066);
    let scattering = arg(args, "scattering", 37.126);
    let (sin, cos) = (arg(args, "polarization", -0.473) * std::f64::consts::FRAC_PI_2).sin_cos();
    // (cos, lut1, lut2)
    let lut: Vec<(f64, f64, f64)> = (0..=ITERATIONS)
        .map(|i| {
            let (s, c) = (-std::f64::consts::PI + i as f64 * std::f64::consts::TAU / ITERATIONS as f64).sin_cos();
            (c, 0.75 * s, 0.5 * (4.0 * c * c + s * s))
        })
        .collect();
    // 相位 `f·4·(c·px + l1·py − l2)` 拆成只跟 x 與只跟 y 的兩項,各行各列只算一次 sin / cos,像素用和角公式。
    type Table = Vec<[(f64, f64); ITERATIONS + 1]>;
    let tables: OnceLock<[(Table, Table); 3]> = OnceLock::new();
    // 指定的寬高只決定比例,超出的像素照同一條公式往外算,所以查表要涵蓋整個圖層。
    let size = args.clone();
    render(move |x, y, layer_w, layer_h| {
        let tables = tables.get_or_init(|| {
            let (w, h) = super::custom_size(&size, (layer_w, layer_h));
            std::array::from_fn(|c| {
                let frequency = channels[c].0;
                let across = (0..w.max(layer_w)).map(|x| {
                    let px = 10.0 / (w as f64 - 1.0).max(1.0) * x as f64 - 5.0;
                    std::array::from_fn(|i| (frequency * 4.0 * (lut[i].0 * px)).sin_cos())
                });
                let down = (0..h.max(layer_h)).map(|y| {
                    let py = -10.0 / (h as f64 - 1.0).max(1.0) * y as f64 + 5.0;
                    std::array::from_fn(|i| (frequency * 4.0 * (lut[i].1 * py - lut[i].2)).sin_cos())
                });
                (across.collect(), down.collect())
            })
        });
        let value: [f32; 3] = std::array::from_fn(|channel| {
            let (_, contours, edges) = channels[channel];
            let (across, down) = &tables[channel];
            let (mut cxy, mut sxy) = (0.0, 0.0);
            for (&(sa, ca), &(sb, cb)) in across[x as usize].iter().zip(&down[y as usize]) {
                cxy += ca * cb - sa * sb;
                sxy += sa * cb + ca * sb;
            }
            let (cxy, sxy) = (cxy * 0.04, sxy * 0.04);
            let intensity = scattering * ((cos + sin) * cxy * cxy + (cos - sin) * sxy * sxy);
            (edges * (contours * (brightness * intensity).atan()).sin()).abs() as f32
        });
        [value[0], value[1], value[2], 1.0]
    })
}

fn linear_sinusoid(args: &Args) -> TileFn {
    let (x_period, y_period) = (arg(args, "x-period", 128.0), arg(args, "y-period", 128.0));
    let offset = arg(args, "offset", 0.0) + 0.5;
    let exponent = arg(args, "exponent", 0.0).exp2();
    let odd_pow = move |base: f64| if base >= 0.0 { base.powf(exponent) } else { -(-base).powf(exponent) };
    if x_period == 0.0 || y_period == 0.0 {
        return render(move |_, _, _, _| gray(odd_pow(offset)));
    }
    let (xs, ys) = (std::f64::consts::TAU / x_period, std::f64::consts::TAU / y_period);
    let (xa, ya) = (arg(args, "x-amplitude", 0.0).exp2() / 4.0, arg(args, "y-amplitude", 0.0).exp2() / 4.0);
    let rotation = arg(args, "rotation", 0.0);
    let (x_angle, y_angle) = (-rotation.to_radians(), -(rotation + arg(args, "angle", 90.0)).to_radians());
    let (i_dx, i_dy) = (x_angle.cos() * xs, y_angle.cos() * ys);
    let (j_dx, j_dy) = (x_angle.sin() * xs, y_angle.sin() * ys);
    let (ox, oy) = (arg(args, "x-offset", 0.0), arg(args, "y-offset", 0.0));
    let x0 = arg(args, "x-phase", 0.0) * xs - ox * i_dx - oy * j_dx;
    let y0 = arg(args, "y-phase", 0.0) * ys - ox * i_dy - oy * j_dy;
    let samples = arg(args, "supersampling", 1.0).clamp(1.0, 8.0) as u32;
    render(move |x, y, _, _| {
        let (mut px, mut py) = (x0 + x as f64 * i_dx + y as f64 * j_dx, y0 + x as f64 * i_dy + y as f64 * j_dy);
        let value = |u: f64, v: f64| odd_pow(offset - xa * u.cos() - ya * v.cos());
        if samples == 1 {
            return gray(value(px, py));
        }
        let step = 1.0 / samples as f64;
        let back = (1.0 - step) / 2.0;
        px -= back * (i_dx + j_dx);
        py -= back * (i_dy + j_dy);
        let mut sum = 0.0;
        for n in 0..samples {
            for m in 0..samples {
                sum += value(px + step * (m as f64 * i_dx + n as f64 * j_dx), py + step * (m as f64 * i_dy + n as f64 * j_dy));
            }
        }
        gray(sum * step * step)
    })
}

/// `spiral.c` 的 `blend`。
fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    if t == 0.0 {
        return a;
    }
    if t == 1.0 {
        return b;
    }
    let alpha = a[3] + t * (b[3] - a[3]);
    let ratio = if alpha != 0.0 { t * b[3] / alpha } else { 0.0 };
    [a[0] + ratio * (b[0] - a[0]), a[1] + ratio * (b[1] - a[1]), a[2] + ratio * (b[2] - a[2]), alpha]
}

/// 一點的混色量(`process_linear`);`r` 到中心的距離,`t` 轉了幾圈(0–1)。
fn spiral_linear(mut r: f32, t: f32, radius: f32, lim: f32) -> f32 {
    let s = t * radius;
    if r >= s {
        r = (r - s) % radius;
        return if r < 0.5 {
            lim.min(r + 0.5)
        } else if r > radius - 0.5 {
            (lim - (r - 0.5)).max(0.0) + lim.min((r + 0.5) - radius)
        } else {
            (lim - (r - 0.5)).clamp(0.0, 1.0)
        };
    }
    // GLib 的 CLAMP:上限小於下限時不 panic。
    let clamp = |v: f32, lo: f32, hi: f32| if v > hi { hi } else if v < lo { lo } else { v };
    let l = lim - (radius - s);
    let mut a = clamp((r + 0.5) - s, 0.0, lim);
    if t <= 0.5 {
        if r < 0.5 {
            a += clamp(l + radius / 2.0, 0.0, 0.5 - r);
        }
    } else if r < 0.5 {
        a += clamp(l, 0.0, r + 0.5) + clamp((0.5 - r) - (s - radius / 2.0), 0.0, lim);
    } else {
        a += clamp(l - (r - 0.5), 0.0, 1.0);
    }
    a
}

fn spiral(args: &Args) -> TileFn {
    let logarithmic = arg(args, "type", 0.0) as i64 == 1;
    let (cx, cy) = (arg(args, "x", 0.5) as f32, arg(args, "y", 0.5) as f32);
    let radius = arg(args, "radius", 100.0).max(1.0) as f32;
    let base = arg(args, "base", 2.0).max(1.0) as f32;
    let mut thickness = ((1.0 + arg(args, "balance", 0.0)) / 2.0) as f32;
    let clockwise = arg(args, "direction", 0.0) as i64 == 0;
    let mut angle = arg(args, "rotation", 0.0) as f32 / 360.0;
    if clockwise {
        angle = 1.0 - angle;
    }
    angle = (angle + thickness / 2.0) % 1.0;
    let mut first = color(args, "color1", [0.0, 0.0, 0.0, 1.0]);
    let mut second = color(args, "color2", [1.0; 4]);
    let flat = if logarithmic { thickness == 0.0 || thickness == 1.0 || base == 1.0 } else { false };
    if !logarithmic && thickness > 0.5 {
        thickness = 1.0 - thickness;
        angle = (angle + thickness) % 1.0;
        std::mem::swap(&mut first, &mut second);
    }
    let flat = flat || (!logarithmic && (thickness == 0.0 || radius == 1.0));
    render_sized(args, move |i, j, w, h| {
        if flat {
            return mix(second, first, thickness);
        }
        let x = i as f32 - cx * w as f32 + 0.5;
        let y = j as f32 - cy * h as f32 + 0.5;
        let r = (x * x + y * y).sqrt();
        let mut t = (std::f64::consts::FRAC_1_PI / 2.0) as f32 * (if clockwise { y } else { -y }).atan2(x) - angle;
        t += if t < 0.0 { 1.0 } else { 0.0 };
        let a = if !logarithmic {
            spiral_linear(r, t, radius, thickness * radius)
        } else {
            let log_base = base.ln();
            let lim = (log_base * thickness).exp();
            let turns = (r.ln() - radius.ln()) / log_base;
            let s = (log_base * ((turns - t).floor() + t) + radius.ln()).exp();
            let (l, next) = (s * lim, s * base);
            if r >= s + 0.5 {
                let mut a = (l - (r - 0.5)).clamp(0.0, 1.0);
                if r > next - 0.5 {
                    a += (l * base - next).min(r + 0.5 - next);
                }
                a
            } else if s - s / base >= 0.5 {
                let mut a = (l - s).min(r + 0.5 - s) + (l / base - (r - 0.5)).max(0.0);
                if r > next - 0.5 {
                    a += (l * base - next).min(r + 0.5 - next);
                }
                a
            } else {
                thickness
            }
        };
        mix(second, first, a)
    })
}

fn op(name: &str, menu: &[&str], params: Vec<ParamSpec>, margin: fn(&Args) -> u32, space: fn(&Args) -> Space, build: fn(&Args) -> TileFn) -> NbhdProc {
    NbhdProc { info: info(name, menu, params), margin, space, build }
}

pub(super) fn procs() -> Vec<NbhdProc> {
    let linear: fn(&Args) -> Space = |_| Space::Linear;
    let encoded: fn(&Args) -> Space = |_| Space::NonLinear;
    let point: fn(&Args) -> u32 = |_| 0;
    let seed = || int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0));
    let scale = || float_param("scale", "Scale", 1.0, (0.0, 20.0));
    let iterations = || int_param("iterations", "Iterations", 1, (1.0, 20.0));
    vec![
        op(
            "gimp:focus-blur",
            &["Blur", "Focus Blur"],
            vec![
                int_param("blur-type", "Blur type", 0, (0.0, 1.0)),
                float_param("blur-radius", "Blur radius", 25.0, (0.0, 1500.0)),
                float_param("highlight-factor", "Highlight factor", 0.0, (0.0, 1.0)),
                float_param("highlight-threshold-low", "Highlight threshold (low)", 0.0, (0.0, 1.0)),
                float_param("highlight-threshold-high", "Highlight threshold (high)", 1.0, (0.0, 1.0)),
                int_param("shape", "Shape", 0, (0.0, 4.0)),
                float_param("x", "Center X", 0.5, (0.0, 1.0)),
                float_param("y", "Center Y", 0.5, (0.0, 1.0)),
                float_param("radius", "Radius", 0.75, (0.0, 3.0)),
                float_param("focus", "Sharpness", 0.25, (0.0, 1.0)),
                float_param("midpoint", "Midpoint", 0.5, (0.0, 1.0)),
                float_param("aspect-ratio", "Aspect ratio", 0.0, (-1.0, 1.0)),
                float_param("rotation", "Rotation", 0.0, (-180.0, 180.0)),
                bool_param("high-quality", "High quality", false),
                int_param("blur-levels", "Blur levels (0 = automatic)", 0, (0.0, 16.0)),
                float_param("blur-gamma", "Blur gamma", 1.5, (0.1, 10.0)),
            ],
            whole,
            linear,
            focus_blur,
        ),
        op(
            "gimp:deinterlace",
            &["Enhance", "Deinterlace"],
            vec![int_param("keep", "Keep", 0, (0.0, 1.0)), int_param("orientation", "Orientation", 0, (0.0, 1.0)), int_param("size", "Block size", 1, (0.0, 100.0))],
            |a| arg(a, "size", 1.0).max(0.0) as u32 + 1,
            linear,
            deinterlace,
        ),
        op("gimp:edge-neon", &["Edge-Detect", "Neon"], vec![float_param("radius", "Radius", 5.0, (0.0, 1500.0)), float_param("amount", "Intensity", 0.0, (0.0, 100.0))], whole, encoded, neon),
        op(
            "gimp:cell-noise",
            &["Render", "Cell Noise"],
            vec![scale(), float_param("shape", "Shape", 2.0, (1.0, 2.0)), int_param("rank", "Rank", 1, (1.0, 3.0)), iterations(), bool_param("palettize", "Palettize", false), seed()],
            point,
            linear,
            cell_noise,
        ),
        op("gimp:simplex-noise", &["Render", "Simplex Noise"], vec![scale(), iterations(), seed()], point, linear, simplex_noise),
        op(
            "gimp:diffraction-patterns",
            &["Render", "Diffraction Patterns"],
            [vec![
                float_param("red-frequency", "Red frequency", 0.815, (0.0, 20.0)),
                float_param("green-frequency", "Green frequency", 1.221, (0.0, 20.0)),
                float_param("blue-frequency", "Blue frequency", 1.123, (0.0, 20.0)),
                float_param("red-contours", "Red contours", 0.821, (0.0, 10.0)),
                float_param("green-contours", "Green contours", 0.821, (0.0, 10.0)),
                float_param("blue-contours", "Blue contours", 0.974, (0.0, 10.0)),
                float_param("red-sedges", "Red sharp edges", 0.610, (0.0, 1.0)),
                float_param("green-sedges", "Green sharp edges", 0.677, (0.0, 1.0)),
                float_param("blue-sedges", "Blue sharp edges", 0.636, (0.0, 1.0)),
                float_param("brightness", "Brightness", 0.066, (0.0, 1.0)),
                float_param("scattering", "Scattering", 37.126, (0.0, 100.0)),
                float_param("polarization", "Polarization", -0.473, (-1.0, 1.0)),
            ], super::size_params().to_vec()].concat(),
            point,
            encoded,
            diffraction,
        ),
        op(
            "gimp:linear-sinusoid",
            &["Render", "Linear Sinusoid"],
            vec![
                float_param("x-period", "Period X", 128.0, (0.0, 1000.0)),
                float_param("y-period", "Period Y", 128.0, (0.0, 1000.0)),
                float_param("x-amplitude", "Amplitude X", 0.0, (-4.0, 4.0)),
                float_param("y-amplitude", "Amplitude Y", 0.0, (-4.0, 4.0)),
                float_param("x-phase", "Phase X", 0.0, (-1000.0, 1000.0)),
                float_param("y-phase", "Phase Y", 0.0, (-1000.0, 1000.0)),
                float_param("angle", "Angle", 90.0, (0.0, 360.0)),
                float_param("offset", "Offset", 0.0, (-4.0, 4.0)),
                float_param("exponent", "Exponent", 0.0, (-7.5, 7.5)),
                float_param("x-offset", "Offset X", 0.0, (-1000.0, 1000.0)),
                float_param("y-offset", "Offset Y", 0.0, (-1000.0, 1000.0)),
                float_param("rotation", "Rotation", 0.0, (0.0, 360.0)),
                int_param("supersampling", "Supersampling", 1, (1.0, 8.0)),
            ],
            point,
            encoded,
            linear_sinusoid,
        ),
        op(
            "gimp:spiral",
            &["Render", "Spiral"],
            [vec![
                int_param("type", "Type", 0, (0.0, 1.0)),
                float_param("x", "X", 0.5, (0.0, 1.0)),
                float_param("y", "Y", 0.5, (0.0, 1.0)),
                float_param("radius", "Radius", 100.0, (1.0, 1000.0)),
                float_param("base", "Base", 2.0, (1.0, 20.0)),
                float_param("balance", "Balance", 0.0, (-1.0, 1.0)),
                float_param("rotation", "Rotation", 0.0, (0.0, 360.0)),
                int_param("direction", "Direction", 0, (0.0, 1.0)),
                color_param("color1", "Color 1", 0.0),
                color_param("color2", "Color 2", 1.0),
            ], super::size_params().to_vec()].concat(),
            point,
            encoded,
            spiral,
        ),
    ]
}
