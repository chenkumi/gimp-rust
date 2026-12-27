//! 使用者的繪畫動態(Dynamics 面板的 New / Duplicate / Delete / Refresh),讀寫 GIMP 的 `.gdyn`
//! (`app/core/gimpdynamics.c`、`gimpdynamicsoutput.c`、`gimpcurve.c` 的設定序列化)。內容就是工具選項 "Custom" 的
//! 各輸出 × 輸入開關與曲線。未對齊:滾輪(wheel)與旋轉(rotation)輸入這裡沒有,讀到略過、寫出時不使用。

use std::path::PathBuf;
use std::sync::Mutex;

use gimp_engine::Value;

use crate::curve_editor::CurveEditor;

/// `(選項裡的輸出名, .gdyn 的輸出名)`。
const OUTPUTS: [(&str, &str); 11] = [("size", "size"), ("opacity", "opacity"), ("angle", "angle"), ("hardness", "hardness"), ("aspect", "aspect-ratio"), ("spacing", "spacing"), ("flow", "flow"), ("rate", "rate"), ("color", "color"), ("force", "force"), ("jitter", "jitter")];
const INPUTS: [&str; 6] = ["pressure", "velocity", "direction", "tilt", "fade", "random"];

#[derive(Clone, Debug, PartialEq)]
pub struct Dynamics {
    pub name: String,
    /// `dynamics-<輸出>-<輸入>`(布林)與 `…-curve`(`CurveEditor::to_text`)。
    pub options: Vec<(String, Value)>,
}

impl Dynamics {
    /// 所有開關與曲線的選項名稱。
    pub fn option_names() -> impl Iterator<Item = String> {
        OUTPUTS.iter().flat_map(|(o, _)| INPUTS.iter().flat_map(move |i| [format!("dynamics-{o}-{i}"), format!("dynamics-{o}-{i}-curve")]))
    }

    pub fn to_gdyn(&self) -> String {
        let get = |name: &str| self.options.iter().find(|o| o.0 == name).map(|o| &o.1);
        let mut out = format!("# GIMP dynamics file\n\n(name \"{}\")\n", self.name.replace('\\', "\\\\").replace('"', "\\\""));
        for (output, file) in OUTPUTS {
            out += &format!("({file}-output");
            for input in INPUTS {
                let on = matches!(get(&format!("dynamics-{output}-{input}")), Some(Value::Bool(true)));
                out += &format!("\n    (use-{input} {})", if on { "yes" } else { "no" });
            }
            for input in INPUTS {
                let Some(Value::String(text)) = get(&format!("dynamics-{output}-{input}-curve")) else { continue };
                let curve = CurveEditor::from_text(text);
                // 直線是預設,GIMP 讀回時省略的曲線就是直線。
                if curve.to_text() == CurveEditor::from_text("0,0 100,100").to_text() {
                    continue;
                }
                let points: Vec<(f64, f64, bool)> = curve
                    .to_text()
                    .split(' ')
                    .filter_map(|w| {
                        let mut p = w.split(',');
                        Some((p.next()?.parse::<f64>().ok()? / 100.0, p.next()?.parse::<f64>().ok()? / 100.0, p.next() == Some("c")))
                    })
                    .collect();
                let samples = curve.samples();
                let last = (samples.len() - 1) as f64 / 255.0;
                let samples: Vec<String> = (0..256)
                    .map(|i| {
                        let t = i as f64 * last;
                        let (low, f) = (t.floor() as usize, t.fract());
                        let high = (low + 1).min(samples.len() - 1);
                        format!("{:.6}", samples[low] * (1.0 - f) + samples[high] * f)
                    })
                    .collect();
                out += &format!("\n    ({input}-curve\n        (curve-type smooth)\n        (n-points {})\n        (points {}", points.len(), points.len() * 2);
                for (x, y, _) in &points {
                    out += &format!(" {x:.6} {y:.6}");
                }
                out += &format!(")\n        (point-types {}", points.len());
                for (.., corner) in &points {
                    out += if *corner { " corner" } else { " smooth" };
                }
                out += &format!(")\n        (n-samples 256)\n        (samples 256 {}))", samples.join(" "));
            }
            out += ")\n";
        }
        out + "\n# end of GIMP dynamics file\n"
    }

