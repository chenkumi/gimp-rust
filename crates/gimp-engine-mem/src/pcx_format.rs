//! PCX 與多頁 DCX(移植自 `plug-ins/common/file-pcx.c`,GPL-3.0-or-later)。
//!
//! DCX 只匯入(GIMP 也沒有 DCX 匯出);匯入時的「覆寫 1 位元調色盤」選項未做,兩色相同時照原始碼改用黑白。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Point, Resolution, Result, Size};

use crate::raster_formats::{err, flattened_rgba8, read_all, single_layer};

pub(crate) struct PcxFormat;
pub(crate) struct DcxFormat;

const MAX_PIXELS: usize = 1 << 28;
const DCX_MAGIC: &[u8] = &[0xb1, 0x68, 0xde, 0x3a];

/// `readline`:RLE 的重複可以跨列,狀態要留著。
struct Lines<'a> {
    data: &'a [u8],
    compressed: bool,
    count: u8,
    value: u8,
}

impl Lines<'_> {
    fn byte(&mut self) -> u8 {
        match self.data.split_first() {
            Some((&b, rest)) => {
                self.data = rest;
                b
            }
            None => 0,
        }
    }

    fn line(&mut self, out: &mut [u8]) {
        for o in out {
            if !self.compressed {
                *o = self.byte();
                continue;
            }
            while self.count == 0 {
                self.value = self.byte();
                if self.value < 0xc0 {
                    self.count = 1;
                } else {
                    self.count = self.value - 0xc0;
                    self.value = self.byte();
                }
                if self.data.is_empty() {
                    break;
                }
            }
            self.count = self.count.saturating_sub(1);
            *o = self.value;
        }
    }
}

fn decode(data: &[u8]) -> Result<LoadedImage> {
    if data.len() < 128 || data[0] != 10 {
        return Err(err("not a PCX file"));
    }
    let le = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
    let (bpp, planes) = (usize::from(data[3]), usize::from(data[65]));
    let (x1, y1, x2, y2) = (le(4), le(6), le(8), le(10));
    if x2 < x1 || y2 < y1 {
        return Err(err("invalid PCX image size"));
    }
    let (w, h) = (usize::from(x2 - x1) + 1, usize::from(y2 - y1) + 1);
    if w.saturating_mul(h) > MAX_PIXELS {
        return Err(err("the PCX image is too large"));
    }
    if !matches!((bpp, planes), (1, 1..=4) | (2 | 4, 1) | (8, 1 | 3 | 4)) {
        return Err(err("unusual PCX flavor"));
    }
    let needed = (w * bpp).div_ceil(8);
    let mut bytes = usize::from(le(66));
    if bytes + 1 < needed || bytes == 0 {
        bytes = needed;
    }
    let mut lines = Lines { data: &data[128..], compressed: data[2] != 0, count: 0, value: 0 };
    // 多留 1:有些舊檔的每列位元組數少 1。
    let mut line = vec![0u8; bytes.max(needed)];
    let mut values = vec![0u8; w * h * if bpp == 8 { planes } else { 1 }];
    for y in 0..h {
        for c in 0..planes {
            lines.line(&mut line[..bytes]);
            if bpp == 8 {
                for x in 0..w {
                    values[(y * w + x) * planes + c] = line[x];
                }
                continue;
            }
            for x in 0..w {
                for b in 0..bpp {
                    let bit = bpp * x + b;
                    if line[bit / 8] & (128 >> (bit % 8)) != 0 {
                        // 1 位元多色版:色版是索引的第 c 位;2、4 位元單色版:高位在前。
                        values[y * w + x] += 1 << (bpp - 1 - b + c);
                    }
                }
            }
        }
    }
    let header_map = |n: usize| data[16..16 + n * 3].chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect::<Vec<_>>();
    let colormap = match (bpp, planes) {
        (8, 3 | 4) => None,
        (8, 1) => data.len().checked_sub(768).map(|at| data[at..].chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()),
        (1, 1) => Some(if data[16..19] == data[19..22] { vec![[0; 3], [255; 3]] } else { header_map(2) }),
        (1, 2) | (2, 1) => Some(header_map(4)),
        (1, 3) => Some(header_map(8)),
        _ => Some(header_map(16)),
    };
    let rgba: Vec<u8> = match &colormap {
        Some(map) => values.iter().flat_map(|&i| map.get(usize::from(i)).map_or([0, 0, 0, 255], |c| [c[0], c[1], c[2], 255])).collect(),
        None if planes == 3 => values.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        None => values,
    };
    let dpi = |v: u16| if v >= 1 { f64::from(v) } else { 72.0 };
    let size = Size { w: w as u32, h: h as u32 };
    let mut image = single_layer(size, rgba, planes == 4, None, Some(Resolution { x: dpi(le(12)), y: dpi(le(14)) }));
    image.colormap = colormap;
    image.layers[0].offset = Point { x: x1.into(), y: y1.into() };
    Ok(image)
}

