//! Filters / Distorts 的 Mosaic。
//!
//! 移植自 GEGL `operations/common-gpl3+/mosaic.c`(GPL-3.0-or-later)。保留原始碼的行為:梯度只看紅色通道
//! (`find_max_gradient` 沒有前進指標),定位格點時第二個亂數的座標是對調的。
//! 未對齊:Rough tile surface 的亂數用種子決定(GEGL 是 `g_random_double`);種子預設 0(GEGL 是隨機)。

use std::sync::OnceLock;

use gimp_engine::extension::{Args, ParamSpec, ParamType};
use gimp_engine::{Rect, Rgba, Value};

use super::{arg, bool_param, float_param, info, int_param, NbhdProc, TileFn, Win};
use crate::colorprocs::{eotf, Space};
use crate::gegl_random::{GRand, GeglRandom};

const MAG_THRESHOLD: f32 = 7.5 / 255.0;
const COUNT_THRESHOLD: f64 = 0.1;
const MAX_POINTS: usize = 12;
const SUPERSAMPLE: i32 = 3;

type Point = (f64, f64);

#[derive(Clone, Copy)]
struct Options {
    tile_size: f64,
    tile_height: f64,
    neatness: f64,
    variation: f64,
    averaging: bool,
    rough: bool,
    split: bool,
    spacing: f64,
    antialias: bool,
    joints: [f32; 4],
    light: [f32; 4],
    direction: f64,
}

/// 一維卷積的核心:`[-3, 3]`,平滑或微分(`make_curve` / `make_curve_d`,σ = 1),已除以正規化值。
fn curve(derivative: bool) -> [f32; 7] {
    let mut c: [f32; 7] = std::array::from_fn(|k| {
        let i = k as f32 - 3.0;
        let g = (-(i * i) / 2.0).exp();
        if derivative {
            i * g
        } else {
            g
        }
    });
    let total: f32 = if derivative { 2.0 * c[4..].iter().sum::<f32>() } else { c.iter().sum() };
    c.iter_mut().for_each(|v| *v /= total);
    c
}

/// `gaussian_deriv` 之後取紅色通道(`find_max_gradient`)。`horizontal`:沿 x 微分。
fn derivative(red: &[f32], w: usize, h: usize, horizontal: bool) -> Vec<f32> {
    let pass = |source: &[f32], along_x: bool, derive: bool| -> Vec<f32> {
        let k = curve(derive);
        (0..w * h)
            .map(|at| {
                let (x, y) = ((at % w) as isize, (at / w) as isize);
                let sum: f32 = (-3isize..=3)
                    .map(|d| {
                        let (sx, sy) = if along_x { ((x + d).clamp(0, w as isize - 1), y) } else { (x, (y + d).clamp(0, h as isize - 1)) };
                        source[sy as usize * w + sx as usize] * k[(d + 3) as usize]
                    })
                    .sum();
                (sum + if derive { 0.5 } else { 0.0 }).clamp(0.0, 1.0)
            })
            .collect()
    };
    let columns = pass(red, false, !horizontal);
    pass(&columns, true, horizontal)
}

/// `convert_segment`:多邊形一邊在各掃描線上的最左、最右。
fn segment(from: (i32, i32), to: (i32, i32), offset: i32, min: &mut [i32], max: &mut [i32]) {
    let ((mut x1, mut y1), (mut x2, mut y2)) = (from, to);
    if y1 > y2 {
        std::mem::swap(&mut x1, &mut x2);
        std::mem::swap(&mut y1, &mut y2);
    }
    if y1 == y2 {
        return;
    }
    let step = (x2 - x1) as f64 / (y2 - y1) as f64;
    let mut x = x1 as f64 + 0.5 * step;
    for y in y1..y2 {
        if let Some(at) = usize::try_from(y - offset).ok().filter(|&i| i < min.len()) {
            min[at] = (min[at] as f64).min(x) as i32;
            max[at] = (max[at] as f64).max(x) as i32;
        }
        x += step;
    }
}

