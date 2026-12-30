//! GIMP 外掛移植(GPL-3.0-or-later):CML Explorer(`cml-explorer.c`)、Sphere Designer(`sphere-designer.c`)、Fractal Explorer(`fractal-explorer/`)、IFS Fractal(`ifs-compose/`)、Flame(`flame/`)、Gradient Flare(`gradient-flare/`)、GIMPressionist(`gimpressionist/`)、Curve Bend(`curve-bend.c`)、Map Object(`map-object/`)、Van Gogh LIC(`van-gogh-lic.c`)、Depth Merge(`depth-merge.c`)、Page Curl(`pagecurl.c`)、Sparkle(`plug-ins/common/sparkle.c` 的 `sparkle` / `fspike` / `rpnt`)、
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
    register_cml(r);
    register_sphere(r);
    register_fractal(r);
    register_ifs(r);
    register_flame(r);
    register_gradient_flare(r);
    register_gimpressionist(r);
    register_map_object(r);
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
        let target = cx.region.map_or(bounds, |r| r.intersect(bounds));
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

// ───────────────────────── Map Object ─────────────────────────
// `plug-ins/map-object/map-object-shade.c`(`get_ray_color_plane` / `_sphere` / `_box` / `_cylinder`、`phong_shade`、
// `composite`)、`map-object-apply.c`(`init_compute`)、`map-object-image.c`(`get_image_color`)。
// 未對齊:沒有自適應超取樣(antialiasing)、結果直接寫回圖層(不另開圖層 / 影像)、沒有互動預覽。

type V3 = [f64; 3];
type M3 = [[f64; 3]; 3];
type C4 = [f64; 4];

fn add3(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul3(a: V3, k: f64) -> V3 {
    a.map(|v| v * k)
}
fn dot3(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit3(a: V3) -> V3 {
    let l = dot3(a, a).sqrt();
    if l == 0.0 { a } else { mul3(a, 1.0 / l) }
}

/// `gimp_vector3_rotate`。
fn rotate3(v: V3, [alpha, beta, gamma]: V3) -> V3 {
    let (sx, sy) = (alpha.cos() * v[0] + alpha.sin() * v[1], alpha.cos() * v[1] - alpha.sin() * v[0]);
    let x = beta.cos() * sx + beta.sin() * v[2];
    let z = beta.cos() * v[2] - beta.sin() * sx;
    [x, gamma.cos() * sy + gamma.sin() * z, gamma.cos() * z - gamma.sin() * sy]
}

/// `rotatemat`:以列向量右乘的旋轉矩陣(`M[列][行]`),角度以度計。
fn axis_matrix(degrees: f64, [x, y, z]: V3) -> M3 {
    let (s, c) = degrees.to_radians().sin_cos();
    let k = 1.0 - c;
    [
        [k * x * x + c, k * x * y - z * s, k * z * x + y * s],
        [k * x * y + z * s, k * y * y + c, k * y * z - x * s],
        [k * z * x - y * s, k * y * z + x * s, k * z * z + c],
    ]
}
/// `vecmulmat`。
fn row_mul(v: V3, m: &M3) -> V3 {
    std::array::from_fn(|c| v[0] * m[0][c] + v[1] * m[1][c] + v[2] * m[2][c])
}
fn mat_mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}
fn transposed(m: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| m[j][i]))
}

/// 一張來源圖(8 bit)。
struct Map {
    w: usize,
    h: usize,
    px: Vec<[u8; 4]>,
}

impl Map {
    fn at(&self, x: i64, y: i64) -> C4 {
        let (x, y) = (x.clamp(0, self.w as i64 - 1), y.clamp(0, self.h as i64 - 1));
        self.px[y as usize * self.w + x as usize].map(|v| f64::from(v) / 255.0)
    }

    /// `gimp_bilinear_rgb`(顏色以 alpha 加權)。
    fn bilinear(&self, x: f64, y: f64, corner: (i64, i64), wrap: bool) -> C4 {
        let (fx, fy) = (x.rem_euclid(1.0), y.rem_euclid(1.0));
        let next = |v: i64, n: usize| if wrap { (v + 1) % n as i64 } else { v + 1 };
        let (x2, y2) = (next(corner.0, self.w), next(corner.1, self.h));
        let samples = [(self.at(corner.0, corner.1), (1.0 - fx) * (1.0 - fy)), (self.at(x2, corner.1), fx * (1.0 - fy)), (self.at(corner.0, y2), (1.0 - fx) * fy), (self.at(x2, y2), fx * fy)];
        let alpha: f64 = samples.iter().map(|(c, k)| c[3] * k).sum();
        let mut out = [0.0, 0.0, 0.0, alpha];
        if alpha > 0.0 {
            (0..3).for_each(|i| out[i] = samples.iter().map(|(c, k)| c[i] * c[3] * k).sum::<f64>() / alpha);
        }
        out
    }

    /// 盒面與柱蓋:`u, v` 落在 0–1。
    fn face(&self, u: f64, v: f64) -> C4 {
        let (x, y) = (u * self.w as f64, v * self.h as f64);
        self.bilinear(x, y, (x.floor() as i64, y.floor() as i64), false)
    }
}

struct MapObject {
    kind: i64,
    light_type: i64,
    viewpoint: V3,
    position: V3,
    light: V3,
    light_color: C4,
    ambient: f64,
    diffuse: f64,
    diffuse_ref: f64,
    specular_ref: f64,
    highlight: f64,
    tiled: bool,
    transparent: bool,
    background: C4,
    radius: f64,
    scale: V3,
    cyl_radius: f64,
    cyl_length: f64,
    first: V3,
    second: V3,
    normal: V3,
    rotation: M3,
    bounds: [f64; 4],
}

/// `composite`:`Normal` 把 `b` 疊在 `a` 上;`Behind` 把 `b` 墊在 `a` 下。
fn over(a: C4, b: C4) -> C4 {
    if b[3] == 1.0 {
        return b;
    }
    let k = a[3] * (1.0 - b[3]);
    [a[0] * k + b[0] * b[3], a[1] * k + b[1] * b[3], a[2] * k + b[2] * b[3], k + b[3]]
}
fn behind(a: C4, b: C4) -> C4 {
    if a[3] >= 1.0 {
        return a;
    }
    let k = b[3] * (1.0 - a[3]);
    [b[0] * k + a[0] * a[3], b[1] * k + a[1] * a[3], b[2] * k + a[2] * a[3], k + a[3]]
}

#[derive(Clone, Copy, Default)]
struct Hit {
    t: f64,
    s: V3,
    n: V3,
    u: f64,
    v: f64,
    face: usize,
}

impl MapObject {
    fn new(args: &Args) -> Self {
        let num = |name: &str, default: f64| arg(args, name, default);
        let vec3 = |name: &str, d: V3| [num(&format!("{name}-x"), d[0]), num(&format!("{name}-y"), d[1]), num(&format!("{name}-z"), d[2])];
        let color = |name: &str, d: C4| match args.get(name) {
            Some(Value::Color(c)) => [c.r, c.g, c.b, c.a].map(f64::from),
            _ => d,
        };
        let kind = num("map-type", 0.0) as i64;
        let light_type = num("light-type", 0.0) as i64;
        let angles = vec3("rotation-angle", [0.0; 3]);
        let radians = angles.map(f64::to_radians);
        let (first, second, normal) = match kind {
            1 => (rotate3([0.0, 0.0, -1.0], radians), rotate3([0.0, 1.0, 0.0], radians), [0.0, 0.0, 1.0]),
            0 => {
                let (a, b) = (rotate3([1.0, 0.0, 0.0], radians), rotate3([0.0, 1.0, 0.0], radians));
                let n = cross3(a, b);
                (a, b, if n[2] < 0.0 { mul3(n, -1.0) } else { n })
            }
            _ => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        };
        let mut rotation = axis_matrix(angles[0], [1.0, 0.0, 0.0]);
        rotation = mat_mul(&axis_matrix(angles[1], [0.0, 1.0, 0.0]), &rotation);
        rotation = mat_mul(&axis_matrix(angles[2], [0.0, 0.0, 1.0]), &rotation);
        let transparent = num("transparent-background", 0.0) != 0.0;
        let mut background = color("bg-color", [1.0; 4]);
        background[3] = 1.0;
        let mut o = Self {
            kind,
            light_type,
            viewpoint: vec3("viewpoint", [0.5, 0.5, 2.0]),
            position: vec3("position", [0.5, 0.5, 0.0]),
            light: if light_type == 1 { vec3("light-direction", [-1.0, -1.0, 1.0]) } else { vec3("light-position", [-0.5, -0.5, 2.0]) },
            light_color: color("light-color", [1.0; 4]),
            ambient: num("ambient-intensity", 0.3),
            diffuse: num("diffuse-intensity", 1.0),
            diffuse_ref: num("diffuse-reflectivity", 0.5),
            specular_ref: num("specular-reflectivity", 0.5),
            highlight: num("highlight", 27.0),
            tiled: num("tiled", 0.0) != 0.0,
            transparent,
            background: if transparent { [0.0; 4] } else { background },
            radius: num("sphere-radius", 0.25),
            scale: [num("x-scale", 0.5), num("y-scale", 0.5), num("z-scale", 0.5)],
            cyl_radius: num("cylinder-radius", 0.25),
            cyl_length: num("cylinder-length", 1.0),
            first,
            second,
            normal,
            rotation,
            bounds: [0.0; 4],
        };
        o.bounds = o.bounding_box();
        o
    }

    /// `compute_bounding_box`(只有球用)。
    fn bounding_box(&self) -> [f64; 4] {
        let project = |sign: f64| {
            let p = [self.position[0] + sign * (self.radius + 0.01), self.position[1] + sign * (self.radius + 0.01), self.position[2]];
            let d = unit3(sub3(p, self.viewpoint));
            if d[2] == 0.0 {
                return (p[0], p[1]);
            }
            let t = -self.viewpoint[2] / d[2];
            (self.viewpoint[0] + t * d[0], self.viewpoint[1] + t * d[1])
        };
        let (a, b) = (project(-1.0), project(1.0));
        [a.0, a.1, b.0, b.1]
    }

    /// `phong_shade`,之後夾在 0–1。
    fn shade(&self, pos: V3, normal: V3, color: C4) -> C4 {
        let mut out = color;
        (0..3).for_each(|i| out[i] *= self.ambient);
        let l = unit3(if self.light_type == 0 { sub3(self.light, pos) } else { self.light });
        let nl = 2.0 * dot3(normal, l);
        if nl >= 0.0 {
            let v = unit3(sub3(self.viewpoint, pos));
            let rv = dot3(sub3(mul3(normal, nl), l), v);
            let rv = if rv > 0.0 { rv.powf(self.highlight) } else { 0.0 };
            for i in 0..3 {
                let d = color[i] * self.diffuse_ref * nl + self.light_color[i] * self.specular_ref * rv;
                out[i] += (d * self.diffuse).clamp(0.0, 1.0);
            }
        }
        out.map(|v| v.clamp(0.0, 1.0))
    }

    /// `get_image_color`:回傳顏色與是否落在圖內。
    fn image_color(&self, map: &Map, u: f64, v: f64) -> (C4, bool) {
        let (w, h) = (map.w as i64, map.h as i64);
        let (x, y) = ((u * w as f64 + 0.5).floor() as i64, (v * h as f64 + 0.5).floor() as i64);
        let inside = |x: i64, y: i64| x >= 0 && y >= 0 && x < w && y < h;
        if self.tiled {
            let corner = (x.rem_euclid(w), y.rem_euclid(h));
            return (map.bilinear(u * w as f64, v * h as f64, corner, true), true);
        }
        if !inside(x, y) {
            return (self.background, false);
        }
        if !inside(x + 1, y + 1) {
            return (map.at(x, y), true);
        }
        (map.bilinear(u * w as f64, v * h as f64, (x, y), false), true)
    }

    fn lit(&self) -> bool {
        self.light_type != 2
    }

    fn ray(&self, pos: V3, maps: &[&Map; 9]) -> C4 {
        match self.kind {
            0 => self.plane(pos, maps[0]),
            1 => self.sphere(pos, maps[0]),
            _ => self.solid(pos, maps),
        }
    }

    fn finish(&self, color: C4) -> C4 {
        if !self.transparent && color[3] < 1.0 { behind(color, self.background) } else { color }
    }

    fn plane(&self, pos: V3, map: &Map) -> C4 {
        let mut color = self.background;
        let ray = unit3(sub3(pos, self.viewpoint));
        // t·ray − a·first − b·second = position − viewpoint(Cramer)。
        let (c0, c1, c2) = (ray, mul3(self.first, -1.0), mul3(self.second, -1.0));
        let rhs = sub3(self.position, self.viewpoint);
        let det = dot3(c0, cross3(c1, c2));
        if det != 0.0 {
            let t = dot3(rhs, cross3(c1, c2)) / det;
            if t > 0.0 {
                let u = dot3(c0, cross3(rhs, c2)) / det + 0.5;
                let v = dot3(c0, cross3(c1, rhs)) / det + 0.5;
                let inside;
                (color, inside) = self.image_color(map, u, v);
                if color[3] != 0.0 && inside && self.lit() {
                    color = self.shade(add3(self.viewpoint, mul3(ray, t)), self.normal, color);
                }
            }
        }
        self.finish(color)
    }

    /// `sphere_to_image`。
    fn sphere_uv(&self, n: V3) -> (f64, f64) {
        let alpha = (-dot3(self.second, n)).clamp(-1.0, 1.0).acos();
        let v = alpha / std::f64::consts::PI;
        if v == 0.0 || v == 1.0 {
            return (0.0, v);
        }
        let u = (dot3(self.first, n) / alpha.sin()).clamp(-1.0, 1.0).acos() / std::f64::consts::TAU;
        (if dot3(cross3(self.second, self.first), n) < 0.0 { 1.0 - u } else { u }, v)
    }

