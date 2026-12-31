//! 內建程序。它們實作與外掛**相同**的 `Procedure` trait,只透過 `ImageAccess` 碰像素,
//! 所以同時驗證了擴充 API:分塊存取、`required_input_region`、取消、進度。

use crate::args::float_arg;
use crate::linear;
use std::sync::Arc;

use gimp_engine::extension::{
    Args, ParamSpec, ParamType, PixelBuffer, PixelTile, ProcedureContext, ProcedureVersion, ResourceLimits,
};
use gimp_engine::{
    EngineError, Procedure, ProcedureInfo, ProcedureRegistry, Rect, Result, Rgba, TileCoord, Value,
};

use crate::apply::intersect;
use crate::state::STORE_TILE;

pub fn builtin_registry() -> ProcedureRegistry {
    let mut r = ProcedureRegistry::default();
    r.register(Arc::new(GaussianBlur::new())).expect("unique");
    r.register(Arc::new(Invert::new())).expect("unique");
    r.register(Arc::new(Offset::new())).expect("unique");
    r.register(Arc::new(GeglGraph::new())).expect("unique");
    crate::colorprocs::register(&mut r);
    crate::nbhd::register(&mut r);
    r
}

fn info(name: &str, label: &str, params: Vec<ParamSpec>, effect_capable: bool) -> ProcedureInfo {
    ProcedureInfo {
        name: name.into(),
        version: ProcedureVersion { major: 1, minor: 0 },
        label: label.into(),
        menu_path: vec!["Filters".into(), label.into()],
        params,
        needs_layer: true,
        effect_capable,
        limits: ResourceLimits::default(),
    }
}

// ───────────────────────── 高斯模糊(三次方框模糊近似)─────────────────────────

pub struct GaussianBlur {
    info: ProcedureInfo,
}

impl GaussianBlur {
    fn new() -> Self {
        Self {
            info: info(
                "gimp:gaussian-blur",
                "Gaussian Blur",
                vec![ParamSpec {
                    name: "radius".into(),
                    label: "Radius".into(),
                    ty: ParamType::Float,
                    default: Some(Value::Float(5.0)),
                    range: Some((0.0, 200.0)),
                }, ParamSpec { name: "perceptual".into(), label: "Blur in perceptual space".into(), ty: ParamType::Bool, default: Some(Value::Bool(false)), range: None }],
                true,
            ),
        }
    }
}

/// 三次方框模糊的單次半徑,與總影響範圍(= 3 倍)。
fn box_radius(radius: f64) -> usize {
    ((radius / 3.0).round() as usize).max(if radius > 0.0 { 1 } else { 0 })
}

/// 模糊的半徑類參數除以 `scale`;不是數字時放棄草稿。
pub(crate) fn scaled_args(args: &Args, scale: f64) -> Option<Args> {
    let mut args = args.clone();
    for (name, value) in &mut args {
        if matches!(name.as_str(), "radius" | "std-dev-x" | "std-dev-y") {
            let Value::Float(v) = value else { return None };
            *v /= scale;
        }
    }
    Some(args)
}

impl Procedure for GaussianBlur {
    fn draft_args(&self, args: &Args, scale: f64) -> Option<Args> {
        scaled_args(args, scale)
    }

    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn required_input_region(&self, output: Rect, args: &Args) -> Rect {
        // 三次方框模糊,每次向外看 br 像素 → 總共 3·br。少給一點就會在分塊交界出現接縫。
        output.inflate(3 * box_radius(float_arg(args, "radius", 5.0)) as u32)
    }

