//! 色表的改色、加色、刪色(`gimpimage-colormap.c`)。

use gimp_engine::command::{ColormapChange, IndexedDither, IndexedPalette};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn colormap_entries_can_be_changed_added_and_removed_when_unused() {
    let engine = MemEngine::new();
    let doc = engine
        .execute(Command::NewDocument { size: Size { w: 4, h: 4 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: None, resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = engine.document(doc).unwrap().layers[0].id;
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    engine.execute(Command::Fill { doc, layer, color: red }).unwrap();
    engine.execute(Command::ConvertToIndexed { doc, palette: IndexedPalette::Mono, dither: IndexedDither::None, dither_alpha: false, dither_text: false, remove_unused: false }).unwrap();
    let map = || engine.document(doc).unwrap().colormap.clone().unwrap();
    let pixel = || engine.flatten(doc).unwrap().data[..3].to_vec();
    let used = map().iter().position(|&c| pixel() == c).expect("the fill is on the colormap");
    let edit = |change| engine.execute(Command::EditColormap { doc, change }).map(|_| ());

    edit(ColormapChange::Set { index: used, color: [0, 128, 0] }).unwrap();
    assert_eq!(pixel(), [0, 128, 0], "pixels follow their entry");
    edit(ColormapChange::Add([10, 20, 30])).unwrap();
    assert_eq!(map().len(), 3);
    assert!(edit(ColormapChange::Delete(used)).is_err(), "in use");
    edit(ColormapChange::Delete(2)).unwrap();
    assert_eq!(map().len(), 2);
    engine.undo(doc).unwrap();
    assert_eq!(map().len(), 3);
}
