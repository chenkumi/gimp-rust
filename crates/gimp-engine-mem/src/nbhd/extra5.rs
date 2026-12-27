//! Apply Lens、Engrave、Newsprint、Value Propagate、Fractal Trace、Illusion、Little Planet、Panorama Projection、
//! Recursive Transform、Paper Tile。
//!
//! 移植自 GEGL(LGPL-3.0-or-later / GPL-3.0-or-later,依各檔授權):`operations/common-gpl3+/apply-lens.c`、
//! `engrave.c`、`value-propagate.c`、`fractal-trace.c`、`illusion.c`、`tile-paper.c`、`common/newsprint.c`、
//! `little-planet.c`、`panorama-projection.c`、`recursive-transform.c`。
//! 照抄原始碼的特性:Illusion 把不透明度減半(只影響有 Alpha 的圖層);Newsprint 的 CMYK 在第一列的黑版是 0。
//! 未對齊:Fractal Trace 與投影不做縮小時的區域取樣;Loop 邊界是把取樣點折回圖內;
//! Recursive Transform 最多三個矩陣,各以縮放 / 旋轉 / 位移表示(GIMP 在畫布上拖四角,最多 10 個);
//! 多個矩陣時中間層直接對原圖取樣(GEGL 是逐層重取樣),層數上限 12 / 8;
//! 種子預設 0(GEGL 隨機)。

use gimp_engine::extension::{Args, ParamSpec, ParamType};
use gimp_engine::Value;

use super::extra4::image;
use super::more::{compute_scale, sample, sample_scaled, sampler_of, Sampler};
use super::{arg, bool_param, float_param, info, int_param, pixelwise, premultiply, unpremultiply, Abyss, NbhdProc, TileFn, Win};
use crate::colorprocs::{eotf, oetf, Space};
use crate::gegl_random::GeglRandom;

fn whole(_: &Args) -> u32 {
    1 << 20
}

/// 顏色參數(sRGB、非預乘);沒給時是黑色。
fn color(args: &Args, name: &str) -> [f32; 4] {
    match args.get(name) {
        Some(Value::Color(c)) => [c.r, c.g, c.b, c.a],
        _ => [0.0, 0.0, 0.0, 1.0],
    }
}

fn color_param(name: &str, label: &str) -> ParamSpec {
    let c = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(c)), range: None }
}

/// 依 `GeglAbyssPolicy` 取樣(圖層內座標);Loop 是先把取樣點折回圖內。
fn sample_policy(win: &Win, x: f64, y: f64, sampler: f64, policy: i64) -> [f32; 4] {
    let l = win.layer;
    let (x, y) = if policy == 2 { (x.rem_euclid(l.w as f64), y.rem_euclid(l.h as f64)) } else { (x, y) };
    let abyss = if policy == 2 { Abyss::Clamp } else { Abyss::from_arg(policy as f64) };
    sample(win, l.x as f64 + x, l.y as f64 + y, sampler_of(sampler), abyss)
}

// ───────────── Apply Lens ─────────────

fn apply_lens(args: &Args) -> TileFn {
    let refraction = arg(args, "refraction-index", 1.7).max(1.0);
    let keep = arg(args, "keep-surroundings", 0.0) != 0.0;
    let background = super::linear_color(args, "background-color");
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let (a, b) = (0.5 * l.w as f64, 0.5 * l.h as f64);
        let c = a.min(b);
        let dx = (x - l.x) as f64 - a + 0.5;
        let dy = -((y - l.y) as f64 - b + 0.5);
        if dy * dy >= b * b - (b * b * dx * dx) / (a * a) {
            return if keep { win.raw(x, y) } else { background };
        }
        let z = ((1.0 - dx * dx / (a * a) - dy * dy / (b * b)) * c * c).sqrt();
        let bend = |v: f64| {
            let angle = (v / (v * v + z * z).sqrt()).acos();
            let theta1 = std::f64::consts::FRAC_PI_2 - angle;
            let theta2 = std::f64::consts::FRAC_PI_2 - angle - (theta1.sin() / refraction).asin();
            v - theta2.tan() * z
        };
        sample_policy(win, bend(dx) + a, b - bend(dy), 2.0, 0)
    })
}

// ───────────── Engrave ─────────────

/// babl 的 `Y'`(窗口是非線性值)。
fn luma(p: [f32; 4]) -> f32 {
    oetf(0.222_488_4 * eotf(p[0]) + 0.716_903_7 * eotf(p[1]) + 0.060_607_91 * eotf(p[2]))
}

pub(super) fn engrave(args: &Args) -> TileFn {
    let height = arg(args, "row-height", 10.0).clamp(2.0, 16.0) as i32;
    let limit = arg(args, "limit", 0.0) != 0.0;
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let row = y - l.y;
        let top = row - row % height;
        let rows = height.min(l.h as i32 - top);
        // `engrave_row` 的 `inten` 是 `gint`:整欄總和截成整數再比。
        let sum = (0..rows).map(|i| luma(win.raw(x, l.y + top + i))).sum::<f32>().trunc();
        let at = row - top;
        let mut v = if sum > at as f32 { 1.0 } else { 0.0 };
        if limit {
            if at == 0 {
                v = 1.0;
            } else if at == rows - 1 {
                v = 0.0;
            }
        }
        [v, v, v, win.raw(x, y)[3]]
    })
}

// ───────────── Newsprint ─────────────

struct Screen {
    pattern: i64,
    period: f32,
    angle: f32,
}

