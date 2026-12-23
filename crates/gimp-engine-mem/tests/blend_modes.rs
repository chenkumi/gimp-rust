//! 其餘的圖層模式:合成結果與 XCF 往返。

use gimp_engine::command::{LayerPatch, LayerPosition};
use gimp_engine::*;
use gimp_engine_mem::MemEngine;

fn solid(e: &MemEngine, blend_space: BlendSpace, mode: BlendMode) -> (DocId, [u8; 4]) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 4, h: 4 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space,
            background: Some(Rgba { r: 1.0, g: 0.5, b: 0.25, a: 1.0 }),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let top = e.execute(Command::AddLayer { doc, name: "top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::Fill { doc, layer: top, color: Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 } }).unwrap();
    e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { blend: Some(mode), ..Default::default() } }).unwrap();
    let px = e.flatten(doc).unwrap().data;
    (doc, [px[0], px[1], px[2], px[3]])
}

#[test]
fn every_mode_composites_and_round_trips_through_xcf() {
    let e = MemEngine::new();
    // HSV value:下方的色相與飽和度,上方的明度(0.5 灰 → V = 128)。
    assert_eq!(solid(&e, BlendSpace::Linear, BlendMode::HsvValue).1, [128, 64, 32, 255]);
    assert_eq!(solid(&e, BlendSpace::Perceptual, BlendMode::HsvValue).1, [128, 64, 32, 255]);

    let dir = std::env::temp_dir().join(format!("gimp-rust-blend-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (mode, name) in BlendMode::LIST {
        let (doc, before) = solid(&e, BlendSpace::Linear, mode);
        let path = dir.join(format!("{name}.xcf"));
        e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
        let loaded = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
        assert_eq!(e.document(loaded).unwrap().layers[0].blend, mode, "{name}");
        assert_eq!(&e.flatten(loaded).unwrap().data[..4], &before, "{name}");
    }
    std::fs::remove_dir_all(dir).ok();
}
