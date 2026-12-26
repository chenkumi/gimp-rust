//! Filters > Light and Shadow > Lighting Effects(移植自 `plug-ins/lighting/lighting-{shade,image,apply}.c`,
//! GPL-3.0-or-later)。
//!
//! 與原版的差異:只有一盞燈(原版最多四盞);沒有環境貼圖、超取樣與對話框的預覽;凹凸圖取目標圖層座標
//! 對齊的像素,超出範圍取邊緣值。

use super::composer::Plane;
use super::*;

type V = [f64; 3];

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(a: V) -> V {
    let len = dot(a, a).sqrt();
    if len == 0.0 {
        a
    } else {
        a.map(|v| v / len)
    }
}

struct Material {
    ambient: f64,
    diffuse: f64,
    specular: f64,
    highlight: f64,
    metallic: bool,
}

/// `phong_shade`:一盞燈對一個點的漫射加鏡面。
fn phong(m: &Material, to_light: V, to_view: V, normal: V, color: V, light: V) -> V {
    let l = normalize(to_light);
    let nl = (2.0 * dot(normal, l)).max(0.0);
    let v = normalize(to_view);
    let h = normalize([l[0] + v[0], l[1] + v[1], l[2] + v[2]]);
    let rv = dot(normal, h).max(0.01).powf(m.highlight) * nl;
    std::array::from_fn(|i| {
        let diffuse = light[i] * m.diffuse * color[i] * nl;
        let specular = light[i] * if m.metallic { color[i] } else { 1.0 } * m.specular * rv;
        (diffuse + specular).clamp(0.0, 1.0)
    })
}

/// `compute_maps`。
fn height_curve(kind: i64, v: u8) -> u8 {
    let x = f64::from(v);
    match kind {
        1 => (1.15 * 255.0 * (-1.0 / (8.0 / 255.0 * (x + 5.0))).exp()).min(255.0) as u8,
        2 => (255.0 * (0.5 * ((std::f64::consts::PI * x / 255.0 - std::f64::consts::FRAC_PI_2).sin() + 1.0))) as u8,
        3 => (255.0 * (std::f64::consts::PI * x / 512.0).sin().sqrt()) as u8,
        _ => v,
    }
}

/// `precompute_normals`:頂點 `(x, y)` 周圍三角形法向量的平均。`height` 只在 `0..w`、`0..h` 內取值。
fn vertex_normal(height: &dyn Fn(i32, i32) -> f64, w: i32, h: i32, x: i32, y: i32) -> V {
    let (xstep, ystep) = (1.0 / f64::from(w), 1.0 / f64::from(h));
    // 左上角在 (cx, cy) 那格的兩個三角形。
    let cell = |cx: i32, cy: i32| {
        let top = height(cx, cy);
        let p1 = [0.0, ystep, height(cx, cy + 1) - top];
        let p2 = [xstep, ystep, height(cx + 1, cy + 1) - top];
        let p3 = [xstep, 0.0, height(cx + 1, cy) - top];
        [normalize(cross(p2, p1)), normalize(cross(p3, p2))]
    };
    let mut sum = [0.0; 3];
    let mut add = |n: V| {
        for i in 0..3 {
            sum[i] += n[i];
        }
    };
    let (above, below) = (y > 0, y + 1 < h);
    if x > 0 {
        if above {
            cell(x - 1, y - 1).into_iter().for_each(&mut add);
        }
        if below {
            add(cell(x - 1, y)[1]);
        }
    }
    if x + 1 < w {
        if above {
            cell(x, y - 1).into_iter().for_each(&mut add);
        }
        if below {
            cell(x, y).into_iter().for_each(&mut add);
        }
    }
    normalize(sum)
}

