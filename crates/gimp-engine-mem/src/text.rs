//! 文字圖層的排版與點陣化。
//!
//! 對應 GIMP(GPL-3.0-or-later):`app/text/gimptext.c`(屬性與預設值)、`gimptextlayout.c`(行高 = 字型的上緣 + 下緣 + 行距,
//! 圖層取邏輯範圍)、`gimptextlayout-render.c`(以 cairo 畫字)。GIMP 用 Pango 排版;這裡用 skrifa 取字型輪廓與字寬,自己做
//! 面積累積的點陣化(反鋸齒)。
//!
//! 固定框(`box-mode fixed`):依框寬折行(Pango `WORD_CHAR`:優先在空白、連字號、CJK 字元之間斷,太長的字再逐字元斷),
//! 圖層就是框的大小(超出框的文字被裁掉,同 GIMP);縮排只加在每一段(以換行分)的第一行。Fill 對齊在固定框裡把折行的行
//! 撐滿(平均分給行內空白);動態框沒有折行,Fill 等於靠左。
//! 外框(`outline*`):寬度是離字形邊緣的距離(GIMP 以 2 倍寬度描線再依方向裁切),方向外側 / 內側 / 置中,轉角斜接 / 圓 / 削平。
//! 標記(`markup`):畫出粗體、斜體、底線、刪除線、字級(`big` `small` `sub` `sup` 與 `span` 的 `size`)、前景色與 `rise`;
//! 粗體、斜體取同家族的對應字型(沒有就用一般字型,不做合成)。
//!
//! 塑形:每段同字型同字級的字用 harfrust(HarfBuzz 的 Rust 移植)排,與 Pango 一樣預設開字距調整(kerning)與連字(字距不為 0 時
//! Pango 關連字,這裡同樣)。一個叢集的字形數等於字元數時各字用各自的前進量;連字(一個字形對多個字元)畫在第一個字元上,
//! 其餘字元不畫、前進量 0;其他情況(組合記號等)退回每字元一個字形。
//!
//! 雙向文字:每段依 UAX #9(`unicode-bidi`,基準方向由左到右)分層級,奇數層級的字用由右到左塑形,每一行再依 L1 / L2 排成畫面順序;
//! 字形仍是每個字元一個(邏輯順序),插入點與選取靠字形的層級找左右邊緣。
//!
//! 未對齊:基準方向固定由左到右(沒有 `base-direction` / 自動偵測、右對齊的預設)、雙向的括號配對(UAX #9 的 BD16 / N0 由函式庫處理,沒另外驗證)、
//! 阿拉伯文的字形選擇沒目視驗證、直排時的左右鍵換行與 Pango 的重心細節(直立與否只看是不是中日韓字元,沒和 GIMP 比對像素)、微調(hinting);Pango 的
//! 其他標記(`tt`、`span` 的字型家族、背景色、透明度、字距等)當作沒有;斷行規則只是 UAX #14 的近似(不處理禁則);
//! 外框的圖樣填色不畫;虛線的自訂樣式最多 8 個長度,更長的原樣留在 `extra`;虛線從各輪廓的第一個點起算,GIMP 是從 cairo 路徑的起點,字形輪廓的起點與字型引擎有關,所以樣式的相位可能和 GIMP 不同;底線與刪除線一律用文字顏色;
//! 對齊與外框的位置沒有逐像素對照過 Pango;字型找不到時換成系統的 sans-serif,再不行就報錯。
//! 改了文字圖層的像素(畫筆、濾鏡等)之後,圖層仍標著文字;下一次 `SetText` 會把像素重畫掉。
//! 內距(`TextParams::padding`)是本專案自己的擴充,GIMP 沒有:文字在框內縮進內距;XCF 不寫這個欄位,存成 XCF 再開會丟掉。
//! XCF:文字參數存成 GIMP 的 `gimp-text-layer` parasite(格式與未保留的部分見 `gimptext.rs`),GIMP 開啟後仍可編輯;
//! GIMP 存的文字圖層在這裡也是文字圖層(Pango 標記只取純文字)。舊版自己的 `gimp-rust-text-layer` 仍讀得進來。

use std::sync::OnceLock;

use gimp_engine::{TextDirection, EngineError, Result, Rgba, Size, TextCap, TextJoin, TextJustify, TextOutline, TextOutlineDirection, TextOutlineMode, TextParams};
use skrifa::instance::{LocationRef, Size as FontSize};
use skrifa::outline::{DrawSettings, HintingInstance, HintingOptions, OutlinePen, SmoothMode, Target};
use skrifa::{FontRef, GlyphId, MetadataProvider};

/// 一組覆蓋率:每像素 0–255(`w` × `h`),`color` 是 `None` 時用文字圖層的顏色。
pub struct Plane {
    pub color: Option<Rgba>,
    pub coverage: Vec<u8>,
}

/// 排好、畫好的文字:由下往上疊的覆蓋率組(只填色時一組;有外框或多色時多組)。
pub struct Rendered {
    pub size: Size,
    pub planes: Vec<Plane>,
}

fn database() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

/// 依 PostScript 名稱找字型:(家族名稱, 粗體, 斜體)。
pub(crate) fn find_postscript(name: &str) -> Option<(String, bool, bool)> {
    let face = database().faces().find(|f| f.post_script_name == name)?;
    let (family, _) = face.families.first()?;
    Some((family.clone(), face.weight.0 >= 600, face.style != fontdb::Style::Normal))
}

fn find_face(font: &str) -> Option<fontdb::ID> {
    let db = database();
    let generic = |name: &str| match name.to_ascii_lowercase().as_str() {
        "sans-serif" | "sans" => Some(fontdb::Family::SansSerif),
        "serif" => Some(fontdb::Family::Serif),
        "monospace" | "mono" => Some(fontdb::Family::Monospace),
        _ => None,
    };
    let families = [generic(font).unwrap_or(fontdb::Family::Name(font)), fontdb::Family::SansSerif];
    db.query(&fontdb::Query { families: &families, ..Default::default() })
}

/// 面積累積的點陣化(font-rs 的做法):每條邊把它掃過的面積加進累積表,最後逐列加總就是覆蓋率。
struct Accum {
    w: usize,
    h: usize,
    a: Vec<f32>,
}

impl Accum {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, a: vec![0.0; w * h + 2] }
    }

    fn line(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        if p0.1 == p1.1 {
            return;
        }
        let (dir, p0, p1) = if p0.1 < p1.1 { (1.0, p0, p1) } else { (-1.0, p1, p0) };
        let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
        let mut x = p0.0;
        if p0.1 < 0.0 {
            x -= p0.1 * dxdy;
        }
        let y0 = p0.1.max(0.0) as usize;
        let wmax = self.w as f32 - 1.0;
        for y in y0..self.h.min(p1.1.ceil().max(0.0) as usize) {
            let start = y * self.w;
            let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
            let xnext = x + dxdy * dy;
            let d = dy * dir;
            let (a, b) = if x < xnext { (x, xnext) } else { (xnext, x) };
            let (a, b) = (a.clamp(0.0, wmax), b.clamp(0.0, wmax));
            let a_floor = a.floor();
            let ai = a_floor as usize;
            let b_ceil = b.ceil();
            let bi = b_ceil as usize;
            if bi <= ai + 1 {
                let xmf = 0.5 * (a + b) - a_floor;
                self.a[start + ai] += d - d * xmf;
                self.a[start + ai + 1] += d * xmf;
            } else {
                let s = 1.0 / (b - a);
                let af = a - a_floor;
                let a0 = 0.5 * s * (1.0 - af) * (1.0 - af);
                let bf = b - b_ceil + 1.0;
                let am = 0.5 * s * bf * bf;
                self.a[start + ai] += d * a0;
                if bi == ai + 2 {
                    self.a[start + ai + 1] += d * (1.0 - a0 - am);
                } else {
                    let a1 = s * (1.5 - af);
                    self.a[start + ai + 1] += d * (a1 - a0);
                    for xi in ai + 2..bi - 1 {
                        self.a[start + xi] += d * s;
                    }
                    let a2 = a1 + (bi - ai - 3) as f32 * s;
                    self.a[start + bi - 1] += d * (1.0 - a2 - am);
                }
                self.a[start + bi] += d * am;
            }
            x = xnext;
        }
    }

    fn coverage(&self, antialias: bool) -> Vec<u8> {
        let mut acc = 0.0f32;
        self.a[..self.w * self.h]
            .iter()
            .map(|v| {
                acc += v;
                let c = acc.abs().min(1.0);
                if antialias { (c * 255.0 + 0.5) as u8 } else if c >= 0.5 { 255 } else { 0 }
            })
            .collect()
    }
}

/// 把字型輪廓(y 向上)記成閉合折線(y 向下),平移 `origin`。
struct Pen<'a> {
    out: &'a mut Vec<Vec<(f32, f32)>>,
    origin: (f32, f32),
    start: (f32, f32),
    at: (f32, f32),
}

impl Pen<'_> {
    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        (self.origin.0 + x, self.origin.1 - y)
    }
    fn to(&mut self, p: (f32, f32)) {
        if let Some(c) = self.out.last_mut() {
            c.push(p);
        }
        self.at = p;
    }
}

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.map(x, y);
        self.at = self.start;
        self.out.push(vec![self.start]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.map(x, y);
        self.to(p);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (p0, c, p1) = (self.at, self.map(cx0, cy0), self.map(x, y));
        let n = flatten_steps(p0, c, c, p1);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            self.to((u * u * p0.0 + 2.0 * u * t * c.0 + t * t * p1.0, u * u * p0.1 + 2.0 * u * t * c.1 + t * t * p1.1));
        }
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (p0, c0, c1, p1) = (self.at, self.map(cx0, cy0), self.map(cx1, cy1), self.map(x, y));
        let n = flatten_steps(p0, c0, c1, p1);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.to((a * p0.0 + b * c0.0 + c * c1.0 + d * p1.0, a * p0.1 + b * c0.1 + c * c1.1 + d * p1.1));
        }
    }
    fn close(&mut self) {
        let s = self.start;
        self.to(s);
    }
}

/// 曲線切成幾段:控制多邊形越長越多,至少 4 段。
fn flatten_steps(p0: (f32, f32), c0: (f32, f32), c1: (f32, f32), p1: (f32, f32)) -> usize {
    let d = |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    let len = d(p0, c0) + d(c0, c1) + d(c1, p1);
    ((len / 2.0).ceil() as usize).clamp(4, 64)
}

// ───────────────────────────── 標記 ─────────────────────────────

/// 一個字元的樣式。`size` 是像素;`rise` 往上為正(像素)。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    size: f32,
    color: Option<Rgba>,
    rise: f32,
    /// `span` 的 `letter_spacing`(像素),加在圖層的字距上。
    spacing: f32,
}

/// Pango 命名顏色(`pango_color_parse`)裡常用的幾個,和 `#rgb`、`#rrggbb`、`#rrrrggggbbbb`。
fn parse_color(s: &str) -> Option<Rgba> {
    let named = |r: u8, g: u8, b: u8| Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 };
    if let Some(h) = s.strip_prefix('#') {
        let n = h.len() / 3;
        if h.len() % 3 != 0 || !(1..=4).contains(&n) || !h.is_ascii() {
            return None;
        }
        let v = |i: usize| u32::from_str_radix(&h[i * n..(i + 1) * n], 16).ok().map(|v| v as f32 / ((1u32 << (4 * n)) - 1) as f32);
        return Some(Rgba { r: v(0)?, g: v(1)?, b: v(2)?, a: 1.0 });
    }
    Some(match s.to_ascii_lowercase().as_str() {
        "black" => named(0, 0, 0),
        "white" => named(255, 255, 255),
        "red" => named(255, 0, 0),
        "green" => named(0, 128, 0),
        "blue" => named(0, 0, 255),
        "yellow" => named(255, 255, 0),
        "cyan" => named(0, 255, 255),
        "magenta" => named(255, 0, 255),
        "gray" | "grey" => named(190, 190, 190),
        "orange" => named(255, 165, 0),
        "purple" => named(160, 32, 240),
        "brown" => named(165, 42, 42),
        "pink" => named(255, 192, 203),
        _ => return None,
    })
}