/// `writeline`:最多 63 個相同值一組;單一個小於 0xC0 的值直接寫。
fn rle(out: &mut Vec<u8>, line: &[u8]) {
    let mut rest = line;
    while let Some(&value) = rest.first() {
        let n = rest.iter().take(63).take_while(|&&v| v == value).count();
        if n > 1 || value >= 0xc0 {
            out.push(0xc0 | n as u8);
        }
        out.push(value);
        rest = &rest[n..];
    }
}

impl FileFormat for PcxFormat {
    fn name(&self) -> &str {
        "pcx"
    }

    fn extensions(&self) -> &[&str] {
        &["pcx", "pcc"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        matches!(header, [10, 0..=5, 1, 1 | 2 | 4 | 8, ..])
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

    /// 索引色寫 1 / 4 / 8 位元,灰階寫 8 位元加灰階調色盤,其他寫 24 位元。透明處疊到背景色上。
    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let (w, h, rgba) = flattened_rgba8(input)?;
        if w > 65535 || h > 65535 {
            return Err(err("PCX images are limited to 65535 pixels per side"));
        }
        let background = ["background-r", "background-g", "background-b"].map(|n| (crate::raster_formats::number(options, n).unwrap_or(1.0).clamp(0.0, 1.0) * 255.0) as u32);
        let rgb: Vec<[u8; 3]> = rgba
            .chunks_exact(4)
            .map(|p| std::array::from_fn(|c| ((u32::from(p[c]) * u32::from(p[3]) + background[c] * u32::from(255 - p[3]) + 127) / 255) as u8))
            .collect();
        let info = input.info;
        let map = info.colormap.as_deref().filter(|m| !m.is_empty());
        let gray = map.is_none() && info.format.is_gray();
        let (w, h) = (w as usize, h as usize);
        let (bpp, planes) = match map.map(|m| m.len()) {
            Some(n) if n > 16 => (8, 1),
            Some(n) if n > 2 => (4, 1),
            Some(_) => (1, 1),
            None if gray => (8, 1),
            None => (8, 3),
        };
        let used = (w * bpp).div_ceil(8);
        let bytes = used + used % 2;
        let mut header = vec![10u8, 5, 1, bpp as u8];
        let dpi = |v: f64| v.round().clamp(1.0, 65535.0) as u16;
        for v in [0, 0, (w - 1) as u16, (h - 1) as u16, dpi(info.resolution.x), dpi(info.resolution.y)] {
            header.extend_from_slice(&v.to_le_bytes());
        }
        let mut header_map = [0u8; 48];
        if let Some(map) = map.filter(|m| m.len() <= 16) {
            header_map.iter_mut().zip(map.iter().flatten()).for_each(|(d, s)| *d = *s);
        }
        header.extend_from_slice(&header_map);
        header.extend_from_slice(&[0, planes as u8]);
        header.extend_from_slice(&(bytes as u16).to_le_bytes());
        header.extend_from_slice(&(if gray { 2u16 } else { 1 }).to_le_bytes());
        header.resize(128, 0);
        let index = |c: &[u8; 3]| map.map_or(c[0], |m| m.iter().position(|e| e == c).unwrap_or(0) as u8);
        let mut out = header;
        for row in rgb.chunks_exact(w).take(h) {
            for plane in 0..planes {
                let line: Vec<u8> = match bpp {
                    8 if planes == 3 => row.iter().map(|c| c[plane]).collect(),
                    8 => row.iter().map(index).collect(),
                    _ => {
                        let mut line = vec![0u8; used];
                        for (x, c) in row.iter().enumerate() {
                            line[x * bpp / 8] |= index(c) << (8 - bpp - x * bpp % 8);
                        }
                        line
                    }
                };
                rle(&mut out, &line);
                if bytes > used {
                    out.push(0);
                }
            }
        }
        if bpp == 8 && planes == 1 {
            out.push(0x0c);
            for i in 0..256 {
                out.extend_from_slice(&map.map_or([i as u8; 3], |m| m.get(i).copied().unwrap_or([0; 3])));
            }
        }
        sink.write_all(&out)?;
        Ok(())
    }
}

impl FileFormat for DcxFormat {
    fn name(&self) -> &str {
        "dcx"
    }

