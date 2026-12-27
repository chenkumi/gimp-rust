//! JPEG 與 WebP:實作 `FileFormat`。載入成單一 Raster 圖層,匯出把合成結果寫成 8 位元影像。
//!
//! 匯出預設值照 GIMP(GPL-3.0-or-later):`plug-ins/file-jpeg/jpeg.c`(quality 0.9、optimize、progressive、
//! sub-sampling 4:4:4、baseline 量化表)、`plug-ins/file-webp/file-webp.c`(有損、quality 90)。
//! JPEG 沒有透明:透明處壓到背景色(匯出選項 `background-r/g/b`,沒給就是白色),在線性光下混合
//! (同影像平面化的 Normal 模式)。ICC 描述檔兩個方向都保留;JPEG 的 JFIF 解析度兩個方向都保留。
//!
//! 未對齊:
//! - 匯出沒有 smoothing、restart、DCT 方法、算術編碼與 CMYK 選項;
//! - 解碼與編碼用 `zune-jpeg`、`jpeg-encoder`、libwebp,不是 libjpeg,同樣的品質值位元組不會相同;
//! - 灰階 JPEG 和 PNG 一樣開成 RGB 文件;CMYK JPEG 由解碼器直接轉 RGB(不經描述檔);
//! - EXIF 的方向一律套用(GIMP 會先詢問);縮圖不保留(EXIF、XMP、IPTC 見 `metadata.rs`);
//! - WebP 動畫只讀第一格,解析度不讀寫。

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, ExtraBlock, LoadedContent, LoadedImage, LoadedLayer, PixelBuffer, SaveInput};
use gimp_engine::{BlendMode, BlendSpace, ColorSpace, EngineError, FileFormat, FormatCapabilities, PixelFormat, Point, Precision, Resolution, Result, Size, Value};

pub struct JpegFormat;
pub struct WebpFormat;

pub(crate) fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::UnsupportedFormat(e.to_string())
}

pub(crate) fn read_all(source: &mut dyn Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    source.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(crate) fn number(options: &Args, name: &str) -> Option<f64> {
    options.iter().find(|(k, _)| k.as_str() == name).and_then(|(_, v)| match v {
        Value::Float(f) => Some(*f),
        Value::Int(i) => Some(*i as f64),
        _ => None,
    })
}

/// JPEG 檔的 EXIF 方向(只讀檔頭)。
pub(crate) fn jpeg_orientation(bytes: &[u8]) -> u16 {
    use zune_jpeg::zune_core::bytestream::ZCursor;
    let mut decoder = zune_jpeg::JpegDecoder::new(ZCursor::new(bytes));
    if decoder.decode_headers().is_err() {
        return 1;
    }
    decoder.exif().map_or(1, |e| orientation(e))
}

/// EXIF(TIFF 結構)的方向值 1–8;讀不到就是 1。
fn orientation(exif: &[u8]) -> u16 {
    let t = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
    let le = match t.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return 1,
    };
    let u16_at = |i: usize| t.get(i..i + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let u32_at = |i: usize| t.get(i..i + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    let Some(ifd) = u32_at(4).map(|v| v as usize) else { return 1 };
    let count = u16_at(ifd).unwrap_or(0) as usize;
    (0..count).map(|n| ifd + 2 + n * 12).find(|&e| u16_at(e) == Some(0x0112)).and_then(|e| u16_at(e + 8)).filter(|v| (1..=8).contains(v)).unwrap_or(1)
}

/// 依 EXIF / TIFF 方向把 RGBA(8 或 16 位元)轉正;回傳新的寬高與像素。
pub(crate) fn orient(w: u32, h: u32, data: Vec<u8>, o: u16) -> (u32, u32, Vec<u8>) {
    if o == 1 {
        return (w, h, data);
    }
    let (nw, nh) = if o >= 5 { (h, w) } else { (w, h) };
    let unit = data.len() / (w as usize * h as usize).max(1);
    let mut out = Vec::with_capacity(data.len());
    for y in 0..nh {
        for x in 0..nw {
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let i = (sy as usize * w as usize + sx as usize) * unit;
            out.extend_from_slice(&data[i..i + unit]);
        }
    }
    (nw, nh, out)
}

/// 匯出可以省掉 alpha 色版:只有一個沒有 alpha 的圖層,而且它把整張畫布蓋成不透明。
/// 沒蓋滿、隱藏、半透明或套用遮罩時,合併結果會有透明像素。
pub(crate) fn exports_without_alpha(info: &gimp_engine::DocumentInfo) -> bool {
    matches!(&info.layers[..], [l] if !l.has_alpha && l.visible && l.opacity >= 1.0 && !(l.has_mask && l.mask_apply)
        && l.offset.x <= 0 && l.offset.y <= 0
        && i64::from(l.offset.x) + i64::from(l.size.w) >= i64::from(info.size.w)
        && i64::from(l.offset.y) + i64::from(l.size.h) >= i64::from(info.size.h))
}

pub(crate) fn single_layer(size: Size, data: Vec<u8>, has_alpha: bool, icc_profile: Option<Vec<u8>>, resolution: Option<Resolution>) -> LoadedImage {
    let format = PixelFormat::RGBA8;
    LoadedImage {
        colormap: None,
        size,
        format,
        color_space: ColorSpace::SRGB,
        icc_profile: icc_profile.map(Into::into),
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
            offset: Point { x: 0, y: 0 },
            has_alpha,
            mask: None,
            mask_show: false,
            mask_edit: false,
            mask_apply: true,
            effects: vec![],
            active: false,
            text: None,
            link: None,
            content: LoadedContent::Raster(PixelBuffer { size, format, data }),
        }],
        selection: None,
        channels: vec![],
        paths: vec![],
        active_path: None,
        sample_points: vec![],
        metadata: BTreeMap::new(),
        extra: Vec::<ExtraBlock>::new(),
        resolution,
        unit: None,
        guides: vec![],
        comment: String::new(),
        grid: None,
    }
}