/// `spachrotyze`:以超取樣估這個像素落在網點內的比例。
#[allow(clippy::too_many_arguments)]
fn spachrotyze(x: f32, y: f32, part_white: f32, offset: f32, hue: f32, screen: &Screen, turbulence: f32, blocksize: f32, angleboost: f32, samples: i32) -> f32 {
    let twist = 3.1415 / 2.0 - ((hue * angleboost) + screen.angle);
    let width = screen.period * (1.0 - turbulence) + (screen.period * offset) * turbulence;
    let (vec0, vec1) = (twist.cos(), twist.sin());
    let (mut xi, mut yi) = (0.5f32, 0.2f32);
    let (mut count, mut inside, mut acc) = (0, 0, 0.0f32);
    let (x, y) = (x + screen.period * 2.0, y + screen.period * 2.0);
    for i in 0..samples {
        xi = (xi + 0.618_034) % 1.0;
        yi = (yi + (0.618_034 / 1.612_35)) % 1.0;
        let old = acc;
        let u = (x + xi - 0.5 * width) % (blocksize * width);
        let v = (y + yi - 0.5 * width) % (blocksize * width);
        let w = vec0 * u + vec1 * v;
        // 原始碼寫 `fmodf`(負值保留負號),但 GIMP 3.2.8 的實際輸出是兩個相位都取正餘數(逐像素比對過)。
        let q = vec1 * u - vec0 * v;
        let wphase = (w.rem_euclid(width) / width) * 2.0 - 1.0;
        let qphase = (q.rem_euclid(width) / width) * 2.0 - 1.0;
        let hit = match screen.pattern {
            0 => wphase.abs() < part_white,
            1 => qphase * qphase + wphase * wphase < part_white * part_white * 2.0,
            2 => (wphase.abs() + qphase.abs()) / 2.0 < part_white,
            3 => {
                let (ax, ay) = (wphase.abs(), qphase.abs());
                let v = if ax + ay > 1.0 { 2.0 - (1.0 - ax).hypot(1.0 - ay) } else { ax.hypot(ay) };
                v / 2.0 < part_white
            }
            4 => {
                let narrow = part_white * part_white;
                wphase.abs() < narrow || qphase.abs() < narrow
            }
            _ => false,
        };
        inside += i32::from(hit);
        count += 1;
        acc = inside as f32 / count as f32;
        if i > 3 && (acc - old).abs() < 0.23 {
            break;
        }
    }
    acc
}

fn newsprint(args: &Args) -> TileFn {
    let model = arg(args, "color-model", 1.0) as i64;
    let screen = |suffix: &str, angle: f64| Screen {
        pattern: arg(args, &format!("pattern{suffix}"), 0.0) as i64,
        period: arg(args, &format!("period{suffix}"), 12.0) as f32,
        angle: (arg(args, &format!("angle{suffix}"), angle) * std::f64::consts::TAU / 360.0) as f32,
    };
    let [black, red, green, blue] = [screen("", 75.0), screen("2", 15.0), screen("3", 45.0), screen("4", 0.0)];
    let pullout = arg(args, "black-pullout", 1.0) as f32;
    let samples = arg(args, "aa-samples", 16.0).clamp(1.0, 128.0) as i32;
    let turbulence = arg(args, "turbulence", 0.0) as f32;
    let blocksize = arg(args, "blocksize", -1.0) as f32;
    let blocksize = if blocksize < 0.0 { 819_200.0 } else { blocksize };
    let angleboost = arg(args, "angleboost", 0.0) as f32;
    pixelwise(move |win, x, y| {
        let p = win.raw(x, y);
        let (px, py) = ((x - win.layer.x) as f32, (y - win.layer.y) as f32);
        let chroma = (p[0] - p[1]).abs();
        let hue = (p[2] - p[1]).abs();
        let dot = |ink: f32, screen: &Screen| spachrotyze(px, py, ink, chroma, hue, screen, turbulence, blocksize, angleboost, samples);
        // 輸出是線性值(`RGBA float`);框架會從非線性轉回,所以先編碼。
        let rgb = match model {
            0 => [dot(p[1], &black); 3],
            2 => [dot(p[0], &red), dot(p[1], &green), dot(p[2], &blue)],
            3 => {
                let (mut c, mut m, mut yellow) = (1.0 - p[0], 1.0 - p[1], 1.0 - p[2]);
                let mut k = 1.0f32.min(c).min(m);
                // 原始碼這裡比的是像素的 y 座標。
                if py < k {
                    k = py;
                }
                k *= pullout;
                if k < 1.0 {
                    (c, m, yellow) = ((c - k) / (1.0 - k), (m - k) / (1.0 - k), (yellow - k) / (1.0 - k));
                } else {
                    (c, m, yellow) = (1.0, 1.0, 1.0);
                }
                let (mut c, mut m, mut yellow, k) = (dot(c, &red), dot(m, &green), dot(yellow, &blue), dot(k, &black));
                if k < 1.0 {
                    (c, m, yellow) = (c * (1.0 - k) + k, m * (1.0 - k) + k, yellow * (1.0 - k) + k);
                } else {
                    (c, m, yellow) = (1.0, 1.0, 1.0);
                }
                [1.0 - c, 1.0 - m, 1.0 - yellow]
            }
            _ => [1.0 - dot(1.0 - p[1], &black); 3],
        };
        [oetf(rgb[0]), oetf(rgb[1]), oetf(rgb[2]), p[3]]
    })
}

