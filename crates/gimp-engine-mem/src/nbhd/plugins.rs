//! GIMP 自己的 C 外掛與幾個濾鏡(Despeckle、Destripe、NL Filter、Hot、Gradient / Palette Map、
//! Grid、Tileable Blur、Tile)。
//!
//! 移植自 GIMP(GPL-3.0-or-later)`plug-ins/common/{despeckle,destripe,nl-filter,hot,gradient-map,tile}.c`、
//! `plug-ins/script-fu/scripts/tileblur.scm` 與 GEGL `operations/common/grid.c`。
//! C 外掛只處理 8 位元非線性值(`R'G'B'A u8`),這裡一樣:高精度圖層會先量化成 8 位元。

use std::collections::VecDeque;
use std::sync::OnceLock;

use super::*;

/// `GIMP_RGB_LUMINANCE_*`。
fn luminance(r: f64, g: f64, b: f64) -> f64 {
    r * 0.222_488_40 + g * 0.716_903_69 + b * 0.060_607_91
}

/// 整個目標範圍一次算完的 8 位元演算法;分塊只是把結果切出來。
pub(super) fn planar(f: impl Fn(&mut Vec<[u8; 4]>, usize, usize) + Send + Sync + 'static) -> TileFn {
    let result: OnceLock<Vec<[u8; 4]>> = OnceLock::new();
    Box::new(move |win, out| {
        let all = result.get_or_init(|| {
            let mut img: Vec<[u8; 4]> = win.px.iter().map(|p| p.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect();
            f(&mut img, win.rect.w as usize, win.rect.h as usize);
            img
        });
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            let start = win.index(out.x, y);
            v.extend(all[start..start + out.w as usize].iter().map(|p| p.map(|c| c as f32 / 255.0)));
        }
        v
    })
}

/// 外掛:輸入窗口就是整個目標範圍(`gimp_drawable_mask_intersect` 的外接矩形),不能留成效果。
pub(super) struct PluginProc {
    pub(super) info: ProcedureInfo,
    pub(super) build: fn(&Args) -> TileFn,
}

impl Procedure for PluginProc {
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
        run_tiles(cx, &self.info, Space::NonLinear, |_| target, (self.build)(args))
    }
}

// ───────────────────────── Despeckle ─────────────────────────

const ADAPTIVE: u32 = 1;
const RECURSIVE: u32 = 2;

struct Histogram {
    levels: Vec<VecDeque<[u8; 4]>>,
    black: i32,
    white: i32,
    low: i32,
    high: i32,
    rest: i32,
}

impl Histogram {
    fn value(p: [u8; 4]) -> i32 {
        luminance(p[0] as f64, p[1] as f64, p[2] as f64) as u8 as i32
    }

    fn add(&mut self, p: [u8; 4]) {
        let v = Self::value(p);
        if v > self.black && v < self.white {
            self.levels[v as usize].push_back(p);
            self.rest += 1;
        } else {
            self.low += (v <= self.black) as i32;
            self.high += (v >= self.white) as i32;
        }
    }

    fn remove(&mut self, p: [u8; 4]) {
        let v = Self::value(p);
        if v > self.black && v < self.white {
            self.levels[v as usize].pop_front();
            self.rest -= 1;
        } else {
            self.low -= (v <= self.black) as i32;
            self.high -= (v >= self.white) as i32;
        }
    }

    /// 中位亮度裡隨機挑一個像素(GIMP 用 C 的 `rand()`;這裡是固定種子的 LCG,結果可重現)。
    fn median(&self, seed: &mut u32, default: [u8; 4]) -> [u8; 4] {
        if self.rest == 0 {
            return default;
        }
        let half = (self.rest as usize).div_ceil(2);
        let mut sum = 0;
        for level in &self.levels {
            sum += level.len();
            if sum >= half {
                *seed = seed.wrapping_mul(214_013).wrapping_add(2_531_011);
                return level[(*seed >> 16) as usize % level.len()];
            }
        }
        default
    }
}