    fn sphere(&self, pos: V3, map: &Map) -> C4 {
        let mut color = self.background;
        let [x1, y1, x2, y2] = self.bounds;
        if pos[0] < x1 || pos[0] > x2 || pos[1] < y1 || pos[1] > y2 {
            return color;
        }
        let ray = unit3(sub3(pos, self.viewpoint));
        let t = sub3(self.position, self.viewpoint);
        let (alpha, beta) = (dot3(ray, t), dot3(t, t));
        let tau = alpha * alpha - beta + self.radius * self.radius;
        if tau >= 0.0 {
            let (near, far) = (add3(self.viewpoint, mul3(ray, alpha - tau.sqrt())), add3(self.viewpoint, mul3(ray, alpha + tau.sqrt())));
            let normal = unit3(sub3(near, self.position));
            let (u, v) = self.sphere_uv(normal);
            let inside;
            (color, inside) = self.image_color(map, u, v);
            if color[3] < 1.0 {
                let front = self.shade(near, normal, color);
                let normal = unit3(sub3(far, self.position));
                let (u, v) = self.sphere_uv(normal);
                let (back, _) = self.image_color(map, u, v);
                let back = self.shade(far, mul3(normal, -1.0), back);
                color = over(front, back).map(|v| v.clamp(0.0, 1.0));
            } else if color[3] != 0.0 && inside && self.lit() {
                color = self.shade(near, normal, color);
            }
        }
        self.finish(color)
    }

    /// `intersect_box`。
    fn box_hits(&self, viewp: V3, dir: V3) -> Option<[Hit; 2]> {
        let [sx, sy, sz] = self.scale;
        let mut hits = [Hit { t: 1_000_000.0, ..Hit::default() }; 2];
        let mut count = 0;
        // (繞哪一軸轉 90 度, 寬, 高, 平面位置, 翻 u, 翻 v, 法線)
        type Face = (Option<V3>, f64, f64, f64, bool, bool, V3);
        let x = Some([1.0, 0.0, 0.0]);
        let y = Some([0.0, 1.0, 0.0]);
        let faces: [Face; 6] = [
            (None, sx, sy, sz / 2.0, false, false, [0.0, 0.0, 1.0]),
            (None, sx, sy, -sz / 2.0, true, false, [0.0, 0.0, -1.0]),
            (x, sx, sz, sy / 2.0, false, false, [0.0, -1.0, 0.0]),
            (x, sx, sz, -sy / 2.0, false, true, [0.0, 1.0, 0.0]),
            (y, sz, sy, sx / 2.0, false, false, [1.0, 0.0, 0.0]),
            (y, sz, sy, -sx / 2.0, true, false, [-1.0, 0.0, 0.0]),
        ];
        for (face, (axis, w, h, depth, flip_u, flip_v, n)) in faces.into_iter().enumerate() {
            if count >= 2 {
                break;
            }
            let m = axis.map(|a| axis_matrix(90.0, a));
            let (v, d) = m.as_ref().map_or((viewp, dir), |m| (row_mul(viewp, m), row_mul(dir, m)));
            if d[2] == 0.0 {
                continue;
            }
            let t = (depth - v[2]) / d[2];
            let s = [v[0] + t * d[0], v[1] + t * d[1], depth];
            if s[0].abs() > w / 2.0 || s[1].abs() > h / 2.0 {
                continue;
            }
            let (mut u, mut vv) = ((s[0] + w / 2.0) / w, (s[1] + h / 2.0) / h);
            if flip_u {
                u = 1.0 - u;
            }
            if flip_v {
                vv = 1.0 - vv;
            }
            // GIMP 在右面沒有把交點轉回來;照做。
            let s = match m.as_ref() {
                Some(m) if face != 5 => row_mul(s, &transposed(m)),
                _ => s,
            };
            hits[count] = Hit { t, s, n, u, v: vv, face };
            count += 1;
        }
        if count == 0 {
            return None;
        }
        if hits[0].t > hits[1].t {
            hits.swap(0, 1);
        }
        Some(hits)
    }

    /// `intersect_circle`:柱蓋。
    fn cap_hit(&self, vp: V3, dir: V3, at: f64, hit: &mut Hit) -> bool {
        if dir[1] == 0.0 {
            return false;
        }
        hit.t = (at - vp[1]) / dir[1];
        hit.s = [vp[0] + hit.t * dir[0], at, vp[2] + hit.t * dir[2]];
        let r = self.cyl_radius;
        if hit.s[0].hypot(hit.s[2]) > r {
            return false;
        }
        (hit.u, hit.v) = ((hit.s[0] + r) / (2.0 * r), (hit.s[2] + r) / (2.0 * r));
        true
    }

    /// `intersect_cylinder`。`face`:0 側面、1 底蓋、2 頂蓋(+y)。
    fn cylinder_hits(&self, vp: V3, dir: V3) -> Option<[Hit; 2]> {
        let a = dir[0] * dir[0] + dir[2] * dir[2];
        let b = 2.0 * (vp[0] * dir[0] + vp[2] * dir[2]);
        let c = vp[0] * vp[0] + vp[2] * vp[2] - self.cyl_radius * self.cyl_radius;
        let d = b * b - 4.0 * a * c;
        if d < 0.0 || a == 0.0 {
            return None;
        }
        let e = d.sqrt();
        let (t0, t1) = ((-b + e) / (2.0 * a), (-b - e) / (2.0 * a));
        let l = self.cyl_length / 2.0;
        let mut hits = [Hit { t: t0.min(t1), ..Hit::default() }, Hit { t: t0.max(t1), ..Hit::default() }];
        for hit in &mut hits {
            hit.s = add3(vp, mul3(dir, hit.t));
            hit.n = unit3([hit.s[0], 0.0, hit.s[2]]);
            hit.u = (hit.s[0].atan2(hit.s[2]) + std::f64::consts::PI) / std::f64::consts::TAU;
            hit.v = (hit.s[1] + l) / self.cyl_length;
            if hit.s[1] > l {
                if !self.cap_hit(vp, dir, l, hit) {
                    return None;
                }
                hit.face = 2;
                hit.v = 1.0 - hit.v;
                hit.n = [0.0, 1.0, 0.0];
            } else if hit.s[1] < -l {
                if !self.cap_hit(vp, dir, -l, hit) {
                    return None;
                }
                hit.face = 1;
                hit.n = [0.0, -1.0, 0.0];
            }
        }
        Some(hits)
    }

    /// `get_ray_color_box` / `get_ray_color_cylinder`。`maps`:0 目標、1–6 盒面、7–8 柱蓋(cyl-top、cyl-bottom)。
    fn solid(&self, pos: V3, maps: &[&Map; 9]) -> C4 {
        let vp = sub3(self.viewpoint, self.position);
        let dir = unit3(sub3(sub3(pos, self.position), vp));
        let inverse = transposed(&self.rotation);
        let (lvp, ldir) = (row_mul(vp, &inverse), row_mul(dir, &inverse));
        let boxed = self.kind == 2;
        let hits = if boxed { self.box_hits(lvp, ldir) } else { self.cylinder_hits(lvp, ldir) };
        let Some(mut hits) = hits else {
            let mut color = self.background;
            if self.transparent {
                color[3] = 0.0;
            }
            return color;
        };
        for hit in &mut hits {
            hit.s = add3(row_mul(hit.s, &self.rotation), self.position);
            hit.n = row_mul(hit.n, &self.rotation);
        }
        let sample = |h: &Hit| {
            if boxed {
                maps[1 + h.face].face(h.u, h.v)
            } else if h.face == 0 {
                self.image_color(maps[0], h.u, h.v).0
            } else {
                // `get_cylinder_image_color(face - 1)`:face 1 取 cyl-top、face 2 取 cyl-bottom。
                maps[6 + h.face].face(h.u, h.v)
            }
        };
        let mut color = sample(&hits[0]);
        if color[3] < 1.0 {
            let front = self.shade(hits[0].s, hits[0].n, color);
            let mut back = self.shade(hits[1].s, mul3(hits[1].n, -1.0), sample(&hits[1]));
            if !self.transparent && back[3] < 1.0 {
                back = behind(back, self.background);
            }
            color = over(front, back).map(|v| v.clamp(0.0, 1.0));
        } else if color[3] != 0.0 && self.lit() {
            color = self.shade(hits[0].s, hits[0].n, color);
        }
        color
    }
}

const MAP_FACES: [&str; 8] = ["box-front", "box-back", "box-top", "box-bottom", "box-left", "box-right", "cyl-top", "cyl-bottom"];

fn map_object(args: &Args, others: Vec<Option<Other>>, _: Rect) -> TileFn {
    let o = MapObject::new(args);
    let faces: Vec<Option<Map>> = others.into_iter().map(|f| f.map(|f| Map { w: f.rect.w as usize, h: f.rect.h as usize, px: f.px })).collect();
    planar(move |img, w, h| {
        let source = Map { w, h, px: img.clone() };
        let face = |i: usize| faces[i].as_ref().unwrap_or(&source);
        let maps: [&Map; 9] = std::array::from_fn(|i| if i == 0 { &source } else { face(i - 1) });
        for (i, p) in img.iter_mut().enumerate() {
            let pos = [(i % w) as f64 / w as f64, (i / w) as f64 / h as f64, 0.0];
            *p = o.ray(pos, &maps).map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
    })
}

fn register_map_object(r: &mut gimp_engine::ProcedureRegistry) {
    let color = |name: &str, label: &str| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 })), range: None };
    let mut params = vec![int_param("map-type", "Map to", 0, (0.0, 3.0)), int_param("light-type", "Light source", 0, (0.0, 2.0))];
    for (name, label, d, range) in [
        ("viewpoint", "Viewpoint", [0.5, 0.5, 2.0], (-10.0, 10.0)),
        ("position", "Position", [0.5, 0.5, 0.0], (-1.0, 2.0)),
        ("rotation-angle", "Rotation", [0.0, 0.0, 0.0], (-360.0, 360.0)),
        ("light-position", "Light position", [-0.5, -0.5, 2.0], (-10.0, 10.0)),
        ("light-direction", "Light direction", [-1.0, -1.0, 1.0], (-10.0, 10.0)),
    ] {
        for (axis, v) in ["x", "y", "z"].into_iter().zip(d) {
            params.push(float_param(&format!("{name}-{axis}"), &format!("{label} {}", axis.to_uppercase()), v, range));
        }
    }
    params.extend([
        color("light-color", "Light color"),
        float_param("ambient-intensity", "Ambient intensity", 0.3, (0.0, 1.0)),
        float_param("diffuse-intensity", "Diffuse intensity", 1.0, (0.0, 1.0)),
        float_param("diffuse-reflectivity", "Diffuse reflectivity", 0.5, (0.0, 1.0)),
        float_param("specular-reflectivity", "Specular reflectivity", 0.5, (0.0, 1.0)),
        float_param("highlight", "Highlight", 27.0, (0.0, 1000.0)),
        bool_param("tiled", "Tile source image", false),
        bool_param("transparent-background", "Transparent background", false),
        color("bg-color", "Background color"),
        float_param("sphere-radius", "Sphere radius", 0.25, (0.0, 2.0)),
        float_param("x-scale", "Box X scale", 0.5, (0.0, 5.0)),
        float_param("y-scale", "Box Y scale", 0.5, (0.0, 5.0)),
        float_param("z-scale", "Box Z scale", 0.5, (0.0, 5.0)),
        float_param("cylinder-radius", "Cylinder radius", 0.25, (0.0, 2.0)),
        float_param("cylinder-length", "Cylinder length", 1.0, (0.0, 5.0)),
    ]);
    for (name, label) in MAP_FACES.into_iter().zip(["Front face", "Back face", "Top face", "Bottom face", "Left face", "Right face", "Cylinder top cap", "Cylinder bottom cap"]) {
        params.push(ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Layer, default: Some(Value::Layer(LayerId(0))), range: None });
    }
    let mut info = info("gimp:map-object", &["Map", "Map Object"], params);
    info.effect_capable = false;
    r.register(Arc::new(LayeredProc { info, layers: &MAP_FACES, build: map_object })).expect("unique");
}

// ───────────────────────── CML Explorer ─────────────────────────
// `plug-ins/common/cml-explorer.c`(`CML_main_function`、`CML_compute_next_step`、`CML_next_value`、
// `logistic_function`):一維耦合映射格子,每一列演化一步。
// 未對齊:亂數用本檔的 [`Rand`](GIMP 用 GRand,同一種子圖樣不同)、沒有參數檔存讀與函數圖。

#[derive(Clone, Copy)]
struct Channel {
    function: u32,
    composition: u32,
    arrange: u32,
    cyclic: bool,
    mod_rate: f64,
    env: f64,
    distance: i64,
    channel: f64,
    ranges: i64,
    power: f64,
    k: f64,
    low: f64,
    high: f64,
    mutation_rate: f64,
    mutation: f64,
}

impl Channel {
    /// `VALS` 的預設值(色相、飽和度、明度)。
    const DEFAULTS: [Channel; 3] = [
        Channel { function: 11, composition: 0, arrange: 0, cyclic: true, mod_rate: 0.5, env: 0.7, distance: 2, channel: 0.0, ranges: 1, power: 1.0, k: 1.0, low: 0.0, high: 1.0, mutation_rate: 0.0, mutation: 0.1 },
        Channel { function: 2, composition: 0, arrange: 0, cyclic: false, mod_rate: 0.6, env: 0.1, distance: 2, channel: 0.0, ranges: 1, power: 1.4, k: 0.9, low: 0.0, high: 0.9, mutation_rate: 0.0, mutation: 0.1 },
        Channel { function: 2, composition: 0, arrange: 0, cyclic: false, mod_rate: 0.5, env: 0.2, distance: 2, channel: 0.0, ranges: 1, power: 2.0, k: 1.0, low: 0.0, high: 0.9, mutation_rate: 0.0, mutation: 0.1 },
    ];

