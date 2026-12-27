//! Filters / Render 的 Solid Noise、Plasma、Perlin Noise。
//!
//! 移植自 GEGL:`operations/common-gpl3+/noise-solid.c`、`plasma.c`(GPL-3.0-or-later)、
//! `common/noise-perlin.c` 與 `common/perlin/perlin.c`。
//! 寬高固定用圖層大小(GIMP 也是這樣帶入),種子預設 0(GEGL 是隨機)。

use std::sync::OnceLock;

use gimp_engine::extension::Args;
use gimp_engine::Rect;

use super::{arg, bool_param, float_param, info, int_param, pixelwise, NbhdProc, TileFn, Win};
use crate::colorprocs::Space;
use crate::gegl_random::GRand;

/// `g_rand_int_range (0, n)`;`n` 是 2 的冪,不需要重抽。
fn below(rand: &mut GRand, n: u32) -> usize {
    (rand.int() % n) as usize
}

fn between(rand: &mut GRand, begin: f64, end: f64) -> f64 {
    let r = rand.double();
    r * end - (r - 1.0) * begin
}

const TABLE: usize = 64;

fn weight(t: f64) -> f64 {
    ((-6.0 * t * t + 15.0 * t.abs() - 10.0) * (t * t * t).abs()) + 1.0
}

fn solid_noise(args: &Args) -> TileFn {
    let tileable = arg(args, "tileable", 0.0) != 0.0;
    let turbulent = arg(args, "turbulent", 0.0) != 0.0;
    let detail = arg(args, "detail", 1.0).clamp(0.0, 15.0) as u32;
    let mut size = [arg(args, "x-size", 4.0).clamp(0.1, 16.0), arg(args, "y-size", 4.0).clamp(0.1, 16.0)];
    if tileable {
        size = size.map(f64::ceil);
    }
    let clip = size.map(|v| v as u32);
    let (offset, factor) = if turbulent { (0.0, 1.0) } else { (0.94, 0.526) };
    let mut rand = GRand::new_with_seed(arg(args, "seed", 0.0) as u32);
    let mut perm: [usize; TABLE] = std::array::from_fn(|i| i);
    for _ in 0..TABLE / 2 {
        let (j, k) = (below(&mut rand, TABLE as u32), below(&mut rand, TABLE as u32));
        perm.swap(j, k);
    }
    let gradients: [(f64, f64); TABLE] = std::array::from_fn(|_| loop {
        let (x, y) = (between(&mut rand, -1.0, 1.0), between(&mut rand, -1.0, 1.0));
        let m = x * x + y * y;
        if m != 0.0 && m <= 1.0 {
            let m = 1.0 / m.sqrt();
            break (x * m, y * m);
        }
    });
    let custom = args.clone();
    pixelwise(move |win, x, y| {
        let (width, height) = super::custom_size(&custom, (win.layer.w, win.layer.h));
        let px = (x - win.layer.x) as f64 / width as f64 * size[0];
        let py = (y - win.layer.y) as f64 / height as f64 * size[1];
        let mut sum = 0.0;
        for level in 0..=detail {
            let s = 1u32 << level;
            let (x, y) = (px * s as f64, py * s as f64);
            let (a, b) = (x.floor().abs() as u32, y.floor().abs() as u32);
            let mut v = 0.0;
            for i in 0..2 {
                for j in 0..2 {
                    let n = if tileable {
                        perm[(((a + i) % (clip[0] * s)) as usize + perm[((b + j) % (clip[1] * s)) as usize % TABLE]) % TABLE]
                    } else {
                        perm[((a + i) as usize + perm[(b + j) as usize % TABLE]) % TABLE]
                    };
                    let (dx, dy) = (x - a as f64 - i as f64, y - b as f64 - j as f64);
                    v += weight(dx) * weight(dy) * (gradients[n].0 * dx + gradients[n].1 * dy);
                }
            }
            let v = v / s as f64;
            sum += if turbulent { v.abs() } else { v };
        }
        let v = ((sum + offset) * factor).clamp(0.0, 1.0) as f32;
        [v, v, v, 1.0]
    })
}

