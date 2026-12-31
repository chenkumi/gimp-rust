// SPDX-License-Identifier: GPL-3.0-or-later
//! PSD 的文字圖層(`TySh`)與圖層樣式(`lfx2`)。
//!
//! 換算規則移植自 GIMP `plug-ins/file-psd/psd-load.c` 的 `get_text_layer`、`get_font_info_list`、`create_text_markup`、
//! `add_layer_effects`、`json_read_shadow`、`json_read_solidfill`,與 `psd-util.c` 的 `descriptor_mode_map`。
//!
//! 樣式轉 SoFi、DrSh、IrSh、OrGl、FrFX(GIMP 只轉這五種),以及 GIMP 沒轉的 GrFl、patternFill、IrGl;
//! 緞面、斜角浮雕忽略。和 GIMP 一樣:文字的變形矩陣與對齊方式忽略。
//!
//! 和 GIMP 不同:
//! - 陰影方向照 Photoshop(光源的反方向);GIMP 在 90°–180° 把陰影畫到左下,和原稿相反。
//! - 內陰影的不透明度照檔案的值;`gimp-master` 乘 2(3.2.8 沒有),結果比原稿深。
//! - 文字圖層保留檔案裡的點陣(Photoshop 畫出來的樣子),改文字時才用引擎重排;GIMP 開檔就重排。
//! - 樣式會畫到圖層範圍外,引擎的濾鏡裁在圖層內,所以匯入時把圖層四周補透明邊界([`margin`])。
//! - 缺字級或字型的段落取文件的預設樣式(GIMP 放棄後面的段落);引擎的標記不支援段落各用不同字型(只有粗、斜、字級、顏色)。
//! - 段落字級寫成像素換算後的 Pango 值(GIMP 直接當點數)。
//! - 只有舊式 `lrFX`(Photoshop 5)的樣式不讀(GIMP 讀其中的顏色覆蓋,`add_legacy_layer_effects`)。

use gimp_engine::extension::{Args, LoadedEffect};
use std::collections::HashMap;

use gimp_engine::{BlendMode, Rect, Rgba, TextParams, Value};

/// ActionDescriptor 與 EngineData 共用的值。
pub enum Data {
    Obj(String, Vec<(String, Data)>),
    List(Vec<Data>),
    Num(f64),
    Text(String),
    Bool(bool),
    Raw(Vec<u8>),
}

impl Data {
    pub(crate) fn get(&self, key: &str) -> Option<&Data> {
        match self {
            Data::Obj(_, items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub(crate) fn path(&self, keys: &[&str]) -> Option<&Data> {
        keys.iter().try_fold(self, |d, k| d.get(k))
    }

    pub(crate) fn list(&self) -> &[Data] {
        match self {
            Data::List(v) => v,
            _ => &[],
        }
    }

    pub(crate) fn num(&self) -> Option<f64> {
        match self {
            Data::Num(v) => Some(*v),
            _ => None,
        }
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Data::Text(v) => Some(v),
            _ => None,
        }
    }

    pub(crate) fn flag(&self) -> Option<bool> {
        match self {
            Data::Bool(v) => Some(*v),
            _ => None,
        }
    }
}

// ───────────── ActionDescriptor ─────────────

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = tail;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    fn f64(&mut self) -> Option<f64> {
        self.array().map(f64::from_be_bytes)
    }

    fn unicode(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        let units: Vec<u16> = self.take(n.checked_mul(2)?)?.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect();
        Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned())
    }

    /// 長度 0 的識別字是 4 個位元組的代碼。
    fn id(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        Some(String::from_utf8_lossy(self.take(if n == 0 { 4 } else { n })?).into_owned())
    }

    fn descriptor(&mut self, depth: u32) -> Option<Data> {
        self.unicode()?;
        let class = self.id()?;
        let mut items = Vec::new();
        for _ in 0..self.u32()? {
            let key = self.id()?;
            items.push((key, self.value(depth)?));
        }
        Some(Data::Obj(class, items))
    }

    /// 不認得的型別回傳 `None`(不知道長度,整個區塊放棄)。
    fn value(&mut self, depth: u32) -> Option<Data> {
        if depth > 32 {
            return None;
        }
        Some(match &self.array::<4>()? {
            b"Objc" | b"GlbO" => self.descriptor(depth + 1)?,
            b"VlLs" => {
                let mut list = Vec::new();
                for _ in 0..self.u32()? {
                    list.push(self.value(depth + 1)?);
                }
                Data::List(list)
            }
            b"doub" => Data::Num(self.f64()?),
            b"UntF" => {
                self.take(4)?;
                Data::Num(self.f64()?)
            }
            b"long" => Data::Num(self.u32()? as i32 as f64),
            b"comp" => Data::Num(i64::from_be_bytes(self.array()?) as f64),
            b"bool" => Data::Bool(self.take(1)?[0] != 0),
            b"TEXT" => Data::Text(self.unicode()?),
            b"enum" => {
                self.id()?;
                Data::Text(self.id()?)
            }
            b"type" | b"GlbC" => {
                self.unicode()?;
                Data::Text(self.id()?)
            }
            b"tdta" | b"alis" => {
                let n = self.u32()? as usize;
                Data::Raw(self.take(n)?.to_vec())
            }
            b"UnFl" => {
                self.take(4)?;
                let mut list = Vec::new();
                for _ in 0..self.u32()? {
                    list.push(Data::Num(self.f64()?));
                }
                Data::List(list)
            }
            // 物件陣列(自訂扭曲的網格):每個欄位是一串數字。
            b"ObAr" => {
                self.take(4)?;
                self.unicode()?;
                let class = self.id()?;
                let mut items = Vec::new();
                for _ in 0..self.u32()? {
                    let key = self.id()?;
                    items.push((key, self.value(depth + 1)?));
                }
                Data::Obj(class, items)
            }
            _ => return None,
        })
    }
}

/// `SoLd`:`soLD`、版本、descriptor 版本、descriptor。
pub(crate) fn parse_placed(block: &[u8]) -> Option<Data> {
    let mut b = Bytes(block);
    b.take(12)?;
    b.descriptor(0)
}