fn despeckle(args: &Args) -> TileFn {
    let radius = (arg(args, "radius", 3.0) as i32).clamp(1, 30);
    let kind = arg(args, "type", ADAPTIVE as f64) as u32;
    let (black, white) = (arg(args, "black", 7.0) as i32, arg(args, "white", 248.0) as i32);
    planar(move |img, w, h| {
        let (width, height) = (w as i32, h as i32);
        let mut src = img.clone();
        let mut seed = 1u32;
        let mut adapt = radius;
        for y in 0..height {
            let mut hist = Histogram { levels: vec![VecDeque::new(); 256], black, white, low: 0, high: 0, rest: 0 };
            let (mut x0, mut y0) = (0, (y - adapt).max(0));
            let (mut x1, mut y1) = (adapt.min(width - 1), (y + adapt).min(height - 1));
            for j in y0..=y1 {
                for i in x0..=x1 {
                    hist.add(src[(j * width + i) as usize]);
                }
            }
            for x in 0..width {
                let (ny0, ny1) = ((y - adapt).max(0), (y + adapt).min(height - 1));
                let (nx0, nx1) = ((x - adapt).max(0), (x + adapt).min(width - 1));
                // `update_histogram`:舊窗口減掉離開的部分,加上進入的部分。
                let each = |xs: std::ops::RangeInclusive<i32>, ys: std::ops::RangeInclusive<i32>, hist: &mut Histogram, add: bool| {
                    if xs.is_empty() {
                        return;
                    }
                    for j in ys {
                        for i in xs.clone() {
                            let p = src[(j * width + i) as usize];
                            if add { hist.add(p) } else { hist.remove(p) }
                        }
                    }
                };
                each(x0..=nx0 - 1, y0..=y1, &mut hist, false);
                each(nx0..=nx1, y0..=ny0 - 1, &mut hist, false);
                each(nx0..=nx1, ny1 + 1..=y1, &mut hist, false);
                each(x1 + 1..=nx1, ny0..=ny1, &mut hist, true);
                each(nx0..=x1, ny0..=y0 - 1, &mut hist, true);
                each(x0..=x1, y1 + 1..=ny1, &mut hist, true);
                (x0, y0, x1, y1) = (nx0, ny0, nx1, ny1);

                let at = (y * width + x) as usize;
                let pixel = hist.median(&mut seed, src[at]);
                if kind & RECURSIVE != 0 {
                    hist.remove(src[at]);
                    src[at] = pixel;
                    hist.add(pixel);
                }
                img[at] = pixel;
                if kind & ADAPTIVE != 0 {
                    if hist.low >= adapt || hist.high >= adapt {
                        adapt = (adapt + 1).min(radius);
                    } else if adapt > 1 {
                        adapt -= 1;
                    }
                }
            }
        }
    })
}

// ───────────────────────── Destripe ─────────────────────────

fn destripe(args: &Args) -> TileFn {
    let avg = (arg(args, "avg-width", 36.0) as i64).clamp(2, 100);
    let histogram = arg(args, "create-histogram", 0.0) != 0.0;
    planar(move |img, w, h| {
        let extend = avg / 2;
        for c in 0..3 {
            let mut hist = vec![0i64; w];
            for row in img.chunks_exact(w) {
                for (sum, p) in hist.iter_mut().zip(row) {
                    *sum += p[c] as i64;
                }
            }
            let (mut sum, mut count) = (0i64, 0i64);
            let mut corr = vec![0i64; w];
            for x in -extend..w as i64 {
                if x + extend < w as i64 {
                    sum += hist[(x + extend) as usize];
                    count += 1;
                }
                if x - extend >= 0 {
                    sum -= hist[(x - extend) as usize];
                    count -= 1;
                }
                if x >= 0 {
                    let own = hist[x as usize];
                    corr[x as usize] = if own != 0 { ((sum / count - own) << 10) / own } else { i32::MAX as i64 };
                }
            }
            for y in 0..h {
                for x in 0..w {
                    let v = img[y * w + x][c] as i64;
                    let shift = (v * corr[x]) >> 10;
                    img[y * w + x][c] = (if histogram { 128 + shift } else { v + shift }).clamp(0, 255) as u8;
                }
            }
        }
    })
}

// ───────────────────────── NL Filter ─────────────────────────

