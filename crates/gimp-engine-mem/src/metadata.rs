//! EXIF / XMP / IPTC 的原樣保留:讀檔時放進 `ExtraBlock`,存成 JPEG、PNG、WebP、TIFF、XCF 時寫回(TIFF 的搬移見 `exif.rs`)。
//! GIMP 匯出這三種的預設都是開(`app/config/gimpcoreconfig.c` 的 `export-metadata-*`)。
//!
//! 未對齊:不解析內容(只把 EXIF 方向改回 1),所以尺寸、縮圖等欄位不更新;WebP 容器沒有 IPTC 區塊(exiv2 / GIMP 同樣不寫);
//! XCF 用本專案自己的 parasite,不與 GIMP 的 `gimp-image-metadata` 互轉。

use gimp_engine::extension::{Args, ExtraBlock};
use gimp_engine::{DocId, Result, Value};

/// TIFF 結構(不含 `Exif\0\0`)。
pub(crate) const EXIF: &str = "meta:exif";
pub(crate) const XMP: &str = "meta:xmp";
/// JPEG APP13 在 `Photoshop 3.0\0` 之後的內容。
pub(crate) const IPTC: &str = "meta:iptc";

/// 匯出要帶出的區塊:`include-*` 選項為 `false` 的那一種拿掉。
pub(crate) fn included(extra: &[ExtraBlock], options: &Args) -> Vec<ExtraBlock> {
    let dropped = |key: &str| [(EXIF, "include-exif"), (XMP, "include-xmp"), (IPTC, "include-iptc")].iter().any(|(k, name)| *k == key && matches!(options.get(*name), Some(Value::Bool(false))));
    extra.iter().filter(|b| !dropped(&b.key)).cloned().collect()
}

impl crate::MemEngine {
    /// 文件帶有哪些 metadata:(Exif, XMP, IPTC)。
    pub fn metadata_kinds(&self, doc: DocId) -> Result<(bool, bool, bool)> {
        let st = self.inner.slot(doc)?.core.lock().unwrap().state().clone();
        let has = |key: &str| st.extra.iter().any(|b| b.key == key);
        Ok((has(EXIF), has(XMP), has(IPTC)))
    }
}

const JPEG_HEADERS: [(&str, u8, &[u8]); 3] = [(EXIF, 0xE1, b"Exif\0\0"), (XMP, 0xE1, b"http://ns.adobe.com/xap/1.0/\0"), (IPTC, 0xED, b"Photoshop 3.0\0")];
const PNG_XMP: &[u8] = b"XML:com.adobe.xmp\0\0\0\0\0";

fn block(key: &str, data: &[u8]) -> ExtraBlock {
    let mut data = data.to_vec();
    if key == EXIF {
        reset_orientation(&mut data);
    }
    ExtraBlock { key: key.into(), data }
}

/// 像素讀進來時已經轉正,方向要改回 1,否則再開一次會重複旋轉。
fn reset_orientation(t: &mut [u8]) {
    let le = match t.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return,
    };
    let number = |t: &[u8], at: usize, n: usize| t.get(at..at + n).map(|b| b.iter().enumerate().fold(0usize, |v, (i, &x)| v | (x as usize) << (8 * if le { i } else { n - 1 - i })));
    let Some(ifd) = number(t, 4, 4) else { return };
    for n in 0..number(t, ifd, 2).unwrap_or(0) {
        let entry = ifd + 2 + n * 12;
        if number(t, entry, 2) == Some(0x0112) && entry + 10 <= t.len() {
            t[entry + 8..entry + 10].copy_from_slice(&if le { [1, 0] } else { [0, 1] });
        }
    }
}