/// 跳過一個 descriptor,回傳之後的資料。
pub(crate) fn skip_descriptor(data: &[u8]) -> Option<&[u8]> {
    let mut b = Bytes(data);
    b.descriptor(0)?;
    Some(b.0)
}

/// `lfx2`:物件效果版本、descriptor 版本、descriptor。
pub fn parse_effects(block: &[u8]) -> Option<Data> {
    let mut b = Bytes(block);
    b.take(8)?;
    b.descriptor(0)
}

/// descriptor 版本加 descriptor(`SoCo`、`vstk`)。
pub(crate) fn versioned(block: &[u8]) -> Option<Data> {
    let mut b = Bytes(block);
    b.take(4)?;
    b.descriptor(0)
}

/// `lrFX`(Photoshop 5 的樣式),依 `add_legacy_layer_effects`:顏色覆蓋、外光暈、內陰影、陰影,由下到上。
/// 沒有對應的內光暈與斜角照 GIMP 不讀。和 GIMP 不同:角度照 `lfx2` 的算法(GIMP 在套用全域光源之前就算好了位移,
/// 左右方向也和它自己的 `lfx2` 相反)。
pub(crate) fn legacy_effects(block: &[u8], global_angle: f64, mode_of: fn(&[u8]) -> BlendMode) -> Vec<LoadedEffect> {
    let be32 = |d: &[u8], at: usize| Some(i32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?));
    // 16.16 定點數。
    let fixed = |d: &[u8], at: usize| Some(f64::from(be32(d, at)?) / 65536.0);
    // 色彩空間之後是 4 個 16 位元分量,當 RGB 讀。
    let rgb = |d: &[u8], at: usize| {
        let part = |i: usize| Some(f32::from(u16::from_be_bytes(d.get(at + 2 + i * 2..at + 4 + i * 2)?.try_into().ok()?)) / 65535.0);
        Some(Value::Color(Rgba { r: part(0)?, g: part(1)?, b: part(2)?, a: 1.0 }))
    };
    let mut items = HashMap::new();
    let mut b = Bytes(block);
    let count = b.array::<4>().map_or(0, |h| u16::from_be_bytes([h[2], h[3]]));
    for _ in 0..count {
        let Some((_, name, size)) = b.array::<4>().and_then(|s| Some((s, b.array::<4>()?, b.u32()?))) else { break };
        let Some(body) = b.take(size as usize) else { break };
        items.insert(name, body);
    }
    // `cmnS`:版本之後是整組樣式的開關。
    if items.get(b"cmnS").is_some_and(|d| d.get(4) == Some(&0)) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if count == 7 && let Some(d) = items.get(b"sofi") {
        // 版本、簽章、混合模式、顏色 10、不透明度、開關、原生顏色 10。
        if let (Some(mode), Some(color), Some(&opacity), Some(1)) = (d.get(8..12), rgb(d, 24).or_else(|| rgb(d, 12)), d.get(22), d.get(23).copied()) {
            out.push(effect("gimp:color-overlay", vec![("value", color)], f64::from(opacity) / 255.0, Some(mode_of(mode))));
        }
    }
    if let Some(d) = items.get(b"oglw") {
        // 版本、模糊、強度、顏色 10、簽章、混合模式、開關、不透明度、(版本 2)原生顏色 10。
        let color = rgb(d, 32).or_else(|| rgb(d, 12));
        if let (Some(blur), Some(color), Some(1), Some(&opacity)) = (fixed(d, 4), color, d.get(30).copied(), d.get(31)) {
            let blur = (blur / 250.0 * 100.0).clamp(0.0, 100.0);
            let args = vec![("x", Value::Float(0.0)), ("y", Value::Float(0.0)), ("color", color), ("radius", Value::Float(blur)), ("grow-radius", Value::Float(blur)), ("opacity", Value::Float(f64::from(opacity) / 255.0))];
            out.push(effect("gimp:drop-shadow", args, 1.0, None));
        }
    }
    // 版本、模糊、強度、角度、距離、顏色 10、簽章、混合模式、開關、沿用全域角度、不透明度、(版本 2)原生顏色 10。
    for (name, inner) in [(b"isdw", true), (b"dsdw", false)] {
        let Some(d) = items.get(name) else { continue };
        let color = rgb(d, 41).or_else(|| rgb(d, 20));
        let (Some(blur), Some(angle), Some(distance), Some(color)) = (fixed(d, 4), fixed(d, 12), fixed(d, 16), color) else { continue };
        let (Some(mode), Some(1), Some(&global), Some(&opacity)) = (d.get(34..38), d.get(38).copied(), d.get(39), d.get(40)) else { continue };
        let radians = if global != 0 { global_angle } else { angle }.to_radians();
        let (x, y) = (-distance * radians.cos(), distance * radians.sin());
        let opacity = f64::from(opacity) / 255.0;
        let place = [("x", Value::Float(x)), ("y", Value::Float(y))];
        out.push(if inner {
            let mut args = place.to_vec();
            args.extend([("value", color), ("grow-shape", Value::Int(1)), ("grow-radius", Value::Float(1.0)), ("radius", Value::Float((blur / 250.0 * 50.0).clamp(0.0, 40.0))), ("opacity", Value::Float(opacity))]);
            effect("gimp:inner-glow", args, 1.0, Some(mode_of(mode)))
        } else {
            let mut args = place.to_vec();
            args.extend([("color", color), ("radius", Value::Float((blur / 250.0 * 100.0).clamp(0.0, 200.0))), ("opacity", Value::Float(opacity))]);
            effect("gimp:drop-shadow", args, 1.0, None)
        });
    }
    out
}

/// `TySh`:版本、變形矩陣(6 個 double)、文字版本、descriptor 版本、descriptor;後面的扭曲資料不讀。
pub fn parse_type_tool(block: &[u8]) -> Option<Data> {
    let mut b = Bytes(block);
    b.take(2 + 6 * 8 + 2 + 4)?;
    b.descriptor(0)
}

