//! Text 工具:點畫布建立文字圖層,面板的輸入欄改文字(邊打邊套用)。一個測試檔一個行程。

use std::time::Duration;

use app_core::tool::builtin::text_tool::TEXT;
use app_core::tool::{Button, RawPointer, ToolId};
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn wait(app: &mut Headless, what: &str, done: impl Fn() -> bool) {
    app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
}

#[test]
fn a_text_layer_is_made_by_a_click_and_edited_in_the_panel() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let s = nsh_canvas::session();
    let model = || nsh_canvas::session().model();
    let text = || model().layers.iter().find(|l| l.active).and_then(|l| l.text.as_ref().map(|t| t.text.clone()));

    s.set_tool(&ToolId::new(TEXT));
    s.pointer_down(&RawPointer::mouse(40.0, 40.0, 1_000_000), Button::Primary);
    s.pointer_up(&RawPointer::mouse(40.0, 40.0, 1_030_000), Button::Primary);
    // A click leaves an empty frame; the first typed character makes the layer.
    s.tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Char('T'), mods: app_core::tool::Mods { shift: false, ctrl: false, alt: false }, pressed: true });
    // 圖層是非同步建立的:等它出現才能改文字。
    wait(&mut app, "typed layer", || text().as_deref() == Some("T"));
    s.dispatch(app_core::Intent::SetLayerText("Text".into()));
    wait(&mut app, "text layer", || text().as_deref() == Some("Text"));

    // 面板出現輸入欄;輸入的文字邊打邊套用到圖層。
    // 測試直接操作 Session,畫面在下一個意圖(這裡是 Select > None)之後才刷新,真實的前端每次輸入都會刷新。
    app.press("Select").unwrap();
    app.press("None").unwrap();
    // The menu closes a frame later; pressing "Settings" while it is still up hits the popup instead.
    app.wait_for_gone("Invert", Duration::from_secs(5)).unwrap();
    app.press("Settings").unwrap();
    // The Outline options (GIMP's "Filled" is the default of the Outline choice) are on the panel.
    assert!(app.shows("Filled"), "outline option missing");
    app.clear("text:Text").unwrap();
    app.type_text("text:Layer text", "Hello").unwrap();
    wait(&mut app, "text applied", || text().as_deref() == Some("Hello"));

    // 輸入法組字(畫布上的透明輸入欄):只做畫面預覽,文件不變;之後照常打字。
    app.compose("Text", "ㄓㄨ").unwrap();
    assert_eq!(text().as_deref(), Some("Hello"), "composing does not change the document");
    app.compose("Text", "").unwrap();
    app.type_text("text:Hello", "!").unwrap();
    wait(&mut app, "typing after a composition", || text().as_deref() == Some("Hello!"));

    // Box:切到 Fixed 時取圖層目前的大小,切回 Dynamic 放掉;Indentation、Hinting、Language 寫進文字圖層。
    let params = || model().layers.iter().find(|l| l.active).and_then(|l| l.text.clone()).unwrap();
    let choose = |s: &str| gimp_engine::Value::String(s.into());
    s.set_tool_option("box-mode", choose("fixed"));
    wait(&mut app, "fixed box", || params().box_size.is_some());
    s.set_tool_option("box-mode", choose("dynamic"));
    wait(&mut app, "dynamic box", || params().box_size.is_none());
    s.set_tool_option("indent", gimp_engine::Value::Float(7.0));
    s.set_tool_option("hinting", choose("none"));
    s.set_tool_option("language", choose("zh-tw"));
    wait(&mut app, "text options", || {
        let p = params();
        (p.indent, p.hinting, p.language.as_str()) == (7.0, gimp_engine::TextHinting::None, "zh-tw")
    });
}
