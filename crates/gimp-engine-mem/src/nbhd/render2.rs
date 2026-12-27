//! GIMP 外掛移植(GPL-3.0-or-later):Curve Bend(`curve-bend.c`)、Van Gogh LIC(`van-gogh-lic.c`)、Depth Merge(`depth-merge.c`)、Page Curl(`pagecurl.c`)、Sparkle(`plug-ins/common/sparkle.c` 的 `sparkle` / `fspike` / `rpnt`)、
//! Qbist(`plug-ins/common/qbist.c` 的 `create_info` / `optimize` / `qbist`)。
//!
//! 未對齊:GIMP 用沒播種的 `GRand`,本程式用 `seed` 參數的亂數,同一組參數結果固定;Qbist 的圖樣瀏覽
//! (九宮格變化、存讀 `.qbe`)沒做,換圖樣就換 `seed`。

use super::plugins::{planar, PluginProc};
use super::*;
use crate::colorprocs::Space;
use gimp_engine::extension::{Procedure, ProcedureContext};
use gimp_engine::{EngineError, LayerId, Result};

/// splitmix64。
pub(super) struct Rand(pub u64);

impl Rand {
    pub(super) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// [0, 1)。
    pub(super) fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub(super) fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }

    pub(super) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn srgb8(args: &Args, name: &str) -> [u8; 3] {
    match args.get(name) {
        Some(Value::Color(c)) => [c.r, c.g, c.b].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8),
        _ => [0; 3],
    }
}

fn rgb_to_hsv([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h / 6.0, if max > 0.0 { d / max } else { 0.0 }, max]
}

fn hsv_to_rgb([h, s, v]: [f32; 3]) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let f = h - h.floor();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match h as u32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

// ───────────────────────── Sparkle ─────────────────────────

#[derive(Clone, Copy)]
struct Sparkle {
    lum_threshold: f64,
    flare_inten: f64,
    spike_len: f64,
    spike_points: u32,
    spike_angle: f64,
    density: f64,
    transparency: f64,
    random_hue: f64,
    random_saturation: f64,
    preserve: bool,
    inverse: bool,
    border: bool,
    /// `None` = 用像素本身的顏色(Natural color)。
    color: Option<[u8; 3]>,
    seed: u64,
}

fn luminosity(p: [u8; 4], inverse: bool) -> u32 {
    let c = [p[0], p[1], p[2]].map(|v| u32::from(if inverse { 255 - v } else { v }));
    let (min, max) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    (min + max) * u32::from(p[3]) / 510
}

fn rpnt(o: &Sparkle, img: &mut [[u8; 4]], w: usize, h: usize, xr: f64, yr: f64, inten: f64, color: [u8; 4]) {
    // C 的 `(int)` 往 0 截斷。
    let (x, y) = (xr as i64, yr as i64);
    if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 {
        return;
    }
    let (dx, dy) = (xr - x as f64, yr - y as f64);
    let val = inten * (-(dx * dx + dy * dy) / 2.0).exp();
    let pixel = &mut img[y as usize * w + x as usize];
    for (p, c) in pixel.iter_mut().zip(color) {
        let mut new = f64::from(if o.inverse { 255 - *p } else { *p });
        let c = f64::from(c);
        if o.preserve {
            if new < c {
                new *= 1.0 - val * (1.0 - o.transparency);
            } else {
                new = (new - val * c * (1.0 - o.transparency)).max(0.0);
            }
        }
        new = (new * (1.0 - val * o.transparency) + val * c).min(255.0);
        *p = if o.inverse { (255.0 - new) as u8 } else { new as u8 };
    }
}

fn fspike(o: &Sparkle, img: &mut [[u8; 4]], w: usize, h: usize, x: usize, y: usize, inten: f64, length: f64, angle: f64, rand: &mut Rand) {
    let mut theta = angle;
    for _ in 0..o.spike_points {
        let pixel = img[y * w + x];
        let mut color = o.color.map_or(pixel, |c| [c[0], c[1], c[2], pixel[3]]);
        if o.inverse {
            (0..3).for_each(|i| color[i] = 255 - color[i]);
        }
        if o.random_hue > 0.0 || o.random_saturation > 0.0 {
            let mut hsv = rgb_to_hsv([0, 1, 2].map(|i| f32::from(255 - color[i]) / 255.0));
            hsv[0] += (o.random_hue * rand.range(-0.5, 0.5)) as f32;
            hsv[0] = hsv[0].rem_euclid(1.0);
            hsv[2] = (hsv[2] + (o.random_saturation * rand.range(-1.0, 1.0)) as f32).clamp(0.0, 1.0);
            let rgb = hsv_to_rgb(hsv);
            (0..3).for_each(|i| color[i] = 255 - (rgb[i] * 255.0).round() as u8);
        }
        let (dx, dy) = (0.2 * theta.to_radians().cos(), 0.2 * theta.to_radians().sin());
        let (mut xr, mut yr, mut rpos) = (x as f64, y as f64, 0.2);
        loop {
            let sfac = inten * (-(rpos / length).powf(2.0)).exp();
            let part = 0.2 * sfac;
            for (ox, oy) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                rpnt(o, img, w, h, xr + ox, yr + oy, part, color);
            }
            xr += dx;
            yr += dy;
            rpos += 0.2;
            if !(part > 0.01) {
                break;
            }
        }
        theta += 360.0 / f64::from(o.spike_points);
    }
}

