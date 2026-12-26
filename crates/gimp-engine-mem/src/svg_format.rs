//! SVG 匯入:點陣化成一個圖層(行為依 `plug-ins/common/file-svg.c`,用 resvg 代替 librsvg)。
//!
//! 預設解析度 300 ppi(只影響實體單位的尺寸)。GIMP 的「匯入路徑」選項(預設不匯入)未做,路徑另用
//! Import Paths;外部圖片參照一律忽略;SVG 匯出未做。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Resolution, Result, Size};
use resvg::{tiny_skia, usvg};

use crate::raster_formats::{err, number, read_all, single_layer};

pub(crate) struct SvgFormat;

/// `GIMP_VECTOR_LOAD_DEFAULT_PIXEL_DENSITY`。
const DENSITY: f64 = 300.0;
const MAX_PIXELS: u64 = 1 << 27;

fn parse(data: &[u8], density: f64) -> Result<usvg::Tree> {
    let options = usvg::Options { dpi: density as f32, ..Default::default() };
    // 系統字型在遇到文字時才載入。
    let fonts = usvg::FontdbResolver::system();
    let resolvers = usvg::Resolvers { font: &fonts, ..Default::default() };
    usvg::Tree::from_data_nested(data, &options, &resolvers).map_err(err)
}

/// 檔案本身的像素大小(給匯入對話框)。
pub(crate) fn native_size(data: &[u8]) -> Option<(u32, u32)> {
    let size = parse(data, DENSITY).ok()?.size();
    Some((size.width().round().max(1.0) as u32, size.height().round().max(1.0) as u32))
}

fn rasterize(data: &[u8], options: &Args) -> Result<LoadedImage> {
    let density = number(options, "pixel-density").unwrap_or(DENSITY).clamp(5e-3, 1_048_576.0);
    let tree = parse(data, density)?;
    let native = tree.size();
    let (nw, nh) = (f64::from(native.width()), f64::from(native.height()));
    // `width` / `height`:0 是依原比例推算;都是 0 用原大小。
    let asked = |name: &str| number(options, name).filter(|&v| v >= 1.0);
    let (w, h) = match (asked("width"), asked("height")) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, nh * w / nw),
        (None, Some(h)) => (nw * h / nh, h),
        (None, None) => (nw, nh),
    };
    let (w, h) = (w.round().clamp(1.0, 524_288.0) as u32, h.round().clamp(1.0, 524_288.0) as u32);
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(err("the SVG image is too large"));
    }
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or_else(|| err("cannot allocate the SVG image"))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale((f64::from(w) / nw) as f32, (f64::from(h) / nh) as f32), &mut pixmap.as_mut());
    let rgba: Vec<u8> = pixmap.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect();
    Ok(single_layer(Size { w, h }, rgba, true, None, Some(Resolution { x: density, y: density })))
}

impl FileFormat for SvgFormat {
    fn name(&self) -> &str {
        "svg"
    }

    fn extensions(&self) -> &[&str] {
        &["svg", "svgz"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"<svg") || (header.starts_with(b"<?xml") && header.windows(4).any(|w| w == b"<svg"))
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }

    fn can_write(&self) -> bool {
        false
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        rasterize(&read_all(source)?, &Args::default())
    }

    fn load_with(&self, source: &mut dyn Read, _path_hint: Option<&Path>, options: &Args) -> Result<LoadedImage> {
        rasterize(&read_all(source)?, options)
    }

    fn save(&self, _input: &SaveInput<'_>, _sink: &mut dyn Write, _options: &Args) -> Result<()> {
        Err(err("SVG files cannot be written"))
    }
}
