// SPDX-License-Identifier: GPL-3.0-or-later
//! DICOM(`.dcm`)讀寫。
//!
//! 移植自 GIMP `plug-ins/common/file-dicom.c`(`load_image`、`dicom_loader`、`guess_and_set_endian2`、
//! `export_image`、`dicom_ensure_required_elements_present`、`add_tag_pointer`、`write_group_to_file`)。
//! 支援未壓縮的隱含 / 明確 VR(little / big endian),8 或 16 位元,灰階或 RGB;一律開成 8 位元。
//!
//! 與 GIMP 不同:Deflated 傳輸語法直接拒絕(GIMP 照未壓縮解析);長格式另含 OF、UT 等 VR。
//! 未對齊:原檔的其他元素不保留到匯出(GIMP 存成 parasite);只靠副檔名辨識(引擎只讀 16 位元組的檔頭);
//! 匯出的日期用 UTC。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{ColorModel, FileFormat, FormatCapabilities, Result, Size};

use crate::raster_formats::{err, flattened_rgba8, read_all, single_layer};

#[derive(Default)]
struct Info<'a> {
    width: usize,
    height: usize,
    samples: usize,
    bpp: u32,
    stored: u32,
    high_bit: u32,
    signed: bool,
    inverted: bool,
    planar: bool,
    pixels: &'a [u8],
}

fn parse(bytes: &[u8]) -> Result<Info<'_>> {
    if bytes.get(128..132) != Some(b"DICM") {
        return Err(err("this is not a DICOM file"));
    }
    let mut info = Info::default();
    let (mut at, mut implicit, mut big, mut depth) = (132usize, false, false, 0usize);
    while let Some(head) = bytes.get(at..at + 6) {
        let mut group = u16::from_le_bytes([head[0], head[1]]);
        let mut element = u16::from_le_bytes([head[2], head[3]]);
        if group != 2 && big {
            (group, element) = (group.swap_bytes(), element.swap_bytes());
        }
        let tag = u32::from(group) << 16 | u32::from(element);
        let vr = [head[4], head[5]];
        at += 6;
        let swapped = big && group != 2;
        let short = |b: &[u8]| if swapped { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) };
        let long = |b: [u8; 4]| if swapped { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) };
        let known = vr.iter().all(u8::is_ascii_uppercase) || (vr[0] == b' ' && vr[1] != 0);
        let length = if (tag > 0x0002_FFFF && implicit) || !known {
            // 沒有 VR:那兩個位元組是長度的一部分。
            let Some(rest) = bytes.get(at..at + 2) else { break };
            at += 2;
            long([vr[0], vr[1], rest[0], rest[1]])
        } else if matches!(&vr, b"OB" | b"OW" | b"OF" | b"OD" | b"OL" | b"SQ" | b"UN" | b"UT" | b"UC" | b"UR") {
            let Some(rest) = bytes.get(at..at + 6) else { break };
            at += 6;
            long([rest[2], rest[3], rest[4], rest[5]])
        } else {
            let Some(rest) = bytes.get(at..at + 2) else { break };
            at += 2;
            u32::from(short(rest))
        };
        // 不定長度的序列:裡面的內容全部略過。
        if length == u32::MAX {
            depth += 1;
            continue;
        }
        if tag == 0xFFFE_E0DD {
            depth = depth.saturating_sub(1);
            continue;
        }
        if tag == 0xFFFE_E000 {
            continue;
        }
        let end = at.saturating_add(length as usize).min(bytes.len());
        let value = &bytes[at..end];
        at = end;
        if depth > 0 {
            continue;
        }
        let number = || if value.len() >= 2 { short(value) } else { 0 };
        let text = || String::from_utf8_lossy(value).trim_end_matches(['\0', ' ']).to_owned();
        match (group, element) {
            (0x0002, 0x0010) => match text().as_str() {
                "1.2.840.10008.1.2" => implicit = true,
                "1.2.840.10008.1.2.1" => {}
                "1.2.840.10008.1.2.2" => big = true,
                other => return Err(err(std::format!("transfer syntax {other} is not supported"))),
            },
            (0x0028, 0x0002) => info.samples = usize::from(number()),
            (0x0028, 0x0004) => {
                let photometric = text();
                let supported = match info.samples {
                    1 => {
                        info.inverted = photometric.starts_with("MONOCHROME1");
                        photometric.starts_with("MONOCHROME")
                    }
                    3 => photometric.starts_with("RG"),
                    _ => false,
                };
                if !supported {
                    return Err(err(std::format!("{photometric} is not supported with {} samples per pixel", info.samples)));
                }
            }
            (0x0028, 0x0006) => info.planar = number() == 1,
            (0x0028, 0x0010) => info.height = usize::from(number()),
            (0x0028, 0x0011) => info.width = usize::from(number()),
            (0x0028, 0x0100) => info.bpp = u32::from(number()),
            (0x0028, 0x0101) => info.stored = u32::from(number()),
            (0x0028, 0x0102) => info.high_bit = u32::from(number()),
            (0x0028, 0x0103) => info.signed = number() != 0,
            (0x7FE0, 0x0010) => info.pixels = value,
            _ => {}
        }
    }
    Ok(info)
}