// ───────────── Value Propagate ─────────────

struct Propagate {
    mode: i64,
    lower: f32,
    upper: f32,
    rate: f64,
    color: [f32; 4],
    value: bool,
    alpha: bool,
}

impl Propagate {
    fn allowed(&self, a: [f32; 4], b: [f32; 4]) -> bool {
        (0..3).all(|c| {
            let d = (a[c] - b[c]).abs();
            self.lower <= d && d <= self.upper
        })
    }

    fn mixed(&self, from: f32, to: f32) -> f32 {
        (self.rate * to as f64 + (1.0 - self.rate) * from as f64) as f32
    }

    fn apply(&self, pixel: [f32; 4], neighbours: &[[f32; 4]]) -> [f32; 4] {
        let square = |p: [f32; 4]| p[0] * p[0] + p[1] * p[1] + p[2] * p[2];
        let finish = |best: [f32; 4]| {
            let mut out = pixel;
            if self.value {
                for c in 0..3 {
                    out[c] = self.mixed(pixel[c], best[c]);
                }
            }
            if self.alpha {
                out[3] = self.mixed(pixel[3], best[3]);
            }
            out
        };
        let mut best = pixel;
        match self.mode {
            // 中間值到峰值、顏色到峰值
            2 | 3 => {
                let original = square(pixel);
                let (mut low, mut high) = ((original, pixel, false), (original, pixel, false));
                for &n in neighbours {
                    let s = square(n);
                    let ok = self.allowed(pixel, n);
                    if s <= low.0 && ok {
                        low = (s, n, true);
                    }
                    if high.0 <= s && ok {
                        high = (s, n, true);
                    }
                }
                if !(low.0 == original || high.0 == original) {
                    return pixel;
                }
                if self.mode == 2 {
                    let middle = std::array::from_fn(|c| if c < 3 { 0.5 * (low.1[c] + high.1[c]) } else { pixel[3] });
                    finish(middle)
                } else if !low.2 || !high.2 {
                    pixel
                } else {
                    let mut out = pixel;
                    if self.value {
                        for c in 0..3 {
                            out[c] = self.mixed(pixel[c], self.color[c]);
                        }
                    }
                    out
                }
            }
            _ => {
                let mut level = square(pixel);
                for &n in neighbours {
                    if !self.allowed(pixel, n) {
                        continue;
                    }
                    let s = square(n);
                    match self.mode {
                        0 if level < s => (level, best) = (s, [n[0], n[1], n[2], best[3]]),
                        1 if level > s => (level, best) = (s, [n[0], n[1], n[2], best[3]]),
                        4 if (0..3).all(|c| (n[c] - self.color[c]).abs() <= 1e-5) => best = [n[0], n[1], n[2], best[3]],
                        5 if best[3] < n[3] => best = n,
                        6 if n[3] < best[3] => best = n,
                        _ => {}
                    }
                }
                finish(best)
            }
        }
    }
}

fn value_propagate(args: &Args) -> TileFn {
    let flag = |name: &str| arg(args, name, 1.0) != 0.0;
    let (top, left, right, bottom) = (flag("top"), flag("left"), flag("right"), flag("bottom"));
    let op = Propagate {
        mode: arg(args, "mode", 0.0) as i64,
        lower: arg(args, "lower-threshold", 0.0) as f32,
        upper: arg(args, "upper-threshold", 1.0) as f32,
        rate: arg(args, "rate", 1.0),
        color: color(args, "color"),
        value: flag("value"),
        alpha: flag("alpha"),
    };
    let idle = !(left || right || top || bottom) || !(op.value || op.alpha) || op.upper < op.lower;
    pixelwise(move |win, x, y| {
        let pixel = win.raw(x, y);
        if idle {
            return pixel;
        }
        // 方向是「傳到哪裡」,取鄰點的方向因此相反。
        let dx = -i32::from(right)..=i32::from(left);
        let mut neighbours = [[0.0; 4]; 8];
        let mut n = 0;
        for (dy, wanted) in [(-1, bottom), (0, true), (1, top)] {
            if !wanted {
                continue;
            }
            for i in dx.clone() {
                if dy != 0 || i != 0 {
                    neighbours[n] = win.get(x + i, y + dy, Abyss::Clamp);
                    n += 1;
                }
            }
        }
        op.apply(pixel, &neighbours[..n])
    })
}

// ───────────── Fractal Trace ─────────────

fn fractal_trace(args: &Args) -> TileFn {
    let julia = arg(args, "fractal", 0.0) as i64 == 1;
    let (x1, x2) = (arg(args, "x1", -1.0), arg(args, "x2", 0.5));
    let (y1, y2) = (arg(args, "y1", -1.0), arg(args, "y2", 1.0));
    let (jx, jy) = (arg(args, "jx", 0.5), arg(args, "jy", 0.5));
    let depth = arg(args, "depth", 3.0).clamp(1.0, 65536.0) as u32;
    let bailout = arg(args, "bailout", 10000.0);
    let policy = arg(args, "abyss-policy", 2.0) as i64;
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let (sx, sy) = ((x2 - x1) / l.w as f64, (y2 - y1) / l.h as f64);
        let unmap = |px: f64, py: f64| {
            let (cx, cy) = (x1 + px * sx, y1 + py * sy);
            let (kx, ky) = if julia { (jx, jy) } else { (cx, cy) };
            let (mut u, mut v) = (cx, cy);
            for _ in 0..depth {
                let (u2, v2) = (u * u, v * v);
                (u, v) = (u2 - v2 + kx, 2.0 * u * v + ky);
                if u2 + v2 > bailout * bailout {
                    break;
                }
            }
            ((u - x1) / sx, (v - y1) / sy)
        };
        let (lx, ly) = ((x - l.x) as f64, (y - l.y) as f64);
        let (px, py) = unmap(lx, ly);
        let abyss = if policy == 2 { Abyss::Loop } else { Abyss::from_arg(policy as f64) };
        sample_scaled(win, l.x as f64 + px, l.y as f64 + py, sampler_of(2.0), abyss, compute_scale(unmap, lx, ly))
    })
}