// ───────────── EngineData ─────────────

/// EngineData:`<< /Key value >>`、`[ ]`、`( )` 字串(帶 BOM 的 UTF-16BE)、數字與布林。
struct Engine<'a> {
    data: &'a [u8],
    at: usize,
}

impl Engine<'_> {
    fn skip(&mut self) {
        while self.data.get(self.at).is_some_and(|b| b.is_ascii_whitespace() || *b == 0) {
            self.at += 1;
        }
    }

    fn word(&mut self) -> String {
        let start = self.at;
        while self.data.get(self.at).is_some_and(|&b| !b.is_ascii_whitespace() && !b"[]<>()/".contains(&b)) {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.data[start..self.at]).into_owned()
    }

    fn starts(&mut self, token: &[u8]) -> bool {
        self.skip();
        let found = self.data[self.at..].starts_with(token);
        if found {
            self.at += token.len();
        }
        found
    }

    fn value(&mut self, depth: u32) -> Option<Data> {
        if depth > 32 {
            return None;
        }
        if self.starts(b"<<") {
            let mut items = Vec::new();
            while !self.starts(b">>") {
                if !self.starts(b"/") {
                    return None;
                }
                let key = self.word();
                items.push((key, self.value(depth + 1)?));
            }
            return Some(Data::Obj(String::new(), items));
        }
        if self.starts(b"[") {
            let mut list = Vec::new();
            while !self.starts(b"]") {
                list.push(self.value(depth + 1)?);
            }
            return Some(Data::List(list));
        }
        if self.starts(b"(") {
            let mut raw = Vec::new();
            loop {
                let mut b = *self.data.get(self.at)?;
                self.at += 1;
                if b == b')' {
                    break;
                }
                if b == b'\\' {
                    b = *self.data.get(self.at)?;
                    self.at += 1;
                }
                raw.push(b);
            }
            let text = match raw.strip_prefix(&[0xfe, 0xff]) {
                Some(wide) => String::from_utf16_lossy(&wide.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect::<Vec<_>>()),
                None => String::from_utf8_lossy(&raw).into_owned(),
            };
            return Some(Data::Text(text.trim_end_matches('\0').to_owned()));
        }
        if self.starts(b"/") {
            return Some(Data::Text(self.word()));
        }
        let word = self.word();
        Some(match word.as_str() {
            "true" => Data::Bool(true),
            "false" => Data::Bool(false),
            _ => Data::Num(word.parse().ok()?),
        })
    }
}

fn parse_engine_data(data: &[u8]) -> Option<Data> {
    Engine { data, at: 0 }.value(0)
}

// ───────────── 文字 ─────────────

#[derive(Clone, PartialEq)]
struct Run {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    size: f32,
    color: [u8; 3],
    font: String,
}

