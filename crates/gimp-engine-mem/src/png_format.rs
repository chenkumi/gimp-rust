//! PNG:實作 `FileFormat` trait。載入成 `LoadedImage`(單一 Raster 圖層),
//! 儲存時寫合成結果:灰階、索引色寫成對應的色彩型態,沒有 alpha 的單一圖層不寫 alpha。
//! 解析度(pHYs)與影像註解(`Comment` 文字區塊)讀寫照 `plug-ins/common/file-png.c`(GPL-3.0-or-later);
//! 不寫 bKGD、oFFs、tIME,沒有交錯與壓縮等級選項。

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{
    Args, ExtraBlock, LoadedContent, LoadedImage, LoadedLayer, PixelBuffer, SaveInput,
};
use gimp_engine::{
    BlendMode, BlendSpace, ColorSpace, EngineError, FileFormat, FormatCapabilities, PixelFormat, Point, Resolution, Result, Size,
    Unit,
};

pub struct PngFormat;

/// 索引色 PNG 的像素、色表與透明索引。色表已滿 256 色又需要透明,或有色表裡沒有的顏色時回傳 `None`。
fn indices(rgba: &[u8], map: &[[u8; 3]]) -> Option<(Vec<u8>, Vec<u8>, Option<usize>)> {
    let clear = map.len();
    let index: std::collections::HashMap<[u8; 3], u8> = map.iter().enumerate().rev().map(|(i, c)| (*c, i as u8)).collect();
    let mut transparent = None;
    let mut data = Vec::with_capacity(rgba.len() / 4);
    for p in rgba.chunks_exact(4) {
        if p[3] < 128 {
            if clear > 255 {
                return None;
            }
            transparent = Some(clear);
            data.push(clear as u8);
        } else {
            data.push(*index.get(&[p[0], p[1], p[2]])?);
        }
    }
    let mut palette: Vec<u8> = map.concat();
    if transparent.is_some() {
        palette.extend([0; 3]);
    }
    Some((data, palette, transparent))
}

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

    fn load(&self, source: &mut dyn Read, path_hint: Option<&Path>) -> Result<LoadedImage> {
        self.load_with(source, path_hint, &Args::default())
    }

    /// 選項 `apply-offset`(布林,預設 false):把 `oFFs` 的偏移套到圖層。
    fn load_with(&self, source: &mut dyn Read, _path_hint: Option<&Path>, options: &Args) -> Result<LoadedImage> {
        let mut bytes = Vec::new();
        source.read_to_end(&mut bytes)?;
        let mut decoder = png::Decoder::new(&bytes[..]);
        // 16 位元的 PNG 保持 16 位元(得到 16 位元文件);其餘展開成 8 位元。
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info().map_err(err)?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(err)?;
        buf.truncate(info.buffer_size());
        // 影像資料之後也可能有文字區塊;讀不到(檔尾損壞)不影響影像。
        let _ = reader.finish();
        let head = reader.info();
        let latin1 = head.uncompressed_latin1_text.iter().find(|t| t.keyword == "Comment").map(|t| t.text.clone());
        let comment = latin1
            .or_else(|| head.utf8_text.iter().find(|t| t.keyword == "Comment").and_then(|t| t.get_text().ok()))
            .unwrap_or_default();
        // pHYs 單位是公尺:換成 DPI,單位設成公厘(GIMP)。沒有單位的只有長寬比,忽略(未對齊)。
        let resolution = head
            .pixel_dims
            .filter(|d| d.unit == png::Unit::Meter && d.xppu > 0 && d.yppu > 0)
            .map(|d| Resolution { x: d.xppu as f64 * 0.0254, y: d.yppu as f64 * 0.0254 });
        let has_alpha = matches!(info.color_type, png::ColorType::Rgba | png::ColorType::GrayscaleAlpha);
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
                extra: Vec::new(),
                name: "Background".into(),
                visible: true,
                locked: false,
                flags: Default::default(),
                opacity: 1.0,
                blend: BlendMode::Normal,
                offset: match options.get("apply-offset") {
                    Some(gimp_engine::Value::Bool(true)) => crate::import::png_offset(&bytes).map_or(Point { x: 0, y: 0 }, |(x, y)| Point { x, y }),
                    _ => Point { x: 0, y: 0 },
                },
                has_alpha,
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
            extra: crate::metadata::from_png(&bytes),
            resolution,
            unit: resolution.map(|_| Unit::Millimeter),
            guides: vec![],
            comment,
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
        let r = input.info.resolution;
        let per_meter = |dpi: f64| (dpi / 0.0254).round() as u32;
        head.pixel_dims = Some(png::PixelDimensions { xppu: per_meter(r.x), yppu: per_meter(r.y), unit: png::Unit::Meter });
        let mut enc = png::Encoder::with_info(sink, head).map_err(err)?;
        let comment = &input.info.comment;
        if !comment.is_empty() {
            // tEXt 只能放 Latin-1,其他用 iTXt(兩種 GIMP 都讀)。
            if comment.chars().all(|c| u32::from(c) < 256) {
                enc.add_text_chunk("Comment".into(), comment.clone()).map_err(err)?;
            } else {
                enc.add_itxt_chunk("Comment".into(), comment.clone()).map_err(err)?;
            }
        }
        let gray = input.info.format.is_gray();
        let deep = pixels.format == PixelFormat::RGBA16;
        let bytes = if deep { 8 } else { 4 };
        // 不可能有透明像素時不寫 alpha 色版。
        let alpha = !crate::raster_formats::exports_without_alpha(input.info);
        // 索引色:每個像素找回色表的索引;透明像素另用一個索引(tRNS)。色表放不下或有色表外的顏色就寫 RGB(A)。
        let indexed = input.info.colormap.as_ref().filter(|_| !deep).and_then(|map| indices(&pixels.data, map));
        if let Some((data, palette, transparent)) = indexed {
            enc.set_color(png::ColorType::Indexed);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_palette(palette);
            if let Some(t) = transparent {
                let mut trns = vec![255u8; t + 1];
                trns[t] = 0;
                enc.set_trns(trns);
            }
            let mut w = enc.write_header().map_err(err)?;
            write_metadata(&mut w, input.extra)?;
            w.write_image_data(&data).map_err(err)?;
            return w.finish().map_err(err);
        }
        enc.set_color(match (gray, alpha) {
            (false, true) => png::ColorType::Rgba,
            (false, false) => png::ColorType::Rgb,
            (true, true) => png::ColorType::GrayscaleAlpha,
            (true, false) => png::ColorType::Grayscale,
        });
        enc.set_depth(if deep { png::BitDepth::Sixteen } else { png::BitDepth::Eight });
        let mut w = enc.write_header().map_err(err)?;
        write_metadata(&mut w, input.extra)?;
        // 灰階文件(像素 R = G = B)只取一個色版;16 位元的取樣在 PNG 裡是大端。
        let channels: &[usize] = match (gray, alpha) {
            (false, true) => &[0, 1, 2, 3],
            (false, false) => &[0, 1, 2],
            (true, true) => &[0, 3],
            (true, false) => &[0],
        };
        let out: Vec<u8> = pixels
            .data
            .chunks_exact(bytes)
            .flat_map(|p| channels.iter().flat_map(move |&c| if deep { vec![p[c * 2 + 1], p[c * 2]] } else { vec![p[c]] }))
            .collect();
        w.write_image_data(&out).map_err(err)?;
        w.finish().map_err(err)?;
        Ok(())
    }
}

fn write_metadata<W: std::io::Write>(w: &mut png::Writer<W>, extra: &[ExtraBlock]) -> Result<()> {
    for (name, data) in crate::metadata::png_chunks(extra) {
        w.write_chunk(png::chunk::ChunkType(name), &data).map_err(err)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::indices;

    #[test]
    fn indexed_pixels_take_an_extra_transparent_entry() {
        let map = [[255, 0, 0], [0, 0, 255]];
        let (data, palette, transparent) = indices(&[0, 0, 255, 255, 9, 9, 9, 0, 255, 0, 0, 255], &map).unwrap();
        assert_eq!((data, palette.len(), transparent), (vec![1, 2, 0], 9, Some(2)));
        assert!(indices(&[1, 2, 3, 255], &map).is_none());
    }
}
