//! 其他軟體的調色盤與從影像、漸層取色(移植自 `app/core/gimppalette-load.c` 與 `gimppalette-import.c`,
//! GPL-3.0-or-later)。
//!
//! 與 GIMP 的差異(GIMP 那幾處讀出來是錯的,這裡照檔案格式的規格):
//! - RIFF PAL 的顏色從位移 24 開始(GIMP 從 28,漏掉第一色)。
//! - ACO 的 Lab 值除以 100(GIMP 除以 10000 / 25500);第 2 版的名稱以相對位移略過。
//! - ASE 依區塊長度逐塊讀取。
//!
//! 未做:CMYK 一律用簡式換算、SBZ 內嵌的描述檔不套用、CSS 的顏色名稱只認 CSS 2.1 的十七個。

use std::collections::HashMap;
use std::io::Read;

use gimp_engine::{Gradient, Rgba};

use crate::resources::{Palette, PaletteColor};

fn byte(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn color(rgb: [f64; 3], name: impl Into<String>) -> PaletteColor {
    PaletteColor { rgb: rgb.map(byte), name: name.into() }
}

fn cmyk([c, m, y, k]: [f64; 4]) -> [f64; 3] {
    [c, m, y].map(|v| (1.0 - v) * (1.0 - k))
}

fn lab(l: f64, a: f64, b: f64) -> [f64; 3] {
    gimp_engine::color::lab_to_rgb([l as f32, a as f32, b as f32]).map(|v| {
        let v = f64::from(v).clamp(0.0, 1.0);
        if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
    })
}

fn hsl(h: f64, s: f64, l: f64) -> [f64; 3] {
    let v = l + s * l.min(1.0 - l);
    let sv = if v > 0.0 { 2.0 * (1.0 - l / v) } else { 0.0 };
    crate::color_selectors::hsv_to_rgb(h, sv, v)
}

/// 大端讀取;超出範圍回 `None`。
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn utf16(&mut self, units: usize) -> Option<String> {
        let units: Vec<u16> = self.take(units.checked_mul(2)?)?.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
        Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned())
    }
}

fn text(data: &[u8]) -> Result<&str, String> {
    std::str::from_utf8(data).map_err(|_| "The file is not text".to_owned())
}

/// `gimp_palette_load_detect_format`:先看檔頭,再看副檔名,最後 768 位元組當 ACT。
pub fn parse(data: &[u8], extension: &str, stem: &str) -> Result<Palette, String> {
    let palette = |columns, colors: Vec<PaletteColor>| Palette { name: stem.to_owned(), columns, colors };
    let colors = if data.starts_with(b"RIFF") && data.get(8..16) == Some(b"PAL data") {
        data.get(24..).unwrap_or_default().chunks_exact(4).map(|c| PaletteColor { rgb: [c[0], c[1], c[2]], name: String::new() }).collect()
    } else if data.starts_with(b"GIMP Palette") {
        return Palette::parse_gpl(text(data)?, stem);
    } else if data.starts_with(b"JASC-PAL") {
        jasc(text(data)?)
    } else if data.starts_with(b"8BCB") {
        acb(data).ok_or("Invalid ACB palette")?
    } else {
        match extension {
            "aco" => aco(data),
            "ase" => ase(data).ok_or("Invalid ASE palette")?,
            "css" => css(text(data)?),
            "sbz" => return sbz(data, stem).ok_or_else(|| "Unable to read the SBZ file".to_owned()),
            _ if data.len() == 768 => data.chunks_exact(3).map(|c| PaletteColor { rgb: [c[0], c[1], c[2]], name: String::new() }).collect(),
            _ => return Err("Unknown type of palette file".into()),
        }
    };
    if colors.is_empty() {
        return Err("The palette file has no colors".into());
    }
    Ok(palette(0, colors))
}

