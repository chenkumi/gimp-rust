//! Filters > Render > Pattern > Jigsaw(移植自 `plug-ins/common/jigsaw.c`,GPL-3.0-or-later)。
//!
//! 與原版的差異:凸塊朝向的亂數由 `seed` 決定(原版每次不同);四個方向的曲線與明暗規則寫成資料表。

use super::plugins::{planar, PluginProc};
use super::*;

const RIGHT: usize = 0;
const LEFT: usize = 1;
const UP: usize = 2;
const DOWN: usize = 3;

type Curve = Vec<(i64, i64)>;

/// `generate_bezier`。
fn bezier(px: [i64; 4], py: [i64; 4], steps: usize) -> Curve {
    let sigma = 1.0 / steps as f64;
    let mut t = 0.0;
    (0..steps)
        .map(|_| {
            t += sigma;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * t * u * u, 3.0 * t * t * u, t * t * t];
            let at = |p: [i64; 4]| (0..4).map(|i| w[i] * p[i] as f64).sum::<f64>();
            ((at(px) + 0.2) as i64, (at(py) + 0.2) as i64)
        })
        .collect()
}

/// 一半的凸塊:中線,以及往外、往內各 `blend_lines` 條(`init_*_bump`)。
struct Half {
    line: Curve,
    outer: Vec<Curve>,
    inner: Vec<Curve>,
}

fn half(px: [i64; 4], py: [i64; 4], vx: [i64; 4], vy: [i64; 4], steps: usize, blend_lines: i64) -> Half {
    let shifted = |k: i64| bezier(std::array::from_fn(|i| px[i] + k * vx[i]), std::array::from_fn(|i| py[i] + k * vy[i]), steps);
    Half { line: bezier(px, py, steps), outer: (1..=blend_lines).map(shifted).collect(), inner: (1..=blend_lines).map(|k| shifted(-k)).collect() }
}

/// 四個方向的兩半,依 `RIGHT`、`LEFT`、`UP`、`DOWN`。
fn bumps(tile_w: i64, tile_h: i64, steps: usize, blend_lines: i64) -> [[Half; 2]; 4] {
    const X: [f64; 6] = [0.0833, 0.2083, 0.2500, 0.2500, 0.2083, 0.0833];
    const Y: [f64; 6] = [0.1000, 0.2200, 0.1000, 0.1000, 0.4666, 0.1000];
    let cut = |v: f64| v as i64;
    let sideways = |sign: f64, horizontal: i64| {
        let x = |f: f64| cut(sign * f * tile_w as f64);
        let y = |f: f64| cut(f * tile_h as f64);
        let end = 2 * (tile_h / 8);
        [
            half([0, x(X[0]), x(X[1]), x(X[2])], [0, y(Y[0]), y(-Y[1]), y(Y[2])], [0, 0, 0, horizontal], [-1, -1, -1, 0], steps, blend_lines),
            half([x(X[3]), x(X[4]), x(X[5]), 0], [y(Y[3]), y(Y[4]), y(Y[5]), end], [horizontal, 0, 0, 0], [0, 1, 1, 1], steps, blend_lines),
        ]
    };
    let upright = |sign: f64, vertical: i64| {
        let x = |f: f64| cut(f * tile_w as f64);
        let y = |f: f64| cut(sign * f * tile_h as f64);
        let end = 2 * (tile_w / 8);
        [
            half([0, x(Y[0]), x(-Y[1]), x(Y[2])], [0, y(X[0]), y(X[1]), y(X[2])], [-1, -1, -1, 0], [0, 0, 0, vertical], steps, blend_lines),
            half([x(Y[3]), x(Y[4]), x(Y[5]), end], [y(X[3]), y(X[4]), y(X[5]), 0], [0, 1, 1, 1], [vertical, 0, 0, 0], steps, blend_lines),
        ]
    };
    [sideways(1.0, 1), sideways(-1.0, -1), upright(-1.0, -1), upright(1.0, 1)]
}

struct Canvas<'a> {
    px: &'a mut Vec<[u8; 4]>,
    w: i64,
    has_alpha: bool,
}