/// `<span>` 的屬性。`dpi` 把 1/1024 點的絕對字級換成像素。
fn apply_span(mut s: Style, attrs: &[(String, String)], dpi: f32) -> Style {
    for (k, v) in attrs {
        match k.as_str() {
            "foreground" | "fgcolor" | "color" => s.color = parse_color(v).or(s.color),
            "size" => {
                let base = s.size;
                s.size = match v.as_str() {
                    "xx-small" => base * 0.5787,
                    "x-small" => base * 0.6944,
                    "small" => base * 0.8333,
                    "medium" => base,
                    "large" => base * 1.2,
                    "x-large" => base * 1.44,
                    "xx-large" => base * 1.728,
                    "smaller" => base / 1.2,
                    "larger" => base * 1.2,
                    n => match n.strip_suffix("pt").map(str::parse::<f32>).unwrap_or_else(|| n.parse::<f32>().map(|u| u / 1024.0)) {
                        Ok(pt) => pt * dpi / 72.0,
                        Err(_) => base,
                    },
                };
            }
            "font_weight" | "weight" => s.bold = matches!(v.as_str(), "bold" | "ultrabold" | "heavy") || v.parse::<u32>().is_ok_and(|n| n >= 600),
            "font_style" | "style" => s.italic = matches!(v.as_str(), "italic" | "oblique"),
            "underline" => s.underline = v != "none",
            "strikethrough" => s.strike = v == "true",
            "rise" => s.rise = v.parse::<f32>().map(|u| u / 1024.0 * dpi / 72.0).unwrap_or(s.rise),
            "letter_spacing" => s.spacing = v.parse::<f32>().map(|u| u / 1024.0 * dpi / 72.0).unwrap_or(s.spacing),
            _ => {}
        }
    }
    s
}

/// 標籤名稱與屬性(`name a="1" b='2'`)。
fn split_tag(tag: &str) -> (String, Vec<(String, String)>) {
    let tag = tag.trim_end_matches('/').trim();
    let (name, mut rest) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
    let mut attrs = Vec::new();
    while let Some((k, after)) = rest.split_once('=') {
        let after = after.trim_start();
        let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
        let Some(end) = after[1..].find(q) else { break };
        attrs.push((k.trim().to_owned(), after[1..1 + end].to_owned()));
        rest = &after[end + 2..];
    }
    (name.to_owned(), attrs)
}

/// Pango 標記 → 每個字元與它的樣式。認得 `b i u s big small sub sup span`(`span` 的前景色、字級、粗細、斜體、底線、刪除線、`rise`);
/// 其他標籤當作沒有。`m` 的純文字要等於 `text`,否則是 `None`(標記是舊的,文字已被改過)。
fn parse_markup(m: &str, base: Style, dpi: f32, text: &str) -> Option<Vec<(char, Style)>> {
    let mut stack = vec![base];
    let mut out: Vec<(char, Style)> = Vec::new();
    let mut it = m.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let top = *stack.last().expect("never empty");
        match c {
            '<' => {
                let end = m[i..].find('>')? + i;
                let tag = &m[i + 1..end];
                while it.peek().is_some_and(|(j, _)| *j <= end) {
                    it.next();
                }
                if tag.starts_with('/') {
                    if stack.len() > 1 {
                        stack.pop();
                    }
                } else if !tag.ends_with('/') {
                    let (name, attrs) = split_tag(tag);
                    let mut s = top;
                    match name.as_str() {
                        "b" => s.bold = true,
                        "i" => s.italic = true,
                        "u" => s.underline = true,
                        "s" => s.strike = true,
                        "big" => s.size *= 1.2,
                        "small" => s.size /= 1.2,
                        // Pango 的上下標是縮小一級、升降約四分之一字級(近似)。
                        "sub" => {
                            s.rise -= s.size * 0.25;
                            s.size /= 1.2;
                        }
                        "sup" => {
                            s.rise += s.size * 0.4;
                            s.size /= 1.2;
                        }
                        "span" => s = apply_span(s, &attrs, dpi),
                        _ => {}
                    }
                    stack.push(s);
                }
            }
            '&' => {
                let end = m[i..].find(';')? + i;
                let name = &m[i + 1..end];
                let ch = match name {
                    "lt" => '<',
                    "gt" => '>',
                    "amp" => '&',
                    "quot" => '"',
                    "apos" => '\'',
                    n => {
                        let n = n.strip_prefix('#')?;
                        char::from_u32(n.strip_prefix('x').map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok())?)?
                    }
                };
                while it.peek().is_some_and(|(j, _)| *j <= end) {
                    it.next();
                }
                out.push((ch, top));
            }
            c => out.push((c, top)),
        }
    }
    (out.iter().map(|(c, _)| *c).eq(text.chars())).then_some(out)
}

/// 文字的每個字元與樣式:有有效的標記就依標記,否則全用基本樣式。
/// GIMP 的微調樣式對到 FreeType 的目標:slight = light,medium 與 full 在 cairo 裡都是 normal。
/// 路徑化(`outline_strokes`)不微調,留字型原曲線。
fn hinting(style: gimp_engine::TextHinting) -> Option<HintingOptions> {
    use gimp_engine::TextHinting as H;
    let mode = match style {
        H::None => return None,
        H::Slight => SmoothMode::Light,
        H::Medium | H::Full => SmoothMode::Normal,
    };
    Some(Target::Smooth { mode, symmetric_rendering: true, preserve_linear_metrics: true }.into())
}

fn styled_chars(params: &TextParams) -> Vec<(char, Style)> {
    let base = Style { bold: false, italic: false, underline: false, strike: false, size: params.size, color: None, rise: 0.0, spacing: 0.0 };
    params
        .markup
        .as_deref()
        .and_then(|m| parse_markup(m, base, params.dpi, &params.text))
        .unwrap_or_else(|| params.text.chars().map(|c| (c, base)).collect())
}

// ───────────────────────────── 字型 ─────────────────────────────

/// 主字型沒有的字(中日韓文字等)改用的字型:依序找第一個裝了的系統字型。GIMP 靠 Pango / fontconfig 的字型備援;這裡先試這份
/// 固定清單,清單也沒有的字再用 `face_with_char` 搜尋所有字型(一次排版最多多載入一個字型,不是逐字各用各的)。
fn fallback_face() -> Option<fontdb::ID> {
    static FALLBACK: OnceLock<Option<fontdb::ID>> = OnceLock::new();
    *FALLBACK.get_or_init(|| {
        let db = database();
        ["Microsoft JhengHei", "Microsoft YaHei", "Yu Gothic", "Meiryo", "Malgun Gothic", "PMingLiU", "SimSun", "Noto Sans CJK TC", "Noto Sans CJK SC", "Noto Sans CJK JP", "PingFang TC", "Hiragino Sans", "WenQuanYi Micro Hei", "Segoe UI Symbol"]
            .iter()
            .find_map(|name| db.query(&fontdb::Query { families: &[fontdb::Family::Name(name)], ..Default::default() }))
    })
}

/// 第一個有字元 `c` 的系統字型(沒有是 `None`);每個字元只搜尋一次。
fn face_with_char(c: char) -> Option<fontdb::ID> {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<char, Option<fontdb::ID>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(found) = cache.lock().unwrap().get(&c) {
        return *found;
    }
    let db = database();
    let found = db.faces().find_map(|info| {
        let has = db.with_face_data(info.id, |data, index| FontRef::from_index(data, index).ok().is_some_and(|f| f.charmap().map(c).is_some()))?;
        has.then_some(info.id)
    });
    cache.lock().unwrap().insert(c, found);
    found
}

fn variant(base: fontdb::ID, bold: bool, italic: bool) -> fontdb::ID {
    let db = database();
    let Some(info) = db.face(base) else { return base };
    if !bold && !italic {
        return base;
    }
    let Some((family, _)) = info.families.first() else { return base };
    let families = [fontdb::Family::Name(family)];
    let weight = if bold { fontdb::Weight::BOLD } else { info.weight };
    let style = if italic { fontdb::Style::Italic } else { info.style };
    db.query(&fontdb::Query { families: &families, weight, style, ..Default::default() }).unwrap_or(base)
}

/// 字型的個數:一般、粗、斜、粗斜,加上主字型沒有的字用的備援字型(`FALLBACK` 是固定清單的,`SEARCHED` 是搜尋所有字型找到的)。
const FACES: usize = 6;
const FALLBACK: usize = 4;
const SEARCHED: usize = 5;

/// 依序載入 `FACES` 個字型(沒用到的是 `None`),全部載入後呼叫 `f`。
fn with_fonts<R>(ids: [Option<fontdb::ID>; FACES], k: usize, fonts: Vec<Option<FontRef<'_>>>, f: &mut dyn FnMut(&[Option<FontRef<'_>>]) -> R) -> Option<R> {
    if k == FACES {
        return Some(f(&fonts));
    }
    match ids[k] {
        None => {
            let mut v = fonts;
            v.push(None);
            with_fonts(ids, k + 1, v, f)
        }
        Some(id) => database().with_face_data(id, |data, index| {
            let mut v: Vec<Option<FontRef<'_>>> = fonts;
            v.push(FontRef::from_index(data, index).ok());
            with_fonts(ids, k + 1, v, f)
        })?,
    }
}

