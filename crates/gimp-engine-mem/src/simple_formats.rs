// SPDX-License-Identifier: GPL-3.0-or-later
//! TGA、QOI、PNM、PFM、ICO、CUR、ANI、Raw data:實作 `FileFormat`。
//!
//! 行為對照 GIMP `plug-ins/common/file-tga.c`(`ReadImage`、`export_image`:alpha 位元數的判定、預設 RLE 與
//! 左下原點、TRUEVISION 檔尾)、`file-qoi.c`、`file-pnm.c`(匯出預設 raw)、`plug-ins/file-ico/ico-load.c`
//! 與 `ico-export.c`(一層一個圖示,256 像素以上存成 PNG)。
//!
//! 未對齊:
//! - 灰階檔(TGA、PGM、PAM)開成 RGB 文件,與 PNG / JPEG 載入器一致;
//! - TGA 匯出索引色影像時寫成全彩;
//! - PBM 匯出以亮度 128 為界,不做 GIMP 轉成 1 位元索引色時的抖色;
//! - ICO / CUR 匯出固定 32 位元(GIMP 依色數選 1 / 4 / 8 / 32 並可在對話框改);
//! - 游標熱點記在圖層名稱結尾的 `hot:x,y`(GIMP 記在圖層 parasite,匯出對話框可改);
//! - ANI 不讀寫名稱與作者(`INAM` / `IART`),不讀 `rate` / `seq `(GIMP 同樣略過)。

//! - Raw data 只讀寫交錯排列、小端序的灰階 / 灰階+Alpha / RGB / RGBA 8 與 16 位元(GIMP `file-raw-data.c` 另有
//!   32 位元、565、1/2/4 位元、索引色、有號與浮點、大端序、分面排列)。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedContent, LoadedImage, SaveInput};
use gimp_engine::{AlphaMode, ColorModel, ColorSpace, FileFormat, FormatCapabilities, PixelFormat, Point, Precision, Result, Size, Value};

use crate::raster_formats::{err, flattened_rgba8, read_all, single_layer, to_rgba8};

const MAX_PIXELS: u64 = 1 << 28;

fn check_size(w: u32, h: u32) -> Result<usize> {
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(err("the image size is not supported"));
    }
    Ok(w as usize * h as usize)
}

fn image(w: u32, h: u32, rgba: Vec<u8>) -> LoadedImage {
    let has_alpha = rgba.chunks_exact(4).any(|p| p[3] != 255);
    single_layer(Size { w, h }, rgba, has_alpha, None, None)
}

fn opaque(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4).all(|p| p[3] == 255)
}

/// Rec. 709 亮度(直接用儲存值)。
fn luma(p: &[u8]) -> u8 {
    (0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2]) + 0.5) as u8
}

fn flag(options: &Args, name: &str, default: bool) -> bool {
    match options.get(name) {
        Some(Value::Bool(v)) => *v,
        _ => default,
    }
}

macro_rules! file_format {
    ($ty:ident, $name:literal, $ext:expr, $probe:expr, $load:path, $save:expr) => {
        pub struct $ty;
        impl FileFormat for $ty {
            fn name(&self) -> &str {
                $name
            }
            fn extensions(&self) -> &[&str] {
                $ext
            }
            fn probe(&self, header: &[u8]) -> bool {
                let probe: fn(&[u8]) -> bool = $probe;
                probe(header)
            }
            fn capabilities(&self) -> FormatCapabilities {
                FormatCapabilities::default()
            }
            fn can_write(&self) -> bool {
                true
            }
            fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
                $load(&read_all(source)?)
            }
            fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
                let save: fn(&SaveInput<'_>, &Args) -> Result<Vec<u8>> = $save;
                sink.write_all(&save(input, options)?)?;
                Ok(())
            }
        }
    };
}

fn pnm_magic(h: &[u8], a: u8, b: u8) -> bool {
    h.len() > 2 && h[0] == b'P' && (h[1] == a || h[1] == b) && h[2].is_ascii_whitespace()
}

file_format!(TgaFormat, "tga", &["tga"], |_| false, load_tga, save_tga);
file_format!(QoiFormat, "qoi", &["qoi"], |h| h.starts_with(b"qoif"), load_qoi, save_qoi);
file_format!(PbmFormat, "pbm", &["pbm"], |h| pnm_magic(h, b'1', b'4'), load_pnm, |i, o| save_pnm(i, o, Pnm::Bitmap));
file_format!(PgmFormat, "pgm", &["pgm"], |h| pnm_magic(h, b'2', b'5'), load_pnm, |i, o| save_pnm(i, o, Pnm::Gray));
file_format!(PpmFormat, "ppm", &["ppm", "pnm"], |h| pnm_magic(h, b'3', b'6'), load_pnm, |i, o| save_pnm(i, o, Pnm::Color));
file_format!(PamFormat, "pam", &["pam"], |h| pnm_magic(h, b'7', b'7'), load_pnm, |i, o| save_pnm(i, o, Pnm::Any));
file_format!(PfmFormat, "pfm", &["pfm"], |h| pnm_magic(h, b'F', b'f'), load_pfm, |i, _| save_pfm(i));
file_format!(IcoFormat, "ico", &["ico"], |h| h.starts_with(&[0, 0, 1, 0]), load_ico, save_ico);
file_format!(CurFormat, "cur", &["cur"], |h| h.starts_with(&[0, 0, 2, 0]), load_ico, save_cur);
file_format!(AniFormat, "ani", &["ani"], |h| h.starts_with(b"RIFF") && h.get(8..12) == Some(b"ACON".as_slice()), load_ani, save_ani);

// ───────────────────────── PFM ─────────────────────────

