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

struct User {
    dir: Option<PathBuf>,
    brushes: Vec<(PathBuf, Arc<Brush>)>,
}

static USER: RwLock<User> = RwLock::new(User { dir: None, brushes: Vec::new() });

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
    let brushes = paths
        .into_iter()
        .filter_map(|path| {
            let brush = parse(path.file_stem()?.to_str()?, &std::fs::read_to_string(&path).ok()?)?;
            Some((path, Arc::new(brush)))
        })
        .collect();
    *USER.write().unwrap() = User { dir: Some(dir), brushes };
}

/// 重讀使用者資料夾(GIMP 的 Refresh)。
pub fn refresh() {
    let dir = USER.read().unwrap().dir.clone();
    if let Some(dir) = dir {
        set_user_dir(dir);
    }
}

/// 是不是使用者的筆刷(只有這些能刪除)。
pub fn deletable(name: &str) -> bool {
    USER.read().unwrap().brushes.iter().any(|b| b.1.name == name)
}

/// 刪除使用者的筆刷與它的檔案。GIMP 的 MyPaint 筆刷資料沒有 `new` 與存檔,所以沒有新增與複製。
pub fn delete(name: &str) -> Result<(), String> {
    let mut user = USER.write().unwrap();
    let i = user.brushes.iter().position(|b| b.1.name == name).ok_or("This brush is read-only")?;
    std::fs::remove_file(&user.brushes[i].0).map_err(|e| format!("Cannot delete the brush: {e}"))?;
    user.brushes.remove(i);
    Ok(())
}

/// 內建的(在前)與使用者的筆刷。
pub fn all() -> Vec<Arc<Brush>> {
    static BUILT: std::sync::OnceLock<Vec<Arc<Brush>>> = std::sync::OnceLock::new();
    let built = BUILT.get_or_init(|| BUILTIN.iter().map(|(n, t)| Arc::new(parse(n, t).expect("built-in brush"))).collect());
    built.iter().cloned().chain(USER.read().unwrap().brushes.iter().map(|b| b.1.clone())).collect()
}

pub fn get(name: &str) -> Option<Arc<Brush>> {
    all().into_iter().find(|b| b.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_finds_new_files_and_delete_removes_only_user_brushes() {
        let dir = std::env::temp_dir().join(format!("gimp-rust-myb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        set_user_dir(dir.clone());
        std::fs::write(dir.join("zz mine.myb"), r#"{"version":3,"settings":{"hardness":{"base_value":1.0,"inputs":{}}}}"#).unwrap();
        assert!(get("zz mine").is_none());
        refresh();
        assert!(deletable("zz mine") && !deletable("Basic"));
        assert!(delete("Basic").is_err());
        delete("zz mine").unwrap();
        assert!(get("zz mine").is_none() && !dir.join("zz mine.myb").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
