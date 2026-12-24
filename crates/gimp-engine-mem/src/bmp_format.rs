// SPDX-License-Identifier: GPL-3.0-or-later
//! BMP:實作 `FileFormat`。
//!
//! 移植自 GIMP `plug-ins/file-bmp/bmp-load.c`(`load_image`、`ReadImage`、`load_rgb`、`load_indexed`、
//! `load_rle`)與 `bmp-export.c`(`export_image`、`write_image`)。匯出照預設值:有 alpha 為 32 位元
//! (A8 R8 G8 B8)、否則 24 位元;灰階為 8 位元灰色表;索引色依色數為 1 / 4 / 8 位元;不做 RLE;
//! 寫 BITMAPV5HEADER 的 sRGB 色彩空間。
//!
//! 未對齊:
//! - 不讀 OS/2 的 1 位元 Huffman 與 64 位元浮點;
//! - 通道超過 8 位元的 16 / 32 位元檔一律開成 16 位元(GIMP:超過 16 位元開成 32 位元整數);
//! - 沒有匯出選項(16 位元格式、RLE、不寫色彩空間);灰階的透明處照灰階值寫出。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedContent, LoadedImage, SaveInput};
use gimp_engine::{EngineError, FileFormat, FormatCapabilities, PixelFormat, Resolution, Result, Size};

use crate::raster_formats::{err, flattened_rgba8, read_all, single_layer};

pub struct BmpFormat;

const BI_RGB: u32 = 0;
const BI_RLE8: u32 = 1;
const BI_RLE4: u32 = 2;
const BI_BITFIELDS: u32 = 3;
const BI_JPEG: u32 = 4;
const BI_ALPHABITFIELDS: u32 = 6;
/// 單邊上限(`GIMP_MAX_IMAGE_SIZE`)與這裡能配置的總像素數。
const MAX_SIDE: u32 = 524_288;
const MAX_PIXELS: u64 = 1 << 28;

fn bad() -> EngineError {
    err("not a valid BMP file")
}