/// `pnm_load_rawpfm`:列由下到上、比例的正負號決定位元組順序、數值乘上比例的絕對值;值是線性光。
fn load_pfm(bytes: &[u8]) -> Result<LoadedImage> {
    let planes = if bytes.get(1) == Some(&b'F') { 3 } else { 1 };
    let mut at = 2;
    let w: u32 = number(bytes, &mut at)?;
    let h: u32 = number(bytes, &mut at)?;
    let (scale, mut at) = token(bytes, at)?;
    let scale: f32 = std::str::from_utf8(scale).ok().and_then(|s| s.parse().ok()).filter(|s: &f32| s.is_normal()).ok_or_else(|| err("the PFM scale factor is not valid"))?;
    // 表頭之後剛好一個空白字元。
    at += 1;
    let count = check_size(w, h)?;
    let data = bytes.get(at..).and_then(|d| d.get(..count * planes * 4)).ok_or_else(|| err("the PFM file is truncated"))?;
    let mut out = Vec::with_capacity(count * 16);
    for row in data.chunks_exact(w as usize * planes * 4).rev() {
        for px in row.chunks_exact(planes * 4) {
            for c in 0..3 {
                let b: [u8; 4] = px[(c % planes) * 4..][..4].try_into().unwrap();
                let v = if scale < 0.0 { f32::from_le_bytes(b) } else { f32::from_be_bytes(b) };
                out.extend((v * scale.abs()).to_le_bytes());
            }
            out.extend(1.0f32.to_le_bytes());
        }
    }
    let mut image = single_layer(Size { w, h }, out, false, None, None);
    image.format = PixelFormat::new(if planes == 3 { ColorModel::Rgb } else { ColorModel::Gray }, Precision::F32, AlphaMode::Straight);
    image.color_space = ColorSpace::LINEAR_SRGB;
    if let Some(LoadedContent::Raster(buffer)) = image.layers.first_mut().map(|l| &mut l.content) {
        buffer.format = PixelFormat::RGBA_F32;
    }
    Ok(image)
}

/// 匯出線性浮點值、小端序(比例 -1);透明度直接捨棄。
fn save_pfm(input: &SaveInput<'_>) -> Result<Vec<u8>> {
    let p = (input.read_layer)(None)?;
    let (w, h) = (p.size.w as usize, p.size.h as usize);
    let gray = input.info.format.is_gray();
    let linear: Vec<f32> = match p.format.precision {
        Precision::U8 => p.data.iter().map(|&v| crate::fcomp::decode(f32::from(v) / 255.0)).collect(),
        Precision::U16 => p.data.chunks_exact(2).map(|b| crate::fcomp::decode(f32::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0)).collect(),
        _ => p.data.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect(),
    };
    let mut out = format!("{}\n{w} {h}\n-1.0\n", if gray { "Pf" } else { "PF" }).into_bytes();
    for row in linear.chunks_exact(w * 4).take(h).rev() {
        for px in row.chunks_exact(4) {
            px[..if gray { 1 } else { 3 }].iter().for_each(|v| out.extend(v.to_le_bytes()));
        }
    }
    Ok(out)
}

// ───────────────────────── GIMP 筆刷與圖樣 ─────────────────────────

/// 只匯出的 `.gbr` / `.gih` / `.pat`(匯入走資源清單)。寫法對照 `gimpbrush-save.c`、`gimpbrushpipe-save.c`、
/// `gimppattern-save.c` 與 `file-data-gbr.c`(灰階影像是遮罩:疊在白上再反相)。
///
/// 未對齊:GIMP 的 `.gih` 匯出對話框可設多維排列與選取方式,這裡固定一層一格、一維、`random`。
pub struct DataExport(pub DataKind);

#[derive(Clone, Copy, PartialEq)]
pub enum DataKind {
    Brush,
    Pipe,
    Pattern,
    /// `colorxhtml.py`:每個像素一個上色的字元。
    Html,
}

fn data_header(out: &mut Vec<u8>, name: &str, version: u32, size: (u32, u32), bytes: u32, magic: &[u8; 4], spacing: Option<u32>) {
    let header = if spacing.is_some() { 28 } else { 24 } + name.len() as u32 + 1;
    for v in [header, version, size.0, size.1, bytes] {
        out.extend(v.to_be_bytes());
    }
    out.extend(magic);
    if let Some(spacing) = spacing {
        out.extend(spacing.to_be_bytes());
    }
    out.extend(name.as_bytes());
    out.push(0);
}

fn brush(out: &mut Vec<u8>, name: &str, spacing: u32, (w, h): (u32, u32), rgba: &[u8], gray: bool) {
    data_header(out, name, 2, (w, h), if gray { 1 } else { 4 }, b"GIMP", Some(spacing));
    if gray {
        out.extend(rgba.chunks_exact(4).map(|p| 255 - ((u32::from(p[0]) * u32::from(p[3]) + 255 * (255 - u32::from(p[3])) + 127) / 255) as u8));
    } else {
        out.extend_from_slice(rgba);
    }
}

