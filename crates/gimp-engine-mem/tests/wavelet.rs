//! Wavelet Decompose:細節層以 Grain merge 疊回剩餘層要還原原圖。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, ProcedureCall, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

#[test]
fn the_decomposition_recomposes_to_the_original() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 32, h: 32 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 0.3, g: 0.6, b: 0.2, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::ApplyFilter { doc, layer, filter: ProcedureCall { name: "gimp:noise-spread".into(), args: vec![("amount-x".into(), Value::Int(3))] }, region: None }).unwrap();
    e.execute(Command::ApplyFilter { doc, layer, filter: ProcedureCall { name: "gimp:blinds".into(), args: vec![] }, region: None }).unwrap();
    let before = e.flatten(doc).unwrap().data;
    e.execute(Command::WaveletDecompose { doc, layer, scales: 3, create_group: true, create_masks: false }).unwrap();
    let info = e.document(doc).unwrap();
    let group = &info.layers[0];
    assert_eq!(group.children.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Scale 1", "Scale 2", "Scale 3", "Residual"]);
    let after = e.flatten(doc).unwrap().data;
    assert!(before.iter().zip(after.iter()).all(|(a, b)| a.abs_diff(*b) <= 1));
}
