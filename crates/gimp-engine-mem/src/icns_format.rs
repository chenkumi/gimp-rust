// SPDX-License-Identifier: GPL-3.0-or-later
//! Apple Icon Image(`.icns`)讀寫。
//!
//! 移植自 GIMP `plug-ins/file-icns/`:`file-icns-data.c`(型別表與色表,色表在 `icns_colors.bin`)、
//! `file-icns-load.c`(`icns_slurp`、`icns_decompress`、`icns_attach_image`)、`file-icns-export.c`
//! (`icns_export_image`、`icns_compress`)。
//!
//! 未對齊:圖示裡 PNG 帶的色彩描述檔不讀;匯出的 PNG 不帶描述檔;匯出跳過尺寸不合的圖層
//! (GIMP 在對話框讓使用者確認)。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedContent, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Point, Result, Size};

use crate::raster_formats::{err, read_all, single_layer, to_rgba8};

/// (型別, 邊長寬, 高, 位元數(0 = PNG / JP2 / ARGB), 遮罩型別, 是不是 Mac OS X 之後的格式)。
type IconType = (&'static [u8; 4], u32, u32, u32, Option<&'static [u8; 4]>, bool);

const TYPES: [IconType; 36] = [
    (b"ICON", 32, 32, 1, None, false),
    (b"icm#", 12, 12, 1, Some(b"icm#"), false),
    (b"ics#", 16, 16, 1, Some(b"ics#"), false),
    (b"ICN#", 32, 32, 1, Some(b"ICN#"), false),
    (b"ich#", 48, 48, 1, Some(b"ich#"), false),
    (b"icm4", 12, 12, 4, Some(b"icm#"), false),
    (b"ics4", 16, 16, 4, Some(b"ics#"), false),
    (b"icl4", 32, 32, 4, Some(b"ICN#"), false),
    (b"ich4", 48, 48, 4, Some(b"ich#"), false),
    (b"icm8", 12, 12, 8, Some(b"icm#"), false),
    (b"ics8", 16, 16, 8, Some(b"ics#"), false),
    (b"icl8", 32, 32, 8, Some(b"ICN#"), false),
    (b"ich8", 48, 48, 8, Some(b"ich#"), false),
    (b"is32", 16, 16, 32, Some(b"s8mk"), false),
    (b"il32", 32, 32, 32, Some(b"l8mk"), false),
    (b"ih32", 48, 48, 32, Some(b"h8mk"), false),
    (b"it32", 128, 128, 32, Some(b"t8mk"), false),
    (b"icp4", 16, 16, 32, None, true),
    (b"icp5", 32, 32, 32, None, true),
    (b"icp6", 48, 48, 0, None, true),
    (b"ic07", 128, 128, 0, None, true),
    (b"ic08", 256, 256, 0, None, true),
    (b"ic09", 512, 512, 0, None, true),
    (b"sb24", 24, 24, 0, None, true),
    (b"ic10", 1024, 1024, 0, None, true),
    (b"ic11", 32, 32, 0, None, true),
    (b"ic12", 64, 64, 0, None, true),
    (b"ic13", 256, 256, 0, None, true),
    (b"ic14", 512, 512, 0, None, true),
    (b"icsB", 36, 36, 0, None, true),
    (b"SB24", 48, 48, 0, None, true),
    (b"ic04", 16, 16, 0, None, true),
    (b"ic05", 32, 32, 0, None, true),
    (b"icsb", 18, 18, 0, None, true),
    // 遮罩自己的型別(只在匯出與找遮罩時用到,不建立圖層)。
    (b"s8mk", 16, 16, 8, None, false),
    (b"l8mk", 32, 32, 8, None, false),
];
/// `TYPES` 裡會建立圖層的項數。
const ICONS: usize = 34;

/// 16 色(48 位元組)接著 256 色(768 位元組)。
const COLORS: &[u8; 816] = include_bytes!("icns_colors.bin");

fn corrupt() -> gimp_engine::EngineError {
    err("the icns file is invalid or corrupt")
}

/// 第一個指定型別的資源,含 8 位元組的表頭。
fn resource<'a>(all: &[&'a [u8]], kind: &[u8; 4]) -> Option<&'a [u8]> {
    all.iter().find(|r| r.starts_with(kind)).copied()
}