fn sparkle_render(o: &Sparkle, img: &mut [[u8; 4]], w: usize, h: usize) {
    let source = img.to_vec();
    img.iter_mut().filter(|p| p[3] == 0).for_each(|p| *p = [0; 4]);
    let threshold = if o.border {
        255
    } else {
        // 由亮往暗累計,超過 `lum_threshold` 比例的那一級。
        let mut values = [0usize; 256];
        source.iter().for_each(|&p| values[luminosity(p, o.inverse) as usize] += 1);
        let mut sum = 0;
        (0..256).rev().find(|&i| {
            sum += values[i];
            sum as f64 > o.lum_threshold * (w * h) as f64
        }).unwrap_or(0) as u32
    };
    let mut rand = Rand(o.seed);
    for y in 0..h {
        for x in 0..w {
            let lum = if o.border { if x == 0 || y == 0 || x == w - 1 || y == h - 1 { 255 } else { 0 } } else { luminosity(source[y * w + x], o.inverse) };
            if lum < threshold || o.spike_points == 0 {
                continue;
            }
            let nfrac = (f64::from(lum + 1 - threshold) / (256.0 - f64::from(threshold))).abs();
            let length = o.spike_len * nfrac.powf(0.8);
            let inten = o.flare_inten * nfrac;
            let angle = if o.spike_angle == -1.0 { rand.range(0.0, 360.0) } else { o.spike_angle };
            if rand.unit() <= o.density {
                fspike(o, img, w, h, x, y, inten, length, angle, &mut rand);
                fspike(o, img, w, h, x, y, inten * 0.7, length * 0.7, angle + 180.0 / f64::from(o.spike_points), &mut rand);
            }
        }
    }
}

fn sparkle(args: &Args) -> TileFn {
    let o = Sparkle {
        lum_threshold: arg(args, "lum-threshold", 0.01).clamp(0.0, 0.1),
        flare_inten: arg(args, "flare-inten", 0.5).clamp(0.0, 1.0),
        spike_len: arg(args, "spike-len", 20.0).clamp(1.0, 100.0),
        spike_points: arg(args, "spike-points", 4.0).clamp(1.0, 16.0) as u32,
        spike_angle: arg(args, "spike-angle", 15.0).clamp(-1.0, 360.0),
        density: arg(args, "density", 1.0).clamp(0.0, 1.0),
        transparency: arg(args, "transparency", 0.0).clamp(0.0, 1.0),
        random_hue: arg(args, "random-hue", 0.0).clamp(0.0, 1.0),
        random_saturation: arg(args, "random-saturation", 0.0).clamp(0.0, 1.0),
        preserve: arg(args, "preserve-luminosity", 0.0) != 0.0,
        inverse: arg(args, "inverse", 0.0) != 0.0,
        border: arg(args, "border", 0.0) != 0.0,
        color: match arg(args, "color-type", 0.0) as i64 {
            1 => Some(srgb8(args, "fg-color")),
            2 => Some(srgb8(args, "bg-color")),
            _ => None,
        },
        seed: arg(args, "seed", 0.0) as u64,
    };
    planar(move |img, w, h| sparkle_render(&o, img, w, h))
}

// ───────────────────────── Qbist ─────────────────────────

const TRANSFORMS: usize = 36;
const REGISTERS: usize = 6;

#[derive(Clone, Copy, Default)]
struct Step {
    op: usize,
    source: usize,
    control: usize,
    dest: usize,
    used: bool,
}

struct Qbist {
    steps: [Step; TRANSFORMS],
}

fn check_last_modified(q: &mut Qbist, mut p: usize, n: usize) {
    while p > 0 {
        p -= 1;
        if q.steps[p].dest == n {
            q.steps[p].used = true;
            let (s, c) = (q.steps[p].source, q.steps[p].control);
            check_last_modified(q, p, s);
            check_last_modified(q, p, c);
            return;
        }
    }
}

impl Qbist {
    fn new(seed: u64) -> Self {
        let mut r = Rand(seed);
        let mut q = Self { steps: [Step::default(); TRANSFORMS] };
        for s in &mut q.steps {
            // 轉換種類:0 投影、1 平移、2 反向平移、3 / 4 輪換、5 相乘、6 正弦、7 條件、8 補色。
            *s = Step { op: r.below(9), source: r.below(REGISTERS), control: r.below(REGISTERS), dest: r.below(REGISTERS), used: false };
            if matches!(s.op, 3 | 4 | 8) {
                s.control = s.dest;
            }
        }
        check_last_modified(&mut q, TRANSFORMS, 0);
        q
    }

    /// 暫存器 0 的最後值;(u, v) 是 0–1 的位置。
    fn eval(&self, u: f32, v: f32) -> [f32; 3] {
        let mut reg: [[f32; 3]; REGISTERS] = std::array::from_fn(|i| [u, v, i as f32 / REGISTERS as f32]);
        for s in self.steps.iter().filter(|s| s.used) {
            let (a, b) = (reg[s.source], reg[s.control]);
            let zip = |f: &dyn Fn(f32, f32) -> f32| std::array::from_fn(|i| f(a[i], b[i]));
            reg[s.dest] = match s.op {
                0 => {
                    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                    a.map(|x| dot * x)
                }
                1 => zip(&|x, y| if x + y >= 1.0 { x + y - 1.0 } else { x + y }),
                2 => zip(&|x, y| if x - y <= 0.0 { x - y + 1.0 } else { x - y }),
                3 => [a[1], a[2], a[0]],
                4 => [a[2], a[0], a[1]],
                5 => zip(&|x, y| x * y),
                6 => zip(&|x, y| (0.5 + 0.5 * (20.0 * f64::from(x) * f64::from(y)).sin()) as f32),
                7 => if b[0] + b[1] + b[2] > 0.5 { a } else { b },
                _ => a.map(|x| 1.0 - x),
            };
        }
        reg[0]
    }
}

fn qbist(args: &Args) -> TileFn {
    let seed = arg(args, "seed", 0.0) as u64;
    let oversampling = if arg(args, "anti-aliasing", 1.0) != 0.0 { 4 } else { 1 };
    planar(move |img, w, h| {
        let q = Qbist::new(seed);
        img.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, p) in row.iter_mut().enumerate() {
                let mut sum = [0.0f32; 3];
                for yy in 0..oversampling {
                    for xx in 0..oversampling {
                        let at = |c: usize, sub: usize, n: usize| (c * oversampling + sub) as f32 / (n * oversampling) as f32;
                        let c = q.eval(at(x, xx, w), at(y, yy, h));
                        (0..3).for_each(|i| sum[i] += c[i]);
                    }
                }
                let n = (oversampling * oversampling) as f32;
                *p = [0, 1, 2, 3].map(|i| if i == 3 { 255 } else { ((sum[i] / n).clamp(0.0, 1.0) * 255.0 + 0.5) as u8 });
            }
        });
    })
}

