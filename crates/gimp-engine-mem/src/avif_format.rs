//! AVIF 匯入匯出(行為依 `plug-ins/common/file-heif.c`;剖析用 `avif-parse`、解碼用 `re_rav1d`、編碼用 `ravif`)。
//!
//! 匯出是 8-bit、`quality` 預設 50(同 GIMP,但 0–100 的刻度是 rav1e 的,數值不可直接對照);
//! `lossless`、位元深度、色度取樣、編碼速度、Exif / XMP 與灰階編碼未做。匯入一律轉成 8-bit、最近點放大色度,
//! 不讀 ICC 描述檔與旋轉 / 裁切屬性;動畫只讀主影像。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Result, Size};
use re_rav1d::dav1d::{pixel::MatrixCoefficients, pixel::YUVRange, Decoder, Error, Picture, PixelLayout, PlanarImageComponent, Settings};

use crate::raster_formats::{err, flattened_rgba8, number, read_all, single_layer};

pub(crate) struct AvifFormat;

const MAX_PIXELS: u64 = 1 << 27;

fn picture(data: Vec<u8>) -> Result<Picture> {
    let fail = |e: Error| err(format!("cannot decode the AV1 data: {e:?}"));
    let mut settings = Settings::new();
    settings.set_n_threads(1);
    settings.set_max_frame_delay(1);
    let mut decoder = Decoder::with_settings(&settings).map_err(fail)?;
    match decoder.send_data(data, None, None, None) {
        Ok(()) | Err(Error::Again) => {}
        Err(e) => return Err(fail(e)),
    }
    for _ in 0..100 {
        match decoder.get_picture() {
            Ok(p) => return Ok(p),
            Err(Error::Again) => match decoder.send_pending_data() {
                Ok(()) | Err(Error::Again) => {}
                Err(e) => return Err(fail(e)),
            },
            Err(e) => return Err(fail(e)),
        }
    }
    Err(err("the AV1 data has no picture"))
}

/// 一個平面讀成 0..=最大值的取樣。
struct Plane {
    data: Vec<u16>,
    width: usize,
}

fn plane(p: &Picture, component: PlanarImageComponent, width: usize, height: usize) -> Plane {
    let stride = p.stride(component) as usize;
    let raw = p.plane(component);
    let raw: &[u8] = raw.as_ref();
    let wide = p.bit_depth() > 8;
    let data = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| if wide { u16::from_le_bytes([raw[y * stride + x * 2], raw[y * stride + x * 2 + 1]]) } else { u16::from(raw[y * stride + x]) })
        .collect();
    Plane { data, width }
}