fn run(sheet: Option<&Data>, default: Option<&Data>, fonts: &[&str]) -> Run {
    let get = |key: &str| sheet.and_then(|s| s.get(key)).or_else(|| default.and_then(|s| s.get(key)));
    let flag = |key: &str| get(key).and_then(Data::flag).unwrap_or(false);
    let font = get("Font").and_then(Data::num).and_then(|i| fonts.get(i as usize)).copied().unwrap_or("");
    let found = crate::text::find_postscript(font);
    let (family, bold, italic) = found.unwrap_or_else(|| (font.to_owned(), false, false));
    // `FillColor/Values` 是 [alpha, r, g, b]。
    let values = get("FillColor").and_then(|c| c.get("Values")).map(Data::list).unwrap_or(&[]);
    let color = std::array::from_fn(|k| (values.get(k + 1).and_then(Data::num).unwrap_or(0.0).clamp(0.0, 1.0) * 255.0) as u8);
    Run {
        bold: bold || flag("FauxBold"),
        italic: italic || flag("FauxItalic"),
        underline: flag("Underline"),
        strike: flag("Strikethrough"),
        size: get("FontSize").and_then(Data::num).unwrap_or(12.0) as f32,
        color,
        font: family,
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// `TySh` 的 descriptor → 文字參數;沒有文字或字級不合理時是 `None`(圖層照一般點陣)。
pub fn text_params(descriptor: &Data, dpi: f32) -> Option<TextParams> {
    // Photoshop 的換行是 CR,Shift+Enter 是 ETX。
    let text = descriptor.get("Txt ")?.text()?.replace("\r\n", "\n").replace(['\r', '\u{3}'], "\n");
    let mut params = TextParams { text, dpi, antialias: descriptor.get("AntA").and_then(Data::text) != Some("Anno"), ..Default::default() };
    let engine = match descriptor.get("EngineData") {
        Some(Data::Raw(raw)) => parse_engine_data(raw),
        _ => None,
    };
    let Some(engine) = engine else { return Some(params) };
    let fonts: Vec<&str> = engine.path(&["ResourceDict", "FontSet"]).map(Data::list).unwrap_or(&[]).iter().map(|f| f.get("Name").and_then(Data::text).unwrap_or("")).collect();
    let default = engine.path(&["ResourceDict", "StyleSheetSet"]).map(Data::list).and_then(|s| s.first()).and_then(|s| s.get("StyleSheetData"));
    let runs: Vec<Run> = engine.path(&["EngineDict", "StyleRun", "RunArray"]).map(Data::list).unwrap_or(&[]).iter().map(|r| run(r.path(&["StyleSheet", "StyleSheetData"]), default, &fonts)).collect();
    let lengths: Vec<usize> = engine.path(&["EngineDict", "StyleRun", "RunLengthArray"]).map(Data::list).unwrap_or(&[]).iter().map(|n| n.num().unwrap_or(0.0) as usize).collect();
    let Some(first) = runs.first() else { return Some(params) };
    if !(first.size > 0.0 && first.size <= 8192.0) {
        return None;
    }
    params.size = first.size;
    params.color = Rgba { r: first.color[0] as f32 / 255.0, g: first.color[1] as f32 / 255.0, b: first.color[2] as f32 / 255.0, a: 1.0 };
    if !first.font.is_empty() {
        params.font = first.font.clone();
    }
    // 段落長度以 UTF-16 單位計(結尾多一個換行,超出的部分自然沒有字)。
    let (mut markup, mut styled, mut chars) = (String::new(), false, params.text.chars());
    for (r, mut left) in runs.iter().zip(lengths) {
        let mut piece = String::new();
        while left > 0 {
            let Some(c) = chars.next() else { break };
            left = left.saturating_sub(c.len_utf16());
            piece.push(c);
        }
        let mut piece = escape(&piece);
        let mut wrap = |open: String, close: &str| {
            piece = format!("{open}{piece}{close}");
            styled = true;
        };
        if r.color != first.color {
            wrap(format!("<span foreground='#{:02x}{:02x}{:02x}'>", r.color[0], r.color[1], r.color[2]), "</span>");
        }
        if r.size != first.size && dpi > 0.0 {
            wrap(format!("<span size='{}'>", (r.size * 72.0 / dpi * 1024.0).round() as i64), "</span>");
        }
        for (on, tag) in [(r.strike, "s"), (r.underline, "u"), (r.italic, "i"), (r.bold, "b")] {
            if on {
                wrap(format!("<{tag}>"), &format!("</{tag}>"));
            }
        }
        markup.push_str(&piece);
    }
    markup.push_str(&escape(chars.as_str()));
    params.markup = styled.then(|| format!("<markup>{markup}</markup>"));
    Some(params)
}

// ───────────── 圖層樣式 ─────────────

/// 樣式的混合模式:4 字代碼(`descriptor_mode_map`,不分大小寫)或新版檔案寫的長名稱(`gimp-master` 不認得)。
/// `None` = Replace,查不到也是(引擎沒有 Behind,同樣當 Replace)。長名稱 `normal` 刻意不列:
/// 覆蓋類樣式要保留圖層的 alpha,Replace 才是對的(Normal 會讓半透明處變實)。
pub(crate) fn effect_mode(psd: &str) -> Option<BlendMode> {
    use BlendMode as M;
    const MODES: [(&str, &str, BlendMode); 27] = [
        ("Nrml", "", M::Normal),
        ("Dslv", "dissolve", M::Dissolve),
        ("Clar", "clear", M::ColorErase),
        ("Mltp", "multiply", M::Multiply),
        ("Scrn", "screen", M::Screen),
        ("Ovrl", "overlay", M::Overlay),
        ("SftL", "softLight", M::SoftLight),
        ("HrdL", "hardLight", M::HardLight),
        ("Drkn", "darken", M::Darken),
        ("Lghn", "lighten", M::Lighten),
        ("Dfrn", "difference", M::Difference),
        ("H   ", "hue", M::LchHue),
        ("Strt", "saturation", M::LchChroma),
        ("Clr ", "color", M::LchColor),
        ("Lmns", "luminosity", M::LchLightness),
        ("Xclu", "exclusion", M::Exclusion),
        ("CDdg", "colorDodge", M::Dodge),
        ("CBrn", "colorBurn", M::Burn),
        ("lbrn", "linearBurn", M::LinearBurn),
        ("lddg", "linearDodge", M::Addition),
        ("dkCl", "darkerColor", M::LumaDarken),
        ("lgCl", "lighterColor", M::LumaLighten),
        ("vLit", "vividLight", M::VividLight),
        ("lLit", "linearLight", M::LinearLight),
        ("pLit", "pinLight", M::PinLight),
        ("hMix", "hardMix", M::HardMix),
        ("fsub", "blendSubtraction", M::Subtract),
    ];
    if psd == "blendDivide" || psd.eq_ignore_ascii_case("fdiv") {
        return Some(M::Divide);
    }
    MODES.iter().find(|m| m.0.eq_ignore_ascii_case(psd) || m.1 == psd).map(|m| m.2)
}

/// `get_json_color`:RGB 0..=255;沒有顏色是透明(GEGL 的 `none`)。
pub(crate) fn color(effect: &Data) -> Value {
    let part = |c: &Data, key: &str| (c.get(key).and_then(Data::num).unwrap_or(0.0) / 255.0) as f32;
    Value::Color(match effect.get("Clr ") {
        // 浮點顏色是 0..=1。
        Some(c) if c.get("redFloat").is_some() => {
            let part = |key: &str| c.get(key).and_then(Data::num).unwrap_or(0.0) as f32;
            Rgba { r: part("redFloat"), g: part("greenFloat"), b: part("blueFloat"), a: 1.0 }
        }
        Some(c) => Rgba { r: part(c, "Rd  "), g: part(c, "Grn "), b: part(c, "Bl  "), a: 1.0 },
        None => Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 },
    })
}

fn effect(procedure: &str, args: Vec<(&str, Value)>, opacity: f64, mode: Option<BlendMode>) -> LoadedEffect {
    let args: Args = args.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    LoadedEffect { procedure: procedure.to_owned(), args, enabled: true, opacity: opacity.clamp(0.0, 1.0) as f32, mode, mask: None, clip: true }
}

/// 漸層覆蓋的參數。色標位置是 0..4096,中點是百分比、記在右邊的色標上;雜訊漸層(沒有色標)不支援。
fn gradient_args(item: &Data) -> Option<Vec<(&'static str, Value)>> {
    let num = |d: &Data, key: &str, default: f64| d.get(key).and_then(Data::num).unwrap_or(default);
    let gradient = item.get("Grad")?;
    let list = |key: &str| match gradient.get(key) {
        Some(Data::List(l)) => l.as_slice(),
        _ => &[],
    };
    let encode = |stops: &[Data], values: &dyn Fn(&Data) -> Vec<f64>| {
        let part = |i: usize| {
            let mid = stops.get(i + 1).map_or(50.0, |next| num(next, "Mdpn", 50.0));
            let mut v = vec![num(&stops[i], "Lctn", 0.0) / 4096.0];
            v.extend(values(&stops[i]));
            v.push(mid / 100.0);
            v.iter().map(f64::to_string).collect::<Vec<_>>().join(" ")
        };
        (0..stops.len()).map(part).collect::<Vec<_>>().join(";")
    };
    let colors = encode(list("Clrs"), &|stop| match color(stop) {
        Value::Color(c) => vec![c.r.into(), c.g.into(), c.b.into()],
        _ => vec![0.0; 3],
    });
    if colors.is_empty() {
        return None;
    }
    let alphas = encode(list("Trns"), &|stop| vec![num(stop, "Opct", 100.0) / 100.0]);
    let shape = match item.get("Type").and_then(Data::text) {
        Some("Rdl " | "radial") => 1,
        Some("Angl" | "angle") => 2,
        Some("Rflc" | "reflected") => 3,
        Some("Dmnd" | "diamond") => 4,
        _ => 0,
    };
    let offset = |key: &str| item.get("Ofst").map_or(0.0, |o| num(o, key, 0.0));
    Some(vec![
        ("colors", Value::String(colors)),
        ("alphas", Value::String(alphas)),
        ("type", Value::Int(shape)),
        ("angle", Value::Float(num(item, "Angl", 90.0))),
        ("scale", Value::Float(num(item, "Scl ", 100.0))),
        ("reverse", Value::Bool(item.get("Rvrs").and_then(Data::flag).unwrap_or(false))),
        ("offset-x", Value::Float(offset("Hrzn"))),
        ("offset-y", Value::Float(offset("Vrtc"))),
    ])
}

/// 效果清單:`lmfx` 的 `…Multi` 清單攤開(清單前面的在上面)。第二個值是外框項目上方的外框已經往外長的寬度。
fn flatten_effects(items: &[(String, Data)]) -> Vec<(&Data, f64)> {
    let mut out = Vec::new();
    for (_, item) in items {
        let mut covered = 0.0f64;
        let start = out.len();
        for one in if let Data::List(list) = item { list.as_slice() } else { std::slice::from_ref(item) } {
            out.push((one, covered));
            let on = |key: &str| one.get(key).and_then(Data::flag);
            if matches!(one, Data::Obj(class, _) if class == "FrFX") && on("enab") == Some(true) && on("present") != Some(false) {
                let size = one.get("Sz  ").and_then(Data::num).unwrap_or(0.0);
                covered = covered.max(match one.get("Styl").and_then(Data::text) {
                    Some("InsF" | "insetFrame") => 0.0,
                    Some("CtrF" | "centeredFrame") => size / 2.0,
                    _ => size,
                });
            }
        }
        // 呼叫端由後往前處理;外側外框要由上(最靠近圖層)往外套,所以先倒過來。
        if matches!(out.get(start), Some((Data::Obj(class, _), _)) if class == "FrFX") {
            out[start..].reverse();
        }
    }
    out
}

/// 有沒有任何一個啟用中的效果(包含這裡不轉換的種類)。
pub fn any_enabled(descriptor: &Data) -> bool {
    let Data::Obj(_, items) = descriptor else { return false };
    let on = |d: &Data| d.get("enab").and_then(Data::flag) == Some(true) && d.get("present").and_then(Data::flag) != Some(false);
    flatten_effects(items).into_iter().any(|(d, _)| on(d))
}

/// 圖樣覆蓋的佔位名稱(見 `effects`)。
pub const PATTERN_OVERLAY: &str = "psd:pattern-overlay";

/// `artb`(畫板):descriptor 版本、descriptor → 範圍與背景色;背景透明時是 `None`。
/// `artboardBackgroundType`:1 白、2 黑、3 透明、4 自訂色。
pub fn artboard_background(block: &[u8]) -> Option<(Rect, Rgba)> {
    let mut b = Bytes(block);
    b.take(4)?;
    let d = b.descriptor(0)?;
    let side = |key: &str| d.get("artboardRect").and_then(|r| r.get(key)).and_then(Data::num);
    let (top, left, bottom, right) = (side("Top ")?, side("Left")?, side("Btom")?, side("Rght")?);
    let color = match d.get("artboardBackgroundType").and_then(Data::num)? as i64 {
        1 => Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
        2 => Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
        4 => match color(&d) {
            Value::Color(c) => c,
            _ => return None,
        },
        _ => return None,
    };
    (right > left && bottom > top).then(|| (Rect::new(left as i32, top as i32, (right - left) as u32, (bottom - top) as u32), color))
}

/// `add_layer_effects`:由檔案的最後一項往前加(結果由下到上)。
pub fn effects(descriptor: &Data, global_angle: f64) -> Vec<LoadedEffect> {
    let Data::Obj(_, items) = descriptor else { return Vec::new() };
    let (mut out, mut strokes, mut pattern) = (Vec::new(), Vec::new(), None);
    for (item, under) in flatten_effects(items).into_iter().rev() {
        let Data::Obj(class, _) = item else { continue };
        let num = |key: &str, default: f64| item.get(key).and_then(Data::num).unwrap_or(default);
        let flag = |key: &str, default: bool| item.get(key).and_then(Data::flag).unwrap_or(default);
        if !matches!(class.as_str(), "SoFi" | "GrFl" | "patternFill" | "DrSh" | "IrSh" | "OrGl" | "IrGl" | "FrFX") || !flag("enab", false) || !flag("present", true) {
            continue;
        }
        let mode = effect_mode(item.get("Md  ").and_then(Data::text).unwrap_or("Nrml"));
        let opacity = num("Opct", 100.0) / 100.0;
        if class == "patternFill" {
            // 不是濾鏡:載入端拆成上方的圖樣圖層(`PATTERN_OVERLAY`),做不到的圖層丟掉。
            let text = |d: Option<&Data>| d.and_then(Data::text).unwrap_or("").to_owned();
            let part = |key: &str| item.get("phase").and_then(|p| p.get(key)).and_then(Data::num).unwrap_or(0.0);
            let args = vec![
                ("id", Value::String(text(item.get("Ptrn").and_then(|p| p.get("Idnt"))))),
                ("scale", Value::Float(num("Scl ", 100.0))),
                ("angle", Value::Float(num("Angl", 0.0))),
                ("linked", Value::Bool(flag("Algn", true))),
                ("phase-x", Value::Float(part("Hrzn"))),
                ("phase-y", Value::Float(part("Vrtc"))),
            ];
            pattern = Some(effect(PATTERN_OVERLAY, args, opacity, mode));
            continue;
        }
        if class == "GrFl" {
            out.extend(gradient_args(item).map(|args| effect("gimp:gradient-overlay", args, opacity, mode)));
            continue;
        }
        if class == "SoFi" {
            out.push(effect("gimp:color-overlay", vec![("value", color(item))], opacity, mode));
            continue;
        }
        let angle = if flag("uglg", false) { global_angle } else { num("lagl", 90.0) };
        let distance = num("Dstn", 18.0);
        // 角度是光源方向(逆時針,影像的 y 向下),陰影往反方向。
        let radians = angle.to_radians();
        let (mut x, mut y) = (-distance * radians.cos(), distance * radians.sin());
        let blur = num("blur", 40.0) / 250.0 * 100.0;
        let (mut grow, mut radius, strength) = (0.0, blur, opacity);
        if class == "FrFX" {
            // `Styl`:外側(預設)、內側、置中(內外各半)。內側那一半用沒有模糊的內光暈;`gimp-master` 只做外側。
            let size = num("Sz  ", 0.0);
            let (outside, inside) = match item.get("Styl").and_then(Data::text) {
                Some("InsF" | "insetFrame") => (0.0, size),
                Some("CtrF" | "centeredFrame") => (size / 2.0, size / 2.0),
                _ => (size, 0.0),
            };
            // `PntT`:漸層填色的外框把漸層參數一併交給濾鏡;圖樣填色未支援(仍用純色)。
            let gradient = if matches!(item.get("PntT").and_then(Data::text), Some("GrFl" | "gradientFill")) { gradient_args(item).unwrap_or_default() } else { Vec::new() };
            // 同一圖層的多個外側外框:濾鏡一個接一個往外長,只長超出前面(疊在上面)那幾個的部分。
            let outside = outside - under;
            // 圖樣填色和雜訊漸層沒有對應:外側用檔案裡附帶的純色頂替;內側的不畫(附帶的黑色會蓋掉整片內容)。
            let paint = item.get("PntT").and_then(Data::text);
            let unusable = matches!(paint, Some("Ptrn" | "pattern")) || (matches!(paint, Some("GrFl" | "gradientFill")) && gradient.is_empty());
            let inside = if unusable { 0.0 } else { inside };
            if outside > 0.0 {
                let args = vec![("x", Value::Float(0.0)), ("y", Value::Float(0.0)), ("color", color(item)), ("grow-shape", Value::Int(1)), ("grow-radius", Value::Float(outside.min(100.0))), ("radius", Value::Float(0.0)), ("opacity", Value::Float(opacity.clamp(0.0, 1.0)))];
                let mut args = args;
                args.extend(gradient.iter().cloned());
                out.push(effect("gimp:drop-shadow", args, 1.0, None));
            }
            if inside > 0.0 {
                // `gimp:inner-glow` 的收縮量上限是 30。
                let args = vec![("x", Value::Float(0.0)), ("y", Value::Float(0.0)), ("value", color(item)), ("grow-shape", Value::Int(1)), ("grow-radius", Value::Float(inside.clamp(1.0, 30.0))), ("radius", Value::Float(0.0)), ("opacity", Value::Float(1.0))];
                let mut args = args;
                args.extend(gradient.iter().cloned());
                strokes.push(effect("gimp:inner-glow", args, opacity, mode.or(Some(BlendMode::Normal))));
            }
            continue;
        }
        // 由中心發出的內光暈(`SrcC`)沒有對應,不讀。
        if class == "IrGl" && item.get("glwS").and_then(Data::text) == Some("SrcC") {
            continue;
        }
        // 內光暈是不位移的內陰影;`Ckmt` 是向內收的百分比。
        let inner = matches!(class.as_str(), "IrSh" | "IrGl");
        match class.as_str() {
            // 陰影的擴張(`Ckmt`,百分比):大小裡有這麼多是實心外擴,剩下的才模糊;`gimp-master` 不讀。
            "DrSh" => {
                let spread = (num("Ckmt", 0.0) / 100.0).clamp(0.0, 1.0);
                grow = spread * num("blur", 40.0);
                radius = blur * (1.0 - spread);
            }
            "IrSh" => grow = 1.0,
            "IrGl" => {
                (x, y) = (0.0, 0.0);
                grow = num("Ckmt", 0.0) / 100.0 * blur;
            }
            "OrGl" => {
                (x, y) = (0.0, 0.0);
                grow = num("Inpr", 50.0) / 100.0 * blur;
            }
            _ => {}
        }
        let args = vec![("x", Value::Float(x)), ("y", Value::Float(y)), (if inner { "value" } else { "color" }, color(item)), ("grow-shape", Value::Int(1))];
        out.push(if inner {
            let mut args = args;
            args.extend([("grow-radius", Value::Float(grow.clamp(1.0, 30.0))), ("radius", Value::Float(radius.clamp(0.0, 40.0))), ("opacity", Value::Float(strength.clamp(0.0, 2.0)))]);
            // 內光暈濾鏡只輸出光暈本身,要用混合模式蓋回圖層;Replace 會把圖層內容換掉。
            effect("gimp:inner-glow", args, 1.0, mode.or(Some(BlendMode::Normal)))
        } else {
            let mut args = args;
            args.extend([("grow-radius", Value::Float(grow.clamp(0.0, 100.0))), ("radius", Value::Float(radius.clamp(0.0, 200.0))), ("opacity", Value::Float(strength.clamp(0.0, 1.0)))]);
            // Drop Shadow、Outer Glow 一律用 Replace。
            effect("gimp:drop-shadow", args, 1.0, None)
        });
    }
    // 內側外框清單前面的在上面,要最後畫。
    strokes.reverse();
    // Photoshop 的顏色覆蓋固定疊在漸層覆蓋之上,不看檔案裡的順序。
    let find = |name: &str| out.iter().position(|e: &LoadedEffect| e.procedure == name);
    if let (Some(color), Some(gradient)) = (find("gimp:color-overlay"), find("gimp:gradient-overlay")) && color < gradient {
        let color = out.remove(color);
        out.insert(gradient, color);
    }
    // 圖樣覆蓋在漸層、顏色覆蓋之下。
    if let Some(pattern) = pattern {
        let at = out.iter().position(|e| matches!(e.procedure.as_str(), "gimp:color-overlay" | "gimp:gradient-overlay"));
        out.insert(at.unwrap_or(out.len()), pattern);
    }
    // 內側外框畫在顏色覆蓋之上,排在最後。
    out.extend(strokes);
    out
}

/// 樣式畫到圖層外的最大距離:陰影類濾鏡串接,距離累加。
pub fn margin(effects: &[LoadedEffect]) -> u32 {
    let value = |e: &LoadedEffect, key: &str| match e.args.get(key) {
        Some(Value::Float(v)) => v.abs(),
        _ => 0.0,
    };
    let total: f64 = effects
        .iter()
        .filter(|e| e.procedure == "gimp:drop-shadow")
        .map(|e| (value(e, "radius") * 3.0).ceil() + value(e, "grow-radius").ceil() + value(e, "x").max(value(e, "y")).ceil() + 1.0)
        .sum();
    // 內側的效果要靠形狀外的透明像素找邊緣;點陣貼著形狀裁切時至少補一圈。
    let inside = effects.iter().any(|e| e.procedure == "gimp:inner-glow");
    total.max(if inside { 1.0 } else { 0.0 }).min(1024.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_modes_and_float_colors_are_read() {
        assert_eq!(effect_mode("multiply"), Some(BlendMode::Multiply));
        assert_eq!(effect_mode("linearBurn"), Some(BlendMode::LinearBurn));
        assert_eq!(effect_mode("Lghn"), Some(BlendMode::Lighten));
        assert_eq!(effect_mode("Mltp"), Some(BlendMode::Multiply));
        assert_eq!(effect_mode("normal"), None);
        let channels = vec![("redFloat".to_owned(), Data::Num(0.5)), ("greenFloat".to_owned(), Data::Num(0.5)), ("blueFloat".to_owned(), Data::Num(0.5))];
        let effect = Data::Obj("OrGl".into(), vec![("Clr ".into(), Data::Obj("RGBC".into(), channels))]);
        assert_eq!(color(&effect), Value::Color(Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 }));
    }

    /// 外框的位置:外側是向外長的陰影,內側是蓋在上面的收縮邊,置中各一半。
    #[test]
    fn stroke_position_picks_outer_and_inner_parts() {
        let stroke = |style: &str| {
            let items = vec![("enab".to_owned(), Data::Bool(true)), ("Styl".to_owned(), Data::Text(style.into())), ("Sz  ".to_owned(), Data::Num(6.0)), ("Clr ".to_owned(), Data::Obj("RGBC".into(), Vec::new()))];
            let root = Data::Obj("null".into(), vec![("FrFX".to_owned(), Data::Obj("FrFX".into(), items))]);
            effects(&root, 0.0).iter().map(|e| (e.procedure.clone(), e.args["grow-radius"].clone())).collect::<Vec<_>>()
        };
        let part = |name: &str, size: f64| (name.to_owned(), Value::Float(size));
        assert_eq!(stroke("OutF"), [part("gimp:drop-shadow", 6.0)]);
        assert_eq!(stroke("InsF"), [part("gimp:inner-glow", 6.0)]);
        assert_eq!(stroke("CtrF"), [part("gimp:drop-shadow", 3.0), part("gimp:inner-glow", 3.0)]);
        // 漸層外框借用陰影濾鏡:漸層參數不可蓋掉位移 `x`、`y`。
        let color = Data::Obj("Clrt".into(), vec![("Lctn".into(), Data::Num(0.0))]);
        let gradient = Data::Obj("Grdn".into(), vec![("Clrs".into(), Data::List(vec![color]))]);
        let items = vec![("enab".to_owned(), Data::Bool(true)), ("PntT".to_owned(), Data::Text("GrFl".into())), ("Sz  ".to_owned(), Data::Num(6.0)), ("Grad".to_owned(), gradient)];
        let root = Data::Obj("null".into(), vec![("FrFX".to_owned(), Data::Obj("FrFX".into(), items))]);
        let args = &effects(&root, 0.0)[0].args;
        assert!(args.contains_key("colors"));
        assert_eq!((&args["x"], &args["y"]), (&Value::Float(0.0), &Value::Float(0.0)));
    }

    /// 陰影擴張:大小的這個比例改成實心外擴,模糊只算剩下的。
    #[test]
    fn drop_shadow_spread_turns_blur_into_growth() {
        let items = vec![("enab".to_owned(), Data::Bool(true)), ("blur".to_owned(), Data::Num(20.0)), ("Ckmt".to_owned(), Data::Num(25.0))];
        let out = effects(&Data::Obj("null".into(), vec![("DrSh".into(), Data::Obj("DrSh".into(), items))]), 30.0);
        assert_eq!((&out[0].args["grow-radius"], &out[0].args["radius"]), (&Value::Float(5.0), &Value::Float(6.0)));
    }

    /// `lmfx` 的多個外側外框:清單前面(上面)的先往外長,下一個只長超出的部分;被上面蓋住的不畫。
    #[test]
    fn stacked_outer_strokes_grow_only_beyond_the_ones_above() {
        let stroke = |size: f64| Data::Obj("FrFX".into(), vec![("enab".into(), Data::Bool(true)), ("Sz  ".into(), Data::Num(size)), ("Clr ".into(), Data::Obj("RGBC".into(), Vec::new()))]);
        let root = Data::Obj("null".into(), vec![("frameFXMulti".into(), Data::List(vec![stroke(8.0), stroke(3.0), stroke(20.0)]))]);
        let grown: Vec<_> = effects(&root, 0.0).iter().map(|e| e.args["grow-radius"].clone()).collect();
        assert_eq!(grown, [Value::Float(8.0), Value::Float(12.0)]);
    }

    /// 色標寫成「位置 值… 中點」:位置 0..4096,中點記在右邊的色標上。
    #[test]
    fn gradient_stops_are_encoded_with_midpoints() {
        let stop = |at: f64, mid: f64, opacity: f64| Data::Obj("Trns".into(), vec![("Lctn".into(), Data::Num(at)), ("Mdpn".into(), Data::Num(mid)), ("Opct".into(), Data::Num(opacity))]);
        let color = |at: f64| Data::Obj("Clrt".into(), vec![("Lctn".into(), Data::Num(at))]);
        let gradient = Data::Obj("Grdn".into(), vec![("Clrs".into(), Data::List(vec![color(0.0), color(4096.0)])), ("Trns".into(), Data::List(vec![stop(0.0, 50.0, 100.0), stop(2048.0, 25.0, 0.0)]))]);
        let item = Data::Obj("GrFl".into(), vec![("Grad".into(), gradient), ("Type".into(), Data::Text("Rdl ".into()))]);
        let args: Args = gradient_args(&item).unwrap().into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        assert_eq!(args["colors"], Value::String("0 0 0 0 0.5;1 0 0 0 0.5".into()));
        assert_eq!(args["alphas"], Value::String("0 1 0.25;0.5 0 0.5".into()));
        assert_eq!(args["type"], Value::Int(1));
    }

    /// 內光暈:不位移的內光暈濾鏡,用自己的混合模式;由中心發出的不讀。
    #[test]
    fn inner_glow_reads_edge_glows_only() {
        let glow = |source: &str| {
            let items = vec![("enab".to_owned(), Data::Bool(true)), ("Md  ".to_owned(), Data::Text("Scrn".into())), ("glwS".to_owned(), Data::Text(source.into())), ("blur".to_owned(), Data::Num(10.0))];
            effects(&Data::Obj("null".into(), vec![("IrGl".into(), Data::Obj("IrGl".into(), items))]), 30.0)
        };
        let edge = glow("SrcE");
        assert_eq!((edge[0].procedure.as_str(), edge[0].mode), ("gimp:inner-glow", Some(BlendMode::Screen)));
        assert_eq!((&edge[0].args["x"], &edge[0].args["y"], &edge[0].args["radius"]), (&Value::Float(0.0), &Value::Float(0.0), &Value::Float(4.0)));
        assert!(glow("SrcC").is_empty());
    }

    #[test]
    fn engine_data_strings_are_utf16_with_escapes() {
        let mut raw = b"<< /A (".to_vec();
        raw.extend([0xfe, 0xff, 0, b'a', 0, b'\\', b')', 0, b'b']);
        raw.extend(b") /B [ 1.5 true /n ] >>");
        let d = parse_engine_data(&raw).unwrap();
        assert_eq!(d.get("A").and_then(Data::text), Some("a)b"));
        assert_eq!(d.get("B").map(Data::list).map(|l| l.len()), Some(3));
    }

    /// 各效果的參數換算;陰影在光源的反方向。
    #[test]
    fn legacy_effects_read_the_drop_shadow() {
        let mut shadow = 2u32.to_be_bytes().to_vec();
        // 模糊 5、強度 0、角度 90、距離 10(16.16)。
        for v in [5u32, 0, 90, 10] {
            shadow.extend((v << 16).to_be_bytes());
        }
        shadow.extend([0u16, 0, 0, 0, 0].iter().flat_map(|w| w.to_be_bytes()));
        shadow.extend(b"8BIMmul ");
        shadow.extend([1, 0, 128]);
        shadow.extend([0u16, 0xffff, 0, 0, 0].iter().flat_map(|w| w.to_be_bytes()));
        let mut block = vec![0, 0, 0, 1];
        block.extend(b"8BIMdsdw");
        block.extend((shadow.len() as u32).to_be_bytes());
        block.extend(shadow);
        let out = legacy_effects(&block, 30.0, |_| BlendMode::Normal);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].procedure, "gimp:drop-shadow");
        let num = |key: &str| match out[0].args.get(key) {
            Some(Value::Float(v)) => *v,
            _ => panic!("missing {key}"),
        };
        assert!(num("x").abs() < 1e-9 && (num("y") - 10.0).abs() < 1e-9 && (num("radius") - 2.0).abs() < 1e-9);
        assert_eq!(out[0].args.get("color"), Some(&Value::Color(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })));
    }

    #[test]
    fn shadows_follow_gimps_parameter_mapping() {
        let item = |class: &str, extra: Vec<(&str, Data)>| {
            let mut items = vec![("enab".to_owned(), Data::Bool(true)), ("Opct".to_owned(), Data::Num(40.0))];
            items.extend(extra.into_iter().map(|(k, v)| (k.to_owned(), v)));
            (class.to_owned(), Data::Obj(class.to_owned(), items))
        };
        let root = Data::Obj(
            "null".into(),
            vec![item("DrSh", vec![("lagl", Data::Num(120.0)), ("Dstn", Data::Num(10.0)), ("blur", Data::Num(5.0))]), item("IrSh", vec![("Md  ", Data::Text("Mltp".into()))])],
        );
        let out = effects(&root, 30.0);
        assert_eq!(out.iter().map(|e| e.procedure.as_str()).collect::<Vec<_>>(), ["gimp:inner-glow", "gimp:drop-shadow"]);
        assert_eq!(out[0].mode, Some(BlendMode::Multiply));
        assert_eq!(out[0].args["opacity"], Value::Float(0.4));
        let (Value::Float(x), Value::Float(y)) = (&out[1].args["x"], &out[1].args["y"]) else { panic!("offsets are numbers") };
        assert!((x - 5.0).abs() < 1e-9 && *y > 8.6, "light from 120 degrees casts the shadow down and right: {x}, {y}");
        assert_eq!(out[1].args["radius"], Value::Float(2.0));
    }
}
