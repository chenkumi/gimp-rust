//! 工具有未套用的預覽時,其他編輯要先套用它,而不是得到 `DocumentBusy`。

use app_core::tool::{Button, RawPointer, ToolId};
use app_core::{Intent, Session};

#[test]
fn editing_layers_applies_a_pending_deformation_first() {
    let s = Session::new(200, 100);
    s.set_tool(&ToolId::new("gimp:n-point-deformation"));
    s.pointer_down(&RawPointer::mouse(60.0, 40.0, 0), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(90.0, 60.0, 20));
    s.pointer_up(&RawPointer::mouse(90.0, 60.0, 40), Button::Primary);
    assert!(s.pending(), "the deformation waits to be applied");
    let layers = s.model().layers.len();

    s.dispatch(Intent::AddLayer);
    s.pump();

    assert!(!s.pending(), "the deformation was applied");
    assert_eq!(s.model().message, None);
    assert_eq!(s.model().layers.len(), layers + 1);
}

#[test]
fn editing_layers_cancels_a_filter_dialog_preview_without_applying_it() {
    let s = Session::new(200, 100);
    let layers = s.model().layers.len();
    let steps = s.model().history.len();
    s.preview_procedure("Offset", "gimp:offset", Some(vec![("x", 10.0), ("y", 0.0), ("type", 0.0)]));

    s.dispatch(Intent::AddLayer);
    s.pump();

    assert!(s.take_preview_cancelled(), "the dialog has to close");
    assert_eq!(s.model().message, None);
    assert_eq!(s.model().layers.len(), layers + 1);
    // 只有「新增圖層」一步:濾鏡沒有被套用。
    let history: Vec<String> = s.model().history.iter().map(|(_, label)| label.clone()).collect();
    assert!(!history.iter().any(|l| l == "Offset"), "the filter was not applied: {history:?}");
    assert_eq!(history.len(), steps + 1, "{history:?}");
}