pub(super) fn register(r: &mut gimp_engine::ProcedureRegistry) {
    register_layered(r);
    register_curl(r);
    register_bend(r);
    let color = |name: &str, label: &str| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 })), range: None };
    let mut add = |mut info: ProcedureInfo, build: fn(&Args) -> TileFn| {
        info.effect_capable = false;
        r.register(Arc::new(PluginProc { info, build })).expect("unique");
    };
    add(
        info(
            "gimp:sparkle",
            &["Light and Shadow", "Sparkle"],
            vec![
                float_param("lum-threshold", "Luminosity threshold", 0.01, (0.0, 0.1)),
                float_param("flare-inten", "Flare intensity", 0.5, (0.0, 1.0)),
                int_param("spike-len", "Spike length", 20, (1.0, 100.0)),
                int_param("spike-points", "Spike points", 4, (1.0, 16.0)),
                int_param("spike-angle", "Spike angle (-1: random)", 15, (-1.0, 360.0)),
                float_param("density", "Spike density", 1.0, (0.0, 1.0)),
                float_param("transparency", "Transparency", 0.0, (0.0, 1.0)),
                float_param("random-hue", "Random hue", 0.0, (0.0, 1.0)),
                float_param("random-saturation", "Random saturation", 0.0, (0.0, 1.0)),
                bool_param("preserve-luminosity", "Preserve luminosity", false),
                bool_param("inverse", "Inverse", false),
                bool_param("border", "Add border", false),
                int_param("color-type", "Color type", 0, (0.0, 2.0)),
                color("fg-color", "Foreground color"),
                color("bg-color", "Background color"),
                int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0)),
            ],
        ),
        sparkle,
    );
    add(
        info("gimp:qbist", &["Render", "Pattern", "Qbist"], vec![bool_param("anti-aliasing", "Anti-aliasing", true), int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0))]),
        qbist,
    );
}

// ───────────────────────── Van Gogh (LIC) ─────────────────────────

const GRID: i32 = 40;

struct Lic {
    l: f64,
    step: f64,
    cell: f64,
    minv: f64,
    maxv: f64,
    vectors: Vec<[f64; 2]>,
}

impl Lic {
    /// 三角濾波。
    fn filter(&self, u: f64) -> f64 {
        (1.0 - u.abs() / self.l).max(0.0)
    }

    /// Perlin 雜訊的二維版本。
    fn noise(&self, x: f64, y: f64) -> f64 {
        let cubic = |t: f64| {
            let a = t.abs();
            if a < 1.0 { a * a * (2.0 * a - 3.0) + 1.0 } else { 0.0 }
        };
        let (si, sj) = ((x / self.cell).floor() as i32, (y / self.cell).floor() as i32);
        let mut sum = 0.0;
        for i in si..=si + 1 {
            for j in sj..=sj + 1 {
                let (u, v) = ((x - f64::from(i) * self.cell) / self.cell, (y - f64::from(j) * self.cell) / self.cell);
                let g = self.vectors[(i.rem_euclid(GRID) * GRID + j.rem_euclid(GRID)) as usize];
                sum += cubic(u) * cubic(v) * (g[0] * u + g[1] * v);
            }
        }
        sum
    }

    fn lic_noise(&self, x: f64, y: f64, vx: f64, vy: f64) -> f64 {
        let mut f1 = self.filter(-self.l) * self.noise(x + self.l * vx, y + self.l * vy);
        let (mut sum, mut u) = (0.0, -self.l + self.step);
        while u <= self.l {
            let f2 = self.filter(u) * self.noise(x - u * vx, y - u * vy);
            sum += (f1 + f2) * 0.5 * self.step;
            f1 = f2;
            u += self.step;
        }
        ((sum - self.minv) / (self.maxv - self.minv)).clamp(0.0, 1.0) / 2.0 + 0.5
    }

    /// `getpixel`:座標迴繞後做 `gimp_bilinear_rgb`(預乘)。
    fn sample(&self, img: &[[u8; 4]], w: usize, h: usize, u: f64, v: f64) -> [f64; 4] {
        let wrap = |c: f64, n: i64| {
            let c = c as i64;
            if c < 0 { n - (-c % n) } else { c % n }
        };
        let (w, h) = (w as i64, h as i64);
        let (x1, y1) = (wrap(u, w), wrap(v, h));
        // 迴繞的結果可能正好等於寬:圖外是透明(`GEGL_ABYSS_NONE`)。
        let peek = |x: i64, y: i64| if x < w && y < h { img[(y * w + x) as usize].map(|c| f64::from(c) / 255.0) } else { [0.0; 4] };
        let p = [peek(x1, y1), peek((x1 + 1) % w, y1), peek(x1, (y1 + 1) % h), peek((x1 + 1) % w, (y1 + 1) % h)];
        let (fx, fy) = (u.rem_euclid(1.0), v.rem_euclid(1.0));
        let weight = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
        let alpha: f64 = (0..4).map(|k| weight[k] * p[k][3]).sum();
        let mut out = [0.0, 0.0, 0.0, alpha];
        if alpha > 0.0 {
            for i in 0..3 {
                out[i] = (0..4).map(|k| weight[k] * p[k][3] * p[k][i]).sum::<f64>() / alpha;
            }
        }
        out
    }

    fn lic_image(&self, img: &[[u8; 4]], w: usize, h: usize, x: f64, y: f64, vx: f64, vy: f64) -> [f64; 4] {
        let weighted = |u: f64, at: [f64; 4]| {
            let f = self.filter(u);
            at.map(|c| c * f)
        };
        let mut previous = weighted(-self.l, self.sample(img, w, h, x + self.l * vx, y + self.l * vy));
        let (mut sum, mut u) = ([0.0; 4], -self.l + self.step);
        while u <= self.l {
            let next = weighted(u, self.sample(img, w, h, x - u * vx, y - u * vy));
            (0..4).for_each(|i| sum[i] += (previous[i] + next[i]) * 0.5 * self.step);
            previous = next;
            u += self.step;
        }
        sum.map(|c| (c / self.l).clamp(0.0, 1.0))
    }
}

