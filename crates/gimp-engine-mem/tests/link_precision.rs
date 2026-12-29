//! 連結圖層在 16 位元與浮點文件:開啟與重新載入的像素和來源檔一致。

use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine::command::LayerPosition;
use gimp_engine_mem::MemEngine;

#[test]
fn link_layers_work_in_high_precision() {
    let e = MemEngine::new();
    let new = |format, bg| {
        e.execute(Command::NewDocument { size: Size { w: 4, h: 4 }, format, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(bg), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
            .unwrap()
            .created_docs[0]
    };
    let path = std::env::temp_dir().join(format!("gimp-rust-link-{}.png", std::process::id()));
    let export = |color| {
        let doc = new(PixelFormat::RGBA8, color);
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
    };
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    for format in [PixelFormat::RGBA16, PixelFormat::RGBA_F32] {
        export(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
        let doc = new(format, white);
        let layer = e.execute(Command::ImportLinkLayer { doc, path: path.clone(), at: LayerPosition::Top }).unwrap().created_layers[0];
        let first = e.flatten(doc).unwrap().data;
        export(Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
        e.execute(Command::ReloadLink { doc, layer }).unwrap();
        let second = e.flatten(doc).unwrap().data;
        if format == PixelFormat::RGBA16 {
            assert_eq!((&first[..4], &second[..4]), (&[255u8, 255, 0, 0][..], &[0u8, 0, 0, 0][..]));
        } else {
            let at = |d: &[u8], c: usize| f32::from_le_bytes(d[c * 4..c * 4 + 4].try_into().unwrap());
            assert_eq!([at(&first, 0), at(&first, 2), at(&second, 0), at(&second, 2)], [1.0, 0.0, 0.0, 1.0]);
        }
    }
    let _ = std::fs::remove_file(path);
}

/// 浮點文件的 N 點變形、籠形變形與無縫仿製。
#[test]
fn deformations_work_on_float_layers() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 64, h: 64 }, format: PixelFormat::RGBA_F32, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let quad = [(0.0, 0.0), (64.0, 0.0), (64.0, 64.0), (0.0, 64.0)];
    let moved = quad.map(|(x, y)| (x + 8.0, y));
    e.execute(Command::MeshWarp { doc, layer, quads: std::sync::Arc::new(vec![gimp_engine::command::MeshQuad { from: quad, to: moved }]), draft: false }).unwrap();
    let cage = vec![(16.0, 16.0), (16.0, 48.0), (48.0, 48.0), (48.0, 16.0)];
    let dest = cage.iter().map(|&(x, y)| (x + 4.0, y)).collect();
    e.execute(Command::CageTransform { doc, layer, source: cage, dest, fill: true, draft: false }).unwrap();
    e.execute(Command::Copy { doc, layer }).unwrap();
    e.execute(Command::SeamlessClone { doc, layer, center: gimp_engine::Point { x: 32, y: 32 }, refine: 5 }).unwrap();
    let flat = e.flatten(doc).unwrap().data;
    let at = (32 * 64 + 40) * 16;
    let red = f32::from_le_bytes(flat[at..at + 4].try_into().unwrap());
    assert!((red - 1.0).abs() < 0.01, "{red}");
}