struct Plasma {
    rand: GRand,
    buf: Vec<[f32; 3]>,
    width: usize,
    turbulence: f64,
}

impl Plasma {
    fn get(&self, x: i32, y: i32) -> [f32; 3] {
        self.buf[y as usize * self.width + x as usize]
    }

    fn put(&mut self, x: i32, y: i32, p: [f32; 3]) {
        self.buf[y as usize * self.width + x as usize] = p;
    }

    fn random(&mut self, x: i32, y: i32) {
        let p = std::array::from_fn(|_| between(&mut self.rand, 0.0, 1.0) as f32);
        self.put(x, y, p);
    }

    fn jitter(&mut self, x: i32, y: i32, a: [f32; 3], b: [f32; 3], amount: f32) {
        let mut p = average(a, b);
        let amount = amount / 2.0;
        if amount > 0.0 {
            for v in &mut p {
                *v = (*v + between(&mut self.rand, -amount as f64, amount as f64) as f32).clamp(0.0, 1.0);
            }
        }
        self.put(x, y, p);
    }

    /// `do_plasma`;`depth = None` 是第一輪(九個隨機點)。回傳是否已細到不必再加深。
    fn run(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, depth: Option<u32>, level: u32) -> bool {
        let (xm, ym) = ((x1 + x2) / 2, (y1 + y2) / 2);
        let Some(depth) = depth else {
            for (x, y) in [(x1, y1), (x2, y1), (x1, y2), (x2, y2), (xm, ym), (x1, ym), (x2, ym), (xm, y1), (xm, y2)] {
                self.random(x, y);
            }
            return false;
        };
        if depth == 0 {
            if x1 == x2 && y1 == y2 {
                return false;
            }
            let (tl, bl, tr, br) = (self.get(x1, y1), self.get(x1, y2), self.get(x2, y1), self.get(x2, y2));
            let ran = (self.turbulence / (2.0 * level as f64)) as f32;
            if xm != x1 || xm != x2 {
                self.jitter(x1, ym, tl, bl, ran);
                if x1 != x2 {
                    self.jitter(x2, ym, tr, br, ran);
                }
            }
            if ym != y1 || ym != x2 {
                if x1 != xm || ym != y2 {
                    self.jitter(xm, y2, bl, br, ran);
                }
                if y1 != y2 {
                    self.jitter(xm, y1, tl, tr, ran);
                }
            }
            if y1 != y2 || x1 != x2 {
                let (a, b) = (average(tl, br), average(bl, tr));
                self.jitter(xm, ym, a, b, ran);
            }
            return x2 - x1 < 3 && y2 - y1 < 3;
        }
        if x1 < x2 || y1 < y2 {
            let next = Some(depth - 1);
            self.run(x1, y1, xm, ym, next, level + 1);
            self.run(x1, ym, xm, y2, next, level + 1);
            self.run(xm, y1, x2, ym, next, level + 1);
            return self.run(xm, ym, x2, y2, next, level + 1);
        }
        true
    }
}

fn average(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|c| ((a[c] + b[c]) as f64 / 2.0) as f32)
}

fn plasma(args: &Args) -> TileFn {
    let turbulence = arg(args, "turbulence", 1.0).clamp(0.0, 7.0);
    let seed = arg(args, "seed", 0.0) as u32;
    let done: OnceLock<Vec<[f32; 3]>> = OnceLock::new();
    Box::new(move |win: &Win, out: Rect| {
        let (w, h) = (win.layer.w as i32, win.layer.h as i32);
        let all = done.get_or_init(|| {
            let mut p = Plasma { rand: GRand::new_with_seed(seed), buf: vec![[0.0; 3]; (w * h) as usize], width: w as usize, turbulence };
            p.run(0, 0, w - 1, h - 1, None, 0);
            let mut depth = 1;
            while !p.run(0, 0, w - 1, h - 1, Some(depth), 0) {
                depth += 1;
            }
            p.buf
        });
        (out.y..out.y + out.h as i32)
            .flat_map(|y| (out.x..out.x + out.w as i32).map(move |x| ((y - win.layer.y) * w + x - win.layer.x) as usize))
            .map(|i| [all[i][0], all[i][1], all[i][2], 1.0])
            .collect()
    })
}

