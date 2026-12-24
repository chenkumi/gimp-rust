// SPDX-License-Identifier: GPL-3.0-or-later
//! TIFF:實作 `FileFormat`。
//!
//! 行為照 GIMP `plug-ins/file-tiff/file-tiff-load.c`(`load_image`)與 `file-tiff-export.c`(`export_image`、
//! `save_layer`):每一頁是一個圖層(第一頁在最下面),名稱取 PageName,位置取 XPosition / YPosition;
//! 沒標明類型的 alpha 當作非預乘;匯出不壓縮,每個頂層圖層一頁並套用圖層遮罩。
//!
//! 未對齊:
//! - 不讀浮點與 32 位元、Lab / YCbCr、JPEG 與傳真壓縮;CMYK 開成 sRGB(見 `colormgmt::cmyk_to_srgb`),不寫 CMYK 與 BigTIFF;
//! - alpha 以外的額外通道丟棄;縮圖頁(reduced image)略過;不讀 Photoshop 的圖層資料;
//! - 匯出選項只有 `compression`(`none` / `lzw` / `packbits` / `adobe_deflate`,預設不壓縮;RGB 與灰階的 LZW、
//!   Deflate 加水平預測子 2,同 `file-tiff-export.c`),沒有 JPEG、傳真壓縮、BigTIFF、CMYK;整頁是一條 strip
//!   (GIMP 每 64 列一條);浮點文件匯出成 16 位元;不寫 EXIF、XMP、縮圖。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::command::Value;
use gimp_engine::extension::{Args, LoadedContent, LoadedImage, PixelBuffer, SaveInput};
use gimp_engine::{EngineError, FileFormat, FormatCapabilities, PixelFormat, Point, Precision, Resolution, Result, Size};

use crate::colormgmt::cmyk_to_srgb;
use crate::raster_formats::{err, orient, read_all, single_layer};

pub struct TiffFormat;

const MAX_PAGES: usize = 65_536;
/// 這裡能配置的總像素數(所有頁面合計)。
const MAX_PIXELS: u64 = 1 << 28;

mod tag {
    pub const SUBFILE_TYPE: u16 = 254;
    pub const WIDTH: u16 = 256;
    pub const HEIGHT: u16 = 257;
    pub const BITS: u16 = 258;
    pub const COMPRESSION: u16 = 259;
    pub const PHOTOMETRIC: u16 = 262;
    pub const STRIP_OFFSETS: u16 = 273;
    pub const ORIENTATION: u16 = 274;
    pub const SAMPLES: u16 = 277;
    pub const ROWS_PER_STRIP: u16 = 278;
    pub const STRIP_COUNTS: u16 = 279;
    pub const X_RESOLUTION: u16 = 282;
    pub const Y_RESOLUTION: u16 = 283;
    pub const PLANAR: u16 = 284;
    pub const PAGE_NAME: u16 = 285;
    pub const X_POSITION: u16 = 286;
    pub const Y_POSITION: u16 = 287;
    pub const RESOLUTION_UNIT: u16 = 296;
    pub const PAGE_NUMBER: u16 = 297;
    pub const PREDICTOR: u16 = 317;
    pub const COLORMAP: u16 = 320;
    pub const TILE_WIDTH: u16 = 322;
    pub const TILE_HEIGHT: u16 = 323;
    pub const TILE_OFFSETS: u16 = 324;
    pub const TILE_COUNTS: u16 = 325;
    pub const EXTRA_SAMPLES: u16 = 338;
    pub const SAMPLE_FORMAT: u16 = 339;
    pub const ICC: u16 = 34675;
}

fn bad() -> EngineError {
    err("not a valid TIFF file")
}

/// 一個欄位:型別、個數、原始位元組。
struct Field<'a> {
    kind: u16,
    data: &'a [u8],
}

struct Ifd<'a> {
    big_endian: bool,
    fields: std::collections::HashMap<u16, Field<'a>>,
}