/// 載入 `params` 用到的字型,呼叫 `f`;字型讀不到時是 `None`。
fn with_params_fonts<R>(params: &TextParams, chars: &[(char, Style)], f: &mut dyn FnMut(&[Option<FontRef<'_>>]) -> R) -> Option<R> {
    let base = find_face(&params.font)?;
    let mut used = [false; 4];
    used[0] = true;
    for (_, s) in chars {
        used[s.bold as usize + 2 * s.italic as usize] = true;
    }
    // 主字型(一般)缺的字:先用固定清單的備援字型,它也沒有的字再搜尋所有字型。
    let has = |id: fontdb::ID, c: char| database().with_face_data(id, |data, index| FontRef::from_index(data, index).ok().is_some_and(|f| f.charmap().map(c).is_some())).unwrap_or(false);
    let missing: Vec<char> = chars.iter().map(|(c, _)| *c).filter(|c| !c.is_control() && !has(base, *c)).collect();
    let fallback = (!missing.is_empty()).then(fallback_face).flatten().filter(|id| *id != base);
    let searched = missing.iter().find(|c| !fallback.is_some_and(|fb| has(fb, **c))).and_then(|c| face_with_char(*c));
    let ids = std::array::from_fn(|i| match i {
        FALLBACK => fallback,
        SEARCHED => searched.filter(|id| *id != base && Some(*id) != fallback),
        _ => used[i].then(|| variant(base, i & 1 == 1, i & 2 == 2)),
    });
    let fonts = with_fonts(ids, 0, Vec::new(), &mut |fonts| {
        // 一般字型一定要讀得到。
        fonts[0].is_some().then(|| f(fonts))
    })?;
    fonts
}

// ───────────────────────────── 排版 ─────────────────────────────

#[derive(Clone, Copy)]
struct Glyph {
    /// 直排時直立的字(`stands`)。
    upright: bool,
    /// 在 `text` 裡的字元序號(換行也算一個)。
    index: usize,
    gid: GlyphId,
    style: Style,
    face: usize,
    /// 行內位置(含縮排,不含對齊)與前進量(含字距)。
    x: f32,
    adv: f32,
    space: bool,
    /// 連字裡第一個字元以外的字元:不畫。
    hidden: bool,
    /// 塑形給的字形位移(組合記號靠它定位),向右、向上為正。
    off: (f32, f32),
    /// 雙向文字的嵌入層級(偶數由左到右,奇數由右到左)。
    level: u8,
}

struct Line {
    /// `[first, last)` 是這一行的字元;`wrapped` = 下一行接著同一段(`last` 同時是下一行的 `first`)。
    first: usize,
    last: usize,
    wrapped: bool,
    glyphs: Vec<Glyph>,
    /// 內容寬(含縮排,不含行尾空白)。
    width: f32,
    ascent: f32,
    height: f32,
    y: f32,
    /// 對齊造成的位移。
    dx: f32,
}

struct Layout {
    lines: Vec<Line>,
    /// 圖層的大小。
    size: (u32, u32),
    /// 文字相對圖層左上角的位移(外框的寬度)。
    border: f32,
}

/// 可以在這個字元後斷行:空白、連字號,以及 CJK(Pango 依 UAX #14,中日韓字元之間都能斷)。
fn break_after(c: char) -> bool {
    c == ' ' || c == '\t' || c == '-' || ('\u{2E80}'..='\u{9FFF}').contains(&c) || ('\u{AC00}'..='\u{D7AF}').contains(&c) || ('\u{F900}'..='\u{FAFF}').contains(&c) || ('\u{FF00}'..='\u{FFEF}').contains(&c)
}

/// 一行的字形(邏輯順序)依 UAX #9 的 L1、L2 排成由左到右的畫面順序:行尾的空白回到基準層級,再由最高層級往下,
/// 每遇到連續一段不低於該層級的字形就反轉。
fn visual_order(line: &[Glyph]) -> Vec<Glyph> {
    let mut v: Vec<Glyph> = line.to_vec();
    if v.iter().all(|g| g.level == 0) {
        return v;
    }
    for g in v.iter_mut().rev().take_while(|g| g.space) {
        g.level = 0;
    }
    let (max, min_odd) = (v.iter().map(|g| g.level).max().unwrap_or(0), v.iter().map(|g| g.level).filter(|l| l % 2 == 1).min().unwrap_or(1));
    for lvl in (min_odd..=max).rev() {
        let mut i = 0;
        while i < v.len() {
            if v[i].level >= lvl {
                let mut j = i;
                while j < v.len() && v[j].level >= lvl {
                    j += 1;
                }
                v[i..j].reverse();
                i = j;
            } else {
                i += 1;
            }
        }
    }
    v
}

/// 一段文字每個字元的雙向層級(UAX #9,基準方向由左到右,同 GIMP 預設);沒有由右到左的字元時全是 0。
fn bidi_levels(para: &[(char, Style)]) -> Vec<u8> {
    if !para.iter().any(|(c, _)| *c >= '\u{0590}' && matches!(unicode_bidi::bidi_class(*c), unicode_bidi::BidiClass::R | unicode_bidi::BidiClass::AL | unicode_bidi::BidiClass::AN)) {
        return vec![0; para.len()];
    }
    let text: String = para.iter().map(|(c, _)| *c).collect();
    let info = unicode_bidi::BidiInfo::new(&text, Some(unicode_bidi::Level::ltr()));
    let mut out = Vec::with_capacity(para.len());
    let mut at = 0;
    for (c, _) in para {
        out.push(info.levels.get(at).map_or(0, |l| l.number()));
        at += c.len_utf8();
    }
    out
}

/// 一段文字的字形(邏輯順序,每個字元一個):同字型、同字級、同方向的連續字元一起塑形(見檔頭「塑形」);塑形失敗的字元退回查字元表。
fn shape_paragraph(fonts: &[Option<FontRef<'_>>], params: &TextParams, para: &[(char, Style)], levels: &[u8], para_first: usize, face_of: &dyn Fn(&(char, Style)) -> usize) -> Vec<Glyph> {
    let font = |i: usize| fonts[i].as_ref().expect("the regular face is always loaded");
    let single = |k: usize| {
        let (ch, style) = &para[k];
        let face = face_of(&para[k]);
        let f = font(face);
        let gid = f.charmap().map(*ch).unwrap_or_default();
        let adv = if *ch == '\r' { 0.0 } else { f.glyph_metrics(FontSize::new(style.size), LocationRef::default()).advance_width(gid).unwrap_or(0.0) + params.letter_spacing + style.spacing };
        Glyph { index: para_first + k, gid, style: *style, face, x: 0.0, adv, space: *ch == ' ' || *ch == '\t', hidden: false, off: (0.0, 0.0), level: levels[k], upright: false }
    };
    let mut out: Vec<Glyph> = Vec::with_capacity(para.len());
    let mut start = 0;
    while start < para.len() {
        let (face, size, level) = (face_of(&para[start]), para[start].1.size, levels[start]);
        let mut end = start + 1;
        while end < para.len() && face_of(&para[end]) == face && para[end].1.size == size && levels[end] % 2 == level % 2 {
            end += 1;
        }
        let rtl = level % 2 == 1;
        let run = &para[start..end];
        let f = font(face);
        let text: String = run.iter().map(|(c, _)| *c).collect();
        // 每個字元在 `text` 裡的位元組位置,叢集編號是它。
        let offsets: Vec<usize> = run.iter().scan(0, |o, (c, _)| { let at = *o; *o += c.len_utf8(); Some(at) }).collect();
        let upem = f.metrics(FontSize::unscaled(), LocationRef::default()).units_per_em.max(1) as f32;
        let data = harfrust::ShaperData::new(f);
        let shaper = data.shaper(f).build();
        let mut buf = harfrust::UnicodeBuffer::new();
        buf.push_str(&text);
        if let Ok(language) = params.language.parse() {
            buf.set_language(language);
        }
        buf.guess_segment_properties();
        buf.set_direction(if rtl { harfrust::Direction::RightToLeft } else { harfrust::Direction::LeftToRight });
        let features: Vec<harfrust::Feature> = if params.letter_spacing != 0.0 || para[start].1.spacing != 0.0 {
            [b"liga", b"clig"].iter().map(|t| harfrust::Feature::new(harfrust::Tag::new(t), 0, ..)).collect()
        } else {
            Vec::new()
        };
        let shaped = shaper.shape(buf, harfrust::ShapeOptions::new().features(&features));
        let (infos, pos) = (shaped.glyph_infos(), shaped.glyph_positions());
        let scale = size / upem;
        // 叢集的邊界(由小到大):由右到左時字形的順序是反的,字元範圍要靠邊界找。
        let mut bounds: Vec<usize> = infos.iter().map(|g| g.cluster as usize).collect();
        bounds.sort_unstable();
        bounds.dedup();
        // 這一段的字形,以第一個字元排序後接到 `out`(邏輯順序)。
        let mut groups: Vec<(usize, Vec<Glyph>)> = Vec::new();
        let mut i = 0;
        while i < infos.len() {
            let cluster = infos[i].cluster as usize;
            let mut j = i + 1;
            while j < infos.len() && infos[j].cluster as usize == cluster {
                j += 1;
            }
            let first = offsets.partition_point(|&o| o < cluster);
            // 這個叢集涵蓋的字元:到下一個更大的叢集(沒有就到結尾)之前。
            let next = bounds.iter().find(|&&b| b > cluster).copied().unwrap_or(text.len());
            let last = offsets.partition_point(|&o| o < next);
            let (chars, glyphs) = (last - first, j - i);
            if offsets.get(first) != Some(&cluster) || chars == 0 {
                i = j;
                continue;
            }
            let mut g: Vec<Glyph> = Vec::with_capacity(chars);
            if glyphs == chars {
                // RTL 時同一叢集內的字形是反的:第 n 個字元對應倒數第 n 個字形。
                for n in 0..chars {
                    let k = start + first + n;
                    let at = if rtl { i + chars - 1 - n } else { i + n };
                    let (ch, style) = &para[k];
                    let adv = if *ch == '\r' { 0.0 } else { pos[at].x_advance as f32 * scale + params.letter_spacing + style.spacing };
                    g.push(Glyph { index: para_first + k, gid: skrifa::GlyphId::new(infos[at].glyph_id), style: *style, face, x: 0.0, adv, space: *ch == ' ' || *ch == '\t', hidden: false, off: (pos[at].x_offset as f32 * scale, pos[at].y_offset as f32 * scale), level: levels[k], upright: false });
                }
            } else if glyphs == 1 {
                // 連字:第一個字元畫整個字形,其餘不畫。
                let adv: f32 = pos[i].x_advance as f32 * scale + params.letter_spacing + para[start + first].1.spacing;
                for n in 0..chars {
                    let k = start + first + n;
                    let (ch, style) = &para[k];
                    g.push(Glyph { index: para_first + k, gid: skrifa::GlyphId::new(infos[i].glyph_id), style: *style, face, x: 0.0, adv: if n == 0 { adv } else { 0.0 }, space: *ch == ' ' || *ch == '\t', hidden: n > 0, off: (0.0, 0.0), level: levels[k], upright: false });
                }
            } else {
                g.extend((first..last).map(|k| single(start + k)));
            }
            groups.push((first, g));
            i = j;
        }
        groups.sort_by_key(|(first, _)| *first);
        out.extend(groups.into_iter().flat_map(|(_, g)| g));
        start = end;
    }
    out
}

/// 直排:版面照水平排好後整個轉 90°(`gimptextlayout-render.c`;順時針 = 由右到左)。`w` × `h` 是水平版面的大小。
#[derive(Clone, Copy)]
struct Turn {
    cw: bool,
    w: f32,
    h: f32,
}

impl Turn {
    fn of(params: &TextParams, size: (u32, u32)) -> Option<Turn> {
        let cw = matches!(params.direction, TextDirection::TtbRtl | TextDirection::TtbRtlUpright);
        params.direction.is_vertical().then_some(Turn { cw, w: size.0 as f32, h: size.1 as f32 })
    }

    fn point(self, (x, y): (f32, f32)) -> (f32, f32) {
        if self.cw { (self.h - y, x) } else { (y, self.w - x) }
    }

    fn back(self, (x, y): (f32, f32)) -> (f32, f32) {
        if self.cw { (y, self.h - x) } else { (self.w - y, x) }
    }

    /// 直立的字形:以格子中心先反向轉 90°,整個版面轉完就是正的。
    fn stand(self, (x, y): (f32, f32), c: (f32, f32)) -> (f32, f32) {
        if self.cw { (c.0 + (y - c.1), c.1 - (x - c.0)) } else { (c.0 - (y - c.1), c.1 + (x - c.0)) }
    }
}

/// 中日韓等直排時本來就直立的文字(東亞寬字元)。
fn is_east_asian(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x11FF | 0x2E80..=0xA4CF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFF)
}

fn stands(direction: TextDirection, c: char) -> bool {
    match direction {
        TextDirection::Horizontal => false,
        TextDirection::TtbRtlUpright | TextDirection::TtbLtrUpright => true,
        TextDirection::TtbRtl | TextDirection::TtbLtr => is_east_asian(c),
    }
}

fn layout(fonts: &[Option<FontRef<'_>>], params: &TextParams, chars: &[(char, Style)]) -> Result<Layout> {
    let bad = |reason: &str| EngineError::InvalidArgument { name: "text".into(), reason: reason.into() };
    let face_of = |c: &(char, Style)| {
        let s = &c.1;
        let i = s.bold as usize + 2 * s.italic as usize;
        let i = if fonts[i].is_some() { i } else { 0 };
        // 主字型沒有這個字,備援字型有:用備援字型。
        let lacks = |f: &Option<FontRef<'_>>| f.as_ref().is_none_or(|f| f.charmap().map(c.0).is_none());
        if c.0.is_control() || !lacks(&fonts[i]) {
            i
        } else if !lacks(&fonts[FALLBACK]) {
            FALLBACK
        } else if !lacks(&fonts[SEARCHED]) {
            SEARCHED
        } else {
            i
        }
    };
    let font = |i: usize| fonts[i].as_ref().expect("the regular face is always loaded");
    let metrics_of = |face: usize, size: f32| font(face).metrics(FontSize::new(size), LocationRef::default());
    // 直排時框的寬高對調:排版的行寬是框的高。
    let box_size = params.box_size.map(|(w, h)| if params.direction.is_vertical() { (h, w) } else { (w, h) });
    let wrap = box_size.map(|b| b.0);
    let mut lines: Vec<Line> = Vec::new();
    let mut para_first = 0usize;
    for para in chars.split(|(c, _)| *c == '\n') {
        let n = para.len();
        // 每個字元的字形與前進量。
        let levels = bidi_levels(para);
        let mut glyphs = shape_paragraph(fonts, params, para, &levels, para_first, &face_of);
        // 直立的字沿行前進的是字高,不是字寬。
        for (g, (c, _)) in glyphs.iter_mut().zip(para) {
            if stands(params.direction, *c) && *c != '\r' {
                g.upright = true;
                let m = metrics_of(g.face, g.style.size);
                g.adv = m.ascent - m.descent + params.letter_spacing + g.style.spacing;
                g.off = (0.0, 0.0);
            }
        }
        let mut start = 0usize;
        let mut first_line = true;
        loop {
            // `pango_layout_set_indent`:負值是凸排(第一行以外的行往右)。
            let x0 = if first_line == (params.indent > 0.0) { params.indent.abs() } else { 0.0 };
            let avail = wrap.map(|w| w - x0);
            // 往右累積,找出這一行到哪裡為止。
            let (mut x, mut i, mut last_break) = (0.0f32, start, None::<usize>);
            let mut end = n;
            while i < n {
                let a = glyphs[i].adv;
                if glyphs[i].space {
                    // 空白可以掛在行尾,不算超出。
                    x += a;
                    i += 1;
                    last_break = Some(i);
                    continue;
                }
                if avail.is_some_and(|w| x + a > w + 1e-3) && i > start {
                    end = last_break.filter(|b| *b > start).unwrap_or(i);
                    break;
                }
                x += a;
                i += 1;
                if break_after(para[i - 1].0) {
                    last_break = Some(i);
                }
            }
            let wrapped = end < n;
            let mut line_glyphs: Vec<Glyph> = Vec::with_capacity(end - start);
            let mut pen = x0;
            for g in visual_order(&glyphs[start..end]) {
                line_glyphs.push(Glyph { x: pen, ..g });
                pen += g.adv;
            }
            let trailing: f32 = line_glyphs.iter().rev().take_while(|g| g.space).map(|g| g.adv).sum();
            let (mut ascent, mut descent, mut leading) = (f32::MIN, f32::MAX, 0.0f32);
            for g in &line_glyphs {
                let m = metrics_of(g.face, g.style.size);
                ascent = ascent.max(m.ascent);
                descent = descent.min(m.descent);
                leading = leading.max(m.leading);
            }
            if line_glyphs.is_empty() {
                let m = metrics_of(0, params.size);
                (ascent, descent, leading) = (m.ascent, m.descent, m.leading);
            }
            lines.push(Line {
                first: para_first + start,
                last: para_first + end,
                wrapped,
                glyphs: line_glyphs,
                width: pen - trailing,
                ascent,
                height: ascent - descent + leading + params.line_spacing,
                y: 0.0,
                dx: 0.0,
            });
            if !wrapped {
                break;
            }
            start = end;
            first_line = false;
        }
        para_first += n + 1;
    }
    // 垂直位置與圖層大小。
    let mut y = 0.0;
    for l in &mut lines {
        l.y = y;
        y += l.height;
    }
    let o = &params.outline;
    let border = if o.mode != TextOutlineMode::None && o.direction != TextOutlineDirection::Inner { o.width.max(0.0) } else { 0.0 };
    let widest = lines.iter().map(|l| l.width).fold(0.0, f32::max);
    let (align_w, size) = match box_size {
        Some((w, h)) => (w, (w.ceil().max(1.0), h.ceil().max(1.0))),
        None => (widest.ceil().max(1.0), ((widest.ceil() + 2.0 * border).max(1.0), (y.ceil() + 2.0 * border).max(1.0))),
    };
    if size.0 * size.1 > 64_000_000.0 {
        return Err(bad("the text is too large"));
    }
    for l in &mut lines {
        l.dx = match params.justify {
            TextJustify::Right => align_w - l.width,
            TextJustify::Center => (align_w - l.width) / 2.0,
            TextJustify::Left | TextJustify::Fill => 0.0,
        };
        // Fill:折了行的行把多出來的寬度平均分給行內的空白(最後一行與動態框不動)。
        if params.justify == TextJustify::Fill && l.wrapped && box_size.is_some() {
            let content = l.glyphs.iter().rposition(|g| !g.space).map_or(0, |p| p + 1);
            let gaps = l.glyphs[..content].iter().filter(|g| g.space).count();
            let extra = align_w - l.width;
            if gaps > 0 && extra > 0.0 {
                let mut seen = 0;
                for g in &mut l.glyphs[..content] {
                    g.x += extra * seen as f32 / gaps as f32;
                    if g.space {
                        seen += 1;
                    }
                }
                for g in &mut l.glyphs[content..] {
                    g.x += extra;
                }
            }
        }
    }
    Ok(Layout { lines, size: (size.0 as u32, size.1 as u32), border })
}

// ───────────────────────────── 點陣化 ─────────────────────────────

/// 一組輪廓(閉合的折線)。
type Contours = Vec<Vec<(f32, f32)>>;

fn fill_accum(w: usize, h: usize, contours: &Contours) -> Accum {
    let mut acc = Accum::new(w, h);
    for c in contours {
        for i in 0..c.len() {
            acc.line(c[i], c[(i + 1) % c.len()]);
        }
    }
    acc
}

fn polygon_area(p: &[(f32, f32)]) -> f32 {
    (0..p.len()).map(|i| p[i].0 * p[(i + 1) % p.len()].1 - p[(i + 1) % p.len()].0 * p[i].1).sum::<f32>() / 2.0
}

/// 加一個多邊形,方向一律取正,重疊的筆劃才會相加而不是抵消。
fn add_polygon(acc: &mut Accum, mut p: Vec<(f32, f32)>) {
    if polygon_area(&p) < 0.0 {
        p.reverse();
    }
    for i in 0..p.len() {
        acc.line(p[i], p[(i + 1) % p.len()]);
    }
}

/// 沿輪廓描線:寬 `2 * half`(`half` 是離邊緣的距離),轉角依 `join`。每一段是一個矩形,每個轉角補一個多邊形
/// (`gimptextlayer.c` 以 cairo 描 `2 * outline_width` 的線)。有虛線時先把輪廓切成一段段開放的線,線頭依 `cap`
/// (`gimp_text_layer_set_dash_info`:樣式長度是 `max(outline_width, 1)` 的倍數,`outline-dash-offset` 同樣乘上它)。
fn stroke_accum(w: usize, h: usize, contours: &Contours, o: &TextOutline) -> Accum {
    let mut acc = Accum::new(w, h);
    let unit = o.width.max(1.0);
    let pattern: Vec<f32> = o.dash_pattern().iter().map(|d| d * unit).collect();
    for c in contours {
        // 去掉重複點。
        let mut pts: Vec<(f32, f32)> = Vec::with_capacity(c.len());
        for &p in c {
            if pts.last().is_none_or(|q| (q.0 - p.0).abs() > 1e-4 || (q.1 - p.1).abs() > 1e-4) {
                pts.push(p);
            }
        }
        if pts.len() > 1 && pts[0] == *pts.last().expect("non-empty") {
            pts.pop();
        }
        if pts.len() < 2 {
            continue;
        }
        if pattern.len() < 2 {
            stroke_path(&mut acc, &pts, true, o);
        } else {
            for piece in dash_path(&pts, &pattern, o.dash_offset * unit) {
                stroke_path(&mut acc, &piece, false, o);
            }
        }
    }
    acc
}

/// 把封閉的折線 `pts` 依虛線樣式切成開放的線段(樣式從起點開始,`offset` 是先跳過的長度;cairo 的 `cairo_set_dash`)。
fn dash_path(pts: &[(f32, f32)], pattern: &[f32], offset: f32) -> Vec<Vec<(f32, f32)>> {
    let total: f32 = pattern.iter().sum();
    if total <= 1e-6 {
        return vec![];
    }
    // 起點落在樣式的哪一格、該格還剩多少。
    let mut at = offset.rem_euclid(total);
    let mut idx = 0;
    while at >= pattern[idx] {
        at -= pattern[idx];
        idx = (idx + 1) % pattern.len();
    }
    let mut left = pattern[idx] - at;
    let mut pieces = Vec::new();
    let mut cur: Vec<(f32, f32)> = if idx % 2 == 0 { vec![pts[0]] } else { vec![] };
    let n = pts.len();
    for i in 0..n {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let mut pos = 0.0;
        while len - pos > left {
            pos += left;
            let t = pos / len;
            let p = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            if idx % 2 == 0 {
                cur.push(p);
                pieces.push(std::mem::take(&mut cur));
            } else {
                cur = vec![p];
            }
            idx = (idx + 1) % pattern.len();
            left = pattern[idx];
        }
        left -= len - pos;
        if idx % 2 == 0 {
            cur.push(b);
        }
    }
    if cur.len() > 1 {
        pieces.push(cur);
    }
    // 長度為 0 的線(點)也畫:cairo 在圓或方頭時畫出一個點。
    pieces
}

/// 描一條折線:封閉的每個轉角補 `join`;開放的兩端補 `cap`。
fn stroke_path(acc: &mut Accum, pts: &[(f32, f32)], closed: bool, o: &TextOutline) {
    let (half, join, miter_limit) = (o.width, o.join, o.miter_limit);
    let normal = |d: (f32, f32)| (-d.1, d.0);
    let n = pts.len();
    let segs = if closed { n } else { n - 1 };
    let dir = |i: usize| {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        let l = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt().max(1e-9);
        ((b.0 - a.0) / l, (b.1 - a.1) / l)
    };
    for i in 0..segs {
        let (a, b, d) = (pts[i], pts[(i + 1) % n], dir(i));
        let nm = normal(d);
        let off = |p: (f32, f32), s: f32| (p.0 + nm.0 * half * s, p.1 + nm.1 * half * s);
        add_polygon(acc, vec![off(a, 1.0), off(b, 1.0), off(b, -1.0), off(a, -1.0)]);
        // 轉角:在 `b` 接上下一段(開放的線最後一段沒有下一段)。
        if !closed && i + 1 == segs {
            continue;
        }
        let d1 = dir((i + 1) % n);
        let cross = d.0 * d1.1 - d.1 * d1.0;
        let dot = d.0 * d1.0 + d.1 * d1.1;
        if cross.abs() < 1e-5 && dot > 0.0 {
            continue;
        }
        // 轉向的另一側是外側。
        let side = if cross > 0.0 { -1.0 } else { 1.0 };
        let (n0, n1) = (normal(d), normal(d1));
        let p0 = (b.0 + n0.0 * half * side, b.1 + n0.1 * half * side);
        let p1 = (b.0 + n1.0 * half * side, b.1 + n1.1 * half * side);
        match join {
            TextJoin::Round => add_polygon(acc, circle_at(b, half)),
            TextJoin::Miter | TextJoin::Bevel => {
                let mut poly = vec![b, p0, p1];
                // 斜接:尖角長度比不超過上限才補尖角,否則削平(cairo 的 miter limit)。
                let cos_half = ((1.0 + dot) / 2.0).max(0.0).sqrt();
                if join == TextJoin::Miter && cos_half > 1e-6 && 1.0 / cos_half <= miter_limit {
                    let (u0, u1) = ((p0.0 - b.0) / half, (p0.1 - b.1) / half);
                    let (v0, v1) = ((p1.0 - b.0) / half, (p1.1 - b.1) / half);
                    let k = half / (1.0 + u0 * v0 + u1 * v1);
                    poly = vec![b, p0, (b.0 + (u0 + v0) * k, b.1 + (u1 + v1) * k), p1];
                }
                add_polygon(acc, poly);
            }
        }
    }
    if !closed {
        for (end, d) in [(pts[0], {
            let d = dir(0);
            (-d.0, -d.1)
        }), (pts[n - 1], dir(n - 2))] {
            match o.cap {
                TextCap::Butt => {}
                TextCap::Round => add_polygon(acc, circle_at(end, half)),
                TextCap::Square => {
                    let nm = normal(d);
                    let q = |s: f32, t: f32| (end.0 + d.0 * half * t + nm.0 * half * s, end.1 + d.1 * half * t + nm.1 * half * s);
                    add_polygon(acc, vec![q(1.0, 0.0), q(1.0, 1.0), q(-1.0, 1.0), q(-1.0, 0.0)]);
                }
            }
        }
    }
}

fn circle_at(c: (f32, f32), r: f32) -> Vec<(f32, f32)> {
    (0..12)
        .map(|k| {
            let t = k as f32 / 12.0 * std::f32::consts::TAU;
            (c.0 + r * t.cos(), c.1 + r * t.sin())
        })
        .collect()
}

/// 兩個覆蓋率的聯集。
fn union(a: &[u8], b: &[u8]) -> Vec<u8> {
    a.iter().zip(b).map(|(&a, &b)| (255 - (255 - a as u32) * (255 - b as u32) / 255) as u8).collect()
}

/// 排版並畫出 `params.text`。文字是空的、字型讀不到或大小為 0 時是錯誤。
pub fn render(params: &TextParams) -> Result<Rendered> {
    let p = padding_of(params);
    if p == 0 {
        return render_inner(params);
    }
    let r = render_inner(&unpadded(params, p))?;
    // 文字畫在內距之內:每組覆蓋率放進加大兩邊內距的空白畫布。
    let (w, h) = (r.size.w as usize, r.size.h as usize);
    let (nw, nh) = (w + 2 * p as usize, h + 2 * p as usize);
    let planes = r
        .planes
        .into_iter()
        .map(|pl| {
            let mut cov = vec![0u8; nw * nh];
            for y in 0..h {
                let dst = (y + p as usize) * nw + p as usize;
                cov[dst..dst + w].copy_from_slice(&pl.coverage[y * w..(y + 1) * w]);
            }
            Plane { color: pl.color, coverage: cov }
        })
        .collect();
    Ok(Rendered { size: Size { w: nw as u32, h: nh as u32 }, planes })
}

/// 記下字形的貝茲曲線(`Command::TextToPath`):二次曲線升成三次,關閉時末點與起點相同就合併成一個錨點。
struct PathPen<'a> {
    out: &'a mut Vec<gimp_engine::PathStroke>,
    origin: (f32, f32),
}

impl PathPen<'_> {
    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        (self.origin.0 + x, self.origin.1 - y)
    }
    fn nodes(&mut self) -> Option<&mut Vec<gimp_engine::PathNode>> {
        self.out.last_mut().map(|s| &mut s.nodes)
    }
    /// 從目前的最後一個錨點畫三次曲線到 `p1`。
    fn cubic(&mut self, c0: (f32, f32), c1: (f32, f32), p1: (f32, f32)) {
        if let Some(nodes) = self.nodes() {
            if let Some(last) = nodes.last_mut() {
                last.handle_out = c0;
            }
            nodes.push(gimp_engine::PathNode { pos: p1, handle_in: c1, handle_out: p1 });
        }
    }
}

