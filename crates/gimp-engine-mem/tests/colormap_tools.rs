//! Smooth Palette、Rearrange / Set Colormap。
use gimp_engine::command::{ColormapChange, IndexedPalette};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn smooth_palette_and_colormap_changes() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 8, h: 8 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;

    let made = e.execute(Command::SmoothPalette { doc, layer, width: 16, height: 4, tries: 2 }).unwrap().created_docs[0];
    let flat = e.flatten(made).unwrap();
    assert_eq!(e.document(made).unwrap().size, Size { w: 16, h: 4 });
    assert!(flat.data.chunks_exact(4).all(|p| p == [255, 0, 0, 255]));

    let palette = IndexedPalette::Custom(vec![[255, 0, 0], [0, 0, 255]]);
    e.execute(Command::ConvertToIndexed { doc, palette, dither: Default::default(), dither_alpha: false, dither_text: false, remove_unused: false }).unwrap();
    e.execute(Command::EditColormap { doc, change: ColormapChange::Reorder(vec![1, 0]) }).unwrap();
    assert_eq!(e.document(doc).unwrap().colormap.clone().unwrap(), [[0, 0, 255], [255, 0, 0]]);
    assert!(e.execute(Command::EditColormap { doc, change: ColormapChange::Replace(vec![[9, 9, 9]]) }).is_err());
    e.execute(Command::EditColormap { doc, change: ColormapChange::Replace(vec![[9, 9, 9], [0, 255, 0]]) }).unwrap();
    assert_eq!(&e.flatten(doc).unwrap().data[..4], [0, 255, 0, 255]);
}
