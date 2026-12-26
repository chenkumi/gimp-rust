//! DDS 匯入與匯出(移植自 `plug-ins/file-dds`,GPL-3.0-or-later)。
//!
//! 匯入:未壓縮(位元遮罩)、BC1–BC5、BC7(含 DX10 檔頭)、mipmap(預設讀入,每級一層)、立方體與陣列貼圖;
//! 立體貼圖與浮點格式不支援。匯出:合併影像寫成一張,壓縮 `none` / `bc1`…`bc5`、mipmap `none` / `generate`
//! (盒狀濾鏡);BC7、RXGB、YCoCg、立方體 / 陣列匯出與翻轉選項未做。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Result, Size, Value};

use crate::raster_formats::{err, flattened_rgba8, read_all, single_layer};

pub(crate) struct DdsFormat;

const MAX_PIXELS: u64 = 1 << 28;

#[derive(Clone, Copy)]
enum Pixels {
    /// 1、2、3、5、7。
    Block(u8),
    Masked { bytes: usize, masks: [u32; 4], gray: bool },
}

impl Pixels {
    fn size(self, w: u32, h: u32) -> usize {
        match self {
            Pixels::Block(n) => w.div_ceil(4) as usize * h.div_ceil(4) as usize * if matches!(n, 1 | 4) { 8 } else { 16 },
            Pixels::Masked { bytes, .. } => w as usize * h as usize * bytes,
        }
    }
}

fn texpresso_format(n: u8) -> texpresso::Format {
    match n {
        1 => texpresso::Format::Bc1,
        2 => texpresso::Format::Bc2,
        3 => texpresso::Format::Bc3,
        4 => texpresso::Format::Bc4,
        _ => texpresso::Format::Bc5,
    }
}

fn decode_surface(pixels: Pixels, data: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (wu, hu) = (w as usize, h as usize);
    match pixels {
        Pixels::Block(7) => {
            let mut out = vec![0u8; wu * hu * 4];
            let mut block = [0u8; 64];
            for (i, source) in data.chunks_exact(16).enumerate() {
                bcdec_rs::bc7(source, &mut block, 16);
                let (bx, by) = (i % wu.div_ceil(4) * 4, i / wu.div_ceil(4) * 4);
                for y in 0..4.min(hu.saturating_sub(by)) {
                    let n = 4.min(wu - bx) * 4;
                    out[((by + y) * wu + bx) * 4..][..n].copy_from_slice(&block[y * 16..][..n]);
                }
            }
            out
        }
        Pixels::Block(n) => {
            let mut out = vec![0u8; wu * hu * 4];
            texpresso_format(n).decompress(data, wu, hu, &mut out);
            // BC4 是灰階;BC5 只有紅綠兩個色版。
            for p in out.chunks_exact_mut(4) {
                match n {
                    4 => (p[1], p[2], p[3]) = (p[0], p[0], 255),
                    5 => (p[2], p[3]) = (0, 255),
                    _ => {}
                }
            }
            out
        }
        Pixels::Masked { bytes, masks, gray } => data
            .chunks_exact(bytes)
            .flat_map(|source| {
                let v = source.iter().rev().fold(0u32, |v, &b| (v << 8) | u32::from(b));
                let channel = |mask: u32, missing: u8| {
                    if mask == 0 {
                        return missing;
                    }
                    let max = u64::from(mask >> mask.trailing_zeros());
                    ((u64::from((v & mask) >> mask.trailing_zeros()) * 255 + max / 2) / max) as u8
                };
                let r = channel(masks[0], 0);
                let (g, b) = if gray { (r, r) } else { (channel(masks[1], 0), channel(masks[2], 0)) };
                [r, g, b, channel(masks[3], 255)]
            })
            .collect(),
    }
}