/// `triang_area`:方形與直角三角形的重疊面積;`tt` 是三角形朝向(0 NW、1 NE、2 SW、3 SE)。
#[allow(clippy::too_many_arguments)]
fn triang_area(rx0: f64, ry0: f64, rx1: f64, ry1: f64, tx0: f64, ty0: f64, tx1: f64, ty1: f64, tt: u32) -> f64 {
    let (mut rx0, mut ry0, mut rx1, mut ry1, mut tx0, mut ty0, mut tx1, mut ty1) = (rx0, ry0, rx1, ry1, tx0, ty0, tx1, ty1);
    if tt & 2 != 0 {
        (ry0, ry1) = (-ry1, -ry0);
        (ty0, ty1) = (-ty1, -ty0);
    }
    if tt & 1 != 0 {
        (rx0, rx1) = (-rx1, -rx0);
        (tx0, tx1) = (-tx1, -tx0);
    }
    rx0 = rx0.max(tx0);
    ry0 = ry0.max(ty0);
    rx1 = rx1.min(tx1);
    ry1 = ry1.min(ty1);
    if rx1 <= rx0 || ry1 <= ry0 {
        return 0.0;
    }
    let b = (tx1 - tx0) / (ty1 - ty0);
    let a = tx0 - b * ty0;
    let d = (ty1 - ty0) / (tx1 - tx0);
    let c = ty0 - d * tx0;
    let whole = (rx1 - rx0) * (ry1 - ry0);
    let mut side = 0;
    let mut ly1 = ry1;
    let mut lx1 = a + b * ly1;
    if lx1 <= rx0 {
        return whole;
    } else if lx1 > rx1 {
        lx1 = rx1;
        ly1 = c + d * lx1;
        if ly1 <= ry0 {
            return whole;
        }
        side = 1;
    }
    let mut lx0 = rx0;
    let mut ly0 = c + d * lx0;
    if ly0 >= ry1 {
        return whole;
    } else if ly0 < ry0 {
        ly0 = ry0;
        lx0 = a + b * ly0;
        if lx0 >= rx1 {
            return whole;
        }
        side |= 2;
    }
    match side {
        0 => whole - 0.5 * (lx1 - rx0) * (ry1 - ly0),
        1 => (rx1 - rx0) * (ly0 - ry0) + 0.5 * (rx1 - rx0) * (ly1 - ly0),
        2 => (rx1 - lx1) * (ry1 - ry0) + 0.5 * (lx1 - lx0) * (ry1 - ry0),
        _ => 0.5 * (rx1 - lx0) * (ly1 - ry0),
    }
}

/// `hex_area`:以 `(sx, sy)` 為中心的像素方形與以 `(hx, hy)` 為中心、寬 `d` 的六邊形的重疊面積。
fn hex_area(sx: f64, sy: f64, hx: f64, hy: f64, d: f64) -> f64 {
    let (sx0, sy0, sx1, sy1) = (sx - 0.5, sy - 0.5, sx + 0.5, sy + 0.5);
    let (hx0, hx1, hx2) = (hx - d / 2.0, hx, hx + d / 2.0);
    let (hy0, hy1, hy2, hy3) = (hy - 0.577_350_269_2 * d, hy - 0.288_675_134_6 * d, hy + 0.288_675_134_6 * d, hy + 0.577_350_269_2 * d);
    let rect = (sx1.min(hx2) - sx0.max(hx0)).max(0.0) * (sy1.min(hy2) - sy0.max(hy1)).max(0.0);
    triang_area(sx0, sy0, sx1, sy1, hx0, hy2, hx1, hy3, 0)
        + triang_area(sx0, sy0, sx1, sy1, hx1, hy2, hx2, hy3, 1)
        + rect
        + triang_area(sx0, sy0, sx1, sy1, hx0, hy0, hx1, hy1, 2)
        + triang_area(sx0, sy0, sx1, sy1, hx1, hy0, hx2, hy1, 3)
}

/// `nlfiltInit` 的查表與 `atfilt0`–`atfilt5`。
struct Nl {
    /// V0–V3、M0–M2、H0–H3,各 256 項,8 位定點。
    tables: [[i32; 256]; 11],
    fraction: f64,
    noise: i32,
    kind: u8,
}