pub(crate) fn from_jpeg(bytes: &[u8]) -> Vec<ExtraBlock> {
    let (mut at, mut found) = (2, Vec::new());
    while let Some(&[0xFF, marker, hi, lo]) = bytes.get(at..at + 4) {
        let len = usize::from(u16::from_be_bytes([hi, lo]));
        if marker == 0xDA || len < 2 {
            break;
        }
        let data = bytes.get(at + 4..at + 2 + len).unwrap_or(&[]);
        found.extend(JPEG_HEADERS.iter().filter(|h| h.1 == marker).find_map(|h| data.strip_prefix(h.2).map(|d| block(h.0, d))));
        at += 2 + len;
    }
    found
}

/// 插在 SOI 與 JFIF(APP0)之後;超過一個區段上限的丟掉。
pub(crate) fn add_to_jpeg(jpeg: &mut Vec<u8>, extra: &[ExtraBlock]) {
    let segments: Vec<u8> = JPEG_HEADERS
        .iter()
        .filter_map(|&(key, marker, header)| {
            let data = &extra.iter().find(|b| b.key == key)?.data;
            let len = u16::try_from(header.len() + data.len() + 2).ok()?;
            Some([&[0xFF, marker][..], &len.to_be_bytes(), header, data].concat())
        })
        .flatten()
        .collect();
    let at = match jpeg.get(2..6) {
        Some(&[0xFF, 0xE0, hi, lo]) => 4 + usize::from(u16::from_be_bytes([hi, lo])),
        _ => 2,
    };
    jpeg.splice(at..at, segments);
}

/// WebP 的 `EXIF` 與 `XMP ` 區塊;有些檔案的 EXIF 帶 JPEG 的開頭。
pub(crate) fn from_webp(exif: Option<&[u8]>, xmp: Option<&[u8]>) -> Vec<ExtraBlock> {
    let exif = exif.map(|d| block(EXIF, d.strip_prefix(JPEG_HEADERS[0].2).unwrap_or(d)));
    exif.into_iter().chain(xmp.map(|d| block(XMP, d))).collect()
}

pub(crate) fn from_png(bytes: &[u8]) -> Vec<ExtraBlock> {
    let (mut at, mut found) = (8, Vec::new());
    while let Some(head) = bytes.get(at..at + 8) {
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some(data) = bytes.get(at + 8..at + 8 + len) else { break };
        match &head[4..] {
            b"eXIf" => found.push(block(EXIF, data)),
            // 只認未壓縮的 XMP(XMP 規格建議的寫法)。
            b"iTXt" => found.extend(data.strip_prefix(PNG_XMP).map(|d| block(XMP, d))),
            // IPTC 放在 ImageMagick 式的 raw profile 文字區塊(exiv2 / GIMP 的做法)。
            b"tEXt" => found.extend(data.strip_prefix(PNG_IPTC).and_then(raw_profile).map(|d| block(IPTC, &d))),
            b"zTXt" => found.extend(data.strip_prefix(PNG_IPTC).and_then(|d| inflate(d.get(1..)?)).and_then(|d| raw_profile(&d)).map(|d| block(IPTC, &d))),
            _ => {}
        }
        at += len + 12;
    }
    found
}

/// 要寫進 PNG 的區塊(型別、內容)。
pub(crate) fn png_chunks(extra: &[ExtraBlock]) -> impl Iterator<Item = ([u8; 4], Vec<u8>)> + '_ {
    extra.iter().filter_map(|b| match b.key.as_str() {
        EXIF => Some((*b"eXIf", b.data.clone())),
        XMP => Some((*b"iTXt", [PNG_XMP, &b.data].concat())),
        IPTC => Some((*b"tEXt", [PNG_IPTC, &profile_text(&b.data)].concat())),
        _ => None,
    })
}

const PNG_IPTC: &[u8] = b"Raw profile type iptc\0";

fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(flate2::read::ZlibDecoder::new(data), 1 << 24), &mut out).ok()?;
    Some(out)
}