fn decode(data: &[u8]) -> Result<LoadedImage> {
    if data.len() < 128 || &data[..4] != b"DDS " {
        return Err(err("not a DDS file"));
    }
    let le = |at: usize| u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    let (h, w, mips, flags, fourcc, caps2) = (le(12), le(16), le(28).clamp(1, 32), le(80), &data[84..88], le(112));
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(err("invalid DDS image size"));
    }
    if caps2 & 0x20_0000 != 0 {
        return Err(err("volume DDS textures are not supported"));
    }
    let (mut start, mut items) = (128usize, 1u32);
    let rgba = [0xff, 0xff00, 0xff_0000, 0xff00_0000];
    let bgra = [0xff_0000, 0xff00, 0xff, 0xff00_0000];
    let unsupported = || err("unsupported DDS pixel format");
    let mut cube = caps2 & 0x200 != 0;
    let pixels = if flags & 4 != 0 {
        match fourcc {
            b"DXT1" => Pixels::Block(1),
            b"DXT2" | b"DXT3" => Pixels::Block(2),
            b"DXT4" | b"DXT5" | b"RXGB" => Pixels::Block(3),
            b"ATI1" | b"BC4U" => Pixels::Block(4),
            b"ATI2" | b"BC5U" => Pixels::Block(5),
            b"DX10" if data.len() >= 148 => {
                start = 148;
                items = le(140).clamp(1, 2048);
                cube = le(136) & 4 != 0;
                match le(128) {
                    70..=72 => Pixels::Block(1),
                    73..=75 => Pixels::Block(2),
                    76..=78 => Pixels::Block(3),
                    79 | 80 => Pixels::Block(4),
                    82 | 83 => Pixels::Block(5),
                    97..=99 => Pixels::Block(7),
                    27..=29 => Pixels::Masked { bytes: 4, masks: rgba, gray: false },
                    87 | 90 | 91 => Pixels::Masked { bytes: 4, masks: bgra, gray: false },
                    61 => Pixels::Masked { bytes: 1, masks: [0xff, 0, 0, 0], gray: true },
                    _ => return Err(unsupported()),
                }
            }
            _ => return Err(unsupported()),
        }
    } else {
        let bits = le(88);
        if !matches!(bits, 8 | 16 | 24 | 32) {
            return Err(unsupported());
        }
        let alpha = if flags & 3 != 0 { le(104) } else { 0 };
        Pixels::Masked { bytes: bits as usize / 8, masks: [le(92), le(96), le(100), alpha], gray: flags & 0x2_0000 != 0 }
    };
    let faces: Vec<&str> = if cube {
        ["(positive x)", "(negative x)", "(positive y)", "(negative y)", "(positive z)", "(negative z)"].iter().enumerate().filter(|(i, _)| caps2 & (0x400 << i) != 0 || start == 148).map(|(_, n)| *n).collect()
    } else {
        vec![""]
    };
    let has_alpha = match pixels {
        Pixels::Block(n) => !matches!(n, 4 | 5),
        Pixels::Masked { masks, .. } => masks[3] != 0,
    };
    let mut layers = Vec::new();
    let mut at = start;
    let mut total = 0u64;
    for item in 0..items {
        for face in &faces {
            let element = if items > 1 { format!("(array element {item})") } else { (*face).to_owned() };
            for level in 0..mips {
                let (lw, lh) = ((w >> level).max(1), (h >> level).max(1));
                let n = pixels.size(lw, lh);
                total += u64::from(lw) * u64::from(lh);
                let Some(body) = data.get(at..at + n).filter(|_| total <= MAX_PIXELS) else {
                    // 後面缺資料時保留已讀到的。
                    if layers.is_empty() {
                        return Err(err("the DDS file is truncated"));
                    }
                    break;
                };
                at += n;
                let mut layer = single_layer(Size { w: lw, h: lh }, decode_surface(pixels, body, lw, lh), has_alpha, None, None).layers.remove(0);
                layer.name = if level == 0 { format!("main surface {element}") } else { format!("mipmap {level} {element}") }.trim_end().to_owned();
                layers.push(layer);
            }
        }
    }
    layers.reverse();
    let mut image = single_layer(Size { w, h }, vec![], has_alpha, None, None);
    image.layers = layers;
    Ok(image)
}