fn jasc(text: &str) -> Vec<PaletteColor> {
    let mut lines = text.lines().skip(2);
    let count: usize = lines.next().and_then(|l| l.trim().parse().ok()).unwrap_or(0);
    lines
        .take(count)
        .filter_map(|l| {
            let mut v = l.split_whitespace().map(|v| v.parse::<i64>().ok().map(|v| v as u8));
            Some(PaletteColor { rgb: [v.next()??, v.next()??, v.next()??], name: String::new() })
        })
        .collect()
}

fn aco(data: &[u8]) -> Vec<PaletteColor> {
    let mut r = Reader(data);
    let mut out = Vec::new();
    let (Some(version), Some(count)) = (r.u16(), r.u16()) else { return out };
    for _ in 0..count {
        let Some(space) = r.u16() else { break };
        let (Some(w), Some(x), Some(y), Some(z)) = (r.u16(), r.u16(), r.u16(), r.u16()) else { break };
        let n = [w, x, y, z].map(f64::from);
        let rgb = match space {
            0 => Some([n[0], n[1], n[2]].map(|v| v / 65536.0)),
            1 => Some(crate::color_selectors::hsv_to_rgb(n[0] / 65536.0, n[1] / 65536.0, n[2] / 65536.0)),
            2 => Some(cmyk(n.map(|v| 1.0 - v / 65536.0))),
            7 => Some(lab(n[0] / 100.0, f64::from(x as i16) / 100.0, f64::from(y as i16) / 100.0)),
            8 => Some([1.0 - n[0] / 10000.0; 3]),
            9 => Some(cmyk(n.map(|v| 1.0 - v / 10000.0))),
            _ => None,
        };
        let mut name = String::new();
        if version == 2 {
            let (Some(_), Some(chars)) = (r.u16(), r.u16()) else { break };
            let Some(n) = r.utf16(chars.into()) else { break };
            name = n;
        }
        if let Some(rgb) = rgb {
            out.push(color(rgb, name));
        }
    }
    out
}

fn acb(data: &[u8]) -> Option<Vec<PaletteColor>> {
    let mut r = Reader(data.get(4..)?);
    if r.u16()? != 1 {
        return None;
    }
    r.u16()?;
    let string = |r: &mut Reader| {
        let n = r.u32()? as usize;
        r.utf16(n)
    };
    let value = |s: String| s.split_once('=').map(|(_, v)| v.to_owned());
    value(string(&mut r)?)?;
    let prefix = value(string(&mut r)?)?;
    let suffix = value(string(&mut r)?)?;
    string(&mut r)?;
    let count = r.u16()?;
    r.take(4)?;
    let space = r.u16()?;
    let mut out = Vec::new();
    for _ in 0..count {
        let Some(entry) = string(&mut r) else { break };
        let rgb = (|| {
            r.take(6)?;
            Some(match space {
                0 => {
                    let v = r.take(3)?;
                    [v[0], v[1], v[2]].map(|v| f64::from(v) / 255.0)
                }
                2 => {
                    let v = r.take(4)?;
                    cmyk([v[0], v[1], v[2], v[3]].map(|v| (f64::from(255 - v) / 2.55 + 0.5) / 100.0))
                }
                7 => {
                    let v = r.take(3)?;
                    lab(f64::from(v[0]) / 2.55 + 0.5, f64::from(v[1]) - 128.0, f64::from(v[2]) - 128.0)
                }
                _ => return None,
            })
        })()?;
        // 沒有名稱的是補位用的空色,略過。
        if !entry.is_empty() {
            out.push(color(rgb, format!("{prefix}{entry} {suffix}")));
        }
    }
    Some(out)
}

