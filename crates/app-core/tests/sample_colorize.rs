//! Colors > Map > Sample Colorize:灰色圖層以下面的紅色圖層上色。
use app_core::{Intent, Session};
use gimp_engine::{ColorSpace, Engine, PixelFormat, Resolution, Rgba, Unit};

#[test]
fn the_layer_takes_the_colors_of_the_layer_below() {
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let s = Session::new_blank((8, 8), Resolution::default(), Unit::Pixel, Some(red), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let settle = |s: &Session| {
        s.host().executor().flush();
        s.pump();
    };
    s.dispatch(Intent::AddLayer);
    settle(&s);
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let layer = s.model().layers[0].id;
    s.run_command("Fill", |doc| gimp_engine::Command::Fill { doc, layer, color: white });
    settle(&s);
    s.sample_colorize(0, vec![("hold-inten", gimp_engine::Value::Bool(false))]).unwrap();
    settle(&s);
    let flat = s.engine().flatten(s.doc_id()).unwrap().data;
    // 白色亮度比唯一的樣本亮,補出來的顏色偏紅到白之間。
    assert!(flat[0] == 255 && flat[1] > 128, "{:?}", &flat[..4]);
    assert!(s.sample_colorize(1, Vec::new()).is_err());
}
