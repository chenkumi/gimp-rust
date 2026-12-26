//! 任意字級、基線與字距寫成 `<span>` 屬性,讀得回來。
use app_core::text_markup::{StyleChange, apply, parse};

#[test]
fn size_rise_and_kerning_round_trip_through_markup() {
    let m = apply("abc", None, 1, 2, StyleChange::Size(30 * 1024)).unwrap().unwrap();
    let m = apply("abc", Some(&m), 1, 3, StyleChange::Rise(2048)).unwrap().unwrap();
    let m = apply("abc", Some(&m), 1, 2, StyleChange::Spacing(-512)).unwrap().unwrap();
    assert!(m.contains("<span size=\"30720\" rise=\"2048\" letter_spacing=\"-512\">b</span>"), "{m}");
    let spans = parse(&m, "abc").unwrap();
    assert_eq!((spans[1].points, spans[1].rise, spans[1].spacing), (Some(30720), 2048, -512));
    assert_eq!((spans[2].points, spans[2].rise), (None, 2048));
    let m = apply("abc", Some(&m), 1, 2, StyleChange::Size(0)).unwrap().unwrap();
    assert!(!m.contains("size="), "{m}");
}
