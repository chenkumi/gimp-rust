//! 最小的 zip 讀寫:寫出只用不壓縮(OpenRaster 的做法),讀取支援不壓縮與 deflate。

use std::io::Read;

/// 依序寫出 `(名稱, 內容)`。
pub(crate) fn write(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, data) in entries {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        // 版本 20、旗標 0x800(檔名是 UTF-8)、方法 0、時間 0、日期 1980-01-01。
        let common: Vec<u8> = [20u16, 0x800, 0, 0, 0x21]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .chain(crc.sum().to_le_bytes())
            .chain((data.len() as u32).to_le_bytes())
            .chain((data.len() as u32).to_le_bytes())
            .chain((name.len() as u16).to_le_bytes())
            .chain(0u16.to_le_bytes())
            .collect();
        let at = out.len() as u32;
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&common);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&common);
        // 註解長度、磁碟編號、內部屬性、外部屬性(0644 的一般檔)、本地標頭位置。
        central.extend_from_slice(&[0; 6]);
        central.extend_from_slice(&(0o100644u32 << 16).to_le_bytes());
        central.extend_from_slice(&at.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let (start, size, count) = (out.len() as u32, central.len() as u32, entries.len() as u16);
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    out
}

/// 讀一個項目;沒有、損壞或超過 `limit` 時回 `None`。
pub(crate) fn read(data: &[u8], wanted: &str, limit: u64) -> Option<Vec<u8>> {
    let le16 = |at: usize| data.get(at..at + 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    let le32 = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let end = data.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let mut at = le32(end + 16)?;
    for _ in 0..le16(end + 10)? {
        let (method, size, name_len) = (le16(at + 10)?, le32(at + 20)?, le16(at + 28)?);
        if data.get(at + 46..at + 46 + name_len)? == wanted.as_bytes() {
            let local = le32(at + 42)?;
            let start = local + 30 + le16(local + 26)? + le16(local + 28)?;
            let body = data.get(start..start.checked_add(size)?)?;
            return match method {
                0 => (body.len() as u64 <= limit).then(|| body.to_vec()),
                8 => {
                    let mut out = Vec::new();
                    flate2::read::DeflateDecoder::new(body).take(limit + 1).read_to_end(&mut out).ok()?;
                    (out.len() as u64 <= limit).then_some(out)
                }
                _ => None,
            };
        }
        at += 46 + name_len + le16(at + 30)? + le16(at + 32)?;
    }
    None
}