fn u16_at(b: &[u8], i: usize) -> u32 {
    b.get(i..i + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]) as u32)
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    b.get(i..i + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

struct Header {
    width: u32,
    height: u32,
    top_down: bool,
    bpp: u32,
    compression: u32,
    /// RGBA 的位元遮罩(16 / 24 / 32 位元)。
    masks: [u32; 4],
    colormap: Vec<[u8; 3]>,
    resolution: Option<Resolution>,
    data: usize,
}

fn header(bytes: &[u8]) -> Result<Header> {
    if !matches!(bytes.get(..2), Some(b"BM" | b"BA" | b"IC" | b"PT" | b"CI" | b"CP")) {
        return Err(bad());
    }
    // `BA` 是 OS/2 的陣列檔頭,跳過(每個 14 位元組)。
    let mut base = 0;
    while bytes.get(base..base + 2) == Some(b"BA") {
        base += 14;
    }
    let b = bytes.get(base..).ok_or_else(bad)?;
    let data = u32_at(b, 10) as usize;
    let size = u32_at(b, 14) as usize;
    if size < 12 || b.len() < 14 + size {
        return Err(bad());
    }
    let h = &b[14..14 + size];
    let core = size == 12;
    if !core && size < 16 {
        return Err(bad());
    }
    let (width, height, planes, bpp) = if core {
        (u16_at(h, 4) as i16 as i32, u16_at(h, 6) as i16 as i32, u16_at(h, 8), u16_at(h, 10))
    } else {
        (u32_at(h, 4) as i32, u32_at(h, 8) as i32, u16_at(h, 12), u16_at(h, 14))
    };
    let field = |i: usize| if core { 0 } else { u32_at(h, i) };
    let mut compression = field(16);
    // OS/2 2.x 用同樣的數字表示不同的壓縮:Huffman(不支援)與 RLE24。
    let os2_rle24 = size <= 64 && compression == BI_JPEG && bpp == 24;
    if size <= 64 && compression == BI_BITFIELDS && bpp == 1 {
        return Err(err("OS/2 Huffman compressed BMP files are not supported"));
    }
    let mut masks = [field(40), field(44), field(48), field(52)];
    let mut after = base + 14 + size;
    if size <= 40 && matches!(compression, BI_BITFIELDS | BI_ALPHABITFIELDS) {
        let n = if compression == BI_BITFIELDS { 3 } else { 4 };
        for (i, m) in masks.iter_mut().enumerate().take(n) {
            *m = u32_at(bytes, after + i * 4);
        }
        after += n * 4;
    }
    let mut colormap = Vec::new();
    match bpp {
        1 | 2 | 4 | 8 => {
            let fits = matches!(compression, BI_RGB) || (compression == BI_RLE4 && bpp == 4) || (compression == BI_RLE8 && bpp == 8);
            if !fits {
                return Err(err("unsupported compression in BMP file"));
            }
            let entry = if core { 3 } else { 4 };
            let room = data.saturating_sub(size + 14) / entry;
            let used = field(32) as usize;
            let n = if used == 0 { 1 << bpp } else { used }.min(256).min(room);
            if n < 1 {
                return Err(bad());
            }
            for i in 0..n {
                let c = bytes.get(after + i * entry..after + i * entry + 3).ok_or_else(bad)?;
                colormap.push([c[2], c[1], c[0]]);
            }
        }
        16 | 24 | 32 => match compression {
            BI_BITFIELDS | BI_ALPHABITFIELDS => {}
            BI_RGB => masks = if bpp == 16 { [0x7c00, 0x03e0, 0x001f, 0] } else { [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0] },
            _ if os2_rle24 => masks = [0; 4],
            _ => return Err(err("unsupported compression in BMP file")),
        },
        _ => return Err(err("unsupported bit depth in BMP file")),
    }
    if os2_rle24 {
        compression = BI_JPEG;
    }
    let (w, rows) = (width, height.unsigned_abs());
    if planes != 1 || w < 1 || w as u32 > MAX_SIDE || height == 0 || rows > MAX_SIDE || w as u64 * rows as u64 > MAX_PIXELS {
        return Err(bad());
    }
    let (xp, yp) = (field(24) as i32, field(28) as i32);
    let resolution = (xp > 0 && yp > 0).then(|| Resolution { x: xp as f64 * 0.0254, y: yp as f64 * 0.0254 });
    Ok(Header { width: w as u32, height: rows, top_down: height < 0, bpp, compression, masks, colormap, resolution, data: base.max(data) })
}

/// RLE 解碼結果:每個像素的索引或 RGB,以及有沒有寫到(沒寫到的是透明)。
fn rle(h: &Header, src: &[u8]) -> (Vec<[u8; 4]>, bool) {
    let (w, rows) = (h.width as usize, h.height as usize);
    let mut out = vec![[0u8; 4]; w * rows];
    let (mut x, mut y, mut i, mut needs_alpha) = (0usize, 0usize, 0usize, false);
    let rgb = h.bpp == 24;
    let mut next = |n: usize| {
        let s = src.get(i..i + n);
        i += n;
        s
    };
    loop {
        let Some(&[count, value]) = next(2) else { return (out, true) };
        if count != 0 {
            let extra = if rgb {
                let Some(e) = next(2) else { return (out, true) };
                [e[0], e[1]]
            } else {
                [0; 2]
            };
            for j in 0..count as usize {
                if x >= w || y >= rows {
                    break;
                }
                out[y * w + x] = match h.bpp {
                    4 => [if j % 2 == 0 { value >> 4 } else { value & 0x0f }, 0, 0, 255],
                    24 => [extra[1], extra[0], value, 255],
                    _ => [value, 0, 0, 255],
                };
                x += 1;
            }
        } else if value > 2 {
            let n = value as usize;
            let bytes = match h.bpp {
                4 => n.div_ceil(2),
                24 => n * 3,
                _ => n,
            };
            let Some(run) = next(bytes) else { return (out, true) };
            for j in 0..n {
                if x >= w || y >= rows {
                    break;
                }
                out[y * w + x] = match h.bpp {
                    4 => [if j % 2 == 0 { run[j / 2] >> 4 } else { run[j / 2] & 0x0f }, 0, 0, 255],
                    24 => [run[j * 3 + 2], run[j * 3 + 1], run[j * 3], 255],
                    _ => [run[j], 0, 0, 255],
                };
                x += 1;
            }
            // 補到 16 位元邊界(`bmp-load.c` 依像素數判斷,24 位元也一樣)。
            if (if h.bpp == 4 { n.div_ceil(2) } else { n }) % 2 == 1 && next(1).is_none() {
                return (out, true);
            }
        } else if value == 0 {
            needs_alpha |= x < w;
            x = 0;
            y += 1;
            if y >= rows {
                return (out, needs_alpha);
            }
        } else if value == 1 {
            return (out, needs_alpha || x < w || y + 1 < rows);
        } else {
            let Some(&[dx, dy]) = next(2) else { return (out, true) };
            let (dx, dy) = (dx as usize, dy as usize);
            if dx >= w.saturating_sub(x) || dy >= rows - 1 - y {
                return (out, true);
            }
            needs_alpha |= dx + dy > 0;
            x += dx;
            y += dy;
        }
    }
}

/// 解出 `LoadedImage`。
fn decode(bytes: &[u8]) -> Result<LoadedImage> {
    let h = header(bytes)?;
    let (w, rows) = (h.width as usize, h.height as usize);
    let size = Size { w: h.width, h: h.height };
    let src = bytes.get(h.data..).unwrap_or(&[]);
    // 色表超過兩色且全是灰色的開成灰階影像。
    let gray = h.colormap.len() > 2 && h.colormap.iter().all(|c| c[0] == c[1] && c[1] == c[2]);
    let color = |index: u8, alpha: u8| {
        let c = h.colormap[(index as usize).min(h.colormap.len() - 1)];
        [c[0], c[1], c[2], alpha]
    };
    let stride = (w * h.bpp as usize).div_ceil(32) * 4;
    // 檔案裡的列順序;檔案太短時剩下的列留透明。
    let file_row = |y: usize| src.get(y * stride..(y + 1) * stride);
    let flip = |y: usize| if h.top_down { y } else { rows - 1 - y };

    let mut deep = false;
    let mut has_alpha = false;
    let mut data;
    if matches!(h.compression, BI_RLE4 | BI_RLE8 | BI_JPEG) {
        let (pixels, needs_alpha) = rle(&h, src);
        has_alpha = needs_alpha || h.compression == BI_JPEG;
        data = vec![0u8; w * rows * 4];
        for y in 0..rows {
            for x in 0..w {
                let p = pixels[y * w + x];
                let mut out = if h.bpp == 24 { p } else { color(p[0], p[3]) };
                if !has_alpha {
                    out[3] = 255;
                }
                let at = (flip(y) * w + x) * 4;
                data[at..at + 4].copy_from_slice(&out);
            }
        }
    } else if h.bpp <= 8 {
        let bpp = h.bpp as usize;
        data = vec![0u8; w * rows * 4];
        for y in 0..rows {
            let Some(row) = file_row(y) else { break };
            for x in 0..w {
                let shift = 8 - bpp * (x % (8 / bpp) + 1);
                let index = (row[x / (8 / bpp)] >> shift) & ((1u16 << bpp) - 1) as u8;
                let at = (flip(y) * w + x) * 4;
                data[at..at + 4].copy_from_slice(&color(index, 255));
            }
        }
    } else {
        has_alpha = h.masks[3] != 0;
        let channels = if has_alpha { 4 } else { 3 };
        // 每個通道的(位移、最大值、位元數)。
        let parts = h.masks.map(|m| {
            let shift = if m == 0 { 0 } else { m.trailing_zeros() };
            let bits = 32 - (m >> shift).leading_zeros();
            (shift, (((1u64 << bits) - 1) as f64).max(1.0), bits)
        });
        deep = parts[..channels].iter().any(|p| p.2 > 8);
        let unit = if deep { 8 } else { 4 };
        data = vec![0u8; w * rows * unit];
        let step = h.bpp as usize / 8;
        for y in 0..rows {
            let Some(row) = file_row(y) else { break };
            for x in 0..w {
                let px = row[x * step..(x + 1) * step].iter().rev().fold(0u32, |v, &b| v << 8 | b as u32);
                let at = (flip(y) * w + x) * unit;
                for c in 0..4 {
                    let d = if c < channels { ((px & h.masks[c]) >> parts[c].0) as f64 / parts[c].1 } else { 1.0 };
                    if deep {
                        data[at + c * 2..at + c * 2 + 2].copy_from_slice(&((d * 65535.0 + 0.5) as u16).to_le_bytes());
                    } else {
                        data[at + c] = (d * 255.0 + 0.5) as u8;
                    }
                }
            }
        }
    }

    let mut image = single_layer(size, data, has_alpha, None, h.resolution);
    let format = if deep {
        PixelFormat::RGBA16
    } else if gray {
        PixelFormat::GRAY_A8
    } else {
        PixelFormat::RGBA8
    };
    image.format = format;
    if let LoadedContent::Raster(buffer) = &mut image.layers[0].content {
        buffer.format = format;
    }
    if !gray && h.bpp <= 8 {
        image.colormap = Some(h.colormap);
    }
    Ok(image)
}

/// 匯出的像素種類(GIMP 的 drawable type)。
enum Kind {
    Rgb { alpha: bool },
    Gray,
    Indexed(Vec<[u8; 3]>),
}

fn encode(size: (u32, u32), rgba: &[u8], kind: Kind, resolution: Resolution) -> Vec<u8> {
    let (w, rows) = (size.0 as usize, size.1 as usize);
    let (bpp, colormap): (u32, Vec<[u8; 3]>) = match &kind {
        Kind::Rgb { alpha } => (if *alpha { 32 } else { 24 }, vec![]),
        Kind::Gray => (8, (0..=255).map(|g| [g; 3]).collect()),
        Kind::Indexed(c) => (if c.len() > 16 { 8 } else if c.len() > 2 { 4 } else { 1 }, c.clone()),
    };
    let stride = (w * bpp as usize).div_ceil(32) * 4;
    let offset = 54 + colormap.len() * 4 + 16 + 68;
    let ppm = |v: f64| (v * 100.0 / 2.54 + 0.5) as u32;
    let mut out = Vec::with_capacity(offset + stride * rows);
    let put = |v: u32, out: &mut Vec<u8>| out.extend_from_slice(&v.to_le_bytes());
    out.extend_from_slice(b"BM");
    put((offset + stride * rows) as u32, &mut out);
    put(0, &mut out);
    put(offset as u32, &mut out);
    put(40 + 16 + 68, &mut out);
    put(w as u32, &mut out);
    put(rows as u32, &mut out);
    put(1 | bpp << 16, &mut out);
    put(if bpp == 32 { BI_BITFIELDS } else { BI_RGB }, &mut out);
    put((stride * rows) as u32, &mut out);
    put(ppm(resolution.x), &mut out);
    put(ppm(resolution.y), &mut out);
    put(colormap.len() as u32, &mut out);
    put(colormap.len() as u32, &mut out);
    for mask in [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, if bpp == 32 { 0xff00_0000 } else { 0 }] {
        put(mask, &mut out);
    }
    // bV5CSType = LCS_sRGB,端點與 gamma 為 0,intent = LCS_GM_GRAPHICS。
    put(0x7352_4742, &mut out);
    for _ in 0..12 {
        put(0, &mut out);
    }
    put(2, &mut out);
    for _ in 0..3 {
        put(0, &mut out);
    }
    for c in &colormap {
        out.extend_from_slice(&[c[2], c[1], c[0], 0]);
    }
    for y in (0..rows).rev() {
        let row = &rgba[y * w * 4..(y + 1) * w * 4];
        let start = out.len();
        match &kind {
            Kind::Rgb { alpha: true } => row.chunks_exact(4).for_each(|p| out.extend_from_slice(&[p[2], p[1], p[0], p[3]])),
            Kind::Rgb { alpha: false } => row.chunks_exact(4).for_each(|p| out.extend_from_slice(&[p[2], p[1], p[0]])),
            Kind::Gray => out.extend(row.chunks_exact(4).map(|p| p[0])),
            Kind::Indexed(c) => {
                let per = 8 / bpp as usize;
                for group in row.chunks(per * 4) {
                    let byte = group.chunks_exact(4).enumerate().fold(0u8, |byte, (i, p)| {
                        let index = c.iter().position(|e| e[..] == p[..3]).unwrap_or(0) as u8;
                        byte | index << (8 - bpp as usize * (i + 1))
                    });
                    out.push(byte);
                }
            }
        }
        out.resize(start + stride, 0);
    }
    out
}

impl FileFormat for BmpFormat {
    fn name(&self) -> &str {
        "bmp"
    }

    fn extensions(&self) -> &[&str] {
        &["bmp"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"BM")
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        decode(&read_all(source)?)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, _options: &Args) -> Result<()> {
        let (w, h, rgba) = flattened_rgba8(input)?;
        let info = input.info;
        let kind = if let Some(c) = &info.colormap {
            Kind::Indexed(c.to_vec())
        } else if info.format.is_gray() {
            Kind::Gray
        } else {
            // 只有一個沒有 alpha 的圖層時,GIMP 匯出的是 RGB。
            Kind::Rgb { alpha: !(info.layers.len() == 1 && !info.layers[0].has_alpha) }
        };
        sink.write_all(&encode((w, h), &rgba, kind, info.resolution))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gimp_engine::extension::PixelBuffer;

    fn pixels(image: &LoadedImage) -> &PixelBuffer {
        match &image.layers[0].content {
            LoadedContent::Raster(b) => b,
            _ => panic!("expected a raster layer"),
        }
    }

    #[test]
    fn written_files_read_back_with_the_gimp_defaults() {
        let rgba = [10, 20, 30, 255, 40, 50, 60, 128, 70, 80, 90, 0, 1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255];
        let res = Resolution { x: 300.0, y: 300.0 };
        let with_alpha = encode((3, 2), &rgba, Kind::Rgb { alpha: true }, res);
        assert_eq!((u32_at(&with_alpha, 14), u16_at(&with_alpha, 28), u32_at(&with_alpha, 30)), (124, 32, BI_BITFIELDS));
        let back = decode(&with_alpha).unwrap();
        assert_eq!(pixels(&back).data, rgba);
        assert!(back.layers[0].has_alpha);
        assert!((back.resolution.unwrap().x - 300.0).abs() < 0.02);

        let opaque = encode((3, 2), &rgba, Kind::Rgb { alpha: false }, res);
        assert_eq!((u16_at(&opaque, 28), u32_at(&opaque, 30)), (24, BI_RGB));
        let back = decode(&opaque).unwrap();
        assert!(!back.layers[0].has_alpha);
        assert_eq!(pixels(&back).data[4..8], [40, 50, 60, 255]);

        // 三色的索引色:4 位元;開回來保留色表。
        let map = vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]];
        let indexed: Vec<u8> = [2, 0, 1].iter().flat_map(|&i: &usize| [map[i][0], map[i][1], map[i][2], 255]).collect();
        let file = encode((3, 1), &indexed, Kind::Indexed(map.clone()), res);
        assert_eq!(u16_at(&file, 28), 4);
        let back = decode(&file).unwrap();
        assert_eq!(back.colormap, Some(map));
        assert_eq!(pixels(&back).data, indexed);
    }

    #[test]
    fn rle8_pixels_that_are_never_written_stay_transparent() {
        // 4 x 2,色表:紅、綠。下面那列:寫兩個綠後列尾;上面那列:四個紅後影像結束。
        let mut f = Vec::new();
        let data = [2u8, 1, 0, 0, 4, 0, 0, 1];
        let offset = 14 + 40 + 8;
        f.extend_from_slice(b"BM");
        for v in [(offset + data.len()) as u32, 0, offset as u32, 40, 4, 2, 1 | 8 << 16, BI_RLE8, data.len() as u32, 0, 0, 2, 0] {
            f.extend_from_slice(&v.to_le_bytes());
        }
        f.extend_from_slice(&[0, 0, 255, 0, 0, 255, 0, 0]);
        f.extend_from_slice(&data);
        let image = decode(&f).unwrap();
        assert!(image.layers[0].has_alpha);
        let p = &pixels(&image).data;
        assert_eq!(p[..4], [255, 0, 0, 255]);
        assert_eq!(p[16..20], [0, 255, 0, 255]);
        assert_eq!(p[24 + 3], 0);
    }
}
