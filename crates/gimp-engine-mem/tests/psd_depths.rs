//! PSD 的 1 位元、32 位元浮點與 Lab(只有合併影像的手組檔案)。

use gimp_engine::{Command, Engine, Precision};
use gimp_engine_mem::MemEngine;

fn psd(mode: u16, depth: u16, channels: u16, w: u32, h: u32, compression: u16, data: &[u8]) -> Vec<u8> {
    let mut f = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
    f.extend(channels.to_be_bytes());
    f.extend(h.to_be_bytes());
    f.extend(w.to_be_bytes());
    f.extend(depth.to_be_bytes());
    f.extend(mode.to_be_bytes());
    f.extend([0u8; 12]); // 色彩資料、影像資源、圖層區段都是空的
    f.extend(compression.to_be_bytes());
    f.extend_from_slice(data);
    f
}

fn open(e: &MemEngine, bytes: Vec<u8>, name: &str) -> gimp_engine::DocId {
    let path = std::env::temp_dir().join(format!("gimp-rust-{}-{name}.psd", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let doc = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(path);
    doc
}

#[test]
fn bitmap_float_and_lab_files_open() {
    let e = MemEngine::new();

    // 位元 1 是黑。
    let doc = open(&e, psd(0, 1, 1, 2, 1, 0, &[0b1000_0000]), "bitmap");
    assert_eq!(e.flatten(doc).unwrap().data[..8], [0, 0, 0, 255, 255, 255, 255, 255]);

    // 32 位元非線性灰階:HDR 值保留;ZIP 預測與未壓縮結果相同。
    let values = [0.5f32, 2.0];
    let plain: Vec<u8> = values.iter().flat_map(|v| v.to_be_bytes()).collect();
    let planes: Vec<u8> = (0..4).flat_map(|k| values.map(|v| v.to_be_bytes()[k])).collect();
    let mut delta = planes.clone();
    for i in 1..delta.len() {
        delta[i] = planes[i].wrapping_sub(planes[i - 1]);
    }
    let mut zip = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
    std::io::Write::write_all(&mut zip, &delta).unwrap();
    for (compression, data) in [(0, plain), (3, zip.finish().unwrap())] {
        let doc = open(&e, psd(1, 32, 1, 2, 1, compression, &data), "float");
        assert_eq!(e.document(doc).unwrap().format.precision, Precision::F32);
        let flat = e.flatten(doc).unwrap().data;
        let at = |i: usize| f32::from_le_bytes(flat[i * 4..i * 4 + 4].try_into().unwrap());
        assert!((at(0) - 0.214).abs() < 0.001 && at(4) > 4.0, "{} {}", at(0), at(4));
    }

    // Lab 的中性灰:L = 100%,a = b = 128 → 白。
    let doc = open(&e, psd(9, 8, 3, 1, 1, 0, &[255, 128, 128]), "lab");
    assert_eq!(e.document(doc).unwrap().format.precision, Precision::F32);
    let flat = e.flatten(doc).unwrap().data;
    let red = f32::from_le_bytes(flat[..4].try_into().unwrap());
    assert!((red - 1.0).abs() < 0.02, "{red}");
}

#[test]
fn multichannel_opens_as_gray_with_every_plane_as_a_channel() {
    let e = MemEngine::new();
    let doc = open(&e, include_bytes!("data/psd-tools-multichannel.psd").to_vec(), "multichannel");
    let info = e.document(doc).unwrap();
    assert_eq!(info.format.precision, Precision::U16);
    assert_eq!(info.channels.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Alpha 1", "Alpha 2", "Alpha 3"]);
    assert!(info.channels.iter().all(|c| !c.visible));
}