impl Nl {
    fn new(alpha: f64, radius: f64, filter: u32) -> Self {
        let (kind, mean, middle, fraction);
        let (mut alpha, mut noise) = (alpha, 0);
        match filter {
            // alpha-trim
            0 => {
                alpha /= 2.0;
                let n = (0.5 - alpha) * 12.0 + 1.0;
                (mean, middle) = (1.0 / n, 1.0 / n);
                (kind, fraction) = if alpha == 0.0 {
                    (0u8, 0.0)
                } else if alpha < 1.0 / 6.0 {
                    (1, (7.0 - n) / 2.0)
                } else if alpha < 1.0 / 3.0 {
                    (2, (5.0 - n) / 2.0)
                } else {
                    (3, (3.0 - n) / 2.0)
                };
            }
            // optimal estimation
            1 => {
                (kind, mean, middle, fraction) = (5, 1.0, 1.0, 1.0 / 7.0);
                let v = (alpha * 255.0) as i32;
                noise = v * v / 8;
            }
            // edge enhancement
            _ => {
                if alpha == 1.0 {
                    alpha = 0.99;
                }
                let m = -alpha / ((1.0 - alpha) * 7.0);
                (kind, mean, middle, fraction) = (4, m, 1.0 / (1.0 - alpha) + m, 0.0);
            }
        }
        let (hx, hy) = (radius / 2.0, 3.0 * radius / 12.0f64.sqrt());
        let (ts, ms) = (mean / (radius * hy), middle / (radius * hy));
        let areas = [
            hex_area(0.0, 0.0, hx, hy, radius) * ts,
            hex_area(0.0, 1.0, hx, hy, radius) * ts,
            hex_area(1.0, 1.0, hx, hy, radius) * ts,
            hex_area(1.0, 0.0, hx, hy, radius) * ts,
            hex_area(0.0, 0.0, 0.0, 0.0, radius) * ms,
            hex_area(0.0, 1.0, 0.0, 0.0, radius) * ms,
            hex_area(0.0, -1.0, 0.0, 0.0, radius) * ms,
            hex_area(0.0, 0.0, radius, 0.0, radius) * ts,
            hex_area(1.0, 1.0, radius, 0.0, radius) * ts,
            hex_area(1.0, 0.0, radius, 0.0, radius) * ts,
            hex_area(1.0, -1.0, radius, 0.0, radius) * ts,
        ];
        let tables = areas.map(|a| std::array::from_fn(|i| (i as f64 * a * 256.0 + 0.5) as i32));
        Self { tables, fraction, noise, kind }
    }

    /// `p`:中心、左、左下、下、右下、右、右上、上、左上(`nlfiltRow` 的順序)。
    fn apply(&self, p: [usize; 9]) -> u8 {
        let t = |table: usize, i: usize| self.tables[table][p[i]];
        let (v, m, h) = (0, 4, 7);
        let hex = [
            t(m, 0) + t(m + 1, 3) + t(m + 2, 7),
            t(h, 0) + t(h + 1, 2) + t(h + 2, 1) + t(h + 3, 8),
            t(v, 0) + t(v + 1, 3) + t(v + 2, 2) + t(v + 3, 1),
            t(v, 0) + t(v + 1, 3) + t(v + 2, 4) + t(v + 3, 5),
            t(h, 0) + t(h + 1, 4) + t(h + 2, 5) + t(h + 3, 6),
            t(v, 0) + t(v + 1, 7) + t(v + 2, 6) + t(v + 3, 5),
            t(v, 0) + t(v + 1, 7) + t(v + 2, 8) + t(v + 3, 1),
        ];
        let sum: i32 = hex.iter().sum();
        let trim = |n: i32| ((n >> 8) as f64 * self.fraction * 256.0 + 0.5) as i32;
        let mut sorted = hex;
        sorted.sort_unstable();
        let out = match self.kind {
            0 => sum >> 8,
            1 => (sum - trim(sorted[6] + sorted[0])) >> 8,
            2 => (sum - sorted[6] - sorted[0] - trim(sorted[5] + sorted[1])) >> 8,
            3 => (sum - sorted[6] - sorted[5] - sorted[0] - sorted[1] - trim(sorted[4] + sorted[2])) >> 8,
            4 => sum.max(0) >> 8,
            _ => {
                // `AVEDIV[SCTOCSC(sum)]` 與 `SQUARE[NOCSVAL + SCTOCSC(x)]` 兩個查表。
                let mean = ((sum >> 6) << 6) / 7;
                let square = |x: i32| {
                    let v = (x >> 6) << 6;
                    ((v as i64 * v as i64) >> 18) as i32
                };
                let variance: i32 = hex.iter().map(|&h| square(h - mean)).sum();
                let centre = hex[0] - mean;
                let estimate = if variance != 0 { mean + (variance as i64 * centre as i64 / (variance + self.noise) as i64) as i32 } else { centre };
                (estimate.max(0) + 128) >> 8
            }
        };
        out.clamp(0, 255) as u8
    }
}

