//! 智慧型物件(內嵌來源的連結圖層)。樣本是 psd-tools 的 `layers/smartobject-layer.psd`(授權見 `data/psd-tools-LICENSE.txt`)。

use gimp_engine::command::{Command, ProcedureCall, Value};
use gimp_engine::{DocId, Engine, Interpolation, LayerId, LayerInfo, Size};
use gimp_engine_mem::MemEngine;

fn open(e: &MemEngine, path: std::path::PathBuf) -> (DocId, LayerId) {
    let doc = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let layer = e.document(doc).unwrap().layers.iter().find(|l| l.link.is_some()).expect("a smart object").id;
    (doc, layer)
}

fn info(e: &MemEngine, doc: DocId, layer: LayerId) -> LayerInfo {
    e.document(doc).unwrap().layers.iter().find(|l| l.id == layer).unwrap().clone()
}

fn sample(e: &MemEngine) -> (DocId, LayerId) {
    open(e, std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/psd-tools-smartobject.psd"))
}

fn temp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("smart-{}-{name}", std::process::id()))
}

fn scale(e: &MemEngine, doc: DocId, layer: LayerId, side: u32) {
    e.execute(Command::ScaleLayer { doc, layer, size: Size { w: side, h: side }, interpolation: Interpolation::Cubic }).unwrap();
}

#[test]
fn scaling_renders_from_the_embedded_source() {
    let e = MemEngine::new();
    let (doc, layer) = sample(&e);
    let link = info(&e, doc, layer).link.unwrap();
    assert!(link.embedded && !link.modified && link.path.to_str() == Some("A.png"), "{link:?}");
    let original = e.flatten(doc).unwrap().data;
    scale(&e, doc, layer, 4);
    scale(&e, doc, layer, 32);
    assert_eq!(e.flatten(doc).unwrap().data, original);
    assert!(!info(&e, doc, layer).link.unwrap().modified);
}

#[test]
fn smart_objects_and_their_filters_survive_psd_and_xcf() {
    let e = MemEngine::new();
    let (doc, layer) = sample(&e);
    scale(&e, doc, layer, 16);
    let small = e.flatten(doc).unwrap().data;
    let blur = ProcedureCall::new("gimp:gaussian-blur-fir").arg("std-dev-x", Value::Float(1.0)).arg("std-dev-y", Value::Float(1.0)).arg("perceptual", Value::Bool(true));
    e.execute(Command::AddEffect { doc, layer, filter: blur, at: None }).unwrap();

    let psd = temp("a.psd");
    e.execute(Command::ExportImage { doc, path: psd.clone(), format: None, options: vec![("editable-filters".into(), Value::Bool(true))] }).unwrap();
    let (again, l) = open(&e, psd.clone());
    let found = info(&e, again, l);
    let link = found.link.clone().unwrap();
    // 來源仍是 32×32,不是縮小後的像素。
    assert!(link.embedded && link.source.w >= 32 && found.effects.len() == 1, "{link:?}");
    assert_eq!(found.effects[0].procedure, "gimp:gaussian-blur-fir");
    e.execute(Command::RemoveEffect { doc: again, layer: l, effect: found.effects[0].id }).unwrap();
    let back = e.flatten(again).unwrap().data;
    assert!(back.iter().zip(&small).all(|(a, b)| a.abs_diff(*b) <= 2), "the unfiltered object matches");
    scale(&e, again, l, info(&e, again, l).size.w * 2);
    assert!(!info(&e, again, l).link.unwrap().modified);

    let xcf = temp("a.xcf");
    e.execute(Command::SaveCopy { doc, path: xcf.clone() }).unwrap();
    let (saved, l) = open(&e, xcf.clone());
    assert!(info(&e, saved, l).link.unwrap().embedded);
    assert_eq!(e.flatten(saved).unwrap().data, e.flatten(doc).unwrap().data);
    for _ in 0..2 {
        e.execute(Command::ReloadLink { doc: saved, layer: l }).unwrap();
        assert!(!info(&e, saved, l).link.unwrap().modified);
    }
    let _ = std::fs::remove_file(xcf);
    std::fs::rename(psd, temp("kept.psd")).unwrap();
}
