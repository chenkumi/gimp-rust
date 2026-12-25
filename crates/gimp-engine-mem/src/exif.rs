//! TIFF 裡的 EXIF 與 IPTC。內部的 EXIF 區塊(`metadata::EXIF`)是一個獨立的小 TIFF,所以讀寫 TIFF 只是把它的目錄
//! 搬位置:讀時取第一頁的描述欄位與 Exif / GPS 子目錄,組成獨立區塊;寫時併回第一頁。IPTC 在 TIFF 是 33723 欄位
//! (IIM 資料,GIMP 經 exiv2 寫的就是它),內部沿用 JPEG APP13 的 Photoshop 影像資源格式。
//!
//! 未對齊:MakerNote 內部的相對位移不修正;縮圖目錄(IFD1)不帶;TIFF 欄位以外的描述標籤不帶。

/// 一個欄位:標籤與(型別、個數、小端資料)。
pub(crate) type Field = (u16, (u16, usize, Vec<u8>));

/// 指向子目錄的標籤:Exif、GPS、Interoperability。
const SUB: [u16; 3] = [0x8769, 0x8825, 0xA005];
/// 第一個目錄裡跟著影像走的欄位(其餘描述的是檔案本身的像素)。
const DESCRIPTIVE: [u16; 13] = [270, 271, 272, 305, 306, 315, 316, 33432, 40091, 40092, 40093, 40094, 40095];

pub(crate) enum Entry {
    Value(Field),
    Dir(u16, Vec<Entry>),
}

fn size(kind: u64) -> usize {
    match kind {
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16..=18 => 8,
        _ => 1,
    }
}

struct Source<'a> {
    bytes: &'a [u8],
    big_endian: bool,
    big: bool,
}

impl Source<'_> {
    fn number(&self, at: usize, n: usize) -> Option<u64> {
        let b = self.bytes.get(at..at.checked_add(n)?)?;
        Some(if self.big_endian { b.iter().fold(0, |v, &x| v << 8 | u64::from(x)) } else { b.iter().rev().fold(0, |v, &x| v << 8 | u64::from(x)) })
    }

    fn directory(&self, at: usize, depth: u8, keep: &dyn Fn(u16) -> bool) -> Vec<Entry> {
        let (head, entry, word) = if self.big { (8, 20, 8) } else { (2, 12, 4) };
        let count = self.number(at, head).unwrap_or(0).min((self.bytes.len() / entry) as u64) as usize;
        let mut out = Vec::new();
        for i in 0..count {
            let e = at.saturating_add(head + i * entry);
            let (Some(tag), Some(kind), Some(n)) = (self.number(e, 2), self.number(e.saturating_add(2), 2), self.number(e.saturating_add(4), word)) else { break };
            let tag = tag as u16;
            if !keep(tag) {
                continue;
            }
            let len = size(kind).saturating_mul(n as usize);
            let value = e.saturating_add(4 + word);
            let Some(from) = (if len <= word { Some(value) } else { self.number(value, word).map(|v| v as usize) }) else { continue };
            let Some(data) = from.checked_add(len).and_then(|end| self.bytes.get(from..end)) else { continue };
            if SUB.contains(&tag) {
                let child = self.number(from, size(kind).min(8)).unwrap_or(0) as usize;
                let entries = if depth < 2 && child != 0 { self.directory(child, depth + 1, &|_| true) } else { Vec::new() };
                if !entries.is_empty() {
                    out.push(Entry::Dir(tag, entries));
                }
                continue;
            }
            let mut data = data.to_vec();
            if self.big_endian {
                // 有理數是兩個 4 位元組的整數。
                let unit = if matches!(kind, 5 | 10) { 4 } else { size(kind) };
                data.chunks_exact_mut(unit).for_each(<[u8]>::reverse);
            }
            out.push(Entry::Value((tag, (kind as u16, n as usize, data))));
        }
        out
    }
}

/// TIFF 結構(獨立的 EXIF 區塊或整個 TIFF 檔)第一個目錄裡要帶著走的欄位。
pub(crate) fn entries(bytes: &[u8]) -> Vec<Entry> {
    let big_endian = match bytes.get(..2) {
        Some(b"II") => false,
        Some(b"MM") => true,
        _ => return Vec::new(),
    };
    let mut source = Source { bytes, big_endian, big: false };
    source.big = source.number(2, 2) == Some(43);
    let Some(first) = source.number(if source.big { 8 } else { 4 }, if source.big { 8 } else { 4 }) else { return Vec::new() };
    source.directory(first as usize, 0, &|tag| DESCRIPTIVE.contains(&tag) || tag == 0x8769 || tag == 0x8825)
}