impl Ifd<'_> {
    fn number(&self, b: &[u8]) -> u64 {
        if self.big_endian {
            b.iter().fold(0, |v, &x| v << 8 | x as u64)
        } else {
            b.iter().rev().fold(0, |v, &x| v << 8 | x as u64)
        }
    }

    /// 整數欄位(BYTE / SHORT / LONG)。
    fn list(&self, t: u16) -> Vec<u64> {
        let Some(f) = self.fields.get(&t) else { return vec![] };
        f.data.chunks_exact(type_size(f.kind).max(1)).map(|c| self.number(c)).collect()
    }

    fn get(&self, t: u16, default: u64) -> u64 {
        self.list(t).first().copied().unwrap_or(default)
    }

    fn rational(&self, t: u16) -> Option<f64> {
        let f = self.fields.get(&t)?;
        if !matches!(f.kind, 5 | 10) {
            return None;
        }
        let (n, d) = (self.number(f.data.get(..4)?), self.number(f.data.get(4..8)?));
        (d != 0).then(|| n as f64 / d as f64)
    }

    fn text(&self, t: u16) -> Option<String> {
        let data = self.fields.get(&t)?.data;
        let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
        std::str::from_utf8(&data[..end]).ok().filter(|s| !s.is_empty()).map(str::to_owned)
    }
}

fn type_size(kind: u16) -> usize {
    match kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        5 | 10 | 12 | 16..=18 => 8,
        _ => 0,
    }
}

fn directories(bytes: &[u8]) -> Result<Vec<Ifd<'_>>> {
    let big_endian = match bytes.get(..2) {
        Some(b"II") => false,
        Some(b"MM") => true,
        _ => return Err(bad()),
    };
    let probe = Ifd { big_endian, fields: Default::default() };
    let at = |i: usize, n: usize| bytes.get(i..i.saturating_add(n)).map(|b| probe.number(b));
    // BigTIFF(43)的位置與個數是 8 位元組。
    let big = match at(2, 2) {
        Some(42) => false,
        Some(43) if at(4, 2) == Some(8) => true,
        _ => return Err(bad()),
    };
    // (IFD 個數欄寬, 欄位大小, 位置欄寬)
    let (head, entry, word) = if big { (8, 20, 8) } else { (2, 12, 4) };
    let mut next = at(if big { 8 } else { 4 }, word).ok_or_else(bad)? as usize;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    while next != 0 && out.len() < MAX_PAGES && seen.insert(next) {
        let Some(count) = at(next, head) else { break };
        // 個數不可能比檔案放得下的多。
        let count = count.min((bytes.len() / entry) as u64) as usize;
        let mut ifd = Ifd { big_endian, fields: Default::default() };
        for i in 0..count {
            let e = next.saturating_add(head + i * entry);
            let (Some(t), Some(kind), Some(n)) = (at(e, 2), at(e.saturating_add(2), 2), at(e.saturating_add(4), word)) else { break };
            let len = type_size(kind as u16).saturating_mul(n as usize);
            let value = e.saturating_add(4 + word);
            let from = if len <= word { Some(value) } else { at(value, word).map(|v| v as usize) };
            if let Some(data) = from.and_then(|f| bytes.get(f..f.saturating_add(len))) {
                ifd.fields.insert(t as u16, Field { kind: kind as u16, data });
            }
        }
        next = at(next.saturating_add(head + count * entry), word).unwrap_or(0) as usize;
        out.push(ifd);
    }
    if out.is_empty() {
        return Err(bad());
    }
    Ok(out)
}

/// 一條 strip 或一個 tile 解壓縮;失敗或太短的部分補 0。
fn unpack(src: &[u8], compression: u64, len: usize) -> Result<Vec<u8>> {
    let mut out = match compression {
        1 => src[..src.len().min(len)].to_vec(),
        5 => {
            let mut out = vec![0u8; len];
            let mut d = weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
            let (mut read, mut written) = (0, 0);
            // 解碼器可能分段輸出;沒有進展(結束或資料壞掉)就停。
            while written < len {
                let r = d.decode_bytes(&src[read..], &mut out[written..]);
                read += r.consumed_in;
                written += r.consumed_out;
                if !matches!(r.status, Ok(weezl::LzwStatus::Ok)) || (r.consumed_in == 0 && r.consumed_out == 0) {
                    break;
                }
            }
            out.truncate(written);
            out
        }
        8 | 32946 => {
            let mut out = Vec::new();
            // 壞掉的資料保留解得出來的部分。
            let _ = flate2::read::ZlibDecoder::new(src).take(len as u64).read_to_end(&mut out);
            out
        }
        32773 => {
            let (mut out, mut i) = (Vec::with_capacity(len), 0);
            while i < src.len() && out.len() < len {
                let n = src[i] as i8;
                i += 1;
                if n >= 0 {
                    let end = (i + n as usize + 1).min(src.len());
                    out.extend_from_slice(&src[i..end]);
                    i = end;
                } else if n != -128 {
                    let Some(&v) = src.get(i) else { break };
                    out.resize(out.len() + (1 - n as isize) as usize, v);
                    i += 1;
                }
            }
            out
        }
        _ => return Err(err("unsupported compression in TIFF file")),
    };
    out.resize(len, 0);
    Ok(out)
}