/// 有號值:負的當 0,正的乘 2。
fn unsign(v: u8, signed: bool) -> u8 {
    match (signed, v > 127) {
        (false, _) => v,
        (true, true) => 0,
        (true, false) => v << 1,
    }
}

fn load_dicom(bytes: &[u8]) -> Result<LoadedImage> {
    let info = parse(bytes)?;
    let Info { width, height, samples, bpp, stored, .. } = info;
    if !matches!(bpp, 8 | 16) {
        return Err(err(std::format!("{bpp} bits per pixel is not supported")));
    }
    if !matches!(samples, 1 | 3) || width == 0 || height == 0 || width * height > 1 << 28 {
        return Err(err("this DICOM image size or pixel layout is not supported"));
    }
    if stored < bpp - 8 || stored > bpp || stored == 0 {
        return Err(err("the stored bit count is invalid"));
    }
    let count = width * height * samples;
    let data = info.pixels.get(..count * (bpp as usize / 8)).ok_or_else(|| err("the DICOM file has not enough pixel data"))?;
    let invert = |v: u8| if info.inverted { !v } else { v };
    let values: Vec<u8> = if bpp == 16 {
        // 位元組序用猜的:高位元組那一邊的最大值比較大就反過來(只看前 width×height 個字)。
        let mut max = [0u8; 2];
        data.chunks_exact(2).take(width * height).for_each(|w| max = [max[0].max(w[0]), max[1].max(w[1])]);
        let swap = max[1] > max[0];
        let shift = (info.high_bit + 1).saturating_sub(stored).min(15);
        data.chunks_exact(2)
            .map(|w| {
                let v = if swap { u16::from_be_bytes([w[0], w[1]]) } else { u16::from_le_bytes([w[0], w[1]]) };
                unsign(invert(((v >> shift) >> (stored - 8)) as u8), info.signed)
            })
            .collect()
    } else {
        let scale = |v: u8| v.checked_shl(8 - stored).unwrap_or(0);
        if info.planar {
            // 同 GIMP:分平面的資料不做黑白反相。
            let plane = width * height;
            (0..plane).flat_map(|i| (0..samples).map(move |s| (i, s))).map(|(i, s)| unsign(scale(data[s * plane + i]), info.signed)).collect()
        } else {
            data.iter().map(|&v| unsign(invert(scale(v)), info.signed)).collect()
        }
    };
    let rgba = values.chunks_exact(samples).flat_map(|p| [p[0], p[samples / 2], p[samples - 1], 255]).collect();
    let mut image = single_layer(Size { w: width as u32, h: height as u32 }, rgba, false, None, None);
    if samples == 1 {
        image.format.model = ColorModel::Gray;
    }
    Ok(image)
}

struct Element {
    group: u16,
    element: u16,
    vr: &'static str,
    value: Vec<u8>,
}

/// 今天(UTC)的 `YYYYMMDD`。
fn today() -> String {
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86400) as i64;
    // 由 1970-01-01 起的日數換成公曆日期(以 3 月為年首)。
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    std::format!("{year:04}{month:02}{:02}", doy - (153 * mp + 2) / 5 + 1)
}