/// 掃描線:`scale` 倍座標下每列的 `[左, 右)`,以及整數外框。
fn scanlines(poly: &[Point], scale: i32) -> (Vec<i32>, Vec<i32>, [i32; 4]) {
    let extent = |f: fn(f64, f64) -> f64, pick: fn(&Point) -> f64| poly.iter().map(pick).reduce(f).unwrap_or(0.0) as i32;
    let bounds = [extent(f64::min, |p| p.0), extent(f64::min, |p| p.1), extent(f64::max, |p| p.0), extent(f64::max, |p| p.1)];
    let rows = ((bounds[3] - bounds[1]) * scale).max(0) as usize;
    let mut min = vec![bounds[2] * scale; rows];
    let mut max = vec![bounds[0] * scale; rows];
    for i in 0..poly.len() {
        let (a, b) = (poly[(i + poly.len() - 1) % poly.len()], poly[i]);
        segment((a.0 as i32 * scale, a.1 as i32 * scale), (b.0 as i32 * scale, b.1 as i32 * scale), bounds[1] * scale, &mut min, &mut max);
    }
    (min, max, bounds)
}

/// `SpecVec`:一條邊與它受光的程度。
struct Edge {
    a: Point,
    b: Point,
    light: f64,
}

impl Edge {
    fn distance(&self, x: f32, y: f32) -> f32 {
        let (ax, ay, bx, by) = (self.a.0 as f32, self.a.1 as f32, self.b.0 as f32, self.b.1 as f32);
        let (wx, wy) = (bx - ax, by - ay);
        let l2 = wx * wx + wy * wy;
        let t = if l2 < f32::EPSILON { 0.0 } else { (((x - ax) * wx + (y - ay) * wy) / l2).clamp(0.0, 1.0) };
        (x - ax - t * wx).hypot(y - ay - t * wy)
    }
}

struct Mosaic<'a> {
    o: Options,
    w: i32,
    h: i32,
    input: &'a [[f32; 4]],
    out: Vec<[f32; 4]>,
    magnitude: Vec<f32>,
    dx: Vec<f32>,
    dy: Vec<f32>,
    rand: GeglRandom,
    rough: GRand,
    light: Point,
    scale: f64,
}

