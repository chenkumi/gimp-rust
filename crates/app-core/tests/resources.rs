//! Resources (gradients, palettes, patterns, fonts), the Gradient tool and pattern fills through `Session`.

use app_core::tool::builtin::{bucket_fill::BUCKET_FILL, gradient::GRADIENT};
use app_core::tool::{Button, RawPointer, ToolId};
use gimp_engine::Value;
use app_core::Intent;
use app_core::resources;

/// A white single-layer image (`Session::new` makes a demo scene with several layers).
fn blank(w: u32, h: u32) -> app_core::Session {
    use gimp_engine::{ColorSpace, PixelFormat, Resolution, Rgba, Unit};
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    app_core::Session::new_blank((w, h), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA8, ColorSpace::SRGB, None)
}

fn at(x: f32, y: f32, t_ms: u64) -> RawPointer {
    RawPointer::mouse(x, y, t_ms * 1000)
}

/// Waits for the background task (the tool's command) to finish.
fn settle(s: &app_core::Session) {
    let t = std::time::Instant::now();
    loop {
        s.host().executor().flush();
        s.pump();
        if s.model().task.is_none() && s.host().executor().in_flight() == 0 {
            return;
        }
        assert!(t.elapsed().as_secs() < 10, "the task did not finish");
    }
}

fn drag(s: &app_core::Session, from: (f32, f32), to: (f32, f32)) {
    s.pointer_down(&at(from.0, from.1, 0), Button::Primary);
    s.pointer_moved(&at((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0, 20));
    s.pointer_moved(&at(to.0, to.1, 40));
    s.pointer_up(&at(to.0, to.1, 60), Button::Primary);
    settle(s);
}

/// Enter makes the pending gradient.
fn enter(s: &app_core::Session) {
    s.tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Enter, mods: Default::default(), pressed: true });
    settle(s);
}

fn red(s: &app_core::Session, x: i32) -> f32 {
    s.color_at((x, 10)).unwrap().r
}

#[test]
fn the_gradient_tool_draws_the_active_gradient_between_the_drag_ends() {
    let s = blank(200, 100);
    s.set_tool(&ToolId::new(GRADIENT));
    // Black foreground to white background (the defaults), left to right.
    drag(&s, (20.0, 10.0), (180.0, 10.0));
    enter(&s);
    assert_eq!(s.model().undo_label.as_deref(), Some("Gradient"));
    assert!(red(&s, 5) < 0.02 && red(&s, 195) > 0.98, "{} {}", red(&s, 5), red(&s, 195));
    let mid = red(&s, 100);
    assert!((mid - 0.5).abs() < 0.05, "{mid}");

    // A plain click draws nothing; Undo takes the gradient away.
    let before = s.model().history_current;
    s.pointer_down(&at(50.0, 50.0, 100), Button::Primary);
    s.pointer_up(&at(50.0, 50.0, 130), Button::Primary);
    settle(&s);
    assert_eq!(s.model().history_current, before);
    s.dispatch(Intent::Undo);
    settle(&s);
    assert_eq!(red(&s, 5), 1.0, "back to the white background");
}

#[test]
fn the_gradient_stays_adjustable_until_enter() {
    let s = blank(200, 100);
    s.set_tool(&ToolId::new(GRADIENT));
    let history = s.model().history_current;
    drag(&s, (20.0, 10.0), (180.0, 10.0));
    // Previewed but not made: no undo step yet, and Escape drops it.
    assert_eq!(s.model().history_current, history);
    s.tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Escape, mods: Default::default(), pressed: true });
    settle(&s);
    assert_eq!(s.model().history_current, history);
    assert_eq!(red(&s, 100), 1.0, "nothing was drawn");

    // Dragging the end handle changes the line: the gradient now ends at x = 100.
    drag(&s, (20.0, 10.0), (180.0, 10.0));
    drag(&s, (180.0, 10.0), (100.0, 10.0));
    enter(&s);
    assert_eq!(s.model().undo_label.as_deref(), Some("Gradient"));
    assert!(red(&s, 5) < 0.02 && red(&s, 150) > 0.98, "white from the new end on: {} {}", red(&s, 5), red(&s, 150));
    assert!((red(&s, 60) - 0.5).abs() < 0.05, "the middle is at x = 60: {}", red(&s, 60));

    // Leaving the tool makes a pending gradient too.
    let steps = s.model().history_current;
    drag(&s, (10.0, 50.0), (190.0, 50.0));
    s.set_tool(&ToolId::new(BUCKET_FILL));
    settle(&s);
    assert_ne!(s.model().history_current, steps);
}

