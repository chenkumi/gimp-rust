//! Convolution Matrix、Distance Map、Normal Map。
//!
//! 移植自 GEGL(LGPL-3.0-or-later):`operations/common/convolution-matrix.c`、`normal-map.c`、
//! `operations/common-cxx/distance-transform.cc`(Meijster 演算法)。
//! 照抄原始碼的特性:矩陣屬性的字母是「欄」、數字是「列」(與 GIMP 的對話框排法一致);Alpha-weighting 時顏色
//! 不以 Alpha 總和正規化;Distance Map 輸出是灰階(線性亮度)且不透明。
//! 未對齊:GIMP 矩陣對話框的旋轉 / 翻轉按鈕;GEGL Graph 未做(需要通用運算圖)。

use gimp_engine::extension::{Args, ParamSpec};

use super::extra4::image;
use super::{arg, bool_param, float_param, info, int_param, pixelwise, Abyss, NbhdProc, TileFn, Win};
use crate::colorprocs::{eotf, oetf, Space};

fn whole(_: &Args) -> u32 {
    1 << 20
}

fn near(_: &Args) -> u32 {
    4
}

fn linear(_: &Args) -> Space {
    Space::Linear
}

fn non_linear(_: &Args) -> Space {
    Space::NonLinear
}

/// 屬性名稱:字母是欄(x),數字是列(y)。
fn cell(x: usize, y: usize) -> String {
    format!("{}{}", (b'a' + x as u8) as char, y + 1)
}

// ───────────── Convolution Matrix ─────────────

struct Matrix {
    /// `m[x][y]`
    m: [[f32; 5]; 5],
    size: i32,
    divisor: f32,
    offset: f32,
    channels: [bool; 4],
    alpha_weight: bool,
    border: f64,
}

impl Matrix {
    fn new(args: &Args) -> Self {
        let all: [[f32; 5]; 5] = std::array::from_fn(|x| std::array::from_fn(|y| arg(args, &cell(x, y), if (x, y) == (2, 2) { 1.0 } else { 0.0 }) as f32));
        // 只有內圈 3×3 非零時用 3×3。
        let small = (0..5).all(|x| (0..5).all(|y| ((1..4).contains(&x) && (1..4).contains(&y)) || all[x][y] == 0.0));
        let size = if small { 3 } else { 5 };
        let skip = (5 - size) / 2;
        let m: [[f32; 5]; 5] = std::array::from_fn(|x| std::array::from_fn(|y| if x < size && y < size { all[x + skip][y + skip] } else { 0.0 }));
        let mut divisor = arg(args, "divisor", 1.0) as f32;
        let mut offset = arg(args, "offset", 0.0) as f32;
        if arg(args, "normalize", 1.0) != 0.0 {
            let sum: f32 = m.iter().flatten().sum();
            (offset, divisor) = if sum > 0.0 {
                (0.0, sum)
            } else if sum < 0.0 {
                (1.0, -sum)
            } else {
                (0.5, 1.0)
            };
        }
        let flag = |name: &str| arg(args, name, 1.0) != 0.0;
        Self {
            m,
            size: size as i32,
            divisor,
            offset,
            channels: [flag("red"), flag("green"), flag("blue"), flag("alpha")],
            alpha_weight: flag("alpha-weight"),
            border: arg(args, "border", 1.0),
        }
    }

    fn apply(&self, win: &Win, x: i32, y: i32) -> [f32; 4] {
        let centre = win.raw(x, y);
        if self.divisor == 0.0 {
            return centre;
        }
        let abyss = Abyss::from_arg_looping(self.border);
        let inverse = 1.0 / self.divisor;
        let half = self.size / 2;
        let total: f32 = self.m.iter().flatten().map(|v| v.abs()).sum();
        let mut sum = [0.0f32; 4];
        let mut weight = 0.0f32;
        for j in 0..self.size {
            for i in 0..self.size {
                let k = self.m[i as usize][j as usize];
                let p = win.get(x + i - half, y + j - half, abyss);
                let a = if self.alpha_weight { p[3] } else { 1.0 };
                for c in 0..3 {
                    sum[c] += k * p[c] * a;
                }
                let v = k * p[3];
                sum[3] += v;
                weight += v.abs();
            }
        }
        std::array::from_fn(|c| {
            if !self.channels[c] {
                centre[c]
            } else if c == 3 && self.alpha_weight {
                if weight > 0.0 { sum[3] * inverse * total / weight + self.offset } else { self.offset }
            } else {
                sum[c] * inverse + self.offset
            }
        })
    }
}

fn convolution_matrix(args: &Args) -> TileFn {
    let matrix = Matrix::new(args);
    pixelwise(move |win, x, y| matrix.apply(win, x, y))
}

// ───────────── Normal Map ─────────────

/// babl 的 `Y'`(窗口是非線性值)。
fn luma(p: [f32; 4]) -> f32 {
    oetf(0.222_488_4 * eotf(p[0]) + 0.716_903_7 * eotf(p[1]) + 0.060_607_91 * eotf(p[2]))
}