impl Mosaic<'_> {
    /// `rand_i` / `rand_f` 用的值;座標四捨五入。
    fn random(&self, at: Point) -> u32 {
        self.rand.int(at.0.round() as i32, at.1.round() as i32, 0)
    }

    fn random_float(&self, at: Point, min: f32, max: f32) -> f32 {
        self.rand.float(at.0.round() as i32, at.1.round() as i32, 0) * (max - min) + min
    }

    /// `find_poly_dir`:多邊形裡邊緣像素的平均梯度與位置。
    fn direction(&self, poly: &[Point]) -> (Point, Point) {
        let (min, max, bounds) = scanlines(poly, 1);
        let (mut dir, mut loc) = ((0.0, 0.0), (0.0, 0.0));
        let (mut count, mut total) = (0u32, 0u32);
        for (i, (&a, &b)) in min.iter().zip(&max).enumerate() {
            let y = i as i32 + bounds[1];
            if y < 0 || y >= self.h {
                continue;
            }
            for x in a.max(0)..b.min(self.w) {
                let at = (y * self.w + x) as usize;
                if self.magnitude[at] > MAG_THRESHOLD {
                    dir = (dir.0 + self.dx[at] as f64, dir.1 + self.dy[at] as f64);
                    loc = (loc.0 + x as f64, loc.1 + y as f64);
                    count += 1;
                }
                total += 1;
            }
        }
        if total == 0 {
            return (dir, loc);
        }
        if count as f64 / total as f64 > COUNT_THRESHOLD {
            let n = count as f64;
            ((dir.0 / n, dir.1 / n), (loc.0 / n, loc.1 / n))
        } else {
            ((0.5, 0.5), (0.0, 0.0))
        }
    }

    /// `find_poly_color`
    fn color(&self, poly: &[Point], vary: f64) -> [f32; 4] {
        let (min, max, bounds) = scanlines(poly, 1);
        let (mut sum, mut count) = ([0.0f32; 4], 0u32);
        for (i, (&a, &b)) in min.iter().zip(&max).enumerate() {
            let y = i as i32 + bounds[1];
            if y < 0 || y >= self.h {
                continue;
            }
            for x in a.max(0)..b.min(self.w) {
                let p = self.input[(y * self.w + x) as usize];
                for c in 0..4 {
                    sum[c] += p[c];
                }
                count += 1;
            }
        }
        if count == 0 {
            return [0.0; 4];
        }
        std::array::from_fn(|c| (sum[c] / count as f32 + if c < 3 { vary as f32 } else { 0.0 }).clamp(0.0, 1.0))
    }

    /// `fill_poly_color` / `fill_poly_image`;`color` 為 `None` 時取原圖的像素。
    fn fill(&mut self, poly: &[Point], color: Option<[f32; 4]>, vary: f64) {
        if poly.is_empty() {
            return;
        }
        let ss = if self.o.antialias { SUPERSAMPLE } else { 1 };
        let edges: Vec<Edge> = (0..poly.len())
            .map(|i| {
                let (p, q) = (poly[(i + poly.len() - 1) % poly.len()], poly[i]);
                let (a, b) = ((p.0.trunc(), p.1.trunc()), (q.0.trunc(), q.1.trunc()));
                let r = (b.0 - a.0).hypot(b.1 - a.1);
                let normal = if r > f64::EPSILON { (-(b.1 - a.1) / r, (b.0 - a.0) / r) } else { (0.0, 0.0) };
                Edge { a, b, light: normal.0 * self.light.0 + normal.1 * self.light.1 }
            })
            .collect();
        let (min, max, bounds) = scanlines(poly, ss);
        let size_x = ((bounds[2] - bounds[0]) * ss).max(0) as usize;
        let mut vals = vec![0.0f32; size_x];
        for (i, (&a, &b)) in min.iter().zip(&max).enumerate() {
            let i = i as i32;
            if i % ss == 0 {
                vals.fill(0.0);
            }
            for j in a..b {
                if let Some(v) = usize::try_from(j - bounds[0] * ss).ok().and_then(|x| vals.get_mut(x)) {
                    *v += 1.0;
                }
            }
            if (i + 1) % ss != 0 {
                continue;
            }
            let y = i / ss + bounds[1];
            if y < 0 || y >= self.h {
                continue;
            }
            let yy = i as f64 / ss as f64 + bounds[1] as f64;
            for (column, cell) in vals.chunks(ss as usize).enumerate() {
                let x = column as i32 + bounds[0];
                let val = cell.iter().sum::<f32>() / (ss * ss) as f32;
                if x < 0 || x >= self.w || val <= 0.0 {
                    continue;
                }
                let mut contribution = 0.0;
                for edge in &edges {
                    let mut dist = edge.distance(x as f32, yy as f32) as f64;
                    if self.o.rough {
                        dist -= dist * self.rough.double();
                    }
                    if dist < 1.0 {
                        contribution += edge.light;
                    } else if dist <= self.o.tile_height {
                        contribution += edge.light * (1.0 - dist / self.o.tile_height);
                    }
                }
                let contribution = (contribution / 4.0) as f32;
                let at = (y * self.w + x) as usize;
                let base = color.unwrap_or(self.input[at]);
                self.out[at] = std::array::from_fn(|c| {
                    let back = self.o.joints[c];
                    let mut p = if contribution < 0.0 { base[c] + (base[c] - back) * contribution } else { base[c] + (self.o.light[c] - base[c]) * contribution };
                    if color.is_none() {
                        if c < 3 {
                            p += vary as f32;
                        }
                        p = p.clamp(0.0, 1.0);
                    }
                    back + (p - back) * val
                });
            }
        }
    }

    /// 取色(若要平均)、往中心縮小、填色。
    fn tile(&mut self, mut poly: Vec<Point>, center: Point, vary: f64) {
        if poly.is_empty() {
            return;
        }
        let color = self.o.averaging.then(|| self.color(&poly, vary));
        for p in &mut poly {
            *p = ((p.0 - center.0) * self.scale + center.0, (p.1 - center.1) * self.scale + center.1);
        }
        self.fill(&poly, color, vary);
    }

    /// `process_poly`:有明顯邊緣且靠近中心的磚沿邊緣切成兩片。
    fn process(&mut self, poly: Vec<Point>, allow_split: bool) {
        let n = poly.len() as f64;
        let center = poly.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
        let center = (center.0 / n, center.1 / n);
        let (dir, loc) = self.direction(&poly);
        let magnitude = (dir.0 - 0.5).hypot(dir.1 - 0.5);
        let distance = (loc.0 - center.0).hypot(loc.1 - center.1);
        let size = (self.w * self.h) as u32;
        let vary = if self.random(center) % size < (size as f64 * self.o.variation) as u32 {
            let half = (self.o.variation * 0.5) as f32;
            self.random_float(center, -half, half) as f64
        } else {
            0.0
        };
        if !(magnitude > MAG_THRESHOLD as f64 && 2.0 * distance / self.o.tile_size < 0.5 && allow_split) {
            self.tile(poly, center, vary);
            return;
        }
        let spacing = self.o.spacing / (2.0 * self.scale);
        let local: Vec<Point> = poly.iter().map(|p| (p.0 - center.0, p.1 - center.1)).collect();
        let mut along = (-(dir.1 - 0.5) / magnitude, (dir.0 - 0.5) / magnitude);
        let mut shift = (-along.1 * spacing, along.0 * spacing);
        for _ in 0..2 {
            let half = clip(&local, along, shift).into_iter().map(|p| (p.0 + center.0, p.1 + center.1)).collect();
            self.tile(half, center, vary);
            along = (-along.0, -along.1);
            shift = (-shift.0, -shift.1);
        }
    }
}

