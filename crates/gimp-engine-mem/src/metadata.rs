//! EXIF / XMP / IPTC 的原樣保留:讀檔時放進 `ExtraBlock`,存成 JPEG、PNG、WebP、TIFF(只有 XMP)、XCF 時寫回。
//! GIMP 匯出這三種的預設都是開(`app/config/gimpcoreconfig.c` 的 `export-metadata-*`)。
//!
//! 未對齊:不解析內容(只把 EXIF 方向改回 1),所以尺寸、縮圖等欄位不更新;沒有關掉寫出的選項;TIFF 的 EXIF(子 IFD)與 IPTC 不處理;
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
        _ => None,
    })
}