// ───────────── Illusion ─────────────

fn illusion(args: &Args) -> TileFn {
    let division = arg(args, "division", 8.0).clamp(0.0, 64.0) as i32;
    let second = arg(args, "illusion-type", 0.0) as i64 == 1;
    pixelwise(move |win, x, y| {
        let p1 = win.raw(x, y);
        if division == 0 {
            return p1;
        }
        let l = win.layer;
        let (w, h) = (l.w as f64, l.h as f64);
        let (lx, ly) = (x - l.x, y - l.y);
        let offset = (w.hypot(h) as i64 / 4) as f64;
        let scale = w.hypot(h) / 2.0;
        let (cx, cy) = ((lx as f64 - w / 2.0) / scale, (ly as f64 - h / 2.0) / scale);
        let angle = (cy.atan2(cx) * division as f64 / std::f64::consts::FRAC_PI_2 + f32::EPSILON as f64).floor() as i32;
        let a = std::f64::consts::PI / division as f64 * (angle.clamp(-2 * division, 2 * division) as f64 * 0.5 + 1.0);
        let zero = |v: f64| if v.abs() <= f32::EPSILON as f64 { 0.0 } else { v * offset };
        let (dx, dy) = (zero(a.cos()), zero(a.sin()));
        let (dx, dy) = if second { (dy, dx) } else { (dx, dy) };
        // C 轉整數是向零截斷。
        let (xx, yy) = ((lx as f64 - dx) as i32, (ly as f64 - dy) as i32);
        let p2 = win.get(l.x + xx, l.y + yy, Abyss::Clamp);
        let radius = cx.hypot(cy) as f32;
        let alpha = (1.0 - radius) * p1[3] + radius * p2[3];
        if alpha == 0.0 {
            return [p1[0], p1[1], p1[2], 0.0];
        }
        let c: [f32; 3] = std::array::from_fn(|c| ((1.0 - radius) * p1[c] * p1[3] + radius * p2[c] * p2[3]) / alpha);
        [c[0], c[1], c[2], alpha / 2.0]
    })
}

// ───────────── Little Planet / Panorama Projection ─────────────

struct Projection {
    stereographic: bool,
    inverse: bool,
    pan: f32,
    sin_tilt: f32,
    cos_tilt: f32,
    spin: f32,
    zoom: f32,
}

impl Projection {
    fn new(args: &Args, stereographic: bool) -> Self {
        let tau = std::f32::consts::TAU;
        let mut pan = arg(args, "pan", 0.0) as f32 / 360.0 * tau;
        while pan > std::f32::consts::PI {
            pan -= tau;
        }
        let tilt = arg(args, "tilt", if stereographic { 90.0 } else { 0.0 }) as f32 / 360.0 * tau;
        Self {
            stereographic,
            inverse: arg(args, "inverse", 0.0) != 0.0,
            pan,
            sin_tilt: tilt.sin(),
            cos_tilt: tilt.cos(),
            spin: arg(args, "spin", 0.0) as f32 / 360.0 * tau,
            zoom: arg(args, "zoom", 100.0) as f32 / if stereographic { 1000.0 } else { 100.0 },
        }
    }

    /// 平面座標 → 經緯度(0–1)。
    fn lon_lat(&self, x: f32, y: f32, xoffset: f32) -> (f32, f32) {
        let (mut x, mut y) = (x - xoffset, y - 0.5);
        let (sin, cos) = self.spin.sin_cos();
        (x, y) = (x * cos - y * sin, y * cos + x * sin);
        (x, y) = (x / self.zoom, y / self.zoom);
        let p = x.hypot(y);
        let c = if self.stereographic { 2.0 * (p / 2.0).atan2(1.0) } else { p.atan2(1.0) };
        let (sin_c, cos_c) = c.sin_cos();
        let latitude = (cos_c * self.sin_tilt + (y * sin_c * self.cos_tilt) / p).asin();
        let mut longitude = self.pan + (x * sin_c).atan2(p * self.cos_tilt * cos_c - y * self.sin_tilt * sin_c);
        if longitude < 0.0 {
            longitude += std::f32::consts::TAU;
        }
        (longitude / std::f32::consts::TAU, (latitude + std::f32::consts::FRAC_PI_2) / std::f32::consts::PI)
    }