fn hsl([r, g, b]: [f64; 3]) -> [f64; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let h = rgb_to_hsv([r as f32, g as f32, b as f32])[0];
    let s = if max == min { 0.0 } else { (max - min) / if l <= 0.5 { max + min } else { 2.0 - max - min } };
    [f64::from(h), s, l]
}

struct LicOptions {
    channel: usize,
    gradient: bool,
    with_source: bool,
    filter_length: f64,
    noise_magnitude: f64,
    steps: f64,
    min: f64,
    max: f64,
    seed: u64,
}

/// `compute_image`:`field` 是效果圖(可與目標同一張)。
fn lic_render(o: &LicOptions, img: &mut [[u8; 4]], w: usize, h: usize, field: &[[u8; 4]], fw: usize, fh: usize) {
    let mut rand = Rand(o.seed);
    let l = o.filter_length.max(0.1);
    let vectors = (0..GRID * GRID)
        .map(|_| {
            let a = rand.range(0.0, 2.0) * std::f64::consts::PI;
            [a.cos(), a.sin()]
        })
        .collect();
    let lic = Lic { l, step: 2.0 * l / o.steps, cell: o.noise_magnitude, minv: o.min / 10.0, maxv: o.max / 10.0, vectors };
    // 純量場:效果圖的 HSL 分量,加一點亂數避免沒有結構的區域。
    let map: Vec<i64> = field
        .iter()
        .map(|p| {
            let v = hsl([0, 1, 2].map(|i| f64::from(p[i]) / 255.0))[o.channel] * 255.0 + rand.range(-1.0, 1.0);
            v.round_ties_even().clamp(0.0, 255.0) as i64
        })
        .collect();
    let peek = |x: i64, y: i64| map[(y.rem_euclid(fh as i64) * fw as i64 + x.rem_euclid(fw as i64)) as usize];
    let source = img.to_vec();
    img.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let (i, j) = (x as i64, y as i64);
            let dx = peek(i - 1, j - 1) - peek(i + 1, j - 1) + 2 * (peek(i - 1, j) - peek(i + 1, j)) + peek(i - 1, j + 1) - peek(i + 1, j + 1);
            let dy = peek(i - 1, j - 1) + 2 * peek(i, j - 1) + peek(i + 1, j - 1) - peek(i - 1, j + 1) - 2 * peek(i, j + 1) - peek(i + 1, j + 1);
            let (mut vx, mut vy) = (dx as f64, dy as f64);
            if o.gradient {
                (vx, vy) = (vy, -vx);
            }
            let len = vx.hypot(vy);
            if len >= 0.000001 {
                (vx, vy) = (vx / len, vy / len);
            }
            let color = if o.with_source {
                lic.lic_image(&source, w, h, x as f64, y as f64, vx, vy)
            } else {
                let n = lic.lic_noise(x as f64, y as f64, vx, vy);
                source[y * w + x].map(|c| f64::from(c) / 255.0 * n)
            };
            *p = color.map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
    });
}

// ───────────────────────── Depth Merge ─────────────────────────

/// `DepthMerge_executeRegion` 的一個像素;`d1`、`d2` 是深度圖的亮度。
fn depth_merge(c1: [u8; 4], c2: [u8; 4], d1: u8, d2: u8, overlap: f32, offset: f32, scale1: f32, scale2: f32) -> [u8; 4] {
    let inv = 1.0 / (overlap.max(0.001) * 255.0);
    let frac = (0.5 * ((f32::from(d2) * scale2 - (f32::from(d1) * scale1 + offset * 255.0)) * inv + 1.0)).clamp(0.0, 1.0);
    let over = |top: [u8; 4], under: [u8; 4]| {
        let a = u32::from(top[3]);
        [0, 1, 2, 3].map(|i| if i < 3 { a * u32::from(top[i]) + (255 - a) * u32::from(under[i]) } else { a * 255 + (255 - a) * u32::from(under[3]) })
    };
    let (first, second) = (over(c1, c2), over(c2, c1));
    [0, 1, 2, 3].map(|i| {
        let v = (frac * first[i] as f32 + (1.0 - frac) * second[i] as f32) as u32;
        let v = v.min(255 * 255);
        ((v + v / 256 + 1) / 256).min(255) as u8
    })
}

/// 效果圖 / 深度圖等「另一個圖層」的 8 位元像素,位置換到目標圖層座標。
struct Other {
    rect: Rect,
    px: Vec<[u8; 4]>,
}

impl Other {
    fn read(cx: &mut ProcedureContext<'_>, args: &Args, name: &str, target: LayerId) -> Result<Option<Self>> {
        // `LayerId(0)` 是對話框的「None」。
        let Some(Value::Layer(id)) = args.get(name).filter(|v| !matches!(v, Value::Layer(l) if l.0 == 0)) else { return Ok(None) };
        let (origin, offset) = (cx.image.layer_offset(target)?, cx.image.layer_offset(*id)?);
        let local = cx.image.layer_rect(*id)?;
        let buf = cx.image.read_region(*id, local)?;
        let px = decode_bytes(buf.format, &buf.data).into_iter().map(|p| p.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect();
        Ok(Some(Self { rect: Rect::new(local.x + offset.x - origin.x, local.y + offset.y - origin.y, local.w, local.h), px }))
    }

    fn get(&self, x: i32, y: i32) -> [u8; 4] {
        let (u, v) = (x - self.rect.x, y - self.rect.y);
        if u < 0 || v < 0 || u >= self.rect.w as i32 || v >= self.rect.h as i32 {
            return [0; 4];
        }
        self.px[(v as u32 * self.rect.w + u as u32) as usize]
    }
}

/// 要讀其他圖層的外掛:`layers` 依序讀成 [`Other`],交給 `build`(連同目標範圍)。
struct LayeredProc {
    info: ProcedureInfo,
    layers: &'static [&'static str],
    build: fn(&Args, Vec<Option<Other>>, Rect) -> TileFn,
}

