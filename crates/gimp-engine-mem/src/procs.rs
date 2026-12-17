//! 內建程序。它們實作與外掛**相同**的 `Procedure` trait,只透過 `ImageAccess` 碰像素,
//! 所以同時驗證了擴充 API:分塊存取、`required_input_region`、取消、進度。

use crate::linear;
use std::sync::Arc;

use gimp_engine::extension::{
    Args, ParamSpec, ParamType, PixelBuffer, PixelTile, ProcedureContext, ProcedureVersion, ResourceLimits,
};
use gimp_engine::{
    EngineError, Procedure, ProcedureInfo, ProcedureRegistry, Rect, Result, TileCoord, Value,
};

use crate::apply::intersect;
use crate::state::STORE_TILE;

pub fn builtin_registry() -> ProcedureRegistry {
    let mut r = ProcedureRegistry::default();
    r.register(Arc::new(GaussianBlur::new())).expect("unique");
    r.register(Arc::new(Invert::new())).expect("unique");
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

fn float_arg(args: &Args, name: &str, default: f64) -> f64 {
    match args.get(name) {
        Some(Value::Float(v)) => *v,
        Some(Value::Int(v)) => *v as f64,
        _ => default,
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
                }],
                true,
            ),
        }
    }
}

/// 三次方框模糊的單次半徑,與總影響範圍(= 3 倍)。
fn box_radius(radius: f64) -> usize {
    ((radius / 3.0).round() as usize).max(if radius > 0.0 { 1 } else { 0 })
}

impl Procedure for GaussianBlur {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn required_input_region(&self, output: Rect, args: &Args) -> Rect {
        // 三次方框模糊,每次向外看 br 像素 → 總共 3·br。少給一點就會在分塊交界出現接縫。
        output.inflate(3 * box_radius(float_arg(args, "radius", 5.0)) as u32)
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
        let radius = float_arg(args, "radius", 5.0);
        let br = box_radius(radius);
        if br == 0 {
            return Ok(vec![]);
        }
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
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(jobs.len().max(1));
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
                                let blurred = blur_premultiplied(input, br);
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
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for row in y..y + h {
        let s = ((row * src.size.w + x) * 4) as usize;
        data.extend_from_slice(&src.data[s..s + (w * 4) as usize]);
    }
    PixelBuffer { size: gimp_engine::Size { w, h }, format: src.format, data }
}

/// RGBA8(非預乘)→ 預乘的線性光 f32 → 三次方框模糊 → 非預乘 RGBA8。邊緣夾住。
///
/// 色彩空間依 GEGL `operations/common/gblur-1d.c` 的 `prepare`(`RaGaBaA float`,不看文件的 `BlendSpace`)。
/// 模糊核心本身未對齊:GEGL 是高斯(FIR / IIR,參數為 std-dev),這裡是三次方框近似。
fn blur_premultiplied(src: &PixelBuffer, br: usize) -> PixelBuffer {
    let (w, h) = (src.size.w as usize, src.size.h as usize);
    let mut f: Vec<f32> = Vec::with_capacity(w * h * 4);
    let (dec, enc) = (linear::decode_table(), linear::encode_table());
    for p in src.data.chunks_exact(4) {
        let a = p[3] as f32 / 255.0;
        f.extend_from_slice(&[dec[p[0] as usize] * a, dec[p[1] as usize] * a, dec[p[2] as usize] * a, p[3] as f32]);
    }
    let mut tmp = vec![0f32; f.len()];
    for _ in 0..3 {
        box_pass(&f, &mut tmp, w, h, br, true);
        box_pass(&tmp, &mut f, w, h, br, false);
    }
    let mut data = Vec::with_capacity(w * h * 4);
    for p in f.chunks_exact(4) {
        let a = p[3] / 255.0;
        let inv = if a > 1e-6 { 1.0 / a } else { 0.0 };
        for c in 0..3 {
            data.push(enc[linear::index(p[c] * inv)]);
        }
        data.push((p[3] + 0.5).clamp(0.0, 255.0) as u8);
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

impl Invert {
    fn new() -> Self {
        Self { info: info("gimp:invert", "Invert", vec![], true) }
    }
}

impl Procedure for Invert {
    fn info(&self) -> &ProcedureInfo {
        &self.info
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
                for p in data.chunks_exact_mut(4) {
                    if p[3] != 0 {
                        p[0] = 255 - p[0];
                        p[1] = 255 - p[1];
                        p[2] = 255 - p[2];
                    }
                }
                cx.image.write_tile(layer, &PixelTile { data: Arc::from(data), ..t })?;
            }
        }
        let _ = STORE_TILE;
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
        let out = blur_premultiplied(&src, 2);
        let (left, right) = (out.data[49 * 4], out.data[50 * 4]);
        let dec = linear::decode_table();
        assert!((dec[left as usize] + dec[right as usize] - 1.0).abs() < 0.02, "light is conserved: {left} {right}");
        assert!(left > 128, "averaging encoded values would stay below the middle: {left}");
    }
}
