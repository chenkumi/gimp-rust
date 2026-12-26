//! 截圖開成新影像(擷取本身需要桌面,不在測試裡做)。
use app_core::{screenshot::Capture, Session};
use gimp_engine::Engine;

#[test]
fn captured_pixels_become_a_new_image() {
    let rgba: Vec<u8> = [10u8, 20, 30, 255].repeat(6 * 4);
    let s = Session::from_capture(Capture { width: 6, height: 4, rgba: rgba.clone() }).unwrap();
    assert_eq!(s.engine().flatten(s.doc_id()).unwrap().data.to_vec(), rgba);
}
