//! 外掛套件的安裝與 XCF 的實作紀錄。用到行程內的全域登記,所以自成一個測試檔。
#![cfg(feature = "wasm")]

use gimp_engine::command::ProcedureCall;
use gimp_engine::{Command, Engine};
use gimp_engine_mem::{choose_implementations, install_plugin, installed_plugins, load_plugins, remove_plugin, MemEngine};

const NAME: &str = "gimp:gaussian-blur-fir";

fn package(manifest: &str) -> Vec<u8> {
    let wasm = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fast_blur.wasm")).unwrap();
    gimp_engine_mem::write_zip(&[("manifest.toml".into(), manifest.into()), ("filter.wasm".into(), wasm), ("i18n/zh_TW.tsv".into(), "Gaussian Blur\t高斯模糊".into())])
}

fn manifest(id: &str) -> String {
    format!("id = \"{id}\"\nversion = \"0.1\"\nauthor = \"Example\"\nlicense = \"MIT\"\ninterface = \"0.1.0\"\n")
}

#[test]
fn a_package_installs_is_recorded_in_xcf_and_can_be_removed() {
    let root = std::env::temp_dir().join(format!("gimp-rust-package-{}", std::process::id()));
    let dir = root.join("plug-ins");
    for bad in ["../escape", "Upper", "another.id"] {
        assert!(install_plugin(&dir, &package(&manifest(bad))).is_err(), "{bad}");
    }
    assert!(installed_plugins(&dir).is_empty());

    let installed = install_plugin(&dir, &package(&manifest("example.fast-blur"))).unwrap();
    assert_eq!(installed.replaces.as_deref(), Some(NAME));
    assert_eq!(installed_plugins(&dir), [installed]);
    assert_eq!(load_plugins(&dir).unwrap(), 1);
    choose_implementations([(NAME.to_owned(), "example.fast-blur".to_owned())].into());

    let xcf = root.join("blurred.xcf");
    let e = MemEngine::new();
    let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gimp_dropshadow.xcf");
    let doc = e.execute(Command::OpenDocument { path: data }).unwrap().created_docs[0];
    let layer = e.document(doc).unwrap().active_layer.unwrap();
    e.execute(Command::AddEffect { doc, layer, filter: ProcedureCall { name: NAME.into(), args: vec![] }, at: None }).unwrap();
    e.execute(Command::SaveDocument { doc, path: xcf.clone() }).unwrap();

    let reopen = || {
        let e = MemEngine::new();
        let doc = e.execute(Command::OpenDocument { path: xcf.clone() }).unwrap().created_docs[0];
        e.plugin_warnings(doc)
    };
    assert_eq!(reopen(), Vec::<String>::new(), "same implementation");
    choose_implementations(Default::default());
    assert_eq!(reopen().len(), 1, "saved with the plug-in, opened with the built-in filter");

    remove_plugin(&dir, "example.fast-blur").unwrap();
    assert!(installed_plugins(&dir).is_empty() && !dir.join("example.fast-blur").exists());
    std::fs::remove_dir_all(root).unwrap();
}
