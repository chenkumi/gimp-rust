//! GIMP 的 MyPaint surface(`gimpmybrushsurface.c`):印章直接合成到圖層上,取色也從圖層讀。
//! 像素是感知空間的非預乘 RGBA(`R'G'B'A float`)。

use gimp_engine::{Rect, TileCoord};

use super::tables::{SPECTRAL_B, SPECTRAL_G, SPECTRAL_R, T_MATRIX};
use crate::clone::{perceptual, store};
use crate::selection::Selection;
use crate::state::{Layer, STORE_TILE};

/// `WGM_EPSILON`
pub(super) const EPSILON: f32 = 0.001;

/// `rgb_to_spectral`
pub(super) fn rgb_to_spectral(rgb: [f32; 3]) -> [f32; 10] {
    let [r, g, b] = rgb.map(|v| v * (1.0 - EPSILON) + EPSILON);
    std::array::from_fn(|i| SPECTRAL_R[i] * r + SPECTRAL_G[i] * g + SPECTRAL_B[i] * b)
}

/// `spectral_to_rgb`
pub(super) fn spectral_to_rgb(spectral: &[f32; 10]) -> [f32; 3] {
    std::array::from_fn(|c| {
        let v: f32 = (0..10).map(|i| T_MATRIX[c][i] * spectral[i]).sum();
        ((v - EPSILON) / (1.0 - EPSILON)).clamp(0.0, 1.0)
    })
}

/// `spectral_blend_factor`
fn spectral_blend_factor(x: f32) -> f32 {
    let b = x * 5.714286 - 2.857143;
    0.5 + b / (1.0 + b.abs() * 1.65)
}

/// 一個印章(`draw_dab_2` 的參數)。
pub(super) struct Dab {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub color: [f32; 3],
    pub opaque: f32,
    pub hardness: f32,
    /// 目標 Alpha(橡皮擦 < 1)。
    pub alpha: f32,
    pub aspect: f32,
    pub angle: f32,
    pub colorize: f32,
    pub posterize: f32,
    pub posterize_num: f32,
    pub paint: f32,
}

pub(super) struct Surface<'a> {
    layer: &'a mut Layer,
    selection: Option<&'a Selection>,
    no_erasing: bool,
    /// 圖層座標。
    pub dirty: Option<Rect>,
}

/// `calculate_rr`
fn rr_at(px: i32, py: i32, d: &Dab, aspect: f32, sn: f32, cs: f32, inv: f32) -> f32 {
    let (xx, yy) = (px as f32 + 0.5 - d.x, py as f32 + 0.5 - d.y);
    let yyr = (yy * cs - xx * sn) * aspect;
    let xxr = yy * sn + xx * cs;
    (yyr * yyr + xxr * xxr) * inv
}

/// `calculate_rr_antialiased`(半徑小於 3 px)
fn rr_antialiased(px: i32, py: i32, d: &Dab, aspect: f32, sn: f32, cs: f32, inv: f32, aa_start: f32) -> f32 {
    let (right, bottom) = (d.x - px as f32, d.y - py as f32);
    let (center_x, center_y) = (right - 0.5, bottom - 0.5);
    let (left, top) = (right - 1.0, bottom - 1.0);
    let sample = |x: f32, y: f32| {
        let yyr = (y * cs - x * sn) * aspect;
        let xxr = y * sn + x * cs;
        yyr * yyr + xxr * xxr
    };
    let (nx, ny, rr_near) = if left < 0.0 && right > 0.0 && top < 0.0 && bottom > 0.0 {
        (0.0, 0.0, 0.0)
    } else {
        let t = (center_x * cs + center_y * sn) / (cs * cs + sn * sn);
        let (nx, ny) = ((cs * t).max(left).min(right), (sn * t).max(top).min(bottom));
        (nx, ny, sample(nx, ny) * inv)
    };
    if rr_near > 1.0 {
        return rr_near;
    }
    // `sign_point_in_line( center, cs, -sn )`
    let sign = (center_x - cs) * sn - cs * (center_y + sn);
    let area = (1.0 / std::f32::consts::PI).sqrt();
    let (fx, fy) = if sign < 0.0 { (nx - sn * area, ny + cs * area) } else { (nx + sn * area, ny - cs * area) };
    let r_far = sample(fx, fy);
    let rr_far = r_far * inv;
    if r_far < aa_start {
        return (rr_far + rr_near) * 0.5;
    }
    1.0 - (1.0 - rr_near) / (1.0 + (rr_far - rr_near))
}