#[test]
fn another_gradient_and_the_reverse_option_change_the_result() {
    let s = blank(200, 100);
    s.set_tool(&ToolId::new(GRADIENT));
    s.set_tool_option("reverse", Value::Bool(true));
    drag(&s, (20.0, 10.0), (180.0, 10.0));
    enter(&s);
    assert!(red(&s, 5) > 0.98 && red(&s, 195) < 0.02, "reverse swaps the ends");
    // "Default" in GIMP's gradient list is a fixed-colour gradient from the data folder, not FG to BG.
    s.dispatch(Intent::SelectGradient("Default".into()));
    assert_eq!(s.model().gradient, "Default");
    s.dispatch(Intent::SelectGradient("No such gradient".into()));
    assert_eq!(s.model().gradient, "Default", "an unknown name changes nothing");
}

#[test]
fn bucket_fill_in_pattern_mode_and_fill_with_pattern_tile_the_active_pattern() {
    let s = blank(64, 64);
    s.dispatch(Intent::SelectPattern("Stripes".into()));
    assert_eq!(s.model().pattern, "Stripes");
    s.dispatch(Intent::FillWithPattern);
    settle(&s);
    assert_eq!(s.model().undo_label.as_deref(), Some("Fill with Pattern"));
    // "Stripes": 8 light columns then 8 dark ones, repeating from the image origin.
    let (light, dark) = (s.color_at((2, 3)).unwrap().r, s.color_at((10, 3)).unwrap().r);
    assert!(light > 0.95 && dark < 0.5, "{light} {dark}");
    assert!((s.color_at((18, 3)).unwrap().r - light).abs() < 0.01);

    s.set_tool(&ToolId::new(BUCKET_FILL));
    s.set_tool_option("fill-mode", Value::String("pattern".into()));
    s.dispatch(Intent::SelectPattern("Lines".into()));
    s.pointer_down(&at(5.0, 5.0, 0), Button::Primary);
    s.pointer_up(&at(5.0, 5.0, 30), Button::Primary);
    settle(&s);
    assert_eq!(s.model().undo_label.as_deref(), Some("Fill with Pattern"));
}

