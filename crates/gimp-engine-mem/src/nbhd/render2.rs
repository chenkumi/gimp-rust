//! GIMP 外掛移植(GPL-3.0-or-later):Sparkle(`plug-ins/common/sparkle.c` 的 `sparkle` / `fspike` / `rpnt`)、
//! Qbist(`plug-ins/common/qbist.c` 的 `create_info` / `optimize` / `qbist`)。
//!
//! 未對齊:GIMP 用沒播種的 `GRand`,本程式用 `seed` 參數的亂數,同一組參數結果固定;Qbist 的圖樣瀏覽
//! (九宮格變化、存讀 `.qbe`)沒做,換圖樣就換 `seed`。

use super::plugins::{planar, PluginProc};
use super::*;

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
