//! 圖樣資料。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimppattern-load.c` 的 `gimp_pattern_load`(.pat:大端標頭、版本 1、魔術字 `GPAT`、
//! 1–4 位元組的像素、尺寸 ≤ 10000、名稱 ≤ 256 位元組)。
//!
//! 未對齊:不讀 Photoshop 圖樣(`8BPT`)與影像檔當圖樣。

/// 一張可平鋪的圖(RGBA8,非預乘、sRGB 編碼值)。
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    pub name: String,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

const MAGIC: u32 = u32::from_be_bytes(*b"GPAT");
const HEADER: usize = 24;
const MAX_SIZE: u32 = 10_000;
const MAX_NAME: usize = 256;

impl Pattern {
    /// 平鋪取色:`(x, y)` 是對齊圖樣原點的座標,可為負。
    pub fn at(&self, x: i32, y: i32) -> [u8; 4] {
        let (x, y) = (x.rem_euclid(self.w as i32) as usize, y.rem_euclid(self.h as i32) as usize);
        let i = (y * self.w as usize + x) * 4;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }

    pub fn parse_pat(data: &[u8]) -> Result<Self, String> {
        let be = |at: usize| data.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        let truncated = || "File appears truncated.".to_owned();
        let (header_size, version, w, h, bytes, magic) = (be(0).ok_or_else(truncated)?, be(4).ok_or_else(truncated)?, be(8).ok_or_else(truncated)?, be(12).ok_or_else(truncated)?, be(16).ok_or_else(truncated)?, be(20).ok_or_else(truncated)?);
        if magic != MAGIC || version != 1 || (header_size as usize) <= HEADER {
            return Err(format!("Unknown pattern format version {version}."));
        }
        if !(1..=4).contains(&bytes) {
            return Err(format!("Unsupported pattern depth {bytes}.\nGIMP Patterns must be GRAY or RGB."));
        }
        if w == 0 || w > MAX_SIZE || h == 0 || h > MAX_SIZE {
            return Err(format!("Invalid header data: width={w} (maximum {MAX_SIZE}), height={h} (maximum {MAX_SIZE}), bytes={bytes}"));
        }
        let name_len = header_size as usize - HEADER;
        if name_len > MAX_NAME {
            return Err(format!("Invalid header data: Pattern name is too long: {name_len}"));
        }
        let raw = data.get(HEADER..header_size as usize).ok_or_else(truncated)?;
        let name = String::from_utf8_lossy(raw.split(|&b| b == 0).next().unwrap_or(&[])).into_owned();
        let name = if name.is_empty() { "Unnamed".to_owned() } else { name };
        let size = w as usize * h as usize * bytes as usize;
        let pixels = data.get(header_size as usize..header_size as usize + size).ok_or_else(truncated)?;
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for p in pixels.chunks_exact(bytes as usize) {
            rgba.extend_from_slice(&match bytes {
                1 => [p[0], p[0], p[0], 255],
                2 => [p[0], p[0], p[0], p[1]],
                3 => [p[0], p[1], p[2], 255],
                _ => [p[0], p[1], p[2], p[3]],
            });
        }
        Ok(Self { name, w, h, rgba })
    }

    /// `.pat` 第 1 版(RGBA);使用者圖樣的複製與改名寫回檔案用。
    pub fn to_pat(&self) -> Vec<u8> {
        let name = self.name.as_bytes();
        let mut v = Vec::with_capacity(HEADER + name.len() + 1 + self.rgba.len());
        for n in [(HEADER + name.len() + 1) as u32, 1, self.w, self.h, 4, MAGIC] {
            v.extend(n.to_be_bytes());
        }
        v.extend(name);
        v.push(0);
        v.extend(&self.rgba);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pat(bytes: u32, w: u32, h: u32, name: &str, pixels: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        for n in [24 + name.len() as u32 + 1, 1, w, h, bytes, MAGIC] {
            v.extend(n.to_be_bytes());
        }
        v.extend(name.as_bytes());
        v.push(0);
        v.extend(pixels);
        v
    }

    #[test]
    fn a_pat_file_is_read_in_every_depth() {
        let g = Pattern::parse_pat(&pat(1, 2, 1, "Grey", &[10, 200])).unwrap();
        assert_eq!((g.name.as_str(), g.at(0, 0), g.at(1, 0)), ("Grey", [10, 10, 10, 255], [200, 200, 200, 255]));
        let ga = Pattern::parse_pat(&pat(2, 1, 1, "GA", &[7, 9])).unwrap();
        assert_eq!(ga.at(0, 0), [7, 7, 7, 9]);
        let rgb = Pattern::parse_pat(&pat(3, 1, 1, "RGB", &[1, 2, 3])).unwrap();
        assert_eq!(rgb.at(0, 0), [1, 2, 3, 255]);
        let rgba = Pattern::parse_pat(&pat(4, 1, 1, "RGBA", &[1, 2, 3, 4])).unwrap();
        assert_eq!(rgba.at(0, 0), [1, 2, 3, 4]);
    }

    #[test]
    fn the_pattern_tiles_in_every_direction() {
        let p = Pattern::parse_pat(&pat(1, 2, 2, "T", &[0, 1, 2, 3])).unwrap();
        assert_eq!(p.at(2, 0), p.at(0, 0));
        assert_eq!(p.at(-1, 0), p.at(1, 0));
        assert_eq!(p.at(0, -1), p.at(0, 1));
    }

    #[test]
    fn bad_headers_and_truncated_data_are_rejected() {
        assert!(Pattern::parse_pat(b"short").is_err());
        let mut bad = pat(1, 1, 1, "x", &[0]);
        bad[20] = 0; // magic
        assert!(Pattern::parse_pat(&bad).is_err());
        assert!(Pattern::parse_pat(&pat(5, 1, 1, "x", &[0; 5])).is_err());
        assert!(Pattern::parse_pat(&pat(3, 2, 2, "x", &[0; 5])).unwrap_err().contains("truncated"));
        assert!(Pattern::parse_pat(&pat(1, 10_001, 1, "x", &[0])).is_err());
    }
}