/// `clip_poly` / `clip_point`:只留下直線(過 `at`、沿 `dir`)一側的部分。
fn clip(poly: &[Point], dir: Point, at: Point) -> Vec<Point> {
    let mut out = Vec::new();
    let mut add = |p: Point| {
        if out.len() < MAX_POINTS {
            out.push(p);
        }
    };
    for i in 0..poly.len() {
        let (p, q) = (poly[(i + poly.len() - 1) % poly.len()], poly[i]);
        let (x1, y1, x2, y2) = (p.0 - at.0, p.1 - at.1, q.0 - at.0, q.1 - at.1);
        let side = |x: f64, y: f64| x * -dir.1 + y * dir.0;
        let (s1, s2) = (side(x1, y1), side(x2, y2));
        if s1 < 0.0 && s2 < 0.0 {
            continue;
        }
        let end = (x2 + at.0, y2 + at.1);
        if s1 >= 0.0 && s2 >= 0.0 {
            add(end);
            continue;
        }
        let v = (x1 - x2, y1 - y2);
        let det = dir.0 * v.1 - dir.1 * v.0;
        if det == 0.0 {
            add(end);
            continue;
        }
        let t = v.1 / det * x1 + -v.0 / det * y1;
        add((dir.0 * t + at.0, dir.1 * t + at.1));
        if s1 < 0.0 && s2 > 0.0 {
            add(end);
        }
    }
    out
}

/// `grid_create_*`(結果範圍從 (0, 0) 開始):每格的頂點數與相對座標、格距。
struct Grid {
    vertices: Vec<Point>,
    rows: i32,
    cols: i32,
    multiple: i32,
}

impl Grid {
    fn new(kind: i64, size: f64, w: f64, h: f64) -> Self {
        let (cell, corners): (Point, Vec<Point>) = match kind {
            0 => {
                let s = size.trunc().max(1.0);
                let half = (s as i32 / 2) as f64;
                ((s, s), vec![(half, half)])
            }
            2 => {
                let side = size / (2.0f64.sqrt() + 1.0);
                let leg = side * 2.0f64.sqrt() * 0.5;
                let s = size + side;
                let c = vec![(0.0, 0.0), (side, 0.0), (leg + side, leg), (leg + side, leg + side), (side, 2.0 * leg + side), (0.0, 2.0 * leg + side), (-leg, leg + side), (-leg, leg)];
                ((s, s), c)
            }
            3 => {
                let (mid, height) = (size / 2.0, size / 2.0 * 3.0f64.sqrt());
                ((size, 2.0 * height), vec![(0.0, 0.0), (mid, height)])
            }
            _ => {
                let l1 = size / 2.0;
                let (l2, l3) = (l1 * 2.0 / 3.0f64.sqrt(), l1 / 3.0f64.sqrt());
                ((6.0 * l1 / 3.0f64.sqrt(), size), vec![(l3, 0.0), (l3 + l2, 0.0), (l3 + l2 + l3, l1), (0.0, l1)])
            }
        };
        // 六角形與八角形的寬度多留一格。
        let extra = if kind == 1 || kind == 2 { 2.0 } else { 1.0 };
        let cols = ((w + cell.0 * extra - 1.0) / cell.0) as i32;
        let rows = ((h + cell.1 - 1.0) / cell.1) as i32;
        let mut vertices = Vec::with_capacity(((cols + 2) * (rows + 2)) as usize * corners.len());
        for i in -1..=rows {
            for j in -1..=cols {
                vertices.extend(corners.iter().map(|c| (cell.0 * j as f64 + c.0, cell.1 * i as f64 + c.1)));
            }
        }
        Grid { vertices, rows, cols, multiple: corners.len() as i32 }
    }

    fn stride(&self) -> i32 {
        (self.cols + 2) * self.multiple
    }

    /// `index` 以格 (0, 0) 的第一個頂點為 0。
    fn at(&self, index: i32) -> Point {
        self.vertices[(index + self.stride() + self.multiple) as usize]
    }

