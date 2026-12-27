//! 系統剪貼簿的圖片交換:前端拿到 / 交給平台的是 `data:` 網址。

pub use gimp_engine_mem::{clipboard_png, set_clipboard_image_file, write_png};

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// PNG 位元組的 `data:` 網址。
pub fn png_data_uri(png: &[u8]) -> String {
    let mut out = String::from("data:image/png;base64,");
    for chunk in png.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { DIGITS[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// `data:image/…;base64,` 網址的副檔名與內容。
pub fn decode_data_uri(uri: &str) -> Option<(&'static str, Vec<u8>)> {
    let (mime, body) = uri.strip_prefix("data:")?.split_once(";base64,")?;
    let extension = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/webp" => "webp",
        "image/tiff" => "tif",
        _ => return None,
    };
    let (mut out, mut n, mut bits) = (Vec::with_capacity(body.len() / 4 * 3), 0u32, 0);
    for c in body.bytes().take_while(|&c| c != b'=') {
        n = n << 6 | DIGITS.iter().position(|&d| d == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some((extension, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_uri_round_trips() {
        for bytes in [&b""[..], b"a", b"ab", b"abc", b"\xff\x00\x80abcd"] {
            assert_eq!(decode_data_uri(&png_data_uri(bytes)), Some(("png", bytes.to_vec())));
        }
        assert_eq!(png_data_uri(b"ab"), "data:image/png;base64,YWI=");
    }
}