/// `\n名稱\n長度\n十六進位…`;內容是 Photoshop 資源區塊,或裸的 IPTC-IIM(補上資源檔頭)。
fn raw_profile(text: &[u8]) -> Option<Vec<u8>> {
    let mut lines = std::str::from_utf8(text).ok()?.split_whitespace().skip_while(|w| w.parse::<usize>().is_err());
    let len: usize = lines.next()?.parse().ok()?;
    let hex: String = lines.collect();
    let data = (0..len).map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()).collect::<Option<Vec<u8>>>()?;
    Some(if data.starts_with(b"8BIM") { data } else { crate::exif::resources(&data) })
}

fn profile_text(data: &[u8]) -> Vec<u8> {
    let mut out = format!("\nIPTC profile\n{:>8}\n", data.len());
    for line in data.chunks(36) {
        line.iter().for_each(|b| out += &format!("{b:02x}"));
        out.push('\n');
    }
    out.into_bytes()
}

/// EXIF 裡的解析度(換成每英吋像素)。
pub(crate) fn exif_resolution(exif: &[u8]) -> Option<gimp_engine::Resolution> {
    let mut entries = Vec::new();
    exif_entries(exif, &mut entries);
    let find = |name: &str| entries.iter().find(|e| e.1 == name).map(|e| e.2.clone());
    let number = |name: &str| {
        let text = find(name)?;
        let (a, b) = text.split_once('/')?;
        let v = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
        (v.is_finite() && v > 0.0).then_some(v)
    };
    // 單位 3 = 每公分。
    let scale = if find("ResolutionUnit").as_deref() == Some("3") { 2.54 } else { 1.0 };
    Some(gimp_engine::Resolution { x: number("XResolution")? * scale, y: number("YResolution")? * scale })
}

/// 只記解析度(每英吋)的最小 EXIF。
pub(crate) fn resolution_exif(r: gimp_engine::Resolution) -> Vec<u8> {
    let mut out = b"II*\0\x08\0\0\0\x03\0".to_vec();
    // 三個項目各 12 位元組,之後是下一個目錄的偏移(0),再來是兩個分數。
    for (tag, kind, value) in [(0x011Au16, 5u16, 50u32), (0x011B, 5, 58), (0x0128, 3, 2)] {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    for v in [r.x, r.y] {
        out.extend(((v * 1000.0).round() as u32).to_le_bytes());
        out.extend(1000u32.to_le_bytes());
    }
    out
}

// ───────────── View / Edit Metadata ─────────────

/// 一筆可顯示的中繼資料:(來源, 名稱, 值)。
pub type Entry = (&'static str, String, String);

/// Edit Metadata 能改的欄位(Dublin Core),依對話框順序。
pub const EDITABLE: [(&str, &str); 5] = [("dc:title", "Title"), ("dc:creator", "Author"), ("dc:description", "Description"), ("dc:subject", "Keywords"), ("dc:rights", "Copyright")];

const DC: &str = "http://purl.org/dc/elements/1.1/";

fn exif_name(tag: usize) -> Option<&'static str> {
    Some(match tag {
        0x010E => "ImageDescription",
        0x010F => "Make",
        0x0110 => "Model",
        0x0112 => "Orientation",
        0x011A => "XResolution",
        0x011B => "YResolution",
        0x0128 => "ResolutionUnit",
        0x0131 => "Software",
        0x0132 => "DateTime",
        0x013B => "Artist",
        0x8298 => "Copyright",
        0x829A => "ExposureTime",
        0x829D => "FNumber",
        0x8827 => "ISOSpeedRatings",
        0x9003 => "DateTimeOriginal",
        0x9004 => "DateTimeDigitized",
        0x9201 => "ShutterSpeedValue",
        0x9202 => "ApertureValue",
        0x9204 => "ExposureBiasValue",
        0x9209 => "Flash",
        0x920A => "FocalLength",
        0xA002 => "PixelXDimension",
        0xA003 => "PixelYDimension",
        0xA434 => "LensModel",
        _ => return None,
    })
}

/// TIFF 的 IFD0 與它指向的 Exif、GPS 子目錄。
fn exif_entries(t: &[u8], out: &mut Vec<Entry>) {
    let le = match t.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return,
    };
    let number = |at: usize, n: usize| t.get(at..at + n).map(|b| b.iter().enumerate().fold(0usize, |v, (i, &x)| v | (x as usize) << (8 * if le { i } else { n - 1 - i })));
    let Some(first) = number(4, 4) else { return };
    let mut queue = vec![(first, "Exif")];
    let mut seen = 0;
    while let Some((ifd, group)) = queue.pop() {
        seen += 1;
        if seen > 4 {
            break;
        }
        for n in 0..number(ifd, 2).unwrap_or(0).min(512) {
            let at = ifd + 2 + n * 12;
            let (Some(tag), Some(kind), Some(count)) = (number(at, 2), number(at + 2, 2), number(at + 4, 4)) else { return };
            match tag {
                0x8769 => queue.extend(number(at + 8, 4).map(|p| (p, "Exif"))),
                0x8825 => queue.extend(number(at + 8, 4).map(|p| (p, "GPS"))),
                _ => {
                    let size = match kind {
                        1 | 2 | 6 | 7 => 1,
                        3 | 8 => 2,
                        4 | 9 | 11 => 4,
                        _ => 8,
                    };
                    let Some(total) = count.checked_mul(size) else { continue };
                    let start = if total <= 4 { at + 8 } else { number(at + 8, 4).unwrap_or(usize::MAX) };
                    let Some(data) = start.checked_add(total).and_then(|end| t.get(start..end)) else { continue };
                    let value = match kind {
                        2 => String::from_utf8_lossy(data).trim_end_matches(['\0', ' ']).to_owned(),
                        3 | 4 if count <= 8 => (0..count).filter_map(|i| number(start + i * size, size)).map(|v| v.to_string()).collect::<Vec<_>>().join(", "),
                        5 | 10 if count <= 8 => (0..count).filter_map(|i| Some(format!("{}/{}", number(start + i * 8, 4)?, number(start + i * 8 + 4, 4)?))).collect::<Vec<_>>().join(", "),
                        _ => format!("({total} bytes)"),
                    };
                    let name = if group == "GPS" { None } else { exif_name(tag) };
                    out.push((group, name.map_or_else(|| format!("0x{tag:04X}"), str::to_owned), value));
                }
            }
        }
    }
}

