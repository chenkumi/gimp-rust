//! 工具預設(Tool Presets 面板,GIMP 的 `GimpToolPreset`):記下工具、它的選項與所用的筆刷、圖樣、漸層,之後一次套回。
//! 前景 / 背景色不記(GIMP 的 `use-fg-bg` 預設關)。存成自己的文字檔,不讀寫 GIMP 的 `.gtp`。

use std::path::PathBuf;
use std::sync::Mutex;

use gimp_engine::{Rgba, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct ToolPreset {
    pub name: String,
    pub tool: String,
    pub brush: String,
    pub pattern: String,
    pub gradient: String,
    pub options: Vec<(String, Value)>,
}

struct Presets {
    store: Option<PathBuf>,
    list: Vec<ToolPreset>,
}

static PRESETS: Mutex<Presets> = Mutex::new(Presets { store: None, list: Vec::new() });

pub fn set_presets_file(store: PathBuf) {
    let mut p = PRESETS.lock().unwrap();
    p.list = std::fs::read_to_string(&store).map(|s| s.lines().filter_map(parse).collect()).unwrap_or_default();
    p.store = Some(store);
}

/// GIMP 的 `data/tool-presets`(GPL-3.0-or-later)轉成本專案的行格式:唯讀的內建預設。未對齊:本專案沒有的
/// 筆刷套用時保留目前筆刷,前景色與百分比的淡出長度不記。
const BUILTIN: &str = include_str!("../data/tool-presets.txt");

/// 使用者的預設,接著是內建的。
pub fn list() -> Vec<ToolPreset> {
    let mut list = PRESETS.lock().unwrap().list.clone();
    let builtin: Vec<ToolPreset> = BUILTIN.lines().filter_map(parse).filter(|b| !list.iter().any(|p| p.name == b.name)).collect();
    list.extend(builtin);
    list
}

/// 重名時加上 ` #1`、` #2`…;回傳實際用的名稱。
pub fn add(mut preset: ToolPreset) -> String {
    let mut p = PRESETS.lock().unwrap();
    let base = clean(&preset.name);
    preset.name = base.clone();
    let mut n = 0;
    while p.list.iter().any(|o| o.name == preset.name) {
        n += 1;
        preset.name = format!("{base} #{n}");
    }
    let name = preset.name.clone();
    p.list.push(preset);
    write(&p);
    name
}

/// 改名;重名時同 `add` 加號碼。回傳實際用的名稱。
pub fn rename(name: &str, new: &str) -> Option<String> {
    let mut p = PRESETS.lock().unwrap();
    let at = p.list.iter().position(|o| o.name == name)?;
    let base = clean(new.trim());
    if base.is_empty() {
        return None;
    }
    let mut unique = base.clone();
    let mut n = 0;
    while p.list.iter().enumerate().any(|(i, o)| i != at && o.name == unique) {
        n += 1;
        unique = format!("{base} #{n}");
    }
    p.list[at].name = unique.clone();
    write(&p);
    Some(unique)
}

/// 複製(名稱加 " copy")。
pub fn duplicate(name: &str) -> Option<String> {
    let mut copy = list().into_iter().find(|o| o.name == name)?;
    copy.name = format!("{name} copy");
    Some(add(copy))
}

/// 用 `preset` 的內容蓋掉同名的預設(Overwrite)。
pub fn overwrite(name: &str, preset: ToolPreset) {
    let mut p = PRESETS.lock().unwrap();
    if let Some(at) = p.list.iter().position(|o| o.name == name) {
        p.list[at] = ToolPreset { name: name.to_owned(), ..preset };
        write(&p);
    }
}

/// 重新讀檔。
pub fn reload() {
    let store = PRESETS.lock().unwrap().store.clone();
    if let Some(store) = store {
        set_presets_file(store);
    }
}

pub fn remove(name: &str) {
    let mut p = PRESETS.lock().unwrap();
    p.list.retain(|o| o.name != name);
    write(&p);
}

/// 欄位以定位字元分隔、一行一筆,所以值裡不能有這些字元。
fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

fn line(p: &ToolPreset) -> String {
    let mut s = [&p.name, &p.tool, &p.brush, &p.pattern, &p.gradient].map(|f| clean(f)).join("\t");
    for (name, value) in &p.options {
        let value = match value {
            Value::Bool(v) => format!("b{v}"),
            Value::Float(v) => format!("f{v}"),
            Value::String(v) => format!("s{}", clean(v)),
            Value::Color(c) => format!("c{},{},{},{}", c.r, c.g, c.b, c.a),
            _ => continue,
        };
        s += &format!("\t{name}={value}");
    }
    s + "\n"
}

fn parse(line: &str) -> Option<ToolPreset> {
    let mut f = line.split('\t');
    let mut field = || f.next().map(str::to_owned);
    let (name, tool, brush, pattern, gradient) = (field()?, field()?, field()?, field()?, field()?);
    let options = f
        .filter_map(|o| {
            let (name, value) = o.split_once('=')?;
            let rest = value.get(1..)?;
            let value = match value.get(..1)? {
                "b" => Value::Bool(rest.parse().ok()?),
                "f" => Value::Float(rest.parse().ok()?),
                "s" => Value::String(rest.to_owned()),
                "c" => {
                    let v: Vec<f32> = rest.split(',').filter_map(|x| x.parse().ok()).collect();
                    let [r, g, b, a] = v[..] else { return None };
                    Value::Color(Rgba { r, g, b, a })
                }
                _ => return None,
            };
            Some((name.to_owned(), value))
        })
        .collect();
    Some(ToolPreset { name, tool, brush, pattern, gradient, options })
}

fn write(p: &Presets) {
    let Some(store) = &p.store else { return };
    if let Some(dir) = store.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(store, p.list.iter().map(line).collect::<String>());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_survives_its_line() {
        let preset = ToolPreset {
            name: "Ink".into(),
            tool: "paintbrush".into(),
            brush: "round".into(),
            pattern: "Pine".into(),
            gradient: "FG to BG".into(),
            options: vec![("size".into(), Value::Float(12.5)), ("mode".into(), Value::String("a=b".into())), ("jitter".into(), Value::Bool(true))],
        };
        assert_eq!(parse(line(&preset).trim_end_matches('\n')), Some(preset));
    }
}