impl FileFormat for DataExport {
    fn name(&self) -> &str {
        match self.0 {
            DataKind::Brush => "gbr",
            DataKind::Pipe => "gih",
            DataKind::Pattern => "pat",
            DataKind::Html => "xhtml",
        }
    }
    fn extensions(&self) -> &[&str] {
        match self.0 {
            DataKind::Brush => &["gbr"],
            DataKind::Pipe => &["gih"],
            DataKind::Pattern => &["pat"],
            DataKind::Html => &["xhtml", "html"],
        }
    }
    fn probe(&self, _header: &[u8]) -> bool {
        false
    }
    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }
    fn can_read(&self) -> bool {
        false
    }
    fn can_write(&self) -> bool {
        true
    }
    fn load(&self, _source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        Err(err("brushes and patterns are imported from their dialogs"))
    }
    /// 選項 `description`(名稱)與 `spacing`(筆刷間距百分比);預設值同 GIMP。
    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let name = match options.get("description") {
            Some(Value::String(s)) if !s.is_empty() => s.as_str(),
            _ => match self.0 {
                DataKind::Brush => "GIMP Brush",
                DataKind::Pipe => "GIMP Brush Pipe",
                DataKind::Pattern => "GIMP Pattern",
                DataKind::Html => "",
            },
        };
        let spacing = match options.get("spacing") {
            Some(Value::Int(v)) => (*v).clamp(1, 1000) as u32,
            _ if self.0 == DataKind::Pipe => 20,
            _ => 10,
        };
        let gray = input.info.format.is_gray();
        let mut out = Vec::new();
        match self.0 {
            DataKind::Html => out = html(input, options)?,
            DataKind::Brush => {
                let (w, h, rgba) = flattened_rgba8(input)?;
                brush(&mut out, name, spacing, (w, h), &rgba, gray);
            }
            DataKind::Pattern => {
                let (w, h, rgba) = flattened_rgba8(input)?;
                let alpha = !crate::raster_formats::exports_without_alpha(input.info);
                let bytes = if gray { 1 } else { 3 } + u32::from(alpha);
                data_header(&mut out, name, 1, (w, h), bytes, b"GPAT", None);
                for p in rgba.chunks_exact(4) {
                    out.extend_from_slice(&p[..if gray { 1 } else { 3 }]);
                    if alpha {
                        out.push(p[3]);
                    }
                }
            }
            DataKind::Pipe => {
                let size = input.info.size;
                let mut cells = Vec::new();
                let mut count = 0;
                for l in input.info.layers.iter().filter(|l| !l.floating) {
                    // 只取落在影像內的部分。
                    let (w, _, rgba) = to_rgba8((input.read_layer)(Some(l.id))?)?;
                    let (x0, y0) = ((-l.offset.x).max(0), (-l.offset.y).max(0));
                    let (x1, y1) = ((l.size.w as i32).min(size.w as i32 - l.offset.x), (l.size.h as i32).min(size.h as i32 - l.offset.y));
                    if x1 <= x0 || y1 <= y0 {
                        continue;
                    }
                    let cut: Vec<u8> = (y0..y1).flat_map(|y| rgba[(y as usize * w as usize + x0 as usize) * 4..][..(x1 - x0) as usize * 4].iter().copied()).collect();
                    brush(&mut cells, &l.name, spacing, ((x1 - x0) as u32, (y1 - y0) as u32), &cut, gray);
                    count += 1;
                }
                out = std::format!("{name}\n{count} ncells:{count} cellwidth:{} cellheight:{} step:1 dim:1 cols:1 rows:1 placement:constant rank0:{count} sel0:random\n", size.w, size.h).into_bytes();
                out.extend(cells);
            }
        }
        sink.write_all(&out)?;
        Ok(())
    }
}

/// 選項 `characters`(預設 `foo`)與 `font-size`(預設 10);字元用完從頭重複。GIMP 另可把樣式寫成獨立的 CSS 檔。
fn html(input: &SaveInput<'_>, options: &Args) -> Result<Vec<u8>> {
    let (w, _, rgba) = flattened_rgba8(input)?;
    let text = match options.get("characters") {
        Some(Value::String(s)) => s.as_str(),
        _ => "foo",
    };
    let mut chars: Vec<char> = text.chars().filter(char::is_ascii_graphic).collect();
    if chars.is_empty() {
        chars = vec!['X'; 80];
    }
    let size = match options.get("font-size") {
        Some(Value::Int(v)) => (*v).clamp(5, 100),
        _ => 10,
    };
    let mut out = std::format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<title>CSS Color XHTML written by GIMP</title>\n<style type=\"text/css\">\nbody {{\n   width: 100%;\n   font-size: {size}px;\n   background-color: #000000;\n   color: #ffffff;\n}}\n</style>\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\" />\n</head>\n<body>\n<pre>\n"
    );
    for (i, p) in rgba.chunks_exact(4).enumerate() {
        let c = chars[i % chars.len()];
        let escaped = match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            c => c.to_string(),
        };
        out += &std::format!("<span style=\"background-color:black; color:#{:02x}{:02x}{:02x};\">{escaped}</span>", p[0], p[1], p[2]);
        if (i + 1) % w as usize == 0 {
            out.push('\n');
        }
    }
    out += "\n</pre>\n</body>\n</html>\n";
    Ok(out.into_bytes())
}

// ───────────────────────── Raw data ─────────────────────────

/// 沒有表頭的像素資料:大小與排列由匯入選項 `width`、`height`(預設 350,GIMP 的 `PREVIEW_SIZE`)、`offset`、
/// `pixel-format`(預設 `rgb-8bpc`)決定。
pub struct RawFormat;

