// SPDX-License-Identifier: GPL-3.0-or-later
//! TIFF:實作 `FileFormat`。
//!
//! 行為照 GIMP `plug-ins/file-tiff/file-tiff-load.c`(`load_image`)與 `file-tiff-export.c`(`export_image`、
//! `save_layer`):每一頁是一個圖層(第一頁在最下面),名稱取 PageName,位置取 XPosition / YPosition;
//! 沒標明類型的 alpha 當作非預乘;匯出不壓縮,每個頂層圖層一頁並套用圖層遮罩。
//!
//! 未對齊:
//! - 浮點(16 / 32 / 64 位元,預測子 1、2、3;64 位元不支援 2)與 32 位元整數開成對應的精度;沒有線性描述檔的當作 sRGB
//!   編碼值(同 GIMP)。灰階浮點在記憶體裡是 RGBA;
//! - JPEG(新式,壓縮 7;YCbCr 只在這種壓縮下讀)與傳真壓縮(Modified Huffman、CCITT T.4 一維與二維、T.6)可讀;
//!   舊式 JPEG(6)只讀整張圖一個串流的寫法;不讀 Lab;CMYK 開成 sRGB(見 `colormgmt::cmyk_to_srgb`),寫 CMYK 只用反向的簡式(不用 CMYK 描述檔);
//! - alpha 以外的額外通道丟棄;縮圖頁(reduced image)略過;不讀 Photoshop 的圖層資料;
//! - 匯出選項是 `compression`(`none` / `lzw` / `packbits` / `adobe_deflate` / `jpeg`,預設不壓縮)與 `bigtiff`(RGB 與灰階的 LZW、
//!   Deflate 加水平預測子 2,同 `file-tiff-export.c`),JPEG 只收 8 位元、沒有 alpha 的灰階與
//!   RGB(GIMP 也能寫含 alpha 的),品質固定 75;沒有傳真壓縮與 CMYK;整頁是一條 strip
//!   (GIMP 每 64 列一條);浮點與 32 位元文件照原精度寫出,不加預測子,沒有線性描述檔時寫 sRGB 編碼值(GIMP 依文件是否線性,
//!   並嵌入線性描述檔);EXIF、XMP、IPTC 寫在第一頁(`exif.rs`),不寫縮圖。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::command::Value;
use gimp_engine::extension::{Args, LoadedContent, LoadedImage, PixelBuffer, SaveInput};
use gimp_engine::{EngineError, FileFormat, FormatCapabilities, PixelFormat, Point, Precision, Resolution, Result, Size};

use crate::colormgmt::cmyk_to_srgb;
use crate::raster_formats::{err, orient, read_all, single_layer};

pub struct TiffFormat;

/// GIMP(libtiff)的 JPEG 壓縮預設品質。
const JPEG_QUALITY: u8 = 75;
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
    pub const FILL_ORDER: u16 = 266;
    pub const T4_OPTIONS: u16 = 292;
    pub const JPEG_TABLES: u16 = 347;
    pub const JPEG_INTERCHANGE: u16 = 513;
    pub const JPEG_INTERCHANGE_LENGTH: u16 = 514;
    pub const YCBCR_SUBSAMPLING: u16 = 530;
    pub const ICC: u16 = 34675;
    pub const XMP: u16 = 700;
    pub const IPTC: u16 = 33723;
    pub const PHOTOSHOP: u16 = 34377;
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

/// 依位元位置讀 strip(MSB 在前);超出結尾讀到 0。
struct FaxBits<'a> {
    data: &'a [u8],
    at: usize,
}

impl fax::BitReader for FaxBits<'_> {
    type Error = ();

    fn peek(&self, bits: u8) -> Option<u16> {
        if self.at >= self.data.len() * 8 {
            return None;
        }
        Some((self.at..self.at + bits as usize).fold(0, |v, i| v << 1 | (self.data.get(i / 8).map_or(0, |b| b >> (7 - i % 8) & 1)) as u16))
    }

    fn consume(&mut self, bits: u8) -> std::result::Result<(), ()> {
        self.at += bits as usize;
        Ok(())
    }

    fn bits_to_byte_boundary(&self) -> u8 {
        ((8 - self.at % 8) % 8) as u8
    }
}

/// 一段同色的長度:任意個補充碼(≥ 64)接一個終止碼(T.4)。
fn fax_run(bits: &mut FaxBits<'_>, black: bool) -> Option<usize> {
    let mut sum = 0;
    loop {
        let n = if black { fax::maps::black::decode(bits)? } else { fax::maps::white::decode(bits)? } as usize;
        sum += n;
        if n < 64 {
            return Some(sum);
        }
    }
}

/// 一列的變色位置(白→黑、黑→白交替)。`reference` 是上一列的,`None` = 一維編碼。
fn fax_line(bits: &mut FaxBits<'_>, width: usize, reference: Option<&[usize]>) -> Option<Vec<usize>> {
    use fax::maps::Mode;
    let mut out = Vec::new();
    let (mut a0, mut black, mut first) = (0usize, false, true);
    while a0 < width {
        let mode = match reference {
            Some(_) => fax::maps::mode::decode(bits)?,
            None => {
                a0 += fax_run(bits, black)?;
                out.push(a0.min(width));
                black = !black;
                continue;
            }
        };
        // b1:參考列上在 a0 右邊、變成和目前顏色相反的第一個位置;b2:它的下一個。
        let reference = reference.expect("two-dimensional");
        let mut i = usize::from(black);
        while i < reference.len() && (reference[i] < a0 || (reference[i] == a0 && !first)) {
            i += 2;
        }
        let b1 = reference.get(i).copied().unwrap_or(width);
        match mode {
            Mode::Pass => a0 = reference.get(i + 1).copied().unwrap_or(width),
            Mode::Vertical(delta) => {
                a0 = usize::try_from(b1 as isize + delta as isize).ok()?;
                out.push(a0.min(width));
                black = !black;
            }
            Mode::Horizontal => {
                for colour in [black, !black] {
                    a0 += fax_run(bits, colour)?;
                    out.push(a0.min(width));
                }
            }
            _ => return None,
        }
        first = false;
    }
    Some(out)
}

/// 一列怎麼排在 strip 裡。
#[derive(Clone, Copy, PartialEq)]
enum FaxRows {
    /// Modified Huffman(TIFF 壓縮 2):一維、沒有 EOL、列尾對齊位元組。
    Huffman,
    /// Group 3:EOL、內容(一維)。
    Group3,
    /// Group 3 且 T4Options 開了二維:EOL、一個指明一維 / 二維的位元、內容。
    Group3TwoDimensional,
}

