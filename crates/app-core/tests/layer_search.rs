//! 圖層搜尋的三種方式(文字、萬用字元、正規式)與圖層集合。
use app_core::{Intent, Session, name_matcher};

#[test]
fn glob_matches_the_whole_name_and_regex_any_part() {
    let m = |term: &str, name: &str| name_matcher(term).unwrap()(name);
    assert!(m("glob:Layer ?", "Layer 1") && !m("glob:Layer ?", "Layer 12") && m("glob:*copy*", "a copy 2"));
    assert!(!m("glob:layer*", "Layer"), "patterns are case sensitive");
    assert!(m("glob:a.b", "a.b") && !m("glob:a.b", "axb"), "other characters are literal");
    assert!(m("regex:er \\d$", "Layer 1") && !m("regex:^ayer", "Layer"));
    assert!(m("lay", "Layer 1"), "plain text still matches word starts");
    assert!(name_matcher("regex:(").is_err());
}

#[test]
fn a_saved_set_selects_its_layers_again() {
    let s = Session::new(16, 16);
    s.dispatch(Intent::AddLayer);
    s.pump();
    let ids: Vec<_> = s.model().layers.iter().map(|l| l.id).collect();
    s.dispatch(Intent::SelectLayersByName("glob:*".into()));
    s.save_layer_set("both");
    s.dispatch(Intent::SelectLayer(ids[0]));
    assert_eq!(s.model().layers.iter().filter(|l| l.selected).count(), 1);
    s.select_layer_set("both");
    assert_eq!(s.model().layers.iter().filter(|l| l.selected).count(), ids.len());
    s.delete_layer_set("both");
    assert!(s.layer_set_names().is_empty());
}
