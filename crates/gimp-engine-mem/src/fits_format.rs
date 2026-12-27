// SPDX-License-Identifier: GPL-3.0-or-later
//! Flexible Image Transport System(`.fits`)讀寫。
//!
//! 移植自 GIMP `plug-ins/file-fits/fits.c`(`load_image`、`export_fits`):每個影像 HDU 一個圖層(後面的在上面)、
//! 以目前讀到的最小 / 最大值正規化、列由下到上;匯出依精度選 BITPIX,彩色寫成三個色版平面。
//!
//! 與 GIMP 不同:匯出寫出全部的列(GIMP 3.2 彩色匯出少寫最後一列);16 / 32 位元整數加寫 `BZERO`(FITS 標準的
//! 無號整數寫法);`NAXIS3 = 1` 讀成灰階(GIMP 得到空白圖層)。
//! 未對齊:未定義像素固定換成黑(GIMP 可選白);不讀壓縮的 FITS;8 / 32 位元與浮點檔 GIMP 開成線性精度,
//! 這裡 8 位元開成一般 8 位元、32 位元開成浮點。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedContent, LoadedImage, SaveInput};
use gimp_engine::{AlphaMode, ColorModel, ColorSpace, FileFormat, FormatCapabilities, PixelFormat, Point, Precision, Result, Size};

use crate::raster_formats::{err, read_all, single_layer};

const BLOCK: usize = 2880;
const MAX_PIXELS: usize = 1 << 28;

fn truncated() -> gimp_engine::EngineError {
    err("the FITS file is truncated or invalid")
}

/// 一個 HDU 的表頭:(關鍵字, 值)。回傳表頭之後的資料起點。
fn header(bytes: &[u8], mut at: usize) -> Option<(Vec<(String, String)>, usize)> {
    let mut cards = Vec::new();
    loop {
        let block = bytes.get(at..at + BLOCK)?;
        at += BLOCK;
        for card in block.chunks_exact(80) {
            let key = String::from_utf8_lossy(&card[..8]).trim_end().to_owned();
            if key == "END" {
                return Some((cards, at));
            }
            if &card[8..10] == b"= " {
                let value = String::from_utf8_lossy(&card[10..]);
                let value = value.split('/').next().unwrap_or_default().trim().trim_matches('\'').trim().to_owned();
                cards.push((key, value));
            }
        }
    }
}

struct Hdu {
    w: usize,
    h: usize,
    bitpix: i64,
    color: bool,
    /// 由下到上的列、色版依序排列;未定義的像素是 NaN。
    values: Vec<f64>,
}

