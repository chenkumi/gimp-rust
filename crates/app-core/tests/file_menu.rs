//! File 選單:匯入來源檔的 Revert / Overwrite 路徑。

use app_core::Session;
use gimp_engine::{ColorSpace, PixelFormat};

#[test]
fn an_imported_file_can_be_reverted_and_overwritten() {
    let blank = Session::new_blank((4, 4), Default::default(), Default::default(), None, PixelFormat::RGBA8, ColorSpace::SRGB, None);
    assert_eq!((blank.revert_path(), blank.overwrite_path()), (None, None));
    let path = std::env::temp_dir().join(format!("gimp-rust-source-{}.png", std::process::id()));
    blank.export(path.clone()).unwrap();
    let opened = Session::open(path.clone()).unwrap();
    assert_eq!((opened.revert_path(), opened.overwrite_path()), (Some(path.clone()), Some(path.clone())));
    std::fs::remove_file(path).ok();
}