/// Photoshop 資源區塊裡的 IPTC-IIM(資源 0x0404)。
fn iptc_entries(mut t: &[u8], out: &mut Vec<Entry>) {
    while t.len() > 12 && t.starts_with(b"8BIM") {
        let id = u16::from_be_bytes([t[4], t[5]]);
        // Pascal 名稱(含長度位元組)補到偶數。
        let name = (usize::from(t[6]) + 2) & !1;
        let Some(size) = t.get(6 + name..10 + name).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize) else { return };
        let Some(mut data) = t.get(10 + name..10 + name + size) else { return };
        if id == 0x0404 {
            while data.len() >= 5 && data[0] == 0x1C {
                let (set, len) = (data[2], usize::from(u16::from_be_bytes([data[3], data[4]])));
                let Some(value) = data.get(5..5 + len) else { return };
                if data[1] == 2 && set != 0 {
                    let label = match set {
                        5 => "Object Name",
                        25 => "Keywords",
                        55 => "Date Created",
                        80 => "By-line",
                        90 => "City",
                        101 => "Country",
                        105 => "Headline",
                        116 => "Copyright Notice",
                        120 => "Caption",
                        _ => "",
                    };
                    let label = if label.is_empty() { format!("Dataset 2:{set}") } else { label.to_owned() };
                    out.push(("IPTC", label, String::from_utf8_lossy(value).into_owned()));
                }
                data = &data[5 + len..];
            }
        }
        let next = 10 + name + ((size + 1) & !1);
        t = t.get(next..).unwrap_or(&[]);
    }
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// 文字節點歸到最近的非 `rdf:` 祖先;`rdf:Description` 上的屬性也算。
fn xmp_entries(x: &str, out: &mut Vec<Entry>) {
    let mut stack: Vec<&str> = Vec::new();
    let mut rest = x;
    while let Some(open) = rest.find('<') {
        let text = rest[..open].trim();
        if !text.is_empty() {
            if let Some(name) = stack.iter().rev().find(|n| !n.starts_with("rdf:") && !n.starts_with("x:")) {
                out.push(("XMP", (*name).to_owned(), unescape(text)));
            }
        }
        let Some(close) = rest[open..].find('>') else { return };
        let tag = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        if tag.starts_with(['?', '!']) {
            continue;
        }
        if tag.starts_with('/') {
            stack.pop();
            continue;
        }
        let name = tag.split([' ', '\n', '\r', '\t', '/']).next().unwrap_or("");
        if name == "rdf:Description" {
            let mut attributes = &tag[name.len()..];
            while let Some((key, after)) = attributes.split_once("=\"") {
                let Some((value, next)) = after.split_once('"') else { break };
                let key = key.trim();
                if !key.starts_with("xmlns") && !key.starts_with("rdf:") {
                    out.push(("XMP", key.to_owned(), unescape(value)));
                }
                attributes = next;
            }
        }
        if !tag.ends_with('/') {
            stack.push(name);
        }
    }
}