struct Page {
    size: Size,
    /// 非預乘 RGBA,`deep` 時每通道是小端 `u16`。
    rgba: Vec<u8>,
    deep: bool,
    gray: bool,
    alpha: bool,
    colormap: Option<Vec<[u8; 3]>>,
    name: Option<String>,
    position: (i64, i64),
}

fn page(bytes: &[u8], ifd: &Ifd<'_>) -> Result<Page> {
    let (w, h) = (ifd.get(tag::WIDTH, 0), ifd.get(tag::HEIGHT, 0));
    if w == 0 || h == 0 || w > 524_288 || h > 524_288 || w * h > MAX_PIXELS {
        return Err(bad());
    }
    let (w, h) = (w as usize, h as usize);
    let bps = ifd.get(tag::BITS, 1) as usize;
    let spp = ifd.get(tag::SAMPLES, 1) as usize;
    let photometric = ifd.get(tag::PHOTOMETRIC, if spp >= 3 { 2 } else { 1 });
    let compression = ifd.get(tag::COMPRESSION, 1);
    let planar = ifd.get(tag::PLANAR, 1) == 2;
    let predictor = ifd.get(tag::PREDICTOR, 1);
    let colors = match photometric {
        0 | 1 | 3 => 1,
        2 => 3,
        5 if matches!(bps, 8 | 16) => 4,
        _ => return Err(err("this TIFF color model is not supported")),
    };
    if !matches!(bps, 1 | 2 | 4 | 8 | 16) || ifd.get(tag::SAMPLE_FORMAT, 1) != 1 || spp < colors || spp > 64 {
        return Err(err("this TIFF sample layout is not supported"));
    }
    // 第一個額外通道是 alpha(1 = 預乘;0 未指定與缺欄位都當非預乘)。
    let alpha = spp > colors;
    let premultiplied = alpha && ifd.list(tag::EXTRA_SAMPLES).first() == Some(&1);

    let tiled = ifd.fields.contains_key(&tag::TILE_OFFSETS);
    let (cw, ch) = if tiled {
        (ifd.get(tag::TILE_WIDTH, 0) as usize, ifd.get(tag::TILE_HEIGHT, 0) as usize)
    } else {
        (w, (ifd.get(tag::ROWS_PER_STRIP, h as u64) as usize).min(h))
    };
    if cw == 0 || ch == 0 || cw > 65_536.max(w) || ch > 65_536.max(h) {
        return Err(bad());
    }
    let (offsets, counts) = if tiled {
        (ifd.list(tag::TILE_OFFSETS), ifd.list(tag::TILE_COUNTS))
    } else {
        (ifd.list(tag::STRIP_OFFSETS), ifd.list(tag::STRIP_COUNTS))
    };
    let planes = if planar { spp } else { 1 };
    let per_pixel = if planar { 1 } else { spp };
    let row_bytes = (cw * per_pixel * bps).div_ceil(8);
    let across = w.div_ceil(cw);
    let chunks = across * h.div_ceil(ch);

    let mut samples = vec![0u16; w * h * spp];
    for plane in 0..planes {
        for i in 0..chunks {
            let n = plane * chunks + i;
            let (Some(&offset), Some(&count)) = (offsets.get(n), counts.get(n)) else { continue };
            let src = bytes.get(offset as usize..).unwrap_or(&[]);
            let src = &src[..src.len().min(count as usize)];
            let (left, top) = (i % across * cw, i / across * ch);
            // 最後一條 strip 只有剩下的列;tile 一律是完整大小。
            let rows = if tiled { ch } else { ch.min(h - top) };
            let data = unpack(src, compression, row_bytes * rows)?;
            for y in 0..rows.min(h - top) {
                let row = &data[y * row_bytes..(y + 1) * row_bytes];
                let mut line: Vec<u16> = match bps {
                    16 => row.chunks_exact(2).map(|b| if ifd.big_endian { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) }).collect(),
                    8 => row.iter().map(|&b| b as u16).collect(),
                    _ => (0..cw * per_pixel).map(|s| ((row[s * bps / 8] >> (8 - bps - s * bps % 8)) as u16) & ((1 << bps) - 1)).collect(),
                };
                if predictor == 2 {
                    let mask = if bps == 16 { u16::MAX } else { (1u16 << bps) - 1 };
                    for s in per_pixel..line.len() {
                        line[s] = line[s].wrapping_add(line[s - per_pixel]) & mask;
                    }
                }
                for x in 0..cw.min(w - left) {
                    let at = ((top + y) * w + left + x) * spp;
                    if planar {
                        samples[at + plane] = line[x];
                    } else {
                        samples[at..at + spp].copy_from_slice(&line[x * spp..(x + 1) * spp]);
                    }
                }
            }
        }
    }

    let deep = bps == 16 && photometric != 3;
    let max = ((1u32 << bps) - 1) as u32;
    let top = if deep { 65535u32 } else { 255 };
    let scale = |v: u16| (v as u32 * top + max / 2) / max;
    // 1 位元黑白與色表影像開成索引色(同 GIMP)。
    let colormap: Option<Vec<[u8; 3]>> = if photometric == 3 {
        let map = ifd.list(tag::COLORMAP);
        let n = 1usize << bps.min(8);
        if bps > 8 || map.len() < 3 * n {
            return Err(err("the TIFF colormap is missing"));
        }
        Some((0..n).map(|i| [(map[i] / 257) as u8, (map[n + i] / 257) as u8, (map[2 * n + i] / 257) as u8]).collect())
    } else if bps == 1 && colors == 1 {
        Some(vec![[0; 3], [255; 3]])
    } else {
        None
    };
    let gray = colors == 1 && colormap.is_none();
    // CMYK:0 = 沒有墨,先整頁轉成 sRGB(16 位元),下面當 RGB 用。
    let cmyk = (photometric == 5).then(|| {
        let full = |v: u16| if bps == 16 { v } else { v * 257 };
        let ink: Vec<[u16; 4]> = samples.chunks_exact(spp).map(|p| std::array::from_fn(|k| full(p[k]))).collect();
        cmyk_to_srgb(&ink, ifd.fields.get(&tag::ICC).map(|f| f.data))
    });
    let unit = if deep { 8 } else { 4 };
    let mut rgba = vec![0u8; w * h * unit];
    for (i, (p, out)) in samples.chunks_exact(spp).zip(rgba.chunks_exact_mut(unit)).enumerate() {
        let a = if alpha { scale(p[colors]) } else { top };
        let c = match photometric {
            3 => colormap.as_ref().map_or([0; 3], |m| m[p[0] as usize].map(u32::from)),
            2 => [scale(p[0]), scale(p[1]), scale(p[2])],
            0 => [top - scale(p[0]); 3],
            5 => cmyk.as_ref().map_or([0; 3], |c| c[i].map(|v| (v as u32 * top + 32767) / 65535)),
            _ => [scale(p[0]); 3],
        };
        let c = if premultiplied { c.map(|v| if a == 0 { 0 } else { ((v * top + a / 2) / a).min(top) }) } else { c };
        for (i, v) in c.into_iter().chain([a]).enumerate() {
            if deep {
                out[i * 2..i * 2 + 2].copy_from_slice(&(v as u16).to_le_bytes());
            } else {
                out[i] = v as u8;
            }
        }
    }

    let turn = ifd.get(tag::ORIENTATION, 1) as u16;
    let (w, h, rgba) = orient(w as u32, h as u32, rgba, turn);
    // 位置以解析度的單位記錄。
    let position = |t: u16, res: u16| match (ifd.rational(t), ifd.rational(res)) {
        (Some(p), Some(r)) => (p * r).round().clamp(-524_288.0, 524_288.0) as i64,
        _ => 0,
    };
    Ok(Page {
        size: Size { w, h },
        rgba,
        deep,
        gray,
        alpha,
        colormap,
        name: ifd.text(tag::PAGE_NAME),
        position: (position(tag::X_POSITION, tag::X_RESOLUTION), position(tag::Y_POSITION, tag::Y_RESOLUTION)),
    })
}