const B: usize = 0x100;

/// `perlin_init` 的排列表與二維梯度(一維、三維的值也要抽,亂數順序才對得上)。
type Gradients = (Vec<usize>, Vec<[f64; 2]>, Vec<[f64; 3]>);

fn perlin_tables() -> &'static Gradients {
    static TABLES: OnceLock<Gradients> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut rand = GRand::new_with_seed(1_234_567_890);
        let mut next = move || rand.int() % (2 * B as u32);
        // `(double) ((random () % (B + B)) - B) / B`:`g_rand_int` 是無號數,減法在小於 B 時回繞成很大的正數。
        let value = |next: &mut dyn FnMut() -> u32| next().wrapping_sub(B as u32) as f64 / B as f64;
        let mut g2 = vec![[0.0; 2]; B];
        let mut g3 = vec![[0.0; 3]; B];
        for (g, h) in g2.iter_mut().zip(&mut g3) {
            value(&mut next);
            *g = [value(&mut next), value(&mut next)];
            let s = (g[0] * g[0] + g[1] * g[1]).sqrt();
            *g = g.map(|v| v / s);
            *h = [value(&mut next), value(&mut next), value(&mut next)];
            let s = h.iter().map(|v| v * v).sum::<f64>().sqrt();
            *h = h.map(|v| v / s);
        }
        let mut p: Vec<usize> = (0..B).collect();
        // `random () % B`:先 `% (2B)` 再 `% B` 與直接 `% B` 相同。
        for i in (1..B).rev() {
            p.swap(i, next() as usize % B);
        }
        for i in 0..B + 2 {
            p.push(p[i]);
            g2.push(g2[i]);
            g3.push(g3[i]);
        }
        (p, g2, g3)
    })
}

fn noise2(x: f64, y: f64) -> f64 {
    let (p, g, _) = perlin_tables();
    let setup = |v: f64| {
        let t = v + 4096.0;
        let b0 = (t as i64 & 0xff) as usize;
        let r0 = t - (t as i64) as f64;
        (b0, (b0 + 1) & 0xff, r0, r0 - 1.0)
    };
    let (bx0, bx1, rx0, rx1) = setup(x);
    let (by0, by1, ry0, ry1) = setup(y);
    let (i, j) = (p[bx0], p[bx1]);
    let curve = |t: f64| t * t * (3.0 - 2.0 * t);
    let at = |index: usize, x: f64, y: f64| x * g[index][0] + y * g[index][1];
    let lerp = |t: f64, a: f64, b: f64| a + t * (b - a);
    let (sx, sy) = (curve(rx0), curve(ry0));
    let a = lerp(sx, at(p[i + by0], rx0, ry0), at(p[j + by0], rx1, ry0));
    let b = lerp(sx, at(p[i + by1], rx0, ry1), at(p[j + by1], rx1, ry1));
    lerp(sy, a, b)
}

