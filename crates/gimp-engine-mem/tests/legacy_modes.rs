//! 舊版圖層模式(`operations/layer-modes-legacy`)。

use gimp_engine::command::{LayerPatch, LayerPosition};
use gimp_engine::{BlendMode, BlendSpace, ColorSpace, Command, Engine, LayerKind, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

fn pixel(mode: BlendMode, below: Option<[f32; 4]>, above: [f32; 4], opacity: f32) -> Vec<u8> {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 4, h: 4 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: None, resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let color = |c: [f32; 4]| Rgba { r: c[0], g: c[1], b: c[2], a: c[3] };
    let bottom = e.document(doc).unwrap().layers[0].id;
    if let Some(c) = below {
        e.execute(Command::Fill { doc, layer: bottom, color: color(c) }).unwrap();
    }
    let top = e.execute(Command::AddLayer { doc, name: "top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::Fill { doc, layer: top, color: color(above) }).unwrap();
    e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { blend: Some(mode), opacity: Some(opacity), ..Default::default() } }).unwrap();
    let out = e.flatten(doc).unwrap().data[..4].to_vec();
    let path = std::env::temp_dir().join(format!("gimp-rust-legacy-{}-{mode:?}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let loaded = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    assert_eq!(e.document(loaded).unwrap().layers[0].blend, mode);
    std::fs::remove_file(path).ok();
    out
}

#[test]
fn legacy_modes_mix_in_perceptual_space_and_keep_the_backdrop_alpha() {
    let gray = |v: f32| [v / 255.0, v / 255.0, v / 255.0, 1.0];
    // 編碼值直接相乘,文件雖然是線性混合。
    assert_eq!(pixel(BlendMode::LegacyMultiply, Some(gray(128.0)), gray(128.0), 1.0), [64, 64, 64, 255]);
    assert_eq!(pixel(BlendMode::LegacyGrainMerge, Some(gray(200.0)), gray(100.0), 1.0), [172, 172, 172, 255]);
    assert_eq!(pixel(BlendMode::LegacyDifference, Some(gray(200.0)), gray(100.0), 0.5), [150, 150, 150, 255]);
    // 下方透明:圖層不增加 alpha。
    assert_eq!(pixel(BlendMode::LegacyMultiply, None, gray(128.0), 1.0)[3], 0);
}