/// T.4 的三種排法(T.6 走 [`unfax`])。壞掉的資料保留解得出來的列。
fn unfax_rows(src: &[u8], layout: FaxRows, width: usize, rows: usize, lsb_first: bool) -> Vec<u8> {
    let data: Vec<u8> = src.iter().map(|&b| if lsb_first { b.reverse_bits() } else { b }).collect();
    let mut bits = FaxBits { data: &data, at: 0 };
    let row_bytes = width.div_ceil(8);
    let mut out = vec![0u8; row_bytes * rows];
    let mut reference: Vec<usize> = Vec::new();
    for y in 0..rows {
        let line = if layout != FaxRows::Huffman {
            // EOL 前面可能有補零(T4Options 的 fill bits)。
            while fax::BitReader::peek(&bits, 12) == Some(0) {
                bits.at += 1;
            }
            if fax::BitReader::peek(&bits, 12) != Some(1) {
                break;
            }
            bits.at += 12;
            let one = layout == FaxRows::Group3 || {
                bits.at += 1;
                fax::BitReader::peek(&FaxBits { data: bits.data, at: bits.at - 1 }, 1) == Some(1)
            };
            fax_line(&mut bits, width, (!one).then_some(&reference[..]))
        } else {
            let line = fax_line(&mut bits, width, None);
            bits.at = bits.at.next_multiple_of(8);
            line
        };
        let Some(line) = line else { break };
        for run in line.chunks(2) {
            for x in run[0]..run.get(1).copied().unwrap_or(width) {
                out[y * row_bytes + x / 8] |= 0x80 >> (x % 8);
            }
        }
        reference = line;
    }
    out
}

/// CCITT T.6 的一條 strip:解成每像素 1 位元(黑 = 1),每列補到整數位元組。
fn unfax(src: &[u8], width: usize, rows: usize, lsb_first: bool) -> Result<Vec<u8>> {
    let width16 = u16::try_from(width).map_err(|_| err("this TIFF fax strip is too wide"))?;
    let bytes = src.iter().map(|&b| if lsb_first { b.reverse_bits() } else { b });
    let row_bytes = width.div_ceil(8);
    let mut out = vec![0u8; row_bytes * rows];
    let mut y = 0;
    let line = |edges: &[u16]| {
        if y < rows {
            for (x, color) in fax::decoder::pels(edges, width16).enumerate() {
                if color == fax::Color::Black {
                    out[y * row_bytes + x / 8] |= 0x80 >> (x % 8);
                }
            }
            y += 1;
        }
    };
    // 壞掉的資料保留解得出來的列。
    let _ = fax::decoder::decode_g4(bytes, width16, u16::try_from(rows).ok(), line);
    Ok(out)
}

/// 新式 JPEG 壓縮(7)的一條 strip 或 tile:`JPEGTables` 接在前面。RGB(photometric 2)的資料沒有做過色彩轉換,
/// 所以要原樣取出分量;YCbCr(6)才轉成 RGB。
fn unjpeg(src: &[u8], tables: &[u8], stored: u64, channels: usize, width: usize, rows: usize) -> Result<Vec<u8>> {
    use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let mut stream = Vec::new();
    if tables.len() > 4 && src.len() > 2 {
        // 去掉表格的 EOI 與資料的 SOI。
        stream.extend_from_slice(&tables[..tables.len() - 2]);
        stream.extend_from_slice(&src[2..]);
    } else {
        stream.extend_from_slice(src);
    }
    let options = DecoderOptions::default().set_max_width(65535).set_max_height(65535);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(&stream), options);
    decoder.decode_headers().map_err(err)?;
    let out_space = match (channels, stored, decoder.input_colorspace()) {
        (1, _, _) => ColorSpace::Luma,
        // 原樣取出:資料流被認成什麼就要什麼,不做轉換。
        (3, 2, Some(space)) => space,
        (3, 6, _) => ColorSpace::RGB,
        _ => return Err(err("this JPEG-compressed TIFF layout is not supported")),
    };
    decoder.set_options(options.jpeg_set_out_colorspace(out_space));
    let pixels = decoder.decode().map_err(err)?;
    let info = decoder.info().ok_or_else(|| err("the JPEG has no header"))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let mut out = vec![0u8; width * channels * rows];
    for y in 0..rows.min(h) {
        let n = width.min(w) * channels;
        if let Some(line) = pixels.get(y * w * channels..y * w * channels + n) {
            out[y * width * channels..][..n].copy_from_slice(line);
        }
    }
    Ok(out)
}

struct Page {
    size: Size,
    /// 非預乘 RGBA,`deep` 時每通道是小端 `u16`。
    rgba: Vec<u8>,
    deep: bool,
    /// 浮點或 32 位元整數的頁面:`rgba` 每通道是小端 f32(線性)。
    wide: Option<Precision>,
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
    let stored = ifd.get(tag::PHOTOMETRIC, if spp >= 3 { 2 } else { 1 });
    let compression = ifd.get(tag::COMPRESSION, 1);
    // JPEG 的 YCbCr 解出來就是 RGB。
    let photometric = if stored == 6 && matches!(compression, 6 | 7) { 2 } else { stored };
    let planar = ifd.get(tag::PLANAR, 1) == 2;
    let predictor = ifd.get(tag::PREDICTOR, 1);
    let colors = match photometric {
        0 | 1 | 3 => 1,
        2 => 3,
        // CIELab(8)與 ICCLab(9),8 位元。
        8 | 9 if bps == 8 && ifd.get(tag::SAMPLE_FORMAT, 1) == 1 => 3,
        5 if matches!(bps, 8 | 16) && ifd.get(tag::SAMPLE_FORMAT, 1) == 1 => 4,
        _ => return Err(err("this TIFF color model is not supported")),
    };
    let wide = match (ifd.get(tag::SAMPLE_FORMAT, 1), bps) {
        (1, 1 | 2 | 4 | 8 | 16) => None,
        (1, 32) => Some(Precision::U32),
        (3, 16) => Some(Precision::F16),
        (3, 32) => Some(Precision::F32),
        (3, 64) => Some(Precision::F64),
        _ => return Err(err("this TIFF sample layout is not supported")),
    };
    let bad_predictor = match predictor {
        1 => false,
        2 => bps == 64,
        3 => !matches!(wide, Some(Precision::F16 | Precision::F32 | Precision::F64)),
        _ => true,
    };
    if spp < colors || spp > 64 || (wide.is_some() && photometric > 2) || bad_predictor {
        return Err(err("this TIFF sample layout is not supported"));
    }
    // 第一個額外通道是 alpha(1 = 預乘;0 未指定與缺欄位都當非預乘)。
    let alpha = spp > colors;
    let premultiplied = alpha && ifd.list(tag::EXTRA_SAMPLES).first() == Some(&1);

    // 舊式 JPEG(6):常見的寫法是整張圖一個 JFIF 串流,由 JPEGInterchangeFormat 指出;其他寫法不讀。
    let interchange = if compression == 6 {
        let (at, len) = (ifd.get(tag::JPEG_INTERCHANGE, 0), ifd.get(tag::JPEG_INTERCHANGE_LENGTH, 0));
        if at == 0 || planar || bps != 8 {
            return Err(err("this old-style JPEG TIFF layout is not supported"));
        }
        // 長度沒寫就讀到檔尾(解碼器停在 EOI)。
        Some((at, if len == 0 { bytes.len() as u64 } else { len }))
    } else {
        None
    };
    let tiled = interchange.is_none() && ifd.fields.contains_key(&tag::TILE_OFFSETS);
    let (cw, ch) = if tiled {
        (ifd.get(tag::TILE_WIDTH, 0) as usize, ifd.get(tag::TILE_HEIGHT, 0) as usize)
    } else if interchange.is_some() {
        (w, h)
    } else {
        (w, (ifd.get(tag::ROWS_PER_STRIP, h as u64) as usize).min(h))
    };
    if cw == 0 || ch == 0 || cw > 65_536.max(w) || ch > 65_536.max(h) {
        return Err(bad());
    }
    let (offsets, counts) = if let Some((at, len)) = interchange {
        (vec![at], vec![len])
    } else if tiled {
        (ifd.list(tag::TILE_OFFSETS), ifd.list(tag::TILE_COUNTS))
    } else {
        (ifd.list(tag::STRIP_OFFSETS), ifd.list(tag::STRIP_COUNTS))
    };
    let planes = if planar { spp } else { 1 };
    let per_pixel = if planar { 1 } else { spp };
    let row_bytes = (cw * per_pixel * bps).div_ceil(8);
    let across = w.div_ceil(cw);
    let chunks = across * h.div_ceil(ch);