impl Canvas<'_> {
    /// 原版用線性位址判斷範圍(超出左右邊會繞到相鄰列)。
    fn at(&mut self, x: i64, y: i64) -> Option<&mut [u8; 4]> {
        let i = y * self.w + x;
        usize::try_from(i).ok().and_then(|i| self.px.get_mut(i))
    }

    fn draw(&mut self, x: i64, y: i64) {
        let has_alpha = self.has_alpha;
        if let Some(p) = self.at(x, y) {
            p[..3].fill(30);
            if has_alpha {
                p[3] = 255;
            }
        }
    }

    fn shade(&mut self, x: i64, y: i64, factor: f64) {
        if let Some(p) = self.at(x, y) {
            for c in &mut p[..3] {
                *c = (f64::from(*c) * factor).clamp(0.0, 255.0) as u8;
            }
        }
    }

    /// 沿曲線上明暗;`light(i)` 決定第 i 點打亮或壓暗,連續重複的位置只做一次。
    fn shade_curve(&mut self, curve: &[(i64, i64)], at: (i64, i64), delta: f64, light: impl Fn(usize) -> bool) {
        let mut last = None;
        for (i, &(x, y)) in curve.iter().enumerate() {
            let p = (x + at.0, y + at.1);
            let index = p.1 * self.w + p.0;
            if last != Some(index) {
                self.shade(p.0, p.1, if light(i) { 1.0 + delta } else { 1.0 - delta });
                last = Some(index);
            }
        }
    }

    fn bump(&mut self, side: usize, halves: &[Half; 2], at: (i64, i64), blend_lines: usize, amount: f64) {
        for (&(x1, y1), &(x2, y2)) in halves[0].line.iter().zip(&halves[1].line) {
            self.draw(x1 + at.0, y1 + at.1);
            self.draw(x2 + at.0, y2 + at.1);
        }
        let steps = halves[0].line.len();
        let mut delta = amount;
        for j in 0..blend_lines {
            let ([o1, o2], [i1, i2]) = ([&halves[0].outer[j], &halves[1].outer[j]], [&halves[0].inner[j], &halves[1].inner[j]]);
            if side == LEFT || side == UP {
                // darken_*_bump(外側)再 lighten_*_bump(內側)。
                let quarter = steps / 4;
                self.shade_curve(o1, at, delta, |_| false);
                self.shade_curve(o2, at, delta, |i| i >= quarter);
                self.shade_curve(i1, at, delta, |_| true);
                self.shade_curve(i2, at, delta, |i| i < quarter);
            } else {
                let split = steps as f64 / if side == RIGHT { 1.3 } else { 1.2 };
                self.shade_curve(i1, at, delta, |i| (i as f64) < split);
                self.shade_curve(i2, at, delta, |_| false);
                self.shade_curve(o1, at, delta, |i| (i as f64) >= split);
                self.shade_curve(o2, at, delta, |_| true);
            }
            delta -= amount / blend_lines as f64;
        }
    }

    /// 直線段(含兩側明暗)。`along` 是起訖,`across` 是固定座標;`light_shift` / `dark_shift` 讓出凸塊那一側。
    #[allow(clippy::too_many_arguments)]
    fn wall(&mut self, vertical: bool, across: i64, along: (i64, i64), dark_start: i64, light_end: i64, blend_lines: usize, amount: f64) {
        let point = |a: i64, c: i64| if vertical { (c, a) } else { (a, c) };
        for a in along.0..=along.1 {
            let (x, y) = point(a, across);
            self.draw(x, y);
        }
        let (mut dark, mut light) = ((along.0 + dark_start, along.1), (along.0, along.1 + light_end));
        let mut delta = amount;
        for j in 0..blend_lines as i64 {
            dark = (dark.0 + 1, dark.1 - 1);
            light = (light.0 + 1, light.1 - 1);
            for a in dark.0..=dark.1 {
                let (x, y) = point(a, across - j - 1);
                self.shade(x, y, 1.0 - delta);
            }
            for a in light.0..=light.1 {
                let (x, y) = point(a, across + j + 1);
                self.shade(x, y, 1.0 + delta);
            }
            delta -= amount / blend_lines as f64;
        }
    }

    fn wall_curve(&mut self, vertical: bool, curve: &[(i64, i64)], blend_lines: usize, amount: f64) {
        for &(x, y) in curve {
            self.draw(x, y);
        }
        let mut delta = amount;
        for j in 0..blend_lines as i64 {
            let shift = |k: i64| if vertical { (k, 0) } else { (0, k) };
            self.shade_curve(curve, shift(-j - 1), delta, |_| false);
            self.shade_curve(curve, shift(j + 1), delta, |_| true);
            delta -= amount / blend_lines as f64;
        }
    }
}

/// `generate_grid`:各磚的右(下)邊界;最後一個是影像邊緣。
fn grid(len: i64, tiles: i64) -> Vec<i64> {
    let size = len / tiles;
    let mut lines: Vec<i64> = (1..=tiles).map(|i| i * size).collect();
    let last = tiles as usize - 1;
    for carry in 0..(len % tiles) as usize {
        for line in lines.iter_mut().take(last).skip(carry) {
            *line += 1;
        }
    }
    lines[last] = len - 1;
    lines
}

struct Options {
    xtiles: i64,
    ytiles: i64,
    curved: bool,
    blend_lines: i64,
    amount: f64,
    seed: u64,
}