    /// `grid_localize`:頂點隨機偏移,附近有更強的邊緣就移過去。
    fn localize(&mut self, o: &Options, m: &Mosaic<'_>) {
        let size = o.tile_size.trunc();
        let spread = size * (1.0 - o.neatness);
        for p in &mut self.vertices {
            let (x, y) = *p;
            if x < 0.0 || x >= m.w as f64 || y < 0.0 || y >= m.h as f64 {
                continue;
            }
            let (mut best_x, mut best_y) = if spread > f32::EPSILON as f64 {
                let half = (spread / 2.0) as f32;
                ((x + m.random_float((x, y), -half, half).trunc() as f64) as i32, (y + m.random_float((y, x), -half, half).trunc() as f64) as i32)
            } else {
                (x as i32, y as i32)
            };
            let x3 = (x - (spread / 2.0).trunc()) as i32;
            let y3 = (y - (spread / 2.0).trunc()) as i32;
            let (x4, y4) = (x3 + spread as i32, y3 + spread as i32);
            let (x3, x4) = (x3.clamp(0, m.w - 1), x4.clamp(0, m.w - 1));
            let (y3, y4) = (y3.clamp(0, m.h - 1), y4.clamp(0, m.h - 1));
            let mut most = m.magnitude[(y3 * m.w + x3) as usize];
            for k in y3..=y4 {
                for l in x3..=x4 {
                    let v = m.magnitude[(k * m.w + l) as usize];
                    if v > most {
                        (best_x, best_y, most) = (l, k, v);
                    }
                }
            }
            *p = (best_x as f64, best_y as f64);
        }
    }

    /// `grid_render` 的多邊形清單:`(頂點索引, 能否切分)`。
    fn polygons(&self, kind: i64, i: i32, j: i32, split: bool) -> Vec<(Vec<i32>, bool)> {
        let (r, m) = (self.stride(), self.multiple);
        let index = i * r + j * m;
        let relative: Vec<(Vec<i32>, bool)> = match kind {
            0 => vec![(vec![0, 1, r + 1, r], split)],
            2 => vec![
                ((0..8).collect(), split),
                (vec![3, m * 2 - 2, m * 2 - 3, r + m, r + m * 2 - 1, r + 2, r + 1, 4], split),
                (vec![2, m * 2 - 1, m * 2 - 2, 3], false),
                (vec![5, 4, r + 1, r], false),
            ],
            3 => vec![(vec![0, m, 1], split), (vec![1, m, m + 1], split), (vec![1, m + r, r], split), (vec![1, m + 1, m + r], split)],
            _ => vec![(vec![0, 1, 2, r + 1, r, 3], split), (vec![2, m * 2 - 1, r + m, r + m + 3, r + 2, r + 1], split)],
        };
        relative.into_iter().map(|(v, s)| (v.into_iter().map(|k| index + k).collect(), s)).collect()
    }
}

fn render(input: &[[f32; 4]], w: i32, h: i32, kind: i64, o: Options, seed: u32) -> Vec<[f32; 4]> {
    let red: Vec<f32> = input.iter().map(|p| p[0]).collect();
    let dx = derivative(&red, w as usize, h as usize, true);
    let dy = derivative(&red, w as usize, h as usize, false);
    let magnitude = (0..red.len())
        .map(|at| {
            let (x, y) = (at as i32 % w, at as i32 / w);
            if x == 0 || y == 0 || x == w - 1 || y == h - 1 {
                MAG_THRESHOLD
            } else {
                (dx[at] - 0.5).hypot(dy[at] - 0.5)
            }
        })
        .collect();
    let angle = o.direction.to_radians();
    let scale = if o.spacing > o.tile_size / 2.0 { 0.5 } else { 1.0 - o.spacing / o.tile_size };
    let mut m = Mosaic { o, w, h, input, out: vec![o.joints; input.len()], magnitude, dx, dy, rand: GeglRandom::new(seed), rough: GRand::new_with_seed(seed), light: (-angle.cos(), angle.sin()), scale };
    let mut grid = Grid::new(kind, o.tile_size, w as f64, h as f64);
    grid.localize(&o, &m);
    for i in -1..grid.rows {
        for j in -1..grid.cols {
            for (indices, split) in grid.polygons(kind, i, j, o.split) {
                let poly = indices.iter().map(|&k| grid.at(k)).collect();
                m.process(poly, split);
            }
        }
    }
    m.out
}