fn ase(data: &[u8]) -> Option<Vec<PaletteColor>> {
    let mut r = Reader(data.strip_prefix(b"ASEF")?);
    if r.u16()? != 1 {
        return None;
    }
    r.u16()?;
    let blocks = r.u32()?;
    let mut out = Vec::new();
    for _ in 0..blocks {
        let (Some(kind), Some(length)) = (r.u16(), r.u32()) else { break };
        let Some(body) = r.take(length as usize) else { break };
        if kind != 1 {
            continue;
        }
        let entry = (|| {
            let mut b = Reader(body);
            let units = b.u16()?;
            let name = b.utf16(units.into())?;
            let model = b.take(4)?;
            let mut v = |n: usize| -> Option<Vec<f64>> { (0..n).map(|_| b.u32().map(|x| f64::from(f32::from_bits(x)))).collect() };
            let rgb = match model {
                b"RGB " => <[f64; 3]>::try_from(v(3)?).ok()?,
                b"Gray" | b"GRAY" => [v(1)?[0]; 3],
                b"CMYK" => cmyk(<[f64; 4]>::try_from(v(4)?).ok()?),
                b"LAB " => {
                    let v = v(3)?;
                    lab(v[0] * 100.0, v[1], v[2])
                }
                _ => return None,
            };
            Some(color(rgb, name))
        })();
        out.extend(entry);
    }
    Some(out)
}

/// `gimp_color_parse_css` 認得的常用寫法:`#rgb`、`#rrggbb`、`rgb()`、`hsl()` 與顏色名稱。
fn css_color(value: &str) -> Option<[u8; 3]> {
    const NAMES: [(&str, u32); 17] = [("black", 0x000000), ("silver", 0xc0c0c0), ("gray", 0x808080), ("white", 0xffffff), ("maroon", 0x800000), ("red", 0xff0000), ("purple", 0x800080), ("fuchsia", 0xff00ff), ("green", 0x008000), ("lime", 0x00ff00), ("olive", 0x808000), ("yellow", 0xffff00), ("navy", 0x000080), ("blue", 0x0000ff), ("teal", 0x008080), ("aqua", 0x00ffff), ("orange", 0xffa500)];
    let v = value.split([';', '}']).next()?.trim().trim_end_matches("!important").trim().to_ascii_lowercase();
    let from = |n: u32| [(n >> 16) as u8, (n >> 8) as u8, n as u8];
    if let Some(hex) = v.strip_prefix('#') {
        let n = u32::from_str_radix(hex, 16).ok()?;
        return match hex.len() {
            3 => Some([(n >> 8) & 15, (n >> 4) & 15, n & 15].map(|d| (d * 17) as u8)),
            6 => Some(from(n)),
            _ => None,
        };
    }
    let (function, args) = v.split_once('(').unwrap_or((&v, ""));
    let args: Vec<(f64, bool)> = args.trim_end_matches(')').split([',', ' ', '/']).filter(|a| !a.is_empty()).filter_map(|a| Some((a.trim_end_matches(['%', 'g', 'e', 'd']).parse().ok()?, a.ends_with('%')))).collect();
    match (function.trim(), args.as_slice()) {
        ("rgb" | "rgba", [r, g, b, ..]) => Some([r, g, b].map(|&(v, percent)| byte(v / if percent { 100.0 } else { 255.0 }))),
        ("hsl" | "hsla", [h, s, l, ..]) => Some(hsl(h.0.rem_euclid(360.0) / 360.0, s.0 / 100.0, l.0 / 100.0).map(byte)),
        (name, []) => NAMES.iter().find(|n| n.0 == name).map(|n| from(n.1)),
        _ => None,
    }
}

/// 每一行符合 `.*color.*:(值)` 的顏色,重複的不加。
fn css(text: &str) -> Vec<PaletteColor> {
    let line = regex::Regex::new("(?i).*color.*:(.*)").expect("valid pattern");
    let mut out: Vec<PaletteColor> = Vec::new();
    for rgb in text.lines().filter_map(|l| css_color(&line.captures(l)?[1])) {
        if !out.iter().any(|c| c.rgb == rgb) {
            out.push(PaletteColor { rgb, name: String::new() });
        }
    }
    out
}

