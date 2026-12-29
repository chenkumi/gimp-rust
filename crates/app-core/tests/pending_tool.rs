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
