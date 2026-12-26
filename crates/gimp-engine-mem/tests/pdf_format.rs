//! PDF 匯入:每頁一層,第一頁在最下面,預設 300 ppi 填白。
use gimp_engine::{Command, Engine, Value};
use gimp_engine_mem::MemEngine;

/// 兩頁(72×36 與 36×72 點),第一頁整頁塗紅。沒有 xref 表,讀取端會自行掃描物件。
const PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 72 36]/Contents 5 0 R>>endobj
4 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 36 72]>>endobj
5 0 obj<</Length 24>>stream
1 0 0 rg 0 0 72 36 re f
endstream endobj
trailer<</Root 1 0 R>>
%%EOF";

#[test]
fn pages_become_layers_at_the_asked_density() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-pdf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.pdf");
    std::fs::write(&path, PDF).unwrap();
    let e = MemEngine::new();
    let doc = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let info = e.document(doc).unwrap();
    assert_eq!((info.size.w, info.size.h), (300, 300));
    let layers: Vec<_> = info.layers.iter().map(|l| (l.name.as_str(), l.size.w, l.size.h)).collect();
    assert_eq!(layers, [("Page 2", 150, 300), ("Page 1", 300, 150)]);
    let one = e.execute(Command::OpenDocumentWith { path, options: vec![("pages".into(), Value::String("0".into())), ("pixel-density".into(), Value::Float(72.0))] }).unwrap().created_docs[0];
    assert_eq!(&e.flatten(one).unwrap().data[..4], [255, 0, 0, 255]);
    // 匯出後再開:頁面大小依解析度,像素不變。
    let out = dir.join("b.pdf");
    e.execute(Command::ExportImage { doc: one, path: out.clone(), format: None, options: vec![] }).unwrap();
    let back = e.execute(Command::OpenDocumentWith { path: out, options: vec![("pixel-density".into(), Value::Float(72.0))] }).unwrap().created_docs[0];
    assert_eq!(e.document(back).unwrap().size, e.document(one).unwrap().size);
    assert_eq!(&e.flatten(back).unwrap().data[..4], [255, 0, 0, 255]);
    std::fs::remove_dir_all(&dir).unwrap();
}