pub(super) fn lighting(args: &Args, [map, _]: [Plane; 2]) -> TileFn {
    let number = |name: &str, default: f64| arg(args, name, default);
    let vector = |prefix: &str| [number(&format!("{prefix}-x"), -1.0), number(&format!("{prefix}-y"), -1.0), number(&format!("{prefix}-z"), 1.0)];
    let kind = number("light-type", 2.0) as i64;
    let (position, direction) = (vector("position"), vector("direction"));
    let color = match args.get("light-color") {
        Some(Value::Color(c)) => [f64::from(c.r), f64::from(c.g), f64::from(c.b)],
        _ => [1.0; 3],
    };
    let light = color.map(|c| c * number("light-intensity", 1.0));
    let material = Material {
        ambient: number("ambient-intensity", 0.2),
        diffuse: number("diffuse-intensity", 0.5),
        specular: number("specular-reflectivity", 0.5),
        highlight: number("highlight", 27.0),
        metallic: number("metallic", 0.0) != 0.0,
    };
    let viewpoint = [0.5, 0.5, number("distance", 0.25)];
    let (curve, max_height) = (number("bumpmap-type", 0.0) as i64, number("bumpmap-max-height", 0.1));
    let transparent = number("transparent-background", 0.0) != 0.0;
    pixelwise(move |win, x, y| {
        let (w, h) = (win.layer.w as i32, win.layer.h as i32);
        let (lx, ly) = (x - win.layer.x, y - win.layer.y);
        let p = win.raw(x, y);
        let height = |u: i32, v: i32| {
            if !map.given {
                return 0.0;
            }
            let (mu, mv) = (u + win.layer.x - map.rect.x, v + win.layer.y - map.rect.y);
            let (mu, mv) = (mu.clamp(0, map.rect.w as i32 - 1), mv.clamp(0, map.rect.h as i32 - 1));
            let c = map.px[(mv as u32 * map.rect.w + mu as u32) as usize];
            let value = ((c[0] + c[1] + c[2]) * 255.0 / 3.0).clamp(0.0, 255.0) as u8;
            max_height * f64::from(height_curve(curve, value)) / 255.0
        };
        if transparent && height(lx, ly) == 0.0 {
            return [p[0], p[1], p[2], 0.0];
        }
        // 原版的法向量落後一列(`vertex_normals[1]` 是上一列的)。
        let normal = if map.given { vertex_normal(&height, w, h, lx, (ly - 1).max(0)) } else { [0.0, 0.0, 1.0] };
        // `int_to_pos`:長邊是 0..1,短邊置中。
        let long = f64::from(w.max(h));
        let at = [
            f64::from(lx) / long + if w < h { 0.5 * (1.0 - f64::from(w) / long) } else { 0.0 },
            f64::from(ly) / long + if h < w { 0.5 * (1.0 - f64::from(h) / long) } else { 0.0 },
            0.0,
        ];
        let base: V = [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])];
        let mut sum = base.map(|c| c * material.ambient);
        if kind != 0 {
            let to_light = if kind == 2 { sub(position, at) } else { direction };
            let lit = phong(&material, to_light, sub(viewpoint, at), normal, base, light);
            for i in 0..3 {
                sum[i] += lit[i];
            }
        }
        let c = sum.map(|v| v.clamp(0.0, 1.0) as f32);
        [c[0], c[1], c[2], p[3]]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_surface_has_an_upward_normal_and_light_from_above_brightens() {
        let flat = |_: i32, _: i32| 0.3;
        assert_eq!(vertex_normal(&flat, 8, 8, 4, 4), [0.0, 0.0, 1.0]);
        // 往右升高的斜面:法向量偏左。
        let slope = |x: i32, _: i32| f64::from(x) * 0.1;
        assert!(vertex_normal(&slope, 8, 8, 4, 4)[0] < -0.3);
        let m = Material { ambient: 0.2, diffuse: 0.5, specular: 0.0, highlight: 27.0, metallic: false };
        let lit = phong(&m, [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.6; 3], [1.0; 3]);
        // nl 是兩倍內積:0.5 * 0.6 * 2。
        assert!((lit[0] - 0.6).abs() < 1e-9);
        assert_eq!((height_curve(0, 100), height_curve(2, 255)), (100, 255));
    }
}