impl FileFormat for RawFormat {
    fn name(&self) -> &str {
        "raw"
    }
    fn extensions(&self) -> &[&str] {
        &["data", "raw"]
    }
    fn probe(&self, _header: &[u8]) -> bool {
        false
    }
    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities { high_precision: true, ..Default::default() }
    }
    fn can_write(&self) -> bool {
        true
    }
    fn load(&self, source: &mut dyn Read, path_hint: Option<&Path>) -> Result<LoadedImage> {
        self.load_with(source, path_hint, &Args::default())
    }
    fn load_with(&self, source: &mut dyn Read, _path_hint: Option<&Path>, options: &Args) -> Result<LoadedImage> {
        let number = |name: &str, default: i64| match options.get(name) {
            Some(Value::Int(v)) => *v,
            _ => default,
        };
        let layout = match options.get("pixel-format") {
            Some(Value::String(s)) => s.clone(),
            _ => "rgb-8bpc".into(),
        };
        let (model, depth) = layout.split_once('-').unwrap_or_default();
        let planes = match model {
            "gray" => 1,
            "graya" => 2,
            "rgb" => 3,
            "rgba" => 4,
            _ => return Err(err("this raw pixel format is not supported")),
        };
        let deep = match depth {
            "8bpc" => false,
            "16bpc" => true,
            _ => return Err(err("this raw pixel format is not supported")),
        };
        let clamp = |v: i64| u32::try_from(v).unwrap_or(0);
        let (w, h) = (clamp(number("width", 350)), clamp(number("height", 350)));
        let count = check_size(w, h)?;
        let bytes = read_all(source)?;
        let data = bytes.get(clamp(number("offset", 0)) as usize..).filter(|d| !d.is_empty()).ok_or_else(|| err("the offset is past the end of the file"))?;
        // 猜錯大小時不足的部分留零,讓使用者看得出來再重開。
        let sample = if deep { 2 } else { 1 };
        let mut data = data[..data.len().min(count * planes * sample)].to_vec();
        data.resize(count * planes * sample, 0);
        let full: &[u8] = if deep { &[255, 255] } else { &[255] };
        let mut rgba = Vec::with_capacity(count * 4 * sample);
        for px in data.chunks_exact(planes * sample) {
            let s: Vec<&[u8]> = px.chunks_exact(sample).collect();
            let color = if planes < 3 { [s[0]; 3] } else { [s[0], s[1], s[2]] };
            color.iter().for_each(|c| rgba.extend_from_slice(c));
            rgba.extend_from_slice(if planes % 2 == 0 { s[planes - 1] } else { full });
        }
        let mut image = single_layer(Size { w, h }, rgba, planes % 2 == 0, None, None);
        let precision = if deep { Precision::U16 } else { Precision::U8 };
        image.format = PixelFormat::new(if planes < 3 { ColorModel::Gray } else { ColorModel::Rgb }, precision, AlphaMode::Straight);
        if let Some(LoadedContent::Raster(buffer)) = image.layers.first_mut().map(|l| &mut l.content) {
            buffer.format = if deep { PixelFormat::RGBA16 } else { PixelFormat::RGBA8 };
        }
        Ok(image)
    }
    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, _options: &Args) -> Result<()> {
        let pixels = (input.read_layer)(None)?;
        let gray = input.info.format.is_gray();
        let alpha = !crate::raster_formats::exports_without_alpha(input.info);
        let (sample, data) = match pixels.format.precision {
            Precision::U16 => (2, pixels.data),
            _ => (1, to_rgba8(pixels)?.2),
        };
        let mut out = Vec::with_capacity(data.len());
        for px in data.chunks_exact(4 * sample) {
            out.extend_from_slice(&px[..if gray { sample } else { 3 * sample }]);
            if alpha {
                out.extend_from_slice(&px[3 * sample..]);
            }
        }
        sink.write_all(&out)?;
        Ok(())
    }
}

// ───────────────────────── TGA ─────────────────────────

fn load_tga(bytes: &[u8]) -> Result<LoadedImage> {
    let short = || err("the TGA file is truncated");
    let h = bytes.get(..18).ok_or_else(short)?;
    let u16_at = |i: usize| u16::from_le_bytes([h[i], h[i + 1]]) as usize;
    let (kind, bpp, desc) = (h[2], h[16] as usize, h[17]);
    let (w, height) = (u16_at(12) as u32, u16_at(14) as u32);
    let count = check_size(w, height)?;
    let (mapped, gray, rle) = match kind {
        1 | 9 => (true, false, kind == 9),
        2 | 10 => (false, false, kind == 10),
        3 | 11 => (false, true, kind == 11),
        _ => return Err(err("this TGA image type is not supported")),
    };
    let depth_ok = match (mapped, gray) {
        (true, _) => bpp == 8,
        (_, true) => bpp == 8 || bpp == 16,
        _ => matches!(bpp, 15 | 16 | 24 | 32),
    };
    if !depth_ok {
        return Err(err("this TGA pixel depth is not supported"));
    }
    let alpha_bits = desc & 0x0F;
    let mut at = 18 + h[0] as usize;
    // 色表(即使全彩影像帶了色表也要跳過)。
    let (first, len, entry) = (u16_at(3), u16_at(5), h[7] as usize);
    let mut map = Vec::new();
    if h[1] == 1 {
        let size = entry.div_ceil(8);
        let data = bytes.get(at..at + len * size).ok_or_else(short)?;
        if mapped {
            if !matches!(entry, 15 | 16 | 24 | 32) {
                return Err(err("this TGA color map is not supported"));
            }
            map = data.chunks_exact(size).map(|p| tga_color(p, entry, alpha_bits)).collect::<Vec<_>>();
        }
        at += len * size;
    }
    let size = bpp.div_ceil(8);
    let mut raw = Vec::with_capacity(count * size);
    if rle {
        while raw.len() < count * size {
            let packet = *bytes.get(at).ok_or_else(short)?;
            at += 1;
            let n = (packet & 0x7F) as usize + 1;
            if packet & 0x80 != 0 {
                let px = bytes.get(at..at + size).ok_or_else(short)?;
                (0..n).for_each(|_| raw.extend_from_slice(px));
                at += size;
            } else {
                raw.extend_from_slice(bytes.get(at..at + n * size).ok_or_else(short)?);
                at += n * size;
            }
        }
        raw.truncate(count * size);
    } else {
        raw.extend_from_slice(bytes.get(at..at + count * size).ok_or_else(short)?);
    }
    let mut rgba = vec![0u8; count * 4];
    for (i, p) in raw.chunks_exact(size).enumerate() {
        let color = if mapped {
            *(p[0] as usize).checked_sub(first).and_then(|n| map.get(n)).ok_or_else(|| err("a TGA pixel is outside the color map"))?
        } else if gray {
            [p[0], p[0], p[0], if bpp == 16 { p[1] } else { 255 }]
        } else {
            tga_color(p, bpp, alpha_bits)
        };
        let (mut x, mut y) = (i as u32 % w, i as u32 / w);
        if desc & 0x10 != 0 {
            x = w - 1 - x;
        }
        if desc & 0x20 == 0 {
            y = height - 1 - y;
        }
        let o = (y * w + x) as usize * 4;
        rgba[o..o + 4].copy_from_slice(&color);
    }
    Ok(image(w, height, rgba))
}

/// BGR(A) 或 A1R5G5B5。
fn tga_color(p: &[u8], bits: usize, alpha_bits: u8) -> [u8; 4] {
    match bits {
        32 => [p[2], p[1], p[0], p[3]],
        24 => [p[2], p[1], p[0], 255],
        _ => {
            let v = u16::from_le_bytes([p[0], p[1]]);
            let five = |s: u16| (u32::from((v >> s) & 31) * 255 / 31) as u8;
            [five(10), five(5), five(0), if alpha_bits == 1 && v & 0x8000 == 0 { 0 } else { 255 }]
        }
    }
}