    if matches!(compression, 2..=4) && (bps != 1 || spp != 1) {
        return Err(err("fax compression needs a monochrome TIFF"));
    }
    if compression == 7 && bps != 8 {
        return Err(err("this JPEG-compressed TIFF layout is not supported"));
    }
    let tables = ifd.fields.get(&tag::JPEG_TABLES).map_or(&[][..], |f| f.data);
    let lsb_first = ifd.get(tag::FILL_ORDER, 1) == 2;

    // 整數是樣本值;16 / 32 位元的浮點與整數是原始位元;64 位元浮點先換成 f32 的位元。
    let mut samples = vec![0u32; w * h * spp];
    for plane in 0..planes {
        for i in 0..chunks {
            let n = plane * chunks + i;
            let (Some(&offset), Some(&count)) = (offsets.get(n), counts.get(n)) else { continue };
            let src = bytes.get(offset as usize..).unwrap_or(&[]);
            let src = &src[..src.len().min(count as usize)];
            let (left, top) = (i % across * cw, i / across * ch);
            // 最後一條 strip 只有剩下的列;tile 一律是完整大小。
            let rows = if tiled { ch } else { ch.min(h - top) };
            let data = match compression {
                2 => unfax_rows(src, FaxRows::Huffman, cw, rows, lsb_first),
                3 if ifd.get(tag::T4_OPTIONS, 0) & 1 != 0 => unfax_rows(src, FaxRows::Group3TwoDimensional, cw, rows, lsb_first),
                3 => unfax_rows(src, FaxRows::Group3, cw, rows, lsb_first),
                4 => unfax(src, cw, rows, lsb_first)?,
                6 => unjpeg(src, &[], stored, per_pixel, cw, rows)?,
                7 => unjpeg(src, tables, stored, per_pixel, cw, rows)?,
                _ => unpack(src, compression, row_bytes * rows)?,
            };
            for y in 0..rows.min(h - top) {
                let mut row = std::borrow::Cow::Borrowed(&data[y * row_bytes..(y + 1) * row_bytes]);
                if predictor == 3 {
                    row = float_predictor(&row, per_pixel, bps / 8).into();
                }
                // 浮點預測子的結果一律是大端。
                let big = ifd.big_endian || predictor == 3;
                let mut line: Vec<u32> = match bps {
                    64 => row.chunks_exact(8).map(|b| { let b: [u8; 8] = b.try_into().expect("8 bytes"); (if big { f64::from_be_bytes(b) } else { f64::from_le_bytes(b) } as f32).to_bits() }).collect(),
                    32 => row.chunks_exact(4).map(|b| { let b: [u8; 4] = b.try_into().expect("4 bytes"); if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) } }).collect(),
                    16 => row.chunks_exact(2).map(|b| if big { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) } as u32).collect(),
                    8 => row.iter().map(|&b| b as u32).collect(),
                    _ => (0..cw * per_pixel).map(|s| ((row[s * bps / 8] >> (8 - bps - s * bps % 8)) as u32) & ((1 << bps) - 1)).collect(),
                };
                if predictor == 2 {
                    let mask = u32::MAX >> (32 - bps);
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

    if let Some(precision) = wide {
        let linear = ifd.fields.get(&tag::ICC).is_some_and(|f| crate::colormgmt::is_linear_profile(f.data));
        let value = |v: u32| match precision {
            Precision::F16 => crate::fcomp::half_to_f32(v as u16),
            Precision::U32 => (v as f64 / u32::MAX as f64) as f32,
            _ => f32::from_bits(v),
        };
        let mut rgba = Vec::with_capacity(w * h * 16);
        for p in samples.chunks_exact(spp) {
            let a = if alpha { value(p[colors]) } else { 1.0 };
            let mut c: [f32; 3] = match photometric {
                2 => [value(p[0]), value(p[1]), value(p[2])],
                0 => [1.0 - value(p[0]); 3],
                _ => [value(p[0]); 3],
            };
            if premultiplied {
                c = c.map(|v| if a == 0.0 { 0.0 } else { v / a });
            }
            if !linear {
                c = c.map(crate::fcomp::decode_ext);
            }
            rgba.extend(c.into_iter().chain([a]).flat_map(f32::to_le_bytes));
        }
        let (w, h, rgba) = orient(w as u32, h as u32, rgba, ifd.get(tag::ORIENTATION, 1) as u16);
        return Ok(Page { size: Size { w, h }, rgba, deep: false, wide, gray: colors == 1, alpha, colormap: None, name: ifd.text(tag::PAGE_NAME), position: position(ifd) });
    }

    let deep = bps == 16 && photometric != 3;
    let max = ((1u32 << bps) - 1) as u32;
    let top = if deep { 65535u32 } else { 255 };
    let scale = |v: u32| (v * top + max / 2) / max;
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
        let full = |v: u32| if bps == 16 { v as u16 } else { v as u16 * 257 };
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
            8 | 9 => lab_to_srgb8([p[0], p[1], p[2]], photometric == 9),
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
    Ok(Page {
        size: Size { w, h },
        rgba,
        deep,
        wide: None,
        gray,
        alpha,
        colormap,
        name: ifd.text(tag::PAGE_NAME),
        position: position(ifd),
    })
}

/// 位置以解析度的單位記錄。
fn position(ifd: &Ifd<'_>) -> (i64, i64) {
    let axis = |t: u16, res: u16| match (ifd.rational(t), ifd.rational(res)) {
        (Some(p), Some(r)) => (p * r).round().clamp(-524_288.0, 524_288.0) as i64,
        _ => 0,
    };
    (axis(tag::X_POSITION, tag::X_RESOLUTION), axis(tag::Y_POSITION, tag::Y_RESOLUTION))
}

/// 浮點預測子(TIFF 預測子 3,libtiff `fpAcc`):一列的位元組先依序累加(間隔是每像素的樣本數),再把
/// 依位元組權重分開的平面組回大端的值。
fn float_predictor(row: &[u8], channels: usize, width: usize) -> Vec<u8> {
    let mut sum = row.to_vec();
    for i in channels..sum.len() {
        sum[i] = sum[i].wrapping_add(sum[i - channels]);
    }
    let count = sum.len() / width;
    (0..count).flat_map(|i| (0..width).map(move |k| (i, k))).map(|(i, k)| sum[k * count + i]).collect()
}

/// 影像頁:縮圖頁(FILETYPE_REDUCEDIMAGE)略過,除非整個檔案只有它。
fn image_directories(bytes: &[u8]) -> Result<Vec<Ifd<'_>>> {
    let mut ifds = directories(bytes)?;
    if ifds.iter().any(|i| i.get(tag::SUBFILE_TYPE, 0) & 1 == 0) {
        ifds.retain(|i| i.get(tag::SUBFILE_TYPE, 0) & 1 == 0);
    }
    Ok(ifds)
}