impl OutlinePen for PathPen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.map(x, y);
        self.out.push(gimp_engine::PathStroke { nodes: vec![gimp_engine::PathNode::corner(p)], closed: false });
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.map(x, y);
        if let Some(nodes) = self.nodes() {
            nodes.push(gimp_engine::PathNode::corner(p));
        }
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (c, p1) = (self.map(cx0, cy0), self.map(x, y));
        let Some(p0) = self.nodes().and_then(|n| n.last().map(|l| l.pos)) else { return };
        let third = |a: (f32, f32), b: (f32, f32)| (a.0 + 2.0 / 3.0 * (b.0 - a.0), a.1 + 2.0 / 3.0 * (b.1 - a.1));
        self.cubic(third(p0, c), third(p1, c), p1);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (c0, c1, p1) = (self.map(cx0, cy0), self.map(cx1, cy1), self.map(x, y));
        self.cubic(c0, c1, p1);
    }
    fn close(&mut self) {
        let Some(s) = self.out.last_mut() else { return };
        s.closed = true;
        // 最後一段曲線回到起點:併成起點的 handle_in。
        if s.nodes.len() > 1 && s.nodes.last().map(|n| n.pos) == s.nodes.first().map(|n| n.pos) {
            let last = s.nodes.pop().expect("checked");
            s.nodes[0].handle_in = last.handle_in;
        }
    }
}