fn nl_filter(args: &Args) -> TileFn {
    let nl = Nl::new(arg(args, "alpha", 0.3), arg(args, "radius", 1.0 / 3.0), arg(args, "filter", 0.0) as u32);
    planar(move |img, w, h| {
        let src = img.clone();
        for y in 0..h {
            let (above, below) = (y.saturating_sub(1), (y + 1).min(h - 1));
            for x in 0..w {
                let (left, right) = (x.saturating_sub(1), (x + 1).min(w - 1));
                for c in 0..4 {
                    let at = |i: usize, j: usize| src[j * w + i][c] as usize;
                    img[y * w + x][c] = nl.apply([
                        at(x, y), at(left, y), at(left, below), at(x, below), at(right, below),
                        at(right, y), at(right, above), at(x, above), at(left, above),
                    ]);
                }
            }
        }
    })
}

// ───────────────────────── Hot ─────────────────────────

/// `hot.c`:超出 NTSC / PAL 可播範圍的像素,降亮度、降飽和度或塗黑。
/// `mask-only`(GIMP 的 New layer):沒超出的像素變透明,給疊在上面的新圖層用。
fn hot(args: &Args) -> TileFn {
    let pal = arg(args, "mode", 0.0) != 0.0;
    let action = arg(args, "action", 0.0) as u32;
    let mask_only = arg(args, "mask-only", 0.0) != 0.0;
    let (pedestal, gamma) = if pal { (0.0, 2.8) } else { (7.5, 2.2) };
    let code: [[f64; 3]; 3] = if pal {
        [[0.2989, 0.5866, 0.1144], [-0.1473, -0.2891, 0.4364], [0.6149, -0.5145, -0.1004]]
    } else {
        [[0.2989, 0.5866, 0.1144], [0.5959, -0.2741, -0.3218], [0.2113, -0.5227, 0.3113]]
    };
    const SCALE: f64 = 8192.0;
    let chroma_lim = 50.0 / (100.0 - pedestal);
    let compos_lim = (110.0 - pedestal) / (100.0 - pedestal);
    let chroma2 = ((chroma_lim * SCALE + 0.5) as i64).pow(2);
    let compos = (compos_lim * SCALE + 0.5) as i64;
    let gc = move |x: f64| x.powf(1.0 / gamma);
    let inv_gc = move |x: f64| x.powf(gamma);
    let tab: [[[i64; 256]; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| std::array::from_fn(|v| (SCALE * gc(v as f64 / 255.0) * code[i][j] + 0.5) as i64)));
    let encode = |v: f64| (v * 255.0 + 0.5) as i32 as u8;
    pixelwise(move |win, x, y| {
        let px = win.raw(x, y);
        let rgb = [0, 1, 2].map(|c| (px[c].clamp(0.0, 1.0) * 255.0 + 0.5) as usize);
        let [y_, i, q] = [0, 1, 2].map(|k| tab[k][0][rgb[0]] + tab[k][1][rgb[1]] + tab[k][2][rgb[2]]);
        if i * i + q * q <= chroma2 && i * i + q * q <= (compos - y_).pow(2) {
            return if mask_only { [0.0; 4] } else { px };
        }
        if action == 2 {
            return [0.0, 0.0, 0.0, px[3]];
        }
        let fy = y_ as f64 / SCALE;
        let fc = (i as f64 / SCALE).hypot(q as f64 / SCALE);
        let p = rgb.map(|v| v as f64 / 255.0);
        let out = if action == 0 {
            let scale = (chroma_lim / fc).min(compos_lim / (fy + fc)).powf(gamma);
            p.map(|v| encode(scale * v))
        } else {
            let scale = (chroma_lim / fc).min((compos_lim - fy) / fc);
            let g = p.map(gc);
            let grey = g[0] * code[0][0] + g[1] * code[0][1] + g[2] * code[0][2];
            g.map(|v| encode(inv_gc(grey + scale * (v - grey))))
        };
        [out[0] as f32 / 255.0, out[1] as f32 / 255.0, out[2] as f32 / 255.0, px[3]]
    })
}

