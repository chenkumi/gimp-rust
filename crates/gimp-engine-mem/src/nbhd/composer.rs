//! 需要第二張圖(aux)的濾鏡:Bump Map、Displace、Variable Blur。
//!
//! 移植自 GEGL(GPL-3.0-or-later):`operations/common-gpl3+/bump-map.c`、`displace.c`、`common-cxx/variable-blur.c`
//! 與 `common-cxx/piecewise-blend.cc`。aux 是文件裡的任一圖層(依圖層位移對齊);沒指定時用目標圖層自己。
//! 未對齊:Variable Blur 的各層模糊在 σ ≥ 2 時用三次方框近似(GEGL 是 IIR),半徑上限 200(GEGL 1500)。

use std::sync::{Arc, OnceLock};

use gimp_engine::extension::{Args, ParamSpec, ParamType, Procedure, ProcedureContext, ProcedureInfo};
use gimp_engine::{Rect, Result, Value};
use rayon::prelude::*;

use super::more::{blur_plane, gauss_kernel, sample};
use super::{arg, bool_param, box_blur3, float_param, info, int_param, pixelwise, premultiply, unpremultiply, Abyss, TileFn, Win};
use crate::colorprocs::{eotf, oetf, Space};

/// 一張輔助圖:`rect` 是它在目標圖層座標裡的位置,像素是儲存編碼的非預乘 RGBA。
#[derive(Clone)]
pub(super) struct Plane {
    pub rect: Rect,
    pub px: Arc<Vec<[f32; 4]>>,
    /// 儲存值是否為線性。
    pub linear: bool,
}

impl Plane {
    /// babl 的 `Y'`(非線性亮度)與 alpha;`(x, y)` 是圖內座標。
    fn luma_alpha(&self, x: i32, y: i32) -> [f32; 2] {
        let p = self.px[(y as u32 * self.rect.w + x as u32) as usize];
        let c = if self.linear { [p[0], p[1], p[2]] } else { [p[0], p[1], p[2]].map(eotf) };
        [oetf(0.222_488_4 * c[0] + 0.716_903_7 * c[1] + 0.060_607_91 * c[2]), p[3]]
    }
}

struct AuxProc {
    info: ProcedureInfo,
    space: Space,
    /// `planes[0]`、`planes[1]`:aux、aux2。
    build: fn(&Args, [Plane; 2]) -> TileFn,
}

impl Procedure for AuxProc {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn required_input_region(&self, output: Rect, _: &Args) -> Rect {
        output.inflate(1 << 20)
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let layer = cx.layer.ok_or_else(|| gimp_engine::EngineError::NotAllowed("a layer is required".into()))?;
        let origin = cx.image.layer_offset(layer)?;
        let plane = |name: &str| -> Result<Plane> {
            let source = match args.get(name) {
                Some(Value::Layer(id)) => *id,
                _ => layer,
            };
            let local = cx.image.layer_rect(source)?;
            let offset = cx.image.layer_offset(source)?;
            let linear = cx.image.layer_color_space(source)?.transfer == gimp_engine::TransferFunction::Linear;
            let buf = cx.image.read_region(source, local)?;
            let rect = Rect::new(local.x + offset.x - origin.x, local.y + offset.y - origin.y, local.w, local.h);
            Ok(Plane { rect, px: Arc::new(super::decode_bytes(buf.format, &buf.data)), linear })
        };
        let planes = [plane("aux")?, plane("aux2")?];
        let f = (self.build)(args, planes);
        super::run_tiles(cx, &self.info, self.space, |out| self.required_input_region(out, args), f)
    }
}

/// `bumpmap_init_params` 的查表。
fn bump_lut(kind: i64, invert: bool) -> Vec<f64> {
    (0..2048)
        .map(|i| {
            let v = match kind {
                1 => {
                    let n = i as f64 / 2047.0 - 1.0;
                    (1.0 - n * n).sqrt() + 0.5
                }
                2 => ((-std::f64::consts::FRAC_PI_2 + std::f64::consts::PI * i as f64 / 2047.0).sin() + 1.0) / 2.0 + 0.5,
                _ => i as f64 / 2047.0,
            };
            if invert {
                1.0 - v
            } else {
                v
            }
        })
        .collect()
}