fn map_nodes(strokes: &mut [gimp_engine::PathStroke], f: impl Fn((f32, f32)) -> (f32, f32)) {
    for n in strokes.iter_mut().flat_map(|s| &mut s.nodes) {
        for q in [&mut n.pos, &mut n.handle_in, &mut n.handle_out] {
            *q = f(*q);
        }
    }
}

/// 文字圖層的字形輪廓(含底線與刪除線的矩形)成貝茲筆劃,圖層座標(`Command::TextToPath`)。
/// GIMP(`text-vectors.c`)取 Pango 版面的 cairo 路徑,排版與這裡的引擎相同(見檔頭),曲線是字型的原曲線,不是攤平的折線。
pub fn outline_strokes(params: &TextParams) -> Result<Vec<gimp_engine::PathStroke>> {
    let bad = |reason: &str| EngineError::InvalidArgument { name: "text".into(), reason: reason.into() };
    if params.text.trim().is_empty() {
        return Err(bad("the text is empty"));
    }
    let p = padding_of(params);
    let params = &if p > 0 { unpadded(params, p) } else { params.clone() };
    let chars = styled_chars(params);
    let strokes = with_params_fonts(params, &chars, &mut |fonts| -> Result<Vec<gimp_engine::PathStroke>> {
        let lay = layout(fonts, params, &chars)?;
        let mut out = Vec::new();
        for l in &lay.lines {
            let baseline = lay.border + l.y + l.ascent;
            for g in &l.glyphs {
                let font = fonts[g.face].as_ref().expect("loaded");
                let origin = (lay.border + l.dx + g.x + g.off.0, baseline - g.style.rise - g.off.1);
                if let Some(outline) = font.outline_glyphs().get(g.gid).filter(|_| !g.hidden) {
                    let (from, stood) = (out.len(), upright_cell(font, g, origin, Turn::of(params, lay.size)));
                    let mut pen = PathPen { out: &mut out, origin: stood.map_or(origin, |s| s.0) };
                    let _ = outline.draw(DrawSettings::unhinted(FontSize::new(g.style.size), LocationRef::default()), &mut pen);
                    if let Some((_, center, turn)) = stood {
                        map_nodes(&mut out[from..], |p| turn.stand(p, center));
                    }
                }
                let m = font.metrics(FontSize::new(g.style.size), LocationRef::default());
                let mut bar = |d: Option<skrifa::metrics::Decoration>| {
                    if let Some(d) = d {
                        let (y0, y1) = (origin.1 - d.offset, origin.1 - d.offset + d.thickness.max(1.0));
                        let nodes = [(origin.0, y0), (origin.0 + g.adv, y0), (origin.0 + g.adv, y1), (origin.0, y1)].map(gimp_engine::PathNode::corner).to_vec();
                        out.push(gimp_engine::PathStroke { nodes, closed: true });
                    }
                };
                if g.style.underline {
                    bar(m.underline);
                }
                if g.style.strike {
                    bar(m.strikeout);
                }
            }
        }
        if let Some(turn) = Turn::of(params, lay.size) {
            map_nodes(&mut out, |p| turn.point(p));
        }
        Ok(out)
    })
    .ok_or_else(|| bad("the font cannot be read"))??;
    // 內距把文字推進去(`render` 的畫布也多了內距)。
    Ok(strokes
        .into_iter()
        .map(|mut s| {
            for n in &mut s.nodes {
                for q in [&mut n.pos, &mut n.handle_in, &mut n.handle_out] {
                    *q = (q.0 + p as f32, q.1 + p as f32);
                }
            }
            s
        })
        .collect())
}

/// 把畫好的覆蓋率轉成直排。
fn turned(r: Rendered, turn: Option<Turn>) -> Rendered {
    let Some(turn) = turn else { return r };
    let (w, h) = (r.size.w as usize, r.size.h as usize);
    let planes = r
        .planes
        .into_iter()
        .map(|p| {
            let mut coverage = vec![0u8; p.coverage.len()];
            for y in 0..h {
                for x in 0..w {
                    let (tx, ty) = if turn.cw { (h - 1 - y, x) } else { (y, w - 1 - x) };
                    coverage[ty * h + tx] = p.coverage[y * w + x];
                }
            }
            Plane { color: p.color, coverage }
        })
        .collect();
    Rendered { size: Size { w: r.size.h, h: r.size.w }, planes }
}

/// 內距取整數像素(圖層是整數像素),負值與非數字當 0。
fn padding_of(params: &TextParams) -> u32 {
    if params.padding.is_finite() { params.padding.max(0.0).round().min(4096.0) as u32 } else { 0 }
}

/// 去掉內距的參數:固定框縮掉兩邊內距(至少留 1 像素),文字照這個排。
fn unpadded(params: &TextParams, p: u32) -> TextParams {
    let p2 = 2.0 * p as f32;
    TextParams { padding: 0.0, box_size: params.box_size.map(|(w, h)| ((w - p2).max(1.0), (h - p2).max(1.0))), ..params.clone() }
}

/// 直立字形畫在哪裡:`(原點, 格子中心, 轉向)`;格子是沿行寬 `adv`、從 ascent 到 descent。
fn upright_cell(font: &FontRef<'_>, g: &Glyph, origin: (f32, f32), turn: Option<Turn>) -> Option<((f32, f32), (f32, f32), Turn)> {
    let turn = turn.filter(|_| g.upright)?;
    let size = FontSize::new(g.style.size);
    let m = font.metrics(size, LocationRef::default());
    let width = font.glyph_metrics(size, LocationRef::default()).advance_width(g.gid).unwrap_or(g.adv);
    let center = (origin.0 + g.adv / 2.0, origin.1 - (m.ascent + m.descent) / 2.0);
    Some(((origin.0 + (g.adv - width) / 2.0, origin.1), center, turn))
}