// ───────────────────────── Gradient Map / Palette Map ─────────────────────────

const SAMPLES: usize = 2048;

fn colors(args: &Args, name: &str) -> Vec<[f32; 4]> {
    match args.get(name) {
        Some(Value::List(v)) => v.iter().filter_map(|c| match c { Value::Color(c) => Some([c.r, c.g, c.b, c.a]), _ => None }).collect(),
        _ => Vec::new(),
    }
}

/// `gradient-map.c` 的 `map`:以非線性亮度(`Y'`)查 `samples`,結果的 alpha 乘上原本的 alpha。
/// 沒給顏色時用黑到白的漸層(只有直接呼叫程序時會遇到;介面一定會帶目前的漸層或色盤)。
fn mapped(samples: Vec<[f32; 4]>, interpolate: bool) -> impl Fn([f32; 4]) -> [f32; 4] + Send + Sync + 'static {
    let samples = if samples.is_empty() { vec![[0.0, 0.0, 0.0, 1.0], [1.0; 4]] } else { samples };
    let n = samples.len();
    let table: Vec<[f32; 4]> = if interpolate {
        (0..SAMPLES)
            .map(|i| {
                let at = i as f32 / (SAMPLES - 1) as f32 * (n - 1) as f32;
                let (a, f) = (at.floor() as usize, at.fract());
                let b = (a + 1).min(n - 1);
                std::array::from_fn(|c| samples[a][c] * (1.0 - f) + samples[b][c] * f)
            })
            .collect()
    } else {
        (0..SAMPLES).map(|i| samples[(i * n / SAMPLES).min(n - 1)]).collect()
    };
    move |px: [f32; 4]| {
        let linear = convert([px[0], px[1], px[2]], Space::NonLinear, Space::Linear);
        let lum = luminance(linear[0] as f64, linear[1] as f64, linear[2] as f64) as f32;
        let val = convert([lum; 3], Space::Linear, Space::NonLinear)[0].clamp(0.0, 1.0) * (SAMPLES - 1) as f32;
        let s = if interpolate {
            let (a, f) = (val.floor() as usize, val.fract());
            let b = (val.ceil() as usize).min(SAMPLES - 1);
            std::array::from_fn(|c| table[a][c] * (1.0 - f) + table[b][c] * f)
        } else {
            table[val as usize]
        };
        [s[0], s[1], s[2], s[3] * px[3]]
    }
}

fn map(samples: Vec<[f32; 4]>, interpolate: bool) -> TileFn {
    let f = mapped(samples, interpolate);
    pixelwise(move |win, x, y| f(win.raw(x, y)))
}

/// `samples`:`gimp_gradient_get_uniform_samples` 的結果(介面依目前漸層取樣)。
fn gradient_map(args: &Args) -> TileFn {
    map(colors(args, "colors"), true)
}

/// `colors`:色盤的顏色,依序。
fn palette_map(args: &Args) -> TileFn {
    map(colors(args, "colors"), false)
}

/// `gimp:gradient-map` 的單一像素版(穿透群組的調整直接套用時)。
pub(crate) fn gradient_map_pixel(args: &Args) -> impl Fn([f32; 4]) -> [f32; 4] + Send + Sync + 'static {
    mapped(colors(args, "colors"), true)
}

