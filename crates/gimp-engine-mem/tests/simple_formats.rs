//! TGA、QOI、PNM、ICO 的往返。

use gimp_engine::command::Command;
use gimp_engine::{Engine, Size, Value};
use gimp_engine_mem::MemEngine;

fn dir() -> std::path::PathBuf {
    let d = std::env::temp_dir().join("gimp-rust-simple-formats");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn image(e: &MemEngine, color: [f32; 4]) -> gimp_engine::DocId {
    let [r, g, b, a] = color;
    e.execute(Command::NewDocument {
        size: Size { w: 19, h: 3 },
        format: gimp_engine::PixelFormat::RGBA8,
        color_space: gimp_engine::ColorSpace::SRGB,
        blend_space: gimp_engine::BlendSpace::Perceptual,
        background: Some(gimp_engine::Rgba { r, g, b, a }),
        resolution: Default::default(),
        unit: Default::default(),
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

/// 匯出後重開,回傳第一個像素。
fn round_trip(e: &MemEngine, doc: gimp_engine::DocId, name: &str, options: Vec<(String, Value)>) -> [u8; 4] {
    let path = dir().join(name);
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options }).unwrap();
    let back = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e.document(back).unwrap().size, Size { w: 19, h: 3 }, "{name}");
    let p = e.flatten(back).unwrap();
    p.data[..4].try_into().unwrap()
}

#[test]
fn opaque_pixels_survive_every_format() {
    let e = MemEngine::new();
    let doc = image(&e, [1.0, 0.0, 0.0, 1.0]);
    for name in ["a.tga", "a.qoi", "a.ppm", "a.pam", "a.ico"] {
        assert_eq!(round_trip(&e, doc, name, Vec::new()), [255, 0, 0, 255], "{name}");
    }
    let plain = vec![("rle".into(), Value::Bool(false)), ("origin".into(), Value::String("top-left".into()))];
    assert_eq!(round_trip(&e, doc, "b.tga", plain), [255, 0, 0, 255]);
    let ascii = || vec![("raw".into(), Value::Bool(false))];
    assert_eq!(round_trip(&e, doc, "b.ppm", ascii()), [255, 0, 0, 255]);
    // 紅色的亮度 54:PGM 是灰,PBM 是黑。
    assert_eq!(round_trip(&e, doc, "a.pgm", Vec::new()), [54, 54, 54, 255]);
    assert_eq!(round_trip(&e, doc, "b.pgm", ascii()), [54, 54, 54, 255]);
    assert_eq!(round_trip(&e, doc, "a.pbm", Vec::new()), [0, 0, 0, 255]);
    assert_eq!(round_trip(&e, doc, "b.pbm", ascii()), [0, 0, 0, 255]);
}

#[test]
fn alpha_survives_where_the_format_has_it() {
    let e = MemEngine::new();
    let doc = image(&e, [0.0, 0.0, 1.0, 0.0]);
    for name in ["c.tga", "c.qoi", "c.pam", "c.ico"] {
        assert_eq!(round_trip(&e, doc, name, Vec::new())[3], 0, "{name}");
    }
    // 沒有 alpha 的格式壓在白底上。
    assert_eq!(round_trip(&e, doc, "c.ppm", Vec::new()), [255, 255, 255, 255]);
}

/// PFM 存線性浮點值,重開是 32 位元浮點文件。
#[test]
fn pfm_keeps_linear_float_values() {
    let e = MemEngine::new();
    let doc = image(&e, [1.0, 0.5, 0.0, 1.0]);
    let path = dir().join("d.pfm");
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: Vec::new() }).unwrap();
    let back = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let p = e.flatten(back).unwrap();
    let f: Vec<f32> = p.data[..12].chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    // sRGB 0.5(存成 128)的線性光。
    assert!((f[0] - 1.0).abs() < 1e-6 && (f[1] - 0.2158605).abs() < 1e-4 && f[2] == 0.0, "{f:?}");
}

/// 游標的熱點記在圖層名稱;ANI 每層一格,速度寫進名稱。
#[test]
fn cursors_keep_their_hot_spot() {
    let e = MemEngine::new();
    let doc = image(&e, [1.0, 0.0, 0.0, 1.0]);
    let layer = e.document(doc).unwrap().layers[0].id;
    let patch = gimp_engine::command::LayerPatch { name: Some("Arrow (100ms) hot:2,1".into()), ..Default::default() };
    e.execute(Command::SetLayer { doc, layer, patch }).unwrap();
    for (name, expected) in [("e.cur", "Cursor #1 (19x3, 32-bit) hot:2,1"), ("e.ani", "Cursor Frame #1 (100ms) hot:2,1")] {
        let path = dir().join(name);
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: Vec::new() }).unwrap();
        let back = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
        assert_eq!(e.document(back).unwrap().layers[0].name, expected, "{name}");
        assert_eq!(&e.flatten(back).unwrap().data[..4], &[255, 0, 0, 255], "{name}");
    }
}

/// Raw data 沒有表頭:開啟時給大小與排列。
#[test]
fn raw_data_opens_with_the_given_layout() {
    let e = MemEngine::new();
    let doc = image(&e, [1.0, 0.0, 0.0, 1.0]);
    let path = dir().join("f.data");
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: Vec::new() }).unwrap();
    assert_eq!(std::fs::read(&path).unwrap().len(), 19 * 3 * 3);
    let options = vec![("width".into(), Value::Int(19)), ("height".into(), Value::Int(3))];
    let back = e.execute(Command::OpenDocumentWith { path, options }).unwrap().created_docs[0];
    assert_eq!(&e.flatten(back).unwrap().data[..4], &[255, 0, 0, 255]);
}

/// 匯出的筆刷與圖樣讀得回來;灰階以外的筆刷是彩色的。
#[test]
fn brushes_and_patterns_export() {
    let e = MemEngine::new();
    let doc = image(&e, [1.0, 0.0, 0.0, 1.0]);
    for name in ["g.gbr", "g.gih", "g.pat"] {
        let path = dir().join(name);
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: Vec::new() }).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        if name == "g.pat" {
            let p = gimp_engine::pattern::Pattern::parse_pat(&bytes).unwrap();
            assert_eq!((p.name.as_str(), p.w, p.h, &p.rgba[..4]), ("GIMP Pattern", 19, 3, &[255, 0, 0, 255][..]));
        } else {
            let info = e.register_brush(&bytes).unwrap();
            assert!(info.name.starts_with("GIMP Brush"), "{name}: {}", info.name);
        }
    }
}