    fn tile_margin(&self, args: &Args) -> Option<u32> {
        Some(3 * box_radius(float_arg(args, "radius", 5.0)) as u32)
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
        let radius = float_arg(args, "radius", 5.0);
        let br = box_radius(radius);
        if br == 0 {
            return Ok(vec![]);
        }
        // 模糊預設在線性光下算(GEGL `RaGaBaA float`),`perceptual` 時在編碼值上算;儲存已經是目標空間時解碼是恆等。
        let transfer = cx.image.layer_color_space(layer)?.transfer;
        let perceptual = crate::args::perceptual(args);
        let light = crate::linear::Light::of(gimp_engine::BlendSpace::Linear, transfer);
        let bounds = cx.image.layer_rect(layer)?;
        let target = cx.region.map_or(bounds, |r| intersect(r, bounds));
        let tile = cx.image.tile_size() as i32;

        let coords: Vec<TileCoord> = {
            let t = tile;
            let (x1, y1) = (target.x + target.w as i32, target.y + target.h as i32);
            let mut v = Vec::new();
            for ty in target.y.div_euclid(t)..=(y1 - 1).div_euclid(t) {
                for tx in target.x.div_euclid(t)..=(x1 - 1).div_euclid(t) {
                    v.push(TileCoord { tx, ty });
                }
            }
            v
        };

        // 先把每個分塊的結果全算好再寫回:讀取永遠看到**原始**像素,否則相鄰分塊會吃到已模糊的鄰居。
        // 讀取(便宜,序列)與運算(昂貴,平行)分開:ImageAccess 不必是 Sync。
        let mut jobs: Vec<(Rect, Rect, PixelBuffer)> = Vec::with_capacity(coords.len());
        for c in &coords {
            if (cx.is_cancelled)() {
                return Err(EngineError::Cancelled);
            }
            let tile_rect = intersect(Rect::new(c.tx * tile, c.ty * tile, tile as u32, tile as u32), target);
            if tile_rect.is_empty() {
                continue;
            }
            let input_rect = intersect(self.required_input_region(tile_rect, args), bounds);
            let input = cx.image.read_region(layer, input_rect)?;
            jobs.push((tile_rect, input_rect, input));
        }
        let total = jobs.len().max(1);
        let done = std::sync::atomic::AtomicUsize::new(0);
        let threads = crate::composite::threads().min(jobs.len().max(1));
        let chunk = jobs.len().div_ceil(threads).max(1);
        let cancelled = cx.is_cancelled;
        let progress = cx.progress;
        let results: Vec<Option<(Rect, PixelBuffer)>> = std::thread::scope(|s| {
            let handles: Vec<_> = jobs
                .chunks(chunk)
                .map(|part| {
                    let done = &done;
                    s.spawn(move || {
                        part.iter()
                            .map(|(tile_rect, input_rect, input)| {
                                if cancelled() {
                                    return None;
                                }
                                // 儲存是編碼值時用恆等的表就是在編碼值上算;儲存是線性值時另外換算。
                                let encode = perceptual && (light.raw() || input.format == gimp_engine::PixelFormat::RGBA_F32);
                                let light = if perceptual && !encode { crate::linear::Light::Raw } else { light };
                                let blurred = blur_premultiplied(input, br, light, encode);
                                let (ox, oy) = ((tile_rect.x - input_rect.x) as u32, (tile_rect.y - input_rect.y) as u32);
                                let out = crop(&blurred, ox, oy, tile_rect.w, tile_rect.h);
                                let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                                progress(n as f32 / total as f32, "Gaussian Blur");
                                Some((*tile_rect, out))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().expect("blur thread")).collect()
        });
        if results.iter().any(Option::is_none) {
            return Err(EngineError::Cancelled);
        }
        let results: Vec<(Rect, PixelBuffer)> = results.into_iter().flatten().collect();
        for (rect, buf) in results {
            cx.image.write_region(layer, gimp_engine::Point { x: rect.x, y: rect.y }, &buf)?;
        }
        Ok(vec![])
    }
}

fn crop(src: &PixelBuffer, x: u32, y: u32, w: u32, h: u32) -> PixelBuffer {
    let bpp = src.data.len() / (src.size.w * src.size.h) as usize; // 4(RGBA8)或 8(RGBA16)
    let mut data = Vec::with_capacity((w * h) as usize * bpp);
    for row in y..y + h {
        let s = (row * src.size.w + x) as usize * bpp;
        data.extend_from_slice(&src.data[s..s + w as usize * bpp]);
    }
    PixelBuffer { size: gimp_engine::Size { w, h }, format: src.format, data }
}

/// RGBA8(非預乘)→ 預乘的線性光 f32 → 三次方框模糊 → 非預乘 RGBA8。邊緣夾住。
///
/// 色彩空間依 GEGL `operations/common/gblur-1d.c` 的 `prepare`(`RaGaBaA float`,不看文件的 `BlendSpace`)。
/// 模糊核心本身未對齊:GEGL 是高斯(FIR / IIR,參數為 std-dev),這裡是三次方框近似。
/// `encode`:儲存是線性值而要在編碼值上模糊。
fn blur_premultiplied(src: &PixelBuffer, br: usize, light: crate::linear::Light, encode: bool) -> PixelBuffer {
    let (w, h) = (src.size.w as usize, src.size.h as usize);
    let mut f: Vec<f32> = Vec::with_capacity(w * h * 4);
    let (dec, enc) = (linear::decode_table(light), linear::encode_table(light));
    // 16 位元:同一套算式,取樣與 alpha 是 16 位元(alpha 的單位是 `amax`)。
    let deep = src.format == gimp_engine::PixelFormat::RGBA16;
    let float = src.format == gimp_engine::PixelFormat::RGBA_F32;
    let amax = if deep { 65535.0 } else if float { 1.0 } else { 255.0 };
    if float {
        // 32 位元浮點:儲存就是線性、非預乘,不量化也不截斷。
        for p in src.data.chunks_exact(16) {
            let v = |c: usize| f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]);
            let a = v(3);
            f.extend_from_slice(&[v(0) * a, v(1) * a, v(2) * a, a]);
        }
    } else if deep {
        for p in src.data.chunks_exact(8) {
            let v = |c: usize| u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]);
            let a = v(3) as f32 / amax;
            f.extend_from_slice(&[linear::decode16(light, v(0)) * a, linear::decode16(light, v(1)) * a, linear::decode16(light, v(2)) * a, v(3) as f32]);
        }
    } else {
        for p in src.data.chunks_exact(4) {
            let a = p[3] as f32 / amax;
            f.extend_from_slice(&[dec[p[0] as usize] * a, dec[p[1] as usize] * a, dec[p[2] as usize] * a, p[3] as f32]);
        }
    }
    // 預乘值換曲線:先除掉 alpha。
    let convert = |f: &mut [f32], curve: fn(f32) -> f32| {
        for p in f.chunks_exact_mut(4) {
            let a = p[3] / amax;
            if a > 1e-6 {
                for v in &mut p[..3] {
                    *v = curve(*v / a) * a;
                }
            }
        }
    };
    if encode {
        convert(&mut f, crate::colorprocs::oetf);
    }
    let mut tmp = vec![0f32; f.len()];
    for _ in 0..3 {
        box_pass(&f, &mut tmp, w, h, br, true);
        box_pass(&tmp, &mut f, w, h, br, false);
    }
    if encode {
        convert(&mut f, crate::colorprocs::eotf);
    }
    let mut data = Vec::with_capacity(w * h * if float { 16 } else if deep { 8 } else { 4 });
    for p in f.chunks_exact(4) {
        let a = p[3] / amax;
        let inv = if a > 1e-6 { 1.0 / a } else { 0.0 };
        if float {
            for v in [p[0] * inv, p[1] * inv, p[2] * inv, p[3]] {
                data.extend_from_slice(&v.to_le_bytes());
            }
            continue;
        }
        if deep {
            for c in 0..3 {
                data.extend_from_slice(&linear::encode16(light, p[c] * inv).to_le_bytes());
            }
            data.extend_from_slice(&((p[3] + 0.5).clamp(0.0, amax) as u16).to_le_bytes());
            continue;
        }
        for c in 0..3 {
            data.push(enc[linear::index(p[c] * inv)]);
        }
        data.push((p[3] + 0.5).clamp(0.0, amax) as u8);
    }
    PixelBuffer { size: src.size, format: src.format, data }
}

/// 一次方框模糊(滑動視窗)。`horizontal` 決定方向。
fn box_pass(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize, horizontal: bool) {
    let (lines, len, stride_line, stride_px) = if horizontal { (h, w, w * 4, 4) } else { (w, h, 4, w * 4) };
    let win = (2 * r + 1) as f32;
    for line in 0..lines {
        let base = line * stride_line;
        for ch in 0..4 {
            let at = |i: isize| src[base + (i.clamp(0, len as isize - 1) as usize) * stride_px + ch];
            let mut sum: f32 = (-(r as isize)..=r as isize).map(at).sum();
            for i in 0..len {
                dst[base + i * stride_px + ch] = sum / win;
                sum += at(i as isize + r as isize + 1) - at(i as isize - r as isize);
            }
        }
    }
}

// ───────────────────────── 反相(純分塊程序)─────────────────────────

pub struct Invert {
    info: ProcedureInfo,
}

/// 只是登記名稱與參數:`apply::run_procedure` 把它展開成各步驟(只有引擎拿得到其他程序)。
struct GeglGraph {
    info: ProcedureInfo,
}

impl GeglGraph {
    fn new() -> Self {
        let pipeline = ParamSpec { name: "string".into(), label: "Pipeline".into(), ty: ParamType::String, default: Some(Value::String(String::new())), range: None };
        Self { info: info(crate::gegl_graph::NAME, "GEGL Graph", vec![pipeline], true) }
    }
}

impl Procedure for GeglGraph {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn run(&self, _cx: &mut ProcedureContext<'_>, _args: &Args) -> Result<Vec<Value>> {
        Err(EngineError::NotAllowed("a GEGL graph is run by the engine".into()))
    }
}

impl Invert {
    fn new() -> Self {
        Self { info: info("gimp:invert", "Invert", vec![], true) }
    }
}

impl Procedure for Invert {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn pointwise(&self) -> bool {
        true
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, _args: &Args) -> Result<Vec<Value>> {
        let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
        let bounds = cx.image.layer_rect(layer)?;
        let tile = cx.image.tile_size();
        let tiles_x = bounds.w.div_ceil(tile) as i32;
        let tiles_y = bounds.h.div_ceil(tile) as i32;
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                if (cx.is_cancelled)() {
                    return Err(EngineError::Cancelled);
                }
                // 稀疏:沒配置的分塊是全透明,反相後仍是全透明,不需要配置。
                let Some(t) = cx.image.read_tile(layer, TileCoord { tx, ty })? else { continue };
                let mut data = t.data.to_vec();
                if t.format == gimp_engine::PixelFormat::RGBA_F32 {
                    // 線性值取 1 − v(GIMP 的 `gimp:invert` 也是在線性光下反相);alpha 為 0 的像素不動。
                    for p in data.chunks_exact_mut(16) {
                        if f32::from_le_bytes([p[12], p[13], p[14], p[15]]) != 0.0 {
                            for c in 0..3 {
                                let v = f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]);
                                p[c * 4..c * 4 + 4].copy_from_slice(&(1.0 - v).to_le_bytes());
                            }
                        }
                    }
                } else if t.format == gimp_engine::PixelFormat::RGBA16 {
                    for p in data.chunks_exact_mut(8) {
                        if p[6] != 0 || p[7] != 0 {
                            for c in 0..3 {
                                let v = u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]);
                                p[c * 2..c * 2 + 2].copy_from_slice(&(65535 - v).to_le_bytes());
                            }
                        }
                    }
                } else {
                    for p in data.chunks_exact_mut(4) {
                        if p[3] != 0 {
                            p[0] = 255 - p[0];
                            p[1] = 255 - p[1];
                            p[2] = 255 - p[2];
                        }
                    }
                }
                cx.image.write_tile(layer, &PixelTile { data: Arc::from(data), ..t })?;
            }
        }
        let _ = STORE_TILE;
        Ok(vec![])
    }
}