fn read_hdus(bytes: &[u8]) -> Result<Vec<Hdu>> {
    let (mut at, mut hdus, mut total) = (0, Vec::new(), 0usize);
    while at + BLOCK <= bytes.len() {
        let Some((cards, data)) = header(bytes, at) else { break };
        let text = |name: &str| cards.iter().find(|c| c.0 == name).map(|c| c.1.as_str());
        let int = |name: &str, default: i64| text(name).and_then(|v| v.parse().ok()).unwrap_or(default);
        let float = |name: &str, default: f64| text(name).and_then(|v| v.replace('D', "E").parse().ok()).unwrap_or(default);
        let bitpix = int("BITPIX", 0);
        if !matches!(bitpix, 8 | 16 | 32 | -32 | -64) {
            return Err(truncated());
        }
        let naxis = int("NAXIS", 0).clamp(0, 999);
        let axes: Vec<usize> = (1..=naxis).map(|n| int(&std::format!("NAXIS{n}"), 0).max(0) as usize).collect();
        let step = bitpix.unsigned_abs() as usize / 8;
        let elements = if axes.is_empty() { Some(0) } else { axes.iter().try_fold(1usize, |a, &b| a.checked_mul(b)) };
        let size = elements
            .and_then(|n| n.checked_add(int("PCOUNT", 0).max(0) as usize))
            .and_then(|n| n.checked_mul(int("GCOUNT", 1).max(1) as usize))
            .and_then(|n| n.checked_mul(step))
            .ok_or_else(truncated)?;
        at = data.saturating_add(size.div_ceil(BLOCK).saturating_mul(BLOCK));
        // 表格等其他延伸區塊不是影像。
        if text("XTENSION").is_some_and(|x| x != "IMAGE") || naxis < 2 || axes[0] == 0 || axes[1] == 0 {
            continue;
        }
        let (w, h) = (axes[0], axes[1]);
        let planes = if naxis == 2 { 1 } else { axes[2] };
        if planes != 1 && planes != 3 {
            continue;
        }
        let count = w.checked_mul(h).and_then(|n| n.checked_mul(planes)).filter(|&n| n <= MAX_PIXELS).ok_or_else(|| err("the image size is not supported"))?;
        total = total.checked_add(count).filter(|&n| n <= MAX_PIXELS).ok_or_else(|| err("the image size is not supported"))?;
        let raw = bytes.get(data..).and_then(|d| d.get(..count * step)).ok_or_else(truncated)?;
        let (scale, zero) = (float("BSCALE", 1.0), float("BZERO", 0.0));
        let blank: Option<i64> = text("BLANK").and_then(|v| v.parse().ok());
        let values = raw
            .chunks_exact(step)
            .map(|b| {
                let integer = |v: i64| if blank == Some(v) { f64::NAN } else { v as f64 * scale + zero };
                match bitpix {
                    8 => integer(i64::from(b[0])),
                    16 => integer(i64::from(i16::from_be_bytes([b[0], b[1]]))),
                    32 => integer(i64::from(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))),
                    -32 => f64::from(f32::from_be_bytes([b[0], b[1], b[2], b[3]])) * scale + zero,
                    _ => f64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) * scale + zero,
                }
            })
            .collect();
        hdus.push(Hdu { w, h, bitpix, color: planes == 3, values });
    }
    Ok(hdus)
}

fn load_fits(bytes: &[u8]) -> Result<LoadedImage> {
    if !bytes.starts_with(b"SIMPLE") {
        return Err(truncated());
    }
    let hdus = read_hdus(bytes)?;
    let first = hdus.first().ok_or_else(|| err("the FITS file has no displayable images"))?;
    let (format, gray) = (first.bitpix, !first.color);
    let (precision, buffer_format) = match format {
        8 => (Precision::U8, PixelFormat::RGBA8),
        16 => (Precision::U16, PixelFormat::new(ColorModel::Rgb, Precision::U16, AlphaMode::Straight)),
        _ => (Precision::F32, PixelFormat::RGBA_F32),
    };
    let size = Size { w: hdus.iter().map(|h| h.w).max().unwrap_or(1) as u32, h: hdus.iter().map(|h| h.h).max().unwrap_or(1) as u32 };
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut layers = Vec::new();
    for (n, hdu) in hdus.iter().enumerate() {
        // 範圍跨 HDU 累積。
        for &v in hdu.values.iter().filter(|v| v.is_finite()) {
            (low, high) = (low.min(v), high.max(v));
        }
        let normalize = |v: f64| {
            let v = if v.is_nan() { 0.0 } else { v };
            (if low < high { (v - low) / (high - low) } else { v }).clamp(0.0, 1.0) as f32
        };
        let plane = hdu.w * hdu.h;
        let mut data = Vec::new();
        for y in (0..hdu.h).rev() {
            for x in 0..hdu.w {
                let at = y * hdu.w + x;
                let rgb: [f32; 3] = std::array::from_fn(|c| normalize(hdu.values[at + if hdu.color { c * plane } else { 0 }]));
                for v in rgb.into_iter().chain([1.0]) {
                    match precision {
                        Precision::U8 => data.push((v * 255.0 + 0.5) as u8),
                        Precision::U16 => data.extend(((v * 65535.0 + 0.5) as u16).to_le_bytes()),
                        // 檔案裡的值是編碼後的,浮點文件存線性光。
                        _ => data.extend(if data.len() % 16 == 12 { v } else { crate::fcomp::decode(v) }.to_le_bytes()),
                    }
                }
            }
        }
        let mut layer = single_layer(Size { w: hdu.w as u32, h: hdu.h as u32 }, data, false, None, None).layers.remove(0);
        if let LoadedContent::Raster(buffer) = &mut layer.content {
            buffer.format = buffer_format;
        }
        layer.name = if n == 0 { "Background".into() } else { "FITS HDU".into() };
        layer.offset = Point { x: 0, y: 0 };
        layers.insert(0, layer);
    }
    let mut image = single_layer(size, Vec::new(), false, None, None);
    image.layers = layers;
    image.format = PixelFormat::new(if gray { ColorModel::Gray } else { ColorModel::Rgb }, precision, AlphaMode::Straight);
    if precision == Precision::F32 {
        image.color_space = ColorSpace::LINEAR_SRGB;
    }
    Ok(image)
}