// ───────────────────────── Grid ─────────────────────────

/// `gegl:grid`:格線用線色,其餘透明。它沒有輸入,GIMP(`gimpdrawablefilter.c`)把這類運算的輸出以 Normal 疊在原圖上。
fn grid(args: &Args) -> TileFn {
    let int = |name, default: f64| arg(args, name, default) as i32;
    let (cw, ch) = (int("x", 32.0).max(1), int("y", 32.0).max(1));
    let (ox, oy) = (int("x-offset", 0.0), int("y-offset", 0.0));
    let (lw, lh) = (int("line-width", 4.0), int("line-height", 4.0));
    let color = if args.get("line-color").is_some() { super::linear_color(args, "line-color") } else { [0.0, 0.0, 0.0, 1.0] };
    pixelwise(move |win, x, y| {
        let under = win.raw(x, y);
        let (lx, ly) = (x - win.layer.x, y - win.layer.y);
        if (lx - ox).rem_euclid(cw) >= lw && (ly - oy).rem_euclid(ch) >= lh {
            return under;
        }
        let rest = under[3] * (1.0 - color[3]);
        let alpha = color[3] + rest;
        let mix = |c: usize| if alpha > 0.0 { (color[c] * color[3] + under[c] * rest) / alpha } else { 0.0 };
        [mix(0), mix(1), mix(2), alpha]
    })
}

// ───────────────────────── Tileable Blur / Tile ─────────────────────────

/// `tileblur.scm`:把圖層拼成 3×3 再做高斯模糊(標準差 0.32 × 半徑),取中間那塊,等於邊界繞回的模糊。
fn tile_blur(args: &Args) -> TileFn {
    let radius = arg(args, "radius", 5.0).max(0.0) as f32;
    let (vertical, horizontal) = (arg(args, "vertical", 1.0) != 0.0, arg(args, "horizontal", 1.0) != 0.0);
    let (sx, sy) = (if horizontal { 0.32 * radius } else { 0.0 }, if vertical { 0.32 * radius } else { 0.0 });
    let result: OnceLock<Vec<[f32; 4]>> = OnceLock::new();
    Box::new(move |win, out| {
        let l = win.layer;
        let pad = (3.0 * sx.max(sy)).ceil() as i32 + 1;
        let (w, h) = ((l.w as i32 + 2 * pad) as usize, (l.h as i32 + 2 * pad) as usize);
        let plane = result.get_or_init(|| {
            let mut plane: Vec<[f32; 4]> = (0..h as i32)
                .flat_map(|y| (0..w as i32).map(move |x| (x, y)))
                .map(|(x, y)| premultiply(win.get(l.x + x - pad, l.y + y - pad, Abyss::Loop)))
                .collect();
            gblur::blur(&mut plane, w, h, sx, sy);
            plane
        });
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                v.push(unpremultiply(plane[(y - l.y + pad) as usize * w + (x - l.x + pad) as usize]));
            }
        }
        v
    })
}

/// `tile.c` 的 `gegl:tile`:左上角 `width × height` 的內容鋪滿整層。
fn tile(args: &Args) -> TileFn {
    let (w, h) = (arg(args, "width", 1.0).max(1.0) as i32, arg(args, "height", 1.0).max(1.0) as i32);
    pixelwise(move |win, x, y| {
        let l = win.layer;
        win.raw(l.x + (x - l.x) % w.min(l.w as i32), l.y + (y - l.y) % h.min(l.h as i32))
    })
}

/// Zealous Crop 的搬移:保留的列與欄依序靠左上。
fn compact(args: &Args) -> TileFn {
    let list = |name: &str| -> Vec<i32> {
        match args.get(name) {
            Some(Value::List(v)) => v.iter().filter_map(|x| match x { Value::Int(i) => Some(*i as i32), _ => None }).collect(),
            _ => Vec::new(),
        }
    };
    let (rows, cols) = (list("rows"), list("cols"));
    pixelwise(move |win, x, y| {
        let l = win.layer;
        match (cols.get((x - l.x) as usize), rows.get((y - l.y) as usize)) {
            (Some(&cx), Some(&ry)) => win.raw(l.x + cx, l.y + ry),
            _ => win.raw(x, y),
        }
    })
}

