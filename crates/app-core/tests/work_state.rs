//! 工具狀態的保存與讀回:目前工具、顏色與選項能原樣搬到另一份文件。
use app_core::Session;

#[test]
fn tool_state_moves_to_another_session() {
    let a = Session::new(32, 32);
    a.set_tool(&app_core::tool::ToolId("gimp:eraser".into()));
    a.set_tool_option("anti-erase", gimp_engine::Value::Bool(true));
    a.set_color(false, gimp_engine::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
    let state = a.tool_state();

    let b = Session::new(32, 32);
    b.restore_tool_state(&state);
    assert_eq!(b.model().tool_id, a.model().tool_id, "the toolbar follows the restored tool");
    assert_eq!(b.tool_state(), state);
    assert_eq!(b.model().foreground, [255, 0, 0]);
}