    fn new(args: &Args, prefix: &str, d: Channel) -> Self {
        let n = |name: &str, default: f64| arg(args, &format!("{prefix}-{name}"), default);
        Self {
            function: n("function", f64::from(d.function)).clamp(0.0, 12.0) as u32,
            composition: n("composition", f64::from(d.composition)).clamp(0.0, 14.0) as u32,
            arrange: n("arrange", f64::from(d.arrange)).clamp(0.0, 9.0) as u32,
            cyclic: n("cyclic-range", f64::from(u8::from(d.cyclic))) != 0.0,
            mod_rate: n("mod-rate", d.mod_rate),
            env: n("env-sensitivity", d.env),
            distance: (n("diffusion-dist", d.distance as f64) as i64).clamp(2, 10),
            channel: n("ch-sensitivity", d.channel),
            ranges: (n("range-num", d.ranges as f64) as i64).clamp(1, 10),
            power: n("power", d.power),
            k: n("parameter-k", d.k),
            low: n("range-low", d.low),
            high: n("range-high", d.high),
            mutation_rate: n("mutation-rate", d.mutation_rate),
            mutation: n("mutation-dist", d.mutation),
        }
    }

    fn logistic(&self, x: f64, power: f64) -> f64 {
        let n = self.ranges as f64;
        let step = (x * n).trunc();
        let x1 = (x - step / n) * n;
        let k = self.k;
        let base = match self.function {
            0 | 1 => return x,
            2 => return k.clamp(0.0, 1.0),
            3 | 4 => k * (4.0 * x1 * (1.0 - x1)).powf(power),
            5 | 6 => k * x1.powf(power),
            7 | 8 => k * (1.0 - x1.powf(power)),
            9 | 10 => k * 2.0 * if x1 < 0.5 { x1 } else { 1.0 - x1 },
            _ => {
                let pi = std::f64::consts::PI;
                let r = if power > 1.0 { 0.5 * ((pi * (x1 - 0.5).abs() / power).sin() / (pi * 0.5 / power).sin() + 1.0) } else { 0.5 * ((pi * (x1 - 0.5).abs()).sin().powf(power) + 1.0) };
                if x1 < 0.5 { 1.0 - r } else { r }
            }
        };
        // 偶數編號(4、6、8、10、12)是階梯版。
        let result = if self.function.is_multiple_of(2) { (base + step) / n } else { base };
        const D: f64 = 1.0 / 256.0;
        let (max, offset, apply) = match self.composition {
            0 => return result,
            1 => (true, 0.0, true),
            2 => (true, D, true),
            3 => (true, -D, true),
            4 => (false, 0.0, true),
            5 => (false, D, true),
            6 => (false, -D, true),
            7 => (true, D, x < 0.5),
            8 => (true, D, x > 0.5),
            9 => (true, -D, x < 0.5),
            10 => (true, -D, x > 0.5),
            11 => (false, D, x < 0.5),
            12 => (false, D, x > 0.5),
            13 => (false, -D, x < 0.5),
            _ => (false, -D, x > 0.5),
        };
        match (apply, max) {
            (false, _) => result,
            (true, true) => result.max(x + offset),
            (true, false) => result.min(x + offset),
        }
    }

    /// `CML_next_value`。
    fn next(&self, vec: &[f64], pos: usize, c1: f64, c2: f64, aux: f64, rng: &mut Rand) -> f64 {
        let size = vec.len() as i64;
        let at = |i: i64| vec[i.rem_euclid(size) as usize];
        let own = 1.0 - self.env - self.channel;
        let pos = pos as i64;
        // ANTILOG 用 1−x;MULTIPLY 系列用參數的 power,`aux` 是結果的指數。
        let flip = |v: f64| if self.arrange == 2 { 1.0 - v } else { v };
        let multiply = matches!(self.arrange, 6..=8);
        let power = if multiply { self.power } else { aux };
        let logistic = |v: f64| self.logistic(v, power);
        let average = self.arrange == 1;
        let term = |v: f64| if average { v } else { self.env * logistic(flip(v)) };
        let half = self.distance / 2;
        let mut env: f64 = (1..=half).map(|i| term(at(pos + i)) + term(at(pos - i))).sum();
        if self.distance % 2 == 1 {
            env += (term(at(pos + half + 1)) + term(at(pos - half - 1))) / 2.0;
        }
        env /= self.distance as f64;
        let this = vec[pos as usize];
        let channels = self.channel * logistic(flip(c1)) + self.channel * logistic(flip(c2));
        let own_diff = own * logistic(flip(this));
        let by_env = if average { self.env * logistic(env) + channels / 2.0 } else if multiply { (env + channels) / 2.0 } else { env + channels / 2.0 };
        let mut diff = self.mod_rate * (own_diff + by_env);
        if multiply {
            diff = diff.powf(aux);
        }
        let mut value = (1.0 - self.mod_rate) * this + diff;
        if rng.unit() < self.mutation_rate {
            let sign = if rng.unit() < 0.5 { -1.0 } else { 1.0 };
            value += sign * self.mutation * rng.unit();
        }
        if !self.cyclic {
            value.clamp(0.0, 1.0)
        } else if value > 1.0 {
            value - value.trunc()
        } else if value < 0.0 {
            value - value.floor()
        } else {
            value
        }
    }

    fn aux(&self, index: usize, rng: &mut Rand) -> f64 {
        match self.arrange {
            3 => rng.unit() * 10.0,
            5 | 8 => (index as i64 % 511 - 255).abs() as f64 / 256.0,
            4 | 6 => rng.unit(),
            7 => rng.unit() * 2.0,
            9 => {
                if index as i64 % (2 * self.distance) == 0 {
                    rng.unit()
                } else {
                    self.power
                }
            }
            _ => self.power,
        }
    }
}

const CML_PREFIXES: [&str; 3] = ["hue", "sat", "val"];

fn cml(args: &Args) -> TileFn {
    let channels: [Channel; 3] = std::array::from_fn(|i| Channel::new(args, CML_PREFIXES[i], Channel::DEFAULTS[i]));
    let initial = arg(args, "initial-value", 6.0).clamp(0.0, 9.0) as u32;
    let scale = (arg(args, "scale", 1.0) as usize).clamp(1, 10);
    let start = (arg(args, "start-offset", 0.0) as usize).min(100);
    let seed = arg(args, "seed", 0.0) as u64;
    planar(move |img, w, h| {
        let cells = (w - 1) / scale + 1;
        let mut rng = Rand(seed);
        let mut aux: [Vec<f64>; 3] = std::array::from_fn(|_| Vec::with_capacity(cells));
        let mut values: [Vec<f64>; 3] = std::array::from_fn(|_| vec![0.0; cells]);
        for index in 0..cells {
            for c in 0..3 {
                aux[c].push(channels[c].aux(index, &mut rng));
            }
            let shared = match initial {
                0..=2 => Some(0.5 * f64::from(initial)),
                4 => Some((index % 256) as f64 / 256.0),
                5 => Some((index as i64 % 511 - 255).abs() as f64 / 256.0),
                7 | 9 => Some(rng.unit()),
                _ => None,
            };
            for v in &mut values {
                v[index] = match (shared, initial) {
                    (Some(s), _) => s,
                    (None, 3) => 0.0,
                    _ => rng.unit(),
                };
            }
        }
        if initial == 3 {
            for index in 0..cells.min(w / scale) {
                let p = img[index * scale];
                let hsv = rgb_to_hsv([p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0));
                (0..3).for_each(|c| values[c][index] = f64::from(hsv[c]));
            }
        }
        let mut step = |values: &mut [Vec<f64>; 3]| {
            let next: [Vec<f64>; 3] = std::array::from_fn(|c| {
                let (a, b) = (&values[(c + 1) % 3], &values[(c + 2) % 3]);
                (0..cells).map(|i| channels[c].next(&values[c], i, a[i], b[i], aux[c][i], &mut rng)).collect()
            });
            *values = next;
        };
        (0..start).for_each(|_| step(&mut values));
        let keeps = channels.iter().any(|c| c.function == 0);
        for row in (0..h).step_by(scale) {
            step(&mut values);
            for cell in 0..cells {
                // HCANNONIZE 用 254、其餘 255,之後取整。
                let level: [i32; 3] = std::array::from_fn(|c| {
                    let p = &channels[c];
                    ((if c == 0 { 254.0 } else { 255.0 }) * ((p.high - p.low) * values[c][cell] + p.low)) as i32
                });
                let new = level.map(|v| v as f32 / 255.0);
                let rgb = hsv_to_rgb(new);
                for y in row..(row + scale).min(h) {
                    for x in cell * scale..((cell + 1) * scale).min(w) {
                        let p = &mut img[y * w + x];
                        let out = if keeps {
                            let mut hsv = rgb_to_hsv([p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0));
                            (0..3).filter(|&c| channels[c].function != 0).for_each(|c| hsv[c] = new[c]);
                            hsv_to_rgb(hsv)
                        } else {
                            rgb
                        };
                        let o = out.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
                        *p = [o[0], o[1], o[2], 255];
                    }
                }
            }
        }
    })
}

fn register_cml(r: &mut gimp_engine::ProcedureRegistry) {
    let mut params = vec![int_param("initial-value", "Initial value", 6, (0.0, 9.0)), int_param("scale", "Scale", 1, (1.0, 10.0)), int_param("start-offset", "Start offset", 0, (0.0, 100.0)), int_param("seed", "Random seed", 0, (0.0, 2_147_483_647.0))];
    for (prefix, d) in CML_PREFIXES.into_iter().zip(Channel::DEFAULTS) {
        let n = |name: &str| format!("{prefix}-{name}");
        let whole = |name: &str, v: f64, max: f64| int_param(&n(name), name, v as i64, (0.0, max));
        let real = |name: &str, v: f64, max: f64| float_param(&n(name), name, v, (0.0, max));
        params.extend([
            whole("function", f64::from(d.function), 12.0),
            whole("composition", f64::from(d.composition), 14.0),
            whole("arrange", f64::from(d.arrange), 9.0),
            bool_param(&n("cyclic-range"), "cyclic-range", d.cyclic),
            real("mod-rate", d.mod_rate, 1.0),
            real("env-sensitivity", d.env, 1.0),
            whole("diffusion-dist", d.distance as f64, 10.0),
            real("ch-sensitivity", d.channel, 1.0),
            whole("range-num", d.ranges as f64, 10.0),
            real("power", d.power, 10.0),
            real("parameter-k", d.k, 10.0),
            real("range-low", d.low, 1.0),
            real("range-high", d.high, 1.0),
            real("mutation-rate", d.mutation_rate, 1.0),
            real("mutation-dist", d.mutation, 1.0),
        ]);
    }
    let mut info = info("gimp:cml-explorer", &["Render", "Pattern", "CML Explorer"], params);
    info.effect_capable = false;
    r.register(Arc::new(PluginProc { info, build: cml })).expect("unique");
}

// ───────────────────────── Sphere Designer ─────────────────────────
// `plug-ins/common/sphere-designer.c`(`traceray`、`calclight`、`calcphong`、`objcolor`、`objnormal`、各材質與
// `noise3` / `turbulence`、`initworld`、`realrender`)。場景固定是一顆半徑 4 的球加兩盞燈。
// 未對齊:材質最多 3 層(GIMP 20 層);沒有影像 / 反射 / 折射 / 透明 / 煙霧材質、霧、漸層上色、材質的旋轉與平移、
// 設定檔存讀與預覽;雜訊表用本檔的亂數。

/// 單位球面上的隨機梯度與排列(`init`,種子固定)。
struct Noise {
    p: [usize; 514],
    g: [[f64; 3]; 514],
}

impl Noise {
    const B: usize = 256;

    fn new() -> Self {
        let mut rng = Rand(1);
        let mut n = Noise { p: [0; 514], g: [[0.0; 3]; 514] };
        for i in 0..Self::B {
            let (v, s) = loop {
                let v: [f64; 3] = std::array::from_fn(|_| rng.unit() * 2.0 - 1.0);
                let s: f64 = v.iter().map(|c| c * c).sum();
                if s <= 1.0 && s > 0.0 {
                    break (v, s.sqrt());
                }
            };
            n.g[i] = v.map(|c| c / s);
            n.p[i] = i;
        }
        let mut i = Self::B;
        while i > 0 {
            let j = (rng.unit() * Self::B as f64) as usize % Self::B;
            n.p.swap(i % Self::B, j);
            i -= 2;
        }
        for i in 0..Self::B + 2 {
            n.p[Self::B + i] = n.p[i];
            n.g[Self::B + i] = n.g[i];
        }
        n
    }

    fn noise(&self, v: [f64; 3]) -> f64 {
        let split = |x: f64| {
            let t = x + 10000.0;
            let i = t as i64;
            let (b0, r0) = ((i as usize) & (Self::B - 1), t - i as f64);
            (b0, (b0 + 1) & (Self::B - 1), r0, r0 - 1.0)
        };
        let ((bx0, bx1, rx0, rx1), (by0, by1, ry0, ry1), (bz0, bz1, rz0, rz1)) = (split(v[0]), split(v[1]), split(v[2]));
        let (i, j) = (self.p[bx0], self.p[bx1]);
        let (b00, b10, b01, b11) = (self.p[i + by0], self.p[j + by0], self.p[i + by1], self.p[j + by1]);
        let at = |k: usize, x: f64, y: f64, z: f64| x * self.g[k][0] + y * self.g[k][1] + z * self.g[k][2];
        let curve = |t: f64| t * t * (3.0 - 2.0 * t);
        let lerp = |t: f64, a: f64, b: f64| a + t * (b - a);
        let (sx, sy, sz) = (curve(rx0), curve(ry0), curve(rz0));
        let slab = |bz: usize, rz: f64| lerp(sy, lerp(sx, at(b00 + bz, rx0, ry0, rz), at(b10 + bz, rx1, ry0, rz)), lerp(sx, at(b01 + bz, rx0, ry1, rz), at(b11 + bz, rx1, ry1, rz)));
        1.5 * lerp(sz, slab(bz0, rz0), slab(bz1, rz1))
    }

    fn turbulence(&self, point: [f64; 3]) -> f64 {
        let mut p = [point[0] + 123.456, point[1] + 234.567, point[2] + 345.678];
        let (mut t, mut freq) = (0.0, 1.0);
        while freq < 256.0 {
            t += self.noise(p) / freq;
            p = p.map(|c| c * 2.0);
            freq *= 2.0;
        }
        t - 0.3
    }
}