fn card(out: &mut Vec<u8>, key: &str, value: &str) {
    out.extend(std::format!("{key:<8}= {value:>20}{:<50}", "").bytes());
}

/// 合併後的影像;FITS 沒有透明度,透明處墊白。
fn save_fits(input: &SaveInput<'_>) -> Result<Vec<u8>> {
    let p = (input.read_layer)(None)?;
    let (w, h) = (p.size.w as usize, p.size.h as usize);
    let channels = if input.info.format.is_gray() { 1 } else { 3 };
    let bitpix: i32 = match p.format.precision {
        Precision::U8 => 8,
        Precision::U16 => 16,
        _ => -32,
    };
    // 每個像素的 RGBA,編碼值 0..1。
    let pixels: Vec<[f32; 4]> = match p.format.precision {
        Precision::U8 => p.data.chunks_exact(4).map(|c| std::array::from_fn(|i| f32::from(c[i]) / 255.0)).collect(),
        Precision::U16 => p.data.chunks_exact(8).map(|c| std::array::from_fn(|i| f32::from(u16::from_le_bytes([c[i * 2], c[i * 2 + 1]])) / 65535.0)).collect(),
        _ => p
            .data
            .chunks_exact(16)
            .map(|c| {
                let f = |i: usize| f32::from_le_bytes([c[i * 4], c[i * 4 + 1], c[i * 4 + 2], c[i * 4 + 3]]);
                [crate::fcomp::encode(f(0)), crate::fcomp::encode(f(1)), crate::fcomp::encode(f(2)), f(3)]
            })
            .collect(),
    };
    if pixels.len() < w * h {
        return Err(truncated());
    }
    let mut out = Vec::new();
    card(&mut out, "SIMPLE", "T");
    card(&mut out, "BITPIX", &bitpix.to_string());
    card(&mut out, "NAXIS", if channels == 1 { "2" } else { "3" });
    card(&mut out, "NAXIS1", &w.to_string());
    card(&mut out, "NAXIS2", &h.to_string());
    if channels == 3 {
        card(&mut out, "NAXIS3", "3");
    }
    if bitpix == 16 {
        card(&mut out, "BZERO", "32768");
    }
    out.extend(std::format!("{:<80}{:<80}", "HISTORY THIS FITS FILE WAS GENERATED BY GIMP-RUST", "END").bytes());
    out.resize(out.len().div_ceil(BLOCK) * BLOCK, b' ');
    for c in 0..channels {
        for row in pixels.chunks_exact(w).take(h).rev() {
            for px in row {
                let v = (px[c] * px[3] + (1.0 - px[3])).max(0.0);
                match bitpix {
                    8 => out.push((v.min(1.0) * 255.0 + 0.5) as u8),
                    16 => out.extend((((v.min(1.0) * 65535.0 + 0.5) as i32 - 32768) as i16).to_be_bytes()),
                    _ => out.extend(v.to_be_bytes()),
                }
            }
        }
    }
    out.resize(out.len().div_ceil(BLOCK) * BLOCK, 0);
    Ok(out)
}

pub(crate) struct FitsFormat;

impl FileFormat for FitsFormat {
    fn name(&self) -> &str {
        "fits"
    }
    fn extensions(&self) -> &[&str] {
        &["fits", "fit"]
    }
    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"SIMPLE")
    }
    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }
    fn can_write(&self) -> bool {
        true
    }
    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        load_fits(&read_all(source)?)
    }
    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, _options: &Args) -> Result<()> {
        sink.write_all(&save_fits(input)?)?;
        Ok(())
    }
}