/// 把 `dc:*` 欄位換成 `values`(空字串 = 移除),其餘內容保留。
fn set_fields(packet: &str, values: &[String]) -> String {
    let mut x = if packet.contains("rdf:Description") {
        packet.to_owned()
    } else {
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\"></rdf:Description></rdf:RDF></x:xmpmeta>".to_owned()
    };
    let mut added = String::new();
    for ((tag, _), value) in EDITABLE.iter().zip(values) {
        // 移除原有的元素與同名屬性。
        while let Some(start) = x.find(&format!("<{tag}")).filter(|&i| x[i + tag.len() + 1..].starts_with([' ', '>', '/', '\n', '\r', '\t'])) {
            let Some(open_end) = x[start..].find('>').map(|i| start + i + 1) else { break };
            let end = if x[..open_end].ends_with("/>") {
                open_end
            } else {
                let closing = format!("</{tag}>");
                match x[open_end..].find(&closing) {
                    Some(i) => open_end + i + closing.len(),
                    None => break,
                }
            };
            x.replace_range(start..end, "");
        }
        if let Some(start) = x.find(&format!(" {tag}=\"")) {
            if let Some(len) = x[start + tag.len() + 3..].find('"') {
                x.replace_range(start..start + tag.len() + 3 + len + 1, "");
            }
        }
        if value.trim().is_empty() {
            continue;
        }
        let item = |v: &str| format!("<rdf:li{}>{}</rdf:li>", if matches!(*tag, "dc:creator" | "dc:subject") { "" } else { " xml:lang=\"x-default\"" }, escape(v));
        let (kind, items) = match *tag {
            "dc:creator" => ("rdf:Seq", item(value)),
            "dc:subject" => ("rdf:Bag", value.split(',').map(str::trim).filter(|v| !v.is_empty()).map(item).collect()),
            _ => ("rdf:Alt", item(value)),
        };
        added.push_str(&format!("<{tag} xmlns:dc=\"{DC}\"><{kind}>{items}</{kind}></{tag}>"));
    }
    if let Some(at) = x.find("</rdf:Description>") {
        x.insert_str(at, &added);
    } else if let Some(start) = x.find("<rdf:Description") {
        // 只有自我結束的 Description:展開它。
        if let Some(end) = x[start..].find("/>").map(|i| start + i) {
            x.replace_range(end..end + 2, &format!(">{added}</rdf:Description>"));
        }
    }
    x
}

fn xmp_text(extra: &[ExtraBlock]) -> String {
    extra.iter().find(|b| b.key == XMP).map_or_else(String::new, |b| String::from_utf8_lossy(&b.data).into_owned())
}

