//! 前景選取的預覽畫法:疊色,或遮罩本身的灰階。
use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DisplayFormat, Engine, PixelFormat, Rect, RenderRequest, Rgba, Size, TilePixels, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn the_quick_mask_is_tinted_or_shown_as_grayscale() {
    let e = MemEngine::new();
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let d = e
        .execute(Command::NewDocument { size: Size { w: 20, h: 20 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(red), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 10, 20)) }).unwrap();
    e.execute(Command::SetQuickMask { doc: d, enabled: true }).unwrap();
    // (選取內, 選取外) 的 BGR。
    let pixels = |grayscale: bool| {
        e.execute(Command::SetQuickMaskStyle { doc: d, color: Rgba { r: 0.0, g: 0.0, b: 1.0, a: 0.5 }, grayscale }).unwrap();
        let request = RenderRequest { doc: d, level: 0, region: Rect::new(0, 0, 20, 20), format: DisplayFormat::Bgra8, output: ColorSpace::SRGB, include_pending: false, prefer_gpu: false };
        let batch = e.render_tiles(&request, &[]).unwrap();
        let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tile") };
        let at = |x: usize| [data[x * 4], data[x * 4 + 1], data[x * 4 + 2]];
        (at(5), at(15))
    };
    assert_eq!(pixels(false), ([0, 0, 255], [128, 0, 127]));
    assert_eq!(pixels(true), ([255, 255, 255], [0, 0, 0]));
}

#[test]
fn the_configured_quick_mask_color_is_used_the_next_time() {
    let e = MemEngine::new();
    let d = e
        .execute(Command::NewDocument { size: Size { w: 8, h: 8 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: None, resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let green = Rgba { r: 0.0, g: 1.0, b: 0.0, a: 0.25 };
    e.execute(Command::SetQuickMaskColor { doc: d, color: green }).unwrap();
    e.execute(Command::SetQuickMask { doc: d, enabled: true }).unwrap();
    assert_eq!(e.document(d).unwrap().channels[0].color, green);
}