    /// 經緯度 → 平面座標。
    fn plane(&self, lon: f32, lat: f32, xoffset: f32) -> (f32, f32) {
        let lat = lat * std::f32::consts::PI - std::f32::consts::FRAC_PI_2;
        let lon = lon * std::f32::consts::TAU;
        let (sin_lat, cos_lat) = lat.sin_cos();
        let near = (lon - self.pan).cos();
        let cos_c = self.sin_tilt * sin_lat + self.cos_tilt * cos_lat * near;
        let k = if self.stereographic {
            2.0 / (1.0 + cos_c)
        } else if cos_c <= 0.01 {
            return (-0.1, -0.1);
        } else {
            1.0 / cos_c
        };
        let mut x = k * cos_lat * (lon - self.pan).sin() * self.zoom;
        let mut y = k * (self.cos_tilt * sin_lat - self.sin_tilt * cos_lat * near) * self.zoom;
        let (sin, cos) = (-self.spin).sin_cos();
        (x, y) = (x * cos - y * sin, y * cos + x * sin);
        (x + xoffset, y + 0.5)
    }
}

fn projection(args: &Args, stereographic: bool) -> TileFn {
    let p = Projection::new(args, stereographic);
    let sampler = arg(args, "sampler-type", 0.0);
    let tilt = arg(args, "tilt", if stereographic { 90.0 } else { 0.0 });
    // 兩者都大於 0 才用自訂輸出尺寸(`prepare_transform2`)。
    let custom = (arg(args, "width", 0.0) as f32, arg(args, "height", 0.0) as f32);
    let custom = (!stereographic && custom.0 > 0.0 && custom.1 > 0.0).then_some(custom);
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let (w, h) = (l.w as f32, l.h as f32);
        let (ow, oh) = custom.unwrap_or((w, h));
        let xoffset = ((ow - oh) / oh) / 2.0 + 0.5;
        let (lx, ly) = ((x - l.x) as f32, (y - l.y) as f32);
        // 指定尺寸時 GEGL 的輸出範圍就是那個矩形(`get_bounding_box`),外面是透明。
        if custom.is_some() && (lx >= ow || ly >= oh) {
            return [0.0; 4];
        }
        // 正向:輸出是邊長 h 的正方形座標;反向:寬高與輸入交換。
        let ((u, v), (in_w, in_h)) = if p.inverse { ((lx / w, ly / h), (oh, oh)) } else { ((lx / oh, ly / oh), (w, h)) };
        let map = |u: f32, v: f32| if p.inverse { p.plane(u, v, xoffset) } else { p.lon_lat(u, v, xoffset) };
        let (cx, cy) = map(u, v);
        let (sx, sy) = (l.x as f64 + (cx * in_w + 0.5) as f64, l.y as f64 + (cy * in_h + 0.5) as f64);
        let abyss = if p.inverse { Abyss::None } else { Abyss::Loop };
        let mut s = sampler_of(sampler);
        // 反向時 NoHalo / LoHalo 會出現瑕疵,原始碼改用 cubic。
        if p.inverse && matches!(s, Sampler::NoHalo | Sampler::LoHalo) {
            s = sampler_of(2.0);
        }
        // `!(o->inverse == FALSE && abs (o->tilt < 33))`:正向且 tilt 小於 33 時不算縮放矩陣。
        if matches!(s, Sampler::Nearest) || (!p.inverse && tilt < 33.0) {
            return sample(win, sx, sy, s, abyss);
        }
        // 取樣點四周的差分:以正規化座標的半個像素為步長,經度方向跨過接縫時補回一圈。
        let half = 0.5 / if p.inverse { w } else { oh };
        let diff = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0, a.1 - b.1);
        let du = diff(map(u + half, v), map(u - half, v));
        let dv = diff(map(u, v + half), map(u, v - half));
        let turn = |d: f32| (if d > 0.5 { d - 1.0 } else if d < -0.5 { d + 1.0 } else { d }) * in_w;
        let m = [turn(du.0) as f64, turn(dv.0) as f64, (du.1 * in_h) as f64, (dv.1 * in_h) as f64];
        sample_scaled(win, sx, sy, s, abyss, m)
    })
}

fn little_planet(args: &Args) -> TileFn {
    projection(args, true)
}

fn panorama(args: &Args) -> TileFn {
    projection(args, false)
}

// ───────────── Recursive Transform ─────────────

/// 一個變形:以圖層中心縮放、旋轉再位移(反矩陣:輸出點 → 變形前的點)。
#[derive(Clone, Copy)]
struct Step {
    zoom: f64,
    sin: f64,
    cos: f64,
    tx: f64,
    ty: f64,
}

impl Step {
    fn back(&self, (cx, cy): (f64, f64), (u, v): (f64, f64)) -> (f64, f64) {
        let (du, dv) = (u - cx - self.tx, v - cy - self.ty);
        (cx + (self.cos * du + self.sin * dv) / self.zoom, cy + (-self.sin * du + self.cos * dv) / self.zoom)
    }
}

/// 名稱後面接 "2"、"3" 的是第二、三個變形。
const MAX_TRANSFORMS: usize = 3;