/// 在 `out` 尾端寫一個目錄(放不進欄位的值在它前面),回傳目錄的位置與「下一個目錄」欄位的位置。
pub(crate) fn write_directory(out: &mut Vec<u8>, mut fields: Vec<Field>, big: bool) -> (u64, usize) {
    let wide = if big { 8 } else { 4 };
    // TIFF 規定欄位依標籤編號遞增。
    fields.sort_by_key(|f| f.0);
    let entries: Vec<(u16, u16, usize, Vec<u8>)> = fields
        .into_iter()
        .map(|(t, (kind, n, data))| {
            let mut value = data.clone();
            if data.len() > wide {
                out.resize(out.len().next_multiple_of(2), 0);
                value = (out.len() as u64).to_le_bytes()[..wide].to_vec();
                out.extend_from_slice(&data);
            }
            value.resize(wide, 0);
            (t, kind, n, value)
        })
        .collect();
    out.resize(out.len().next_multiple_of(2), 0);
    let at = out.len() as u64;
    out.extend_from_slice(&(entries.len() as u64).to_le_bytes()[..if big { 8 } else { 2 }]);
    for (t, kind, n, value) in entries {
        out.extend_from_slice(&t.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(n as u64).to_le_bytes()[..wide]);
        out.extend_from_slice(&value);
    }
    let next = out.len();
    out.resize(next + wide, 0);
    (at, next)
}

/// 把子目錄寫進 `out`,回傳可以放進上一層目錄的欄位。
pub(crate) fn place(out: &mut Vec<u8>, entries: Vec<Entry>, big: bool) -> Vec<Field> {
    entries
        .into_iter()
        .map(|e| match e {
            Entry::Value(field) => field,
            Entry::Dir(tag, child) => {
                let fields = place(out, child, big);
                let (at, _) = write_directory(out, fields, big);
                (tag, if big { (16, 1, at.to_le_bytes().to_vec()) } else { (4, 1, (at as u32).to_le_bytes().to_vec()) })
            }
        })
        .collect()
}

/// TIFF 檔裡的 EXIF,組成獨立區塊;沒有要帶的欄位就是 `None`。
pub(crate) fn block(bytes: &[u8]) -> Option<Vec<u8>> {
    let found = entries(bytes);
    if found.is_empty() {
        return None;
    }
    let mut out = b"II*\0\0\0\0\0".to_vec();
    let fields = place(&mut out, found, false);
    let (at, _) = write_directory(&mut out, fields, false);
    out[4..8].copy_from_slice(&(at as u32).to_le_bytes());
    Some(out)
}

/// IIM 資料到最後一筆資料集為止(TIFF 欄位可能補零)。
pub(crate) fn trim_iim(data: &[u8]) -> &[u8] {
    let mut end = 0;
    while let Some(&[0x1C, _, _, hi, lo]) = data.get(end..end + 5) {
        let next = end + 5 + usize::from(u16::from_be_bytes([hi, lo]));
        if hi & 0x80 != 0 || next > data.len() {
            return data;
        }
        end = next;
    }
    if end == 0 { data } else { &data[..end] }
}

/// Photoshop 影像資源裡的 IPTC(資源 0x0404)。
pub(crate) fn iim(mut resources: &[u8]) -> Option<&[u8]> {
    while resources.starts_with(b"8BIM") {
        let id = u16::from_be_bytes([*resources.get(4)?, *resources.get(5)?]);
        // 名稱是 Pascal 字串,連長度位元組補成偶數。
        let name = (usize::from(*resources.get(6)?) + 1).next_multiple_of(2);
        let at = 6 + name;
        let len = u32::from_be_bytes(resources.get(at..at + 4)?.try_into().ok()?) as usize;
        let data = resources.get(at + 4..(at + 4).checked_add(len)?)?;
        if id == 0x0404 {
            return Some(data);
        }
        resources = resources.get(at + 4 + len.next_multiple_of(2)..)?;
    }
    None
}

/// 只裝一個 IPTC 資源的 Photoshop 影像資源。
pub(crate) fn resources(iim: &[u8]) -> Vec<u8> {
    let mut out = b"8BIM\x04\x04\0\0".to_vec();
    out.extend_from_slice(&(iim.len() as u32).to_be_bytes());
    out.extend_from_slice(iim);
    out.resize(out.len().next_multiple_of(2), 0);
    out
}