    fn extensions(&self) -> &[&str] {
        &["dcx"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(DCX_MAGIC)
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities { layers: true, ..Default::default() }
    }

    fn can_write(&self) -> bool {
        false
    }

    /// 第一頁決定影像,其後各頁疊在上面,名稱是檔名。
    fn load(&self, source: &mut dyn Read, path_hint: Option<&Path>) -> Result<LoadedImage> {
        let data = read_all(source)?;
        let name = path_hint.and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("Page").to_owned();
        // 位移表最多 1023 項,以 0 結束。
        let mut offsets = data.get(4..).unwrap_or_default().chunks_exact(4).take(1023).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).take_while(|&o| o != 0);
        let page = |at: usize| data.get(at..).ok_or_else(|| err("DCX image offset exceeds the file size")).and_then(decode);
        let mut image = page(offsets.next().ok_or_else(|| err("the DCX file has no image"))?)?;
        let mut pixels = image.size.w as usize * image.size.h as usize;
        for at in offsets {
            // 後面的頁壞掉時保留已讀到的。
            let Ok(mut next) = page(at) else { break };
            pixels += next.size.w as usize * next.size.h as usize;
            if pixels > MAX_PIXELS {
                break;
            }
            if next.colormap != image.colormap {
                image.colormap = None;
            }
            let mut layer = next.layers.remove(0);
            layer.name = name.clone();
            image.layers.insert(0, layer);
        }
        Ok(image)
    }

    fn save(&self, _input: &SaveInput<'_>, _sink: &mut dyn Write, _options: &Args) -> Result<()> {
        Err(err("DCX files cannot be written"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_bit_indexed_pixels_and_runs_are_decoded() {
        let mut file = vec![10u8, 5, 1, 4, 0, 0, 0, 0, 3, 0, 0, 0, 72, 0, 72, 0];
        file.extend_from_slice(&[0, 0, 0, 255, 0, 0, 0, 255, 0]);
        file.resize(128, 0);
        file[65] = 1;
        file[66] = 2;
        // 一列 4 個像素:1、2、2、1。
        file.extend_from_slice(&[0x12, 0x21]);
        let image = decode(&file).unwrap();
        let gimp_engine::extension::LoadedContent::Raster(p) = &image.layers[0].content else { panic!() };
        assert_eq!(p.data, [255, 0, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255]);
        let mut out = Vec::new();
        rle(&mut out, &[7, 7, 7, 200, 1]);
        assert_eq!(out, [0xc3, 7, 0xc1, 200, 1]);
    }
}