    /// 讀 `.gdyn`;`fallback` 是沒有 `name` 時的名稱。
    pub fn parse(text: &str, fallback: &str) -> Result<Self, String> {
        let top = Node::read(text)?;
        let name = top.iter().find(|n| n.head() == Some("name")).and_then(|n| n.word(1)).map_or_else(|| fallback.to_owned(), str::to_owned);
        let mut options = Vec::new();
        let mut outputs = 0;
        for (output, file) in OUTPUTS {
            let node = top.iter().find(|n| n.head().and_then(|h| h.strip_suffix("-output")) == Some(file));
            outputs += usize::from(node.is_some());
            for input in INPUTS {
                let on = node.and_then(|n| n.child(&format!("use-{input}"))).and_then(|n| n.word(1)) == Some("yes");
                options.push((format!("dynamics-{output}-{input}"), Value::Bool(on)));
                let curve = node.and_then(|n| n.child(&format!("{input}-curve"))).and_then(curve_text).unwrap_or_else(|| "0,0 100,100".into());
                options.push((format!("dynamics-{output}-{input}-curve"), Value::String(curve)));
            }
        }
        if outputs == 0 {
            return Err("This is not a dynamics file".into());
        }
        Ok(Self { name, options })
    }
}

/// `(points 2n x y …)` 與 `(point-types n …)` 換成曲線編輯器的文字;沒用到的點是負值。
fn curve_text(curve: &Node) -> Option<String> {
    let points = curve.child("points")?.words(2);
    let types = curve.child("point-types").map(|n| n.words(2)).unwrap_or_default();
    let text: Vec<String> = points
        .chunks_exact(2)
        .enumerate()
        .filter_map(|(i, p)| {
            let (x, y) = (p[0].parse::<f64>().ok()?, p[1].parse::<f64>().ok()?);
            (x >= 0.0 && y >= 0.0).then(|| format!("{},{}{}", (x * 1000.0).round() / 10.0, (y * 1000.0).round() / 10.0, if types.get(i) == Some(&"corner") { ",c" } else { "" }))
        })
        .collect();
    (text.len() >= 2).then(|| text.join(" "))
}

/// GimpConfig 的 S 運算式。
enum Node {
    Word(String),
    List(Vec<Node>),
}

impl Node {
    fn read(text: &str) -> Result<Vec<Node>, String> {
        let mut stack: Vec<Vec<Node>> = vec![Vec::new()];
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '#' => while chars.next().is_some_and(|c| c != '\n') {},
                '(' => stack.push(Vec::new()),
                ')' => {
                    let list = stack.pop().filter(|_| !stack.is_empty()).ok_or("Unbalanced parentheses")?;
                    stack.last_mut().expect("just checked").push(Node::List(list));
                }
                '"' => {
                    let mut word = String::new();
                    while let Some(c) = chars.next().filter(|&c| c != '"') {
                        word.push(if c == '\\' { chars.next().unwrap_or(c) } else { c });
                    }
                    stack.last_mut().expect("never empty").push(Node::Word(word));
                }
                c if c.is_whitespace() => {}
                c => {
                    let mut word = String::from(c);
                    while let Some(&c) = chars.peek().filter(|c| !c.is_whitespace() && !matches!(c, '(' | ')')) {
                        word.push(c);
                        chars.next();
                    }
                    stack.last_mut().expect("never empty").push(Node::Word(word));
                }
            }
        }
        match (stack.pop(), stack.is_empty()) {
            (Some(top), true) => Ok(top),
            _ => Err("Unbalanced parentheses".into()),
        }
    }

    fn items(&self) -> &[Node] {
        match self {
            Node::List(l) => l,
            Node::Word(_) => &[],
        }
    }

    fn word(&self, i: usize) -> Option<&str> {
        match self.items().get(i) {
            Some(Node::Word(w)) => Some(w),
            _ => None,
        }
    }

    fn head(&self) -> Option<&str> {
        self.word(0)
    }

    /// 第 `from` 項起的字。
    fn words(&self, from: usize) -> Vec<&str> {
        (from..self.items().len()).filter_map(|i| self.word(i)).collect()
    }

    fn child(&self, head: &str) -> Option<&Node> {
        self.items().iter().find(|n| n.head() == Some(head))
    }
}

struct Store {
    dir: Option<PathBuf>,
    list: Vec<(PathBuf, Dynamics)>,
}

static STORE: Mutex<Store> = Mutex::new(Store { dir: None, list: Vec::new() });

/// 設定資料夾並讀入其中的 `.gdyn`(Refresh 也是呼叫它)。
pub fn set_dir(dir: PathBuf) {
    let mut list: Vec<(PathBuf, Dynamics)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let path = e.ok()?.path();
            if path.extension()?.to_str()? != "gdyn" {
                return None;
            }
            let stem = path.file_stem()?.to_str()?.to_owned();
            let parsed = Dynamics::parse(&std::fs::read_to_string(&path).ok()?, &stem).ok()?;
            Some((path, parsed))
        })
        .collect();
    list.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    *STORE.lock().unwrap() = Store { dir: Some(dir), list };
}

pub fn refresh() {
    let dir = STORE.lock().unwrap().dir.clone();
    if let Some(dir) = dir {
        set_dir(dir);
    }
}