fn recursive_transform(args: &Args) -> TileFn {
    let count_transforms = arg(args, "transforms", 1.0).clamp(1.0, MAX_TRANSFORMS as f64) as usize;
    let steps: Vec<Step> = ["", "2", "3"][..count_transforms]
        .iter()
        .map(|n| {
            let (sin, cos) = arg(args, &format!("rotation{n}"), 0.0).to_radians().sin_cos();
            Step {
                zoom: (arg(args, &format!("zoom{n}"), 100.0) / 100.0).max(0.01),
                sin,
                cos,
                tx: arg(args, &format!("x{n}"), 0.0),
                ty: arg(args, &format!("y{n}"), 0.0),
            }
        })
        .collect();
    let first = arg(args, "first-iteration", 0.0).clamp(0.0, 20.0) as u32;
    let count = arg(args, "iterations", 3.0).clamp(0.0, 20.0) as u32;
    let fade = arg(args, "fade-opacity", 1.0).clamp(0.0, 1.0) as f32;
    // `gegl:color-overlay`(`srgb`):在 sRGB 值上把顏色蓋上去,alpha 不變。
    let fade_color = match args.get("fade-color") {
        Some(Value::Color(c)) => [c.r, c.g, c.b, c.a],
        _ => [0.0; 4],
    };
    let below = arg(args, "paste-below", 0.0) != 0.0;
    let sampler = arg(args, "sampler-type", 1.0);
    // 兩個以上的變形每多一層分支數就乘一次,限制層數讓每個像素的取樣有上限。
    let depth = if steps.len() == 1 { first + count } else { (first + count).min(if steps.len() == 2 { 12 } else { 8 }) };
    pixelwise(move |win, x, y| {
        if first == 0 && count == 0 {
            return win.raw(x, y);
        }
        let l = win.layer;
        let tree = Tree { steps: &steps, center: (l.w as f64 / 2.0, l.h as f64 / 2.0), first, depth, fade, fade_color, below, sampler };
        let at = ((x - l.x) as f64 + 0.5, (y - l.y) as f64 + 0.5);
        unpremultiply(if tree.steps.len() == 1 { tree.chain(win, at) } else { tree.level(win, at, 0) })
    })
}

struct Tree<'a> {
    steps: &'a [Step],
    center: (f64, f64),
    first: u32,
    depth: u32,
    fade: f32,
    fade_color: [f32; 4],
    below: bool,
    sampler: f64,
}

impl Tree<'_> {
    fn over(top: [f32; 4], bottom: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|c| top[c] + bottom[c] * (1.0 - top[3]))
    }

    /// 蓋上 fade color(alpha `a`),再乘不透明度;輸入輸出都是預乘的線性值。
    fn faded(&self, p: [f32; 4], a: f32, opacity: f32) -> [f32; 4] {
        let mut p = p;
        if a > 0.0 && p[3] > 0.0 {
            let mut c = unpremultiply(p);
            for i in 0..3 {
                c[i] = eotf(oetf(c[i]) * (1.0 - a) + self.fade_color[i] * a);
            }
            p = premultiply(c);
        }
        p.map(|v| v * opacity)
    }

    /// 只有一個矩陣:每一份直接從原圖變形 n 次,fade 依次數累積。
    fn chain(&self, win: &Win, mut at: (f64, f64)) -> [f32; 4] {
        for _ in 0..self.first {
            at = self.steps[0].back(self.center, at);
        }
        let mut result = [0.0f32; 4];
        for n in self.first..=self.depth {
            let a = 1.0 - (1.0 - self.fade_color[3]).powi(n as i32);
            let layer = self.faded(premultiply(sample_policy(win, at.0, at.1, self.sampler, 0)), a, self.fade.powi(n as i32));
            // 變形次數多的在上面;paste below 反過來。
            let (top, bottom) = if self.below { (result, layer) } else { (layer, result) };
            result = Self::over(top, bottom);
            at = self.steps[0].back(self.center, at);
        }
        result
    }

    /// 多個矩陣:第 i 層 = 原圖(i ≥ first)上面蓋「第 i+1 層的每一個變形」。中間層不落成影像,直接對原圖取樣。
    fn level(&self, win: &Win, at: (f64, f64), i: u32) -> [f32; 4] {
        let original = if i >= self.first { premultiply(sample_policy(win, at.0, at.1, self.sampler, 0)) } else { [0.0; 4] };
        if i >= self.depth {
            return original;
        }
        let mut source = [0.0f32; 4];
        for (j, step) in self.steps.iter().enumerate() {
            let p = step.back(self.center, at);
            // 整個落在圖外的分支沒有內容。
            let layer = self.level(win, p, i + 1);
            source = match j {
                0 => layer,
                _ if self.below => Self::over(source, layer),
                _ => Self::over(layer, source),
            };
        }
        let source = self.faded(source, self.fade_color[3], self.fade);
        if self.below { Self::over(original, source) } else { Self::over(source, original) }
    }
}

// ───────────── Paper Tile ─────────────

struct Tile {
    x: i32,
    y: i32,
    z: i32,
    w: i32,
    h: i32,
    dx: i32,
    dy: i32,
}

struct Paper {
    tile: (i32, i32),
    move_rate: f64,
    wrap: bool,
    fractional: i64,
    centering: bool,
    background: i64,
    color: [f32; 4],
    seed: u32,
}

