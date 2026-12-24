//! 快速鍵綁定與設定檔。設定是行程內的全域,所以只放一個測試。

use app_core::prefs::{self, Binding};

fn defaults() -> Vec<Binding> {
    [("undo", vec!["Ctrl+KeyZ"]), ("tool:brush", vec!["KeyP"])].map(|(id, keys)| Binding { id: id.into(), label: id.into(), keys: keys.into_iter().map(String::from).collect() }).to_vec()
}

#[test]
fn a_rebound_key_moves_and_is_stored() {
    let file = std::env::temp_dir().join(format!("gimp-rust-prefs-{}", std::process::id()));
    prefs::set_prefs_file(file.clone());
    prefs::bind(defaults(), "tool:brush", Some("Ctrl+KeyZ"));
    let now = prefs::bindings(defaults());
    assert_eq!((now[0].keys.len(), now[1].keys.clone()), (0, vec!["Ctrl+KeyZ".to_owned()]));
    prefs::set_prefs_file(file.clone());
    assert_eq!(prefs::bindings(defaults()), now, "read back from the file");
    prefs::reset_keys();
    assert_eq!(prefs::bindings(defaults()), defaults());
    assert_eq!(prefs::display(&prefs::combo(true, true, false, "KeyZ")), "Ctrl+Shift+Z");
    let _ = std::fs::remove_file(file);
}