/// `perlin.c` 的 `noise3`。
fn noise3(v: [f64; 3]) -> f64 {
    let (p, _, g) = perlin_tables();
    let setup = |v: f64| {
        let t = v + 4096.0;
        let b0 = (t as i64 & 0xff) as usize;
        let r0 = t - (t as i64) as f64;
        (b0, (b0 + 1) & 0xff, r0, r0 - 1.0)
    };
    let [(bx0, bx1, rx0, rx1), (by0, by1, ry0, ry1), (bz0, bz1, rz0, rz1)] = v.map(setup);
    let (i, j) = (p[bx0], p[bx1]);
    let (b00, b10, b01, b11) = (p[i + by0], p[j + by0], p[i + by1], p[j + by1]);
    let curve = |t: f64| t * t * (3.0 - 2.0 * t);
    let lerp = |t: f64, a: f64, b: f64| a + t * (b - a);
    let at = |index: usize, x: f64, y: f64, z: f64| x * g[index][0] + y * g[index][1] + z * g[index][2];
    let (t, sy, sz) = (curve(rx0), curve(ry0), curve(rz0));
    let face = |bz: usize, rz: f64| {
        let a = lerp(t, at(b00 + bz, rx0, ry0, rz), at(b10 + bz, rx1, ry0, rz));
        let b = lerp(t, at(b01 + bz, rx0, ry1, rz), at(b11 + bz, rx1, ry1, rz));
        lerp(sy, a, b)
    };
    lerp(sz, face(bz0, rz0), face(bz1, rz1))
}

fn perlin_noise(args: &Args) -> TileFn {
    let zoff = arg(args, "zoff", -1.0);
    let alpha = arg(args, "alpha", 1.2);
    let beta = arg(args, "scale", 1.8);
    let n = arg(args, "n", 3.0).clamp(0.0, 20.0) as u32;
    pixelwise(move |win, x, y| {
        let (mut px, mut py) = ((x - win.layer.x) as f64 / 50.0, (y - win.layer.y) as f64 / 50.0);
        let (mut sum, mut scale, mut pz) = (0.0, 1.0, zoff);
        for _ in 0..n {
            // `zoff` 小於 0 是二維。
            sum += if zoff < 0.0 { noise2(px, py) } else { noise3([px, py, pz]) } / scale;
            scale *= alpha;
            px *= beta;
            py *= beta;
            pz *= beta;
        }
        // `gegl:perlin-noise`:`值 · 0.5 + 0.5`,線性灰階(`Y float`)。
        let v = sum as f32 * 0.5 + 0.5;
        [v, v, v, 1.0]
    })
}

fn whole(_: &Args) -> u32 {
    1 << 20
}

pub(super) fn procs() -> Vec<NbhdProc> {
    let seed = || int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0));
    vec![
        NbhdProc {
            info: info(
                "gimp:noise-solid",
                &["Render", "Solid Noise"],
                [vec![
                    float_param("x-size", "X size", 4.0, (0.1, 16.0)),
                    float_param("y-size", "Y size", 4.0, (0.1, 16.0)),
                    int_param("detail", "Detail", 1, (0.0, 15.0)),
                    bool_param("tileable", "Tileable", false),
                    bool_param("turbulent", "Turbulent", false),
                    seed(),
                ], super::size_params().to_vec()].concat(),
            ),
            margin: |_| 0,
            space: |_| Space::NonLinear,
            build: solid_noise,
        },
        NbhdProc {
            info: info("gimp:plasma", &["Render", "Plasma"], vec![float_param("turbulence", "Turbulence", 1.0, (0.0, 7.0)), seed()]),
            margin: whole,
            space: |_| Space::NonLinear,
            build: plasma,
        },
        NbhdProc {
            info: info("gimp:perlin-noise", &["Render", "Perlin Noise"], vec![float_param("alpha", "Alpha", 1.2, (0.0, 4.0)), float_param("scale", "Scale", 1.8, (0.0, 4.0)), float_param("zoff", "Z offset", -1.0, (-1.0, 8.0)), int_param("n", "Iterations", 3, (0.0, 20.0))]),
            margin: |_| 0,
            space: |_| Space::Linear,
            build: perlin_noise,
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn the_generators_fill_the_layer_with_varying_opaque_pixels() {
        let rect = Rect::new(0, 0, 33, 20);
        let win = Win { layer: rect, rect, px: Arc::new(vec![[0.0; 4]; 660]) };
        for f in [solid_noise(&Args::new()), plasma(&Args::new()), perlin_noise(&Args::new())] {
            let out = f(&win, rect);
            assert!(out.iter().all(|p| p[3] == 1.0));
            assert!(out.iter().any(|p| (p[0] - out[0][0]).abs() > 0.05));
        }
    }
}