pub(super) fn register(r: &mut gimp_engine::ProcedureRegistry) {
    let plugin = |name: &str, menu: &[&str], params: Vec<ParamSpec>, build: fn(&Args) -> TileFn| {
        let mut info = info(name, menu, params);
        info.effect_capable = false;
        Arc::new(PluginProc { info, build })
    };
    for p in [
        plugin(
            "gimp:despeckle",
            &["Enhance", "Despeckle"],
            vec![int_param("radius", "Radius", 3, (1.0, 30.0)), int_param("type", "Filter type", 1, (0.0, 3.0)), int_param("black", "Black level", 7, (-1.0, 255.0)), int_param("white", "White level", 248, (0.0, 256.0))],
            despeckle,
        ),
        plugin("gimp:destripe", &["Enhance", "Destripe"], vec![int_param("avg-width", "Width", 36, (2.0, 100.0)), bool_param("create-histogram", "Create histogram", false)], destripe),
        plugin(
            "gimp:nl-filter",
            &["Enhance", "NL Filter"],
            vec![float_param("alpha", "Alpha", 0.3, (0.0, 1.0)), float_param("radius", "Radius", 1.0 / 3.0, (1.0 / 3.0, 1.0)), int_param("filter", "Filter", 0, (0.0, 2.0))],
            nl_filter,
        ),
    ] {
        r.register(p).expect("unique");
    }
    let color = |name: &str, label: &str| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: None, range: None };
    let list = |name: &str, label: &str| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::String, default: None, range: None };
    let procs = [
        NbhdProc {
            info: info("gimp:hot", &["Colors", "Hot"], vec![int_param("mode", "Mode", 0, (0.0, 1.0)), int_param("action", "Action", 0, (0.0, 2.0)), bool_param("mask-only", "Create a new layer", true)]),
            margin: |_| 0,
            space: |_| Space::NonLinear,
            build: hot,
        },
        NbhdProc { info: info("gimp:gradient-map", &["Map", "Gradient Map"], vec![list("colors", "Colors")]), margin: |_| 0, space: |_| Space::NonLinear, build: gradient_map },
        NbhdProc { info: info("gimp:palette-map", &["Map", "Palette Map"], vec![list("colors", "Colors")]), margin: |_| 0, space: |_| Space::NonLinear, build: palette_map },
        NbhdProc {
            info: info(
                "gegl:grid",
                &["Render", "Grid"],
                vec![
                    int_param("x", "Width", 32, (1.0, 4096.0)),
                    int_param("y", "Height", 32, (1.0, 4096.0)),
                    int_param("x-offset", "Offset X", 0, (-4096.0, 4096.0)),
                    int_param("y-offset", "Offset Y", 0, (-4096.0, 4096.0)),
                    int_param("line-width", "Line width", 4, (0.0, 4096.0)),
                    int_param("line-height", "Line height", 4, (0.0, 4096.0)),
                    color("line-color", "Color"),
                ],
            ),
            margin: |_| 0,
            space: |_| Space::Linear,
            build: grid,
        },
        NbhdProc {
            info: info("gimp:tile-blur", &["Blur", "Tileable Blur"], vec![float_param("radius", "Radius", 5.0, (0.0, 128.0)), bool_param("vertical", "Blur vertically", true), bool_param("horizontal", "Blur horizontally", true)]),
            margin: |_| WHOLE_LAYER,
            space: |_| Space::Linear,
            build: tile_blur,
        },
        NbhdProc { info: info("gimp:tile", &["Map", "Tile"], vec![int_param("width", "Source width", 1, (1.0, 524288.0)), int_param("height", "Source height", 1, (1.0, 524288.0))]), margin: |_| WHOLE_LAYER, space: |_| Space::Stored, build: tile },
        NbhdProc { info: info("gimp:compact", &["Map", "Compact"], vec![list("rows", "Rows"), list("cols", "Columns")]), margin: |_| WHOLE_LAYER, space: |_| Space::Stored, build: compact },
    ];
    for p in procs {
        r.register(Arc::new(p)).expect("unique");
    }
}
