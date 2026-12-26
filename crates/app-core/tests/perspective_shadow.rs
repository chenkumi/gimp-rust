//! `script-fu-perspective-shadow`:影子是選取外框投影成的梯形,底邊與物件同寬同底,放在物件下面。

use app_core::Session;
use app_core::scripts::Script;
use gimp_engine::command::{LayerPosition, SelectionOp, SelectionShape};
use gimp_engine::{BlendMode, Command, Engine, Interpolation, Point, Rect, Rgba, Size};

#[test]
fn the_shadow_leans_right_from_the_base_of_the_object() {
    let s = Session::new(200, 100);
    let e = s.engine();
    let doc = e.documents()[0];
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let layer = e
        .execute(Command::NewLayer { doc, name: "Box".into(), at: LayerPosition::Top, size: Size { w: 200, h: 100 }, offset: Point { x: 0, y: 0 }, opacity: 1.0, blend: BlendMode::Normal, fill: None })
        .unwrap()
        .created_layers[0];
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(20, 40, 40, 40)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: red }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    e.execute(Command::SetActiveLayer { doc, layer }).unwrap();
    s.pump();

    let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    s.run_script(Script::PerspectiveShadow { angle: 45.0, distance: 5.0, length: 1.0, blur: 0, color: black, opacity: 0.8, interpolation: Interpolation::Linear, allow_resize: false });
    let info = e.document(doc).unwrap();
    assert_eq!(info.layers[0].name, "Box");
    assert_eq!((info.layers[1].name.as_str(), info.layers[1].opacity), ("Perspective Shadow", 0.8));
    // 45 度、長度 1 倍高:頂邊在 y = 80 - 40 * sin 45 ≈ 51.7,寬 32(40 * 4/5),左端 x = 20 + 4 + 28.3。
    let shadow = &info.layers[1];
    assert_eq!((shadow.offset.x, shadow.offset.y), (20, 51));
    assert_eq!((shadow.offset.x + shadow.size.w as i32, shadow.offset.y + shadow.size.h as i32), (85, 80));
}