fn decode(bytes: &[u8]) -> Result<LoadedImage> {
    let mut ifds = directories(bytes)?;
    // 縮圖頁(FILETYPE_REDUCEDIMAGE)略過,除非整個檔案只有它。
    if ifds.iter().any(|i| i.get(tag::SUBFILE_TYPE, 0) & 1 == 0) {
        ifds.retain(|i| i.get(tag::SUBFILE_TYPE, 0) & 1 == 0);
    }
    let mut pages = Vec::new();
    let mut total = 0u64;
    for ifd in &ifds {
        let p = page(bytes, ifd)?;
        total += p.size.w as u64 * p.size.h as u64;
        if total > MAX_PIXELS {
            return Err(err("the TIFF file is too large"));
        }
        pages.push(p);
    }
    let first = &ifds[0];
    let unit = first.get(tag::RESOLUTION_UNIT, 2);
    let per_inch = if unit == 3 { 2.54 } else { 1.0 };
    let resolution = (unit != 1)
        .then(|| Some(Resolution { x: first.rational(tag::X_RESOLUTION)? * per_inch, y: first.rational(tag::Y_RESOLUTION)? * per_inch }))
        .flatten()
        .filter(|r| r.x > 0.0 && r.y > 0.0);
    // CMYK 描述檔不能留在轉成 RGB 的影像上。
    let icc = first.fields.get(&tag::ICC).filter(|_| first.get(tag::PHOTOMETRIC, 0) != 5).map(|f| f.data.to_vec());

    // 畫布包住所有頁面;負的位置整體平移回來。
    let left = pages.iter().map(|p| p.position.0).min().unwrap_or(0).min(0);
    let top = pages.iter().map(|p| p.position.1).min().unwrap_or(0).min(0);
    let width = pages.iter().map(|p| p.position.0 - left + p.size.w as i64).max().unwrap_or(1) as u32;
    let height = pages.iter().map(|p| p.position.1 - top + p.size.h as i64).max().unwrap_or(1) as u32;

    let deep = pages.iter().any(|p| p.deep);
    let gray = pages.iter().all(|p| p.gray);
    let colormap = pages[0].colormap.clone().filter(|_| pages.iter().all(|p| p.colormap == pages[0].colormap));
    let format = match (deep, gray) {
        (false, false) => PixelFormat::RGBA8,
        (true, false) => PixelFormat::RGBA16,
        (false, true) => PixelFormat::GRAY_A8,
        (true, true) => PixelFormat::GRAY_A16,
    };

    let mut layers = Vec::new();
    for (n, p) in pages.into_iter().enumerate() {
        let data = if deep && !p.deep { p.rgba.iter().flat_map(|&v| (v as u16 * 257).to_le_bytes()).collect() } else { p.rgba };
        let mut layer = single_layer(p.size, data, p.alpha, None, None).layers.remove(0);
        layer.name = p.name.unwrap_or_else(|| if n == 0 { "Background".into() } else { format!("Page {n}") });
        layer.offset = Point { x: (p.position.0 - left) as i32, y: (p.position.1 - top) as i32 };
        if let LoadedContent::Raster(buffer) = &mut layer.content {
            buffer.format = format;
        }
        layers.push(layer);
    }
    // 第一頁在最下面;圖層清單由上到下。
    layers.reverse();

    let mut image = single_layer(Size { w: width, h: height }, vec![], false, icc, resolution);
    image.format = format;
    image.colormap = colormap;
    image.layers = layers;
    Ok(image)
}