fn convert(p: &Picture, alpha: Option<&Picture>) -> Result<(Size, Vec<u8>)> {
    let (w, h) = (p.width() as usize, p.height() as usize);
    if w as u64 * h as u64 > MAX_PIXELS {
        return Err(err("the AVIF image is too large"));
    }
    let bits = p.bits_per_component().map_or(8, |b| b.0 as u32);
    let max = f32::from((1u16 << bits) - 1);
    let shift = (1u32 << (bits - 8)) as f32;
    let full = matches!(p.color_range(), YUVRange::Full);
    // 有限範圍:亮度 16..235、色度 16..240。
    let luma = |v: u16| if full { f32::from(v) / max } else { (f32::from(v) / shift - 16.0) / 219.0 };
    let chroma = |v: u16| if full { (f32::from(v) - (max + 1.0) / 2.0) / max } else { (f32::from(v) / shift - 128.0) / 224.0 };
    let (sx, sy) = match p.pixel_layout() {
        PixelLayout::I420 => (2, 2),
        PixelLayout::I422 => (2, 1),
        _ => (1, 1),
    };
    let y = plane(p, PlanarImageComponent::Y, w, h);
    let uv = (!matches!(p.pixel_layout(), PixelLayout::I400)).then(|| {
        let (cw, ch) = (w.div_ceil(sx), h.div_ceil(sy));
        (plane(p, PlanarImageComponent::U, cw, ch), plane(p, PlanarImageComponent::V, cw, ch))
    });
    let matrix = p.matrix_coefficients();
    let (kr, kb) = match matrix {
        MatrixCoefficients::BT709 => (0.2126, 0.0722),
        MatrixCoefficients::BT2020NonConstantLuminance | MatrixCoefficients::BT2020ConstantLuminance => (0.2627, 0.0593),
        _ => (0.299, 0.114),
    };
    let alpha = match alpha {
        Some(a) if (a.width() as usize, a.height() as usize) == (w, h) => {
            let bits = a.bits_per_component().map_or(8, |b| b.0 as u32);
            Some((plane(a, PlanarImageComponent::Y, w, h), f32::from((1u16 << bits) - 1)))
        }
        Some(_) => return Err(err("the AVIF alpha plane has a different size")),
        None => None,
    };
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let mut rgba = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        for col in 0..w {
            let i = row * y.width + col;
            let [r, g, b] = match &uv {
                None => [luma(y.data[i]); 3],
                Some((u, v)) => {
                    let c = row / sy * u.width + col / sx;
                    if matches!(matrix, MatrixCoefficients::Identity) {
                        [luma(v.data[c]), luma(y.data[i]), luma(u.data[c])]
                    } else {
                        let (yy, cb, cr) = (luma(y.data[i]), chroma(u.data[c]), chroma(v.data[c]));
                        let r = yy + 2.0 * (1.0 - kr) * cr;
                        let b = yy + 2.0 * (1.0 - kb) * cb;
                        [r, (yy - kr * r - kb * b) / (1.0 - kr - kb), b]
                    }
                }
            };
            let a = alpha.as_ref().map_or(1.0, |(a, max)| f32::from(a.data[i]) / max);
            rgba.extend([to8(r), to8(g), to8(b), to8(a)]);
        }
    }
    Ok((Size { w: w as u32, h: h as u32 }, rgba))
}

fn decode(bytes: &[u8]) -> Result<LoadedImage> {
    let avif = avif_parse::read_avif(&mut &bytes[..]).map_err(|e| err(format!("cannot read the AVIF file: {e}")))?;
    let color = picture(avif.primary_item.to_vec())?;
    let alpha = avif.alpha_item.as_ref().map(|a| picture(a.to_vec())).transpose()?;
    let (size, mut rgba) = convert(&color, alpha.as_ref())?;
    if avif.premultiplied_alpha {
        for p in rgba.chunks_exact_mut(4) {
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                if a > 0 {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
    Ok(single_layer(size, rgba, alpha.is_some(), None, None))
}

impl FileFormat for AvifFormat {
    fn name(&self) -> &str {
        "avif"
    }

    fn extensions(&self) -> &[&str] {
        &["avif"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.get(4..12).is_some_and(|b| b == b"ftypavif" || b == b"ftypavis")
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

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let (w, h, rgba) = flattened_rgba8(input)?;
        let quality = number(options, "quality").unwrap_or(50.0).clamp(1.0, 100.0) as f32;
        let encoder = ravif::Encoder::new().with_quality(quality).with_alpha_quality(quality).with_speed(6);
        let (w, h) = (w as usize, h as usize);
        let encoded = if crate::raster_formats::exports_without_alpha(input.info) {
            let pixels: Vec<ravif::RGB8> = rgba.chunks_exact(4).map(|p| ravif::RGB8::new(p[0], p[1], p[2])).collect();
            encoder.encode_rgb(ravif::Img::new(&pixels[..], w, h))
        } else {
            let pixels: Vec<ravif::RGBA8> = rgba.chunks_exact(4).map(|p| ravif::RGBA8::new(p[0], p[1], p[2], p[3])).collect();
            encoder.encode_rgba(ravif::Img::new(&pixels[..], w, h))
        };
        sink.write_all(&encoded.map_err(|e| err(format!("cannot encode AVIF: {e}")))?.avif_file)?;
        Ok(())
    }
}