#[derive(Clone, Copy)]
struct Texture {
    /// 1 實色、2 棋盤、3 大理石、4 蜥蜴、5 雜訊、6 木紋、7 螺旋、8 斑點、9 Phong 亮點(0 = 不用)。
    kind: u32,
    bump: bool,
    color1: C4,
    color2: C4,
    scale: f64,
    amount: f64,
    exp: f64,
    turbulence: f64,
}

impl Texture {
    fn color(&self, noise: &Noise, point: V3) -> C4 {
        let mut p = mul3(point, 1.0 / self.scale);
        if self.turbulence != 0.0 {
            p = add3(p, [self.turbulence * noise.turbulence(p); 3]);
        }
        let f = match self.kind {
            2 => {
                let q = p.map(|v| {
                    let v = v * 0.25 + 0.00001;
                    if v < 0.0 { 0.5 - v } else { v }
                });
                let odd = q.iter().filter(|v| v.fract() < 0.5).count() % 2 == 1;
                return if odd { self.color1 } else { self.color2 };
            }
            3 => (p[0] * 4.0).sin() / 2.0 + 0.5,
            4 => p.iter().map(|v| (v * 4.0).sin().abs()).sum::<f64>() / 3.0,
            5 => noise.turbulence(p) * 0.3 + 0.5,
            6 => p[0].abs().fract(),
            7 => (p[0].atan2(p[2]) / std::f64::consts::PI / 2.0 + p[1] + 99999.0).abs().fract(),
            8 => {
                let q = add3(p, [10000.0; 3]);
                let d = sub3(q, q.map(|v| (v + 0.5).trunc()));
                (dot3(d, d).sqrt() * std::f64::consts::PI).cos().clamp(0.0, 1.0)
            }
            _ => return self.color1,
        };
        let f = f.powf(self.exp);
        std::array::from_fn(|i| self.color1[i] * f + self.color2[i] * (1.0 - f))
    }
}

struct SphereScene {
    noise: Noise,
    textures: Vec<Texture>,
    /// (位置, 顏色)。
    lights: [(V3, C4); 2],
}

const SPHERE_RADIUS: f64 = 4.0;

impl SphereScene {
    fn hit(&self, from: V3, to: V3) -> Option<f64> {
        let dir = sub3(to, from);
        let rel = from;
        let (proj, len) = (dot3(dir, rel), dot3(rel, rel));
        let rsq = SPHERE_RADIUS * SPHERE_RADIUS;
        if len >= rsq && proj > 0.0 {
            return None;
        }
        let (linear, constant, quad) = (2.0 * proj, len - rsq, dot3(dir, dir));
        const TOL: f64 = 0.001;
        if (constant / linear).abs() < TOL {
            let t = -linear / quad;
            return (t > TOL).then_some(t);
        }
        let disc = linear * linear - 4.0 * quad * constant;
        if disc < 0.0 {
            return None;
        }
        let (max, min) = ((-linear + disc.sqrt()) / (2.0 * quad), (-linear - disc.sqrt()) / (2.0 * quad));
        if max < TOL { None } else if min < TOL { Some(max) } else { Some(min) }
    }

    fn object_color(&self, p: V3) -> C4 {
        let mut color = [0.0; 4];
        for t in self.textures.iter().filter(|t| !t.bump && t.kind != 9) {
            let c = t.color(&self.noise, p);
            (0..4).for_each(|i| color[i] += c[i] * t.amount);
        }
        color
    }

    fn normal(&self, p: V3) -> V3 {
        // GIMP 的球法線朝內(中心 − 交點)。
        let mut n = unit3(mul3(p, -1.0));
        for t in self.textures.iter().filter(|t| t.bump && !matches!(t.kind, 1 | 2 | 9)) {
            let at = |axis: usize, d: f64| {
                let mut q = p;
                q[axis] += d;
                t.color(&self.noise, q)[0]
            };
            let slope: V3 = std::array::from_fn(|i| at(i, 0.1) - at(i, -0.1));
            let bumped = mul3(unit3(add3(slope, n)), t.amount);
            n = unit3(add3(n, bumped));
        }
        n
    }

    fn light_at(&self, p: V3) -> C4 {
        let surface = self.object_color(p);
        let mut color = [0.0; 4];
        let solid = || self.textures.iter().filter(|t| !t.bump && t.kind != 9);
        // 環境色:每層材質的 ambient 是黑(alpha 1)。
        solid().for_each(|_| color[3] += surface[3]);
        let n = self.normal(p);
        for (at, light) in self.lights {
            let near = add3(mul3(p, 0.9999), mul3(at, 0.0001));
            let b = dot3(unit3(sub3(near, at)), n);
            if b < 0.0 {
                continue;
            }
            for _ in solid() {
                (0..4).for_each(|i| color[i] += surface[i] * light[i] * b);
            }
        }
        color[3] = surface[3];
        color
    }

    fn phong(&self, from: V3, to: V3) -> C4 {
        let mut color = [0.0; 4];
        let dir = unit3(sub3(to, from));
        for (at, light) in self.lights {
            let near = add3(mul3(from, 0.9999), mul3(at, 0.0001));
            if self.hit(near, at).is_some() {
                continue;
            }
            let b = -dot3(unit3(sub3(near, at)), dir);
            for t in self.textures.iter().filter(|t| !t.bump && t.kind == 9) {
                let size = t.scale / 25.0;
                if b < 1.0 - size {
                    continue;
                }
                let k = (b - (1.0 - size)) / size;
                (0..4).for_each(|i| color[i] += t.color1[i] * light[i] * k);
            }
        }
        color
    }

    fn trace(&self, from: V3, to: V3, level: u32, importance: f64) -> C4 {
        if level == 0 || importance < 0.005 {
            return [0.0, 1.0, 0.0, 1.0];
        }
        let Some(t) = self.hit(from, to) else { return [0.0; 4] };
        let p = add3(from, mul3(sub3(to, from), t));
        let mut color = self.light_at(p);
        let ambient = 0.3 * (-t / 40.0).exp();
        let own = self.object_color(p);
        (0..4).for_each(|i| color[i] += own[i] * ambient);
        for texture in self.textures.iter().filter(|t| !t.bump) {
            if texture.kind == 9 {
                let near = add3(mul3(p, 0.9999), mul3(from, 0.0001));
                let v = sub3(from, p);
                let n = self.normal(p);
                // 對法線轉 180 度。
                let mirrored = sub3(mul3(n, 2.0 * dot3(n, v)), v);
                let start = add3(near, mul3(n, -0.0001));
                let mut shine = self.phong(start, add3(unit3(mirrored), p));
                shine[3] = own[3];
                (0..4).for_each(|i| color[i] += shine[i]);
            }
            if color[3] < 1.0 {
                let onward = add3(unit3(sub3(p, from)), p);
                let start = add3(mul3(p, 0.999), mul3(onward, 0.001));
                let k = 1.0 - color[3];
                let behind = self.trace(start, onward, level - 1, importance * k);
                (0..4).for_each(|i| color[i] += behind[i] * k);
            }
        }
        color
    }
}

fn sphere_designer(args: &Args) -> TileFn {
    let color = |name: &str, d: C4| match args.get(name) {
        Some(Value::Color(c)) => [c.r, c.g, c.b, c.a].map(f64::from),
        _ => d,
    };
    let textures = (1..=3)
        .filter_map(|i| {
            let n = |name: &str, d: f64| arg(args, &format!("t{i}-{name}"), d);
            let t = Texture {
                kind: n("type", f64::from(u8::from(i == 1))) as u32,
                bump: n("role", 0.0) != 0.0,
                color1: color(&format!("t{i}-color1"), [1.0; 4]),
                color2: color(&format!("t{i}-color2"), [0.0, 0.0, 0.0, 1.0]),
                scale: n("scale", 1.0).max(0.001),
                amount: n("amount", 1.0),
                exp: n("exp", 1.0),
                turbulence: n("turbulence", 0.0),
            };
            (t.kind != 0 && t.amount > 0.0).then_some(t)
        })
        .collect::<Vec<_>>();
    let light = |i: u32, place: f64, d: C4| {
        let n = |axis: &str, d: f64| arg(args, &format!("light{i}-{axis}"), d);
        ([n("x", place), n("y", place), n("z", -15.0)], color(&format!("light{i}-color"), d))
    };
    let scene = SphereScene { noise: Noise::new(), textures, lights: [light(1, -15.0, [1.0; 4]), light(2, 15.0, [0.0, 0.4, 0.4, 1.0])] };
    planar(move |img, w, h| {
        if scene.textures.is_empty() {
            return;
        }
        let (dw, dh) = ((w - 1).max(1) as f64, (h - 1).max(1) as f64);
        for (i, p) in img.iter_mut().enumerate() {
            let (x, y) = (8.1 * ((i % w) as f64 / dw - 0.5), 8.1 * ((i / w) as f64 / dh - 0.5));
            let c = scene.trace([x, y, -10.0], [x, y, 0.0], 10, 1.0).map(|v| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8);
            let a = f32::from(c[3]) / 255.0;
            *p = std::array::from_fn(|k| (f32::from(c[k]) * a + f32::from(p[k]) * (1.0 - a)) as u8);
        }
    })
}

fn register_sphere(r: &mut gimp_engine::ProcedureRegistry) {
    let color = |name: &str, label: &str, d: [f32; 3]| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(gimp_engine::Rgba { r: d[0], g: d[1], b: d[2], a: 1.0 })), range: None };
    let mut params = Vec::new();
    for i in 1..=3 {
        let n = |name: &str| format!("t{i}-{name}");
        params.extend([
            int_param(&n("type"), "Type", i64::from(i == 1), (0.0, 9.0)),
            int_param(&n("role"), "Used as", 0, (0.0, 1.0)),
            color(&n("color1"), "Color 1", [1.0; 3]),
            color(&n("color2"), "Color 2", [0.0; 3]),
            float_param(&n("scale"), "Scale", 1.0, (0.01, 30.0)),
            float_param(&n("amount"), "Amount", 1.0, (0.0, 1.0)),
            float_param(&n("exp"), "Exponent", 1.0, (0.0, 5.0)),
            float_param(&n("turbulence"), "Turbulence", 0.0, (0.0, 10.0)),
        ]);
    }
    for (i, place, d) in [(1, -15.0, [1.0, 1.0, 1.0]), (2, 15.0, [0.0, 0.4, 0.4])] {
        let n = |name: &str| format!("light{i}-{name}");
        params.extend([
            color(&n("color"), "Color", d),
            float_param(&n("x"), "X", place, (-50.0, 50.0)),
            float_param(&n("y"), "Y", place, (-50.0, 50.0)),
            float_param(&n("z"), "Z", -15.0, (-50.0, 50.0)),
        ]);
    }
    let mut info = info("gimp:sphere-designer", &["Render", "Sphere Designer"], params);
    info.effect_capable = false;
    r.register(Arc::new(PluginProc { info, build: sphere_designer })).expect("unique");
}

// ───────────────────────── Fractal Explorer ─────────────────────────
// `plug-ins/fractal-explorer/fractal-explorer.c`(`explorer_render_row`)、`fractal-explorer-dialogs.c`
// (`make_color_map`)。未對齊:沒有參數檔與預覽介面;漸層模式用傳入的漸層色。

fn fractal_colormap(args: &Args, n: usize) -> Vec<[u8; 3]> {
    if arg(args, "color-mode", 0.0) == 1.0
        && let Some(Value::List(colors)) = args.get("colors")
    {
        let colors: Vec<[u8; 3]> = colors.iter().filter_map(|c| if let Value::Color(c) = c { Some([c.r, c.g, c.b].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)) } else { None }).collect();
        if !colors.is_empty() {
            return (0..n).map(|i| colors[i * colors.len() / n]).collect();
        }
    }
    let channel = |name: &str, mode: f64| {
        (arg(args, &format!("{name}-stretch"), 1.0) * 127.5, arg(args, &format!("{name}-mode"), mode) as i64, arg(args, &format!("{name}-invert"), 0.0) != 0.0)
    };
    let channels = [channel("red", 1.0), channel("green", 1.0), channel("blue", 0.0)];
    (0..n)
        .map(|i| {
            let x = i as f64 * 2.0 / n as f64;
            channels.map(|(stretch, mode, invert)| {
                // `(int) stretch * (…)`:先把 stretch 取整,乘完存成整數。
                let v = match mode {
                    0 => (stretch.trunc() * (1.0 + ((x - 1.0) * std::f64::consts::PI).sin())) as i32,
                    1 => (stretch.trunc() * (1.0 + ((x - 1.0) * std::f64::consts::PI).cos())) as i32,
                    2 => (stretch * x) as i32,
                    _ => 0,
                };
                let v = v.min(255);
                (if invert { 255 - v } else { v }) as u8
            })
        })
        .collect()
}

/// 一個點的 `(疊代次數, 最後的 x, y)`。
fn fractal_orbit(kind: u32, a: f64, b: f64, cx: f64, cy: f64, iterations: u32) -> (u32, f64, f64) {
    let (mut x, mut y) = if kind != 0 { (a, b) } else { (0.0, 0.0) };
    let (mut tx, mut ty) = (x, y);
    let mut xx;
    for counter in 0..iterations {
        let (ox, oy) = (x, y);
        match kind {
            0 => (xx, y) = (x * x - y * y + a, 2.0 * x * y + b),
            1 => (xx, y) = (x * x - y * y + cx, 2.0 * x * y + cy),
            2 | 3 => {
                let positive = if kind == 2 { ox >= 0.0 } else { ox * cy + oy * cx >= 0.0 };
                let s = if positive { -1.0 } else { 1.0 };
                (xx, y) = (ox * cx + s * cx - oy * cy, oy * cx + s * cy + ox * cy);
            }
            4 => {
                xx = ox * ox - oy * oy - 1.0;
                y = ox * oy * 2.0;
                if ox <= 0.0 {
                    xx += cx * ox;
                    y += cy * ox;
                }
            }
            5 => {
                xx = x * x - y * y + tx + cx;
                y = 2.0 * ox * oy + ty + cy;
                (tx, ty) = (tx / 2.0 + xx, ty / 2.0 + y);
            }
            6 => {
                (xx, y) = (x * x - y * y + tx + cx, 2.0 * x * y + ty + cy);
                (tx, ty) = (ox, oy);
            }
            7 => {
                let p = ox - x * x + y * y;
                let q = -(oy * ox);
                let q = q + q + oy;
                (xx, y) = (cx * p - cy * q, cx * q + cy * p);
            }
            _ => {
                (xx, y) = (ox + ox, oy + oy);
                if oy > 0.5 {
                    y -= 1.0;
                } else if ox > 0.5 {
                    xx -= 1.0;
                }
            }
        }
        x = xx;
        if x * x + y * y >= 4.0 {
            return (counter, x, y);
        }
    }
    (iterations, x, y)
}