/// 匯出的一頁。
struct Out {
    size: Size,
    /// 非預乘 RGBA,`deep` 時每通道是小端 `u16`。
    rgba: Vec<u8>,
    name: String,
    offset: Point,
    alpha: bool,
}

struct Common<'a> {
    deep: bool,
    gray: bool,
    colormap: Option<&'a [[u8; 3]]>,
    resolution: Resolution,
    icc: Option<&'a [u8]>,
    /// TIFF 的壓縮代號:1 不壓縮、5 LZW、8 Deflate、32773 Pack Bits。
    compression: u16,
}

/// Pack Bits:一列一列壓,重複三個以上才用重複段。
fn packbits(row: &[u8], out: &mut Vec<u8>) {
    let run = |i: usize| row[i..].iter().take(128).take_while(|&&b| b == row[i]).count();
    let mut i = 0;
    while i < row.len() {
        let n = run(i);
        if n >= 3 {
            out.push((1 - n as isize) as u8);
            out.push(row[i]);
            i += n;
        } else {
            let start = i;
            while i < row.len() && i - start < 128 && run(i) < 3 {
                i += 1;
            }
            out.push((i - start - 1) as u8);
            out.extend_from_slice(&row[start..i]);
        }
    }
}

/// 水平預測子:每個取樣減掉左邊像素的同一個通道。
fn difference(data: &mut [u8], row: usize, channels: usize, sample: usize) {
    for line in data.chunks_exact_mut(row) {
        for i in (channels..row / sample).rev() {
            if sample == 2 {
                let at = |line: &[u8], i: usize| u16::from_le_bytes([line[i * 2], line[i * 2 + 1]]);
                let v = at(line, i).wrapping_sub(at(line, i - channels));
                line[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
            } else {
                line[i] = line[i].wrapping_sub(line[i - channels]);
            }
        }
    }
}

fn pack(mut data: Vec<u8>, compression: u16, row: usize) -> Vec<u8> {
    match compression {
        5 => weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8).encode(&data).unwrap_or_default(),
        8 => {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            let _ = z.write_all(&data);
            z.finish().unwrap_or_default()
        }
        32773 => {
            let mut out = Vec::new();
            data.chunks(row).for_each(|line| packbits(line, &mut out));
            out
        }
        _ => std::mem::take(&mut data),
    }
}

