//! 同名濾鏡的替換實作。用到行程內的全域登記,所以自成一個測試檔。

use std::sync::Arc;

use gimp_engine::command::ProcedureCall;
use gimp_engine::extension::{Args, ParamSpec, ParamType, Procedure, ProcedureContext, ProcedureInfo};
use gimp_engine::{Command, Engine, Result, Value};
use gimp_engine_mem::{choose_implementations, register_implementation, MemEngine};

/// 假的「更好的反相」:什麼都不做,只回報自己被呼叫。
struct Fake(ProcedureInfo);

impl Procedure for Fake {
    fn info(&self) -> &ProcedureInfo {
        &self.0
    }

    fn run(&self, _cx: &mut ProcedureContext<'_>, _args: &Args) -> Result<Vec<Value>> {
        Ok(vec![Value::String("fake".into())])
    }
}

fn info_of(name: &str) -> ProcedureInfo {
    MemEngine::new().procedures().into_iter().find(|p| p.name == name).unwrap()
}

/// 對一個紅色影像套反相,回傳左上角像素。
fn inverted() -> Vec<u8> {
    let e = MemEngine::new();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gimp_dropshadow.xcf");
    let doc = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let layer = e.document(doc).unwrap().active_layer.unwrap();
    let filter = ProcedureCall { name: "gimp:invert".into(), args: vec![] };
    e.execute(Command::ApplyFilter { doc, layer, filter, region: None }).unwrap();
    e.flatten(doc).unwrap().data[(60 * 400 + 80) * 4..][..4].to_vec()
}

#[test]
fn a_chosen_implementation_replaces_the_built_in_one_under_the_same_name() {
    let builtin = inverted();
    let fake = info_of("gimp:invert");
    register_implementation("test.fake", Arc::new(Fake(fake.clone()))).unwrap();
    assert_eq!(inverted(), builtin, "registering alone changes nothing");
    choose_implementations([("gimp:invert".to_owned(), "test.fake".to_owned())].into());
    assert_ne!(inverted(), builtin);
    choose_implementations([("gimp:invert".to_owned(), "gone".to_owned())].into());
    assert_eq!(inverted(), builtin, "a missing implementation falls back to the built-in one");

    // 對不上原本介面的不准登記。
    let unknown = ProcedureInfo { name: "gimp:nothing".into(), ..fake.clone() };
    assert!(register_implementation("test.a", Arc::new(Fake(unknown))).is_err());
    let blur = info_of("gimp:gaussian-blur");
    assert!(register_implementation("test.b", Arc::new(Fake(ProcedureInfo { params: vec![], ..blur.clone() }))).is_err());
    let mut params = blur.params.clone();
    params.push(ParamSpec { name: "quality".into(), label: "Quality".into(), ty: ParamType::Int, default: None, range: None });
    assert!(register_implementation("test.c", Arc::new(Fake(ProcedureInfo { params, ..blur }))).is_err());
}