fn bump_map(args: &Args, [map, _]: [Plane; 2]) -> TileFn {
    let lut = bump_lut(arg(args, "type", 0.0) as i64, arg(args, "invert", 0.0) != 0.0);
    let compensate = arg(args, "compensate", 1.0) != 0.0;
    let tiled = arg(args, "tiled", 0.0) != 0.0;
    let azimuth = arg(args, "azimuth", 135.0).to_radians();
    let elevation = arg(args, "elevation", 45.0).clamp(0.5, 90.0).to_radians();
    let depth = arg(args, "depth", 3.0).max(1.0);
    let (ox, oy) = (arg(args, "offset-x", 0.0) as i32, arg(args, "offset-y", 0.0) as i32);
    let water = arg(args, "waterlevel", 0.0) as f32;
    let ambient = arg(args, "ambient", 0.0);
    let (lx, ly) = (azimuth.cos() * elevation.cos(), azimuth.sin() * elevation.cos());
    let lz = elevation.sin();
    let nz = 6.0 / depth;
    pixelwise(move |win, x, y| {
        let (w, h) = (map.rect.w as i32, map.rect.h as i32);
        let (mx, my) = (x + ox - map.rect.x, y + oy - map.rect.y);
        let height = |dx: i32, dy: i32| {
            let (mut u, mut v) = (mx + dx, my + dy);
            if tiled {
                (u, v) = (u.rem_euclid(w), v.rem_euclid(h));
            } else {
                (u, v) = (u.clamp(0, w - 1), v.clamp(0, h - 1));
            }
            let [value, alpha] = map.luma_alpha(u, v);
            let value = value.clamp(0.0, 1.0);
            let index = ((water + (value - water) * alpha.clamp(0.0, 1.0)) * 2047.0) as usize;
            lut[index.min(2047)]
        };
        let (mut nx, mut ny) = (0.0, 0.0);
        if tiled || (mx >= 0 && my >= 0 && mx < w && my < h) {
            let left: f64 = (-1..=1).map(|d| height(-1, d)).sum();
            let right: f64 = (-1..=1).map(|d| height(1, d)).sum();
            let top: f64 = (-1..=1).map(|d| height(d, -1)).sum();
            let bottom: f64 = (-1..=1).map(|d| height(d, 1)).sum();
            nx = left - right;
            ny = bottom - top;
        }
        let shade = if nx == 0.0 && ny == 0.0 {
            lz
        } else {
            let dot = nx * lx + ny * ly + nz * lz;
            if dot < 0.0 {
                lz * ambient
            } else {
                let s = dot / (nx * nx + ny * ny + nz * nz).sqrt();
                s + (lz - s).max(0.0) * ambient
            }
        };
        let factor = if compensate { shade / lz } else { shade };
        let p = win.raw(x, y);
        [(p[0] as f64 * factor) as f32, (p[1] as f64 * factor) as f32, (p[2] as f64 * factor) as f32, p[3]]
    })
}

fn displace(args: &Args, maps: [Plane; 2]) -> TileFn {
    let polar = arg(args, "displace-mode", 0.0) as i64 == 1;
    let sampler = super::more::sampler_of(arg(args, "sampler-type", 2.0));
    // Loop(2)沒有對應的邊界模式:先把取樣點折回圖內。
    let looped = arg(args, "abyss-policy", 1.0) as i64 == 2;
    let abyss = Abyss::from_arg(arg(args, "abyss-policy", 1.0));
    let (ax, ay) = (arg(args, "amount-x", 0.0), arg(args, "amount-y", 0.0));
    let center = arg(args, "center", 0.0) != 0.0;
    let (rx, ry) = if center { (arg(args, "center-x", 0.5), arg(args, "center-y", 0.5)) } else { (0.5, 0.5) };
    pixelwise(move |win, x, y| {
        if ax == 0.0 && ay == 0.0 {
            return win.raw(x, y);
        }
        let (cx, cy) = (win.layer.x as f64 + rx * win.layer.w as f64, win.layer.y as f64 + ry * win.layer.h as f64);
        // 圖外是透明黑:位移量 0。
        let read = |map: &Plane, amount: f64| {
            let (mut u, mut v) = (x - map.rect.x, y - map.rect.y);
            if center {
                u = x + map.rect.w as i32 / 2 - cx.floor() as i32;
                v = y + map.rect.h as i32 / 2 - cy.floor() as i32;
            }
            if u < 0 || v < 0 || u >= map.rect.w as i32 || v >= map.rect.h as i32 {
                return 0.0;
            }
            let [value, alpha] = map.luma_alpha(u, v);
            2.0 * amount * (value as f64 - 0.5) * alpha as f64
        };
        let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
        let (sx, sy) = if polar {
            let mut radius = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            let mut angle = (px - cx).atan2(py - cy);
            if ax != 0.0 {
                radius += read(&maps[0], ax);
            }
            if ay != 0.0 {
                angle += read(&maps[1], ay / 180.0 * std::f64::consts::PI);
            }
            (cx + radius * angle.sin(), cy + radius * angle.cos())
        } else {
            (px + if ax != 0.0 { read(&maps[0], ax) } else { 0.0 }, py + if ay != 0.0 { read(&maps[1], ay) } else { 0.0 })
        };
        let (sx, sy) = if looped { (sx.rem_euclid(win.layer.w as f64), sy.rem_euclid(win.layer.h as f64)) } else { (sx, sy) };
        sample(win, sx, sy, sampler, abyss)
    })
}