/// 每一頁的名稱(匯入時選頁用)。
pub(crate) fn page_names(bytes: &[u8]) -> Result<Vec<String>> {
    let ifds = image_directories(bytes)?;
    Ok((1..=ifds.len()).map(|n| format!("Page {n}")).collect())
}

fn decode(bytes: &[u8], wanted: Option<&[usize]>) -> Result<LoadedImage> {
    let mut ifds = image_directories(bytes)?;
    if let Some(wanted) = wanted {
        let mut n = 0;
        ifds.retain(|_| {
            n += 1;
            wanted.contains(&(n - 1))
        });
        if ifds.is_empty() {
            return Err(err("no TIFF page was selected"));
        }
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

    let wide = pages.iter().find_map(|p| p.wide);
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
        let data = if wide.is_some() && p.wide.is_none() {
            // 整數頁面混在浮點檔裡:換成線性 f32。
            let values: Vec<f32> = if p.deep {
                p.rgba.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]]) as f32 / 65535.0).collect()
            } else {
                p.rgba.iter().map(|&v| v as f32 / 255.0).collect()
            };
            values.iter().enumerate().flat_map(|(i, &v)| if i % 4 == 3 { v } else { crate::fcomp::decode(v) }.to_le_bytes()).collect()
        } else if wide.is_none() && deep && !p.deep {
            p.rgba.iter().flat_map(|&v| (v as u16 * 257).to_le_bytes()).collect()
        } else {
            p.rgba
        };
        let mut layer = single_layer(p.size, data, p.alpha, None, None).layers.remove(0);
        layer.name = p.name.unwrap_or_else(|| if n == 0 { "Background".into() } else { format!("Page {n}") });
        layer.offset = Point { x: (p.position.0 - left) as i32, y: (p.position.1 - top) as i32 };
        if let LoadedContent::Raster(buffer) = &mut layer.content {
            buffer.format = if wide.is_some() { PixelFormat::RGBA_F32 } else { format };
        }
        layers.push(layer);
    }
    // 第一頁在最下面;圖層清單由上到下。
    layers.reverse();

    let mut image = single_layer(Size { w: width, h: height }, vec![], false, icc, resolution);
    image.format = match wide {
        Some(precision) => PixelFormat::new(if gray { gimp_engine::ColorModel::Gray } else { gimp_engine::ColorModel::Rgb }, precision, gimp_engine::AlphaMode::Straight),
        None => format,
    };
    if wide.is_some() && image.icc_profile.as_deref().is_some_and(|p| crate::colormgmt::is_linear_profile(p)) {
        image.color_space = gimp_engine::ColorSpace::LINEAR_SRGB;
    }
    image.colormap = colormap;
    image.layers = layers;
    let block = |key: &str, data: Vec<u8>| gimp_engine::extension::ExtraBlock { key: key.into(), data };
    let iptc = first.fields.get(&tag::IPTC).map(|f| crate::exif::trim_iim(f.data)).or_else(|| first.fields.get(&tag::PHOTOSHOP).and_then(|f| crate::exif::iim(f.data)));
    image.extra = [
        crate::exif::block(bytes).map(|d| block(crate::metadata::EXIF, d)),
        first.fields.get(&tag::XMP).map(|f| block(crate::metadata::XMP, f.data.to_vec())),
        iptc.map(|d| block(crate::metadata::IPTC, crate::exif::resources(d))),
    ]
    .into_iter()
    .flatten()
    .collect();
    Ok(image)
}

/// 8 位元 Lab 轉 sRGB:L 0..=255 對應 0..=100;a、b 在 CIELab 是有號數,在 ICCLab 是加 128。
/// GIMP 用 libtiff 的 `TIFFReadRGBAImage` 轉換,結果可能差幾個色階。
fn lab_to_srgb8(p: [u32; 3], icc_lab: bool) -> [u32; 3] {
    let ab = |v: u32| if icc_lab { v as f32 - 128.0 } else { v as u8 as i8 as f32 };
    gimp_engine::color::lab_to_rgb([p[0] as f32 * 100.0 / 255.0, ab(p[1]), ab(p[2])]).map(|v| (crate::fcomp::encode(v).clamp(0.0, 1.0) * 255.0 + 0.5) as u32)
}

/// 匯出的一頁。
struct Out {
    size: Size,
    /// 非預乘 RGBA,每通道 `Common::sample` 位元組的小端值。
    rgba: Vec<u8>,
    name: String,
    offset: Point,
    alpha: bool,
}

struct Common<'a> {
    /// 每通道的位元組數:1、2(整數或半精度)、4、8。
    sample: usize,
    /// 樣本是浮點數(`SampleFormat` 3)。
    float: bool,
    associated: bool,
    gray: bool,
    colormap: Option<&'a [[u8; 3]]>,
    resolution: Resolution,
    icc: Option<&'a [u8]>,
    /// 這三個只寫在第一頁。
    xmp: Option<&'a [u8]>,
    exif: Option<&'a [u8]>,
    iptc: Option<&'a [u8]>,
    /// TIFF 的壓縮代號:1 不壓縮、5 LZW、7 JPEG、8 Deflate、32773 Pack Bits。
    compression: u16,
    /// BigTIFF:位置與長度都是 64 位元。
    big: bool,
    /// 8 / 16 位元 RGB 寫成 CMYK(photometric 5,存墨量)。
    cmyk: bool,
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

/// 色盤是黑、白,或兩者之一(`file-tiff-export.c` 的 `bw_map` / `wb_map`)。
fn is_black_and_white(map: &[[u8; 3]]) -> bool {
    matches!(map, [[0, 0, 0]] | [[255, 255, 255]] | [[0, 0, 0], [255, 255, 255]] | [[255, 255, 255], [0, 0, 0]])
}

/// CCITT Group 4(T.6);`data` 是一列列打包好的位元,1 = 黑。
fn fax4(data: &[u8], row: usize, width: u16) -> Vec<u8> {
    let mut encoder = fax::encoder::Encoder::new(fax::VecWriter::new());
    for line in data.chunks(row) {
        let pels = (0..width as usize).map(|x| if line[x / 8] >> (7 - x % 8) & 1 == 1 { fax::Color::Black } else { fax::Color::White });
        // `VecWriter` 寫入不會失敗。
        let _ = encoder.encode_line(pels, width);
    }
    encoder.finish().map(|w| w.finish()).unwrap_or_default()
}