#[test]
fn the_font_list_arrives_in_the_background() {
    let s = app_core::Session::new(10, 10);
    let t = std::time::Instant::now();
    let fonts = loop {
        if let Some(f) = s.fonts() {
            break f;
        }
        assert!(t.elapsed().as_secs() < 20, "no font list came");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(fonts.windows(2).all(|w| w[0].to_lowercase() <= w[1].to_lowercase()), "sorted without case");
    assert!(s.model().fonts_serial >= 1);
}

/// 使用者調色盤的資料夾是整個行程共用的:這兩個測試不能同時跑。
static PALETTES: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn user_palettes_are_saved_as_gpl_and_built_in_ones_are_read_only() {
    let _guard = PALETTES.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("gimp-rust-palettes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    resources::set_user_palette_dir(dir.clone());
    assert!(resources::add_palette_color(resources::DEFAULT_PALETTE, [1, 2, 3]).is_err());
    let name = resources::new_palette().unwrap();
    resources::add_palette_color(&name, [1, 22, 255]).unwrap();
    let text = std::fs::read_to_string(dir.join(format!("{name}.gpl"))).unwrap();
    assert_eq!(text, "GIMP Palette\nName: Untitled\nColumns: 0\n#\n  1  22 255\tUntitled\n");
    resources::set_user_palette_dir(dir.clone());
    assert_eq!(resources::palette(&name).unwrap().colors[0].rgb, [1, 22, 255]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn user_palettes_can_be_edited_renamed_and_deleted() {
    // 使用者調色盤是整個程式共用的:用暫存資料夾,不碰使用者自己的。
    let _guard = PALETTES.lock().unwrap_or_else(|e| e.into_inner());
    resources::set_user_palette_dir(std::env::temp_dir().join(format!("gimp-rust-palettes-edit-{}", std::process::id())));
    let name = resources::new_palette().unwrap();
    resources::add_palette_color(&name, [1, 2, 3]).unwrap();
    resources::add_palette_color(&name, [4, 5, 6]).unwrap();
    resources::set_palette_color(&name, 1, [7, 8, 9]).unwrap();
    resources::remove_palette_color(&name, 0).unwrap();
    assert!(resources::remove_palette_color(&name, 5).is_err());
    assert!(resources::rename_palette(&name, "a/b").is_err());
    resources::rename_palette(&name, "Renamed by test").unwrap();
    assert_eq!(resources::palette("Renamed by test").unwrap().colors.iter().map(|c| c.rgb).collect::<Vec<_>>(), vec![[7, 8, 9]]);
    resources::delete_palette("Renamed by test").unwrap();
    assert!(resources::palette("Renamed by test").is_none());
    assert!(resources::delete_palette(resources::DEFAULT_PALETTE).is_err(), "built-in palettes are read-only");
}

#[test]
fn gradient_stops_are_added_moved_and_torn_off_on_the_line() {
    use app_core::tool::{Button, HandleKind, OverlayShape, RawPointer};
    let s = app_core::Session::new(200, 100);
    s.set_tool(&app_core::tool::ToolId::new(app_core::tool::builtin::gradient::GRADIENT));
    let at = |x: f32, y: f32| RawPointer::mouse(x, y, 0);
    let drag = |from: (f32, f32), to: (f32, f32)| {
        s.pointer_down(&at(from.0, from.1), Button::Primary);
        s.pointer_moved(&at(to.0, to.1));
        s.pointer_up(&at(to.0, to.1), Button::Primary);
    };
    let stops = || {
        let host = s.host();
        let handle = |shape: &OverlayShape| match shape {
            OverlayShape::Handle { at, kind } if *kind == HandleKind::Selected => Some(*at),
            _ => None,
        };
        host.overlay().shapes.iter().filter_map(|(_, shape)| handle(shape)).collect::<Vec<_>>()
    };
    drag((0.0, 50.0), (100.0, 50.0));
    assert!(stops().is_empty());
    // A press on the line adds a stop, dragging along the line moves it.
    drag((30.0, 50.0), (40.0, 51.0));
    assert_eq!(stops(), [(40.0, 50.0)]);
    // Torn off the line: gone.
    drag((40.0, 50.0), (40.0, 95.0));
    assert!(stops().is_empty());
}

/// 色標對話框:中點可改混合函數與位置;「Save gradient」把畫布上編輯的漸層存成新的 "Custom" 並選用。
#[test]
fn an_edited_gradient_is_saved_as_custom() {

    let s = app_core::Session::new(400, 300);
    s.set_tool(&ToolId::new(GRADIENT));
    s.pointer_down(&RawPointer::mouse(100.0, 100.0, 0), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(300.0, 100.0, 10_000));
    s.pointer_up(&RawPointer::mouse(300.0, 100.0, 20_000), Button::Primary);
    // 按線中央的中點。
    s.pointer_down(&RawPointer::mouse(200.0, 100.0, 1_000_000), Button::Primary);
    s.pointer_up(&RawPointer::mouse(200.0, 100.0, 1_010_000), Button::Primary);
    assert_eq!(s.tool_fields()[0].name, "middle-position");
    s.set_tool_field("middle-position", 25.0);
    s.tool_command("blend-step");
    s.tool_command("save-gradient");
    s.pump();
    assert_eq!(s.model().gradient, "Custom");
    let g = app_core::resources::gradient("Custom").unwrap();
    assert_eq!(g.segments[0].middle, 0.25);
    assert_eq!(g.segments[0].kind, gimp_engine::SegmentType::Step);
    assert_eq!(gimp_engine::Gradient::parse_ggr(&g.to_ggr(), "x").unwrap().segments, g.segments);
}

#[test]
fn imported_resources_can_be_copied_renamed_and_deleted() {
    // 使用者資料夾是行程內全域的:改它的測試輪流跑。
    let _lock = PALETTES.lock().unwrap_or_else(|e| e.into_inner());
    use app_core::resources as r;
    let dir = std::env::temp_dir().join(format!("gimp-rust-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut pat = Vec::new();
    for n in [24 + 4u32, 1, 1, 1, 3, u32::from_be_bytes(*b"GPAT")] {
        pat.extend(n.to_be_bytes());
    }
    pat.extend(b"Red\0");
    pat.extend([255, 0, 0]);
    let file = dir.join("red.pat");
    std::fs::write(&file, &pat).unwrap();
    r::set_user_pattern_dir(dir.join("patterns"));
    assert_eq!(r::import(&file), Ok(r::Imported::Pattern("Red".into())));
    assert_eq!(r::import(&file), Ok(r::Imported::Pattern("Red #1".into())));
    assert_eq!(std::fs::read_dir(dir.join("patterns")).unwrap().count(), 2);
    r::delete_pattern("Red").unwrap();
    r::set_user_pattern_dir(dir.join("patterns"));
    assert_eq!(r::patterns()[0].name, "Red");
    assert!(r::delete_pattern("Checks").is_err(), "built in");

    r::set_user_gradient_dir(dir.join("gradients"));
    let copy = r::duplicate_gradient(r::DEFAULT_GRADIENT).unwrap();
    r::rename_gradient(&copy, "Mine").unwrap();
    r::set_user_gradient_dir(dir.join("gradients"));
    assert_eq!(r::gradients()[0].name, "Mine");
    assert!(r::rename_gradient("Mine", "a/b").is_err());
    r::delete_gradient("Mine").unwrap();
    assert!(r::gradient("Mine").is_none());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_pattern_copy_is_renamed_and_palette_entries_keep_names_and_columns() {
    // 使用者資料夾是行程內全域的:改它的測試輪流跑。
    let _lock = PALETTES.lock().unwrap_or_else(|e| e.into_inner());
    let base = std::env::temp_dir().join(format!("gimp-rust-resource-edit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    resources::set_user_pattern_dir(base.join("patterns"));
    resources::set_user_palette_dir(base.join("palettes"));

    assert!(resources::rename_pattern(resources::DEFAULT_PATTERN, "Mine").is_err(), "a built-in pattern is read-only");
    let copy = resources::duplicate_pattern(resources::DEFAULT_PATTERN).unwrap();
    resources::rename_pattern(&copy, "Mine").unwrap();
    let pixels = resources::pattern(resources::DEFAULT_PATTERN).unwrap().rgba.clone();
    // 重新讀資料夾:名稱來自檔頭。
    resources::set_user_pattern_dir(base.join("patterns"));
    assert_eq!(resources::pattern("Mine").unwrap().rgba, pixels);

    let palette = resources::new_palette().unwrap();
    resources::add_palette_color(&palette, [1, 2, 3]).unwrap();
    resources::set_palette_color_name(&palette, 0, "Ink").unwrap();
    resources::set_palette_columns(&palette, 99).unwrap();
    resources::set_user_palette_dir(base.join("palettes"));
    let p = resources::palette(&palette).unwrap();
    assert_eq!((p.colors[0].name.as_str(), p.columns), ("Ink", 64));
    let _ = std::fs::remove_dir_all(&base);
}