// ───────────────────────── 位移 ─────────────────────────

/// `gimp:offset`(`app/operations/gimpoperationoffset.c`,GPL-3.0-or-later)的 `type`:值同 `GimpOffsetType`。
pub const OFFSET_COLOR: i64 = 0;
/// Also what the procedure does for the wrap-less types it has no fill for; the name is for callers and tests.
#[allow(dead_code)]
pub const OFFSET_TRANSPARENT: i64 = 1;
pub const OFFSET_WRAP_AROUND: i64 = 2;

/// 位移整個圖層。對齊 `gimp_operation_offset_get_offset` 與 `gimp_operation_offset_process`:內容平移 `(x, y)`;
/// 環繞時位移對圖層寬高取模(負數補成正的),移出去的從另一邊回來;其他型態位移限制在 ±寬高,空出來的地方填 `fill`
/// (透明型態是全透明),移出去的丟掉。位移為 0 時回傳 `None`(GIMP 直接輸出輸入)。
///
/// 未對齊:`gimp_drawable_offset` 在有選取時先用**選取範圍**的寬高對位移取模,再交給運算子用圖層寬高取模;
/// 這裡只用圖層寬高(選取只影響結果的遮罩)。
fn offset_buffer(src: &PixelBuffer, x: i64, y: i64, kind: i64, fill: &[u8]) -> Option<PixelBuffer> {
    let bpp = fill.len(); // 一個像素的儲存位元組數(4 或 8)
    let (w, h) = (src.size.w as i64, src.size.h as i64);
    if w == 0 || h == 0 {
        return None;
    }
    let wrap = kind == OFFSET_WRAP_AROUND;
    let (x, y) = if wrap {
        (x.rem_euclid(w), y.rem_euclid(h))
    } else {
        (x.clamp(-w, w), y.clamp(-h, h))
    };
    if x == 0 && y == 0 {
        return None;
    }
    let fill = if kind == OFFSET_COLOR { fill.to_vec() } else { vec![0; bpp] };
    let mut data = vec![0u8; src.data.len()];
    for py in 0..h {
        let sy = py - y;
        let row = &mut data[(py * w) as usize * bpp..((py + 1) * w) as usize * bpp];
        let sy = if wrap { Some(sy.rem_euclid(h)) } else { (0..h).contains(&sy).then_some(sy) };
        for px in 0..w {
            let sx = px - x;
            let sx = if wrap { Some(sx.rem_euclid(w)) } else { (0..w).contains(&sx).then_some(sx) };
            let to = px as usize * bpp;
            match (sx, sy) {
                (Some(sx), Some(sy)) => {
                    let from = (sy * w + sx) as usize * bpp;
                    row[to..to + bpp].copy_from_slice(&src.data[from..from + bpp]);
                }
                _ => row[to..to + bpp].copy_from_slice(&fill),
            }
        }
    }
    Some(PixelBuffer { size: src.size, format: src.format, data })
}