fn fractal_explorer(args: &Args) -> TileFn {
    let kind = arg(args, "fractal-type", 0.0) as u32;
    let (x0, x1) = (arg(args, "xmin", -2.0), arg(args, "xmax", 2.0));
    let (y0, y1) = (arg(args, "ymin", -1.5), arg(args, "ymax", 1.5));
    let (cx, cy) = (arg(args, "cx", -0.75), arg(args, "cy", -0.2));
    let iterations = (arg(args, "iter", 50.0) as u32).clamp(1, 1000);
    let smooth = arg(args, "use-loglog-smoothing", 0.0) != 0.0;
    let n = (arg(args, "n-colors", 512.0) as usize).clamp(2, 8192);
    let map = fractal_colormap(args, n);
    planar(move |img, w, h| {
        let (dx, dy) = ((x1 - x0) / w as f64, (y1 - y0) / h as f64);
        for (i, p) in img.iter_mut().enumerate() {
            let (a, b) = (x0 + (i % w) as f64 * dx, y0 + (i / w) as f64 * dy);
            let (count, x, y) = fractal_orbit(kind, a, b, cx, cy, iterations);
            let modulus = x * x + y * y;
            let adjust = if smooth && modulus > std::f64::consts::E.powi(2) { (modulus.ln() / 2.0).ln() / std::f64::consts::LN_2 } else { 0.0 };
            let index = ((f64::from(count) - adjust) * (n - 1) as f64 / f64::from(iterations)) as i64;
            let c = map[index.clamp(0, n as i64 - 1) as usize];
            *p = [c[0], c[1], c[2], 255];
        }
    })
}

fn register_fractal(r: &mut gimp_engine::ProcedureRegistry) {
    let mut params = vec![
        int_param("fractal-type", "Fractal type", 0, (0.0, 8.0)),
        float_param("xmin", "Left", -2.0, (-3.0, 3.0)),
        float_param("xmax", "Right", 2.0, (-3.0, 3.0)),
        float_param("ymin", "Top", -1.5, (-2.0, 2.0)),
        float_param("ymax", "Bottom", 1.5, (-2.0, 2.0)),
        int_param("iter", "Iterations", 50, (1.0, 1000.0)),
        float_param("cx", "CX", -0.75, (-2.5, 2.5)),
        float_param("cy", "CY", -0.2, (-2.5, 2.5)),
        int_param("color-mode", "Colors from", 0, (0.0, 1.0)),
        int_param("n-colors", "Number of colors", 512, (2.0, 8192.0)),
        bool_param("use-loglog-smoothing", "Use log log smoothing", false),
    ];
    for (name, label, mode) in [("red", "Red", 1), ("green", "Green", 1), ("blue", "Blue", 0)] {
        params.extend([
            float_param(&format!("{name}-stretch"), &format!("{label} density"), 1.0, (0.0, 1.0)),
            int_param(&format!("{name}-mode"), &format!("{label} function"), mode, (0.0, 2.0)),
            bool_param(&format!("{name}-invert"), &format!("{label} inversion"), false),
        ]);
    }
    let mut info = info("gimp:fractal-explorer", &["Render", "Fractals", "Fractal Explorer"], params);
    info.effect_capable = false;
    r.register(Arc::new(PluginProc { info, build: fractal_explorer })).expect("unique");
}

// ───────────────────────── IFS Fractal ─────────────────────────
// `plug-ins/ifs-compose/ifs-compose-utils.c`(`aff_element_compute_trans`、`aff_element_compute_color_trans`、
// `create_brush`、`ifs_render`)與 `ifs-compose.c` 的 `ifs_compose_set_defaults`。
// 未對齊:沒有拖曳三角形的編輯器(每個元素用數字調整)、元素最多 4 個、只有「簡單」上色(一個目標色);
// 疊代次數預設是像素數但上限一千萬,亂數用本檔的。

/// `[a11, a12, b1, a21, a22, b2]`。
type Aff = [f64; 6];

fn aff_compose(a: Aff, b: Aff) -> Aff {
    [a[0] * b[0] + a[1] * b[3], a[0] * b[1] + a[1] * b[4], a[0] * b[2] + a[1] * b[5] + a[2], a[3] * b[0] + a[4] * b[3], a[3] * b[1] + a[4] * b[4], a[3] * b[2] + a[4] * b[5] + a[5]]
}

struct Element {
    trans: Aff,
    /// 顏色的仿射轉換(3×4)。
    color: [[f64; 4]; 3],
    weight: f64,
}

fn ifs_fractal(args: &Args) -> TileFn {
    let args = args.clone();
    planar(move |img, w, h| {
        let n = |name: &str, d: f64| arg(&args, name, d);
        let aspect = h as f64 / w as f64;
        const SUB: usize = 3;
        let (sw, sh) = (w * SUB, h * SUB);
        let (cx, cy) = (0.5, 0.5 * aspect);
        let places = [(0.3, 0.37, 1.0), (0.7, 0.37, 1.0), (0.5, 0.7, 1.0), (0.5, 0.5, 0.0)];
        let elements: Vec<Element> = places
            .iter()
            .enumerate()
            .filter_map(|(i, &(x, y, prob))| {
                let e = |name: &str, d: f64| n(&format!("e{}-{name}", i + 1), d);
                let prob = e("prob", prob);
                if prob <= 0.0 {
                    return None;
                }
                let (scale, asym) = (e("scale", 0.5), e("asym", 1.0).max(0.001));
                let theta = e("theta", 0.0).to_radians();
                let distort = [asym, e("shear", 0.0), 0.0, 0.0, 1.0 / asym, 0.0];
                let flip = if e("flip", 0.0) != 0.0 { -scale } else { scale };
                let shaped = aff_compose([flip, 0.0, 0.0, 0.0, scale, 0.0], distort);
                let turned = aff_compose([theta.cos(), theta.sin(), 0.0, -theta.sin(), theta.cos(), 0.0], shaped);
                let (fw, size) = (sw as f64, sw as f64);
                let local = aff_compose(turned, [1.0, 0.0, -cx * fw, 0.0, 1.0, -cy * size]);
                let trans = aff_compose([1.0, 0.0, e("x", x) * fw, 0.0, 1.0, e("y", y * aspect) * size], local);
                let target = match args.get(&format!("e{}-color", i + 1)) {
                    Some(Value::Color(c)) => [c.r, c.g, c.b].map(f64::from),
                    _ => [1.0; 3],
                };
                let (hue, value) = (e("hue-scale", 0.5), e("value-scale", 0.5));
                let mag: f64 = target.iter().map(|v| v * v).sum();
                let mut color = [[0.0; 4]; 3];
                for (r, row) in color.iter_mut().enumerate() {
                    if mag != 0.0 {
                        row[..3].fill(target[r] / mag * (value - hue));
                        row[3] = (1.0 - value) * target[r];
                    }
                    row[r] += hue;
                }
                let det = (trans[0] * trans[4] - trans[1] * trans[3]).abs().max(0.01);
                Some(Element { trans, color, weight: det * prob })
            })
            .collect();
        let total: f64 = elements.iter().map(|e| e.weight).sum();
        if elements.is_empty() || total <= 0.0 {
            return;
        }
        // 筆刷:半徑 0.75 × 超取樣的圓點,邊緣抗鋸齒。
        let radius = n("radius", 0.75) * SUB as f64;
        let brush_size = (2.0 * radius).ceil().max(1.0) as usize;
        let offset = 0.5 * (brush_size as f64 - 1.0);
        let brush: Vec<u32> = (0..brush_size * brush_size)
            .map(|i| {
                let d = ((i / brush_size) as f64 - offset).hypot((i % brush_size) as f64 - offset);
                (((radius + 0.5 - d).clamp(0.0, 1.0)) * 255.0) as u32
            })
            .collect();
        let steps = match n("iterations", 0.0) as usize {
            0 => (w * h).min(10_000_000),
            v => v.min(10_000_000),
        };
        let mut rng = Rand(n("seed", 0.0) as u64);
        let (mut mask, mut hits, mut data) = (vec![0u32; sw * sh], vec![0u32; sw * sh], vec![[0u32; 3]; sw * sh]);
        let (mut x, mut y, mut rgb) = (0.0, 0.0, [0.0f64; 3]);
        for step in 0..steps + 50 {
            let mut pick = rng.unit() * total;
            let e = elements.iter().find(|e| { pick -= e.weight; pick <= 0.0 }).unwrap_or(&elements[elements.len() - 1]);
            let t = e.trans;
            (x, y) = (t[0] * x + t[1] * y + t[2], t[3] * x + t[4] * y + t[5]);
            rgb = std::array::from_fn(|r| e.color[r][0] * rgb[0] + e.color[r][1] * rgb[1] + e.color[r][2] * rgb[2] + e.color[r][3]);
            if step < 50 || x < 0.0 || y < 0.0 || x >= sw as f64 || y >= sh as f64 {
                continue;
            }
            let c = rgb.map(|v| (255.0 * v + 0.5).floor());
            if c.iter().any(|&v| !(0.0..=255.0).contains(&v)) {
                continue;
            }
            let (ix, iy) = ((x - offset).floor() as i64, (y - offset).floor() as i64);
            for (i, &pix) in brush.iter().enumerate() {
                let (u, v) = (ix + (i % brush_size) as i64, iy + (i / brush_size) as i64);
                if pix == 0 || u < 0 || v < 0 || u >= sw as i64 || v >= sh as i64 {
                    continue;
                }
                let at = v as usize * sw + u as usize;
                if hits[at] == 255 {
                    continue;
                }
                hits[at] += 1;
                let (old, count) = (mask[at], hits[at]);
                mask[at] = old + pix - old * pix / 255;
                // 新舊顏色在上面的相對機率。
                let keep = u64::from(old) * u64::from(255 * count - pix);
                let add = u64::from(pix) * u64::from((255 - old) * count + old);
                if keep + add > 0 {
                    data[at] = std::array::from_fn(|k| ((keep * u64::from(data[at][k]) + add * c[k] as u64) / (keep + add)) as u32);
                }
            }
        }
        for (i, p) in img.iter_mut().enumerate() {
            let (mut a, mut sum) = (0u32, [0u32; 3]);
            for s in 0..SUB * SUB {
                let at = ((i / w) * SUB + s / SUB) * sw + (i % w) * SUB + s % SUB;
                a += mask[at];
                (0..3).for_each(|k| sum[k] += data[at][k] * mask[at]);
            }
            if a == 0 {
                continue;
            }
            let cover = a as f32 / (SUB * SUB) as f32 / 255.0;
            let under = f32::from(p[3]) / 255.0 * (1.0 - cover);
            let out_a = cover + under;
            for k in 0..3 {
                p[k] = (((sum[k] / a) as f32 * cover + f32::from(p[k]) * under) / out_a + 0.5) as u8;
            }
            p[3] = (out_a * 255.0 + 0.5) as u8;
        }
    })
}

fn register_ifs(r: &mut gimp_engine::ProcedureRegistry) {
    let mut params = Vec::new();
    for (i, (x, y, prob)) in [(1, (0.3, 0.37, 1.0)), (2, (0.7, 0.37, 1.0)), (3, (0.5, 0.7, 1.0)), (4, (0.5, 0.5, 0.0))] {
        let n = |name: &str| format!("e{i}-{name}");
        params.extend([
            float_param(&n("prob"), "Probability", prob, (0.0, 5.0)),
            float_param(&n("x"), "X", x, (-1.0, 2.0)),
            float_param(&n("y"), "Y", y, (-1.0, 2.0)),
            float_param(&n("theta"), "Rotation", 0.0, (-180.0, 180.0)),
            float_param(&n("scale"), "Scaling", 0.5, (0.0, 1.0)),
            float_param(&n("asym"), "Asymmetry", 1.0, (0.1, 5.0)),
            float_param(&n("shear"), "Shear", 0.0, (-5.0, 5.0)),
            bool_param(&n("flip"), "Flip", false),
            ParamSpec { name: n("color"), label: "Color".into(), ty: ParamType::Color, default: Some(Value::Color(gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 })), range: None },
            float_param(&n("hue-scale"), "Scale hue by", 0.5, (0.0, 1.0)),
            float_param(&n("value-scale"), "Scale value by", 0.5, (0.0, 1.0)),
        ]);
    }
    params.extend([float_param("radius", "Spot radius", 0.75, (0.0, 5.0)), int_param("iterations", "Iterations", 0, (0.0, 10_000_000.0)), int_param("seed", "Random seed", 0, (0.0, 2_147_483_647.0))]);
    let mut info = info("gimp:ifs-compose", &["Render", "Fractals", "IFS Fractal"], params);
    info.effect_capable = false;
    r.register(Arc::new(PluginProc { info, build: ifs_fractal })).expect("unique");
}

// ───────────────────────── Flame ─────────────────────────
// `plug-ins/flame/libifs.c`(`iterate`、`random_control_point`)、`rect.c`(`render_rectangle`)、`flame.c` 的預設值。
// 未對齊:只做隨機控制點會用到的 0–6 號變形(GIMP 有 29 種)、色表只用目前的漸層(沒有內建色表與取自圖層)、
// 沒有編輯 / 突變介面與參數檔;亂數用本檔的,同一種子圖樣與 GIMP 不同。

#[derive(Clone, Copy, Default)]
struct FlameXform {
    /// 仿射係數 `c[j][k]`(GIMP 的排法)。
    c: [[f64; 2]; 3],
    variation: usize,
    color: f64,
}