/// `source`(預乘)模糊 σ;小的 σ 用 FIR,大的用三次方框。
fn blurred(source: &[[f32; 4]], w: usize, h: usize, sigma: f64) -> Vec<[f32; 4]> {
    if sigma < 2.0 {
        let k = gauss_kernel(sigma);
        let get = |x: i32, y: i32| source[y.clamp(0, h as i32 - 1) as usize * w + x.clamp(0, w as i32 - 1) as usize];
        return blur_plane(&get, Rect::new(0, 0, w as u32, h as u32), &k, &k);
    }
    let mut plane = source.to_vec();
    box_blur3(&mut plane, w, h, (((1.0 + 4.0 * sigma * sigma).sqrt() - 1.0) / 2.0).round() as usize);
    plane
}

fn variable_blur(args: &Args, [mask, _]: [Plane; 2]) -> TileFn {
    const GAMMA: f64 = 1.5;
    let radius = arg(args, "radius", 10.0).clamp(0.0, 200.0);
    let linear_mask = arg(args, "linear-mask", 0.0) != 0.0;
    let levels = if arg(args, "high-quality", 0.0) != 0.0 { 16 } else { (radius.max(1e-9).log2() + 3.0).clamp(2.0, 16.0).ceil() as usize };
    let done: OnceLock<Vec<Vec<[f32; 4]>>> = OnceLock::new();
    Box::new(move |win: &Win, out: Rect| {
        let (w, h) = (win.layer.w as usize, win.layer.h as usize);
        let images = done.get_or_init(|| {
            // 整層窗口:`win.px` 就是整個圖層。
            let source: Vec<[f32; 4]> = win.px.iter().map(|&p| premultiply(p)).collect();
            (0..levels)
                .into_par_iter()
                .map(|i| if i == 0 { source.clone() } else { blurred(&source, w, h, radius * (i as f64 / (levels - 1) as f64).powf(GAMMA)) })
                .collect()
        });
        let scale = (levels - 1) as f64;
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let (u, t) = (x - mask.rect.x, y - mask.rect.y);
                let value = if u < 0 || t < 0 || u >= mask.rect.w as i32 || t >= mask.rect.h as i32 {
                    0.0
                } else {
                    let luma = mask.luma_alpha(u, t)[0];
                    (if linear_mask { eotf(luma) } else { luma }) as f64
                };
                let position = value.clamp(0.0, 1.0).powf(1.0 / GAMMA) * scale;
                let j = (position as usize).min(levels - 2);
                let (low, high) = ((j as f64 / scale).powf(GAMMA), ((j + 1) as f64 / scale).powf(GAMMA));
                let mix = ((value.clamp(0.0, 1.0) - low) / (high - low)) as f32;
                let at = (y - win.layer.y) as usize * w + (x - win.layer.x) as usize;
                v.push(unpremultiply(std::array::from_fn(|c| images[j][at][c] + mix * (images[j + 1][at][c] - images[j][at][c]))));
            }
        }
        v
    })
}

fn layer_param(name: &str, label: &str) -> ParamSpec {
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Layer, default: None, range: None }
}

