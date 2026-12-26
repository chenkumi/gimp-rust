//! Filters > Decor > Old Photo。
use app_core::{scripts::Script, Session};
use gimp_engine::{ColorSpace, Engine, PixelFormat, Resolution, Rgba, Unit};

#[test]
fn old_photo_is_one_step_and_turns_the_shadows_sepia() {
    let dark = Rgba { r: 0.25, g: 0.25, b: 0.25, a: 1.0 };
    let s = Session::new_blank((64, 64), Resolution::default(), Unit::Pixel, Some(dark), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let engine = s.engine();
    let before = engine.flatten(s.doc_id()).unwrap().data;
    assert!(s.run_script(Script::OldPhoto { defocus: true, border: 8, sepia: true, mottle: true, copy: false }).is_empty());
    assert_eq!(engine.document(s.doc_id()).unwrap().layers.len(), 1);
    let after = engine.flatten(s.doc_id()).unwrap().data;
    // 只有暗部偏紅(color balance 的 shadows)。
    let centre = &after[(32 * 64 + 32) * 4..][..4];
    assert!(centre[0] > centre[2], "{centre:?}");
    engine.undo(s.doc_id()).unwrap();
    assert_eq!(engine.flatten(s.doc_id()).unwrap().data, before);
}