/// `random_control_point`:2–5 個轉換,變形固定一種或各自隨機。
fn flame_control_point(rng: &mut Rand, variation: i64) -> Vec<FlameXform> {
    fn pick<T: Copy>(rng: &mut Rand, v: &[T]) -> T {
        v[((rng.unit() * v.len() as f64) as usize).min(v.len() - 1)]
    }
    let count = pick(rng, &[2, 2, 2, 3, 3, 3, 4, 4, 5]);
    // −2 = 隨機(可能混合);≥0 = 指定。
    let chosen = if variation < 0 { pick(rng, &[-1, -1, -1, 0, 0, 0, 0, 1, 1, 1, 2, 2, 2, 3, 3, 4, 4, 5]) } else { variation };
    (0..count)
        .map(|i| {
            let mut c = [[0.0; 2]; 3];
            c.iter_mut().flatten().for_each(|v| *v = rng.unit() * 2.0 - 1.0);
            let variation = if chosen >= 0 { chosen as usize } else { pick(rng, &[0, 0, 0, 1, 1, 1, 2, 2, 2, 3, 3, 4, 4, 5, 5]) };
            FlameXform { c, variation, color: f64::from(u8::from(i == 0)) }
        })
        .collect()
}

fn flame_vary(variation: usize, tx: f64, ty: f64) -> (f64, f64) {
    const EPS: f64 = 1e-10;
    let angle = || if tx.abs() > EPS || ty.abs() > EPS { tx.atan2(ty) } else { 0.0 };
    let turned = |a: f64| {
        let (s, c) = a.sin_cos();
        (s * tx - c * ty, c * tx + s * ty)
    };
    match variation {
        1 => (tx.sin(), ty.sin()),
        2 => {
            let r2 = tx * tx + ty * ty + 1e-6;
            (tx / r2, ty / r2)
        }
        3 => turned(tx * tx + ty * ty),
        4 => turned(angle()),
        5 => (angle() / std::f64::consts::PI, tx.hypot(ty) - 1.0),
        6 => (if tx < 0.0 { tx * 2.0 } else { tx }, if ty < 0.0 { ty / 2.0 } else { ty }),
        _ => (tx, ty),
    }
}

fn flame(args: &Args) -> TileFn {
    let args = args.clone();
    planar(move |img, w, h| {
        let n = |name: &str, d: f64| arg(&args, name, d);
        let mut rng = Rand(n("seed", 0.0) as u64);
        let xforms = flame_control_point(&mut rng, n("variation", -1.0) as i64);
        let palette: Vec<[f64; 3]> = match args.get("colors") {
            Some(Value::List(v)) => v.iter().filter_map(|c| if let Value::Color(c) = c { Some([c.r, c.g, c.b].map(f64::from)) } else { None }).collect(),
            _ => Vec::new(),
        };
        let white = 200.0;
        let cmap: Vec<[f64; 4]> = (0..256)
            .map(|j| {
                let c = if palette.is_empty() { [j as f64 / 255.0; 3] } else { palette[j * palette.len() / 256] };
                [(c[0] * white).trunc(), (c[1] * white).trunc(), (c[2] * white).trunc(), white]
            })
            .collect();
        let over = (n("spatial-oversample", 2.0) as usize).clamp(1, 4);
        let mut filter_width = (2.0 * 2.5 * over as f64 * n("spatial-filter-radius", 0.75)) as usize;
        if (filter_width ^ over) & 1 == 1 {
            filter_width += 1;
        }
        let filter_width = filter_width.max(1);
        let mut filter: Vec<f64> = (0..filter_width * filter_width)
            .map(|i| {
                let at = |v: usize| ((2.0 * v as f64 + 1.0) / filter_width as f64 - 1.0) * 2.5;
                let (a, b) = (at(i % filter_width), at(i / filter_width));
                (-2.0 * (a * a + b * b)).exp()
            })
            .collect();
        let sum: f64 = filter.iter().sum();
        filter.iter_mut().for_each(|v| *v /= sum);
        let gutter = filter_width.saturating_sub(over) / 2;
        let (gw, gh) = (over * w + 2 * gutter, over * h + 2 * gutter);
        let zoom = 2f64.powf(n("zoom", 0.0));
        let density = n("sample-density", 5.0) * zoom * zoom;
        let ppu = n("pixels-per-unit", 100.0) * zoom;
        let border = gutter as f64 / (over as f64 * ppu);
        let (left, top) = (n("x", 0.0) - w as f64 / ppu / 2.0 - border, n("y", 0.0) - h as f64 / ppu / 2.0 - border);
        let (span_x, span_y) = (w as f64 / ppu + 2.0 * border, h as f64 / ppu + 2.0 * border);
        let mut buckets = vec![[0.0f64; 4]; gw * gh];
        // 樣本數上限避免超大影像卡住。
        let samples = ((density * (gw * gh) as f64 / (over * over) as f64) as usize).min(60_000_000);
        let mut done = 0;
        while done < samples {
            let mut p = [rng.unit() * 2.0 - 1.0, rng.unit() * 2.0 - 1.0, rng.unit()];
            for i in -15i32..10_000 {
                let f = &xforms[((rng.unit() * xforms.len() as f64) as usize).min(xforms.len() - 1)];
                p[2] = (p[2] + f.color) / 2.0;
                let tx = f.c[0][0] * p[0] + f.c[1][0] * p[1] + f.c[2][0];
                let ty = f.c[0][1] * p[0] + f.c[1][1] * p[1] + f.c[2][1];
                (p[0], p[1]) = flame_vary(f.variation, tx, ty);
                // 發散就重新起點。
                if !(p[0].abs() < 1e10 && p[1].abs() < 1e10) {
                    p = [rng.unit() * 2.0 - 1.0, rng.unit() * 2.0 - 1.0, p[2]];
                }
                if i < 0 {
                    continue;
                }
                let (u, v) = (((p[0] - left) / span_x * gw as f64), ((p[1] - top) / span_y * gh as f64));
                if u >= 0.0 && v >= 0.0 && u < gw as f64 && v < gh as f64 {
                    let c = cmap[((p[2] * 256.0) as usize).min(255)];
                    let b = &mut buckets[v as usize * gw + u as usize];
                    (0..4).for_each(|k| b[k] += c[k]);
                }
            }
            done += 10_000;
        }
        let prefilter = f64::from(1u32 << 26);
        let (contrast, brightness) = (n("contrast", 1.0), n("brightness", 1.0));
        let k1 = contrast * brightness * prefilter * 268.0 / 256.0;
        let area = (w * h) as f64 / (ppu * ppu);
        let k2 = (over * over) as f64 / (contrast * area * white * density);
        for b in &mut buckets {
            if b[3] != 0.0 {
                let ls = k1 * (1.0 + b[3] * k2).ln() / b[3];
                b.iter_mut().for_each(|v| *v = (*v * ls + 0.5).floor());
            }
        }
        let gamma = 1.0 / n("gamma", 2.0);
        for (i, px) in img.iter_mut().enumerate() {
            let (x, y) = ((i % w) * over, (i / w) * over);
            let mut t = [0.0f64; 4];
            for (k, weight) in filter.iter().enumerate() {
                let at = (x + k % filter_width).min(gw - 1) + (y + k / filter_width).min(gh - 1) * gw;
                (0..4).for_each(|c| t[c] += weight * buckets[at][c]);
            }
            *px = t.map(|v| (256.0 * (v / prefilter).powf(gamma) + 0.5).clamp(0.0, 255.0) as u8);
        }
    })
}

fn register_flame(r: &mut gimp_engine::ProcedureRegistry) {
    let params = vec![
        int_param("variation", "Variation", -1, (-1.0, 6.0)),
        int_param("seed", "Random seed", 0, (0.0, 2_147_483_647.0)),
        float_param("brightness", "Brightness", 1.0, (0.0, 5.0)),
        float_param("contrast", "Contrast", 1.0, (0.0, 5.0)),
        float_param("gamma", "Gamma", 2.0, (1.0, 5.0)),
        float_param("sample-density", "Sample density", 5.0, (0.1, 20.0)),
        int_param("spatial-oversample", "Spatial oversample", 2, (1.0, 4.0)),
        float_param("spatial-filter-radius", "Spatial filter radius", 0.75, (0.0, 4.0)),
        float_param("zoom", "Zoom", 0.0, (-4.0, 4.0)),
        float_param("x", "X", 0.0, (-2.0, 2.0)),
        float_param("y", "Y", 0.0, (-2.0, 2.0)),
        float_param("pixels-per-unit", "Pixels per unit", 100.0, (10.0, 2000.0)),
    ];
    let mut info = info("gimp:flame", &["Render", "Fractals", "Flame"], params);
    info.effect_capable = false;
    r.register(Arc::new(PluginProc { info, build: flame })).expect("unique");
}

// ───────────────────────── Gradient Flare ─────────────────────────
// `plug-ins/gradient-flare/gradient-flare.c`(`calc_init_params`、`calc_sample_one_gradient`、`calc_place_sflare`、
// `calc_glow_pix`、`calc_rays_pix`、`calc_sflare_pix`、`calc_paint_func`)。光暈定義與漸層是 GIMP 隨附的資料檔
// (`gflare/`,取自 `plug-ins/gradient-flare/flares` 與 `data/gradients`,GPL-3.0-or-later)。
// 未對齊:沒有光暈編輯器(只能選內建的光暈)、沒有自適應超取樣與預覽;`%random` 漸層與第二光斑的位置用本檔亂數。

const GFLARES: [(&str, &str); 7] = [
    ("Default", include_str!("gflare/Default")),
    ("Bright Star", include_str!("gflare/Bright_Star")),
    ("Classic", include_str!("gflare/Classic")),
    ("Distant Sun", include_str!("gflare/Distant_Sun")),
    ("GFlare 101", include_str!("gflare/GFlare_101")),
    ("GFlare 102", include_str!("gflare/GFlare_102")),
    ("Hidden Planet", include_str!("gflare/Hidden_Planet")),
];

const GFLARE_GRADIENTS: [&str; 13] = [
    include_str!("gflare/Flare_Glow_Angular_1.ggr"),
    include_str!("gflare/Flare_Glow_Radial_1.ggr"),
    include_str!("gflare/Flare_Glow_Radial_2.ggr"),
    include_str!("gflare/Flare_Glow_Radial_3.ggr"),
    include_str!("gflare/Flare_Glow_Radial_4.ggr"),
    include_str!("gflare/Flare_Radial_101.ggr"),
    include_str!("gflare/Flare_Radial_102.ggr"),
    include_str!("gflare/Flare_Radial_103.ggr"),
    include_str!("gflare/Flare_Rays_Radial_1.ggr"),
    include_str!("gflare/Flare_Rays_Radial_2.ggr"),
    include_str!("gflare/Flare_Rays_Size_1.ggr"),
    include_str!("gflare/Flare_Sizefac_101.ggr"),
    include_str!("gflare/Radial_Glow_1.ggr"),
];

const GFLARE_SAMPLES: usize = 360;
type Ramp = Vec<[u8; 4]>;

/// `gradient_get_values` + 色相旋轉 + 轉灰階。
fn gflare_ramp(name: &str, hue: f64, gray: bool, rng: &mut Rand) -> Ramp {
    let blend = |to: [u8; 4]| -> Ramp { (0..GFLARE_SAMPLES).map(|i| std::array::from_fn(|c| { let x = i as f64 / GFLARE_SAMPLES as f64; (255.0 * (1.0 - x) + f64::from(to[c]) * x) as u8 })).collect() };
    let mut ramp = match name {
        "%white" => blend([255; 4]),
        "%white_grad" => blend([255, 255, 255, 0]),
        "%red_grad" => blend([255, 0, 0, 0]),
        "%blue_grad" => blend([0, 0, 255, 0]),
        "%yellow_grad" => blend([255, 255, 0, 0]),
        "%random" => (0..GFLARE_SAMPLES).map(|_| { let v = (rng.unit() * 256.0) as u8; [v, v, v, 255] }).collect(),
        _ => {
            let found = GFLARE_GRADIENTS.iter().filter_map(|t| gimp_engine::Gradient::parse_ggr(t, "flare").ok()).find(|g| g.name == name);
            let black = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
            let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
            (0..GFLARE_SAMPLES)
                .map(|i| found.as_ref().map_or([255; 4], |g| {
                    let c = g.color_at(i as f64 / (GFLARE_SAMPLES - 1) as f64, false, black, white);
                    [c.r, c.g, c.b, c.a].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
                }))
                .collect()
        }
    };
    let turn = ((hue / 360.0 * 256.0) as i64).rem_euclid(256);
    if turn > 0 {
        for p in &mut ramp {
            let mut hsv = rgb_to_hsv([p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0));
            hsv[0] = (hsv[0] + turn as f32 / 255.0) % 1.0;
            let rgb = hsv_to_rgb(hsv).map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            p[..3].copy_from_slice(&rgb);
        }
    }
    if gray {
        for p in &mut ramp {
            p[0] = (0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2]) + 0.5) as u8;
        }
    }
    ramp
}

/// `calc_get_gradient`。
fn gflare_sample(ramp: &[[u8; 4]], pos: f64) -> [u8; 4] {
    if !(0.0001..=1.0).contains(&pos) {
        return [0; 4];
    }
    let p = pos * (GFLARE_SAMPLES as f64 - 1.0001);
    let (i, f) = (p as usize, p.fract());
    std::array::from_fn(|c| (f64::from(ramp[i][c]) * (1.0 - f) + f64::from(ramp[i + 1][c]) * f) as u8)
}

