//! 文件集合(分頁):新增、切換、關閉時目前文件與 epoch 的行為。

use app_core::{Session, Workspace};
use gimp_engine::{ColorSpace, PixelFormat, Resolution, Unit};

fn blank(w: u32) -> Session {
    Session::new_blank((w, 10), Resolution::default(), Unit::Inch, None, PixelFormat::RGBA8, ColorSpace::SRGB, None)
}

#[test]
fn adding_a_tab_activates_it_and_bumps_the_epoch() {
    let ws = Workspace::new(blank(10));
    let e0 = ws.epoch();
    ws.add(blank(20));
    assert_eq!((ws.len(), ws.active_index()), (2, 1));
    assert_eq!(ws.active().image_size(), (20, 10));
    assert!(ws.epoch() > e0);
    // 切到已經是目前的分頁不算變動。
    let e1 = ws.epoch();
    ws.activate(1);
    assert_eq!(ws.epoch(), e1);
    ws.activate(0);
    assert_eq!(ws.active().image_size(), (10, 10));
    assert!(ws.epoch() > e1);
}

#[test]
fn closing_keeps_the_active_document_and_may_empty_the_workspace() {
    let ws = Workspace::new(blank(10));
    ws.add(blank(20));
    ws.add(blank(30));
    ws.activate(2);
    // 關掉左邊的分頁:目前的仍是 30。
    assert!(ws.close(0));
    assert_eq!(ws.active().image_size(), (30, 10));
    // 關掉目前(最右)的分頁:換成左邊的。
    assert!(ws.close(1));
    assert_eq!(ws.active().image_size(), (20, 10));
    // 最後一份也可以關:集合變空、程式照常開著(同 GIMP),之後還能再開新的。
    let e = ws.epoch();
    assert!(ws.close(0));
    assert!(ws.is_empty() && ws.epoch() > e);
    assert!(!ws.close(0), "nothing left to close");
    ws.add(blank(40));
    assert_eq!((ws.len(), ws.active().image_size()), (1, (40, 10)));
}

#[test]
fn a_workspace_can_start_without_documents() {
    let ws = Workspace::empty(blank(1));
    assert!(ws.is_empty());
    assert!(ws.tabs().is_empty());
    // 沒有文件時目前的是看不見的空白;第一份加進來後它成為目前的,空白就不再出現。
    assert_eq!(ws.active().image_size(), (1, 10));
    let e0 = ws.epoch();
    ws.add(blank(20));
    assert_eq!((ws.is_empty(), ws.len(), ws.active_index()), (false, 1, 0));
    assert_eq!(ws.active().image_size(), (20, 10));
    assert!(ws.epoch() > e0);
    // 沒有文件時關閉什麼也不做。
    assert!(!Workspace::empty(blank(1)).close(0));
}

#[test]
fn tabs_show_names_and_unsaved_marks() {
    let ws = Workspace::new(blank(10));
    assert!(!ws.tabs()[0].dirty);
    ws.active().dispatch(app_core::Intent::AddLayer);
    assert!(ws.tabs()[0].dirty);
}

#[test]
fn the_document_and_its_epoch_come_as_one_pair() {
    let ws = Workspace::new(blank(10));
    let (s, e) = ws.active_with_epoch();
    assert_eq!((s.image_size(), e), ((10, 10), ws.epoch()));
    ws.add(blank(20));
    let (s, e2) = ws.active_with_epoch();
    assert_eq!((s.image_size(), e2 > e), ((20, 10), true));
}

#[test]
fn save_runs_as_a_task_and_remembers_the_file_only_when_it_worked() {
    let s = blank(10);
    let dir = std::env::temp_dir().join("gimp-rust-save-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let wait = |s: &Session| {
        for _ in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            s.pump();
            if s.model().task.is_none() {
                return;
            }
        }
        panic!("the save did not finish");
    };
    // A path that cannot be written: no file is remembered, and the error is the model's message.
    s.save(dir.join("no-such-dir").join("x.xcf"));
    wait(&s);
    assert!(s.model().file.is_none());
    // A good one.
    let path = dir.join("saved.xcf");
    s.save(path.clone());
    wait(&s);
    assert_eq!(s.model().file.as_deref(), Some(path.display().to_string().as_str()));
    assert!(!s.model().dirty);
}

#[test]
fn a_float_document_opens_as_a_session() {
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((40, 20), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA_F32, ColorSpace::LINEAR_SRGB, None);
    assert_eq!(Workspace::new(s).len(), 1);
}

#[test]
fn a_16_bit_document_opens_as_a_session() {
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((40, 20), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA16, ColorSpace::SRGB, None);
    let ws = Workspace::new(s);
    assert_eq!(ws.len(), 1, "the document is open");
}

#[test]
fn converting_a_profile_runs_as_a_task_and_reports_a_bad_profile() {
    use app_core::Intent;
    let s = blank(10);
    let wait = |s: &Session| {
        for _ in 0..300 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            s.pump();
            if s.model().task.is_none() {
                return;
            }
        }
        panic!("the conversion did not finish");
    };
    let convert = |profile| Intent::ConvertProfile { profile, intent: Default::default(), black_point_compensation: true };
    s.dispatch(convert(Some(vec![1, 2, 3])));
    wait(&s);
    assert!(s.model().message.is_some() && !s.model().dirty);
    let dir = r"C:\Windows\System32\spool\drivers\color\";
    if let Ok(srgb) = std::fs::read(format!("{dir}sRGB Color Space Profile.icm")) {
        s.dispatch(convert(Some(srgb)));
        wait(&s);
        assert!(s.model().dirty, "a converted document has unsaved changes");
    }
    let Ok(wide) = std::fs::read(format!("{dir}RSWOP.icm")) else { return };
    // 這是 CMYK 描述檔,RGB 文件要拒絕;錯誤走同一條訊息路徑。
    let before = s.model().message.clone();
    s.dispatch(convert(Some(wide)));
    wait(&s);
    assert!(s.model().message.is_some(), "{before:?}");
}
