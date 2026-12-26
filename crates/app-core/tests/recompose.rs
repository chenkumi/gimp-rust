//! Colors > Components:分解成圖層後 Recompose 寫回原圖層。
use app_core::Session;

#[test]
fn recompose_writes_back_into_the_source_layer() {
    let source = Session::new(8, 8);
    let layer = source.model().layers[0].id;
    let before = source.engine().flatten(source.doc_id()).unwrap().data;
    let parts = source.decompose(layer, 0, true).unwrap();
    parts[0].recompose().unwrap();
    source.host().executor().flush();
    source.pump();
    assert_eq!(source.engine().flatten(source.doc_id()).unwrap().data, before);
    assert!(source.recompose().is_err());
}