/// 合成結果換成 8 位元非預乘 RGBA(浮點文件是線性值,先編成 sRGB)。
pub(crate) fn flattened_rgba8(input: &SaveInput<'_>) -> Result<(u32, u32, Vec<u8>)> {
    to_rgba8((input.read_layer)(None)?)
}

pub(crate) fn to_rgba8(p: PixelBuffer) -> Result<(u32, u32, Vec<u8>)> {
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let data = match p.format.precision {
        Precision::U8 => p.data,
        Precision::U16 => p.data.chunks_exact(2).map(|b| ((u16::from_le_bytes([b[0], b[1]]) as u32 * 255 + 32767) / 65535) as u8).collect(),
        Precision::F16 | Precision::F32 | Precision::U32 | Precision::F64 => p
            .data
            .chunks_exact(16)
            .flat_map(|px| {
                let f = |c: usize| f32::from_le_bytes([px[c * 4], px[c * 4 + 1], px[c * 4 + 2], px[c * 4 + 3]]);
                [to8(crate::fcomp::encode(f(0))), to8(crate::fcomp::encode(f(1))), to8(crate::fcomp::encode(f(2))), to8(f(3))]
            })
            .collect(),
        _ => return Err(err("this precision cannot be exported")),
    };
    Ok((p.size.w, p.size.h, data))
}

impl FileFormat for JpegFormat {
    fn name(&self) -> &str {
        "jpeg"
    }