fn paper_image(win: &Win, o: &Paper) -> Vec<[f32; 4]> {
    let (w, h) = (win.layer.w as i32, win.layer.h as i32);
    let (tw, th) = (o.tile.0.min(w), o.tile.1.min(h));
    let (mut nx, mut ny) = (w / tw, h / th);
    let (mut ox, mut oy) = (0, 0);
    if o.fractional == 2 {
        if o.centering {
            if 1 < w % tw {
                nx += 1;
                ox = (w % tw) / 2 - tw;
            }
            if 1 < h % th {
                ny += 1;
                oy = (h % th) / 2 - th;
            }
        }
    } else if o.centering {
        (ox, oy) = ((w % tw) / 2, (h % th) / 2);
    }
    let random = GeglRandom::new(o.seed);
    let max = (o.move_rate * tw as f64 / 100.0) as i32;
    let span = |from: i32, size: i32, limit: i32| {
        if from < 0 {
            (0, from + size)
        } else if from + size < limit {
            (from, size)
        } else {
            (from, limit - from)
        }
    };
    let mut tiles: Vec<Tile> = (0..ny)
        .flat_map(|y| (0..nx).map(move |x| (x, y)))
        .map(|(x, y)| {
            let (left, width) = span(ox + tw * x, tw, w);
            let (top, height) = span(oy + th * y, th, h);
            let angle = random.float(x, y, 1) as f64 * std::f64::consts::PI;
            let radius = random.float(x, y, 2) as f64 * max as f64;
            Tile { x: left, y: top, z: random.int(x, y, 0) as i32, w: width, h: height, dx: (radius * angle.cos()) as i32, dy: (radius * angle.sin()) as i32 }
        })
        .collect();
    tiles.sort_by_key(|t| t.z);

    let source = &win.px;
    let mut out: Vec<[f32; 4]> = match o.background {
        0 => vec![[0.0; 4]; source.len()],
        2 => source.to_vec(),
        3 => vec![o.color; source.len()],
        _ => {
            // 反相;Ignore 只反相整磚涵蓋的範圍,其餘維持透明。
            let (x0, y0, x1, y1) = if o.fractional == 1 { (ox, oy, ox + tw * (w / tw), oy + th * (h / th)) } else { (0, 0, w, h) };
            (0..source.len())
                .map(|i| {
                    let (x, y) = (i as i32 % w, i as i32 / w);
                    let p = source[i];
                    if x >= x0 && x < x1 && y >= y0 && y < y1 { [1.0 - p[0], 1.0 - p[1], 1.0 - p[2], p[3]] } else { [0.0; 4] }
                })
                .collect()
        }
    };
    for t in &tiles {
        let mut put = |left: i32, top: i32| {
            for j in 0..t.h {
                for i in 0..t.w {
                    let (x, y) = (left + i, top + j);
                    if x >= 0 && y >= 0 && x < w && y < h {
                        out[(y * w + x) as usize] = source[((t.y + j) * w + t.x + i) as usize];
                    }
                }
            }
        };
        let (mut x, mut y) = (t.x + t.dx, t.y + t.dy);
        put(x, y);
        if o.wrap && (x < 0 || x + t.w > w || y < 0 || y + t.h > h) {
            if x < 0 {
                x += w;
            } else if x + t.w > w {
                x -= w;
            }
            if y < 0 {
                y += h;
            } else if y + t.h > h {
                y -= h;
            }
            put(x, y);
        }
    }
    out
}

fn paper_tile(args: &Args) -> TileFn {
    let o = Paper {
        tile: (arg(args, "tile-width", 155.0).max(1.0) as i32, arg(args, "tile-height", 56.0).max(1.0) as i32),
        move_rate: arg(args, "move-rate", 25.0),
        wrap: arg(args, "wrap-around", 0.0) != 0.0,
        fractional: arg(args, "fractional-type", 2.0) as i64,
        centering: arg(args, "centering", 1.0) != 0.0,
        background: arg(args, "background-type", 1.0) as i64,
        // 視窗是線性值,顏色參數是 sRGB。
        color: { let c = color(args, "bg-color"); [eotf(c[0]), eotf(c[1]), eotf(c[2]), c[3]] },
        seed: arg(args, "seed", 0.0) as u32,
    };
    image(move |win| paper_image(win, &o))
}

fn op(name: &str, menu: &[&str], params: Vec<ParamSpec>, space: Space, build: fn(&Args) -> TileFn) -> NbhdProc {
    let space: fn(&Args) -> Space = match space {
        Space::Linear => |_| Space::Linear,
        _ => |_| Space::NonLinear,
    };
    NbhdProc { info: info(name, menu, params), margin: whole, space, build }
}