pub struct Offset {
    info: ProcedureInfo,
}

impl Offset {
    fn new() -> Self {
        let int = |name: &str, label: &str, default: i64, range: (f64, f64)| ParamSpec {
            name: name.into(),
            label: label.into(),
            ty: ParamType::Int,
            default: Some(Value::Int(default)),
            range: Some(range),
        };
        let mut i = info(
            "gimp:offset",
            "Offset",
            vec![
                int("x", "X", 0, (i32::MIN as f64, i32::MAX as f64)),
                int("y", "Y", 0, (i32::MIN as f64, i32::MAX as f64)),
                // 0 = fill with `color`, 1 = transparent, 2 = wrap around (`GimpOffsetType`).
                int("type", "Edge behavior", OFFSET_WRAP_AROUND, (0.0, 2.0)),
                ParamSpec {
                    name: "color".into(),
                    label: "Fill color".into(),
                    ty: ParamType::Color,
                    default: Some(Value::Color(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 })),
                    range: None,
                },
            ],
            true,
        );
        i.menu_path = vec!["Layer".into(), "Transform".into(), "Offset".into()];
        Self { info: i }
    }
}

impl Procedure for Offset {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
        let int = |name: &str, default: i64| match args.get(name) {
            Some(Value::Int(v)) => *v,
            Some(Value::Float(v)) => *v as i64,
            _ => default,
        };
        let fill = match args.get("color") {
            Some(Value::Color(c)) => {
                let light = crate::linear::Light::of(gimp_engine::BlendSpace::Linear, cx.image.layer_color_space(layer)?.transfer);
                crate::apply::color_px(cx.image.layer_format(layer)?, light, *c)
            }
            _ => {
                let light = crate::linear::Light::of(gimp_engine::BlendSpace::Linear, cx.image.layer_color_space(layer)?.transfer);
                crate::apply::color_px(cx.image.layer_format(layer)?, light, Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 })
            }
        };
        // The wrap is at the borders of what is processed: the selection's bounds on this layer, or the whole layer
        // (the operation's bounding box, as in GIMP).
        let whole = cx.image.layer_rect(layer)?;
        let bounds = cx.region.map_or(whole, |r| {
            let (x0, y0) = (r.x.max(whole.x), r.y.max(whole.y));
            let (x1, y1) = ((r.x + r.w as i32).min(whole.x + whole.w as i32), (r.y + r.h as i32).min(whole.y + whole.h as i32));
            Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
        });
        if bounds.is_empty() {
            return Ok(vec![]);
        }
        let src = cx.image.read_region(layer, bounds)?;
        if (cx.is_cancelled)() {
            return Err(EngineError::Cancelled);
        }
        let Some(out) = offset_buffer(&src, int("x", 0), int("y", 0), int("type", OFFSET_WRAP_AROUND), &fill) else {
            return Ok(vec![]);
        };
        cx.image.write_region(layer, gimp_engine::Point { x: bounds.x, y: bounds.y }, &out)?;
        Ok(vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_averages_in_linear_light() {
        let data: Vec<u8> = (0..100).flat_map(|x| if x < 50 { [0, 0, 0, 255] } else { [255; 4] }).collect();
        let src = PixelBuffer { size: gimp_engine::Size { w: 100, h: 1 }, format: gimp_engine::PixelFormat::RGBA8, data };
        let out = blur_premultiplied(&src, 2, crate::linear::Light::Srgb, false);
        let (left, right) = (out.data[49 * 4], out.data[50 * 4]);
        let dec = linear::decode_table(crate::linear::Light::Srgb);
        assert!((dec[left as usize] + dec[right as usize] - 1.0).abs() < 0.02, "light is conserved: {left} {right}");
        assert!(left > 128, "averaging encoded values would stay below the middle: {left}");
        // 線性儲存又要在編碼值上模糊:交界兩側的編碼值平均是一半。
        let out = blur_premultiplied(&src, 2, crate::linear::Light::Raw, true);
        let enc = |v: u8| crate::colorprocs::oetf(f32::from(v) / 255.0);
        assert!((enc(out.data[49 * 4]) + enc(out.data[50 * 4]) - 1.0).abs() < 0.02, "{} {}", out.data[49 * 4], out.data[50 * 4]);
    }

    fn row(px: &[u8]) -> PixelBuffer {
        let data: Vec<u8> = px.iter().flat_map(|&v| [v, v, v, 255]).collect();
        PixelBuffer { size: gimp_engine::Size { w: px.len() as u32, h: 1 }, format: gimp_engine::PixelFormat::RGBA8, data }
    }
    fn values(b: &PixelBuffer) -> Vec<(u8, u8)> {
        b.data.chunks_exact(4).map(|p| (p[0], p[3])).collect()
    }

    #[test]
    fn offset_wraps_around_with_a_negative_amount_taken_modulo_the_width() {
        let src = row(&[1, 2, 3, 4, 5]);
        let right = offset_buffer(&src, 2, 0, OFFSET_WRAP_AROUND, &[0; 4]).unwrap();
        assert_eq!(values(&right), [(4, 255), (5, 255), (1, 255), (2, 255), (3, 255)]);
        // -1 is 4 modulo 5 (`*x += bounds.width` when negative), and 7 is 2.
        let left = offset_buffer(&src, -1, 0, OFFSET_WRAP_AROUND, &[0; 4]).unwrap();
        assert_eq!(values(&left), [(2, 255), (3, 255), (4, 255), (5, 255), (1, 255)]);
        assert_eq!(values(&offset_buffer(&src, 7, 0, OFFSET_WRAP_AROUND, &[0; 4]).unwrap()), values(&right));
        // A whole turn is no change at all.
        assert!(offset_buffer(&src, 10, 0, OFFSET_WRAP_AROUND, &[0; 4]).is_none());
    }

    #[test]
    fn offset_without_wrap_fills_what_is_left_and_drops_what_leaves() {
        let src = row(&[1, 2, 3, 4, 5]);
        let fill = [9, 9, 9, 255];
        let color = offset_buffer(&src, 2, 0, OFFSET_COLOR, &fill).unwrap();
        assert_eq!(values(&color), [(9, 255), (9, 255), (1, 255), (2, 255), (3, 255)]);
        let clear = offset_buffer(&src, -2, 0, OFFSET_TRANSPARENT, &fill).unwrap();
        assert_eq!(values(&clear), [(3, 255), (4, 255), (5, 255), (0, 0), (0, 0)]);
        // The amount is limited to the width, so everything is gone and nothing wraps back.
        let gone = offset_buffer(&src, 500, 0, OFFSET_COLOR, &fill).unwrap();
        assert!(values(&gone).iter().all(|&p| p == (9, 255)));
    }

    #[test]
    fn offset_moves_rows_too() {
        let data: Vec<u8> = [1u8, 2, 3].iter().flat_map(|&v| [v, v, v, 255]).collect();
        let src = PixelBuffer { size: gimp_engine::Size { w: 1, h: 3 }, format: gimp_engine::PixelFormat::RGBA8, data };
        let down = offset_buffer(&src, 0, 1, OFFSET_WRAP_AROUND, &[0; 4]).unwrap();
        assert_eq!(values(&down), [(3, 255), (1, 255), (2, 255)]);
    }
}

