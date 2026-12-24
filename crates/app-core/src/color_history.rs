//! 顏色歷史(GIMP 的 Color History,`gimppalettemru.c`):畫過、填過、打過字的顏色,新的在前,最多 256 色;相同的顏色
//! 移到最前面。全程式共用;前端用 [`set_file`] 指定存放位置(GIMP 的 `colorrc`),沒指定時只留在記憶體。

use std::path::PathBuf;
use std::sync::Mutex;

use gimp_engine::{Command, Rgba};

/// `MAX_N_COLORS`。
const MAX: usize = 256;

struct History {
    store: Option<PathBuf>,
    colors: Vec<[u8; 3]>,
}

static HISTORY: Mutex<History> = Mutex::new(History { store: None, colors: Vec::new() });

/// 讀入清單(每行一個 `rrggbb`)並記住存放位置。
pub fn set_file(store: PathBuf) {
    let mut h = HISTORY.lock().unwrap();
    let parse = |line: &str| u32::from_str_radix(line.trim(), 16).ok().map(|v| [(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    h.colors = std::fs::read_to_string(&store).map(|t| t.lines().filter_map(parse).take(MAX).collect()).unwrap_or_default();
    h.store = Some(store);
}

pub fn colors() -> Vec<[u8; 3]> {
    HISTORY.lock().unwrap().colors.clone()
}

pub fn add(color: Rgba) {
    let c = [color.r, color.g, color.b].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let mut h = HISTORY.lock().unwrap();
    if h.colors.first() == Some(&c) {
        return;
    }
    h.colors.retain(|o| *o != c);
    h.colors.insert(0, c);
    h.colors.truncate(MAX);
    let Some(store) = &h.store else { return };
    let text: String = h.colors.iter().map(|[r, g, b]| format!("{r:02x}{g:02x}{b:02x}\n")).collect();
    if let Some(dir) = store.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // 寫不進去只是下次看不到清單。
    let _ = std::fs::write(store, text);
}

/// GIMP 在這些動作記下顏色(繪圖核心、填色、文字工具);`label` 為清除時不記。
pub(crate) fn note(label: &str, command: &Command) {
    let color = match command {
        Command::StrokeBegin { brush, .. } | Command::AirbrushBegin { brush, .. } | Command::InkBegin { brush, .. } | Command::MyPaintBegin { brush, .. } | Command::StrokeWithBrush { brush, .. } => {
            (!brush.erase).then_some(brush.color)
        }
        Command::Fill { color, .. } if label != "Clear" => Some(*color),
        Command::BucketFill { color, .. } | Command::FillPath { color, .. } | Command::StrokePath { color, .. } | Command::StrokeSelection { color, .. } => Some(*color),
        Command::AddTextLayer { text, .. } | Command::SetText { text, .. } => Some(text.color),
        _ => None,
    };
    if let Some(color) = color {
        add(color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_used_colour_moves_to_the_front() {
        let rgb = |r: f32, g: f32| Rgba { r, g, b: 0.0, a: 1.0 };
        for c in [rgb(1.0, 0.0), rgb(0.0, 1.0), rgb(1.0, 0.0)] {
            add(c);
        }
        assert_eq!(colors()[..2], [[255, 0, 0], [0, 255, 0]]);
    }
}