    fn extensions(&self) -> &[&str] {
        &["jpg", "jpeg", "jpe"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(&[0xFF, 0xD8, 0xFF])
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities { color_profiles: true, ..Default::default() }
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, path_hint: Option<&Path>) -> Result<LoadedImage> {
        self.load_with(source, path_hint, &Args::default())
    }

    /// 選項 `rotate`(布林,預設 true):照 EXIF 方向轉正;false 保留檔案裡的方向。
    fn load_with(&self, source: &mut dyn Read, _path_hint: Option<&Path>, options: &Args) -> Result<LoadedImage> {
        use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace as Jpeg, options::DecoderOptions};
        let bytes = read_all(source)?;
        let decoding = DecoderOptions::default().set_max_width(65535).set_max_height(65535).jpeg_set_out_colorspace(Jpeg::RGBA);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(&bytes), decoding);
        let rgba = decoder.decode().map_err(err)?;
        let info = decoder.info().ok_or_else(|| err("the JPEG has no header"))?;
        // JFIF:1 = 每英吋,2 = 每公分;0 只是長寬比。
        let per_inch = match info.pixel_density {
            1 => Some(1.0),
            2 => Some(2.54),
            _ => None,
        };
        let resolution = per_inch.filter(|_| info.x_density > 0 && info.y_density > 0).map(|k| Resolution { x: info.x_density as f64 * k, y: info.y_density as f64 * k });
        let turn = match options.get("rotate") {
            Some(Value::Bool(false)) => 1,
            _ => decoder.exif().map_or(1, |e| orientation(e)),
        };
        let (w, h, data) = orient(info.width as u32, info.height as u32, rgba, turn);
        let resolution = resolution.map(|r| if turn >= 5 { Resolution { x: r.y, y: r.x } } else { r });
        let mut image = single_layer(Size { w, h }, data, false, decoder.icc_profile(), resolution);
        image.comment = jpeg_comment(&bytes).unwrap_or_default();
        image.extra = crate::metadata::from_jpeg(&bytes);
        Ok(image)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let (w, h, rgba) = flattened_rgba8(input)?;
        if w > u16::MAX as u32 || h > u16::MAX as u32 {
            return Err(err("JPEG images are limited to 65535 pixels per side"));
        }
        let background = ["background-r", "background-g", "background-b"].map(|n| number(options, n).unwrap_or(1.0).clamp(0.0, 1.0) as f32);
        let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let background = background.map(linear);
        let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
        for p in rgba.chunks_exact(4) {
            if p[3] == 255 {
                rgb.extend_from_slice(&p[..3]);
                continue;
            }
            let a = p[3] as f32 / 255.0;
            for c in 0..3 {
                let v = linear(p[c] as f32 / 255.0) * a + background[c] * (1.0 - a);
                rgb.push((crate::fcomp::encode(v).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            }
        }
        let gray = input.info.format.is_gray();
        if gray {
            rgb = rgb.chunks_exact(3).map(|p| p[0]).collect();
        }
        // `smoothing`(0..1):libjpeg 編碼前的平滑(`jcsample.c` 的 `fullsize_smooth_downsample`,八個鄰點各
        // factor/1024,factor = 100 × smoothing)。libjpeg 在 YCbCr 上做、縮減取樣的色版另有權重;這裡一律用這一組。
        let factor = (number(options, "smoothing").unwrap_or(0.0).clamp(0.0, 1.0) * 100.0) as u32;
        if factor > 0 {
            rgb = smooth(&rgb, w as usize, h as usize, if gray { 1 } else { 3 }, factor);
        }
        let cmyk = !gray && matches!(options.get("cmyk"), Some(Value::Bool(true)));
        let quality = number(options, "quality").unwrap_or(0.9).clamp(0.0, 1.0);
        let mut out = Vec::new();
        let mut encoder = jpeg_encoder::Encoder::new(&mut out, ((quality * 100.0).round() as u8).max(1));
        // 匯出選項 `sub-sampling`、`progressive`、`optimize`,名稱與預設同 `jpeg.c`。
        use jpeg_encoder::SamplingFactor;
        encoder.set_sampling_factor(match options.get("sub-sampling") {
            Some(Value::String(s)) if s == "sub-sampling-2x1" => SamplingFactor::F_2_1,
            Some(Value::String(s)) if s == "sub-sampling-1x2" => SamplingFactor::F_1_2,
            Some(Value::String(s)) if s == "sub-sampling-2x2" => SamplingFactor::F_2_2,
            _ => SamplingFactor::F_1_1,
        });
        encoder.set_progressive(!matches!(options.get("progressive"), Some(Value::Bool(false))));
        encoder.set_optimized_huffman_tables(!matches!(options.get("optimize"), Some(Value::Bool(false))));
        // `use-restart` / `restart`:每幾個 MCU 列放一個重啟標記(libjpeg 的 `restart_in_rows`)。
        if matches!(options.get("use-restart"), Some(Value::Bool(true))) {
            let mcu_width = match options.get("sub-sampling") {
                Some(Value::String(s)) if s == "sub-sampling-2x1" || s == "sub-sampling-2x2" => 16,
                _ => 8,
            };
            let rows = number(options, "restart").unwrap_or(1.0).clamp(1.0, 64.0) as u32;
            encoder.set_restart_interval((rows * w.div_ceil(mcu_width)).min(u32::from(u16::MAX)) as u16);
        }
        let r = input.info.resolution;
        let dpi = |v: f64| v.round().clamp(1.0, u16::MAX as f64) as u16;
        encoder.set_density(jpeg_encoder::PixelDensity { density: (dpi(r.x), dpi(r.y)), unit: jpeg_encoder::PixelDensityUnit::Inches });
        // CMYK 輸出不帶影像的 RGB 描述檔。
        if let Some(icc) = input.info.icc_profile.as_ref().filter(|_| !cmyk) {
            encoder.add_icc_profile(icc).map_err(err)?;
        }
        let mut color = if gray { jpeg_encoder::ColorType::Luma } else { jpeg_encoder::ColorType::Rgb };
        if cmyk {
            // 與 TIFF 相同的簡式轉換(不用 CMYK 描述檔)。
            rgb = rgb.chunks_exact(3).flat_map(|p| crate::colormgmt::srgb_to_ink([0, 1, 2].map(|k| f32::from(p[k]) / 255.0)).map(|ink| (ink * 255.0 + 0.5) as u8)).collect();
            color = jpeg_encoder::ColorType::Cmyk;
        }
        encoder.encode(&rgb, w as u16, h as u16, color).map_err(err)?;
        add_jpeg_comment(&mut out, &input.info.comment);
        crate::metadata::add_to_jpeg(&mut out, input.extra);
        sink.write_all(&out)?;
        Ok(())
    }
}

/// 每個色版與八個鄰點加權平均(邊緣重複)。
fn smooth(px: &[u8], w: usize, h: usize, channels: usize, factor: u32) -> Vec<u8> {
    let (member, neighbour) = (65536 - factor * 512, factor * 64);
    (0..px.len())
        .map(|i| {
            let (pixel, c) = (i / channels, i % channels);
            let (x, y) = (pixel % w, pixel / w);
            let mut sum = 0u32;
            for dy in [-1isize, 0, 1] {
                for dx in [-1isize, 0, 1] {
                    if (dx, dy) != (0, 0) {
                        let (nx, ny) = (x.saturating_add_signed(dx).min(w - 1), y.saturating_add_signed(dy).min(h - 1));
                        sum += u32::from(px[(ny * w + nx) * channels + c]);
                    }
                }
            }
            ((u32::from(px[i]) * member + sum * neighbour + 32768) >> 16) as u8
        })
        .collect()
}

/// COM 區段的註解(`jpeg-load.c` 把它們接起來;多個時用換行相接;這裡只看掃描資料之前的)。不是 UTF-8 時當 Latin-1。
fn jpeg_comment(bytes: &[u8]) -> Option<String> {
    let (mut at, mut found) = (2, Vec::new());
    while let [0xFF, marker, hi, lo] = *bytes.get(at..at + 4)? {
        if marker == 0xDA {
            break;
        }
        let len = usize::from(u16::from_be_bytes([hi, lo]));
        if marker == 0xFE {
            let data = bytes.get(at + 4..(at + 2 + len).max(at + 4))?;
            if !found.is_empty() {
                found.push(b'\n');
            }
            found.extend_from_slice(data.strip_suffix(&[0]).unwrap_or(data));
        }
        at += 2 + len;
    }
    (!found.is_empty()).then(|| String::from_utf8(found).unwrap_or_else(|e| e.into_bytes().into_iter().map(char::from).collect()))
}

/// 在 SOI 與 JFIF(APP0)之後插入 COM 區段;超過區段上限的部分截掉(`jpeg-export.c` 寫 UTF-8 原文)。
fn add_jpeg_comment(jpeg: &mut Vec<u8>, comment: &str) {
    if comment.is_empty() {
        return;
    }
    let mut n = comment.len().min(65533);
    while !comment.is_char_boundary(n) {
        n -= 1;
    }
    let at = match jpeg.get(2..6) {
        Some(&[0xFF, 0xE0, hi, lo]) => 4 + usize::from(u16::from_be_bytes([hi, lo])),
        _ => 2,
    };
    let mut segment = vec![0xFF, 0xFE];
    segment.extend((n as u16 + 2).to_be_bytes());
    segment.extend_from_slice(&comment.as_bytes()[..n]);
    jpeg.splice(at..at, segment);
}

/// 把描述檔與 metadata 放進 WebP 容器(需要 `VP8X` 標頭)。
fn extended_webp(webp: &[u8], icc: Option<&[u8]>, exif: Option<&[u8]>, xmp: Option<&[u8]>, w: u32, h: u32, alpha: bool) -> Vec<u8> {
    let chunk = |out: &mut Vec<u8>, id: &[u8; 4], data: Option<&[u8]>| {
        let Some(data) = data else { return };
        out.extend_from_slice(id);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
    };
    let mut body = b"WEBP".to_vec();
    // 旗標:0x20 = ICC、0x10 = Alpha、0x08 = EXIF、0x04 = XMP;畫布寬高各 24 位元,存「值 − 1」。
    let flag = |present: bool, bit: u8| if present { bit } else { 0 };
    let mut header = vec![flag(icc.is_some(), 0x20) | flag(alpha, 0x10) | flag(exif.is_some(), 0x08) | flag(xmp.is_some(), 0x04), 0, 0, 0];
    header.extend_from_slice(&(w - 1).to_le_bytes()[..3]);
    header.extend_from_slice(&(h - 1).to_le_bytes()[..3]);
    let mut rest = &webp[12..];
    // libwebp 的有損加 Alpha 與動畫輸出本來就是 VP8X:跳過它,旗標以上面的為準(動畫旗標沿用)。
    if rest.starts_with(b"VP8X") {
        header[0] |= rest[8] & 0x02;
        rest = &rest[18..];
    }
    chunk(&mut body, b"VP8X", Some(&header));
    chunk(&mut body, b"ICCP", icc);
    body.extend_from_slice(rest);
    chunk(&mut body, b"EXIF", exif);
    chunk(&mut body, b"XMP ", xmp);
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

impl FileFormat for WebpFormat {
    fn name(&self) -> &str {
        "webp"
    }

    fn extensions(&self) -> &[&str] {
        &["webp"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.len() >= 12 && &header[..4] == b"RIFF" && &header[8..12] == b"WEBP"
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities { color_profiles: true, ..Default::default() }
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        let mut decoder = image_webp::WebPDecoder::new(Cursor::new(read_all(source)?)).map_err(err)?;
        let (w, h) = decoder.dimensions();
        let icc = decoder.icc_profile().map_err(err)?;
        let alpha = decoder.has_alpha();
        if decoder.is_animated() {
            return crate::webp_anim::load_animation(&mut decoder, icc);
        }
        let mut buf = vec![0u8; decoder.output_buffer_size().ok_or_else(|| err("the WebP image is too large"))?];
        decoder.read_image(&mut buf).map_err(err)?;
        let rgba = if alpha { buf } else { buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect() };
        let exif = decoder.exif_metadata().map_err(err)?;
        let xmp = decoder.xmp_metadata().map_err(err)?;
        let resolution = exif.as_deref().and_then(crate::metadata::exif_resolution);
        let mut image = single_layer(Size { w, h }, rgba, alpha, icc, resolution);
        image.extra = crate::metadata::from_webp(exif.as_deref(), xmp.as_deref());
        Ok(image)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let (w, h, rgba) = flattened_rgba8(input)?;
        if w > 16383 || h > 16383 {
            return Err(err("WebP images are limited to 16383 pixels per side"));
        }
        let alpha = rgba.chunks_exact(4).any(|p| p[3] != 255);
        // 匯出選項 `animation`:一個圖層一格。
        let encoded = if matches!(options.get("animation"), Some(Value::Bool(true))) && input.info.layers.len() > 1 {
            crate::webp_anim::animation(input, options)?
        } else {
            let rgb: Vec<u8>;
            let encoder = if alpha {
                webp::Encoder::from_rgba(&rgba, w, h)
            } else {
                rgb = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
                webp::Encoder::from_rgb(&rgb, w, h)
            };
            encoder.encode_advanced(&crate::webp_anim::config(options)?).map_err(|e| err(format!("WebP encoding failed: {e:?}")))?.to_vec()
        };
        let icc = input.info.icc_profile.as_deref().map(Vec::as_slice);
        let find = |key: &str| input.extra.iter().find(|b| b.key == key).map(|b| b.data.as_slice());
        let (mut exif, xmp) = (find(crate::metadata::EXIF), find(crate::metadata::XMP));
        // 沒有原本的 EXIF 時,寫一個只帶解析度的(GIMP 匯出也寫 EXIF 解析度)。
        let resolution = crate::metadata::resolution_exif(input.info.resolution);
        if exif.is_none() && !matches!(options.get("include-exif"), Some(Value::Bool(false))) {
            exif = Some(&resolution);
        }
        if icc.is_some() || exif.is_some() || xmp.is_some() {
            sink.write_all(&extended_webp(&encoded, icc, exif, xmp, w, h, alpha))?;
        } else {
            sink.write_all(&encoded)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod jpeg_comment_tests {
    use super::{add_jpeg_comment, jpeg_comment};

    #[test]
    fn the_comment_segment_follows_the_jfif_header() {
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 2, 0xFF, 0xDA, 0, 2];
        assert_eq!(jpeg_comment(&jpeg), None);
        add_jpeg_comment(&mut jpeg, "hi 中");
        assert_eq!(&jpeg[8..12], [0xFF, 0xFE, 0, 8]);
        assert_eq!(jpeg_comment(&jpeg).as_deref(), Some("hi 中"));
    }
}