fn save_dicom(input: &SaveInput<'_>) -> Result<Vec<u8>> {
    let (w, h, rgba) = flattened_rgba8(input)?;
    if w > u32::from(u16::MAX) || h > u32::from(u16::MAX) {
        return Err(err("DICOM images are limited to 65535 pixels per side"));
    }
    let gray = input.info.format.is_gray();
    let samples: u16 = if gray { 1 } else { 3 };
    // 沒有透明度,透明處墊白。
    let pixels: Vec<u8> = rgba
        .chunks_exact(4)
        .flat_map(|p| p[..usize::from(samples)].iter().map(move |&c| ((u32::from(c) * u32::from(p[3]) + 255 * u32::from(255 - p[3]) + 127) / 255) as u8))
        .collect();

    let day = today();
    let mut elements = Vec::new();
    let mut add = |group, element, vr, value: &[u8]| elements.push(Element { group, element, vr, value: value.to_vec() });
    add(0x0002, 0x0001, "OB", b"\0\x01");
    add(0x0002, 0x0010, "UI", b"1.2.840.10008.1.2.1");
    add(0x0002, 0x0013, "SH", b"GIMP-Rust");
    add(0x0008, 0x0008, "CS", b"ORIGINAL\\PRIMARY");
    add(0x0008, 0x0016, "UI", b"1.2.840.10008.5.1.4.1.1.7");
    for element in [0x0020, 0x0021, 0x0022, 0x0023] {
        add(0x0008, element, "DA", day.as_bytes());
    }
    add(0x0008, 0x0030, "TM", b"000000.000000");
    add(0x0008, 0x0050, "SH", b"");
    add(0x0008, 0x0060, "CS", b"MR");
    add(0x0008, 0x0064, "CS", b"WSD");
    add(0x0008, 0x0090, "PN", b"");
    add(0x0010, 0x0010, "PN", b"DOE^WILBER");
    add(0x0010, 0x0020, "LO", b"314159265");
    add(0x0010, 0x0030, "DA", day.as_bytes());
    add(0x0010, 0x0040, "CS", b"");
    for element in [0x0010, 0x0011, 0x0012, 0x0013] {
        add(0x0020, element, "IS", b"1");
    }
    add(0x0028, 0x0002, "US", &samples.to_le_bytes());
    add(0x0028, 0x0004, "CS", if gray { b"MONOCHROME2" } else { b"RGB" });
    if !gray {
        add(0x0028, 0x0006, "US", &0u16.to_le_bytes());
    }
    for (element, value) in [(0x0010, h as u16), (0x0011, w as u16), (0x0100, 8), (0x0101, 8), (0x0102, 7), (0x0103, 0)] {
        add(0x0028, element, "US", &value.to_le_bytes());
    }
    add(0x7FE0, 0x0010, "OW", &pixels);

    let mut out = vec![0; 128];
    out.extend_from_slice(b"DICM");
    // 元素已依(群組, 元素)排序;每個群組前面放群組長度。
    for group in elements.chunk_by(|a, b| a.group == b.group) {
        let mut body = Vec::new();
        for e in group {
            let pad = e.value.len() % 2;
            body.extend(e.group.to_le_bytes());
            body.extend(e.element.to_le_bytes());
            body.extend(e.vr.bytes());
            let length = e.value.len() + pad;
            if matches!(e.vr, "OB" | "OW" | "SQ" | "UN") || e.value.len() > 65535 {
                body.extend([0, 0]);
                body.extend((length as u32).to_le_bytes());
            } else {
                body.extend((length as u16).to_le_bytes());
            }
            body.extend_from_slice(&e.value);
            if pad == 1 {
                body.push(if matches!(e.vr, "UI" | "OB") { 0 } else { b' ' });
            }
        }
        out.extend(group[0].group.to_le_bytes());
        out.extend_from_slice(b"\0\0UL\x04\0");
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
    }
    Ok(out)
}

pub(crate) struct DicomFormat;

impl FileFormat for DicomFormat {
    fn name(&self) -> &str {
        "dicom"
    }
    fn extensions(&self) -> &[&str] {
        &["dcm", "dicom"]
    }
    fn probe(&self, header: &[u8]) -> bool {
        header.get(128..132) == Some(b"DICM")
    }
    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }
    fn can_write(&self) -> bool {
        true
    }
    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        load_dicom(&read_all(source)?)
    }
    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, _options: &Args) -> Result<()> {
        sink.write_all(&save_dicom(input)?)?;
        Ok(())
    }
}