fn normal_map(args: &Args) -> TileFn {
    let scale = arg(args, "scale", 10.0) as f32 / 2.0;
    let x_component = arg(args, "x-component", 0.0).clamp(0.0, 2.0) as usize;
    let mut y_component = arg(args, "y-component", 1.0).clamp(0.0, 2.0) as usize;
    while y_component == x_component {
        y_component = (y_component + 1) % 3;
    }
    let z_component = 3 - x_component - y_component;
    let flip = |name: &str| if arg(args, name, 0.0) != 0.0 { -0.5f32 } else { 0.5 };
    let (x_scale, y_scale) = (flip("flip-x"), flip("flip-y"));
    let (z_base, z_scale) = if arg(args, "full-z", 0.0) != 0.0 { (0.0f32, 1.0f32) } else { (0.5, 0.5) };
    // Tileable:超出部分從另一側取。
    let tileable = arg(args, "tileable", 0.0) != 0.0;
    pixelwise(move |win, x, y| {
        let at = |dx: i32, dy: i32| {
            let (x, y) = (x + dx, y + dy);
            if tileable {
                let l = win.layer;
                luma(win.raw(l.x + (x - l.x).rem_euclid(l.w as i32), l.y + (y - l.y).rem_euclid(l.h as i32)))
            } else {
                luma(win.get(x, y, Abyss::Clamp))
            }
        };
        let (nx, ny) = (scale * (at(-1, 0) - at(1, 0)), scale * (at(0, -1) - at(0, 1)));
        let nz = 1.0 / (nx * nx + ny * ny + 1.0).sqrt();
        let mut out = [0.0, 0.0, 0.0, win.raw(x, y)[3]];
        out[x_component] = 0.5 + x_scale * nx * nz;
        out[y_component] = 0.5 + y_scale * ny * nz;
        out[z_component] = z_base + z_scale * nz;
        out
    })
}

// ───────────── Distance Map ─────────────

struct Distance {
    metric: i64,
    above: bool,
}

impl Distance {
    fn f(&self, x: i64, i: i64, g: f32) -> f32 {
        let d = (x - i) as f32;
        match self.metric {
            1 => d.abs() + g,
            2 => d.abs().max(g),
            _ => (d * d + g * g).sqrt(),
        }
    }

    /// 兩個極小點的分界。
    fn sep(&self, i: i64, u: i64, gi: f32, gu: f32) -> i64 {
        match self.metric {
            1 => {
                if gu as f64 >= (gi + (u - i) as f32) as f64 + 1e-12 {
                    i64::from(i32::MAX / 4)
                } else if gi as f64 > (gu + (u - i) as f32) as f64 + 1e-12 {
                    i64::from(i32::MIN / 4)
                } else {
                    ((gu - gi) as i64 + u + i) / 2
                }
            }
            2 => {
                if gi <= gu {
                    (i + gu as i64).max((i + u) / 2)
                } else {
                    (u - gi as i64).min((i + u) / 2)
                }
            }
            _ => (u * u - i * i + (gu * gu - gi * gi) as i64) / (2 * (u - i)),
        }
    }

    /// 值大於 `threshold` 的像素到最近的其他像素的距離。
    fn transform(&self, src: &[f32], w: usize, h: usize, threshold: f32) -> Vec<f32> {
        let infinite = (w + h) as f32;
        let mut out = vec![0.0f32; w * h];
        // 第一趟:逐欄的垂直距離。
        for x in 0..w {
            out[x] = if src[x] > threshold { if self.above { infinite } else { 1.0 } } else { 0.0 };
            let mut y = 1;
            if out[x] > 1.0 {
                while y < h && src[x + y * w] > threshold {
                    out[x + y * w] = infinite;
                    y += 1;
                }
            }
            if y == h {
                continue;
            }
            for y in y..h {
                out[x + y * w] = if src[x + y * w] > threshold { 1.0 + out[x + (y - 1) * w] } else { 0.0 };
            }
            if !self.above {
                let last = x + (h - 1) * w;
                out[last] = out[last].min(1.0);
            }
            for y in (0..h - 1).rev() {
                out[x + y * w] = out[x + y * w].min(out[x + (y + 1) * w] + 1.0);
            }
        }
        // 第二趟:逐列。
        let edge = if self.above { infinite } else { 0.0 };
        let (mut s, mut t) = (vec![0i64; w + 2], vec![0i64; w + 2]);
        let mut g = vec![0.0f32; w + 2];
        for row in out.chunks_mut(w) {
            g[1..=w].copy_from_slice(row);
            (g[0], g[w + 1]) = (edge, edge);
            let mut q: isize = 0;
            (s[0], t[0]) = (0, 0);
            for u in 1..(w + 2) as i64 {
                while q >= 0 {
                    let k = q as usize;
                    if (self.f(t[k], s[k], g[s[k] as usize]) as f64) < self.f(t[k], u, g[u as usize]) as f64 + 1e-12 {
                        break;
                    }
                    q -= 1;
                }
                if q < 0 {
                    q = 0;
                    s[0] = u;
                } else {
                    let m = s[q as usize];
                    let from = self.sep(m, u, g[m as usize], g[u as usize]) + 1;
                    if from < (w + 1) as i64 {
                        q += 1;
                        s[q as usize] = u;
                        t[q as usize] = from;
                    }
                }
            }
            for u in (1..=w as i64).rev() {
                let m = s[q as usize];
                row[u as usize - 1] = if u == m { g[u as usize] } else { self.f(u, m, g[m as usize]) };
                if q > 0 && u == t[q as usize] {
                    q -= 1;
                }
            }
        }
        out
    }
}

