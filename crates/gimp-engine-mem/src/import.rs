//! 開檔前要問使用者的事:JPEG 的 EXIF 方向(`file-jpeg` / `gimp_image_metadata_load_finish` 的轉正詢問)、
//! PNG 的 `oFFs` 偏移(`file-png.c`)、TIFF 選頁(`file-tiff-load.c` 的頁面選擇)。
//!
//! 未對齊:GIMP 的詢問可以記住選擇(「Don't ask me again」);TIFF 一律開成圖層,沒有「開成多個影像」。

use std::path::Path;

/// 一個檔案需要詢問的項目;都是 `None` / 空的就直接開。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportInfo {
    /// EXIF 方向不是「正」:要不要轉正。
    pub rotated: bool,
    /// PNG 指定的圖層偏移(像素)。
    pub offset: Option<(i32, i32)>,
    /// TIFF 的頁面名稱(兩頁以上才列)。
    pub pages: Vec<String>,
    /// SVG 的原始像素大小(可改點陣化的大小)。
    pub vector: Option<(u32, u32)>,
    /// 沒有表頭的像素資料(`.data` / `.raw`):大小與排列要問。
    pub raw: bool,
}

/// 讀不到或不是這三種格式就回預設值(開檔時自然會回報錯誤)。
pub fn inspect_import(path: &Path) -> ImportInfo {
    let mut info = ImportInfo::default();
    let Ok(bytes) = std::fs::read(path) else { return info };
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("data") || e.eq_ignore_ascii_case("raw")) {
        info.raw = true;
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        info.rotated = crate::raster_formats::jpeg_orientation(&bytes) != 1;
    } else if bytes.starts_with(b"\x89PNG") {
        info.offset = png_offset(&bytes);
    } else if bytes.starts_with(b"%PDF-") {
        let count = crate::pdf_format::page_count(&bytes);
        if count > 1 {
            info.pages = (1..=count).map(|n| format!("Page {n}")).collect();
        }
    } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz")) {
        info.vector = crate::svg_format::native_size(&bytes);
    } else if bytes.starts_with(b"II") || bytes.starts_with(b"MM") {
        let pages = crate::tiff_format::page_names(&bytes).unwrap_or_default();
        if pages.len() > 1 {
            info.pages = pages;
        }
    }
    info
}

/// `oFFs`:x、y(大端 i32)與單位(0 = 像素);GIMP 只認像素單位。
pub(crate) fn png_offset(bytes: &[u8]) -> Option<(i32, i32)> {
    let mut at = 8;
    while let Some(head) = bytes.get(at..at + 8) {
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        match &head[4..] {
            b"oFFs" => {
                let d = bytes.get(at + 8..at + 17)?;
                let int = |i: usize| i32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
                let offset = (int(0), int(4));
                return (d[8] == 0 && offset != (0, 0)).then_some(offset);
            }
            b"IDAT" => return None,
            _ => at = at.checked_add(len)?.checked_add(12)?,
        }
    }
    None
}