fn area_of(x: f32, y: f32, radius: f32) -> (i32, i32, i32, i32) {
    ((x - radius).floor() as i32, (y - radius).floor() as i32, (x + radius).ceil() as i32, (y + radius).ceil() as i32)
}

impl<'a> Surface<'a> {
    pub fn new(layer: &'a mut Layer, selection: Option<&'a Selection>, no_erasing: bool) -> Self {
        Self { layer, selection, no_erasing, dirty: None }
    }

    /// 選取值(`paint_mask`)。
    fn mask(&self, x: i32, y: i32) -> f32 {
        self.selection.map_or(1.0, |s| s.get(x + self.layer.offset.x, y + self.layer.offset.y) as f32 / 255.0)
    }

    /// `gimp_mypaint_surface_get_color_2`:圓內像素依距離加權的平均色;`paint` > 0 時以光譜混合。
    pub fn get_color(&self, x: f32, y: f32, radius: f32, paint: f32) -> [f32; 4] {
        let radius = radius.max(1.0);
        let (x0, y0, x1, y1) = area_of(x, y, radius);
        let inv = 1.0 / (radius * radius);
        let (w, h, bpp, raw) = (self.layer.size.w as i32, self.layer.size.h as i32, self.layer.bpp, self.layer.raw);
        let t = STORE_TILE as i32;
        let (mut weight, mut sum, mut spectral) = (0.0f32, [0.0f32; 4], [0.0f32; 10]);
        let mut tile = (TileCoord { tx: i32::MIN, ty: 0 }, None);
        for iy in y0..y1 {
            let yy = iy as f32 + 0.5 - y;
            for ix in x0..x1 {
                let xx = ix as f32 + 0.5 - x;
                let rr = (yy * yy + xx * xx) * inv;
                if rr > 1.0 || w == 0 || h == 0 {
                    continue;
                }
                let pixel_weight = (1.0 - rr) * self.mask(ix, iy);
                // `GEGL_ABYSS_CLAMP`
                let (cx, cy) = (ix.clamp(0, w - 1), iy.clamp(0, h - 1));
                let coord = TileCoord { tx: cx / t, ty: cy / t };
                if tile.0 != coord {
                    tile = (coord, self.layer.tiles.get(&coord));
                }
                let p = match tile.1 {
                    Some(data) => {
                        let at = ((cy % t) * t + cx % t) as usize * bpp;
                        perceptual(&data[at..at + bpp], raw)
                    }
                    None => [0.0; 4],
                };
                let a = pixel_weight * p[3];
                sum[3] += a;
                weight += pixel_weight;
                if paint > 0.0 && p[3] > 0.0 && sum[3] > 0.0 {
                    let fac = a / sum[3];
                    let new = rgb_to_spectral([p[0], p[1], p[2]]);
                    for i in 0..10 {
                        spectral[i] = new[i].powf(fac) * spectral[i].powf(1.0 - fac);
                    }
                }
                if paint < 1.0 {
                    for c in 0..3 {
                        sum[c] += pixel_weight * p[c] * p[3];
                    }
                }
            }
        }
        if !(sum[3] > 0.0 && weight > 0.0) {
            return [0.0; 4];
        }
        let a = sum[3] / weight;
        let mut rgb = [sum[0] / weight / a, sum[1] / weight / a, sum[2] / weight / a];
        if paint > 0.0 {
            let mixed = spectral_to_rgb(&spectral);
            for c in 0..3 {
                rgb[c] = rgb[c] * (1.0 - paint) + mixed[c] * paint;
            }
        }
        [rgb[0].clamp(0.0, 1.0), rgb[1].clamp(0.0, 1.0), rgb[2].clamp(0.0, 1.0), a.clamp(0.0, 1.0)]
    }