/// GIMP 的 `data/dynamics`(GPL-3.0-or-later):唯讀的內建動態。
const BUILTIN: &[(&str, &str)] = &[
    ("Basic-Dynamics", include_str!("../data/dynamics/Basic-Dynamics.gdyn")),
    ("Basic-Simple", include_str!("../data/dynamics/Basic-Simple.gdyn")),
    ("Color-From-Gradient", include_str!("../data/dynamics/Color-From-Gradient.gdyn")),
    ("Confetti", include_str!("../data/dynamics/Confetti.gdyn")),
    ("Dynamics-Random", include_str!("../data/dynamics/Dynamics-Random.gdyn")),
    ("Fade-Tapering", include_str!("../data/dynamics/Fade-Tapering.gdyn")),
    ("Negative-Size-Pressure", include_str!("../data/dynamics/Negative-Size-Pressure.gdyn")),
    ("Pen-Generic", include_str!("../data/dynamics/Pen-Generic.gdyn")),
    ("Pencil-Generic", include_str!("../data/dynamics/Pencil-Generic.gdyn")),
    ("Pencil-Shader", include_str!("../data/dynamics/Pencil-Shader.gdyn")),
    ("Perspective", include_str!("../data/dynamics/Perspective.gdyn")),
    ("Pressure-Opacity", include_str!("../data/dynamics/Pressure-Opacity.gdyn")),
    ("Pressure-Size", include_str!("../data/dynamics/Pressure-Size.gdyn")),
    ("Random-Color", include_str!("../data/dynamics/Random-Color.gdyn")),
    ("Speed_Size_Opacity", include_str!("../data/dynamics/Speed_Size_Opacity.gdyn")),
    ("Tilt-Angle", include_str!("../data/dynamics/Tilt-Angle.gdyn")),
    ("Track-Direction", include_str!("../data/dynamics/Track-Direction.gdyn")),
    ("Velocity-Tapering", include_str!("../data/dynamics/Velocity-Tapering.gdyn")),
];

/// 使用者的動態,接著是內建的(同名時使用者的蓋過內建)。
pub fn list() -> Vec<Dynamics> {
    let mut list: Vec<Dynamics> = STORE.lock().unwrap().list.iter().map(|d| d.1.clone()).collect();
    let builtin: Vec<Dynamics> = BUILTIN.iter().filter_map(|(stem, text)| Dynamics::parse(text, stem).ok()).filter(|b| !list.iter().any(|d| d.name == b.name)).collect();
    list.extend(builtin);
    list
}

/// 加一組;重名加上 ` #1`、` #2`…。回傳實際的名稱。
pub fn add(mut dynamics: Dynamics) -> Result<String, String> {
    let mut store = STORE.lock().unwrap();
    let base: String = dynamics.name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let taken = |name: &str| store.list.iter().any(|d| d.1.name.eq_ignore_ascii_case(name)) || store.dir.as_ref().is_some_and(|d| d.join(format!("{name}.gdyn")).exists());
    dynamics.name = std::iter::once(base.clone()).chain((1..).map(|i| format!("{base} #{i}"))).find(|n| !taken(n)).expect("endless");
    let path = match &store.dir {
        Some(dir) => {
            let path = dir.join(format!("{}.gdyn", dynamics.name));
            std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, dynamics.to_gdyn())).map_err(|e| format!("Cannot save the dynamics: {e}"))?;
            path
        }
        None => PathBuf::from(&dynamics.name),
    };
    let name = dynamics.name.clone();
    store.list.push((path, dynamics));
    Ok(name)
}

pub fn remove(name: &str) -> Result<(), String> {
    let mut store = STORE.lock().unwrap();
    let Some(i) = store.list.iter().position(|d| d.1.name == name) else { return Ok(()) };
    if store.dir.is_some() {
        std::fs::remove_file(&store.list[i].0).map_err(|e| format!("Cannot delete the dynamics: {e}"))?;
    }
    store.list.remove(i);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gdyn_files_round_trip_and_read_gimps_layout() {
        let gimp = "# GIMP dynamics file\n\n(name \"Basic\")\n(size-output\n    (use-pressure no)\n    (use-velocity yes)\n    (velocity-curve\n        (curve-type smooth)\n        (n-points 3)\n        (points 6 0.000000 1.000000 -1.000000 -1.000000 1.000000 0.250000)\n        (n-samples 2)\n        (samples 2 0 1)))\n";
        let d = Dynamics::parse(gimp, "x").unwrap();
        let value = |d: &Dynamics, n: &str| d.options.iter().find(|o| o.0 == n).unwrap().1.clone();
        assert_eq!((d.name.as_str(), value(&d, "dynamics-size-velocity"), value(&d, "dynamics-size-pressure")), ("Basic", Value::Bool(true), Value::Bool(false)));
        assert_eq!(value(&d, "dynamics-size-velocity-curve"), Value::String("0,100 100,25".into()));
        assert_eq!(Dynamics::parse(&d.to_gdyn(), "x").unwrap(), d);
        assert!(Dynamics::parse("(name \"a\")", "x").is_err());
    }
}