impl Procedure for LayeredProc {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn required_input_region(&self, output: Rect, _: &Args) -> Rect {
        output
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
        let bounds = cx.image.layer_rect(layer)?;
        let target = cx.region.map_or(bounds, |r| intersect(r, bounds));
        let others = self.layers.iter().map(|name| Other::read(cx, args, name, layer)).collect::<Result<Vec<_>>>()?;
        let f = (self.build)(args, others, target);
        run_tiles(cx, &self.info, Space::NonLinear, |_| target, f)
    }
}

fn van_gogh(args: &Args, mut others: Vec<Option<Other>>, _: Rect) -> TileFn {
    let choice = |name: &str, default: f64| arg(args, name, default) as i64;
    let o = LicOptions {
        channel: choice("effect-channel", 2.0).clamp(0, 2) as usize,
        gradient: choice("effect-operator", 1.0) == 1,
        with_source: choice("effect-convolve", 1.0) == 1,
        filter_length: arg(args, "filter-length", 5.0).clamp(0.1, 64.0),
        noise_magnitude: arg(args, "noise-magnitude", 2.0).clamp(1.0, 5.0),
        steps: arg(args, "integration-steps", 25.0).clamp(1.0, 40.0),
        min: arg(args, "min-value", -25.0).clamp(-100.0, 0.0),
        max: arg(args, "max-value", 25.0).clamp(0.0, 100.0),
        seed: arg(args, "seed", 0.0) as u64,
    };
    // 沒指定效果圖時用目標自己(GIMP 則什麼都不做)。
    let effect = others.pop().flatten();
    planar(move |img, w, h| match &effect {
        Some(e) => lic_render(&o, img, w, h, &e.px, e.rect.w as usize, e.rect.h as usize),
        None => {
            let field = img.clone();
            lic_render(&o, img, w, h, &field, w, h);
        }
    })
}

fn depth_merge_proc(args: &Args, others: Vec<Option<Other>>, target: Rect) -> TileFn {
    let number = |name: &str, default: f64| arg(args, name, default) as f32;
    let (overlap, offset) = (number("overlap", 0.0).clamp(0.0, 2.0), number("offset", 0.0).clamp(-1.0, 1.0));
    let (scale1, scale2) = (number("scale-1", 1.0).clamp(-1.0, 1.0), number("scale-2", 1.0).clamp(-1.0, 1.0));
    planar(move |img, w, _| {
        for (i, p) in img.iter_mut().enumerate() {
            let (x, y) = (target.x + (i % w) as i32, target.y + (i / w) as i32);
            // 沒指定的來源是不透明黑、深度圖是 0(`DepthMerge_execute`)。
            let source = |k: usize| others[k].as_ref().map_or([0, 0, 0, 255], |o| o.get(x, y));
            let depth = |k: usize| {
                others[k].as_ref().map_or(0, |o| {
                    let c = o.get(x, y);
                    luminance8(c)
                })
            };
            *p = depth_merge(source(0), source(2), depth(1), depth(3), overlap, offset, scale1, scale2);
        }
    })
}

/// babl 的 `Y' u8`:線性亮度再轉回非線性。
fn luminance8(p: [u8; 4]) -> u8 {
    let c = [p[0], p[1], p[2]].map(|v| crate::colorprocs::eotf(f32::from(v) / 255.0));
    (crate::colorprocs::oetf(0.222_488_4 * c[0] + 0.716_903_7 * c[1] + 0.060_607_91 * c[2]) * 255.0 + 0.5) as u8
}

fn register_layered(r: &mut gimp_engine::ProcedureRegistry) {
    // `LayerId(0)` = 對話框的「None」。
    let layer = |name: &str, label: &str| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Layer, default: Some(Value::Layer(LayerId(0))), range: None };
    let mut add = |mut info: ProcedureInfo, layers: &'static [&'static str], build: fn(&Args, Vec<Option<Other>>, Rect) -> TileFn| {
        info.effect_capable = false;
        r.register(Arc::new(LayeredProc { info, layers, build })).expect("unique");
    };
    add(
        info(
            "gimp:van-gogh-lic",
            &["Artistic", "Van Gogh (LIC)"],
            vec![
                int_param("effect-channel", "Effect channel", 2, (0.0, 2.0)),
                int_param("effect-operator", "Effect operator", 1, (0.0, 1.0)),
                int_param("effect-convolve", "Convolve", 1, (0.0, 1.0)),
                layer("effect-image", "Effect image"),
                float_param("filter-length", "Filter length", 5.0, (0.1, 64.0)),
                float_param("noise-magnitude", "Noise magnitude", 2.0, (1.0, 5.0)),
                float_param("integration-steps", "Integration steps", 25.0, (1.0, 40.0)),
                float_param("min-value", "Minimum value", -25.0, (-100.0, 0.0)),
                float_param("max-value", "Maximum value", 25.0, (0.0, 100.0)),
                int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0)),
            ],
        ),
        &["effect-image"],
        van_gogh,
    );
    add(
        info(
            "gimp:depth-merge",
            &["Combine", "Depth Merge"],
            vec![
                layer("source-1", "Source 1"),
                layer("depth-map-1", "Depth map 1"),
                layer("source-2", "Source 2"),
                layer("depth-map-2", "Depth map 2"),
                float_param("overlap", "Overlap", 0.0, (0.0, 2.0)),
                float_param("offset", "Offset", 0.0, (-1.0, 1.0)),
                float_param("scale-1", "Scale 1", 1.0, (-1.0, 1.0)),
                float_param("scale-2", "Scale 2", 1.0, (-1.0, 1.0)),
            ],
        ),
        &["source-1", "depth-map-1", "source-2", "depth-map-2"],
        depth_merge_proc,
    );
}
// ───────────────────────── Page Curl ─────────────────────────
// `plug-ins/pagecurl/pagecurl.c`:`init_calculation`、`do_curl_effect`、`clear_curled_region`。兩個程序由
// `app-core` 的 `Script::PageCurl` 依序套用(捲頁畫在新圖層、原圖層清掉捲起的部分)。

#[derive(Clone, Copy)]
struct Curl {
    w: f64,
    h: f64,
    center: (f64, f64),
    radius: f64,
    right_tangent: (f64, f64),
    diagl: f64,
    diagr: f64,
    diagb: f64,
    diagm: f64,
    /// 0 右下、1 左下、2 左上、3 右上(`CurlEdge` 的值減一)。
    edge: u32,
    horizontal: bool,
}