fn encode(pages: &[Out], c: &Common<'_>) -> Vec<u8> {
    let mut out = b"II\x2a\0\0\0\0\0".to_vec();
    // 目前要填「下一個 IFD 位置」的地方。
    let mut link = 4;
    for (n, p) in pages.iter().enumerate() {
        let channels = if c.colormap.is_some() { 1 } else if c.gray { 1 + p.alpha as usize } else { 3 + p.alpha as usize };
        let sample = if c.deep { 2 } else { 1 };
        let strip = out.len() as u32;
        let mut data = Vec::new();
        for px in p.rgba.chunks_exact(4 * sample) {
            match c.colormap {
                Some(map) => data.push(map.iter().position(|e| e[..] == px[..3]).unwrap_or(0) as u8),
                None => {
                    let color = if c.gray { 1 } else { 3 };
                    data.extend_from_slice(&px[..color * sample]);
                    if p.alpha {
                        data.extend_from_slice(&px[3 * sample..]);
                    }
                }
            }
        }
        let row = (p.size.w as usize * channels * if c.colormap.is_some() { 1 } else { sample }).max(1);
        let predictor = matches!(c.compression, 5 | 8) && c.colormap.is_none();
        if predictor {
            difference(&mut data, row, channels, sample);
        }
        out.extend_from_slice(&pack(data, c.compression, row));
        let count = out.len() as u32 - strip;
        let bits = if c.deep { 16u16 } else { 8 };
        let short = |v: &[u16]| (3u16, v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>());
        let long = |v: u32| (4u16, 1, v.to_le_bytes().to_vec());
        let ratio = |v: f64| {
            let (n, d) = ((v * 1000.0).round().clamp(0.0, u32::MAX as f64) as u32, 1000u32);
            (5u16, 1, [n.to_le_bytes(), d.to_le_bytes()].concat())
        };
        let mut fields: Vec<(u16, (u16, usize, Vec<u8>))> = Vec::new();
        if pages.len() > 1 {
            fields.push((tag::SUBFILE_TYPE, long(2)));
        }
        fields.push((tag::WIDTH, long(p.size.w)));
        fields.push((tag::HEIGHT, long(p.size.h)));
        fields.push((tag::BITS, short(&vec![bits; channels])));
        fields.push((tag::COMPRESSION, short(&[c.compression])));
        if predictor {
            fields.push((tag::PREDICTOR, short(&[2])));
        }
        let photometric = if c.colormap.is_some() { 3 } else if c.gray { 1 } else { 2 };
        fields.push((tag::PHOTOMETRIC, short(&[photometric])));
        fields.push((tag::STRIP_OFFSETS, long(strip)));
        fields.push((tag::ORIENTATION, short(&[1])));
        fields.push((tag::SAMPLES, short(&[channels as u16])));
        fields.push((tag::ROWS_PER_STRIP, long(p.size.h)));
        fields.push((tag::STRIP_COUNTS, long(count)));
        fields.push((tag::X_RESOLUTION, ratio(c.resolution.x)));
        fields.push((tag::Y_RESOLUTION, ratio(c.resolution.y)));
        fields.push((tag::PLANAR, short(&[1])));
        let mut name = p.name.replace('\0', "").into_bytes();
        name.push(0);
        fields.push((tag::PAGE_NAME, (2, name.len(), name)));
        // TIFF 的位置是非負的有理數。
        if p.offset.x > 0 || p.offset.y > 0 {
            fields.push((tag::X_POSITION, ratio(p.offset.x.max(0) as f64 / c.resolution.x)));
            fields.push((tag::Y_POSITION, ratio(p.offset.y.max(0) as f64 / c.resolution.y)));
        }
        fields.push((tag::RESOLUTION_UNIT, short(&[2])));
        if pages.len() > 1 {
            fields.push((tag::PAGE_NUMBER, short(&[n as u16, pages.len() as u16])));
        }
        if let Some(map) = c.colormap {
            let n = 256;
            let values: Vec<u16> = (0..3).flat_map(|k| (0..n).map(move |i| map.get(i).map_or(0, |e| e[k] as u16 * 257))).collect();
            fields.push((tag::COLORMAP, short(&values)));
        }
        if p.alpha && c.colormap.is_none() {
            fields.push((tag::EXTRA_SAMPLES, short(&[2])));
        }
        if let Some(icc) = c.icc {
            fields.push((tag::ICC, (7, icc.len(), icc.to_vec())));
        }
        // 超過 4 位元組的值放在 IFD 前面。
        let entries: Vec<(u16, u16, usize, [u8; 4])> = fields
            .into_iter()
            .map(|(t, (kind, n, data))| {
                let mut value = [0u8; 4];
                if data.len() <= 4 {
                    value[..data.len()].copy_from_slice(&data);
                } else {
                    out.resize(out.len().next_multiple_of(2), 0);
                    value = (out.len() as u32).to_le_bytes();
                    out.extend_from_slice(&data);
                }
                (t, kind, n, value)
            })
            .collect();
        out.resize(out.len().next_multiple_of(2), 0);
        let at = out.len() as u32;
        out[link..link + 4].copy_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (t, kind, n, value) in entries {
            out.extend_from_slice(&t.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&(n as u32).to_le_bytes());
            out.extend_from_slice(&value);
        }
        link = out.len();
        out.extend_from_slice(&[0; 4]);
    }
    out
}

