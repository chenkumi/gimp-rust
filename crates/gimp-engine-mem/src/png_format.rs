//! PNG:實作 `FileFormat` trait。載入成 `LoadedImage`(單一 Raster 圖層),
//! 儲存時把合成結果寫成 RGBA8 PNG。

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{
    Args, ExtraBlock, LoadedContent, LoadedImage, LoadedLayer, PixelBuffer, SaveInput,
};
use gimp_engine::{
    BlendMode, BlendSpace, ColorSpace, EngineError, FileFormat, FormatCapabilities, PixelFormat, Point, Result, Size,
};

pub struct PngFormat;

fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::UnsupportedFormat(e.to_string())
}

impl FileFormat for PngFormat {
    fn name(&self) -> &str {
        "png"
    }

    fn extensions(&self) -> &[&str] {
        &["png"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(&[0x89, b'P', b'N', b'G'])
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities { color_profiles: true, high_precision: true, metadata: true, ..Default::default() }
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        let mut decoder = png::Decoder::new(source);
        // 16 位元的 PNG 保持 16 位元(得到 16 位元文件);其餘展開成 8 位元。
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info().map_err(err)?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(err)?;
        buf.truncate(info.buffer_size());
        let icc_profile = reader.info().icc_profile.as_ref().map(|p| p.to_vec());
        let deep = info.bit_depth == png::BitDepth::Sixteen;
        // 16 位元:取樣是大端的 `u16`,讀成小端 RGBA16;灰階補成 R = G = B,沒有 alpha 的補滿。
        let rgba: Vec<u8> = if deep {
            let s: Vec<u16> = buf.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
            let px: Vec<u16> = match info.color_type {
                png::ColorType::Rgba => s,
                png::ColorType::Rgb => s.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 65535]).collect(),
                png::ColorType::Grayscale => s.iter().flat_map(|&g| [g, g, g, 65535]).collect(),
                png::ColorType::GrayscaleAlpha => s.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
                png::ColorType::Indexed => return Err(err("indexed PNG was not expanded")),
            };
            px.into_iter().flat_map(u16::to_le_bytes).collect()
        } else {
            match info.color_type {
            png::ColorType::Rgba => buf,
            png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
            png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
            png::ColorType::Indexed => return Err(err("indexed PNG was not expanded")),
            }
        };
        let format = if deep { PixelFormat::RGBA16 } else { PixelFormat::RGBA8 };
        let size = Size { w: info.width, h: info.height };
        Ok(LoadedImage {
            colormap: None,
            size,
            format,
            color_space: ColorSpace::SRGB,
            icc_profile,
            simulation: Default::default(),
            blend_space: BlendSpace::Linear,
            layers: vec![LoadedLayer {
                name: "Background".into(),
                visible: true,
                locked: false,
                flags: Default::default(),
                opacity: 1.0,
                blend: BlendMode::Normal,
                offset: Point { x: 0, y: 0 },
                has_alpha: true,
                mask: None,
                mask_show: false,
                mask_edit: false,
                mask_apply: true,
                effects: vec![],
                active: false,
                text: None,
                link: None,
                content: LoadedContent::Raster(PixelBuffer { size, format, data: rgba }),
            }],
            selection: None,
            channels: vec![],
            paths: vec![],
            active_path: None,
            sample_points: vec![],
            metadata: BTreeMap::new(),
            extra: Vec::<ExtraBlock>::new(),
            resolution: None,
            unit: None,
            guides: vec![],
            comment: String::new(),
            grid: None,
        })
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, _options: &Args) -> Result<()> {
        let mut pixels = (input.read_layer)(None)?;
        // 浮點文件(線性、非預乘 f32)匯出成 sRGB 編碼的 16 位元;超出 0..1 的值截斷。
        if pixels.format.is_float() {
            let f = |p: &[u8], c: usize| f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]);
            pixels.data = pixels
                .data
                .chunks_exact(16)
                .flat_map(|p| {
                    let e = |v: f32| ((v * 65535.0 + 0.5) as u16).to_le_bytes();
                    let (r, g, b, a) = (crate::fcomp::encode(f(p, 0)), crate::fcomp::encode(f(p, 1)), crate::fcomp::encode(f(p, 2)), f(p, 3).clamp(0.0, 1.0));
                    [e(r), e(g), e(b), e(a)].concat()
                })
                .collect();
            pixels.format = PixelFormat::RGBA16;
        }
        let mut head = png::Info::with_size(pixels.size.w, pixels.size.h);
        head.icc_profile = input.info.icc_profile.as_ref().map(|p| std::borrow::Cow::Owned(p.to_vec()));
        let mut enc = png::Encoder::with_info(sink, head).map_err(err)?;
        let gray = input.info.format.is_gray();
        let deep = pixels.format == PixelFormat::RGBA16;
        let bytes = if deep { 8 } else { 4 };
        enc.set_color(if gray { png::ColorType::GrayscaleAlpha } else { png::ColorType::Rgba });
        enc.set_depth(if deep { png::BitDepth::Sixteen } else { png::BitDepth::Eight });
        let mut w = enc.write_header().map_err(err)?;
        // 灰階文件(像素 R = G = B)輸出成灰階加 alpha 的 PNG;16 位元的取樣在 PNG 裡是大端。
        let out: Vec<u8> = match (gray, deep) {
            (false, false) => pixels.data,
            (true, false) => pixels.data.chunks_exact(bytes).flat_map(|p| [p[0], p[3]]).collect(),
            (false, true) => pixels.data.chunks_exact(2).flat_map(|b| [b[1], b[0]]).collect(),
            (true, true) => pixels.data.chunks_exact(bytes).flat_map(|p| [p[1], p[0], p[7], p[6]]).collect(),
        };
        w.write_image_data(&out).map_err(err)?;
        w.finish().map_err(err)?;
        Ok(())
    }
}
