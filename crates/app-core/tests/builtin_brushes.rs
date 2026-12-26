//! 內建的產生式筆刷都登錄得起來,名稱不重複。
use app_core::Session;

#[test]
fn every_built_in_brush_registers_under_its_own_name() {
    let s = Session::new(32, 32);
    s.load_builtin_brushes();
    let names = s.model().brush_names.clone();
    assert_eq!(names.len(), 1 + app_core::brush_spec::builtin().len(), "{names:?}");
    assert!(s.model().brush_specs.iter().any(|b| b.name == "Star 40" && b.spikes == 5));
}