/// 換成匯出用的 8 或 16 位元非預乘 RGBA(浮點是線性值,先編成 sRGB)。
fn integer_rgba(p: PixelBuffer) -> Result<Vec<u8>> {
    Ok(match p.format.precision {
        Precision::U8 | Precision::U16 => p.data,
        _ if p.format.is_float() => p
            .data
            .chunks_exact(16)
            .flat_map(|px| {
                let f = |c: usize| f32::from_le_bytes([px[c * 4], px[c * 4 + 1], px[c * 4 + 2], px[c * 4 + 3]]);
                let e = |v: f32| ((v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_le_bytes();
                [e(crate::fcomp::encode(f(0))), e(crate::fcomp::encode(f(1))), e(crate::fcomp::encode(f(2))), e(f(3))].concat()
            })
            .collect(),
        _ => return Err(err("this precision cannot be exported")),
    })
}

impl FileFormat for TiffFormat {
    fn name(&self) -> &str {
        "tiff"
    }

    fn extensions(&self) -> &[&str] {
        &["tif", "tiff"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"II\x2a\0") || header.starts_with(b"MM\0\x2a")
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities { color_profiles: true, high_precision: true, layers: true, ..Default::default() }
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        decode(&read_all(source)?)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let info = input.info;
        let mut pages = Vec::new();
        let mut deep = false;
        if info.layers.len() > 1 {
            // 一個頂層圖層一頁,最下面的先寫。
            for l in info.layers.iter().rev().filter(|l| !l.floating) {
                let pixels = (input.read_layer)(Some(l.id))?;
                let size = pixels.size;
                deep |= pixels.format.precision != Precision::U8;
                let mut rgba = integer_rgba(pixels)?;
                let mask = if l.has_mask && l.mask_apply { (input.read_mask)(l.id)? } else { None };
                let has_mask = mask.is_some();
                if let Some(mask) = mask {
                    let unit = rgba.len() / mask.data.len().max(1);
                    for (px, &m) in rgba.chunks_exact_mut(unit).zip(&mask.data) {
                        if unit == 8 {
                            let a = u16::from_le_bytes([px[6], px[7]]) as u32;
                            px[6..8].copy_from_slice(&(((a * m as u32 + 127) / 255) as u16).to_le_bytes());
                        } else {
                            px[3] = ((px[3] as u32 * m as u32 + 127) / 255) as u8;
                        }
                    }
                }
                pages.push(Out { size, rgba, name: l.name.clone(), offset: l.offset, alpha: l.has_alpha || has_mask });
            }
        } else {
            let pixels = (input.read_layer)(None)?;
            let size = pixels.size;
            deep = pixels.format.precision != Precision::U8;
            let name = info.layers.first().map_or_else(String::new, |l| l.name.clone());
            let alpha = !(info.layers.len() == 1 && !info.layers[0].has_alpha);
            pages.push(Out { size, rgba: integer_rgba(pixels)?, name, offset: Point { x: 0, y: 0 }, alpha });
        }
        let common = Common {
            deep,
            gray: info.format.is_gray(),
            colormap: info.colormap.as_deref(),
            resolution: info.resolution,
            icc: info.icc_profile.as_deref().map(Vec::as_slice),
            compression: match options.get("compression") {
                Some(Value::String(s)) if s == "lzw" => 5,
                Some(Value::String(s)) if s == "packbits" => 32773,
                Some(Value::String(s)) if s == "adobe_deflate" => 8,
                _ => 1,
            },
        };
        sink.write_all(&encode(&pages, &common))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raster(image: &LoadedImage, i: usize) -> &[u8] {
        match &image.layers[i].content {
            LoadedContent::Raster(b) => &b.data,
            _ => panic!("expected a raster layer"),
        }
    }

    #[test]
    fn pages_become_layers_with_their_names_and_offsets() {
        let bottom = Out { size: Size { w: 2, h: 1 }, rgba: vec![1, 2, 3, 255, 4, 5, 6, 128], name: "low".into(), offset: Point { x: 0, y: 0 }, alpha: true };
        let top = Out { size: Size { w: 1, h: 1 }, rgba: vec![7, 8, 9, 255], name: "high".into(), offset: Point { x: 3, y: 2 }, alpha: false };
        let c = Common { deep: false, gray: false, colormap: None, resolution: Resolution { x: 300.0, y: 300.0 }, icc: None, compression: 1 };
        let image = decode(&encode(&[bottom, top], &c)).unwrap();
        assert_eq!((image.size.w, image.size.h), (4, 3));
        assert_eq!((image.layers[0].name.as_str(), image.layers[1].name.as_str()), ("high", "low"));
        assert_eq!(image.layers[0].offset, Point { x: 3, y: 2 });
        assert_eq!(raster(&image, 1), [1, 2, 3, 255, 4, 5, 6, 128]);
        assert!(!image.layers[0].has_alpha);
    }

    #[test]
    fn packbits_and_premultiplied_alpha_are_undone() {
        // PackBits:`254 9` = 三個 9;`1 5 6` = 照抄兩個位元組。
        assert_eq!(unpack(&[254, 9, 1, 5, 6], 32773, 5).unwrap(), [9, 9, 9, 5, 6]);
        let c = Common { deep: false, gray: false, colormap: None, resolution: Resolution { x: 300.0, y: 300.0 }, icc: None, compression: 1 };
        let p = Out { size: Size { w: 1, h: 1 }, rgba: vec![64, 32, 0, 128], name: "a".into(), offset: Point { x: 0, y: 0 }, alpha: true };
        let mut file = encode(&[p], &c);
        // 把 ExtraSamples 從非預乘(2)改成預乘(1)。
        let at = file.windows(10).position(|w| w == [82, 1, 3, 0, 1, 0, 0, 0, 2, 0]).unwrap();
        file[at + 8] = 1;
        assert_eq!(raster(&decode(&file).unwrap(), 0), [128, 64, 0, 128]);
    }

    #[test]
    fn compressed_pages_read_back_the_same() {
        let rgba: Vec<u8> = (0..64u32 * 3).flat_map(|i| [(i % 7) as u8, (i / 64) as u8, 9, 255]).collect();
        for (compression, deep) in [(5, false), (8, false), (32773, false), (5, true)] {
            let data = if deep { rgba.iter().flat_map(|&v| [v, v]).collect() } else { rgba.clone() };
            let page = Out { size: Size { w: 64, h: 3 }, rgba: data.clone(), name: "a".into(), offset: Point { x: 0, y: 0 }, alpha: true };
            let c = Common { deep, gray: false, colormap: None, resolution: Resolution { x: 72.0, y: 72.0 }, icc: None, compression };
            assert_eq!(raster(&decode(&encode(&[page], &c)).unwrap(), 0), &data[..], "compression {compression}");
        }
    }

    #[test]
    fn a_bigtiff_cmyk_page_opens_as_rgb() {
        let mut f = b"II\x2b\0\x08\0\0\0".to_vec();
        f.extend(24u64.to_le_bytes());
        // 兩個像素:沒有墨、滿的青墨。
        f.extend([0, 0, 0, 0, 255, 0, 0, 0]);
        let fields: [(u16, u64); 6] = [(tag::WIDTH, 2), (tag::HEIGHT, 1), (tag::BITS, 8), (tag::PHOTOMETRIC, 5), (tag::STRIP_OFFSETS, 16), (tag::SAMPLES, 4)];
        f.extend((fields.len() as u64 + 1).to_le_bytes());
        for (t, v) in fields.into_iter().chain([(tag::STRIP_COUNTS, 8)]) {
            f.extend(t.to_le_bytes());
            f.extend(3u16.to_le_bytes());
            f.extend(1u64.to_le_bytes());
            f.extend(v.to_le_bytes());
        }
        f.extend(0u64.to_le_bytes());
        assert_eq!(raster(&decode(&f).unwrap(), 0), &[255, 255, 255, 255, 0, 255, 255, 255]);
    }
}