pub(super) fn procs() -> Vec<Arc<dyn Procedure>> {
    vec![
        Arc::new(AuxProc {
            info: info(
                "gimp:bump-map",
                &["Map", "Bump Map"],
                vec![
                    layer_param("aux", "Map"),
                    int_param("type", "Type", 0, (0.0, 2.0)),
                    bool_param("compensate", "Compensate", true),
                    bool_param("invert", "Invert", false),
                    bool_param("tiled", "Tiled", false),
                    float_param("azimuth", "Azimuth", 135.0, (0.0, 360.0)),
                    float_param("elevation", "Elevation", 45.0, (0.5, 90.0)),
                    int_param("depth", "Depth", 3, (1.0, 65.0)),
                    int_param("offset-x", "Offset X", 0, (-1000.0, 1000.0)),
                    int_param("offset-y", "Offset Y", 0, (-1000.0, 1000.0)),
                    float_param("waterlevel", "Waterlevel", 0.0, (0.0, 1.0)),
                    float_param("ambient", "Ambient lighting factor", 0.0, (0.0, 1.0)),
                ],
            ),
            space: Space::NonLinear,
            build: bump_map,
        }),
        Arc::new(AuxProc {
            info: info(
                "gimp:displace",
                &["Map", "Displace"],
                vec![
                    layer_param("aux", "Horizontal map"),
                    layer_param("aux2", "Vertical map"),
                    int_param("displace-mode", "Displacement mode", 0, (0.0, 1.0)),
                    int_param("sampler-type", "Resampling method", 2, (0.0, 4.0)),
                    int_param("abyss-policy", "Abyss policy", 1, (0.0, 4.0)),
                    float_param("amount-x", "X displacement", 0.0, (-500.0, 500.0)),
                    float_param("amount-y", "Y displacement", 0.0, (-500.0, 500.0)),
                    bool_param("center", "Center displacement", false),
                    float_param("center-x", "Center X", 0.5, (0.0, 1.0)),
                    float_param("center-y", "Center Y", 0.5, (0.0, 1.0)),
                ],
            ),
            space: Space::NonLinear,
            build: displace,
        }),
        Arc::new(AuxProc {
            info: info(
                "gimp:variable-blur",
                &["Blur", "Variable Blur"],
                vec![layer_param("aux", "Mask"), float_param("radius", "Radius", 10.0, (0.0, 200.0)), bool_param("linear-mask", "Linear mask", false), bool_param("high-quality", "High quality", false)],
            ),
            space: Space::Linear,
            build: variable_blur,
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(rect: Rect, value: impl Fn(u32) -> f32) -> Plane {
        let px = (0..rect.h).flat_map(|_| 0..rect.w).map(|x| [value(x), value(x), value(x), 1.0]).collect();
        Plane { rect, px: Arc::new(px), linear: false }
    }

    #[test]
    fn the_second_image_drives_the_result() {
        let rect = Rect::new(0, 0, 32, 8);
        let data: Vec<[f32; 4]> = (0..8).flat_map(|_| 0..32).map(|x| [x as f32 / 32.0, 0.5, 0.5, 1.0]).collect();
        let win = Win { layer: rect, rect, px: Arc::new(data.clone()) };
        let flat = |v: f32| [plane(rect, move |_| v), plane(rect, move |_| v)];
        // 平的高度圖:法線垂直,補償後原樣。
        let bumped = bump_map(&Args::new(), flat(0.5))(&win, rect);
        assert!(bumped.iter().zip(&data).all(|(a, b)| (a[0] - b[0]).abs() < 1e-5));
        // 白色的位移圖:每格往右讀 amount 像素。
        let args = Args::from([("amount-x".to_string(), Value::Float(4.0)), ("sampler-type".to_string(), Value::Float(0.0))]);
        let moved = displace(&args, flat(1.0))(&win, rect);
        assert!((moved[10][0] - data[14][0]).abs() < 1e-3, "{:?}", moved[10]);
        // 黑遮罩不模糊,白遮罩模糊。
        assert!(variable_blur(&Args::new(), flat(0.0))(&win, rect).iter().zip(&data).all(|(a, b)| (a[0] - b[0]).abs() < 1e-5));
        let soft = variable_blur(&Args::new(), flat(1.0))(&win, rect);
        assert!((soft[0][0] - data[0][0]).abs() > 0.05);
    }
}