fn render_inner(params: &TextParams) -> Result<Rendered> {
    let bad = |reason: &str| EngineError::InvalidArgument { name: "text".into(), reason: reason.into() };
    if params.text.trim().is_empty() {
        return Err(bad("the text is empty"));
    }
    if !(params.size > 0.0 && params.size <= 8192.0) {
        return Err(bad("the font size is out of range"));
    }
    if params.box_size.is_some_and(|(w, h)| !(w >= 1.0 && h >= 1.0)) {
        return Err(bad("the text box is too small"));
    }
    let chars = styled_chars(params);
    with_params_fonts(params, &chars, &mut |fonts| -> Result<Rendered> {
        let lay = layout(fonts, params, &chars)?;
        let (w, h) = (lay.size.0 as usize, lay.size.1 as usize);
        // 每種顏色一組輪廓(依出現順序;`None` = 文字圖層的顏色),裝飾線(底線、刪除線)另外收。
        let mut groups: Vec<(Option<[u32; 4]>, Option<Rgba>, Contours)> = Vec::new();
        let mut deco: Contours = Vec::new();
        for l in &lay.lines {
            let baseline = lay.border + l.y + l.ascent;
            for g in &l.glyphs {
                let font = fonts[g.face].as_ref().expect("loaded");
                let key = g.style.color.map(|c| [c.r.to_bits(), c.g.to_bits(), c.b.to_bits(), c.a.to_bits()]);
                let at = match groups.iter().position(|(k, _, _)| *k == key) {
                    Some(p) => p,
                    None => {
                        groups.push((key, g.style.color, Vec::new()));
                        groups.len() - 1
                    }
                };
                let origin = (lay.border + l.dx + g.x + g.off.0, baseline - g.style.rise - g.off.1);
                if let Some(outline) = font.outline_glyphs().get(g.gid).filter(|_| !g.hidden) {
                    let (from, stood) = (groups[at].2.len(), upright_cell(font, g, origin, Turn::of(params, lay.size)));
                    let mut pen = Pen { out: &mut groups[at].2, origin: stood.map_or(origin, |s| s.0), start: (0.0, 0.0), at: (0.0, 0.0) };
                    // 輪廓以像素大小取得(skrifa 已縮放)。微調失敗(字型的指令有問題)時退回不微調。
                    let hinted = hinting(params.hinting).and_then(|options| HintingInstance::new(&font.outline_glyphs(), FontSize::new(g.style.size), LocationRef::default(), options).ok());
                    let settings = match &hinted {
                        Some(h) => DrawSettings::hinted(h, false),
                        None => DrawSettings::unhinted(FontSize::new(g.style.size), LocationRef::default()),
                    };
                    let _ = outline.draw(settings, &mut pen);
                    if let Some((_, center, turn)) = stood {
                        for p in groups[at].2[from..].iter_mut().flatten() {
                            *p = turn.stand(*p, center);
                        }
                    }
                }
                let m = font.metrics(FontSize::new(g.style.size), LocationRef::default());
                let mut bar = |d: Option<skrifa::metrics::Decoration>| {
                    if let Some(d) = d {
                        let (y0, y1) = (origin.1 - d.offset, origin.1 - d.offset + d.thickness.max(1.0));
                        deco.push(vec![(origin.0, y0), (origin.0 + g.adv, y0), (origin.0 + g.adv, y1), (origin.0, y1)]);
                    }
                };
                if g.style.underline {
                    bar(m.underline);
                }
                if g.style.strike {
                    bar(m.strikeout);
                }
            }
        }
        // 預設顏色的組永遠在最前面(沒有字時也有一個空的)。
        if let Some(p) = groups.iter().position(|(k, _, _)| k.is_none()) {
            groups.swap(0, p);
        } else {
            groups.insert(0, (None, None, Vec::new()));
        }
        let mut fills: Vec<Plane> = groups
            .iter()
            .map(|(_, color, contours)| Plane { color: *color, coverage: fill_accum(w, h, contours).coverage(params.antialias) })
            .collect();
        // 裝飾線併進文字顏色那組(不同色的字有線時近似成文字顏色)。
        if !deco.is_empty() {
            let d = fill_accum(w, h, &deco).coverage(params.antialias);
            fills[0].coverage = union(&fills[0].coverage, &d);
        }
        let o = &params.outline;
        let turn = Turn::of(params, lay.size);
        if o.mode == TextOutlineMode::None || o.width <= 0.0 {
            return Ok(turned(Rendered { size: Size { w: lay.size.0, h: lay.size.1 }, planes: fills }, turn));
        }
        let all: Contours = groups.iter().flat_map(|g| g.2.iter().cloned()).chain(deco.iter().cloned()).collect();
        let stroke = stroke_accum(w, h, &all, o).coverage(o.antialias);
        let ink = fills.iter().skip(1).fold(fills[0].coverage.clone(), |a, p| union(&a, &p.coverage));
        let mul = |s: &[u8], f: &dyn Fn(u8) -> u32| -> Vec<u8> { s.iter().zip(&ink).map(|(&s, &i)| (s as u32 * f(i) / 255) as u8).collect() };
        let color = Rgba { a: 1.0, ..o.color };
        // `gimp_text_layer_render_layout`:內側 = 描線裁在字形裡;外側 = 描線蓋掉字形內部(只描邊時)或字形畫在描線上面。
        let (stroke_cov, under) = match o.direction {
            TextOutlineDirection::Inner => (mul(&stroke, &|f| f as u32), false),
            TextOutlineDirection::Centered => (stroke, false),
            TextOutlineDirection::Outer if o.mode == TextOutlineMode::StrokeOnly => (mul(&stroke, &|f| 255 - f as u32), false),
            TextOutlineDirection::Outer => (stroke, true),
        };
        // `outline-antialias` 關閉:整張描線平面二值化(cairo 的 ANTIALIAS_NONE)。
        let stroke_cov = if o.antialias { stroke_cov } else { stroke_cov.into_iter().map(|c| if c >= 128 { 255 } else { 0 }).collect() };
        let stroke_plane = Plane { color: Some(color), coverage: stroke_cov };
        let planes = match (o.mode, under) {
            (TextOutlineMode::StrokeOnly, _) => vec![stroke_plane],
            (_, true) => std::iter::once(stroke_plane).chain(fills).collect(),
            _ => fills.into_iter().chain(std::iter::once(stroke_plane)).collect(),
        };
        Ok(turned(Rendered { size: Size { w: lay.size.0, h: lay.size.1 }, planes }, turn))
    })
    .ok_or_else(|| bad("the font cannot be read"))?
}

// ───────────────────────────── 插入點 ─────────────────────────────

/// 這一行裡第 `index` 個字元前面的 x(不含外框位移)。
fn line_x(l: &Line, index: usize) -> f32 {
    // 由右到左的字元,它「前面」(邏輯上)是畫面上的右邊緣;行尾是邏輯上最後一個字元的後面。
    let edge = |g: &Glyph, after: bool| l.dx + g.x + if (g.level % 2 == 1) == after { 0.0 } else { g.adv };
    match l.glyphs.iter().find(|g| g.index == index) {
        Some(g) => edge(g, false),
        None => l.glyphs.iter().max_by_key(|g| g.index).map_or(l.dx + l.width, |g| edge(g, true)),
    }
}

fn line_of(lay: &Layout, index: usize) -> &Line {
    lay.lines
        .iter()
        .find(|l| index >= l.first && (index < l.last || (index == l.last && !l.wrapped)))
        .unwrap_or_else(|| lay.lines.last().expect("at least one line"))
}

/// 第 `index` 個字元(從 0 算,換行也算一個字元)前面的插入點:`(x, y, 高)`,圖層座標(直排時是水平線的左端與長度)。
/// `index` 超過字數時在最後。
/// 排版規則與 `render` 相同;讀不到字型時是 `None`。
pub fn caret_position(params: &TextParams, index: usize) -> Option<(f32, f32, f32)> {
    let p = padding_of(params);
    if p > 0 {
        let (x, y, h) = caret_position(&unpadded(params, p), index)?;
        return Some((x + p as f32, y + p as f32, h));
    }
    let chars = styled_chars(params);
    with_params_fonts(params, &chars, &mut |fonts| {
        let lay = layout(fonts, params, &chars).ok()?;
        let l = line_of(&lay, index);
        let (x, y) = (lay.border + line_x(l, index), lay.border + l.y);
        // 直排時插入點是水平線:回傳左端與長度。
        Some(match Turn::of(params, lay.size) {
            None => (x, y, l.height),
            Some(t) if t.cw => (t.point((x, y + l.height)).0, t.point((x, y)).1, l.height),
            Some(t) => (t.point((x, y)).0, t.point((x, y)).1, l.height),
        })
    })?
}

/// 版面座標(不含外框)最近的插入點。
fn index_at(lay: &Layout, x: f32, y: f32) -> usize {
    let l = lay.lines.iter().find(|l| y < l.y + l.height).unwrap_or_else(|| lay.lines.last().expect("at least one line"));
    // 折行的行尾邊界同時是下一行的開頭,不收。
    let top = if l.wrapped { l.last.saturating_sub(1).max(l.first) } else { l.last };
    let (mut best, mut best_d) = (l.first, f32::MAX);
    for index in l.first..=top {
        let d = (x - line_x(l, index)).abs();
        if d < best_d {
            (best, best_d) = (index, d);
        }
    }
    best
}

/// `caret_position` 的反函數:圖層座標 `(x, y)` 最近的插入點是第幾個字元之前。`y` 取所在的行(超出就取最前或最後一行),
/// 行內取離 `x` 最近的字元邊界。讀不到字型時是 `None`。
pub fn caret_index_at(params: &TextParams, x: f32, y: f32) -> Option<usize> {
    let p = padding_of(params);
    if p > 0 {
        return caret_index_at(&unpadded(params, p), x - p as f32, y - p as f32);
    }
    let chars = styled_chars(params);
    with_params_fonts(params, &chars, &mut |fonts| {
        let lay = layout(fonts, params, &chars).ok()?;
        let (x, y) = Turn::of(params, lay.size).map_or((x, y), |t| t.back((x, y)));
        Some(index_at(&lay, x - lay.border, y - lay.border))
    })?
}

/// 上一行(`down == false`)或下一行與 `index` 同一水平位置的插入點;第一行再往上是開頭,最後一行再往下是結尾。
pub fn caret_vertical(params: &TextParams, index: usize, down: bool) -> Option<usize> {
    let p = padding_of(params);
    if p > 0 {
        return caret_vertical(&unpadded(params, p), index, down);
    }
    let chars = styled_chars(params);
    let total = chars.len();
    with_params_fonts(params, &chars, &mut |fonts| {
        let lay = layout(fonts, params, &chars).ok()?;
        let here = line_of(&lay, index);
        let row = lay.lines.iter().position(|l| std::ptr::eq(l, here))?;
        let Some(target) = (if down { Some(row + 1) } else { row.checked_sub(1) }) else { return Some(0) };
        let Some(t) = lay.lines.get(target) else { return Some(total) };
        Some(index_at(&lay, line_x(here, index), t.y + t.height / 2.0))
    })?
}