impl Curl {
    fn new(args: &Args, w: usize, h: usize) -> Self {
        let edge = arg(args, "edge", 0.0).clamp(0.0, 3.0) as u32;
        let horizontal = arg(args, "orientation", 0.0) as i64 == 1;
        let (w, h) = if horizontal { (h as f64, w as f64) } else { (w as f64, h as f64) };
        let alpha = (h / w).atan();
        let beta = alpha / 2.0;
        let k = w / ((std::f64::consts::PI + alpha) * beta.sin() + beta.cos());
        let center = (k * beta.cos(), k * beta.sin());
        let radius = center.1;
        let left = (center.0 - radius * alpha.sin(), center.1 + radius * alpha.cos());
        let v1 = (left.0 - center.0, left.1 - center.1);
        let v2 = (w - center.0, h - center.1);
        let angle = -2.0 * ((v1.0 * v2.0 + v1.1 * v2.1) / (v1.0.hypot(v1.1) * v2.0.hypot(v2.1))).acos();
        let right_tangent = (v1.0 * angle.cos() - v1.1 * angle.sin() + center.0, v1.0 * angle.sin() + v1.1 * angle.cos() + center.1);
        Self {
            w,
            h,
            center,
            radius,
            right_tangent,
            diagl: w / h,
            diagr: (w - right_tangent.0) / (h - right_tangent.1),
            diagb: (right_tangent.1 - left.1) / (right_tangent.0 - left.0),
            diagm: (w - center.0) / h,
            edge,
            horizontal,
        }
    }

    /// 影像座標換到「右下角捲起」的座標。
    fn map(&self, x: usize, y: usize) -> (f64, f64) {
        let (x, y) = (x as f64, y as f64);
        let (right, upper, lower, left) = (matches!(self.edge, 0 | 3), self.edge >= 2, self.edge < 2, matches!(self.edge, 1 | 2));
        if self.horizontal {
            (if lower { y } else { self.w - 1.0 - y }, if left { x } else { self.h - 1.0 - x })
        } else {
            (if right { x } else { self.w - 1.0 - x }, if upper { y } else { self.h - 1.0 - y })
        }
    }

    fn inside_circle(&self, x: f64, y: f64) -> bool {
        (x - self.center.0).powi(2) + (y - self.center.1).powi(2) <= self.radius * self.radius
    }

    fn below_diagb(&self, x: f64, y: f64) -> bool {
        y < self.right_tangent.1 + (x - self.right_tangent.0) * self.diagb
    }

    /// 捲起後露出來的部分(原圖層要清掉)。
    fn curled(&self, x: f64, y: f64) -> bool {
        x > self.w + (y - self.h) * self.diagr || (x > self.w + (y - self.h) * self.diagm && self.below_diagb(x, y) && !self.inside_circle(x, y))
    }
}

fn curl_color(args: &Args, name: &str) -> [f64; 3] {
    match args.get(name) {
        Some(Value::Color(c)) => [c.r, c.g, c.b].map(f64::from),
        _ => [0.0; 3],
    }
}

fn page_curl_layer(args: &Args) -> TileFn {
    let args = args.clone();
    planar(move |img, w, h| {
        let c = Curl::new(&args, w, h);
        let shade = arg(&args, "shade", 1.0) != 0.0;
        let opacity = arg(&args, "opacity", 0.0).clamp(0.0, 1.0);
        let (fg, bg) = (curl_color(&args, "fg-color"), curl_color(&args, "bg-color"));
        // 漸層取樣(RGBA 依序);沒給就是前景 / 背景色。
        let samples: Vec<f64> = match args.get("samples") {
            Some(Value::List(v)) => v.iter().filter_map(|v| if let Value::Float(f) = v { Some(*f) } else { None }).collect(),
            _ => Vec::new(),
        };
        let count = samples.len() / 4;
        let dl = (-c.w, -c.h);
        let dr = (-(c.w - c.right_tangent.0), -(c.h - c.right_tangent.1));
        let dl_mag = dl.0.hypot(dl.1);
        let alpha = ((dl.0 * dr.0 + dl.1 * dr.1) / (dl_mag * dr.0.hypot(dr.1))).acos();
        for (i, p) in img.iter_mut().enumerate() {
            let (x, y) = c.map(i % w, i / w);
            let mut color = [0.0; 4];
            if !(x < c.w + (y - c.h) * c.diagl || c.curled(x, y)) {
                let v = (x - c.w, y - c.h);
                let angle = ((v.0 * dl.0 + v.1 * dl.1) / (v.0.hypot(v.1) * dl_mag)).acos();
                if c.inside_circle(x, y) || c.below_diagb(x, y) {
                    color[3] = if shade { angle / alpha } else { 0.0 };
                } else if count == 0 {
                    let intensity = (std::f64::consts::PI * angle / alpha).sin().powf(1.5);
                    (0..3).for_each(|k| color[k] = intensity * bg[k] + (1.0 - intensity) * fg[k]);
                    color[3] = 1.0 - intensity * (1.0 - opacity);
                } else {
                    let t = angle / alpha + (std::f64::consts::TAU * angle / alpha).sin() * 0.075;
                    let at = ((t * count as f64).max(0.0) as usize).min(count - 1);
                    (0..4).for_each(|k| color[k] = samples[at * 4 + k]);
                    color[3] *= 1.0 - t.clamp(0.0, 1.0) * (1.0 - opacity);
                }
            }
            *p = color.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
    })
}

fn page_curl_clear(args: &Args) -> TileFn {
    let args = args.clone();
    planar(move |img, w, h| {
        let c = Curl::new(&args, w, h);
        for (i, p) in img.iter_mut().enumerate() {
            let (x, y) = c.map(i % w, i / w);
            if c.curled(x, y) {
                p[3] = 0;
            }
        }
    })
}

fn register_curl(r: &mut gimp_engine::ProcedureRegistry) {
    let color = |name: &str, label: &str| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 })), range: None };
    let mut add = |mut info: ProcedureInfo, build: fn(&Args) -> TileFn| {
        info.effect_capable = false;
        r.register(Arc::new(PluginProc { info, build })).expect("unique");
    };
    let shape = || vec![int_param("edge", "Edge", 0, (0.0, 3.0)), int_param("orientation", "Orientation", 0, (0.0, 1.0))];
    let mut params = shape();
    params.extend([bool_param("shade", "Shade under curl", true), float_param("opacity", "Opacity", 0.0, (0.0, 1.0)), color("fg-color", "Foreground color"), color("bg-color", "Background color")]);
    add(info("gimp:page-curl-layer", &["Distorts", "Page Curl Layer"], params), page_curl_layer);
    add(info("gimp:page-curl-clear", &["Distorts", "Page Curl Clear"], shape()), page_curl_clear);
}

