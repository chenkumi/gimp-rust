//! JPEG XL 匯入匯出(行為依 `plug-ins/common/file-jpegxl.c`,解碼用 `jxl-oxide`、編碼用 `zune-jpegxl`)。
//!
//! 匯出**只有無損、8-bit**(GIMP 預設是有損 distance 1,另有 speed、16-bit、CMYK、Exif / XMP,都未做)。
//! 匯入一律轉成 8-bit;動畫只讀第一格;CMYK 不支援。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Result, Size};
use jxl_oxide::{JxlImage, PixelFormat as Jxl};
use zune_core::bit_depth::BitDepth;
use zune_core::colorspace::ColorSpace;
use zune_core::options::EncoderOptions;

use crate::raster_formats::{err, flattened_rgba8, read_all, single_layer};

pub(crate) struct JxlFormat;

const MAX_PIXELS: u64 = 1 << 27;

fn decode(bytes: &[u8]) -> Result<LoadedImage> {
    let fail = |e: Box<dyn std::error::Error + Send + Sync>| err(format!("cannot read the JPEG XL file: {e}"));
    let image = JxlImage::builder().read(bytes).map_err(fail)?;
    let (w, h) = (image.width(), image.height());
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(err("the JPEG XL image is too large"));
    }
    let (color, alpha) = match image.pixel_format() {
        Jxl::Gray => (1, false),
        Jxl::Graya => (1, true),
        Jxl::Rgb => (3, false),
        Jxl::Rgba => (3, true),
        _ => return Err(err("CMYK JPEG XL images are not supported")),
    };
    let render = image.render_frame(0).map_err(fail)?;
    let mut stream = render.stream();
    let n = stream.channels() as usize;
    let mut samples = vec![0u8; w as usize * h as usize * n];
    if n != color + usize::from(alpha) || stream.write_to_buffer(&mut samples) != samples.len() {
        return Err(err("unexpected JPEG XL channel layout"));
    }
    let rgba = samples.chunks_exact(n).flat_map(|p| {
        let a = if alpha { p[color] } else { 255 };
        if color == 1 { [p[0], p[0], p[0], a] } else { [p[0], p[1], p[2], a] }
    }).collect();
    // sRGB 不必另附描述檔。
    let icc = image.rendered_icc();
    let srgb = image.rendered_cicp().is_some_and(|c| c[..2] == [1, 13]);
    let mut out = single_layer(Size { w, h }, rgba, alpha, (!srgb && !icc.is_empty() && color == 3).then_some(icc), None);
    if color == 1 {
        out.format = gimp_engine::PixelFormat::GRAY_A8;
    }
    Ok(out)
}

impl FileFormat for JxlFormat {
    fn name(&self) -> &str {
        "jxl"
    }

    fn extensions(&self) -> &[&str] {
        &["jxl"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(&[0xff, 0x0a]) || header.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        decode(&read_all(source)?)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, _options: &Args) -> Result<()> {
        let (w, h, rgba) = flattened_rgba8(input)?;
        let gray = input.info.format.is_gray();
        let alpha = !crate::raster_formats::exports_without_alpha(input.info);
        let space = match (gray, alpha) {
            (true, false) => ColorSpace::Luma,
            (true, true) => ColorSpace::LumaA,
            (false, false) => ColorSpace::RGB,
            (false, true) => ColorSpace::RGBA,
        };
        let data: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| {
            let color = if gray { &p[..1] } else { &p[..3] };
            color.iter().copied().chain(alpha.then_some(p[3]))
        }).collect();
        let options = EncoderOptions::new(w as usize, h as usize, space, BitDepth::Eight);
        let mut out = Vec::new();
        zune_jpegxl::JxlSimpleEncoder::new(&data, options).encode(&mut out).map_err(|e| err(format!("cannot encode JPEG XL: {e:?}")))?;
        sink.write_all(&out)?;
        Ok(())
    }
}