/// 把排好的文字畫進圖層(圖層先清空、改成排版後的大小):依序疊上每組覆蓋率,每個像素是該組的顏色
/// (`None` = `color`),alpha 乘上覆蓋率。
pub fn paint(layer: &mut crate::state::Layer, r: &Rendered, color: Rgba, format: gimp_engine::PixelFormat, light: crate::linear::Light) {
    use crate::state::STORE_TILE;
    layer.size = r.size;
    layer.tiles.clear();
    let bpp = layer.bpp;
    // 單一組(沒有外框、沒有多色):覆蓋率 0..255 對應的儲存位元組,只算一次。
    let table: Option<Vec<Vec<u8>>> = (r.planes.len() == 1).then(|| {
        let c = r.planes[0].color.unwrap_or(color);
        (0..=255u32).map(|v| crate::apply::color_px(format, light, Rgba { a: c.a * v as f32 / 255.0, ..c })).collect()
    });
    for y in 0..r.size.h as i32 {
        for x in 0..r.size.w as i32 {
            let at_px = (y as u32 * r.size.w + x as u32) as usize;
            let bytes: Vec<u8>;
            let px: &[u8] = match &table {
                Some(t) => {
                    let c = r.planes[0].coverage[at_px];
                    if c == 0 {
                        continue;
                    }
                    &t[c as usize]
                }
                None => {
                    // 由下往上 source-over(非預乘)。
                    let mut acc = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
                    for p in &r.planes {
                        let cov = p.coverage[at_px];
                        if cov == 0 {
                            continue;
                        }
                        let c = p.color.unwrap_or(color);
                        let a = c.a * cov as f32 / 255.0;
                        let out_a = a + acc.a * (1.0 - a);
                        let mix = |s: f32, d: f32| (s * a + d * acc.a * (1.0 - a)) / out_a;
                        acc = Rgba { r: mix(c.r, acc.r), g: mix(c.g, acc.g), b: mix(c.b, acc.b), a: out_a };
                    }
                    if acc.a <= 0.0 {
                        continue;
                    }
                    bytes = crate::apply::color_px(format, light, acc);
                    &bytes
                }
            };
            let coord = gimp_engine::TileCoord { tx: x / STORE_TILE as i32, ty: y / STORE_TILE as i32 };
            let at = ((y % STORE_TILE as i32) * STORE_TILE as i32 + x % STORE_TILE as i32) as usize * bpp;
            layer.tile_for_write(coord)[at..at + bpp].copy_from_slice(px);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(text: &str) -> TextParams {
        TextParams { text: text.into(), ..Default::default() }
    }

    #[test]
    fn indent_pushes_every_line_right_and_widens_the_layer() {
        let Ok(plain) = render(&params("I\nI")) else { return };
        let indented = render(&TextParams { indent: 10.0, ..params("I\nI") }).unwrap();
        assert_eq!(indented.size.w, plain.size.w + 10);
        let w = indented.size.w as usize;
        // Nothing is drawn in the indent, on either line.
        for row in 0..indented.size.h as usize {
            assert!(indented.planes[0].coverage[row * w..row * w + 10].iter().all(|&c| c == 0), "row {row}");
        }
        // The caret follows: the position after the first character moved by the same amount.
        let a = caret_position(&params("I\nI"), 1).unwrap().0;
        let b = caret_position(&TextParams { indent: 10.0, ..params("I\nI") }, 1).unwrap().0;
        assert!((b - a - 10.0).abs() < 1e-3);
    }

    #[test]
    fn a_negative_indent_hangs_the_following_lines() {
        // `pango_layout_set_indent` 的負值:每段第一行不動,折下來的行往右。
        let Some(a) = caret_position(&params("I\nI"), 0) else { return };
        let hung = TextParams { indent: -10.0, ..params("I\nI") };
        assert_eq!(caret_position(&hung, 0).unwrap().0, a.0);
        let wrapped = TextParams { box_size: Some((30.0, 200.0)), ..params("IIII IIII") };
        let x = caret_position(&wrapped, 5).unwrap();
        let shifted = caret_position(&TextParams { indent: -10.0, ..wrapped }, 5).unwrap();
        assert!(x.1 > a.1 && (shifted.0 - x.0 - 10.0).abs() < 1e-3, "{x:?} {shifted:?}");
    }

    #[test]
    fn hinting_is_applied_to_the_glyphs_unless_turned_off() {
        let small = TextParams { size: 11.0, ..params("Hamburgefons") };
        let Ok(medium) = render(&small) else { return };
        let none = render(&TextParams { hinting: gimp_engine::TextHinting::None, ..small }).unwrap();
        assert_ne!(medium.planes[0].coverage, none.planes[0].coverage);
    }

    #[test]
    fn a_horizontal_edge_covers_a_pixel_fully_inside_and_partly_on_the_border() {
        // 一個 4 × 2.5 的方塊:上面兩列全滿,第三列半滿。
        let mut a = Accum::new(6, 4);
        let (x0, x1, y0, y1) = (1.0, 5.0, 0.0, 2.5);
        for (p, q) in [((x0, y0), (x1, y0)), ((x1, y0), (x1, y1)), ((x1, y1), (x0, y1)), ((x0, y1), (x0, y0))] {
            a.line(p, q);
        }
        let c = a.coverage(true);
        assert_eq!(&c[0..6], [0, 255, 255, 255, 255, 0]);
        assert_eq!(&c[12..18], [0, 128, 128, 128, 128, 0]);
        assert!(c[18..].iter().all(|&v| v == 0));
        // 反鋸齒關:半滿的列取成滿。
        assert_eq!(&a.coverage(false)[12..18], [0, 255, 255, 255, 255, 0]);
    }

    #[test]
    fn empty_text_and_bad_sizes_are_refused() {
        assert!(render(&params("  \n")).is_err());
        assert!(render(&TextParams { size: 0.0, ..params("a") }).is_err());
    }

    #[test]
    fn text_is_laid_out_in_lines_and_drawn_dark_on_nothing() {
        // 需要系統字型(Windows 一定有)。
        let one = render(&TextParams { size: 40.0, ..params("Hi") }).expect("a system font is needed");
        let two = render(&TextParams { size: 40.0, ..params("Hi\nHi") }).unwrap();
        assert_eq!(two.size.w, one.size.w);
        assert!(two.size.h >= 2 * one.size.h - 1 && two.size.h <= 2 * one.size.h + 1, "{:?} {:?}", one.size, two.size);
        assert!(one.planes[0].coverage.iter().any(|&c| c > 200) && one.planes[0].coverage.iter().any(|&c| c == 0));
        let wide = render(&TextParams { size: 40.0, letter_spacing: 10.0, ..params("Hi") }).unwrap();
        assert!(wide.size.w >= one.size.w + 19);
    }

    #[test]
    fn justification_moves_short_lines_within_the_widest_one() {
        let left = render(&TextParams { size: 30.0, justify: TextJustify::Left, ..params("WWWWWW\ni") }).expect("a system font is needed");
        let right = render(&TextParams { size: 30.0, justify: TextJustify::Right, ..params("WWWWWW\ni") }).unwrap();
        let ink_x = |r: &Rendered| {
            let row = r.size.h as usize * 3 / 4; // 第二行中間
            (0..r.size.w as usize).find(|&x| r.planes[0].coverage[row * r.size.w as usize + x] > 128)
        };
        assert!(ink_x(&right).unwrap() > ink_x(&left).unwrap() + 20, "{:?} {:?}", ink_x(&left), ink_x(&right));
    }

    fn ink(r: &Rendered, plane: usize) -> usize {
        r.planes[plane].coverage.iter().filter(|&&c| c > 0).count()
    }

    #[test]
    fn a_fixed_box_wraps_at_its_width_and_the_layer_is_the_box() {
        let boxed = TextParams { size: 20.0, box_size: Some((60.0, 120.0)), ..params("aaa bbb ccc") };
        let Ok(r) = render(&boxed) else { return };
        assert_eq!((r.size.w, r.size.h), (60, 120));
        // "bbb" starts the second line; in a dynamic box everything is on the first line.
        assert!(caret_position(&boxed, 4).unwrap().1 > 0.0);
        assert_eq!(caret_position(&TextParams { box_size: None, ..boxed.clone() }, 4).unwrap().1, 0.0);
        // Down from the start goes to the next line; the end of the text is the last stop.
        let down = caret_vertical(&boxed, 0, true).unwrap();
        assert!(down >= 4 && down <= 8, "{down}");
        assert_eq!(caret_vertical(&boxed, 9, true), Some(11));
        assert_eq!(caret_vertical(&boxed, 1, false), Some(0));
        // A word longer than the box is broken between characters.
        let long = TextParams { box_size: Some((30.0, 200.0)), ..params("abcdefghijkl") };
        assert!(caret_position(&TextParams { size: 20.0, ..long }, 11).unwrap().1 > 0.0);
    }

    #[test]
    fn right_alignment_in_a_fixed_box_ends_at_the_box_edge() {
        let t = TextParams { size: 20.0, box_size: Some((200.0, 40.0)), justify: TextJustify::Right, ..params("ab") };
        let Ok(r) = render(&t) else { return };
        let w = r.size.w as usize;
        let last_ink = (0..w).rev().find(|&x| (0..r.size.h as usize).any(|y| r.planes[0].coverage[y * w + x] > 0)).unwrap();
        assert!(last_ink > 170, "{last_ink}");
    }

    #[test]
    fn an_outer_outline_grows_the_layer_by_its_width_and_leaves_the_inside_to_the_fill() {
        use gimp_engine::TextOutline;
        let plain = TextParams { size: 60.0, ..params("I") };
        let Ok(p) = render(&plain) else { return };
        let only = TextParams { outline: TextOutline { mode: TextOutlineMode::StrokeOnly, width: 4.0, ..Default::default() }, ..plain.clone() };
        let r = render(&only).unwrap();
        assert_eq!((r.size.w, r.size.h), (p.size.w + 8, p.size.h + 8));
        assert_eq!(r.planes.len(), 1);
        // Pick a row through the stem: just outside its left edge the outline is solid, inside it nothing is drawn.
        let (pw, rw) = (p.size.w as usize, r.size.w as usize);
        let row = p.size.h as usize / 2;
        let left = (0..pw).find(|&x| p.planes[0].coverage[row * pw + x] == 255).unwrap();
        let at = |x: usize| r.planes[0].coverage[(row + 4) * rw + x + 4];
        assert!(at(left - 2) > 200, "{}", at(left - 2));
        assert_eq!(at(left + 1), 0);
        // Outlined and filled: the fill is on top of the outline, the colour is the outline's.
        let both = render(&TextParams { outline: TextOutline { mode: TextOutlineMode::StrokeFill, ..only.outline }, ..plain }).unwrap();
        assert_eq!(both.planes.len(), 2);
        assert!(both.planes[0].color.is_some() && both.planes[1].color.is_none());
    }

    #[test]
    fn an_inner_outline_stays_inside_the_glyph_and_adds_no_border() {
        use gimp_engine::TextOutline;
        let plain = TextParams { size: 60.0, ..params("I") };
        let Ok(p) = render(&plain) else { return };
        let inner = TextParams { outline: TextOutline { mode: TextOutlineMode::StrokeOnly, direction: TextOutlineDirection::Inner, width: 4.0, ..Default::default() }, ..plain };
        let r = render(&inner).unwrap();
        assert_eq!(r.size, p.size);
        // Nothing outside the fill, something inside.
        assert!(r.planes[0].coverage.iter().zip(&p.planes[0].coverage).all(|(&s, &f)| s <= f));
        assert!(ink(&r, 0) > 0 && ink(&r, 0) <= ink(&p, 0));
    }

    #[test]
    fn markup_colours_sizes_and_underlines_are_drawn_and_stale_markup_is_not() {
        let plain = TextParams { size: 30.0, ..params("ab") };
        let Ok(p) = render(&plain) else { return };
        let marked = |m: &str| TextParams { markup: Some(format!("<markup>{m}</markup>")), ..plain.clone() };
        // A coloured span gets its own plane.
        let c = render(&marked("a<span foreground=\"#ff0000\">b</span>")).unwrap();
        assert_eq!(c.planes.len(), 2);
        assert_eq!(c.planes[1].color.map(|c| (c.r, c.g, c.b)), Some((1.0, 0.0, 0.0)));
        assert_eq!(c.size, p.size);
        // Bigger letters make a bigger layer, an underline adds ink.
        assert!(render(&marked("<big>ab</big>")).unwrap().size.h > p.size.h);
        assert!(ink(&render(&marked("<u>ab</u>")).unwrap(), 0) > ink(&p, 0));
        // Markup whose plain text is not the text any more (it was edited) is ignored.
        let stale = TextParams { markup: Some("<markup><b>zz</b></markup>".into()), ..plain };
        let s = render(&stale).unwrap();
        assert_eq!(s.planes[0].coverage, p.planes[0].coverage);
    }
}

#[cfg(test)]
mod outline_antialias_tests {
    use super::*;
    use gimp_engine::TextOutline;

    #[test]
    fn a_hard_outline_has_only_full_or_no_coverage() {
        let base = TextParams { text: "O".into(), size: 40.0, ..Default::default() };
        let soft = TextParams { outline: TextOutline { mode: TextOutlineMode::StrokeOnly, width: 3.0, ..Default::default() }, ..base.clone() };
        let hard = TextParams { outline: TextOutline { antialias: false, ..soft.outline.clone() }, ..base };
        let partial = |p: &TextParams| render(p).unwrap().planes[0].coverage.iter().filter(|&&c| c != 0 && c != 255).count();
        assert!(partial(&soft) > 0 && partial(&hard) == 0);
    }
}

#[cfg(test)]
mod outline_dash_tests {
    use super::*;
    use gimp_engine::{TextCap, TextDash, TextOutline};

    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3
    }

    const SQUARE: [(f32, f32); 4] = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];

    #[test]
    fn the_pattern_starts_at_the_first_point_and_the_offset_skips_into_it() {
        // 周長 400,樣式 30 線 / 10 空:每 40 一組,共 10 組;起點是線的開頭。
        let p = dash_path(&SQUARE, &[30.0, 10.0], 0.0);
        assert_eq!(p.len(), 10);
        assert_eq!(p[0][0], (0.0, 0.0));
        assert!(near(*p[0].last().unwrap(), (30.0, 0.0)));
        // 位移 5:第一段只剩 25。
        let q = dash_path(&SQUARE, &[30.0, 10.0], 5.0);
        assert!(near(*q[0].last().unwrap(), (25.0, 0.0)));
        // 位移落在空白裡(35):第一段從 5 之後的位置開始,即 (5, 0) 起 30。
        let r = dash_path(&SQUARE, &[30.0, 10.0], 35.0);
        assert!(near(r[0][0], (5.0, 0.0)));
    }

    #[test]
    fn a_dash_goes_around_a_corner_in_one_piece() {
        let p = dash_path(&SQUARE, &[60.0, 40.0], 0.0);
        // 第一段 0..60;第二段從 100 起,正好是第一個轉角。
        assert!(near(p[1][0], (100.0, 0.0)));
        // 線 150:0..150 經過轉角 (100,0),終點在 (100,50)。
        let long = dash_path(&SQUARE, &[150.0, 50.0], 0.0);
        assert!(long[0].contains(&(100.0, 0.0)) && near(*long[0].last().unwrap(), (100.0, 50.0)));
    }

    #[test]
    fn dashes_cover_less_than_a_solid_line_and_caps_lengthen_them() {
        let contours: Contours = vec![SQUARE.to_vec()];
        let area = |o: TextOutline| stroke_accum(140, 140, &contours.iter().map(|c| c.iter().map(|p| (p.0 + 20.0, p.1 + 20.0)).collect()).collect(), &o).coverage(true).iter().map(|&c| c as u64).sum::<u64>();
        let base = TextOutline { width: 4.0, ..Default::default() };
        let solid = area(base.clone());
        let dashed = area(TextOutline { dash: TextDash::MediumDash, ..base.clone() });
        let square = area(TextOutline { dash: TextDash::MediumDash, cap: TextCap::Square, ..base.clone() });
        assert!(dashed < solid * 6 / 10 && dashed > solid * 4 / 10, "{dashed} vs {solid}");
        // 方頭讓每段兩端各多半個線寬(`half` = 4):比平頭多。
        assert!(square > dashed);
    }
}