/// 選項 `rle`(預設 true)、`origin`(`bottom-left` 預設或 `top-left`)。
fn save_tga(input: &SaveInput<'_>, options: &Args) -> Result<Vec<u8>> {
    let (w, h, rgba) = flattened_rgba8(input)?;
    if w > u16::MAX as u32 || h > u16::MAX as u32 {
        return Err(err("TGA images are limited to 65535 pixels per side"));
    }
    let rle = flag(options, "rle", true);
    let top = matches!(options.get("origin"), Some(Value::String(s)) if s == "top-left");
    let gray = input.info.format.is_gray();
    let alpha = !opaque(&rgba);
    let size = match (gray, alpha) {
        (true, false) => 1,
        (true, true) => 2,
        (false, false) => 3,
        (false, true) => 4,
    };
    let mut out = vec![0u8; 18];
    out[2] = if gray { 3 } else { 2 } + if rle { 8 } else { 0 };
    out[12..14].copy_from_slice(&(w as u16).to_le_bytes());
    out[14..16].copy_from_slice(&(h as u16).to_le_bytes());
    out[16] = size as u8 * 8;
    out[17] = if alpha { 8 } else { 0 } | if top { 0x20 } else { 0 };
    for row in 0..h as usize {
        let y = if top { row } else { h as usize - 1 - row };
        let pixels: Vec<Vec<u8>> = rgba[y * w as usize * 4..][..w as usize * 4]
            .chunks_exact(4)
            .map(|p| match size {
                1 => vec![p[0]],
                2 => vec![p[0], p[3]],
                3 => vec![p[2], p[1], p[0]],
                _ => vec![p[2], p[1], p[0], p[3]],
            })
            .collect();
        if !rle {
            pixels.iter().for_each(|p| out.extend_from_slice(p));
            continue;
        }
        // 封包不跨列。
        let mut i = 0;
        while i < pixels.len() {
            let run = pixels[i..].iter().take(128).take_while(|p| **p == pixels[i]).count();
            if run > 1 {
                out.push(0x80 | (run - 1) as u8);
                out.extend_from_slice(&pixels[i]);
                i += run;
            } else {
                let mut n = 1;
                while n < 128 && i + n < pixels.len() && pixels.get(i + n + 1) != Some(&pixels[i + n]) {
                    n += 1;
                }
                out.push((n - 1) as u8);
                pixels[i..i + n].iter().for_each(|p| out.extend_from_slice(p));
                i += n;
            }
        }
    }
    // 擴充區與開發者區位移(0)與簽章。
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(b"TRUEVISION-XFILE.\0");
    Ok(out)
}

// ───────────────────────── QOI ─────────────────────────

fn load_qoi(bytes: &[u8]) -> Result<LoadedImage> {
    let header = qoi::decode_header(bytes).map_err(err)?;
    check_size(header.width, header.height)?;
    let (header, data) = qoi::decode_to_vec(bytes).map_err(err)?;
    let rgba = match header.channels {
        qoi::Channels::Rgb => data.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        qoi::Channels::Rgba => data,
    };
    Ok(image(header.width, header.height, rgba))
}

fn save_qoi(input: &SaveInput<'_>, _options: &Args) -> Result<Vec<u8>> {
    let (w, h, rgba) = flattened_rgba8(input)?;
    let data = if opaque(&rgba) { rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect() } else { rgba };
    qoi::encode_to_vec(data, w, h).map_err(err)
}

// ───────────────────────── PNM ─────────────────────────

/// 下一個以空白分隔的字;`#` 到行尾是註解。回傳字與其後的位置。
fn token(bytes: &[u8], mut at: usize) -> Result<(&[u8], usize)> {
    loop {
        match bytes.get(at) {
            Some(b'#') => at += bytes[at..].iter().position(|&c| c == b'\n').unwrap_or(bytes.len() - at),
            Some(c) if c.is_ascii_whitespace() => at += 1,
            Some(_) => break,
            None => return Err(err("the PNM file is truncated")),
        }
    }
    let end = bytes[at..].iter().position(|c| c.is_ascii_whitespace() || *c == b'#').map_or(bytes.len(), |n| at + n);
    Ok((&bytes[at..end], end))
}

fn number(bytes: &[u8], at: &mut usize) -> Result<u32> {
    let (t, next) = token(bytes, *at)?;
    *at = next;
    std::str::from_utf8(t).ok().and_then(|t| t.parse().ok()).ok_or_else(|| err("the PNM file has a bad number"))
}