fn distance_map(args: &Args) -> TileFn {
    let op = Distance { metric: arg(args, "metric", 0.0) as i64, above: arg(args, "edge-handling", 1.0) as i64 == 0 };
    let low = arg(args, "threshold-lo", 0.0001) as f32;
    let high = arg(args, "threshold-hi", 1.0) as f32;
    let averaging = arg(args, "averaging", 0.0).clamp(0.0, 1000.0) as u32;
    let normalize = arg(args, "normalize", 1.0) != 0.0;
    image(move |win| {
        let (w, h) = (win.layer.w as usize, win.layer.h as usize);
        let gray: Vec<f32> = win.px.iter().map(|p| 0.222_488_4 * p[0] + 0.716_903_7 * p[1] + 0.060_607_91 * p[2]).collect();
        let mut sum = if averaging == 0 {
            op.transform(&gray, w, h, low)
        } else {
            let mut sum = vec![0.0f32; w * h];
            for i in 0..averaging {
                let threshold = (i + 1) as f32 * (high - low) / (averaging + 1) as f32 + low;
                for (s, v) in sum.iter_mut().zip(op.transform(&gray, w, h, threshold)) {
                    *s += v;
                }
            }
            sum
        };
        if averaging > 0 || normalize {
            let max = if normalize { sum.iter().copied().fold(1e-12f32, f32::max) } else { averaging as f32 };
            for v in &mut sum {
                *v = *v * high / max;
            }
        }
        sum.into_iter().map(|v| [v, v, v, 1.0]).collect()
    })
}

pub(super) fn procs() -> Vec<NbhdProc> {
    let mut matrix: Vec<ParamSpec> = (0..5).flat_map(|x| (0..5).map(move |y| (x, y))).map(|(x, y)| float_param(&cell(x, y), &format!("({},{})", x + 1, y + 1), if (x, y) == (2, 2) { 1.0 } else { 0.0 }, (-1000.0, 1000.0))).collect();
    matrix.extend([
        float_param("divisor", "Divisor", 1.0, (-1000.0, 1000.0)),
        float_param("offset", "Offset", 0.0, (-1.0, 1.0)),
        bool_param("red", "Red channel", true),
        bool_param("green", "Green channel", true),
        bool_param("blue", "Blue channel", true),
        bool_param("alpha", "Alpha channel", true),
        bool_param("normalize", "Normalize", true),
        bool_param("alpha-weight", "Alpha-weighting", true),
        int_param("border", "Border", 1, (0.0, 4.0)),
    ]);
    vec![
        NbhdProc { info: info("gimp:convolution-matrix", &["Generic", "Convolution Matrix"], matrix), margin: |a| if arg(a, "border", 1.0) as i64 == 2 { super::WHOLE_LAYER } else { near(a) }, space: linear, build: convolution_matrix },
        NbhdProc {
            info: info(
                "gimp:distance-map",
                &["Generic", "Distance Map"],
                vec![
                    int_param("metric", "Metric", 0, (0.0, 2.0)),
                    int_param("edge-handling", "Edge handling", 1, (0.0, 1.0)),
                    float_param("threshold-lo", "Threshold low", 0.0001, (0.0, 1.0)),
                    float_param("threshold-hi", "Threshold high", 1.0, (0.0, 1.0)),
                    int_param("averaging", "Grayscale averaging", 0, (0.0, 1000.0)),
                    bool_param("normalize", "Normalize", true),
                ],
            ),
            margin: whole,
            space: linear,
            build: distance_map,
        },
        NbhdProc {
            info: info(
                "gimp:normal-map",
                &["Generic", "Normal Map"],
                vec![
                    float_param("scale", "Scale", 10.0, (0.0, 255.0)),
                    int_param("x-component", "X component", 0, (0.0, 2.0)),
                    int_param("y-component", "Y component", 1, (0.0, 2.0)),
                    bool_param("flip-x", "Flip X", false),
                    bool_param("flip-y", "Flip Y", false),
                    bool_param("full-z", "Full Z range", false),
                    bool_param("tileable", "Tileable", false),
                ],
            ),
            margin: whole,
            space: non_linear,
            build: normal_map,
        },
    ]
}