/// CCITT Group 3(T.4 一維,libtiff 的預設):每列是 EOL 接黑白交替的長度碼,從白開始。
fn fax3(data: &[u8], row: usize, width: usize) -> Vec<u8> {
    use fax::BitWriter;
    let mut out = fax::VecWriter::new();
    for line in data.chunks(row) {
        // `VecWriter` 寫入不會失敗。
        let _ = out.write(fax::maps::EOL);
        let black = |x: usize| line[x / 8] >> (7 - x % 8) & 1 == 1;
        let (mut x, mut colour) = (0, false);
        while x < width {
            let start = x;
            while x < width && black(x) == colour {
                x += 1;
            }
            let table = if colour { &fax::maps::black::ENTRIES } else { &fax::maps::white::ENTRIES };
            // 表的前 64 項是終止碼(長度 = 索引),之後是 64 的倍數的補充碼,最大 2560。
            let mut n = x - start;
            while n >= 2560 {
                let _ = out.write(table[63 + 2560 / 64].1);
                n -= 2560;
            }
            if n >= 64 {
                let _ = out.write(table[63 + n / 64].1);
            }
            let _ = out.write(table[n % 64].1);
            colour = !colour;
        }
    }
    out.finish()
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
    let mut out = if c.big { b"II\x2b\0\x08\0\0\0\0\0\0\0\0\0\0\0".to_vec() } else { b"II\x2a\0\0\0\0\0".to_vec() };
    // 位置欄位的寬度,與目前要填「下一個 IFD 位置」的地方。
    let wide = if c.big { 8 } else { 4 };
    let mut link = if c.big { 8 } else { 4 };
    for (n, p) in pages.iter().enumerate() {
        let color = if c.colormap.is_some() || c.gray { 1 } else if c.cmyk { 4 } else { 3 };
        let channels = color + (p.alpha && c.colormap.is_none()) as usize;
        let sample = c.sample;
        let strip = out.len() as u64;
        let mut data = Vec::new();
        for px in p.rgba.chunks_exact(4 * sample) {
            match c.colormap {
                Some(map) => data.push(map.iter().position(|e| e[..] == px[..3]).unwrap_or(0) as u8),
                None => {
                    if c.cmyk {
                        let full = if sample == 2 { 65535.0 } else { 255.0 };
                        let at = |k: usize| if sample == 2 { u16::from_le_bytes([px[k * 2], px[k * 2 + 1]]) as f32 } else { px[k] as f32 };
                        for ink in crate::colormgmt::srgb_to_ink([0, 1, 2].map(|k| at(k) / full)) {
                            let v = (ink * full + 0.5) as u16;
                            data.extend_from_slice(&v.to_le_bytes()[..sample]);
                        }
                    } else {
                        data.extend_from_slice(&px[..color * sample]);
                    }
                    if p.alpha {
                        data.extend_from_slice(&px[3 * sample..]);
                    }
                }
            }
        }
        // 只有黑白的索引色頁寫成 1 位元、MINISWHITE(1 = 黑),同 `file-tiff-export.c`。
        let mono = !p.alpha && c.colormap.is_some_and(is_black_and_white);
        let mut row = (p.size.w as usize * channels * if c.colormap.is_some() { 1 } else { sample }).max(1);
        if mono {
            let map = c.colormap.expect("mono");
            row = (p.size.w as usize).div_ceil(8).max(1);
            data = data
                .chunks(p.size.w.max(1) as usize)
                .flat_map(|line| line.chunks(8).map(|eight| eight.iter().enumerate().fold(0u8, |byte, (i, &v)| byte | u8::from(map[v as usize][0] == 0) << (7 - i))))
                .collect();
        }
        let predictor = matches!(c.compression, 5 | 8) && c.colormap.is_none() && !c.float && sample <= 2;
        if predictor {
            difference(&mut data, row, channels, sample);
        }
        if c.compression == 3 {
            out.extend_from_slice(&fax3(&data, row, p.size.w as usize));
        } else if c.compression == 4 {
            out.extend_from_slice(&fax4(&data, row, p.size.w as u16));
        } else if c.compression == 7 {
            // 一頁一條完整的 JPEG;尺寸與型態在 `save` 檢查過。
            let mut jpeg = Vec::new();
            let mut encoder = jpeg_encoder::Encoder::new(&mut jpeg, JPEG_QUALITY);
            encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
            let kind = if channels == 1 { jpeg_encoder::ColorType::Luma } else { jpeg_encoder::ColorType::Rgb };
            let _ = encoder.encode(&data, p.size.w as u16, p.size.h as u16, kind);
            out.extend_from_slice(&jpeg);
        } else {
            out.extend_from_slice(&pack(data, c.compression, row));
        }
        let count = out.len() as u64 - strip;
        let bits = (sample * 8) as u16;
        let short = |v: &[u16]| (3u16, v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>());
        let long = |v: u32| (4u16, 1, v.to_le_bytes().to_vec());
        let offset = |v: u64| if c.big { (16u16, 1, v.to_le_bytes().to_vec()) } else { (4u16, 1, (v as u32).to_le_bytes().to_vec()) };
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
        fields.push((tag::BITS, short(&vec![if mono { 1 } else { bits }; channels])));
        fields.push((tag::COMPRESSION, short(&[c.compression])));
        if predictor {
            fields.push((tag::PREDICTOR, short(&[2])));
        }
        if c.compression == 3 {
            fields.push((tag::T4_OPTIONS, long(0)));
        }
        if c.float {
            fields.push((tag::SAMPLE_FORMAT, short(&vec![3; channels])));
        }
        let ycbcr = c.compression == 7 && !c.gray;
        let photometric = if mono { 0 } else if c.colormap.is_some() { 3 } else if c.gray { 1 } else if c.cmyk { 5 } else if ycbcr { 6 } else { 2 };
        fields.push((tag::PHOTOMETRIC, short(&[photometric])));
        fields.push((tag::STRIP_OFFSETS, offset(strip)));
        fields.push((tag::ORIENTATION, short(&[1])));
        fields.push((tag::SAMPLES, short(&[channels as u16])));
        fields.push((tag::ROWS_PER_STRIP, long(p.size.h)));
        fields.push((tag::STRIP_COUNTS, offset(count)));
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
        if let Some(map) = c.colormap.filter(|_| !mono) {
            let n = 256;
            let values: Vec<u16> = (0..3).flat_map(|k| (0..n).map(move |i| map.get(i).map_or(0, |e| e[k] as u16 * 257))).collect();
            fields.push((tag::COLORMAP, short(&values)));
        }
        if p.alpha && c.colormap.is_none() {
            fields.push((tag::EXTRA_SAMPLES, short(&[if c.associated { 1 } else { 2 }])));
        }
        if ycbcr {
            fields.push((tag::YCBCR_SUBSAMPLING, short(&[1, 1])));
        }
        // RGB 的描述檔不能放進 CMYK 檔。
        if let Some(icc) = c.icc.filter(|_| !c.cmyk) {
            fields.push((tag::ICC, (7, icc.len(), icc.to_vec())));
        }
        if let Some(xmp) = c.xmp.filter(|_| n == 0) {
            fields.push((tag::XMP, (1, xmp.len(), xmp.to_vec())));
        }
        if n == 0 {
            if let Some(exif) = c.exif {
                let found = crate::exif::entries(exif);
                fields.extend(crate::exif::place(&mut out, found, c.big));
            }
            if let Some(iim) = c.iptc.and_then(crate::exif::iim) {
                fields.push((tag::IPTC, (1, iim.len(), iim.to_vec())));
            }
        }
        // 放不進欄位的值放在 IFD 前面。
        let (at, next) = crate::exif::write_directory(&mut out, fields, c.big);
        out[link..link + wide].copy_from_slice(&at.to_le_bytes()[..wide]);
        link = next;
    }
    out
}

