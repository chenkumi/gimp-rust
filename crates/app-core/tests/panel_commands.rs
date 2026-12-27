//! 圖層、路徑、選取的指令:路徑鎖定、反向 / 原地貼上、貼上置中於檢視、Strong Undo、色表交換、以圖樣描邊。
use app_core::{Intent, Session};
use gimp_engine::Rect;

fn run(s: &Session, intent: Intent) {
    s.dispatch(intent);
    // 面板的指令在工具執行緒上跑,等它做完。
    std::thread::sleep(std::time::Duration::from_millis(200));
    s.pump();
}

#[test]
fn paste_in_view_strong_undo_and_path_locks() {
    let s = Session::new(100, 100);

    // 貼上置中於檢視範圍。
    run(&s, Intent::SelectAll);
    run(&s, Intent::Copy);
    let s = Session::new(200, 200);
    run(&s, Intent::PasteInView { floating: false, view: Rect::new(100, 0, 100, 100) });
    let l = s.model().layers.into_iter().find(|l| l.active).unwrap();
    assert_eq!((l.offset.x, l.offset.y), (100, 0), "centred on the view and kept inside the image");

    // Strong Undo 把連續的屬性步驟一次走完。
    let id = l.id;
    let name = l.name.clone();
    run(&s, Intent::RenameLayer(id, "a".into()));
    run(&s, Intent::RenameLayer(id, "b".into()));
    run(&s, Intent::StrongUndo);
    assert_eq!(s.model().layers.iter().find(|l| l.id == id).unwrap().name, name, "weak steps undone together");

    // 鎖住可見性的路徑不能開關。
    run(&s, Intent::NewPath);
    let path = s.model().paths[0].id;
    run(&s, Intent::SetPathLock { path, strokes: None, position: None, visibility: Some(true) });
    let visible = s.model().paths[0].visible;
    run(&s, Intent::SetPathVisible(path, !visible));
    assert_eq!(s.model().paths[0].visible, visible, "locked visibility");
}