    /// `gimp_mypaint_surface_draw_dab_2`
    pub fn draw_dab(&mut self, d: &Dab) {
        let posterize = d.posterize.clamp(0.0, 1.0);
        let levels = (d.posterize_num * 100.0 + 0.5).floor().clamp(1.0, 128.0);
        let paint = d.paint.clamp(0.0, 1.0);
        let hardness = d.hardness.clamp(0.0, 1.0);
        let slope1 = -(1.0 / hardness - 1.0);
        let slope2 = -hardness / (1.0 - hardness);
        let aspect = d.aspect.max(1.0);
        let aa_start = (d.radius - 1.0).max(0.0);
        let aa_start = aa_start * aa_start / aspect;
        let normal = d.opaque * (1.0 - d.colorize) * (1.0 - posterize);
        let colorize = d.opaque * d.colorize;
        let (sn, cs) = (d.angle / 360.0 * 2.0 * std::f32::consts::PI).sin_cos();
        let inv = 1.0 / (d.radius * d.radius);

        let (x0, y0, x1, y1) = area_of(d.x, d.y, d.radius);
        let (x0, y0) = (x0.max(0), y0.max(0));
        let (x1, y1) = (x1.min(self.layer.size.w as i32), y1.min(self.layer.size.h as i32));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let area = Rect { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 };
        self.dirty = crate::apply::union(self.dirty, area);
        let (bpp, raw, has_alpha, offset) = (self.layer.bpp, self.layer.raw, self.layer.has_alpha, self.layer.offset);
        let selection = self.selection;
        for coord in Layer::coords_in(area) {
            let tr = Layer::tile_rect(coord);
            let tile = self.layer.tile_for_write(coord);
            for iy in tr.y.max(y0)..(tr.y + tr.h as i32).min(y1) {
                for ix in tr.x.max(x0)..(tr.x + tr.w as i32).min(x1) {
                    let rr = if d.radius < 3.0 { rr_antialiased(ix, iy, d, aspect, sn, cs, inv, aa_start) } else { rr_at(ix, iy, d, aspect, sn, cs, inv) };
                    // `calculate_alpha_for_rr`
                    let base = if rr > 1.0 {
                        0.0
                    } else if rr <= hardness {
                        1.0 + rr * slope1
                    } else {
                        rr * slope2 - slope2
                    };
                    let mask = selection.map_or(1.0, |s| s.get(ix + offset.x, iy + offset.y) as f32 / 255.0);
                    let alpha = base * normal * mask;
                    // 沒有東西要改的像素不寫回(避免取整誤差)。
                    if !(alpha > 0.0 || (base > 0.0 && (colorize > 0.0 || posterize > 0.0))) {
                        continue;
                    }
                    let at = ((iy - tr.y) * STORE_TILE as i32 + (ix - tr.x)) as usize * bpp;
                    let px = &mut tile[at..at + bpp];
                    let old = perceptual(px, raw);
                    let dst = if has_alpha { old[3] } else { 1.0 };
                    let mut a = alpha * (d.alpha - dst) + dst;
                    let mut rgb = [old[0], old[1], old[2]];
                    if a > 0.0 {
                        let src_term = alpha * d.alpha / a;
                        let dst_term = 1.0 - src_term;
                        let add: [f32; 3] = std::array::from_fn(|c| d.color[c] * src_term + rgb[c] * dst_term);
                        rgb = if paint > 0.0 && dst > 0.0 {
                            let factor = spectral_blend_factor(dst).clamp(0.0, 1.0);
                            let (src, under) = (rgb_to_spectral(d.color), rgb_to_spectral(rgb));
                            let mixed = spectral_to_rgb(&std::array::from_fn(|i| src[i].powf(src_term) * under[i].powf(dst_term)));
                            std::array::from_fn(|c| (1.0 - factor) * add[c] + factor * mixed[c])
                        } else {
                            add
                        };
                    }
                    if colorize > 0.0 && base > 0.0 {
                        let alpha = base * colorize;
                        a = alpha + dst - alpha * dst;
                        if a > 0.0 {
                            let src_term = alpha / a;
                            let tint = super::brush::rgb_to_hsl(d.color);
                            let under = super::brush::rgb_to_hsl(rgb);
                            let out = super::brush::hsl_to_rgb([tint[0], tint[1], under[2]]);
                            rgb = std::array::from_fn(|c| out[c] * src_term + rgb[c] * (1.0 - src_term));
                        }
                    }
                    if posterize > 0.0 && base > 0.0 {
                        let alpha = base * posterize;
                        a = alpha + dst - alpha * dst;
                        if a > 0.0 {
                            let src_term = alpha / a;
                            rgb = std::array::from_fn(|c| (rgb[c] * levels + 0.5).floor() / levels * src_term + rgb[c] * (1.0 - src_term));
                        }
                    }
                    if self.no_erasing {
                        a = a.max(old[3]);
                    }
                    store([rgb[0], rgb[1], rgb[2], if has_alpha { a } else { 1.0 }], raw, px);
                }
            }
        }
    }
}
