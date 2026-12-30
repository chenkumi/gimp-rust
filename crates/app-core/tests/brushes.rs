//! Brush files through `Session`: load, pick (GIMP links the brush's own values into the options), paint.

use app_core::tool::{Button, RawPointer};
use app_core::tool::ToolId;
use app_core::{Intent, Session};
use gimp_engine::Engine;

/// A `.gbr` (version 2, grey) of `w × h` with every pixel `v`.
fn gbr(name: &str, w: u32, h: u32, spacing: u32, v: u8) -> Vec<u8> {
    let mut b = Vec::new();
    for x in [28 + name.len() as u32 + 1, 2, w, h, 1, u32::from_be_bytes(*b"GIMP"), spacing] {
        b.extend_from_slice(&x.to_be_bytes());
    }
    b.extend_from_slice(name.as_bytes());
    b.push(0);
    b.extend(std::iter::repeat_n(v, (w * h) as usize));
    b
}

fn flat(s: &Session) -> Vec<u8> {
    let doc = s.engine().documents()[0];
    s.engine().flatten(doc).unwrap().data
}

fn click(s: &Session, x: f32, y: f32) {
    let at = |t| RawPointer::mouse(x, y, t);
    s.pointer_down(&at(0), Button::Primary);
    s.pointer_up(&at(30_000), Button::Primary);
    s.host().executor().flush();
    for _ in 0..50 {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn picking_a_brush_links_its_values_and_paints_its_shape() {
    let s = Session::new(200, 200);
    assert_eq!(s.register_brush(&gbr("Square", 5, 5, 40, 255)).unwrap(), "Square");
    assert_eq!(s.model().brush_names, vec!["round".to_string(), "Square".to_string()]);
    s.set_tool(&ToolId::new("gimp:paintbrush"));
    assert_eq!(s.model().brush_name, "round");

    // GIMP's links: size = the brush's longer side, spacing = the file's (40 %), full hardness, no shape change.
    s.dispatch(Intent::PickBrush("Square".into()));
    let m = s.model();
    assert_eq!((m.brush_name.as_str(), m.brush_size, m.brush_spacing, m.brush_hardness), ("Square", 5.0, 0.4, 1.0));
    assert_eq!((m.brush_aspect, m.brush_angle), (0.0, 0.0));

    let before = flat(&s);
    click(&s, 100.5, 100.5);
    let after = flat(&s);
    let changed: Vec<usize> = (0..before.len() / 4).filter(|&i| before[i * 4..i * 4 + 4] != after[i * 4..i * 4 + 4]).collect();
    let (xs, ys): (Vec<usize>, Vec<usize>) = changed.iter().map(|i| (i % 200, i / 200)).unzip();
    assert_eq!(changed.len(), 25, "a 5 x 5 square");
    assert_eq!((xs.iter().min(), xs.iter().max(), ys.iter().min(), ys.iter().max()), (Some(&98), Some(&102), Some(&98), Some(&102)));

    // Back to the generated brush: 51 px, 50 % hardness, 10 % spacing.
    s.dispatch(Intent::PickBrush("round".into()));
    let m = s.model();
    assert_eq!((m.brush_name.as_str(), m.brush_size, m.brush_spacing, m.brush_hardness), ("round", 51.0, 0.1, 0.5));
}

#[test]
fn brush_files_load_from_a_directory_and_bad_ones_are_skipped() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-brushes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.gbr"), gbr("Alpha", 3, 3, 20, 255)).unwrap();
    std::fs::write(dir.join("b.GBR"), gbr("Beta", 4, 2, 20, 128)).unwrap();
    std::fs::write(dir.join("broken.gbr"), b"nope").unwrap();
    std::fs::write(dir.join("notes.txt"), b"ignored").unwrap();
    let s = Session::new(50, 50);
    assert_eq!(s.load_brush_dir(&dir), 2);
    assert_eq!(s.model().brush_names, vec!["round".to_string(), "Alpha".to_string(), "Beta".to_string()]);
    assert_eq!(s.load_brush_dir(&dir.join("missing")), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The sample brushes shipped in `brushes/` (made for this project) load.
#[test]
fn the_shipped_sample_brushes_load() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brushes");
    let s = Session::new(50, 50);
    assert_eq!(s.load_brush_dir(&dir), 2);
    assert_eq!(s.model().brush_names, vec!["round".to_string(), "Bar".to_string(), "Star".to_string()]);
    let infos = s.engine().brushes();
    assert_eq!((infos[1].width, infos[1].height, infos[1].spacing), (40, 10, 25));
    assert_eq!((infos[2].width, infos[2].height, infos[2].spacing), (41, 41, 50));
}

/// `.vbr` and `.gih` files in the brush folder load too.
#[test]
fn vbr_and_gih_files_load_from_a_directory() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-brushes-vg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.vbr"), "GIMP-VBR\n1.0\nSoft\n20\n6.0\n0.5\n1.0\n0.0\n").unwrap();
    let mut gih = b"Pipe\n2\n".to_vec();
    for name in ["p1", "p2"] {
        for x in [28 + name.len() as u32 + 1, 2, 2, 2, 1, u32::from_be_bytes(*b"GIMP"), 30] {
            gih.extend_from_slice(&x.to_be_bytes());
        }
        gih.extend_from_slice(name.as_bytes());
        gih.push(0);
        gih.extend_from_slice(&[255; 4]);
    }
    std::fs::write(dir.join("b.gih"), gih).unwrap();
    let s = Session::new(50, 50);
    assert_eq!(s.load_brush_dir(&dir), 2);
    let names = s.model().brush_names.clone();
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(names, vec!["round".to_string(), "Soft".to_string(), "Pipe".to_string()]);
}

/// The session's mirror symmetry reaches the strokes of the paint tools: an axis without a position goes to the
/// middle of the canvas, and a stroke on one side is copied to the other.
#[test]
fn the_session_mirror_copies_a_tool_stroke() {
    use gimp_engine::command::Mirror;
    let s = Session::new(100, 60);
    s.dispatch(Intent::SetMirror(Mirror { vertical: true, ..Default::default() }));
    let m = s.model().mirror;
    assert_eq!((m.x, m.y), (50.0, 0.0), "the vertical axis is in the middle, the horizontal one untouched");
    s.set_tool(&ToolId::new("gimp:paintbrush"));
    s.dispatch(Intent::PickBrush("round".into()));
    let before = flat(&s);
    click(&s, 20.5, 30.5);
    let after = flat(&s);
    let changed = |x: usize, y: usize| before[(y * 100 + x) * 4..(y * 100 + x) * 4 + 4] != after[(y * 100 + x) * 4..(y * 100 + x) * 4 + 4];
    assert!(changed(20, 30) && changed(79, 30), "the stroke and its copy across x = 50");
    assert!(!changed(50, 30) && !changed(20, 5));
}

/// 筆刷編輯器:新增的產生式筆刷被選用,改值後以同名取代;自訂動態把勾選的輸入交給引擎。
#[test]
fn the_brush_editor_creates_and_changes_a_generated_brush() {
    let s = app_core::Session::new(100, 100);
    s.new_brush();
    let m = s.model();
    assert_eq!(m.brush_name, "Custom brush 1");
    let mut spec = m.brush_specs.iter().find(|b| b.name == m.brush_name).unwrap().clone();
    assert_eq!(app_core::brush_spec::BrushSpec::parse(&spec.to_vbr()), Some(spec.clone()));
    spec.radius = 12.0;
    s.save_brush(spec);
    let m = s.model();
    assert_eq!(m.brush_names.iter().filter(|n| *n == "Custom brush 1").count(), 1);
    assert_eq!(m.brush_specs.iter().find(|b| b.name == "Custom brush 1").unwrap().radius, 12.0);
}

#[test]
fn a_user_brush_can_be_duplicated_and_deleted_with_its_file() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-brush-files-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let s = Session::new(32, 32);
    s.load_brush_dir(&dir);
    s.new_brush();
    let first = s.model().brush_name;
    let (w, h, mask) = s.brush_mask(&first).unwrap();
    assert!(mask.len() == w * h && mask.iter().any(|&v| v > 200) && mask[0] == 0);
    s.dispatch(Intent::DuplicateBrush);
    assert_eq!(s.model().brush_name, format!("{first} copy"));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    s.dispatch(Intent::DeleteBrush);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    assert!(!s.model().brush_names.contains(&format!("{first} copy")));
    s.dispatch(Intent::PickBrush("round".into()));
    s.dispatch(Intent::DeleteBrush);
    assert!(s.model().brush_names.contains(&"round".to_owned()), "built in");
    std::fs::remove_dir_all(dir).ok();
}

/// 資源面板的 Copy location / Show in File Manager 要知道筆刷的檔案;內建筆刷沒有。
#[test]
fn a_loaded_brush_knows_its_file() {
    use app_core::resources::{resource_file, ResourceKind};
    let dir = std::env::temp_dir().join(format!("gimp-rust-brush-location-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("here.gbr"), gbr("Located", 3, 3, 20, 255)).unwrap();
    let s = Session::new(16, 16);
    assert_eq!(s.load_brush_dir(&dir), 1);
    assert_eq!(resource_file(ResourceKind::Brush, "Located"), Some(dir.join("here.gbr")));
    assert_eq!(resource_file(ResourceKind::Brush, "round"), None);
    std::fs::remove_dir_all(&dir).ok();
}
