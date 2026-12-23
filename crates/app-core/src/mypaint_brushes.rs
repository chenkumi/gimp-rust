//! MyPaint 筆刷(`.myb`,JSON 第 3 版):內建幾支,加上使用者資料夾裡的。
//!
//! 內建筆刷是本專案自訂的參數,不是 mypaint-brushes 套件的內容;把那些 `.myb` 放進使用者資料夾就能用。

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use gimp_engine::command::{MyPaintBrush, MyPaintSetting};

pub struct Brush {
    pub name: String,
    pub data: MyPaintBrush,
}

impl Brush {
    /// 某個設定的基準值;筆刷沒寫就是 `default`。
    pub fn base(&self, name: &str, default: f32) -> f32 {
        self.data.settings.iter().find(|s| s.name == name).map_or(default, |s| s.base)
    }
}

/// `.myb` 的內容;不是第 3 版或沒有任何設定時是 `None`。
pub fn parse(name: &str, text: &str) -> Option<Brush> {
    let root: serde_json::Value = serde_json::from_str(text).ok()?;
    if root.get("version")?.as_i64()? != 3 {
        return None;
    }
    let settings: Vec<MyPaintSetting> = root
        .get("settings")?
        .as_object()?
        .iter()
        .filter_map(|(name, s)| {
            let base = s.get("base_value")?.as_f64()? as f32;
            let inputs = s
                .get("inputs")?
                .as_object()?
                .iter()
                .filter_map(|(input, points)| {
                    let points = points.as_array()?.iter().map(|p| Some((p.get(0)?.as_f64()? as f32, p.get(1)?.as_f64()? as f32))).collect::<Option<Vec<_>>>()?;
                    Some((input.clone(), points))
                })
                .collect();
            Some(MyPaintSetting { name: name.clone(), base, inputs })
        })
        .collect();
    (!settings.is_empty()).then(|| Brush { name: name.to_owned(), data: MyPaintBrush { settings, no_erasing: false } })
}

const BUILTIN: [(&str, &str); 6] = [
    ("Basic", r#"{"version":3,"settings":{"radius_logarithmic":{"base_value":2.0,"inputs":{}},"hardness":{"base_value":0.8,"inputs":{}},"dabs_per_actual_radius":{"base_value":3.0,"inputs":{}}}}"#),
    ("Pencil", r#"{"version":3,"settings":{"radius_logarithmic":{"base_value":0.6,"inputs":{}},"hardness":{"base_value":0.4,"inputs":{}},"opaque":{"base_value":0.8,"inputs":{}},"dabs_per_actual_radius":{"base_value":4.0,"inputs":{}},"radius_by_random":{"base_value":0.1,"inputs":{}},"offset_by_random":{"base_value":0.3,"inputs":{}}}}"#),
    ("Ink Pen", r#"{"version":3,"settings":{"radius_logarithmic":{"base_value":1.2,"inputs":{"pressure":[[0.0,-0.6],[1.0,0.4]]}},"hardness":{"base_value":0.95,"inputs":{}},"dabs_per_actual_radius":{"base_value":6.0,"inputs":{}},"opaque_multiply":{"base_value":1.0,"inputs":{"pressure":[[0.0,0.0],[1.0,0.0]]}},"slow_tracking":{"base_value":0.6,"inputs":{}}}}"#),
    ("Airbrush", r#"{"version":3,"settings":{"radius_logarithmic":{"base_value":3.2,"inputs":{}},"hardness":{"base_value":0.0,"inputs":{}},"opaque":{"base_value":0.12,"inputs":{}},"dabs_per_actual_radius":{"base_value":5.0,"inputs":{}},"dabs_per_second":{"base_value":20.0,"inputs":{}}}}"#),
    ("Charcoal", r#"{"version":3,"settings":{"radius_logarithmic":{"base_value":2.2,"inputs":{}},"hardness":{"base_value":0.2,"inputs":{}},"opaque":{"base_value":0.5,"inputs":{}},"dabs_per_actual_radius":{"base_value":5.0,"inputs":{}},"radius_by_random":{"base_value":0.4,"inputs":{}},"offset_by_random":{"base_value":0.8,"inputs":{}},"elliptical_dab_ratio":{"base_value":2.5,"inputs":{}},"elliptical_dab_angle":{"base_value":90.0,"inputs":{"random":[[0.0,-90.0],[1.0,90.0]]}}}}"#),
    ("Wet Paint", r#"{"version":3,"settings":{"radius_logarithmic":{"base_value":2.6,"inputs":{}},"hardness":{"base_value":0.6,"inputs":{}},"dabs_per_actual_radius":{"base_value":5.0,"inputs":{}},"smudge":{"base_value":0.8,"inputs":{}},"smudge_length":{"base_value":0.6,"inputs":{}}}}"#),
];

static USER: RwLock<Vec<Arc<Brush>>> = RwLock::new(Vec::new());

/// `.myb` 檔,含子資料夾(mypaint-brushes 依作者分組)。
fn scan(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() && depth > 0 {
            scan(&path, depth - 1, out);
        } else if path.extension().is_some_and(|e| e == "myb") {
            out.push(path);
        }
    }
}

/// 讀入使用者資料夾的筆刷;要在建立工具之前呼叫(工具的筆刷清單那時決定)。
pub fn set_user_dir(dir: PathBuf) {
    let mut paths = Vec::new();
    scan(&dir, 2, &mut paths);
    paths.sort();
    *USER.write().unwrap() = paths
        .iter()
        .filter_map(|path| parse(path.file_stem()?.to_str()?, &std::fs::read_to_string(path).ok()?).map(Arc::new))
        .collect();
}

/// 內建的(在前)與使用者的筆刷。
pub fn all() -> Vec<Arc<Brush>> {
    static BUILT: std::sync::OnceLock<Vec<Arc<Brush>>> = std::sync::OnceLock::new();
    let built = BUILT.get_or_init(|| BUILTIN.iter().map(|(n, t)| Arc::new(parse(n, t).expect("built-in brush"))).collect());
    built.iter().cloned().chain(USER.read().unwrap().iter().cloned()).collect()
}

pub fn get(name: &str) -> Option<Arc<Brush>> {
    all().into_iter().find(|b| b.name == name)
}
