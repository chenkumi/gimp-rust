//! PNG:實作 `FileFormat` trait。載入成 `LoadedImage`(單一 Raster 圖層),
//! 儲存時寫合成結果:灰階、索引色寫成對應的色彩型態,沒有 alpha 的單一圖層不寫 alpha。
//! 解析度(pHYs)與影像註解(`Comment` 文字區塊)讀寫照 `plug-ins/common/file-png.c`(GPL-3.0-or-later);
//! 不寫 bKGD、oFFs、tIME,沒有交錯與壓縮等級選項。

use rayon::prelude::*;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{
    Args, ExtraBlock, LoadedContent, LoadedImage, LoadedLayer, PixelBuffer, SaveInput,
};
use gimp_engine::Value;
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

/// 解碼出的樣本補成 RGBA(16 位元:大端讀成小端 RGBA16);灰階補成 R = G = B,沒有 alpha 的補滿。
fn expand_rgba(buf: Vec<u8>, color_type: png::ColorType, deep: bool) -> Result<Vec<u8>> {
    let indexed = || err("indexed PNG was not expanded");
    Ok(if deep {
        let s: Vec<u16> = buf.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
        let px: Vec<u16> = match color_type {
            png::ColorType::Rgba => s,
            png::ColorType::Rgb => s.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 65535]).collect(),
            png::ColorType::Grayscale => s.iter().flat_map(|&g| [g, g, g, 65535]).collect(),
            png::ColorType::GrayscaleAlpha => s.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
            png::ColorType::Indexed => return Err(indexed()),
        };
        px.into_iter().flat_map(u16::to_le_bytes).collect()
    } else {
        match color_type {
            png::ColorType::Rgba => buf,
            png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
            png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
            png::ColorType::Indexed => return Err(indexed()),
        }
    })
}

struct ApngFrame {
    size: Size,
    offset: Point,
    delay_ms: u32,
    rgba: Vec<u8>,
}

/// 預設影像之後的動畫格(`load_apng_image`)。某一格壞掉時保留前面讀到的。
fn read_frames(reader: &mut png::Reader<&[u8]>, color_type: png::ColorType, deep: bool, animated_default: bool) -> Vec<ApngFrame> {
    let Some(total) = reader.info().animation_control.map(|a| a.num_frames) else { return Vec::new() };
    let mut frames = Vec::new();
    let mut buf = vec![0u8; reader.output_buffer_size()];
    for _ in u32::from(animated_default)..total {
        let Ok(out) = reader.next_frame(&mut buf) else { break };
        let Some(control) = reader.info().frame_control else { break };
        let Ok(rgba) = expand_rgba(buf[..out.buffer_size()].to_vec(), color_type, deep) else { break };
        // 分母 0 當作 100(APNG 規格)。
        let den = if control.delay_den == 0 { 100 } else { control.delay_den };
        frames.push(ApngFrame {
            size: Size { w: out.width, h: out.height },
            offset: Point { x: control.x_offset as i32, y: control.y_offset as i32 },
            delay_ms: (f32::from(control.delay_num) / f32::from(den) * 1000.0) as u32,
            rgba,
        });
    }
    frames
}

impl FileFormat for PngFormat {
    fn name(&self) -> &str {
        "png"
    }

