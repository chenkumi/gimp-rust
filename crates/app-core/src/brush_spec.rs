//! 筆刷編輯器的資料:產生式筆刷的參數與 `.vbr` 文字(`gimpbrushgenerated-load.c` / `-save.c`)。
//! 編輯器(`gimpbrusheditor.c`)改任何一項就重新登錄同名筆刷並存檔。

/// 一支產生式筆刷。
#[derive(Clone, Debug, PartialEq)]
pub struct BrushSpec {
    pub name: String,
    /// "circle"、"square" 或 "diamond"。
    pub shape: String,
    /// 0.1..=4000。
    pub radius: f64,
    /// 2..=20。
    pub spikes: u32,
    /// 0..=1。
    pub hardness: f64,
    /// 1..=20。
    pub aspect_ratio: f64,
    /// 0..=180 度。
    pub angle: f64,
    /// 百分比 1..=1000。
    pub spacing: u32,
}

/// 隨程式附的產生式筆刷(GIMP 的 gimp-data 筆刷庫不在本專案內,這是自製的一小組)。
pub fn builtin() -> Vec<BrushSpec> {
    let brush = |name: &str, shape: &str, radius: f64, hardness: f64, spikes: u32, aspect_ratio: f64, angle: f64| BrushSpec { name: name.into(), shape: shape.into(), radius, spikes, hardness, aspect_ratio, angle, spacing: 10 };
    vec![
        brush("Hard Round 5", "circle", 2.5, 1.0, 2, 1.0, 0.0),
        brush("Hard Round 19", "circle", 9.5, 1.0, 2, 1.0, 0.0),
        brush("Soft Round 19", "circle", 9.5, 0.25, 2, 1.0, 0.0),
        brush("Soft Round 100", "circle", 50.0, 0.25, 2, 1.0, 0.0),
        brush("Square 20", "square", 10.0, 1.0, 2, 1.0, 0.0),
        brush("Diamond 20", "diamond", 10.0, 1.0, 2, 1.0, 0.0),
        brush("Star 40", "diamond", 20.0, 1.0, 5, 1.0, 0.0),
        brush("Calligraphy 25", "circle", 12.5, 1.0, 2, 5.0, 45.0),
    ]
}

impl BrushSpec {
    /// `gimp_brush_generated_new` 在編輯器「新增」時的值(`gimp_brush_generated_get_standard`)。
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), shape: "circle".into(), radius: 5.0, spikes: 2, hardness: 0.5, aspect_ratio: 1.0, angle: 0.0, spacing: 20 }
    }

    pub fn to_vbr(&self) -> String {
        format!(
            "GIMP-VBR\n1.5\n{}\n{}\n{}\n{:.6}\n{}\n{:.6}\n{:.6}\n{:.6}\n",
            self.name, self.shape, self.spacing, self.radius, self.spikes, self.hardness, self.aspect_ratio, self.angle
        )
    }

    /// 1.0(沒有形狀與尖角)或 1.5。
    pub fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines().map(str::trim);
        if !lines.next()?.starts_with("GIMP-VBR") {
            return None;
        }
        let shaped = lines.next()?.starts_with("1.5");
        let name = lines.next()?;
        let mut spec = Self::new(if name.is_empty() { "Untitled" } else { name });
        if shaped {
            spec.shape = lines.next()?.into();
        }
        let mut number = || lines.next()?.parse::<f64>().ok();
        spec.spacing = number()? as u32;
        spec.radius = number()?;
        if shaped {
            spec.spikes = number()? as u32;
        }
        (spec.hardness, spec.aspect_ratio, spec.angle) = (number()?, number()?, number()?);
        Some(spec)
    }
}