/// `calc_paint_func` + `calc_combine`。`mode`:0 Normal、1 Addition、2 Overlay、3 Screen。
fn gflare_paint(under: [u8; 4], top: [u8; 4], opacity: u32, mode: u8) -> [u8; 4] {
    if top[3] == 0 || opacity == 0 {
        return under;
    }
    let screen = |a: u8, b: u8| 255 - (u32::from(255 - a) * u32::from(255 - b)) / 255;
    let s: [u8; 4] = match mode {
        0 => top,
        _ => std::array::from_fn(|i| {
            if i == 3 {
                return under[3].min(top[3]);
            }
            let (a, b) = (under[i], top[i]);
            match mode {
                1 => a.saturating_add(b),
                2 => ((screen(a, b) * u32::from(a) + u32::from(a) * u32::from(b) / 255 * u32::from(255 - a)) / 255) as u8,
                _ => screen(a, b) as u8,
            }
        }),
    };
    let (a1, a2) = (f64::from(under[3]) / 255.0, f64::from(s[3]) * f64::from(opacity) / 65025.0);
    let out = a1 + (1.0 - a1) * a2;
    let ratio = if out != 0.0 { a2 / out } else { 0.0 };
    std::array::from_fn(|i| if i == 3 { (out * 255.0) as u8 } else { (f64::from(under[i]) * (1.0 - ratio) + f64::from(s[i]) * ratio) as u8 })
}

struct Flare {
    opacity: [u32; 3],
    mode: [u8; 3],
    glow: [Ramp; 3],
    rays: [Ramp; 3],
    sflare: Ramp,
    glow_radius: f64,
    glow_rotation: f64,
    rays_radius: f64,
    rays_rotation: f64,
    spikes: f64,
    thinness: f64,
    /// (x, y, 半徑)。
    spots: Vec<(f64, f64, f64)>,
    sflare_rotation: f64,
    polygon: Option<f64>,
    center: (f64, f64),
    vangle: f64,
}

impl Flare {
    #[allow(clippy::too_many_arguments)]
    fn new(text: &str, center: (f64, f64), radius: f64, rotation: f64, hue: f64, vangle: f64, vlength: f64) -> Option<Self> {
        let mut words = text.lines().skip(1).flat_map(str::split_whitespace);
        let mut word = || words.next();
        let mut opacity = [0; 3];
        let mut mode = [0; 3];
        for i in 0..3 {
            opacity[i] = (word()?.parse::<f64>().ok()? * 255.0 / 100.0) as u32;
            mode[i] = match word()? {
                "ADDITION" => 1,
                "OVERLAY" => 2,
                "SCREEN" => 3,
                _ => 0,
            };
        }
        let mut words_of = |n: usize| (0..n).map(|_| word().map(|w| w.replace("\\040", " "))).collect::<Option<Vec<_>>>();
        // 依序:發光(3 漸層、大小、旋轉、色相)、放射(同上 + 尖數、粗細)、第二光斑(3 漸層、大小、色相、旋轉、形狀、邊數、種子)。
        let glow = words_of(6)?;
        let rays = words_of(8)?;
        let spot = words_of(9)?;
        let number = |s: &str| s.parse::<f64>().unwrap_or(0.0);
        let seed = number(&spot[8]) as u64;
        let mut rng = Rand(seed);
        let ramps = |names: &[String], rng: &mut Rand| -> [Ramp; 3] { [gflare_ramp(&names[0], hue + number(&names[5]), false, rng), gflare_ramp(&names[1], 0.0, false, rng), gflare_ramp(&names[2], 0.0, true, rng)] };
        let glow_ramps = ramps(&glow, &mut rng);
        let rays_ramps = ramps(&rays, &mut rng);
        let sflare = gflare_ramp(&spot[0], hue + number(&spot[4]), false, &mut rng);
        let size = gflare_ramp(&spot[1], 0.0, true, &mut rng);
        let probability = gflare_ramp(&spot[2], 0.0, true, &mut rng);
        let mut cumulative = 0.0;
        let total: f64 = probability.iter().map(|p| f64::from(p[0])).sum::<f64>().max(1.0);
        let chance: Vec<f64> = probability.iter().map(|p| { cumulative += f64::from(p[0]); cumulative / total }).collect();
        let vangle = vangle.to_radians();
        let spot_radius = radius * number(&spot[3]) / 100.0;
        let length = radius * vlength / 100.0;
        let spots = (0..30)
            .map(|_| {
                let at = chance.iter().position(|&c| c >= rng.unit()).unwrap_or(GFLARE_SAMPLES - 1);
                let pos = (at as f64 - GFLARE_SAMPLES as f64 / 2.0) / GFLARE_SAMPLES as f64;
                (center.0 + vangle.cos() * length * pos, center.1 - vangle.sin() * length * pos, (f64::from(size[at][0]) / 255.0).powi(5) * spot_radius)
            })
            .collect();
        let sides = number(&spot[7]);
        Some(Self {
            opacity,
            mode,
            glow: glow_ramps,
            rays: rays_ramps,
            sflare,
            glow_radius: radius * number(&glow[3]) / 100.0,
            glow_rotation: (rotation + number(&glow[4])).to_radians(),
            rays_radius: radius * number(&rays[3]) / 100.0,
            rays_rotation: (rotation + number(&rays[4])).to_radians(),
            spikes: number(&rays[6]).max(1.0),
            thinness: (number(&rays[7]) / 100.0).ln() / 0.8f64.ln(),
            spots,
            sflare_rotation: (rotation + number(&spot[5])).to_radians(),
            polygon: (spot[6] == "POLYGON").then(|| std::f64::consts::TAU / (2.0 * sides.max(1.0))),
            center,
            vangle,
        })
    }

    fn pixel(&self, x: f64, y: f64, mut out: [u8; 4]) -> [u8; 4] {
        let (dx, dy) = (x - self.center.0, y - self.center.1);
        let distance = dx.hypot(dy);
        let angle_at = |turn: f64| (((-dy).atan2(dx) + turn) / std::f64::consts::TAU).rem_euclid(1.0);
        let product = |a: u8, b: u8| (u32::from(a) * u32::from(b) / 255) as u8;
        if distance <= self.glow_radius + 0.1 {
            let angle = angle_at(self.glow_rotation);
            let radius = distance / self.glow_radius / (f64::from(gflare_sample(&self.glow[2], angle)[0]) / 255.0 + 0.0001);
            if (0.0..=1.0).contains(&radius) {
                let (r, a) = (gflare_sample(&self.glow[0], radius), gflare_sample(&self.glow[1], angle));
                out = gflare_paint(out, std::array::from_fn(|i| product(r[i], a[i])), self.opacity[0], self.mode[0]);
            }
        }
        if distance <= self.rays_radius + 0.1 {
            let angle = angle_at(self.rays_rotation);
            let half = 1.0 / (2.0 * self.spikes);
            let spike = angle - angle % (half * 2.0) + half;
            let fraction = (angle - spike) / half;
            let intensity = (1.0 - fraction.abs()).max(0.0).powf(self.thinness);
            let radius = distance / self.rays_radius / (f64::from(gflare_sample(&self.rays[2], spike)[0]) / 255.0 + 0.0001);
            if (0.0..=1.0).contains(&radius) {
                let (r, a) = (gflare_sample(&self.rays[0], radius), gflare_sample(&self.rays[1], spike));
                let mut ray: [u8; 4] = std::array::from_fn(|i| product(r[i], a[i]));
                ray[3] = (intensity * f64::from(r[3]) * f64::from(a[3]) / 255.0) as u8;
                out = gflare_paint(out, ray, self.opacity[1], self.mode[1]);
            }
        }
        for &(sx, sy, size) in &self.spots {
            let (dx, dy) = (x - sx, y - sy);
            if dx.abs() > size + 1.0 || dy.abs() > size + 1.0 {
                continue;
            }
            let mut radius = dx.hypot(dy) / size;
            if let Some(half) = self.polygon {
                let angle = (-dy).atan2(dx) - self.vangle + self.sflare_rotation;
                radius *= (angle.rem_euclid(half * 2.0) - half).cos() / half.cos();
            }
            if (0.0..=1.0).contains(&radius) {
                out = gflare_paint(out, gflare_sample(&self.sflare, radius), self.opacity[2], self.mode[2]);
            }
        }
        out
    }
}

fn gradient_flare(args: &Args) -> TileFn {
    let args = args.clone();
    planar(move |img, w, h| {
        let n = |name: &str, d: f64| arg(&args, name, d);
        let text = GFLARES[(n("gflare", 0.0) as usize).min(GFLARES.len() - 1)].1;
        let center = (n("center-x", 50.0) / 100.0 * w as f64, n("center-y", 50.0) / 100.0 * h as f64);
        let Some(flare) = Flare::new(text, center, n("radius", 100.0), n("rotation", 0.0), n("hue", 0.0), n("vector-angle", 60.0), n("vector-length", 400.0)) else { return };
        for (i, p) in img.iter_mut().enumerate() {
            *p = flare.pixel((i % w) as f64, (i / w) as f64, *p);
        }
    })
}

fn register_gradient_flare(r: &mut gimp_engine::ProcedureRegistry) {
    let params = vec![
        int_param("gflare", "Flare", 0, (0.0, (GFLARES.len() - 1) as f64)),
        float_param("center-x", "Center X (%)", 50.0, (-100.0, 200.0)),
        float_param("center-y", "Center Y (%)", 50.0, (-100.0, 200.0)),
        float_param("radius", "Radius", 100.0, (1.0, 2000.0)),
        float_param("rotation", "Rotation", 0.0, (0.0, 360.0)),
        float_param("hue", "Hue rotation", 0.0, (0.0, 360.0)),
        float_param("vector-angle", "Vector angle", 60.0, (0.0, 360.0)),
        float_param("vector-length", "Vector length", 400.0, (0.0, 1000.0)),
    ];
    let mut info = info("gimp:gradient-flare", &["Light and Shadow", "Gradient Flare"], params);
    info.effect_capable = false;
    r.register(Arc::new(PluginProc { info, build: gradient_flare })).expect("unique");
}

// ───────────────────────── GIMPressionist ─────────────────────────
// `plug-ins/gimpressionist/repaint.c`(`repaint`、`choose_best_brush`、`apply_brush`)、`ppmtool.c`(`get_rgb`、`resize`、
// `free_rotate`、`autocrop`)、`globals.c` 的預設值。筆刷與紙張是 GIMP 隨附的 PGM(`gimpressionist/`,GPL-3.0-or-later)。
// 未對齊:只帶 6 支灰階筆刷與 5 種紙張;方向 / 大小沒有「流動」與「手動」;沒有陰影、彩色筆刷、可拼貼、預設組與預覽;
// 亂數用本檔的。

const GP_BRUSHES: [&[u8]; 6] = [
    include_bytes!("gimpressionist/defaultbrush.pgm"),
    include_bytes!("gimpressionist/paintbrush01.pgm"),
    include_bytes!("gimpressionist/chalk01.pgm"),
    include_bytes!("gimpressionist/crayon01.pgm"),
    include_bytes!("gimpressionist/splat1.pgm"),
    include_bytes!("gimpressionist/spunge01.pgm"),
];
const GP_PAPERS: [&[u8]; 5] = [
    include_bytes!("gimpressionist/defaultpaper.pgm"),
    include_bytes!("gimpressionist/canvas2.pgm"),
    include_bytes!("gimpressionist/burlap.pgm"),
    include_bytes!("gimpressionist/marble.pgm"),
    include_bytes!("gimpressionist/bricks.pgm"),
];

#[derive(Clone)]
struct Gray {
    w: usize,
    h: usize,
    v: Vec<u8>,
}

impl Gray {
    /// P5 PGM。
    fn parse(data: &[u8]) -> Self {
        let mut at = 0;
        let mut words = Vec::new();
        while words.len() < 4 && at < data.len() {
            if data[at] == b'#' {
                while at < data.len() && data[at] != b'\n' {
                    at += 1;
                }
            } else if data[at].is_ascii_whitespace() {
                at += 1;
            } else {
                let start = at;
                while at < data.len() && !data[at].is_ascii_whitespace() {
                    at += 1;
                }
                words.push(std::str::from_utf8(&data[start..at]).unwrap_or(""));
            }
        }
        let size = |i: usize| words.get(i).and_then(|s| s.parse::<usize>().ok()).unwrap_or(1).max(1);
        let (w, h) = (size(1), size(2));
        let mut v = data.get(at + 1..).unwrap_or(&[]).to_vec();
        v.resize(w * h, 0);
        Self { w, h, v }
    }

    /// `get_rgb`:雙線性,負座標為 0。
    fn at(&self, x: f64, y: f64) -> u8 {
        if x < 0.0 || y < 0.0 {
            return 0;
        }
        let (x, y) = (x.min((self.w - 1) as f64), y.min((self.h - 1) as f64));
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = (x.fract(), y.fract());
        let p = |x: usize, y: usize| f64::from(self.v[y.min(self.h - 1) * self.w + x.min(self.w - 1)]);
        (p(ix, iy) * (1.0 - fx) * (1.0 - fy) + p(ix + 1, iy) * fx * (1.0 - fy) + p(ix, iy + 1) * (1.0 - fx) * fy + p(ix + 1, iy + 1) * fx * fy) as u8
    }

    fn resize(&self, w: usize, h: usize) -> Self {
        let (w, h) = (w.max(1), h.max(1));
        let (xs, ys) = (self.w as f64 / w as f64, self.h as f64 / h as f64);
        let v = (0..w * h).map(|i| self.at((i % w) as f64 * xs, (i / w) as f64 * ys)).collect();
        Self { w, h, v }
    }

    /// `free_rotate`:繞中心轉 `degrees`,尺寸不變。
    fn rotate(&self, degrees: f64) -> Self {
        let turn = degrees.to_radians();
        let (cx, cy) = (self.w as f64 / 2.0, self.h as f64 / 2.0);
        let v = (0..self.w * self.h)
            .map(|i| {
                let (dx, dy) = ((i % self.w) as f64 - cx, (i / self.w) as f64 - cy);
                let (r, d) = (dx.hypot(dy), dy.atan2(dx) - turn);
                self.at(cx + d.cos() * r, cy + d.sin() * r)
            })
            .collect();
        Self { w: self.w, h: self.h, v }
    }