fn render(img: &mut Vec<[u8; 4]>, w: i64, h: i64, o: &Options) {
    let has_alpha = img.iter().any(|p| p[3] != 255);
    let (tile_w, tile_h) = (w / o.xtiles, h / o.ytiles);
    let steps = if o.xtiles < o.ytiles { w / o.xtiles * 2 } else { h / o.ytiles * 2 }.max(1) as usize;
    let shapes = bumps(tile_w, tile_h, steps, o.blend_lines);
    let (gridx, gridy) = (grid(w, o.xtiles), grid(h, o.ytiles));
    let mut state = o.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut coin = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state >> 32 & 1 == 1
    };
    let (lines, amount) = (o.blend_lines as usize, o.amount);
    let gap = o.blend_lines + 2;
    let mut c = Canvas { px: img, w, has_alpha };
    let cut = |v: f64| v as i64;

    // 直的邊界(`draw_[bezier_]vertical_border`)與橫的邊界。
    for vertical in [true, false] {
        let (count, tiles, tile, other) = if vertical { (o.xtiles - 1, o.ytiles, tile_h, tile_w) } else { (o.ytiles - 1, o.xtiles, tile_w, tile_h) };
        let (borders, ends) = if vertical { (&gridx, &gridy) } else { (&gridy, &gridx) };
        let start = 3 * (tile / 8);
        let end = start + 2 * (tile / 8);
        for &line in borders.iter().take(count as usize) {
            let mut offset = 0;
            for i in 0..tiles as usize {
                // 直邊界的 `right`、橫邊界的 `up`。
                let side = coin();
                let toward_low = if vertical { !side } else { side };
                for (from, to, first) in [(offset, offset + start, true), (offset + end, ends[i], false)] {
                    if o.curved {
                        let along = [from, from + cut(0.2 * tile as f64), from + cut(0.3 * tile as f64), to];
                        // WALL_X/YFACTOR 0.05,朝外那一側乘 FUDGE 1.2;直邊界 `right` 時往左、橫邊界非 `up` 時往上。
                        let flipped = if vertical { side } else { !side };
                        let bow = if flipped { line - cut(0.05 * other as f64) } else { cut(line as f64 + 0.05 * other as f64 * 1.2) };
                        let across = [line, bow, bow, line];
                        let curve = if vertical { bezier(across, along, steps) } else { bezier(along, across, steps) };
                        c.wall_curve(vertical, &curve, lines, amount);
                    } else {
                        // 直線:第一段的亮側、第二段的暗側在凸塊處多讓出 `blend_lines + 2`。
                        let (dark_start, light_end) = if first {
                            (0, if toward_low { gap } else { 0 })
                        } else {
                            (if toward_low { 0 } else { -gap }, 0)
                        };
                        let last = if first { to - 1 } else { to };
                        c.wall(vertical, line, (from, last), dark_start, light_end, lines, amount);
                    }
                    if first {
                        let (kind, at) = if vertical {
                            (if side { RIGHT } else { LEFT }, (line, offset + start))
                        } else {
                            (if side { UP } else { DOWN }, (offset + start, line))
                        };
                        c.bump(kind, &shapes[kind], at, lines, amount);
                    }
                }
                offset = ends[i];
            }
        }
    }
}

fn jigsaw(args: &Args) -> TileFn {
    let number = |name: &str, default: f64| match args.get(name) {
        Some(Value::Float(v)) => *v,
        Some(Value::Int(v)) => *v as f64,
        _ => default,
    };
    let options = Options {
        xtiles: number("x", 5.0).clamp(1.0, 20.0) as i64,
        ytiles: number("y", 5.0).clamp(1.0, 20.0) as i64,
        curved: number("style", 0.0) == 1.0,
        blend_lines: number("blend-lines", 3.0).clamp(0.0, 10.0) as i64,
        amount: number("blend-amount", 0.5).clamp(0.0, 1.0),
        seed: number("seed", 0.0) as u64,
    };
    planar(move |img, w, h| render(img, w as i64, h as i64, &options))
}

pub(super) fn register(r: &mut gimp_engine::ProcedureRegistry) {
    let mut info = info(
        "gimp:jigsaw",
        &["Render", "Pattern", "Jigsaw"],
        vec![
            int_param("x", "Horizontal tiles", 5, (1.0, 20.0)),
            int_param("y", "Vertical tiles", 5, (1.0, 20.0)),
            int_param("style", "Style (0 square, 1 curved)", 0, (0.0, 1.0)),
            int_param("blend-lines", "Bevel width", 3, (0.0, 10.0)),
            float_param("blend-amount", "Highlight", 0.5, (0.0, 1.0)),
            int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0)),
        ],
    );
    info.effect_capable = false;
    r.register(Arc::new(PluginProc { info, build: jigsaw })).expect("unique");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_spreads_the_remainder_and_the_cuts_are_drawn() {
        // 17 像素分 3 磚:餘數 2 依序加在內側邊界。
        assert_eq!(grid(17, 3), [6, 12, 16]);
        let mut img = vec![[200, 200, 200, 255]; 80 * 80];
        render(&mut img, 80, 80, &Options { xtiles: 2, ytiles: 2, curved: false, blend_lines: 0, amount: 0.5, seed: 1 });
        // 直邊界的起點在 x=40,顏色是固定的 30。
        assert_eq!(img[40], [30, 30, 30, 255]);
        assert_eq!(img[0], [200, 200, 200, 255]);
    }
}