/// 換成匯出用的非預乘 RGBA。整數文件原樣;浮點與 32 位元文件(記憶體裡是線性 f32)換成檔案的型別,
/// `encode`:色彩寫成 sRGB 編碼值。
fn file_rgba(p: PixelBuffer, precision: Precision, encode: bool) -> Result<Vec<u8>> {
    if matches!(precision, Precision::U8 | Precision::U16) {
        return Ok(p.data);
    }
    if !p.format.is_float() {
        return Err(err("this precision cannot be exported"));
    }
    let mut data = p.data;
    if encode {
        crate::fcomp::map_rgb_f32(&mut data, crate::fcomp::encode_ext);
    }
    let value = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    Ok(match precision {
        Precision::F16 => data.chunks_exact(4).flat_map(|b| crate::fcomp::f32_to_half(value(b)).to_le_bytes()).collect(),
        Precision::U32 => data.chunks_exact(4).flat_map(|b| ((value(b).clamp(0.0, 1.0) as f64 * u32::MAX as f64).round() as u32).to_le_bytes()).collect(),
        Precision::F64 => data.chunks_exact(4).flat_map(|b| (value(b) as f64).to_le_bytes()).collect(),
        _ => data,
    })
}

/// 把圖層裁到畫布內;回傳新的大小、像素與位置。
fn crop_to(canvas: (u32, u32), size: Size, rgba: Vec<u8>, offset: Point) -> (Size, Vec<u8>, Point) {
    let (x0, y0) = ((-offset.x).max(0) as u32, (-offset.y).max(0) as u32);
    let x1 = (i64::from(canvas.0) - i64::from(offset.x)).clamp(0, i64::from(size.w)) as u32;
    let y1 = (i64::from(canvas.1) - i64::from(offset.y)).clamp(0, i64::from(size.h)) as u32;
    let out = Size { w: x1.saturating_sub(x0), h: y1.saturating_sub(y0) };
    let at = Point { x: offset.x.max(0), y: offset.y.max(0) };
    if out == size {
        return (size, rgba, at);
    }
    let unit = rgba.len() / (size.w as usize * size.h as usize).max(1);
    let data = (y0..y1).flat_map(|y| rgba[(y * size.w + x0) as usize * unit..][..out.w as usize * unit].iter().copied()).collect();
    (out, data, at)
}

/// RGB 乘上 alpha(各精度的小端 RGBA)。
fn premultiply(rgba: &mut [u8], precision: Precision) {
    let bytes = match precision {
        Precision::U8 => 1,
        Precision::U16 | Precision::F16 => 2,
        Precision::F64 => 8,
        _ => 4,
    };
    let read = |b: &[u8]| -> f64 {
        match precision {
            Precision::U8 => f64::from(b[0]) / 255.0,
            Precision::U16 => f64::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0,
            Precision::F16 => f64::from(crate::fcomp::half_to_f32(u16::from_le_bytes([b[0], b[1]]))),
            Precision::U32 => f64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])) / f64::from(u32::MAX),
            Precision::F64 => f64::from_le_bytes(b.try_into().expect("8 bytes")),
            _ => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        }
    };
    for px in rgba.chunks_exact_mut(4 * bytes) {
        let a = read(&px[3 * bytes..]);
        for c in 0..3 {
            let b = &mut px[c * bytes..(c + 1) * bytes];
            let v = read(b) * a;
            match precision {
                Precision::U8 => b[0] = (v * 255.0).round() as u8,
                Precision::U16 => b.copy_from_slice(&((v * 65535.0).round() as u16).to_le_bytes()),
                Precision::F16 => b.copy_from_slice(&crate::fcomp::f32_to_half(v as f32).to_le_bytes()),
                Precision::U32 => b.copy_from_slice(&((v * f64::from(u32::MAX)).round() as u32).to_le_bytes()),
                Precision::F64 => b.copy_from_slice(&v.to_le_bytes()),
                _ => b.copy_from_slice(&(v as f32).to_le_bytes()),
            }
        }
    }
}