/// 長寬各減半(盒狀濾鏡)。
fn halve(rgba: &[u8], w: u32, h: u32) -> (Vec<u8>, u32, u32) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let out = (0..nh)
        .flat_map(|y| (0..nw).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let at = |dx: u32, dy: u32| (((2 * y + dy).min(h - 1) * w + (2 * x + dx).min(w - 1)) * 4) as usize;
            let spots = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
            std::array::from_fn::<u8, 4, _>(|c| ((spots.iter().map(|&i| u32::from(rgba[i + c])).sum::<u32>() + 2) / 4) as u8)
        })
        .collect();
    (out, nw, nh)
}

impl FileFormat for DdsFormat {
    fn name(&self) -> &str {
        "dds"
    }

    fn extensions(&self) -> &[&str] {
        &["dds"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"DDS ")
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

    /// 選項 `compression-format`(預設 `none`)與 `mipmaps`(`none` / `generate`),名稱同 `dds.c`。
    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let (mut w, mut h, mut rgba) = flattened_rgba8(input)?;
        let text = |name: &str| match options.get(name) {
            Some(Value::String(s)) => s.as_str(),
            _ => "none",
        };
        let block = match text("compression-format") {
            "bc1" => Some(1u8),
            "bc2" => Some(2),
            "bc3" => Some(3),
            "bc4" => Some(4),
            "bc5" => Some(5),
            "none" => None,
            other => return Err(err(format!("DDS compression {other} is not supported"))),
        };
        let gray = input.info.format.is_gray();
        let alpha = !crate::raster_formats::exports_without_alpha(input.info);
        // 未壓縮:灰階寫 L8 / L8A8,彩色寫 BGR8 / BGRA8。
        let bytes: usize = if gray { 1 } else { 3 } + usize::from(alpha);
        let mips = if text("mipmaps") == "generate" { u32::BITS - w.max(h).leading_zeros() } else { 1 };
        let size = |w: u32, h: u32| match block {
            Some(n) => Pixels::Block(n).size(w, h),
            None => w as usize * h as usize * bytes,
        };
        let mut header = [0u32; 31];
        header[0] = 124;
        header[1] = 0x1007 | if block.is_some() { 0x8_0000 } else { 0x8 } | if mips > 1 { 0x2_0000 } else { 0 };
        (header[2], header[3]) = (h, w);
        header[4] = if block.is_some() { size(w, h) as u32 } else { w * bytes as u32 };
        header[6] = if mips > 1 { mips } else { 0 };
        header[18] = 32;
        match block {
            Some(n) => {
                header[19] = 4;
                header[20] = u32::from_le_bytes(*[b"DXT1", b"DXT3", b"DXT5", b"ATI1", b"ATI2"][usize::from(n) - 1]);
            }
            None => {
                header[19] = if gray { 0x2_0000 } else { 0x40 } | u32::from(alpha);
                header[21] = bytes as u32 * 8;
                let masks = match (gray, alpha) {
                    (true, false) => [0xff, 0, 0, 0],
                    (true, true) => [0xff, 0, 0, 0xff00],
                    (false, a) => [0xff_0000, 0xff00, 0xff, if a { 0xff00_0000 } else { 0 }],
                };
                header[22..26].copy_from_slice(&masks);
            }
        }
        header[26] = 0x1000 | if mips > 1 { 0x40_0008 } else { 0 };
        let mut out = b"DDS ".to_vec();
        out.extend(header.iter().flat_map(|v| v.to_le_bytes()));
        for level in 0..mips {
            if level > 0 {
                (rgba, w, h) = halve(&rgba, w, h);
            }
            match block {
                Some(n) => {
                    let mut body = vec![0u8; size(w, h)];
                    texpresso_format(n).compress(&rgba, w as usize, h as usize, texpresso::Params::default(), &mut body);
                    out.extend(body);
                }
                None => {
                    for p in rgba.chunks_exact(4) {
                        if gray {
                            out.push(p[0]);
                        } else {
                            out.extend([p[2], p[1], p[0]]);
                        }
                        if alpha {
                            out.push(p[3]);
                        }
                    }
                }
            }
        }
        sink.write_all(&out)?;
        Ok(())
    }
}