// ───────────────────────── Curve Bend ─────────────────────────
// `plug-ins/common/curve-bend.c`:`bender_calculate_curve` / `bender_plot_curve`、`p_vertical_bend`。圖層要先依
// [`curve_bend_extents`] 上下加大(`app-core` 的 `Script::CurveBend`),原內容放在上緣延伸量的位置。
// 未對齊:只有平滑曲線,每條 3 個控制點(左、中、右;GIMP 最多 17 個,另有手繪曲線)。

/// 一條外形線:控制點 `(x, y)`(0–1)的 Catmull-Rom 曲線在寬 `xmax + 1` 上的取樣。
fn bend_curve(ys: [f64; 3], xmax: i32) -> Vec<i32> {
    let points = [(0.0, ys[0]), (0.5, ys[1]), (1.0, ys[2])];
    let (first, last) = ((ys[0] * f64::from(xmax)) as i32, (ys[2] * f64::from(xmax)) as i32);
    let mut curve: Vec<i32> = (0..=xmax).map(|i| if i < xmax / 2 { first } else { last }).collect();
    let at = |i: usize| (points[i].0 * f64::from(xmax), points[i].1 * f64::from(xmax));
    let clamp = |v: f64| (v.round() as i32).clamp(0, xmax);
    for i in 0..points.len() - 1 {
        let p = [at(i.saturating_sub(1)), at(i), at(i + 1), at((i + 2).min(2))];
        let steps = (4 * xmax).max(1);
        for k in 0..=steps {
            let t = f64::from(k) / f64::from(steps);
            let cr = |v: [f64; 4]| 0.5 * ((-v[0] + 3.0 * v[1] - 3.0 * v[2] + v[3]) * t * t * t + (2.0 * v[0] - 5.0 * v[1] + 4.0 * v[2] - v[3]) * t * t + (-v[0] + v[2]) * t + 2.0 * v[1]);
            let (x, y) = (cr(p.map(|q| q.0)), cr(p.map(|q| q.1)));
            curve[clamp(x) as usize] = clamp(y);
        }
    }
    curve
}

struct Bend {
    upper: Vec<i32>,
    lower: Vec<i32>,
    zero: (i32, i32),
    /// 上、下各要加大幾列。
    extend: (i32, i32),
}

impl Bend {
    fn new(args: &Args, width: i32, height: i32) -> Self {
        // GIMP 的 xmax、ymax 都是寬減一。
        let xmax = (width - 1).max(1);
        let curve = |side: &str| bend_curve(["left", "middle", "right"].map(|p| arg(args, &format!("{side}-{p}"), 0.5).clamp(0.0, 1.0)), xmax);
        let (upper, lower) = (curve("upper"), curve("lower"));
        let range = |c: &[i32]| (c.iter().copied().min().unwrap_or(65000), c.iter().copied().max().unwrap_or(0).max(0));
        let ((min_u, max_u), (min_l, max_l)) = (range(&upper), range(&lower));
        let zero = (upper[0].min(upper[xmax as usize]), lower[0].max(lower[xmax as usize]));
        let up = (max_u - zero.0).max(max_l - zero.1 - height);
        let down = (zero.1 - min_l).max(zero.0 - min_u - height);
        Self { upper, lower, zero, extend: (up.max(0), down.max(0)) }
    }

    fn dy(&self, x: i32, height: i32, step: i32) -> i32 {
        let x = x.clamp(0, self.upper.len() as i32 - 1) as usize;
        let (y1, y2) = (f64::from(self.zero.0 - self.upper[x]), f64::from(self.zero.1 - self.lower[x]));
        (y1 + (y2 - y1) / f64::from((height - 1).max(1)) * f64::from(step)).round() as i32
    }
}

/// 彎曲後上、下各多出幾列(`p_upper_curve_extend` / `p_lower_curve_extend`)。
pub(crate) fn bend_extents(args: &Args, width: u32, height: u32) -> (u32, u32) {
    let b = Bend::new(args, width as i32, height as i32);
    (b.extend.0 as u32, b.extend.1 as u32)
}

fn mix_channel(a: u8, b: u8, m: u8) -> u8 {
    ((u32::from(a) * u32::from(m) + u32::from(b) * (255 - u32::from(m))) / 255) as u8
}