/// 把圖層遮罩乘進 `file_rgba` 的 alpha。
fn apply_mask(rgba: &mut [u8], precision: Precision, mask: &PixelBuffer) {
    let count = (mask.size.w as usize * mask.size.h as usize).max(1);
    let (unit, bytes) = (rgba.len() / count, mask.data.len() / count);
    for (px, s) in rgba.chunks_exact_mut(unit).zip(mask.data.chunks_exact(bytes.max(1))) {
        let a = &mut px[unit / 4 * 3..];
        let k = match s.len() {
            1 => s[0] as f64 / 255.0,
            2 => u16::from_le_bytes([s[0], s[1]]) as f64 / 65535.0,
            _ => f32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64,
        };
        match precision {
            Precision::U8 => a[0] = (a[0] as f64 * k).round() as u8,
            Precision::U16 => a.copy_from_slice(&((u16::from_le_bytes([a[0], a[1]]) as f64 * k).round() as u16).to_le_bytes()),
            Precision::F16 => {
                let v = crate::fcomp::half_to_f32(u16::from_le_bytes([a[0], a[1]])) as f64 * k;
                a.copy_from_slice(&crate::fcomp::f32_to_half(v as f32).to_le_bytes());
            }
            Precision::U32 => {
                let v = u32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64 * k;
                a.copy_from_slice(&(v.round() as u32).to_le_bytes());
            }
            Precision::F32 => {
                let v = f32::from_le_bytes([a[0], a[1], a[2], a[3]]) * k as f32;
                a.copy_from_slice(&v.to_le_bytes());
            }
            _ => {
                let v = f64::from_le_bytes(a[..8].try_into().expect("8 bytes")) * k;
                a.copy_from_slice(&v.to_le_bytes());
            }
        }
    }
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
        decode(&read_all(source)?, None)
    }

    /// 選項 `pages`(字串,例如 `"0,2"`):只開這些頁(索引不含縮圖頁);沒給就全部。
    fn load_with(&self, source: &mut dyn Read, _path_hint: Option<&Path>, options: &Args) -> Result<LoadedImage> {
        let pages = match options.get("pages") {
            Some(Value::String(s)) => Some(s.split(',').filter_map(|p| p.trim().parse().ok()).collect::<Vec<usize>>()),
            _ => None,
        };
        let mut image = decode(&read_all(source)?, pages.as_deref())?;
        // `keep-empty-space`(預設開):關掉時影像只圍住各頁,不保留左上角的空白。
        if matches!(options.get("keep-empty-space"), Some(Value::Bool(false))) {
            let x = image.layers.iter().map(|l| l.offset.x).min().unwrap_or(0).max(0);
            let y = image.layers.iter().map(|l| l.offset.y).min().unwrap_or(0).max(0);
            for l in &mut image.layers {
                (l.offset.x, l.offset.y) = (l.offset.x - x, l.offset.y - y);
            }
            (image.size.w, image.size.h) = (image.size.w - x as u32, image.size.h - y as u32);
        }
        Ok(image)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let info = input.info;
        let mut pages = Vec::new();
        let precision = info.format.precision;
        // 沒有線性描述檔的浮點值,讀回時當作 sRGB 編碼值。
        let encode_values = !info.icc_profile.as_deref().is_some_and(|p| crate::colormgmt::is_linear_profile(p));
        // 選項名稱與預設值同 `file-tiff.c`。
        let off = |name: &str| matches!(options.get(name), Some(Value::Bool(false)));
        if info.layers.len() > 1 && !off("save-layers") {
            // 一個頂層圖層一頁,最下面的先寫。
            for l in info.layers.iter().rev().filter(|l| !l.floating) {
                let pixels = (input.read_layer)(Some(l.id))?;
                let size = pixels.size;
                let mut rgba = file_rgba(pixels, precision, encode_values)?;
                let mask = if l.has_mask && l.mask_apply { (input.read_mask)(l.id)? } else { None };
                let has_mask = mask.is_some();
                if let Some(mask) = mask {
                    apply_mask(&mut rgba, precision, &mask);
                }
                let (size, rgba, offset) = if off("crop-layers") { (size, rgba, l.offset) } else { crop_to((info.size.w, info.size.h), size, rgba, l.offset) };
                // 完全在畫布外的圖層裁完是空的,不寫。
                if size.w > 0 && size.h > 0 {
                    pages.push(Out { size, rgba, name: l.name.clone(), offset, alpha: l.has_alpha || has_mask });
                }
            }
        } else {
            let pixels = (input.read_layer)(None)?;
            let size = pixels.size;
            let name = info.layers.first().map_or_else(String::new, |l| l.name.clone());
            let alpha = !crate::raster_formats::exports_without_alpha(info);
            pages.push(Out { size, rgba: file_rgba(pixels, precision, encode_values)?, name, offset: Point { x: 0, y: 0 }, alpha });
        }
        // 不保留透明像素的顏色時改存預乘的值(ExtraSamples = associated alpha)。
        let associated = off("save-transparent-pixels") && info.colormap.is_none();
        if associated {
            for p in pages.iter_mut().filter(|p| p.alpha) {
                premultiply(&mut p.rgba, precision);
            }
        }
        let common = Common {
            associated,
            sample: match precision {
                Precision::U8 => 1,
                Precision::U16 | Precision::F16 => 2,
                Precision::F64 => 8,
                _ => 4,
            },
            float: matches!(precision, Precision::F16 | Precision::F32 | Precision::F64),
            gray: info.format.is_gray(),
            colormap: info.colormap.as_deref(),
            resolution: info.resolution,
            icc: info.icc_profile.as_deref().map(Vec::as_slice),
            xmp: input.extra.iter().find(|b| b.key == crate::metadata::XMP).map(|b| b.data.as_slice()),
            exif: input.extra.iter().find(|b| b.key == crate::metadata::EXIF).map(|b| b.data.as_slice()),
            iptc: input.extra.iter().find(|b| b.key == crate::metadata::IPTC).map(|b| b.data.as_slice()),
            compression: match options.get("compression") {
                Some(Value::String(s)) if s == "lzw" => 5,
                Some(Value::String(s)) if s == "packbits" => 32773,
                Some(Value::String(s)) if s == "adobe_deflate" => 8,
                Some(Value::String(s)) if s == "jpeg" => 7,
                Some(Value::String(s)) if s == "ccittfax3" => 3,
                Some(Value::String(s)) if s == "ccittfax4" => 4,
                _ => 1,
            },
            big: matches!(options.get("bigtiff"), Some(Value::Bool(true))),
            cmyk: matches!(options.get("cmyk"), Some(Value::Bool(true))),
        };
        if common.cmyk && (common.gray || common.colormap.is_some() || common.float || common.sample > 2 || common.compression == 7) {
            return Err(err("CMYK needs an 8 or 16-bit RGB image and is not available with JPEG compression"));
        }
        if matches!(common.compression, 3 | 4) && (!common.colormap.is_some_and(is_black_and_white) || pages.iter().any(|p| p.alpha || p.size.w > 65535)) {
            return Err(err("CCITT fax compression needs a black and white indexed image without an alpha channel"));
        }
        if common.compression == 7 {
            if common.sample != 1 || common.colormap.is_some() || pages.iter().any(|p| p.alpha) {
                return Err(err("JPEG compression needs an 8-bit image without an alpha channel"));
            }
            if pages.iter().any(|p| p.size.w > 65535 || p.size.h > 65535) {
                return Err(err("the image is too large for JPEG compression"));
            }
        }
        let bytes = encode(&pages, &common);
        if !common.big && bytes.len() > u32::MAX as usize {
            return Err(err("the image is too large for TIFF; export it as BigTIFF"));
        }
        sink.write_all(&bytes)?;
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
    fn jpeg_and_bigtiff_round_trip() {
        let rgba: Vec<u8> = (0..16 * 8).flat_map(|i| if i % 16 < 8 { [200, 40, 10, 255] } else { [20, 60, 220, 255] }).collect();
        for (compression, big) in [(7, false), (1, true), (7, true)] {
            let page = Out { size: Size { w: 16, h: 8 }, rgba: rgba.clone(), name: "p".into(), offset: Point { x: 0, y: 0 }, alpha: false };
            let c = Common { associated: false, sample: 1, float: false, gray: false, colormap: None, resolution: Resolution { x: 72.0, y: 72.0 }, icc: None, xmp: None, exif: None, iptc: None, compression, big, cmyk: false };
            let bytes = encode(&[page], &c);
            assert_eq!(bytes[2], if big { 43 } else { 42 });
            let image = decode(&bytes, None).unwrap();
            let got = raster(&image, 0);
            assert!(got.iter().zip(&rgba).all(|(a, b)| a.abs_diff(*b) <= 4), "compression {compression}, big {big}");
        }
    }

    #[test]
    fn lab_pixels_become_srgb() {
        // 2×1 的 8 位元 CIELab:白與黑。
        let entry = |tag: u16, kind: u16, value: u32| [&tag.to_le_bytes()[..], &kind.to_le_bytes(), &1u32.to_le_bytes(), &value.to_le_bytes()].concat();
        let mut file = b"II\x2a\0".to_vec();
        file.extend_from_slice(&14u32.to_le_bytes());
        file.extend_from_slice(&[255, 0, 0, 0, 0, 0]);
        let entries = [(256, 3, 2), (257, 3, 1), (258, 3, 8), (259, 3, 1), (262, 3, 8), (273, 4, 8), (277, 3, 3), (279, 4, 6)];
        file.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, value) in entries {
            file.extend(entry(tag, kind, value));
        }
        file.extend_from_slice(&[0; 4]);
        let image = decode(&file, None).unwrap();
        assert_eq!(raster(&image, 0), [255, 255, 255, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn fax_strips_decode_to_bits() {
        // 8×2:第一列右半黑,第二列全白;用 fax 的 T.6 編碼器產生資料。
        let mut encoder = fax::encoder::Encoder::new(fax::VecWriter::new());
        for line in [[0, 0, 0, 0, 1, 1, 1, 1u8], [0; 8]] {
            let pels = line.iter().map(|&b| if b == 1 { fax::Color::Black } else { fax::Color::White });
            encoder.encode_line(pels, 8).unwrap();
        }
        let data = encoder.finish().unwrap().finish();
        assert_eq!(unfax(&data, 8, 2, false).unwrap(), [0x0f, 0x00]);
    }

    #[test]
    fn group_3_and_modified_huffman_rows_decode() {
        // 兩列 8 像素:第一列白 4 黑 4,第二列同第一列(二維時兩個 V0)。碼照 T.4 的表。
        let pack = |bits: &str| -> Vec<u8> { bits.as_bytes().chunks(8).map(|c| c.iter().enumerate().fold(0, |v, (i, &b)| v | u8::from(b == b'1') << (7 - i))).collect() };
        let (eol, white4, black4) = ("000000000001", "1011", "011");
        let huffman = pack(&format!("{white4}{black4}0{white4}{black4}"));
        assert_eq!(unfax_rows(&huffman, FaxRows::Huffman, 8, 2, false), [0x0f, 0x0f]);
        let one = pack(&format!("{eol}{white4}{black4}{eol}{white4}{black4}"));
        assert_eq!(unfax_rows(&one, FaxRows::Group3, 8, 2, false), [0x0f, 0x0f]);
        let two = pack(&format!("{eol}1{white4}{black4}{eol}011"));
        assert_eq!(unfax_rows(&two, FaxRows::Group3TwoDimensional, 8, 2, false), [0x0f, 0x0f]);
    }

    #[test]
    fn black_and_white_pages_are_one_bit_and_take_group_4() {
        let rgba: Vec<u8> = (0..20 * 4).flat_map(|i| if i % 20 < 7 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let map = [[0, 0, 0], [255, 255, 255]];
        for compression in [1, 3, 4, 5] {
            let page = Out { size: Size { w: 20, h: 4 }, rgba: rgba.clone(), name: "p".into(), offset: Point { x: 0, y: 0 }, alpha: false };
            let c = Common { associated: false, sample: 1, float: false, gray: false, colormap: Some(&map), resolution: Resolution { x: 72.0, y: 72.0 }, icc: None, xmp: None, exif: None, iptc: None, compression, big: false, cmyk: false };
            let image = decode(&encode(&[page], &c), None).unwrap();
            assert_eq!(raster(&image, 0).iter().step_by(4).take(20).collect::<Vec<_>>(), rgba.iter().step_by(4).take(20).collect::<Vec<_>>(), "compression {compression}");
        }
    }

    #[test]
    fn pages_become_layers_with_their_names_and_offsets() {
        let bottom = Out { size: Size { w: 2, h: 1 }, rgba: vec![1, 2, 3, 255, 4, 5, 6, 128], name: "low".into(), offset: Point { x: 0, y: 0 }, alpha: true };
        let top = Out { size: Size { w: 1, h: 1 }, rgba: vec![7, 8, 9, 255], name: "high".into(), offset: Point { x: 3, y: 2 }, alpha: false };
        let c = Common { associated: false, sample: 1, float: false, gray: false, colormap: None, resolution: Resolution { x: 300.0, y: 300.0 }, icc: None, xmp: None, exif: None, iptc: None, compression: 1, big: false, cmyk: false };
        let image = decode(&encode(&[bottom, top], &c), None).unwrap();
        assert_eq!((image.size.w, image.size.h), (4, 3));
        assert_eq!((image.layers[0].name.as_str(), image.layers[1].name.as_str()), ("high", "low"));
        assert_eq!(image.layers[0].offset, Point { x: 3, y: 2 });
        assert_eq!(raster(&image, 1), [1, 2, 3, 255, 4, 5, 6, 128]);
        assert!(!image.layers[0].has_alpha);
    }

    #[test]
    fn float_and_32_bit_pages_keep_their_precision() {
        // 兩個像素的線性 RGBA;超出 0..1 的值要保留。
        let linear: Vec<u8> = [0.25f32, 0.5, 2.0, 1.0, 0.0, 1.0, 0.003, 0.5].iter().flat_map(|v| v.to_le_bytes()).collect();
        let pixels = PixelBuffer { size: Size { w: 2, h: 1 }, format: PixelFormat::RGBA_F32, data: linear };
        for (precision, sample, tolerance) in [(Precision::F32, 4, 1e-5), (Precision::F16, 2, 2e-3), (Precision::F64, 8, 1e-5), (Precision::U32, 4, 1e-5)] {
            let rgba = file_rgba(PixelBuffer { size: pixels.size, format: pixels.format, data: pixels.data.clone() }, precision, true).unwrap();
            let c = Common { associated: false, sample, float: precision != Precision::U32, gray: false, colormap: None, resolution: Resolution { x: 72.0, y: 72.0 }, icc: None, xmp: None, exif: None, iptc: None, compression: 8, big: false , cmyk: false };
            let out = Out { size: pixels.size, rgba, name: "a".into(), offset: Point { x: 0, y: 0 }, alpha: true };
            let image = decode(&encode(&[out], &c), None).unwrap();
            assert_eq!(image.format.precision, precision);
            for (i, (got, want)) in raster(&image, 0).chunks_exact(4).zip(pixels.data.chunks_exact(4)).enumerate() {
                let value = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                // 整數只能放 0..1。
                let want = if precision == Precision::U32 { value(want).min(1.0) } else { value(want) };
                assert!((value(got) - want).abs() <= tolerance * want.max(1.0), "{precision:?} sample {i}: {} vs {want}", value(got));
            }
        }
    }

    /// libtiff 的浮點預測子:先把各值的位元組依權重分成平面,再做位元組差分。
    #[test]
    fn the_floating_point_predictor_is_undone() {
        let values = [1.0f32, -2.5, 0.125];
        let mut planes: Vec<u8> = (0..4).flat_map(|k| values.iter().map(move |v| v.to_be_bytes()[k])).collect();
        for i in (1..planes.len()).rev() {
            planes[i] = planes[i].wrapping_sub(planes[i - 1]);
        }
        assert_eq!(float_predictor(&planes, 1, 4), values.iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>());
    }

    #[test]
    fn packbits_and_premultiplied_alpha_are_undone() {
        // PackBits:`254 9` = 三個 9;`1 5 6` = 照抄兩個位元組。
        assert_eq!(unpack(&[254, 9, 1, 5, 6], 32773, 5).unwrap(), [9, 9, 9, 5, 6]);
        let c = Common { associated: false, sample: 1, float: false, gray: false, colormap: None, resolution: Resolution { x: 300.0, y: 300.0 }, icc: None, xmp: None, exif: None, iptc: None, compression: 1, big: false, cmyk: false };
        let p = Out { size: Size { w: 1, h: 1 }, rgba: vec![64, 32, 0, 128], name: "a".into(), offset: Point { x: 0, y: 0 }, alpha: true };
        let mut file = encode(&[p], &c);
        // 把 ExtraSamples 從非預乘(2)改成預乘(1)。
        let at = file.windows(10).position(|w| w == [82, 1, 3, 0, 1, 0, 0, 0, 2, 0]).unwrap();
        file[at + 8] = 1;
        assert_eq!(raster(&decode(&file, None).unwrap(), 0), [128, 64, 0, 128]);
    }

    #[test]
    fn compressed_pages_read_back_the_same() {
        let rgba: Vec<u8> = (0..64u32 * 3).flat_map(|i| [(i % 7) as u8, (i / 64) as u8, 9, 255]).collect();
        for (compression, deep) in [(5, false), (8, false), (32773, false), (5, true)] {
            let data = if deep { rgba.iter().flat_map(|&v| [v, v]).collect() } else { rgba.clone() };
            let page = Out { size: Size { w: 64, h: 3 }, rgba: data.clone(), name: "a".into(), offset: Point { x: 0, y: 0 }, alpha: true };
            let c = Common { associated: false, sample: if deep { 2 } else { 1 }, float: false, gray: false, colormap: None, resolution: Resolution { x: 72.0, y: 72.0 }, icc: None, xmp: None, exif: None, iptc: None, compression, big: false , cmyk: false };
            assert_eq!(raster(&decode(&encode(&[page], &c), None).unwrap(), 0), &data[..], "compression {compression}");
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
        assert_eq!(raster(&decode(&f, None).unwrap(), 0), &[255, 255, 255, 255, 0, 255, 255, 255]);
    }
}