/// 未壓縮的舊格式。`dest` 原本全為 0:4 位元而沒有遮罩時維持全透明(同 GIMP)。
fn slurp(dest: &mut [u8], bits: u32, icon: &[u8], mask: Option<&[u8]>) -> Option<()> {
    let count = dest.len() / 4;
    let mut at = 8;
    let mut next = |data: &[u8]| -> Option<u8> {
        let v = *data.get(at)?;
        at += 1;
        Some(v)
    };
    let mut bucket = 0u8;
    let mut mask_at = 8;
    for (n, px) in dest.chunks_exact_mut(4).enumerate() {
        match bits {
            1 => {
                if n % 8 == 0 {
                    bucket = next(icon)?;
                }
                let v = if bucket & 0x80 != 0 { 0 } else { 255 };
                bucket <<= 1;
                px[..3].fill(v);
                if mask.is_none() {
                    px[3] = 255;
                }
            }
            4 => {
                if n % 2 == 0 {
                    bucket = next(icon)?;
                }
                let i = usize::from(bucket >> 4) * 3;
                bucket <<= 4;
                px[..3].copy_from_slice(&COLORS[i..i + 3]);
            }
            8 => {
                let i = 48 + usize::from(next(icon)?) * 3;
                px[..3].copy_from_slice(&COLORS[i..i + 3]);
                px[3] = 255;
            }
            _ => {
                for c in px.iter_mut().take(3) {
                    *c = next(icon)?;
                }
                // 檔案裡的第四個位元組丟掉,透明度看遮罩。
                next(icon);
                px[3] = match mask {
                    Some(m) => {
                        mask_at += 1;
                        *m.get(mask_at - 1)?
                    }
                    None => 255,
                };
            }
        }
    }
    // 1 / 4 / 8 位元的遮罩是同型別資源裡接在點陣圖後的 1 位元圖。
    if let Some(mask) = mask.filter(|_| bits != 32) {
        let mut at = 8 + count / 8;
        for (n, px) in dest.chunks_exact_mut(4).enumerate() {
            if n % 8 == 0 {
                bucket = *mask.get(at)?;
                at += 1;
            }
            px[3] = if bucket & 0x80 != 0 { 255 } else { 0 };
            bucket <<= 1;
        }
    }
    Some(())
}

/// 逐色版的 RLE。四色版是 ARGB。
fn decompress(dest: &mut [u8], data: &[u8], mut at: usize, channels: usize, mask: Option<&[u8]>) -> Option<()> {
    let count = dest.len() / 4;
    dest.fill(255);
    for channel in 0..channels {
        let mut out = 0;
        while out < count {
            let run = usize::from(*data.get(at)?);
            at += 1;
            if run & 0x80 != 0 {
                let v = *data.get(at)?;
                at += 1;
                for _ in 0..run - 125 {
                    *dest.get_mut(out * 4 + channel)? = v;
                    out += 1;
                }
            } else {
                for _ in 0..=run {
                    *dest.get_mut(out * 4 + channel)? = *data.get(at)?;
                    at += 1;
                    out += 1;
                }
            }
        }
    }
    if channels == 4 {
        dest.chunks_exact_mut(4).for_each(|p| p.rotate_left(1));
    } else if let Some(mask) = mask {
        for (px, &a) in dest.chunks_exact_mut(4).zip(mask.get(8..8 + count)?) {
            px[3] = a;
        }
    }
    Some(())
}

/// 一個圖示的像素(RGBA8)。PNG / JP2 的大小以內嵌影像為準。
fn decode(kind: &IconType, icon: &[u8], mask: Option<&[u8]>) -> Result<(u32, u32, Vec<u8>)> {
    let &(name, w, h, bits, _, modern) = kind;
    let mut dest = vec![0u8; (w * h * 4) as usize];
    if modern {
        let body = icon.get(8..).ok_or_else(corrupt)?;
        let embedded: Option<&dyn FileFormat> = if body.starts_with(b"\x89PNG") {
            Some(&crate::png_format::PngFormat)
        } else if body.starts_with(b"\x0CjP") || body.get(4..7) == Some(b"jP ") {
            Some(&crate::jp2_format::Jp2Format)
        } else {
            None
        };
        if let Some(format) = embedded {
            let image = format.load(&mut { body }, None)?;
            return match image.layers.into_iter().next().map(|l| l.content) {
                Some(LoadedContent::Raster(buffer)) => to_rgba8(buffer),
                _ => Err(corrupt()),
            };
        }
        if body.starts_with(b"ARGB") {
            // GIMP 只跳過 "ARGB" 四個位元組;`it32` 的前置零不會走到這裡。
            decompress(&mut dest, icon, 12, 4, None).ok_or_else(corrupt)?;
        }
    } else if bits != 32 || icon.len() == (w * h * 4) as usize + 8 {
        slurp(&mut dest, bits, icon, mask).ok_or_else(corrupt)?;
    } else {
        // `it32` 開頭多 4 個零。
        decompress(&mut dest, icon, if name == b"it32" { 12 } else { 8 }, 3, mask).ok_or_else(corrupt)?;
    }
    Ok((w, h, dest))
}