#[cfg(test)]
mod shaping_tests {
    use super::*;

    fn with_font(font: &str, text: &str) -> TextParams {
        TextParams { text: text.into(), font: font.into(), size: 48.0, ..Default::default() }
    }

    /// 插入點在第 `i` 個字元之後的 x。
    fn x_at(p: &TextParams, i: usize) -> f32 {
        caret_position(p, i).unwrap().0
    }

    #[test]
    fn kerning_pulls_an_av_pair_closer_than_the_two_letters_apart() {
        // 沒有 Arial 的環境略過。
        let Ok(av) = render(&with_font("Arial", "AV")) else { return };
        if find_face("Arial").is_none() {
            return;
        }
        let width = |t: &str| x_at(&with_font("Arial", t), t.chars().count());
        assert!(width("AV") < width("A") + width("V") - 1.0, "{} vs {}", width("AV"), width("A") + width("V"));
        assert!(av.size.w > 0);
    }

    #[test]
    fn a_ligature_is_one_glyph_on_the_first_character_and_letter_spacing_turns_it_off() {
        if find_face("Calibri").is_none() {
            return;
        }
        let lig = with_font("Calibri", "fi");
        // `fi` 連字:第一個字元佔整個字形,第二個前進量 0,所以插入點在兩個字元之間與之後相同。
        // 字距不為 0 時 Pango 關連字:`fi` 變回兩個字形,第二個字元有自己的前進量。
        let spaced = TextParams { letter_spacing: 0.001, ..lig.clone() };
        assert!(x_at(&spaced, 2) - x_at(&spaced, 1) > 1.0, "the second character has its own advance");
        assert!(x_at(&lig, 2) - x_at(&lig, 1) < 1e-3, "the ligature leaves nothing for the second character");
    }

    #[test]
    fn a_hebrew_run_is_laid_out_right_to_left_inside_left_to_right_text() {
        if find_face("Arial").is_none() {
            return;
        }
        // a0 b1 c2 ␠3 א4 ב5 ג6 ␠7 d8 e9 f10
        let p = with_font("Arial", "abc \u{5d0}\u{5d1}\u{5d2} def");
        let x: Vec<f32> = (0..=11).map(|i| x_at(&p, i)).collect();
        // 左到右的部分照順序。
        assert!(x[0] < x[1] && x[1] < x[2] && x[2] < x[3] && x[3] < x[4]);
        // 希伯來字:第一個字元的「前面」在這一段的右邊緣,之後一路往左,都在前一個空白的右邊。
        assert!(x[4] > x[5] && x[5] > x[6] && x[6] > x[3], "{x:?}");
        // 後面的空白(邏輯上在 ג 之後)畫在這一段的右邊,所以它的「前面」與第一個希伯來字元的「前面」同一點。
        assert!((x[7] - x[4]).abs() < 1e-3, "{x:?}");
        assert!(x[8] > x[7] && x[8] < x[9] && x[9] < x[10]);
    }

    #[test]
    fn a_combining_mark_is_placed_by_its_offset_not_by_its_own_advance() {
        if find_face("Arial").is_none() {
            return;
        }
        // e + U+0301:不論合成成一個字形或兩個字形,整體寬度不大於 e 加上一個全寬字元。
        let plain = x_at(&with_font("Arial", "e"), 1);
        let marked = x_at(&with_font("Arial", "e\u{301}"), 2);
        assert!(marked < plain * 1.5, "the mark has no advance of its own: {marked} vs {plain}");
    }

    #[test]
    fn the_search_finds_a_system_font_with_the_character_and_remembers_it() {
        let Some(id) = face_with_char('\u{4e2d}') else { return };
        let has = database().with_face_data(id, |d, i| FontRef::from_index(d, i).ok().is_some_and(|f| f.charmap().map('\u{4e2d}').is_some()));
        assert_eq!(has, Some(true));
        assert_eq!(face_with_char('\u{4e2d}'), Some(id));
    }

    #[test]
    fn a_character_the_font_lacks_is_drawn_with_the_fallback_font() {
        if find_face("Arial").is_none() || fallback_face().is_none() {
            return;
        }
        // Arial has no CJK glyphs: without the fallback font the character would be the empty glyph.
        let r = render(&with_font("Arial", "\u{4e2d}\u{6587}")).unwrap();
        assert!(r.planes[0].coverage.iter().any(|c| *c > 0), "the Chinese characters have ink");
        assert!(x_at(&with_font("Arial", "\u{4e2d}"), 1) > 10.0, "and a width of their own");
    }

    #[test]
    fn padding_surrounds_the_text_and_a_fixed_box_keeps_its_size() {
        let params = |t: &str| TextParams { text: t.into(), ..Default::default() };
        let plain = render(&params("I")).unwrap();
        let padded = render(&TextParams { padding: 7.0, ..params("I") }).unwrap();
        assert_eq!((padded.size.w, padded.size.h), (plain.size.w + 14, plain.size.h + 14));
        // The padding is empty; the text is the plain rendering moved by 7 px each way.
        let (w, pw) = (plain.size.w as usize, padded.size.w as usize);
        for y in 0..padded.size.h as usize {
            for x in 0..pw {
                let inside = x >= 7 && y >= 7 && x < 7 + w && y < 7 + plain.size.h as usize;
                let want = if inside { plain.planes[0].coverage[(y - 7) * w + (x - 7)] } else { 0 };
                assert_eq!(padded.planes[0].coverage[y * pw + x], want, "({x}, {y})");
            }
        }
        // A fixed box is the whole box: the text area is the box less the padding on every side.
        let boxed = TextParams { padding: 10.0, box_size: Some((100.0, 60.0)), ..params("I") };
        let r = render(&boxed).unwrap();
        assert_eq!((r.size.w, r.size.h), (100, 60));
        let (x0, y0, _) = caret_position(&TextParams { padding: 0.0, box_size: Some((80.0, 40.0)), ..params("I") }, 0).unwrap();
        let (x1, y1, _) = caret_position(&boxed, 0).unwrap();
        assert_eq!((x1, y1), (x0 + 10.0, y0 + 10.0), "the caret moves with the text");
        assert_eq!(caret_index_at(&boxed, x1 + 1.0, y1 + 1.0), Some(0));
    }
}

#[cfg(test)]
mod vertical_tests {
    use super::*;

    #[test]
    fn vertical_text_is_the_turned_layout() {
        let flat = TextParams { text: "Ilm".into(), size: 40.0, ..Default::default() };
        let ink = |p: &TextParams| render(p).unwrap().planes[0].coverage.iter().map(|&c| c as u64).sum::<u64>();
        let size = render(&flat).unwrap().size;
        for direction in [TextDirection::TtbRtl, TextDirection::TtbLtr] {
            let tall = TextParams { direction, ..flat.clone() };
            let r = render(&tall).unwrap();
            assert_eq!(r.size, Size { w: size.h, h: size.w }, "{direction:?}");
            // 只是轉了 90°:墨量相同。
            assert_eq!(ink(&tall), ink(&flat));
            // 插入點橫躺;點它會回到同一個位置。
            let (x, y, len) = caret_position(&tall, 2).unwrap();
            assert!(len > 30.0);
            assert_eq!(caret_index_at(&tall, x + len / 2.0, y), Some(2));
        }
        // 直立:每個字佔一個字高,所以比轉倒的長。
        let upright = TextParams { direction: TextDirection::TtbRtlUpright, ..flat.clone() };
        assert!(render(&upright).unwrap().size.h > size.w);
        assert!(!outline_strokes(&upright).unwrap().is_empty());
        // 固定框的寬高指直排後的樣子。
        let boxed = TextParams { direction: TextDirection::TtbRtl, box_size: Some((60.0, 200.0)), ..flat };
        assert_eq!(render(&boxed).unwrap().size, Size { w: 60, h: 200 });
    }
}