    fn extensions(&self) -> &[&str] {
        // `.apng` 讀得到所有格;匯出是一般的 PNG(GIMP 沒有 APNG 匯出)。
        &["png", "apng"]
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
        // APNG:`IDAT` 之前有 `fcTL` 表示預設影像也是動畫的第一格。
        let animated_default = reader.info().frame_control.is_some();
        let info = reader.next_frame(&mut buf).map_err(err)?;
        buf.truncate(info.buffer_size());
        let frames = read_frames(&mut reader, info.color_type, info.bit_depth == png::BitDepth::Sixteen, animated_default);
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
        let color_type = info.color_type;
        let rgba = expand_rgba(buf, color_type, deep)?;
        let format = if deep { PixelFormat::RGBA16 } else { PixelFormat::RGBA8 };
        let size = Size { w: info.width, h: info.height };
        let mut image = LoadedImage {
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
        };
        // `create_apng_layer`:每一格是疊在上面的一個圖層(不做 dispose / blend 合成),從「Frame 2」起編號。
        for (n, frame) in frames.into_iter().enumerate() {
            let mut layer = crate::raster_formats::single_layer(frame.size, Vec::new(), has_alpha, None, None).layers.remove(0);
            layer.name = format!("Frame {} ({}ms)", n + 2, frame.delay_ms);
            layer.offset = frame.offset;
            layer.content = LoadedContent::Raster(PixelBuffer { size: frame.size, format, data: frame.rgba });
            image.layers.insert(0, layer);
        }
        Ok(image)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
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
        // 選項與預設值照 `plug-ins/common/file-png.c`。
        let flag = |name: &str, default: bool| match options.get(name) {
            Some(Value::Bool(v)) => *v,
            _ => default,
        };
        let level = match options.get("compression") {
            Some(Value::Int(v)) => (*v).clamp(0, 9) as u32,
            _ => 9,
        };
        let interlaced = flag("interlaced", false);
        let format = match options.get("format") {
            Some(Value::String(s)) => s.as_str(),
            _ => "auto",
        };
        let gray_image = input.info.format.is_gray();
        let deep_image = pixels.format == PixelFormat::RGBA16;
        let alpha_image = !crate::raster_formats::exports_without_alpha(input.info);
        // (灰階, alpha, 16 位元)。
        let (gray, alpha, deep) = match format {
            "rgb8" => (false, false, false),
            "gray8" => (true, false, false),
            "rgba8" => (false, true, false),
            "graya8" => (true, true, false),
            "rgb16" => (false, false, true),
            "gray16" => (true, false, true),
            "rgba16" => (false, true, true),
            "graya16" => (true, true, true),
            _ => (gray_image, alpha_image, deep_image),
        };
        // 來源樣本一律取成 16 位元,之後依輸出深度取用。
        let step = if deep_image { 8 } else { 4 };
        let mut samples: Vec<[u16; 4]> = pixels
            .data
            .chunks_exact(step)
            .map(|p| std::array::from_fn(|c| if deep_image { u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]) } else { u16::from(p[c]) * 257 }))
            .collect();
        // 預設不保留完全透明像素的顏色。
        if !flag("save-transparent", false) {
            for p in samples.iter_mut().filter(|p| p[3] == 0) {
                *p = [0; 4];
            }
        }
        let indexed = input.info.colormap.as_ref().filter(|_| format == "auto" && !deep).and_then(|map| {
            let rgba: Vec<u8> = samples.iter().flat_map(|p| p.map(|v| (v >> 8) as u8)).collect();
            indices(&rgba, map)
        });
        let (w, h) = (pixels.size.w as usize, pixels.size.h as usize);
        let mut head = png::Info::with_size(pixels.size.w, pixels.size.h);
        head.interlaced = interlaced;
        if flag("include-color-profile", true) {
            head.icc_profile = input.info.icc_profile.as_ref().map(|p| std::borrow::Cow::Owned(p.to_vec()));
        }
        if flag("phys", true) {
            let r = input.info.resolution;
            let per_meter = |dpi: f64| (dpi / 0.0254).round() as u32;
            head.pixel_dims = Some(png::PixelDimensions { xppu: per_meter(r.x), yppu: per_meter(r.y), unit: png::Unit::Meter });
        }
        let mut enc = png::Encoder::with_info(sink, head).map_err(err)?;
        let comment = &input.info.comment;
        if !comment.is_empty() {
            if comment.chars().all(|c| u32::from(c) < 256) {
                enc.add_text_chunk("Comment".into(), comment.clone()).map_err(err)?;
            } else {
                enc.add_itxt_chunk("Comment".into(), comment.clone()).map_err(err)?;
            }
        }
        // 原始列資料與每像素位元數。
        let (raw, bits) = if let Some((data, palette, transparent)) = indexed {
            let entries = palette.len() / 3;
            let depth: u8 = if !flag("optimize-palette", false) || entries > 16 { 8 } else if entries > 4 { 4 } else if entries > 2 { 2 } else { 1 };
            enc.set_color(png::ColorType::Indexed);
            enc.set_depth(match depth {
                1 => png::BitDepth::One,
                2 => png::BitDepth::Two,
                4 => png::BitDepth::Four,
                _ => png::BitDepth::Eight,
            });
            enc.set_palette(palette);
            if let Some(t) = transparent {
                let mut trns = vec![255u8; t + 1];
                trns[t] = 0;
                enc.set_trns(trns);
            }
            let stride = (w * usize::from(depth)).div_ceil(8);
            let mut packed = vec![0u8; stride * h];
            for (i, v) in data.iter().enumerate() {
                let (x, y) = (i % w, i / w);
                let at = x * usize::from(depth);
                packed[y * stride + at / 8] |= v << (8 - usize::from(depth) - at % 8);
            }
            (packed, usize::from(depth))
        } else {
            enc.set_color(match (gray, alpha) {
                (false, true) => png::ColorType::Rgba,
                (false, false) => png::ColorType::Rgb,
                (true, true) => png::ColorType::GrayscaleAlpha,
                (true, false) => png::ColorType::Grayscale,
            });
            enc.set_depth(if deep { png::BitDepth::Sixteen } else { png::BitDepth::Eight });
            let channels: &[usize] = match (gray, alpha) {
                (false, true) => &[0, 1, 2, 3],
                (false, false) => &[0, 1, 2],
                (true, true) => &[0, 3],
                (true, false) => &[0],
            };
            // 彩色存成灰階時取亮度(Rec. 709);灰階影像三個通道相同。
            let value = |p: &[u16; 4], c: usize| if gray && c == 0 { (0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])).round() as u16 } else { p[c] };
            let value = &value;
            // 一次配置好再填:逐樣本配置小 `Vec` 在大圖上是上千萬次配置。
            let mut raw = Vec::with_capacity(samples.len() * channels.len() * if deep { 2 } else { 1 });
            for p in &samples {
                for &c in channels {
                    if deep {
                        raw.extend_from_slice(&value(p, c).to_be_bytes());
                    } else {
                        raw.push(((u32::from(value(p, c)) + 128) / 257) as u8);
                    }
                }
            }
            (raw, channels.len() * if deep { 16 } else { 8 })
        };
        let mut writer = enc.write_header().map_err(err)?;
        // bKGD:目前的背景色(調色盤影像不寫)。
        if flag("bkgd", true) && !(input.info.colormap.is_some() && bits <= 8) {
            let bg = |name: &str| match options.get(name) {
                Some(Value::Float(v)) => v.clamp(0.0, 1.0),
                _ => 1.0,
            };
            let [r, g, b] = ["background-r", "background-g", "background-b"].map(bg);
            let sample = |v: f64| ((v * if deep { 65535.0 } else { 255.0 }).round() as u16).to_be_bytes();
            let data = if gray { sample(0.2126 * r + 0.7152 * g + 0.0722 * b).to_vec() } else { [sample(r), sample(g), sample(b)].concat() };
            writer.write_chunk(png::chunk::ChunkType(*b"bKGD"), &data).map_err(err)?;
        }
        if flag("time", true) {
            writer.write_chunk(png::chunk::ChunkType(*b"tIME"), &time_chunk(std::time::SystemTime::now())).map_err(err)?;
        }
        write_metadata(&mut writer, input.extra)?;
        writer.write_chunk(png::chunk::IDAT, &image_data(&raw, w, h, bits, interlaced, level)?).map_err(err)?;
        writer.finish().map_err(err)
    }
}