fn load_pnm(bytes: &[u8]) -> Result<LoadedImage> {
    let kind = *bytes.get(1).filter(|k| bytes[0] == b'P' && (b'1'..=b'7').contains(k)).ok_or_else(|| err("not a PNM file"))?;
    let mut at = 2;
    let (w, h, depth, max);
    if kind == b'7' {
        let (mut pw, mut ph, mut pd, mut pm) = (0, 0, 0, 0);
        loop {
            let (key, next) = token(bytes, at)?;
            at = next;
            match key {
                b"WIDTH" => pw = number(bytes, &mut at)?,
                b"HEIGHT" => ph = number(bytes, &mut at)?,
                b"DEPTH" => pd = number(bytes, &mut at)?,
                b"MAXVAL" => pm = number(bytes, &mut at)?,
                b"TUPLTYPE" => at = token(bytes, at)?.1,
                b"ENDHDR" => break,
                _ => return Err(err("the PAM header has an unknown field")),
            }
        }
        (w, h, depth, max) = (pw, ph, pd as usize, pm);
    } else {
        w = number(bytes, &mut at)?;
        h = number(bytes, &mut at)?;
        depth = if matches!(kind, b'3' | b'6') { 3 } else { 1 };
        max = if matches!(kind, b'1' | b'4') { 1 } else { number(bytes, &mut at)? };
    }
    let count = check_size(w, h)?;
    if !(1..=4).contains(&depth) || !(1..=65535).contains(&max) {
        return Err(err("this PNM variant is not supported"));
    }
    // 標頭之後恰好一個空白字元,接著是二進位資料。
    let binary = kind >= b'4';
    if binary {
        at += 1;
    }
    let mut samples = Vec::with_capacity(count * depth);
    let scale = |v: u32| ((u64::from(v.min(max)) * 255 + u64::from(max) / 2) / u64::from(max)) as u8;
    match kind {
        // PBM:1 是黑。
        b'1' => {
            while samples.len() < count {
                match bytes.get(at) {
                    Some(b'0') => samples.push(255),
                    Some(b'1') => samples.push(0),
                    Some(b'#') => at += bytes[at..].iter().position(|&c| c == b'\n').unwrap_or(bytes.len() - at),
                    Some(_) => {}
                    None => return Err(err("the PNM file is truncated")),
                }
                at += 1;
            }
        }
        b'4' => {
            let stride = (w as usize).div_ceil(8);
            let data = bytes.get(at..at + stride * h as usize).ok_or_else(|| err("the PNM file is truncated"))?;
            for row in data.chunks_exact(stride) {
                samples.extend((0..w as usize).map(|x| if row[x / 8] & (0x80 >> (x % 8)) != 0 { 0 } else { 255 }));
            }
        }
        b'2' | b'3' => {
            for _ in 0..count * depth {
                samples.push(scale(number(bytes, &mut at)?));
            }
        }
        _ => {
            let wide = max > 255;
            let n = count * depth * if wide { 2 } else { 1 };
            let data = bytes.get(at..at + n).ok_or_else(|| err("the PNM file is truncated"))?;
            if wide {
                samples.extend(data.chunks_exact(2).map(|b| scale(u32::from(u16::from_be_bytes([b[0], b[1]])))));
            } else {
                samples.extend(data.iter().map(|&v| scale(u32::from(v))));
            }
        }
    }
    let rgba = samples
        .chunks_exact(depth)
        .flat_map(|p| match depth {
            1 => [p[0], p[0], p[0], 255],
            2 => [p[0], p[0], p[0], p[1]],
            3 => [p[0], p[1], p[2], 255],
            _ => [p[0], p[1], p[2], p[3]],
        })
        .collect();
    Ok(image(w, h, rgba))
}

#[derive(Clone, Copy)]
enum Pnm {
    Bitmap,
    Gray,
    Color,
    /// PAM:依影像保留灰階與 alpha。
    Any,
}

/// 選項 `raw`(預設 true;false 寫 ASCII,PAM 沒有 ASCII)。沒有 alpha 的格式把透明處壓在白底上。
fn save_pnm(input: &SaveInput<'_>, options: &Args, kind: Pnm) -> Result<Vec<u8>> {
    let (w, h, mut rgba) = flattened_rgba8(input)?;
    let gray = input.info.format.is_gray();
    if let Pnm::Any = kind {
        let alpha = !opaque(&rgba);
        let (depth, tuple) = match (gray, alpha) {
            (true, false) => (1, "GRAYSCALE"),
            (true, true) => (2, "GRAYSCALE_ALPHA"),
            (false, false) => (3, "RGB"),
            (false, true) => (4, "RGB_ALPHA"),
        };
        let mut out = std::format!("P7\nWIDTH {w}\nHEIGHT {h}\nDEPTH {depth}\nMAXVAL 255\nTUPLTYPE {tuple}\nENDHDR\n").into_bytes();
        for p in rgba.chunks_exact(4) {
            match depth {
                1 => out.push(p[0]),
                2 => out.extend_from_slice(&[p[0], p[3]]),
                3 => out.extend_from_slice(&p[..3]),
                _ => out.extend_from_slice(p),
            }
        }
        return Ok(out);
    }
    for p in rgba.chunks_exact_mut(4) {
        let a = u32::from(p[3]);
        p[..3].iter_mut().for_each(|v| *v = ((u32::from(*v) * a + 255 * (255 - a) + 127) / 255) as u8);
    }
    let raw = flag(options, "raw", true);
    let magic = match kind {
        Pnm::Bitmap => ['1', '4'],
        Pnm::Gray => ['2', '5'],
        _ => ['3', '6'],
    }[usize::from(raw)];
    let max = if matches!(kind, Pnm::Bitmap) { "" } else { "255\n" };
    let mut out = std::format!("P{magic}\n{w} {h}\n{max}").into_bytes();
    for row in rgba.chunks_exact(w as usize * 4) {
        let values: Vec<u8> = match kind {
            Pnm::Bitmap => row.chunks_exact(4).map(|p| u8::from(luma(p) < 128)).collect(),
            Pnm::Gray => row.chunks_exact(4).map(luma).collect(),
            _ => row.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect(),
        };
        match (raw, kind) {
            (true, Pnm::Bitmap) => out.extend(values.chunks(8).map(|bits| bits.iter().enumerate().fold(0u8, |byte, (i, &b)| byte | (b << (7 - i))))),
            (true, _) => out.extend_from_slice(&values),
            (false, _) => {
                // ASCII 每行不超過 70 個字元。
                for chunk in values.chunks(17) {
                    let line = chunk.iter().map(u8::to_string).collect::<Vec<_>>().join(" ");
                    out.extend_from_slice(line.as_bytes());
                    out.push(b'\n');
                }
            }
        }
    }
    Ok(out)
}

// ───────────────────────── ICO ─────────────────────────

struct Icon {
    w: u32,
    h: u32,
    bits: u32,
    rgba: Vec<u8>,
    hot: Option<(u32, u32)>,
}