/// Edit Metadata 寫回:換掉 XMP 區塊。
pub(crate) fn with_fields(extra: &[ExtraBlock], values: &[String]) -> Vec<ExtraBlock> {
    let packet = set_fields(&xmp_text(extra), values);
    let mut out: Vec<ExtraBlock> = extra.iter().filter(|b| b.key != XMP).cloned().collect();
    out.push(block(XMP, packet.as_bytes()));
    out
}

impl crate::MemEngine {
    /// View Metadata 的清單,以及 Edit Metadata 欄位目前的值。
    pub fn metadata(&self, doc: DocId) -> Result<(Vec<Entry>, [String; 5])> {
        let st = self.inner.slot(doc)?.core.lock().unwrap().state().clone();
        let mut out = Vec::new();
        if let Some(b) = st.extra.iter().find(|b| b.key == EXIF) {
            exif_entries(&b.data, &mut out);
        }
        xmp_entries(&xmp_text(&st.extra), &mut out);
        if let Some(b) = st.extra.iter().find(|b| b.key == IPTC) {
            iptc_entries(&b.data, &mut out);
        }
        let fields = EDITABLE.map(|(tag, _)| out.iter().filter(|e| e.0 == "XMP" && e.1 == tag).map(|e| e.2.as_str()).collect::<Vec<_>>().join(", "));
        Ok((out, fields))
    }
}

#[cfg(test)]
mod editor_tests {
    use super::*;

    #[test]
    fn fields_round_trip_through_xmp_and_keep_the_rest() {
        let original = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"r\"><rdf:Description rdf:about=\"\" xmlns:p=\"u\" p:Keep=\"yes\"><dc:title><rdf:Alt><rdf:li>old</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>";
        let values = ["A & B".to_owned(), "me".into(), String::new(), "one, two".into(), String::new()];
        let mut entries = Vec::new();
        xmp_entries(&set_fields(original, &values), &mut entries);
        let of = |name: &str| entries.iter().filter(|e| e.1 == name).map(|e| e.2.clone()).collect::<Vec<_>>();
        assert_eq!(of("dc:title"), ["A & B"]);
        assert_eq!(of("dc:subject"), ["one", "two"]);
        assert_eq!(of("p:Keep"), ["yes"]);
        // 空白文件也能寫。
        let mut fresh = Vec::new();
        xmp_entries(&set_fields("", &values), &mut fresh);
        assert_eq!(fresh[0], ("XMP", "dc:title".to_owned(), "A & B".to_owned()));
    }

    #[test]
    fn iptc_and_resolution_survive_their_containers() {
        let block: Vec<u8> = crate::exif::resources(&[0x1C, 2, 80, 0, 1, b'A']);
        let extra = [ExtraBlock { key: IPTC.into(), data: block.clone() }];
        let (name, data) = png_chunks(&extra).next().unwrap();
        let mut png = vec![0; 8];
        png.extend((data.len() as u32).to_be_bytes());
        png.extend(name);
        png.extend(&data);
        png.extend([0; 4]);
        assert_eq!(from_png(&png)[0].data, block);
        let r = gimp_engine::Resolution { x: 300.0, y: 72.5 };
        assert_eq!(exif_resolution(&resolution_exif(r)), Some(r));
    }

    #[test]
    fn exif_and_iptc_are_listed() {
        // IFD0 一筆 ASCII "Artist"(值放在目錄後面)。
        let mut tiff = b"II*\0\x08\0\0\0\x01\0\x3B\x01\x02\0\x06\0\0\0\x1A\0\0\0\0\0\0\0".to_vec();
        tiff.extend_from_slice(b"Alice\0");
        let mut out = Vec::new();
        exif_entries(&tiff, &mut out);
        assert_eq!(out, [("Exif", "Artist".to_owned(), "Alice".to_owned())]);
        let irb = b"8BIM\x04\x04\0\0\0\0\0\x0a\x1c\x02\x50\0\x05Alice";
        let mut out = Vec::new();
        iptc_entries(irb, &mut out);
        assert_eq!(out, [("IPTC", "By-line".to_owned(), "Alice".to_owned())]);
    }
}