    /// 裁到非零範圍,四周留 1px。
    fn autocrop(&self) -> Self {
        let used: Vec<(usize, usize)> = (0..self.v.len()).filter(|&i| self.v[i] != 0).map(|i| (i % self.w, i / self.w)).collect();
        if used.is_empty() {
            return Self { w: 1, h: 1, v: vec![0] };
        }
        let lx = used.iter().map(|p| p.0).min().unwrap_or(0).saturating_sub(1);
        let ly = used.iter().map(|p| p.1).min().unwrap_or(0).saturating_sub(1);
        let hx = (used.iter().map(|p| p.0).max().unwrap_or(0) + 2).min(self.w);
        let hy = (used.iter().map(|p| p.1).max().unwrap_or(0) + 2).min(self.h);
        let v = (ly..hy).flat_map(|y| self.v[y * self.w + lx..y * self.w + hx].iter().copied()).collect();
        Self { w: hx - lx, h: hy - ly, v }
    }
}

fn gimpressionist(args: &Args) -> TileFn {
    let args = args.clone();
    planar(move |img, w, h| {
        let n = |name: &str, d: f64| arg(&args, name, d);
        let mut rng = Rand(n("seed", 0.0) as u64);
        let orient_num = (n("orient-num", 4.0) as usize).clamp(1, 30);
        let size_num = (n("size-num", 1.0) as usize).clamp(1, 30);
        let (first, last) = (n("size-first", 10.0).max(1.0), n("size-last", 20.0).max(1.0));

        // 筆刷組。
        let mut base = Gray::parse(GP_BRUSHES[(n("brush", 0.0) as usize).min(GP_BRUSHES.len() - 1)]);
        base = base.resize(base.w, (base.h as f64 * 10f64.powf(n("brush-aspect", 0.0))) as usize);
        let scale = last / base.w.max(base.h) as f64;
        let gamma = n("brush-gamma", 1.0).max(0.01);
        base.v.iter_mut().for_each(|v| *v = ((f64::from(*v) / 255.0).powf(gamma) * 255.0 + 0.5) as u8);
        base = base.resize((base.w as f64 * scale) as usize, (base.h as f64 * scale) as usize);
        let side = 1 + ((base.w * base.w + base.h * base.h) as f64).sqrt() as usize;
        let mut square = Gray { w: side, h: side, v: vec![0; side * side] };
        let (ox, oy) = ((side - base.w) / 2, (side - base.h) / 2);
        for y in 0..base.h {
            square.v[(y + oy) * side + ox..][..base.w].copy_from_slice(&base.v[y * base.w..][..base.w]);
        }
        let brushes: Vec<Gray> = (0..size_num * orient_num)
            .map(|b| {
                let (i, j) = (b / orient_num, b % orient_num);
                let sv = if size_num > 1 { i as f64 / (size_num - 1) as f64 } else { 1.0 };
                let turned = square.rotate(n("orient-first", 0.0) + j as f64 * n("orient-last", 60.0) / orient_num as f64);
                let factor = (sv * first + (1.0 - sv) * last) / last;
                turned.resize((side as f64 * factor) as usize, (side as f64 * factor) as usize).autocrop()
            })
            .collect();
        let sums: Vec<f64> = brushes.iter().map(|b| b.v.iter().map(|&v| f64::from(v)).sum::<f64>().max(1.0)).collect();
        let (bw, bh) = brushes.iter().fold((1, 1), |m, b| (m.0.max(b.w), m.1.max(b.h)));

        // 四周加一圈(`general_paint_edges`)。
        let (pw, ph) = (w + 2 * bw, h + 2 * bh);
        let source: Vec<[u8; 4]> = (0..pw * ph).map(|i| img[(i / pw).saturating_sub(bh).min(h - 1) * w + (i % pw).saturating_sub(bw).min(w - 1)]).collect();
        let paper = Gray::parse(GP_PAPERS[(n("paper", 0.0) as usize).min(GP_PAPERS.len() - 1)]);
        let paper_scale = n("paper-scale", 30.0).max(1.0) / 100.0;
        let paper = paper.resize((paper.w as f64 * paper_scale) as usize, (paper.h as f64 * paper_scale) as usize);
        let background = n("background", 1.0) as i64;
        let solid = srgb_bytes(&args, "color");
        let mut out: Vec<[f64; 3]> = (0..pw * ph)
            .map(|i| match background {
                0 => solid,
                2 => [f64::from(paper.v[(i / pw) % paper.h * paper.w + (i % pw) % paper.w]); 3],
                3 => [255.0; 3],
                _ => [0, 1, 2].map(|c| f64::from(source[i][c])),
            })
            .collect();
        // 透明度(255 − alpha);透明背景一開始全透明。
        let mut clear: Vec<f64> = source.iter().map(|p| if background == 3 { 255.0 } else { 255.0 - f64::from(p[3]) }).collect();

        let gray = |x: usize, y: usize| {
            let p = source[y * pw + x];
            (usize::from(p[0]) + usize::from(p[1]) + usize::from(p[2])) / 3
        };
        let (cx, cy) = ((pw / 2) as f64, (ph / 2) as f64);
        let longest = cx.hypot(cy).max(1.0);
        // 依位置決定的方向 / 大小(0–255)。`None` = 隨機或自適應。
        let field = |kind: i64, x: usize, y: usize| -> Option<usize> {
            let (dx, dy) = (cx - x as f64, cy - y as f64);
            match kind {
                0 => Some(gray(x, y)),
                1 => Some((dx.hypot(dy) * 255.0 / longest) as usize),
                3 => Some(((std::f64::consts::PI + dy.atan2(dx)) * 255.0 / std::f64::consts::TAU) as usize),
                5 => {
                    let p = source[y * pw + x];
                    Some((rgb_to_hsv([p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0))[0] * 255.0) as usize)
                }
                _ => None,
            }
        };
        let (orient_type, size_type) = (n("orient-type", 0.0) as i64, n("size-type", 0.0) as i64);
        let even = n("placement", 0.0) as i64 == 1;
        let density = n("density", 20.0).max(1.0) / if even { 3.0 } else { 1.0 };
        let columns = ((pw as f64 * density / bw as f64) as usize).max(1);
        let rows = ((ph as f64 * density / bh as f64) as usize).max(1);
        let count = if even { columns * rows } else { ((pw * ph / (bw * bh)) as f64 * density) as usize }.clamp(1, 400_000);
        let mut order: Vec<usize> = (0..count).collect();
        if even {
            for j in 0..count {
                let a = ((rng.unit() * count as f64) as usize).min(count - 1);
                order.swap(j, a);
            }
        }
        let centred = n("placement-center", 0.0) != 0.0;
        let edge = 1.0 - n("dark-edge", 0.1);
        let relief = n("brush-relief", 12.0) / 100.0;
        let noise = n("color-noise", 0.0);
        for &k in &order {
            let (mut tx, mut ty) = if even {
                ((bw / 2) as f64 + (k % columns) as f64 * bw as f64 / density, (bh / 2) as f64 + (k / columns) as f64 * bh as f64 / density)
            } else {
                ((bw / 2) as f64 + rng.unit() * (pw - bw) as f64, (bh / 2) as f64 + rng.unit() * (ph - bh) as f64)
            };
            if centred {
                let z = rng.unit() * 0.75;
                tx = tx * (1.0 - z) + cx * z;
                ty = ty * (1.0 - z) + cy * z;
            }
            let (tx, ty) = (tx as usize, ty as usize);
            if tx < bw / 2 || ty < bh / 2 || tx + bw / 2 >= pw || ty + bh / 2 >= ph || source[ty * pw + tx][3] < 127 {
                continue;
            }
            let (left, top) = (tx - bw / 2, ty - bh / 2);
            let pick = |num: usize, value: Option<usize>| value.map(|v| (num * v / 256).min(num - 1));
            let on = if orient_type == 2 { Some(((rng.unit() * orient_num as f64) as usize).min(orient_num - 1)) } else { pick(orient_num, field(orient_type, tx, ty)) };
            let sn = if size_type == 2 { Some(((rng.unit() * size_num as f64) as usize).min(size_num - 1)) } else { pick(size_num, field(size_type, tx, ty)) };
            // 筆刷覆蓋範圍內的加權平均色。
            let average = |b: usize| {
                let brush = &brushes[b];
                let mut sum = [0.0; 3];
                for (i, &v) in brush.v.iter().enumerate().filter(|(_, v)| **v != 0) {
                    let p = source[(top + i / brush.w).min(ph - 1) * pw + (left + i % brush.w).min(pw - 1)];
                    (0..3).for_each(|c| sum[c] += f64::from(p[c]) * f64::from(v) / 255.0);
                }
                sum.map(|s| s * 255.0 / sums[b])
            };
            let chosen = match (sn, on) {
                (Some(s), Some(o)) => s * orient_num + o,
                // `choose_best_brush`:與自身平均色差異最小的筆刷。
                _ => (0..brushes.len())
                    .filter(|b| sn.is_none_or(|s| b / orient_num == s) && on.is_none_or(|o| b % orient_num == o))
                    .map(|b| {
                        let (brush, mean) = (&brushes[b], average(b));
                        let mut dev = 0.0;
                        for (i, &v) in brush.v.iter().enumerate().filter(|(_, v)| **v != 0) {
                            let p = source[(top + i / brush.w).min(ph - 1) * pw + (left + i % brush.w).min(pw - 1)];
                            dev += (0..3).map(|c| (f64::from(p[c]) - mean[c]).abs()).sum::<f64>() * f64::from(v) / 255.0;
                        }
                        (dev / sums[b], b)
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map_or(0, |b| b.1),
            };
            let brush = &brushes[chosen];
            let mut color = if n("color-type", 0.0) as i64 == 1 {
                let p = source[(top + brush.h / 2).min(ph - 1) * pw + (left + brush.w / 2).min(pw - 1)];
                [0, 1, 2].map(|c| f64::from(p[c]))
            } else {
                average(chosen)
            };
            if noise > 0.0 {
                color.iter_mut().for_each(|c| *c = (*c + rng.unit() * noise - noise / 2.0).clamp(0.0, 255.0));
            }
            for (i, &v) in brush.v.iter().enumerate().filter(|(_, v)| **v != 0) {
                let (x, y) = (i % brush.w, i / brush.w);
                if left + x >= pw || top + y >= ph {
                    continue;
                }
                let at = (top + y) * pw + left + x;
                let a = f64::from(v) / 255.0;
                let keep = (1.0 - a) * edge;
                (0..3).for_each(|c| out[at][c] = out[at][c] * keep + color[c] * a);
                clear[at] *= keep;
                let lift = f64::from(v) * relief;
                if x > 0 && y > 0 && lift >= 0.001 {
                    let lift = lift.min(255.0);
                    out[at].iter_mut().for_each(|c| *c = (*c * (255.0 - lift) + 255.0 * lift) / 255.0);
                }
            }
        }
        let paper_relief = n("paper-relief", 0.0) / 100.0;
        for (i, p) in img.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            let at = (y + bh) * pw + x + bw;
            let mut color = out[at];
            if paper_relief > 0.001 {
                let tone = |x: usize, y: usize| f64::from(paper.v[(y % paper.h) * paper.w + x % paper.w]);
                let lift = (tone(x, y) - tone(x + 1, y + 1)) / -2.0 * paper_relief;
                let v = (lift.abs() / 128.0).clamp(0.0, 1.0);
                color = color.map(|c| if lift <= 0.0 { c * (1.0 - v) } else { c * (1.0 - v) + 255.0 * v });
            }
            let [r, g, b] = color.map(|c| c.clamp(0.0, 255.0) as u8);
            *p = [r, g, b, (255.0 - clear[at]).clamp(0.0, 255.0) as u8];
        }
    })
}

fn register_gimpressionist(r: &mut gimp_engine::ProcedureRegistry) {
    let color = ParamSpec { name: "color".into(), label: "Background color".into(), ty: ParamType::Color, default: Some(Value::Color(gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 })), range: None };
    let params = vec![
        int_param("brush", "Brush", 0, (0.0, (GP_BRUSHES.len() - 1) as f64)),
        float_param("brush-aspect", "Brush aspect ratio", 0.0, (-1.0, 1.0)),
        float_param("brush-gamma", "Brush gamma", 1.0, (0.5, 3.0)),
        float_param("brush-relief", "Brush relief", 12.0, (0.0, 100.0)),
        float_param("density", "Stroke density", 20.0, (1.0, 50.0)),
        int_param("orient-num", "Directions", 4, (1.0, 30.0)),
        float_param("orient-first", "Start angle", 0.0, (0.0, 360.0)),
        float_param("orient-last", "Angle span", 60.0, (0.0, 360.0)),
        int_param("orient-type", "Orientation", 0, (0.0, 6.0)),
        int_param("size-num", "Sizes", 1, (1.0, 30.0)),
        float_param("size-first", "Minimum size", 10.0, (1.0, 360.0)),
        float_param("size-last", "Maximum size", 20.0, (1.0, 360.0)),
        int_param("size-type", "Size mode", 0, (0.0, 6.0)),
        int_param("placement", "Placement", 0, (0.0, 1.0)),
        bool_param("placement-center", "Centre strokes", false),
        float_param("dark-edge", "Edge darken", 0.1, (0.0, 1.0)),
        int_param("color-type", "Color from", 0, (0.0, 1.0)),
        float_param("color-noise", "Color noise", 0.0, (0.0, 100.0)),
        int_param("background", "Background", 1, (0.0, 3.0)),
        color,
        int_param("paper", "Paper", 0, (0.0, (GP_PAPERS.len() - 1) as f64)),
        float_param("paper-scale", "Paper scale", 30.0, (3.0, 150.0)),
        float_param("paper-relief", "Paper relief", 0.0, (0.0, 100.0)),
        int_param("seed", "Random seed", 0, (0.0, 2_147_483_647.0)),
    ];
    let mut info = info("gimp:gimpressionist", &["Artistic", "GIMPressionist"], params);
    info.effect_capable = false;
    r.register(Arc::new(PluginProc { info, build: gimpressionist })).expect("unique");
}

fn srgb_bytes(args: &Args, name: &str) -> [f64; 3] {
    match args.get(name) {
        Some(Value::Color(c)) => [c.r, c.g, c.b].map(|v| (f64::from(v).clamp(0.0, 1.0) * 255.0).round()),
        _ => [255.0; 3],
    }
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