fn load_ico(bytes: &[u8]) -> Result<LoadedImage> {
    let short = || err("the icon file is truncated");
    let u16_at = |b: &[u8], i: usize| b.get(i..i + 2).map(|v| u32::from(u16::from_le_bytes([v[0], v[1]])));
    let u32_at = |b: &[u8], i: usize| b.get(i..i + 4).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]));
    let count = u16_at(bytes, 4).ok_or_else(short)? as usize;
    if count == 0 || count > 256 {
        return Err(err("the icon file has no usable icons"));
    }
    let mut icons = Vec::new();
    for n in 0..count {
        let entry = 6 + n * 16;
        let (size, offset) = (u32_at(bytes, entry + 8).ok_or_else(short)? as usize, u32_at(bytes, entry + 12).ok_or_else(short)? as usize);
        let data = bytes.get(offset..offset.saturating_add(size)).ok_or_else(short)?;
        let mut icon = if data.starts_with(b"\x89PNG") { png_icon(data)? } else { dib_icon(data)? };
        // 游標的目錄項目在「色版數、位元數」的位置放熱點。
        if bytes[2] == 2 {
            icon.hot = Some((u16_at(bytes, entry + 4).ok_or_else(short)?, u16_at(bytes, entry + 6).ok_or_else(short)?));
        }
        icons.push(icon);
    }
    // 大的、色深高的在上面。
    icons.sort_by(|a, b| (b.w, b.h, b.bits).cmp(&(a.w, a.h, a.bits)));
    let size = Size { w: icons.iter().map(|i| i.w).max().unwrap_or(1), h: icons.iter().map(|i| i.h).max().unwrap_or(1) };
    let mut out = single_layer(size, Vec::new(), true, None, None);
    out.layers = icons
        .into_iter()
        .enumerate()
        .map(|(n, i)| {
            let mut layer = single_layer(Size { w: i.w, h: i.h }, i.rgba, true, None, None).layers.remove(0);
            layer.name = match i.hot {
                Some((x, y)) => std::format!("Cursor #{} ({}x{}, {}-bit) hot:{x},{y}", n + 1, i.w, i.h, i.bits),
                None => std::format!("Icon #{} ({}x{}, {}-bit)", n + 1, i.w, i.h, i.bits),
            };
            layer.offset = Point { x: 0, y: 0 };
            layer
        })
        .collect();
    Ok(out)
}

fn png_icon(data: &[u8]) -> Result<Icon> {
    let mut decoder = png::Decoder::new(data);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(err)?;
    let info = reader.info();
    check_size(info.width, info.height)?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buf).map_err(err)?;
    buf.truncate(frame.buffer_size());
    let rgba = match frame.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Indexed => return Err(err("indexed PNG was not expanded")),
    };
    Ok(Icon { w: frame.width, h: frame.height, bits: 32, rgba, hot: None })
}

/// `BITMAPINFOHEADER` + 色表 + XOR 圖(由下往上)+ 1 位元 AND 遮罩。
fn dib_icon(data: &[u8]) -> Result<Icon> {
    let short = || err("the icon file is truncated");
    let u32_at = |i: usize| data.get(i..i + 4).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]])).ok_or_else(short);
    let header = u32_at(0)? as usize;
    let (w, h) = (u32_at(4)?, u32_at(8)? / 2);
    let bits = u32_at(14)? & 0xFFFF;
    if header < 40 || u32_at(16)? != 0 || !matches!(bits, 1 | 4 | 8 | 24 | 32) {
        return Err(err("this icon bitmap is not supported"));
    }
    let count = check_size(w, h)?;
    let used = u32_at(32)? as usize;
    let colors = if bits > 8 { 0 } else if used == 0 { 1 << bits } else { used.min(256) };
    let palette = data.get(header..header + colors * 4).ok_or_else(short)?;
    let stride = (w as usize * bits as usize).div_ceil(32) * 4;
    let mask_stride = (w as usize).div_ceil(32) * 4;
    let xor_at = header + colors * 4;
    let xor = data.get(xor_at..xor_at + stride * h as usize).ok_or_else(short)?;
    // 有些 32 位元圖示省略 AND 遮罩。
    let and = data.get(xor_at + xor.len()..xor_at + xor.len() + mask_stride * h as usize);
    // 32 位元圖示的 alpha 全為 0 時以 AND 遮罩決定透明。
    let has_alpha = bits == 32 && xor.chunks_exact(4).any(|p| p[3] != 0);
    let mut rgba = vec![0u8; count * 4];
    for y in 0..h as usize {
        let row = &xor[(h as usize - 1 - y) * stride..][..stride];
        for x in 0..w as usize {
            let (bgr, alpha) = match bits {
                32 => (&row[x * 4..x * 4 + 3], has_alpha.then(|| row[x * 4 + 3])),
                24 => (&row[x * 3..x * 3 + 3], None),
                _ => {
                    let per = 8 / bits as usize;
                    let index = (usize::from(row[x / per]) >> (8 - bits as usize * (x % per + 1))) & ((1 << bits) - 1);
                    (palette.get(index * 4..index * 4 + 3).ok_or_else(|| err("an icon pixel is outside the palette"))?, None)
                }
            };
            let masked = and.is_some_and(|m| m[(h as usize - 1 - y) * mask_stride + x / 8] & (0x80 >> (x % 8)) != 0);
            let a = alpha.unwrap_or(if masked { 0 } else { 255 });
            rgba[(y * w as usize + x) * 4..][..4].copy_from_slice(&[bgr[2], bgr[1], bgr[0], a]);
        }
    }
    Ok(Icon { w, h, bits, rgba, hot: None })
}

/// 每個頂層圖層一個圖示(最上層第一個);每邊最多 256 像素。
/// 圖層名稱結尾的 `hot:x,y`,沒有就是左上角。
fn hot_spot(name: &str) -> (u16, u16) {
    name.rsplit_once("hot:").and_then(|(_, v)| v.trim().split_once(',')).and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))).unwrap_or((0, 0))
}

fn save_ico(input: &SaveInput<'_>, _options: &Args) -> Result<Vec<u8>> {
    icon_file(input, &input.info.layers.iter().filter(|l| !l.floating).collect::<Vec<_>>(), false)
}

