//! JPEG 2000 匯入(行為依 `plug-ins/common/file-jp2.c`,用 `hayro-jpeg2000`;GIMP 也只匯入)。
//!
//! 與 GIMP 的差異:一律轉成 8-bit;CMYK 與未知色彩空間不支援;色彩空間詢問對話框未做。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Result, Size};
use hayro_jpeg2000::{ColorSpace, DecodeSettings, DecoderContext, Image};

use crate::raster_formats::{err, read_all, single_layer};

pub(crate) struct Jp2Format;

const MAX_PIXELS: u64 = 1 << 27;

fn decode(bytes: &[u8]) -> Result<LoadedImage> {
    let image = Image::new(bytes, &DecodeSettings::default()).map_err(|e| err(format!("cannot read the JPEG 2000 file: {e:?}")))?;
    let (w, h, alpha) = (image.width(), image.height(), image.has_alpha());
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(err("the JPEG 2000 image is too large"));
    }
    let (color, icc) = match image.color_space() {
        ColorSpace::Gray => (1, None),
        ColorSpace::RGB => (3, None),
        ColorSpace::Icc { profile, num_channels: n @ (1 | 3) } => (usize::from(*n), Some(profile.clone())),
        _ => return Err(err("this JPEG 2000 color space is not supported")),
    };
    let mut context = DecoderContext::default();
    let data = image.decode(&mut context).map_err(|e| err(format!("cannot decode the JPEG 2000 file: {e:?}")))?.data_u8().map_err(|_| err("decoding was cancelled"))?;
    let n = color + usize::from(alpha);
    if data.len() != w as usize * h as usize * n {
        return Err(err("subsampled JPEG 2000 components are not supported"));
    }
    let rgba = data.chunks_exact(n).flat_map(|p| {
        let a = if alpha { p[color] } else { 255 };
        if color == 1 { [p[0], p[0], p[0], a] } else { [p[0], p[1], p[2], a] }
    }).collect();
    let mut out = single_layer(Size { w, h }, rgba, alpha, icc, None);
    if color == 1 {
        out.format = gimp_engine::PixelFormat::GRAY_A8;
    }
    Ok(out)
}

impl FileFormat for Jp2Format {
    fn name(&self) -> &str {
        "jp2"
    }

    fn extensions(&self) -> &[&str] {
        &["jp2", "j2k", "j2c", "jpx", "jpc"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"\0\0\0\x0cjP  \r\n") || header.starts_with(&[0xff, 0x4f, 0xff, 0x51])
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }

    fn can_write(&self) -> bool {
        false
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        decode(&read_all(source)?)
    }

    fn save(&self, _input: &SaveInput<'_>, _sink: &mut dyn Write, _options: &Args) -> Result<()> {
        Err(err("JPEG 2000 files cannot be written"))
    }
}