/// tIME:UTC 的年(2 位元組)、月、日、時、分、秒。
fn time_chunk(now: std::time::SystemTime) -> [u8; 7] {
    let secs = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // 由 1970-01-01 起的日數換成年月日(Howard Hinnant 的 `civil_from_days`)。
    let z = days + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let year = (yoe + z.div_euclid(146_097) * 400 + i64::from(month <= 2)) as u16;
    let [a, b] = year.to_be_bytes();
    [a, b, month, day, (rest / 3600) as u8, (rest / 60 % 60) as u8, (rest % 60) as u8]
}

/// Adam7 各趟的起點與間距 `(x0, y0, dx, dy)`。
const ADAM7: [(usize, usize, usize, usize); 7] = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];

/// zlib 串流,分段平行壓縮(pigz 的做法):每段以 sync flush 收在位元組邊界,接起來仍是一個合法的 deflate 串流。
/// 段與段之間不共用字典,壓縮率只差一點。
fn parallel_zlib(data: &[u8], level: u32) -> Result<Vec<u8>> {
    use flate2::{Compress, Compression, FlushCompress, Status};
    const CHUNK: usize = 256 * 1024;
    let count = data.len().div_ceil(CHUNK).max(1);
    let parts: Vec<std::io::Result<Vec<u8>>> = crate::composite::pool().install(|| {
        (0..count)
            .into_par_iter()
            .map(|i| {
                let chunk = &data[i * CHUNK..((i + 1) * CHUNK).min(data.len())];
                let last = i + 1 == count;
                let flush = if last { FlushCompress::Finish } else { FlushCompress::Sync };
                let mut z = Compress::new(Compression::new(level), false);
                let mut out = Vec::with_capacity(chunk.len() / 2 + 1024);
                loop {
                    let before = z.total_in() as usize;
                    let status = z.compress_vec(&chunk[before..], &mut out, flush).map_err(std::io::Error::other)?;
                    // 緩衝區沒寫滿代表這次的 flush 已經完整寫出。
                    if status == Status::StreamEnd || (!last && z.total_in() as usize == chunk.len() && out.len() < out.capacity()) {
                        return Ok(out);
                    }
                    out.reserve(out.capacity().max(1024));
                }
            })
            .collect()
    });
    // CMF / FLG:deflate、32K 視窗。
    let mut out = vec![0x78, 0x9c];
    for part in parts {
        out.extend_from_slice(&part?);
    }
    let (mut a, mut b) = (1u32, 0u32);
    // 5552 是 32 位元累加不會溢位的最長段落。
    for block in data.chunks(5552) {
        for &v in block {
            a += u32::from(v);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    Ok(out)
}

/// IDAT 的內容:各列加濾波位元組(取差值絕對值和最小的那種)後以 zlib 壓縮。`bits` 是每像素位元數。
fn image_data(raw: &[u8], w: usize, h: usize, bits: usize, interlaced: bool, level: u32) -> Result<Vec<u8>> {
    let stride = (w * bits).div_ceil(8);
    let passes: &[(usize, usize, usize, usize)] = if interlaced { &ADAM7 } else { &[(0, 0, 1, 1)] };
    let unit = (bits / 8).max(1);
    // 濾波後的整串資料,最後一起壓縮。
    let mut all = Vec::with_capacity(raw.len() + h * passes.len());
    for &(x0, y0, dx, dy) in passes {
        let (pw, ph) = (w.saturating_sub(x0).div_ceil(dx), h.saturating_sub(y0).div_ceil(dy));
        if pw == 0 || ph == 0 {
            continue;
        }
        let line = (pw * bits).div_ceil(8);
        // 每列的濾波只看原始的上一列,各列可以平行算。
        let unfiltered = |row: usize| -> Vec<u8> {
            let source = &raw[(y0 + row * dy) * stride..][..stride];
            let mut cur = vec![0u8; line];
            if dx == 1 {
                cur.copy_from_slice(&source[..line]);
            } else if bits >= 8 {
                for x in 0..pw {
                    cur[x * unit..][..unit].copy_from_slice(&source[(x0 + x * dx) * unit..][..unit]);
                }
            } else {
                for x in 0..pw {
                    let from = (x0 + x * dx) * bits;
                    let v = (source[from / 8] >> (8 - bits - from % 8)) & ((1 << bits) - 1);
                    cur[x * bits / 8] |= v << (8 - bits - (x * bits) % 8);
                }
            }
            cur
        };
        let rows: Vec<(u8, Vec<u8>)> = crate::composite::pool().install(|| {
            (0..ph)
                .into_par_iter()
                .map(|row| {
                    let cur = unfiltered(row);
                    let prev = if row == 0 { vec![0u8; line] } else { unfiltered(row - 1) };
                    let filtered = |kind: u8| -> Vec<u8> {
                        (0..line)
                            .map(|i| {
                                let (a, b, c) = (if i >= unit { cur[i - unit] } else { 0 }, prev[i], if i >= unit { prev[i - unit] } else { 0 });
                                let predicted = match kind {
                                    1 => a,
                                    2 => b,
                                    3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                                    4 => {
                                        let p = i16::from(a) + i16::from(b) - i16::from(c);
                                        let (pa, pb, pc) = ((p - i16::from(a)).abs(), (p - i16::from(b)).abs(), (p - i16::from(c)).abs());
                                        if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }
                                    }
                                    _ => 0,
                                };
                                cur[i].wrapping_sub(predicted)
                            })
                            .collect()
                    };
                    // 低於 8 位元的影像照 PNG 規格的建議不濾波。
                    let kinds: &[u8] = if bits < 8 { &[0] } else { &[0, 1, 2, 3, 4] };
                    let (kind, data) = kinds.iter().map(|&k| (k, filtered(k))).min_by_key(|(_, d)| d.iter().map(|&v| u64::from((v as i8).unsigned_abs())).sum::<u64>()).expect("at least one filter");
                    (kind, data)
                })
                .collect()
        });
        for (kind, data) in rows {
            all.push(kind);
            all.extend_from_slice(&data);
        }
    }
    parallel_zlib(&all, level)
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