fn save_cur(input: &SaveInput<'_>, _options: &Args) -> Result<Vec<u8>> {
    icon_file(input, &input.info.layers.iter().filter(|l| !l.floating).collect::<Vec<_>>(), true)
}

fn icon_file(input: &SaveInput<'_>, layers: &[&gimp_engine::LayerInfo], cursor: bool) -> Result<Vec<u8>> {
    let mut icons = Vec::new();
    for l in layers {
        let (w, h, rgba) = to_rgba8((input.read_layer)(Some(l.id))?)?;
        if w > 256 || h > 256 {
            return Err(err("icons are limited to 256 pixels per side"));
        }
        let data = if w > 255 || h > 255 {
            let mut png = Vec::new();
            let mut encoder = png::Encoder::new(&mut png, w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().and_then(|mut wr| wr.write_image_data(&rgba)).map_err(err)?;
            png
        } else {
            let mask_stride = (w as usize).div_ceil(32) * 4;
            let mut dib = Vec::new();
            for v in [40, w, h * 2] {
                dib.extend_from_slice(&v.to_le_bytes());
            }
            dib.extend_from_slice(&[1, 0, 32, 0]);
            dib.extend_from_slice(&[0; 24]);
            for row in rgba.chunks_exact(w as usize * 4).rev() {
                row.chunks_exact(4).for_each(|p| dib.extend_from_slice(&[p[2], p[1], p[0], p[3]]));
            }
            for row in rgba.chunks_exact(w as usize * 4).rev() {
                let mut mask = vec![0u8; mask_stride];
                for (x, p) in row.chunks_exact(4).enumerate() {
                    if p[3] == 0 {
                        mask[x / 8] |= 0x80 >> (x % 8);
                    }
                }
                dib.extend_from_slice(&mask);
            }
            dib
        };
        icons.push((w, h, data, if cursor { hot_spot(&l.name) } else { (1, 32) }));
    }
    if icons.is_empty() || icons.len() > 256 {
        return Err(err("an icon file needs between 1 and 256 layers"));
    }
    let mut out = vec![0, 0, if cursor { 2 } else { 1 }, 0];
    out.extend_from_slice(&(icons.len() as u16).to_le_bytes());
    let mut offset = 6 + icons.len() * 16;
    for (w, h, data, (a, b)) in &icons {
        // 256 寫成 0。圖示放色版數與位元數,游標放熱點。
        out.extend_from_slice(&[*w as u8, *h as u8, 0, 0]);
        out.extend_from_slice(&a.to_le_bytes());
        out.extend_from_slice(&b.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += data.len();
    }
    icons.iter().for_each(|i| out.extend_from_slice(&i.2));
    Ok(out)
}

// ───────────────────────── ANI ─────────────────────────

/// `ani_load_image`:`LIST fram` 裡每個 `icon` 是一個完整的游標檔,第一格在最上面;預設速度(jiffy = 1/60 秒)寫進名稱。
fn load_ani(bytes: &[u8]) -> Result<LoadedImage> {
    let short = || err("the ANI file is truncated");
    let u32_at = |i: usize| bytes.get(i..i + 4).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]));
    let (mut at, mut rate, mut layers, mut size) = (12, 0, Vec::new(), Size { w: 1, h: 1 });
    while let (Some(id), Some(len)) = (bytes.get(at..at + 4), u32_at(at + 4)) {
        // `LIST` 只多一個型別欄,裡面的區塊照常往下讀。
        if id == b"LIST" {
            at += 12;
            continue;
        }
        let data = bytes.get(at + 8..(at + 8).saturating_add(len as usize)).ok_or_else(short)?;
        if id == b"anih" {
            rate = u32_at(at + 8 + 28).ok_or_else(short)?;
        } else if id == b"icon" {
            let image = load_ico(data)?;
            size = Size { w: size.w.max(image.size.w), h: size.h.max(image.size.h) };
            layers.extend(image.layers);
            if layers.len() > 1024 {
                return Err(err("the ANI file has too many frames"));
            }
        }
        at += 8 + len as usize + len as usize % 2;
    }
    if layers.is_empty() {
        return Err(err("the ANI file has no frames"));
    }
    // 速度 0 在 Windows 播不出來:用預設值(`ANI_DEFAULT_JIF_RATE`)。
    let ms = u64::from(if rate == 0 { 8 } else { rate.min(i32::MAX as u32 / 100) }) * 1000 / 60;
    for (n, layer) in layers.iter_mut().enumerate() {
        let hot = hot_spot(&layer.name);
        layer.name = std::format!("Cursor Frame #{} ({ms}ms) hot:{},{}", n + 1, hot.0, hot.1);
    }
    let mut out = single_layer(size, Vec::new(), true, None, None);
    out.layers = layers;
    Ok(out)
}

/// 每個圖層一格;速度取最上面圖層名稱的 `(Nms)`。
fn save_ani(input: &SaveInput<'_>, _options: &Args) -> Result<Vec<u8>> {
    let layers: Vec<_> = input.info.layers.iter().filter(|l| !l.floating).collect();
    let rate = layers.first().and_then(|l| crate::gif_format::delay_tag(&l.name)).map_or(8, |ms| ((u64::from(ms) * 60 + 500) / 1000).clamp(1, i32::MAX as u64 / 100) as u32);
    let chunk = |out: &mut Vec<u8>, id: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(id);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
    };
    let mut frames = b"fram".to_vec();
    for l in &layers {
        chunk(&mut frames, b"icon", &icon_file(input, &[l], true)?);
    }
    let count = layers.len() as u32;
    // `AniFileHeader`:大小、格數、步數、四個保留欄、速度、旗標(1 = 圖示格式)。
    let header: Vec<u8> = [36, count, count, 0, 0, 0, 0, rate, 1].iter().flat_map(|v: &u32| v.to_le_bytes()).collect();
    let mut body = b"ACON".to_vec();
    chunk(&mut body, b"anih", &header);
    chunk(&mut body, b"LIST", &frames);
    let mut out = Vec::new();
    chunk(&mut out, b"RIFF", &body);
    Ok(out)
}
