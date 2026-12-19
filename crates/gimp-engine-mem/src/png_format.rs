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
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(err)?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(err)?;
        buf.truncate(info.buffer_size());
        let rgba: Vec<u8> = match info.color_type {
            png::ColorType::Rgba => buf,
            png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
            png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
            png::ColorType::Indexed => return Err(err("indexed PNG was not expanded")),
        };
        let size = Size { w: info.width, h: info.height };
        Ok(LoadedImage {
            size,
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            icc_profile: None,
            blend_space: BlendSpace::Linear,
            layers: vec![LoadedLayer {
                name: "Background".into(),
                visible: true,
                locked: false,
                opacity: 1.0,
                blend: BlendMode::Normal,
                offset: Point { x: 0, y: 0 },
                mask: None,
                effects: vec![],
                active: false,
                content: LoadedContent::Raster(PixelBuffer { size, format: PixelFormat::RGBA8, data: rgba }),
            }],
            selection: None,
            channels: vec![],
            metadata: BTreeMap::new(),
            extra: Vec::<ExtraBlock>::new(),
            resolution: None,
            unit: None,
            guides: vec![],
            grid: None,
        })
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, _options: &Args) -> Result<()> {
        let pixels = (input.read_layer)(None)?;
        let mut enc = png::Encoder::new(sink, pixels.size.w, pixels.size.h);
        let gray = input.info.format.is_gray();
        enc.set_color(if gray { png::ColorType::GrayscaleAlpha } else { png::ColorType::Rgba });
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(err)?;
        if gray {
            // 灰階文件(像素 R = G = B)輸出成灰階加 alpha 的 PNG。
            let ga: Vec<u8> = pixels.data.chunks_exact(4).flat_map(|p| [p[0], p[3]]).collect();
            w.write_image_data(&ga).map_err(err)?;
        } else {
            w.write_image_data(&pixels.data).map_err(err)?;
        }
        w.finish().map_err(err)?;
        Ok(())
    }
}