fn color_of(args: &Args, name: &str, default: f32) -> [f32; 4] {
    match args.get(name) {
        Some(Value::Color(c)) => [eotf(c.r), eotf(c.g), eotf(c.b), c.a],
        _ => [default, default, default, 1.0],
    }
}

fn mosaic(args: &Args) -> TileFn {
    let kind = arg(args, "tile-type", 1.0) as i64;
    let o = Options {
        tile_size: arg(args, "tile-size", 15.0).clamp(1.0, 1000.0),
        tile_height: arg(args, "tile-height", 4.0).clamp(1.0, 1000.0),
        neatness: arg(args, "tile-neatness", 0.65).clamp(0.0, 1.0),
        variation: arg(args, "color-variation", 0.2).clamp(0.0, 1.0),
        averaging: arg(args, "color-averaging", 1.0) != 0.0,
        rough: arg(args, "tile-surface", 0.0) != 0.0,
        split: arg(args, "tile-allow-split", 1.0) != 0.0,
        spacing: arg(args, "tile-spacing", 1.0).clamp(0.0, 1000.0),
        antialias: arg(args, "antialiasing", 1.0) != 0.0,
        joints: color_of(args, "joints-color", 0.0),
        light: color_of(args, "light-color", 1.0),
        direction: arg(args, "light-dir", 135.0),
    };
    let seed = arg(args, "seed", 0.0) as u32;
    let done: OnceLock<Vec<[f32; 4]>> = OnceLock::new();
    Box::new(move |win: &Win, out: Rect| {
        // 整層窗口:`win.px` 就是整個圖層。
        let all = done.get_or_init(|| render(&win.px, win.layer.w as i32, win.layer.h as i32, kind, o, seed));
        let w = win.layer.w as i32;
        (out.y..out.y + out.h as i32)
            .flat_map(|y| (out.x..out.x + out.w as i32).map(move |x| ((y - win.layer.y) * w + x - win.layer.x) as usize))
            .map(|i| all[i])
            .collect()
    })
}

pub(super) fn procs() -> Vec<NbhdProc> {
    let color = |name: &str, label: &str, v: f32| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(Rgba { r: v, g: v, b: v, a: 1.0 })), range: None };
    vec![NbhdProc {
        info: info(
            "gimp:mosaic",
            &["Distorts", "Mosaic"],
            vec![
                int_param("tile-type", "Tile geometry", 1, (0.0, 3.0)),
                float_param("tile-size", "Tile size", 15.0, (5.0, 400.0)),
                float_param("tile-height", "Tile height", 4.0, (1.0, 50.0)),
                float_param("tile-neatness", "Tile neatness", 0.65, (0.0, 1.0)),
                float_param("color-variation", "Tile color variation", 0.2, (0.0, 1.0)),
                bool_param("color-averaging", "Color averaging", true),
                bool_param("tile-surface", "Rough tile surface", false),
                bool_param("tile-allow-split", "Allow splitting tiles", true),
                float_param("tile-spacing", "Tile spacing", 1.0, (0.0, 30.0)),
                color("joints-color", "Joints color", 0.0),
                color("light-color", "Light color", 1.0),
                float_param("light-dir", "Light direction", 135.0, (0.0, 360.0)),
                bool_param("antialiasing", "Antialiasing", true),
                int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0)),
            ],
        ),
        margin: |_| 1 << 20,
        space: |_| Space::NonLinear,
        build: mosaic,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shape_covers_a_flat_image_with_tiles_and_joints() {
        let input = vec![[0.5, 0.5, 0.5, 1.0]; 80 * 60];
        for kind in 0..4 {
            let o = Options { tile_size: 15.0, tile_height: 4.0, neatness: 1.0, variation: 0.0, averaging: true, rough: false, split: true, spacing: 1.0, antialias: true, joints: [0.0, 0.0, 0.0, 1.0], light: [1.0; 4], direction: 135.0 };
            let out = render(&input, 80, 60, kind, o, 0);
            let tiled = out.iter().filter(|p| (p[0] - 0.5).abs() < 0.3).count();
            assert!(tiled > 80 * 60 / 2, "kind {kind}: {tiled}");
            assert!(out.iter().any(|p| p[0] < 0.2), "kind {kind}: joints");
        }
    }

    #[test]
    fn clipping_keeps_one_side_of_the_line() {
        let square = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        let half = clip(&square, (1.0, 0.0), (0.0, 0.0));
        assert!(half.len() == 4 && half.iter().all(|p| p.1 >= 0.0), "{half:?}");
    }
}
