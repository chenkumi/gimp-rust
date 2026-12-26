//! SVG 匯入:依原大小或指定寬度點陣化。
use gimp_engine::{Command, Engine, Value};
use gimp_engine_mem::MemEngine;

#[test]
fn an_svg_is_rasterized_at_the_asked_width() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-svg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.svg");
    std::fs::write(&path, r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="5"><rect width="10" height="5" fill="red"/></svg>"#).unwrap();
    let e = MemEngine::new();
    let size = |options: Vec<(String, Value)>| {
        let d = e.execute(Command::OpenDocumentWith { path: path.clone(), options }).unwrap().created_docs[0];
        assert_eq!(&e.flatten(d).unwrap().data[..4], [255, 0, 0, 255]);
        e.document(d).unwrap().size
    };
    assert_eq!((size(vec![]).w, size(vec![]).h), (10, 5));
    let big = size(vec![("width".into(), Value::Float(40.0))]);
    assert_eq!((big.w, big.h), (40, 20));
    std::fs::remove_dir_all(&dir).unwrap();
}