fn load_icns(bytes: &[u8]) -> Result<LoadedImage> {
    if !bytes.starts_with(b"icns") {
        return Err(corrupt());
    }
    let mut all = Vec::new();
    let mut at = 8;
    while let Some(head) = bytes.get(at..at + 8) {
        let size = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if size < 8 {
            break;
        }
        let Some(data) = bytes.get(at..at.saturating_add(size)) else { break };
        all.push(data);
        at += size;
    }
    let mut icons = Vec::new();
    for kind in &TYPES[..ICONS] {
        let Some(icon) = resource(&all, kind.0) else { continue };
        let mask = kind.4.filter(|_| !kind.5).and_then(|m| resource(&all, m));
        // 壞掉的單一圖示跳過,其他照讀。
        if let Ok((w, h, rgba)) = decode(kind, icon, mask) {
            icons.push((String::from_utf8_lossy(kind.0).into_owned(), w, h, rgba));
        }
    }
    if icons.is_empty() {
        return Err(err("the icns file has no usable icons"));
    }
    let size = Size { w: icons.iter().map(|i| i.1).max().unwrap_or(1), h: icons.iter().map(|i| i.2).max().unwrap_or(1) };
    let mut out = single_layer(size, Vec::new(), true, None, None);
    // GIMP 每次都插在最上層,所以型別表後面的在上面。
    out.layers = icons
        .into_iter()
        .rev()
        .map(|(name, w, h, rgba)| {
            let mut layer = single_layer(Size { w, h }, rgba, true, None, None).layers.remove(0);
            layer.name = name;
            layer.offset = Point { x: 0, y: 0 };
            layer
        })
        .collect();
    Ok(out)
}

/// `icns_compress`:R、G、B 依序做 RLE(重複 3–130 個壓成兩個位元組,其餘原樣最多 128 個一段)。
fn compress(rgba: &[u8], (w, h): (u32, u32)) -> Vec<u8> {
    let count = (w * h) as usize;
    let mut out = if (w, h) == (128, 128) { vec![0; 4] } else { Vec::new() };
    for channel in 0..3 {
        let at = |i: usize| rgba[i * 4 + channel];
        let run = |i: usize| (1..130.min(count - i)).find(|&n| at(i + n) != at(i)).unwrap_or(130.min(count - i));
        let mut i = 0;
        while i < count {
            let n = run(i);
            if n >= 3 {
                out.extend([(n - 3) as u8 | 0x80, at(i)]);
                i += n;
                continue;
            }
            let marker = out.len();
            out.push(0);
            let mut raw = 0;
            while i < count {
                let n = run(i);
                if n >= 3 || raw + n > 128 {
                    break;
                }
                out.extend((i..i + n).map(at));
                (raw, i) = (raw + n, i + n);
            }
            out[marker] = (raw - 1) as u8;
        }
    }
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
    out.extend_from_slice(kind);
    out.extend((data.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(data);
}

/// 每個頂層圖層一個圖示,依尺寸選型別;同一型別只寫第一個。16 / 32 / 48 寫舊格式加 8 位元遮罩(相容性),其他寫 PNG。
fn save_icns(input: &SaveInput<'_>) -> Result<Vec<u8>> {
    let mut out = b"icns\0\0\0\0".to_vec();
    let mut written = Vec::new();
    for layer in input.info.layers.iter().filter(|l| !l.floating) {
        let (w, h) = (layer.size.w, layer.size.h);
        let Some(kind) = TYPES[..ICONS].iter().find(|t| t.5 && t.1 == w && t.2 == h) else { continue };
        if written.contains(&kind.0) {
            continue;
        }
        written.push(kind.0);
        let (_, _, rgba) = to_rgba8((input.read_layer)(Some(layer.id))?)?;
        if matches!(kind.0, b"icp4" | b"icp5" | b"icp6") {
            let legacy = TYPES.iter().find(|t| t.1 == w && t.2 == h && t.3 == 32 && !t.5).ok_or_else(corrupt)?;
            chunk(&mut out, legacy.0, &compress(&rgba, (w, h)));
            let alpha: Vec<u8> = rgba.chunks_exact(4).map(|p| p[3]).collect();
            chunk(&mut out, legacy.4.ok_or_else(corrupt)?, &alpha);
        } else {
            let mut png = Vec::new();
            let mut encoder = png::Encoder::new(&mut png, w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Best);
            encoder.write_header().and_then(|mut wr| wr.write_image_data(&rgba)).map_err(err)?;
            chunk(&mut out, kind.0, &png);
        }
    }
    if written.is_empty() {
        return Err(err("no layer has an icon size (16, 18, 24, 32, 36, 48, 64, 128, 256, 512 or 1024 pixels square)"));
    }
    let size = out.len() as u32;
    out[4..8].copy_from_slice(&size.to_be_bytes());
    Ok(out)
}

pub(crate) struct IcnsFormat;

impl FileFormat for IcnsFormat {
    fn name(&self) -> &str {
        "icns"
    }
    fn extensions(&self) -> &[&str] {
        &["icns"]
    }
    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"icns")
    }
    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }
    fn can_write(&self) -> bool {
        true
    }
    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        load_icns(&read_all(source)?)
    }
    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, _options: &Args) -> Result<()> {
        sink.write_all(&save_icns(input)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{compress, decompress};

    #[test]
    fn runs_and_literals_round_trip() {
        // 長重複段、兩個一組的短段與交錯值:原樣段不能超過 128。
        let rgba: Vec<u8> = (0..600u32).flat_map(|i| {
            let v = if i < 200 { 7 } else { (i / 2 % 251) as u8 };
            [v, (i % 256) as u8, 9, 255]
        }).collect();
        let packed = compress(&rgba, (30, 20));
        let mut back = vec![0; rgba.len()];
        decompress(&mut back, &packed, 0, 3, None).unwrap();
        assert_eq!(back, rgba);
    }
}