#[cfg(test)]
mod declarations {
    /// 引擎依濾鏡的宣告決定行為;這裡鎖住內建濾鏡宣告了什麼。
    #[test]
    fn built_in_filters_declare_what_the_engine_used_to_decide_by_name() {
        let r = super::builtin_registry();
        let names = |keep: fn(&dyn gimp_engine::extension::Procedure) -> bool| {
            r.list().filter(|i| keep(r.get(&i.name).unwrap().as_ref())).map(|i| i.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(|p| p.pointwise()), [
            "gimp:brightness-contrast", "gimp:color-balance", "gimp:colorize", "gimp:curves", "gimp:desaturate",
            "gimp:hue-saturation", "gimp:invert", "gimp:levels", "gimp:posterize", "gimp:psd-black-white", "gimp:psd-brightness-contrast", "gimp:psd-color-lookup", "gimp:psd-exposure", "gimp:threshold",
        ]);
        assert_eq!(names(|p| p.needs_alpha()), ["gimp:color-to-alpha", "gimp:long-shadow"]);
        for style in ["gimp:drop-shadow", "gimp:bevel-emboss", "gimp:satin", "gimp:pattern-stroke", "gimp:exposure", "gimp:invert"] {
            assert!(!r.get(style).unwrap().clips_by_default(), "{style}");
        }
        assert!(r.get("gimp:gaussian-blur").unwrap().clips_by_default());
    }
}