/// `p_vertical_bend`:`src` 是 `w × h`,`dst` 是 `w × dh`(起始全透明)。
fn vertical_bend(b: &Bend, src: &[[u8; 4]], w: i32, h: i32, dst: &mut [[u8; 4]], dh: i32, antialias: bool, smoothing: bool) {
    let top = b.extend.0;
    let at = |x: i32, y: i32| (x >= 0 && y >= 0 && x < w && y < dh).then(|| (y * w + x) as usize);
    let put = |dst: &mut [[u8; 4]], x: i32, y: i32, c: [u8; 4]| {
        if let Some(i) = at(x, y) {
            dst[i] = c;
        }
    };
    // `p_put_mix_pixel`:和左鄰的斜率不同時混一點左邊的顏色。
    let put_mix = |dst: &mut [[u8; 4]], x: i32, y: i32, color: [u8; 4], nb: i32, nb2: i32, cur: i32| {
        let mask = if nb != cur {
            255 - 96
        } else if nb2 != cur {
            255 - 48
        } else {
            return put(dst, x, y, color);
        };
        let left = at(x - 1, y).map_or([0; 4], |i| dst[i]);
        if left[3] < 10 {
            return put(dst, x, y, color);
        }
        put(dst, x, y, [mix_channel(color[0], left[0], mask), mix_channel(color[1], left[1], mask), mix_channel(color[2], left[2], mask), color[3]]);
    };
    let mut last = vec![(0, [0u8; 4]); w as usize];
    let mut first = vec![(0, [0u8; 4]); w as usize];
    let (mut diff, mut miny, mut maxy) = (0, 0, 0);
    let (mut nb, mut nb2) = (0, 0);
    let mut mixed = [0u8; 4];
    for x in 0..w {
        for y in 0..h {
            let color = src[(y * w + x) as usize];
            let cur = b.dy(x, h, y);
            let desty = y + top + cur;
            if smoothing && x > 0 {
                nb = b.dy(x - 1, h, y);
                nb2 = if nb == cur && x > 1 { b.dy(x - 2, h, y) } else { nb };
                put_mix(dst, x, desty, color, nb, nb2, cur);
            } else {
                put(dst, x, desty, color);
            }
            if antialias {
                let mut other = desty;
                if y == 0 {
                    first[x as usize] = (cur, color);
                    if x > 0 {
                        let (py, pc) = first[x as usize - 1];
                        mixed = pc;
                        diff = (py - cur).abs() + 1;
                        miny = py.min(cur) - 1;
                        maxy = py.max(cur) + 1;
                        other = h - 1 + top + b.dy(x, h, h - 1);
                    }
                }
                if y == h - 1 {
                    if x > 0 {
                        let (py, pc) = last[x as usize - 1];
                        mixed = pc;
                        diff = (py - cur).abs() + 1;
                        maxy = py.max(cur) + 1;
                        miny = py.min(cur) - 1;
                    }
                    other = top + b.dy(x, h, 0);
                }
                if desty != other {
                    let low = mixed[3].min(20);
                    for dy in 0..diff {
                        let mask = (255.0 * f64::from(dy + 1) / f64::from(diff + 1)) as u8;
                        mixed[3] = mix_channel(color[3], low, mask);
                        let ty = if desty < other { y + top + miny + dy } else { y + top + (maxy - dy) };
                        put(dst, x - 1, ty, mixed);
                    }
                }
            }
            // 和上一列落點差超過一格時補洞。
            let (gap, sign) = if y == 0 {
                diff = 0;
                (0, 1)
            } else {
                mixed = color;
                let d = last[x as usize].0 - cur;
                diff = d.abs();
                (diff, if d < 0 { -1 } else { 1 })
            };
            for dy in 1..=gap {
                let previous = last[x as usize].1;
                if smoothing {
                    let mask = (255.0 * f64::from(dy) / f64::from(gap + 1)) as u64;
                    let (a1, a2) = (u64::from(previous[3]), u64::from(color[3]));
                    let alpha = a1 * mask + a2 * (255 - mask);
                    mixed[3] = (alpha / 255) as u8;
                    if mixed[3] != 0 {
                        for i in 0..3 {
                            mixed[i] = ((a1 * mask * u64::from(previous[i]) + a2 * (255 - mask) * u64::from(color[i])) / alpha) as u8;
                        }
                    }
                    put_mix(dst, x, desty + dy * sign, mixed, nb, nb2, cur);
                } else {
                    mixed = if dy < gap / 2 { color } else { previous };
                    put(dst, x, desty + dy * sign, mixed);
                }
            }
            last[x as usize] = (cur, color);
        }
    }
}

fn curve_bend(args: &Args) -> TileFn {
    let args = args.clone();
    planar(move |img, w, h| {
        let source = (arg(&args, "source-height", h as f64) as usize).clamp(1, h);
        let b = Bend::new(&args, w as i32, source as i32);
        let top = (b.extend.0 as usize).min(h - source);
        let src = img[top * w..(top + source) * w].to_vec();
        img.fill([0; 4]);
        vertical_bend(&b, &src, w as i32, source as i32, img, h as i32, arg(&args, "antialias", 1.0) != 0.0, arg(&args, "smoothing", 1.0) != 0.0);
    })
}

fn register_bend(r: &mut gimp_engine::ProcedureRegistry) {
    let mut params = Vec::new();
    for (side, label) in [("upper", "Upper curve"), ("lower", "Lower curve")] {
        for (p, at) in [("left", "left"), ("middle", "middle"), ("right", "right")] {
            params.push(float_param(&format!("{side}-{p}"), &format!("{label}, {at}"), 0.5, (0.0, 1.0)));
        }
    }
    params.extend([bool_param("smoothing", "Smoothing", true), bool_param("antialias", "Antialiasing", true), int_param("source-height", "Source height", 0, (0.0, 524_288.0))]);
    let mut info = info("gimp:curve-bend", &["Distorts", "Curve Bend Layer"], params);
    info.effect_capable = false;
    r.register(Arc::new(PluginProc { info, build: curve_bend })).expect("unique");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparkle_draws_spikes_from_the_brightest_pixel() {
        let o = Sparkle { lum_threshold: 0.001, flare_inten: 1.0, spike_len: 10.0, spike_points: 4, spike_angle: 0.0, density: 1.0, transparency: 0.0, random_hue: 0.0, random_saturation: 0.0, preserve: false, inverse: false, border: false, color: None, seed: 0 };
        let mut img = vec![[0, 0, 0, 255]; 21 * 21];
        img[10 * 21 + 10] = [255; 4];
        sparkle_render(&o, &mut img, 21, 21);
        assert!(img[10 * 21 + 15][0] > img[5 * 21 + 17][0]);
        assert!(img[10 * 21 + 15][0] > 0);
    }

    #[test]
    fn qbist_marks_only_the_steps_that_reach_register_zero() {
        let q = Qbist::new(1);
        let last = q.steps.iter().rposition(|s| s.dest == 0);
        assert!(q.steps.iter().enumerate().all(|(i, s)| !(s.used && s.dest == 0) || Some(i) <= last));
        if let Some(i) = last {
            assert!(q.steps[i].used);
        }
    }
}
