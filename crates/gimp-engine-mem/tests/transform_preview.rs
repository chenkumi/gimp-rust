//! 變形預覽的畫法:合成在圖層位置,或(GIMP 預設)以不透明度畫在整張影像上面。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, DisplayFormat, Interpolation, PixelFormat, Rect, RenderRequest, Rgba, Size, TilePixels, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn an_uncomposited_preview_lies_on_top_with_its_opacity() {
    let e = MemEngine::new();
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let d = e
        .execute(Command::NewDocument { size: Size { w: 20, h: 20 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(red), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let bottom = e.document(d).unwrap().layers[0].id;
    let green = Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 };
    e.execute(Command::NewLayer { doc: d, name: "top".into(), at: gimp_engine::command::LayerPosition::Top, size: Size { w: 20, h: 20 }, offset: Default::default(), opacity: 1.0, blend: Default::default(), fill: Some(green) }).unwrap();
    let pixel = |on_top: bool, opacity: f32| {
        e.set_preview_style(d, on_top, opacity).unwrap();
        e.preview_transform(d, None).unwrap();
        e.preview_transform(d, Some((bottom, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0], Interpolation::None))).unwrap();
        let request = RenderRequest { doc: d, level: 0, region: Rect::new(0, 0, 20, 20), format: DisplayFormat::Bgra8, output: ColorSpace::SRGB, include_pending: true, prefer_gpu: false };
        let batch = e.render_tiles(&request, &[]).unwrap();
        let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tile") };
        (data[2], data[1])
    };
    // 合成:底層仍在上層之下,看到綠。不合成:紅蓋在上面;半透明時兩色各半。
    assert_eq!(pixel(false, 1.0), (0, 255));
    assert_eq!(pixel(true, 1.0), (255, 0));
    let (r, g) = pixel(true, 0.5);
    assert!(r.abs_diff(128) <= 1 && g.abs_diff(128) <= 1, "{r} {g}");
}