/// zip 裡第一個副檔名是 `.xml` 的檔案(只支援未壓縮與 deflate)。
fn zipped_xml(data: &[u8]) -> Option<String> {
    let le16 = |at: usize| data.get(at..at + 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    let le32 = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let end = data.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let mut at = le32(end + 16)?;
    for _ in 0..le16(end + 10)? {
        let (method, size, name_len) = (le16(at + 10)?, le32(at + 20)?, le16(at + 28)?);
        let name = data.get(at + 46..at + 46 + name_len)?;
        if name.to_ascii_lowercase().ends_with(b".xml") {
            let local = le32(at + 42)?;
            let start = local + 30 + le16(local + 26)? + le16(local + 28)?;
            let body = data.get(start..start.checked_add(size)?)?;
            let mut text = String::new();
            match method {
                0 => text.push_str(std::str::from_utf8(body).ok()?),
                8 => {
                    flate2::read::DeflateDecoder::new(body).take(16 << 20).read_to_string(&mut text).ok()?;
                }
                _ => return None,
            }
            return Some(text);
        }
        at += 46 + name_len + le16(at + 30)? + le16(at + 32)?;
    }
    None
}

/// SwatchBooker:`color` 元素的 `dc:identifier` 是名稱、`values` 是數值;`book` 裡的 `swatch` 決定順序。
fn sbz(data: &[u8], stem: &str) -> Option<Palette> {
    let xml = zipped_xml(data)?;
    let doc = roxmltree::Document::parse(&xml).ok()?;
    let is = |n: &roxmltree::Node, name: &str| n.tag_name().name().eq_ignore_ascii_case(name);
    let mut colors: Vec<PaletteColor> = Vec::new();
    for c in doc.descendants().filter(|n| is(n, "color")) {
        let name = c.descendants().find(|n| is(n, "identifier")).and_then(|n| n.text()).unwrap_or_default();
        let Some(values) = c.descendants().find(|n| is(n, "values")) else { continue };
        let v: Vec<f64> = values.text().unwrap_or_default().split_whitespace().filter_map(|v| v.parse().ok()).collect();
        let model = values.attribute("model").unwrap_or_default().to_ascii_lowercase();
        let rgb = match (model.as_str(), v.as_slice()) {
            ("srgb" | "rgb", &[r, g, b]) => [r, g, b],
            ("gray", &[y]) => [y; 3],
            ("cmyk", &[c, m, y, k]) => cmyk([c, m, y, k]),
            ("hsl", &[h, s, l]) => hsl(h, s, l),
            ("hsv", &[h, s, v]) => crate::color_selectors::hsv_to_rgb(h, s, v),
            ("lab", &[l, a, b]) => lab(l, a, b),
            _ => continue,
        };
        colors.push(color(rgb, name));
    }
    let mut columns = 0;
    let mut sorted = 0;
    for book in doc.descendants().filter(|n| is(n, "book")) {
        columns = book.attribute("columns").and_then(|c| c.parse().ok()).unwrap_or(columns);
        for material in book.descendants().filter(|n| is(n, "swatch")).filter_map(|n| n.attribute("material")) {
            if let Some(at) = colors.iter().position(|c| c.name == material) {
                let entry = colors.remove(at);
                colors.insert(sorted.min(colors.len()), entry);
                sorted += 1;
            }
        }
    }
    (!colors.is_empty()).then(|| Palette { name: stem.to_owned(), columns: columns.min(64), colors })
}

/// `gimp_palette_import_from_image` / `_extract`:略過沒選取與全透明的像素,依 `interval` 把相近的值
/// 併在一起,出現次數多的先,最多 `n_colors` 色;顏色是那一群的平均。`rgba` 與 `mask` 是同一尺寸。
pub fn from_pixels(name: &str, rgba: &[u8], mask: Option<&[u8]>, n_colors: usize, interval: u8) -> Palette {
    const MAX_IMAGE_COLORS: usize = 10000 * 2;
    let step = interval.max(1);
    let mut seen: HashMap<[u8; 3], (u64, [u64; 3], usize)> = HashMap::new();
    for (i, p) in rgba.chunks_exact(4).enumerate() {
        if p[3] == 0 || mask.is_some_and(|m| m.get(i) == Some(&0)) {
            continue;
        }
        let key = [p[0], p[1], p[2]].map(|v| v / step * step);
        let order = seen.len();
        if !seen.contains_key(&key) && order > MAX_IMAGE_COLORS {
            continue;
        }
        let entry = seen.entry(key).or_insert((0, [0; 3], order));
        entry.0 += 1;
        // 第一個像素不計入偏移(同原始碼:新項目的調整值是 0)。
        if entry.0 > 1 {
            for c in 0..3 {
                entry.1[c] += u64::from(p[c] - key[c]);
            }
        }
    }
    let mut list: Vec<_> = seen.into_iter().collect();
    // 次數相同時用出現順序,結果才固定。
    list.sort_by_key(|(_, (count, _, order))| (std::cmp::Reverse(*count), *order));
    let colors = list
        .into_iter()
        .take(n_colors)
        .map(|(key, (count, adjust, _))| PaletteColor { rgb: std::array::from_fn(|c| key[c] + (adjust[c] / count) as u8), name: format!("Untitled (occurs {count})") })
        .collect();
    Palette { name: name.to_owned(), columns: 0, colors }
}

/// `gimp_palette_import_from_gradient`:在漸層上等距取 `n_colors` 色。
pub fn from_gradient(name: &str, gradient: &Gradient, foreground: Rgba, background: Rgba, n_colors: usize) -> Palette {
    let n = n_colors.max(2);
    let colors = (0..n)
        .map(|i| {
            let c = gradient.color_at(i as f64 / (n - 1) as f64, false, foreground, background);
            color([c.r, c.g, c.b].map(f64::from), "")
        })
        .collect();
    Palette { name: name.to_owned(), columns: 0, colors }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_palettes_are_read() {
        let rgb = |p: Palette| p.colors.iter().map(|c| c.rgb).collect::<Vec<_>>();
        assert_eq!(rgb(parse(b"JASC-PAL\r\n0100\r\n2\r\n255 0 0\r\n0 128 255\r\n", "pal", "a").unwrap()), [[255, 0, 0], [0, 128, 255]]);
        assert_eq!(rgb(parse(b"a { color: #f00; }\nb { background-color: rgb(0, 128, 255) }\nc { color: #ff0000 }\n", "css", "a").unwrap()), [[255, 0, 0], [0, 128, 255]]);
        // ACO 第 2 版:一個 RGB 色,名稱 "r"。
        let aco = [0, 2, 0, 1, 0, 0, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, b'r', 0, 0];
        let p = parse(&aco, "aco", "a").unwrap();
        assert_eq!((p.colors[0].rgb, p.colors[0].name.as_str()), ([255, 0, 0], "r"));
        assert!(parse(&[0; 768], "act", "a").unwrap().colors.len() == 256 && parse(b"nothing", "xyz", "a").is_err());
    }

    #[test]
    fn colors_are_taken_from_pixels_like_gimp() {
        // 兩個相近的紅(間隔 16 併成一群,取平均)、一個藍(只出現一次,停在量化後的值,同原始碼)、一個全透明。
        let px = [200, 0, 0, 255, 204, 0, 0, 255, 0, 0, 255, 255, 9, 9, 9, 0];
        let p = from_pixels("a", &px, None, 256, 16);
        assert_eq!(p.colors.iter().map(|c| c.rgb).collect::<Vec<_>>(), [[198, 0, 0], [0, 0, 240]]);
        assert_eq!(p.colors[0].name, "Untitled (occurs 2)");
    }
}