pub(super) fn procs() -> Vec<NbhdProc> {
    let projection_params = |tilt: f64| {
        vec![
            float_param("pan", "Pan", 0.0, (-360.0, 360.0)),
            float_param("tilt", "Tilt", tilt, (-180.0, 180.0)),
            float_param("spin", "Spin", 0.0, (-360.0, 360.0)),
            float_param("zoom", "Zoom", 100.0, (0.01, 1000.0)),
            bool_param("inverse", "Inverse transform", false),
            int_param("sampler-type", "Resampling method", 0, (0.0, 4.0)),
        ]
    };
    let screen = |suffix: &str, name: &str, angle: f64| {
        [
            int_param(&format!("pattern{suffix}"), &format!("{name} pattern"), 0, (0.0, 4.0)),
            float_param(&format!("period{suffix}"), &format!("{name} period"), 12.0, (0.0, 200.0)),
            float_param(&format!("angle{suffix}"), &format!("{name} angle"), angle, (-180.0, 180.0)),
        ]
    };
    let mut print = vec![int_param("color-model", "Color Model", 1, (0.0, 3.0))];
    for (suffix, name, angle) in [("2", "Red", 15.0), ("3", "Green", 45.0), ("4", "Blue", 0.0), ("", "Black", 75.0)] {
        print.extend(screen(suffix, name, angle));
    }
    print.extend([
        float_param("black-pullout", "Black pullout", 1.0, (0.0, 1.0)),
        int_param("aa-samples", "Anti-alias oversampling factor", 16, (1.0, 128.0)),
        float_param("turbulence", "Turbulence", 0.0, (0.0, 1.0)),
        float_param("blocksize", "Blocksize", -1.0, (-1.0, 64.0)),
        float_param("angleboost", "Angle boost", 0.0, (0.0, 4.0)),
    ]);
    vec![
        op("gimp:apply-lens", &["Distorts", "Apply Lens"], vec![float_param("refraction-index", "Lens refraction index", 1.7, (1.0, 100.0)), bool_param("keep-surroundings", "Keep original surroundings", false), super::clear_color_param("background-color", "Background color")], Space::Linear, apply_lens),
        op("gimp:engrave", &["Distorts", "Engrave"], vec![int_param("row-height", "Height", 10, (2.0, 16.0)), bool_param("limit", "Limit line width", false)], Space::NonLinear, engrave),
        op("gimp:newsprint", &["Distorts", "Newsprint"], print, Space::NonLinear, newsprint),
        op(
            "gimp:value-propagate",
            &["Distorts", "Value Propagate"],
            vec![
                int_param("mode", "Mode", 0, (0.0, 6.0)),
                float_param("lower-threshold", "Lower threshold", 0.0, (0.0, 1.0)),
                float_param("upper-threshold", "Upper threshold", 1.0, (0.0, 1.0)),
                float_param("rate", "Propagating rate", 1.0, (0.0, 1.0)),
                color_param("color", "Color"),
                bool_param("top", "To top", true),
                bool_param("left", "To left", true),
                bool_param("right", "To right", true),
                bool_param("bottom", "To bottom", true),
                bool_param("value", "Propagating value channel", true),
                bool_param("alpha", "Propagating alpha channel", true),
            ],
            Space::NonLinear,
            value_propagate,
        ),
        op(
            "gimp:fractal-trace",
            &["Map", "Fractal Trace"],
            vec![
                int_param("fractal", "Fractal type", 0, (0.0, 1.0)),
                float_param("x1", "X1", -1.0, (-50.0, 50.0)),
                float_param("x2", "X2", 0.5, (-50.0, 50.0)),
                float_param("y1", "Y1", -1.0, (-50.0, 50.0)),
                float_param("y2", "Y2", 1.0, (-50.0, 50.0)),
                float_param("jx", "JX", 0.5, (-50.0, 50.0)),
                float_param("jy", "JY", 0.5, (-50.0, 50.0)),
                int_param("depth", "Depth", 3, (1.0, 65536.0)),
                float_param("bailout", "Bailout length", 10000.0, (0.0, 1_000_000.0)),
                int_param("abyss-policy", "Abyss policy", 2, (0.0, 4.0)),
            ],
            Space::Linear,
            fractal_trace,
        ),
        op("gimp:illusion", &["Map", "Illusion"], vec![int_param("division", "Division", 8, (0.0, 64.0)), int_param("illusion-type", "Illusion type", 0, (0.0, 1.0))], Space::NonLinear, illusion),
        op("gimp:little-planet", &["Map", "Little Planet"], projection_params(90.0), Space::Linear, little_planet),
        op("gimp:panorama-projection", &["Map", "Panorama Projection"], [projection_params(0.0), super::size_params().to_vec()].concat(), Space::Linear, panorama),
        op(
            "gimp:recursive-transform",
            &["Map", "Recursive Transform"],
            vec![
                float_param("zoom", "Zoom", 100.0, (1.0, 400.0)),
                float_param("rotation", "Rotation", 0.0, (-180.0, 180.0)),
                float_param("x", "Offset X", 0.0, (-4000.0, 4000.0)),
                float_param("y", "Offset Y", 0.0, (-4000.0, 4000.0)),
                int_param("transforms", "Transforms", 1, (1.0, 3.0)),
                float_param("zoom2", "Zoom 2", 50.0, (1.0, 400.0)),
                float_param("rotation2", "Rotation 2", 0.0, (-180.0, 180.0)),
                float_param("x2", "Offset X 2", 0.0, (-4000.0, 4000.0)),
                float_param("y2", "Offset Y 2", 0.0, (-4000.0, 4000.0)),
                float_param("zoom3", "Zoom 3", 50.0, (1.0, 400.0)),
                float_param("rotation3", "Rotation 3", 0.0, (-180.0, 180.0)),
                float_param("x3", "Offset X 3", 0.0, (-4000.0, 4000.0)),
                float_param("y3", "Offset Y 3", 0.0, (-4000.0, 4000.0)),
                super::clear_color_param("fade-color", "Fade color"),
                int_param("first-iteration", "First iteration", 0, (0.0, 20.0)),
                int_param("iterations", "Iterations", 3, (0.0, 20.0)),
                float_param("fade-opacity", "Fade opacity", 1.0, (0.0, 1.0)),
                bool_param("paste-below", "Paste below", false),
                int_param("sampler-type", "Resampling method", 1, (0.0, 4.0)),
            ],
            Space::Linear,
            recursive_transform,
        ),
        op(
            "gimp:tile-paper",
            &["Map", "Paper Tile"],
            vec![
                int_param("tile-width", "Tile width", 155, (1.0, 2048.0)),
                int_param("tile-height", "Tile height", 56, (1.0, 2048.0)),
                float_param("move-rate", "Move rate", 25.0, (1.0, 100.0)),
                bool_param("wrap-around", "Wrap around", false),
                int_param("fractional-type", "Fractional type", 2, (0.0, 2.0)),
                bool_param("centering", "Centering", true),
                int_param("background-type", "Background type", 1, (0.0, 3.0)),
                color_param("bg-color", "Background color"),
                int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0)),
            ],
            Space::Linear,
            paper_tile,
        ),
    ]
}
