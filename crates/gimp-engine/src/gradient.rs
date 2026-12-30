//! 漸層資料與取色。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimpgradient.c` 的 `gimp_gradient_get_color_at`、各 `gimp_gradient_calc_*_factor`、
//! `gimp_gradient_get_flat_color`、`gimp_gradient_segment_get_*_flat_color`;`app/core/gimpgradient-load.c` 的 `gimp_gradient_load`(.ggr)。
//!
//! 未對齊:混色空間只有 GIMP 預設的「感知 RGB」(R'G'B',也就是直接用編碼值內插;`Blend color space` 的線性 RGB 與 CIE Lab 沒做)。

use crate::color::{lab_to_rgb, rgb_to_lab};
use crate::command::GradientBlendSpace;
use crate::geometry::Rgba;

const EPSILON: f64 = 1e-10;

/// 片段內的內插曲線(`GimpGradientSegmentType`,順序同 .ggr 檔的數字)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentType {
    Linear,
    Curved,
    Sine,
    SphereIncreasing,
    SphereDecreasing,
    Step,
}

/// 片段的混色方式(`GimpGradientSegmentColor`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentColor {
    Rgb,
    HsvCcw,
    HsvCw,
}

/// 片段端點顏色的來源(`GimpGradientColor`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndColor {
    Fixed,
    Foreground,
    ForegroundTransparent,
    Background,
    BackgroundTransparent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub left: f64,
    pub middle: f64,
    pub right: f64,
    /// 固定色(`Fixed` 時使用)。
    pub left_color: Rgba,
    pub right_color: Rgba,
    pub left_type: EndColor,
    pub right_type: EndColor,
    pub kind: SegmentType,
    pub color: SegmentColor,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub name: String,
    /// 由左到右,首尾相接、涵蓋 0..1。
    pub segments: Vec<Segment>,
}

impl Gradient {
    /// 「FG to BG (RGB)」:GIMP 的預設漸層(`GIMP_DEFAULT_GRADIENT`,內建、不是檔案):一個線性片段,左端前景、右端背景。
    pub fn fg_to_bg() -> Self {
        let seg = Segment {
            left: 0.0,
            middle: 0.5,
            right: 1.0,
            left_color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
            right_color: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            left_type: EndColor::Foreground,
            right_type: EndColor::Background,
            kind: SegmentType::Linear,
            color: SegmentColor::Rgb,
        };
        Self { name: "FG to BG (RGB)".into(), segments: vec![seg] }
    }

    /// 「FG to Transparent」:前景到同色的透明。
    pub fn fg_to_transparent() -> Self {
        let mut g = Self::fg_to_bg();
        g.name = "FG to Transparent".into();
        g.segments[0].right_type = EndColor::ForegroundTransparent;
        g
    }

    /// 寫成 .ggr(`gimp_gradient_save`)。
    pub fn to_ggr(&self) -> String {
        let mut out = format!("GIMP Gradient\nName: {}\n{}\n", self.name, self.segments.len());
        for s in &self.segments {
            out += &format!("{:.6} {:.6} {:.6}", s.left, s.middle, s.right);
            for c in [s.left_color, s.right_color] {
                out += &format!(" {:.6} {:.6} {:.6} {:.6}", c.r, c.g, c.b, c.a);
            }
            out += &format!(" {} {} {} {}\n", s.kind as u8, s.color as u8, s.left_type as u8, s.right_type as u8);
        }
        out
    }

    /// 解析 .ggr(`gimp_gradient_load`):第一行 `GIMP Gradient`,可有 `Name:`,接著片段數與每片段一行。
    pub fn parse_ggr(text: &str, file_name: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        if !lines.next().is_some_and(|l| l.starts_with("GIMP Gradient")) {
            return Err("Not a GIMP gradient file.".into());
        }
        let mut line = lines.next().ok_or("File is corrupt.")?;
        let mut name = file_name.to_owned();
        if let Some(n) = line.strip_prefix("Name: ") {
            name = n.trim().to_owned();
            line = lines.next().ok_or("File is corrupt.")?;
        }
        let count: i32 = line.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
        if count < 1 {
            return Err("File is corrupt.".into());
        }
        let mut segments = Vec::new();
        for i in 0..count {
            let corrupt = || format!("Corrupt segment {i}.");
            let line = lines.next().ok_or_else(corrupt)?;
            let mut it = line.split_whitespace();
            let mut num = || -> Result<f64, String> { it.next().and_then(|s| s.parse().ok()).ok_or_else(corrupt) };
            let (left, middle, right) = (num()?, num()?, num()?);
            let l = [num()?, num()?, num()?, num()?];
            let r = [num()?, num()?, num()?, num()?];
            let rest: Vec<i32> = it.map_while(|s| s.parse().ok()).collect();
            let kind = match rest.first() {
                Some(0) => SegmentType::Linear,
                Some(1) => SegmentType::Curved,
                Some(2) => SegmentType::Sine,
                Some(3) => SegmentType::SphereIncreasing,
                Some(4) => SegmentType::SphereDecreasing,
                Some(5) => SegmentType::Step,
                _ => return Err(corrupt()),
            };
            let color = match rest.get(1) {
                Some(0) => SegmentColor::Rgb,
                Some(1) => SegmentColor::HsvCcw,
                Some(2) => SegmentColor::HsvCw,
                _ => return Err(corrupt()),
            };
            let end = |v: Option<&i32>| match v {
                None | Some(0) => Ok(EndColor::Fixed),
                Some(1) => Ok(EndColor::Foreground),
                Some(2) => Ok(EndColor::ForegroundTransparent),
                Some(3) => Ok(EndColor::Background),
                Some(4) => Ok(EndColor::BackgroundTransparent),
                _ => Err(corrupt()),
            };
            // 舊格式只有兩個數字(沒有端點類型),端點就是固定色。
            let (left_type, right_type) = if rest.len() >= 4 { (end(rest.get(2))?, end(rest.get(3))?) } else { (EndColor::Fixed, EndColor::Fixed) };
            let c = |v: [f64; 4]| Rgba { r: v[0] as f32, g: v[1] as f32, b: v[2] as f32, a: v[3] as f32 };
            segments.push(Segment { left, middle, right, left_color: c(l), right_color: c(r), left_type, right_type, kind, color });
        }
        Ok(Self { name, segments })
    }

    /// 位置 `pos`(0..1)的顏色(`gimp_gradient_get_color_at`,有 `context` 的版本:前景 / 背景端點換成 `fg` / `bg`)。
    pub fn color_at(&self, pos: f64, reverse: bool, fg: Rgba, bg: Rgba) -> Rgba {
        self.color_at_in(pos, reverse, fg, bg, GradientBlendSpace::Perceptual)
    }

    /// `color_at` 加上 RGB 線段的混色空間(傳入與傳回的顏色都是 sRGB 編碼)。
    ///
    /// 與 GIMP 的差異:`gimp_gradient_get_color_at` 的線性分支少了 `break`,讀到的是感知值卻當線性值寫回;
    /// 這裡照它的本意在線性光下內插。
    pub fn color_at_in(&self, pos: f64, reverse: bool, fg: Rgba, bg: Rgba, space: GradientBlendSpace) -> Rgba {
        let mut pos = pos.clamp(0.0, 1.0);
        if reverse {
            pos = 1.0 - pos;
        }
        let seg = self.segment_at(pos);
        let len = seg.right - seg.left;
        let (middle, pos) = if len < EPSILON { (0.5, 0.5) } else { ((seg.middle - seg.left) / len, (pos - seg.left) / len) };
        let factor = match seg.kind {
            SegmentType::Linear => linear_factor(middle, pos),
            SegmentType::Curved => curved_factor(middle, pos),
            SegmentType::Sine => (((-std::f64::consts::FRAC_PI_2) + std::f64::consts::PI * linear_factor(middle, pos)).sin() + 1.0) / 2.0,
            SegmentType::SphereIncreasing => {
                let p = linear_factor(middle, pos) - 1.0;
                (1.0 - p * p).sqrt()
            }
            SegmentType::SphereDecreasing => {
                let p = linear_factor(middle, pos);
                1.0 - (1.0 - p * p).sqrt()
            }
            SegmentType::Step => f64::from(pos >= middle),
        };
        let flat = |c: Rgba, t: EndColor| match t {
            EndColor::Fixed => c,
            EndColor::Foreground => fg,
            EndColor::ForegroundTransparent => Rgba { a: 0.0, ..fg },
            EndColor::Background => bg,
            EndColor::BackgroundTransparent => Rgba { a: 0.0, ..bg },
        };
        let (l, r) = (flat(seg.left_color, seg.left_type), flat(seg.right_color, seg.right_type));
        let lerp = |a: f32, b: f32| (a as f64 + (b as f64 - a as f64) * factor) as f32;
        let alpha = lerp(l.a, r.a);
        match seg.color {
            SegmentColor::Rgb => {
                let mix = |a: [f32; 3], b: [f32; 3]| [lerp(a[0], b[0]), lerp(a[1], b[1]), lerp(a[2], b[2])];
                let dec = |c: Rgba| [c.r, c.g, c.b].map(|v| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
                let enc = |v: f32| if v <= 0.003_130_8 { 12.92 * v.max(0.0) } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }.clamp(0.0, 1.0);
                let [cr, cg, cb] = match space {
                    GradientBlendSpace::Perceptual => mix([l.r, l.g, l.b], [r.r, r.g, r.b]),
                    GradientBlendSpace::Linear => mix(dec(l), dec(r)).map(enc),
                    GradientBlendSpace::CieLab => lab_to_rgb(mix(rgb_to_lab(dec(l)), rgb_to_lab(dec(r)))).map(enc),
                };
                Rgba { r: cr, g: cg, b: cb, a: alpha }
            }
            mode => {
                let (mut lh, rh) = (to_hsv(l), to_hsv(r));
                lh[1] += (rh[1] - lh[1]) * factor;
                lh[2] += (rh[2] - lh[2]) * factor;
                if mode == SegmentColor::HsvCcw {
                    if lh[0] < rh[0] {
                        lh[0] += (rh[0] - lh[0]) * factor;
                    } else {
                        lh[0] += (1.0 - (lh[0] - rh[0])) * factor;
                        if lh[0] > 1.0 {
                            lh[0] -= 1.0;
                        }
                    }
                } else if rh[0] < lh[0] {
                    lh[0] -= (lh[0] - rh[0]) * factor;
                } else {
                    lh[0] -= (1.0 - (rh[0] - lh[0])) * factor;
                    if lh[0] < 0.0 {
                        lh[0] += 1.0;
                    }
                }
                let [r, g, b] = from_hsv(lh);
                Rgba { r, g, b, a: alpha }
            }
        }
    }

    /// `gimp_gradient_get_segment_at_internal`:`pos` 落在哪個片段(含右端點屬於下一段,最後一段收尾)。
    /// 在 `pos` 加一個色標(`gimp_gradient_split_at`):那裡的片段切成兩段,兩邊都是原本在該處的顏色(固定色),
    /// 中點各自置中。回傳色標編號(第 `i` 個色標在片段 `i` 與 `i + 1` 之間)。
    pub fn split_at(&mut self, pos: f64, fg: Rgba, bg: Rgba) -> usize {
        let pos = pos.clamp(0.0, 1.0);
        let color = self.color_at(pos, false, fg, bg);
        let last = self.segments.len() - 1;
        let i = self.segments.iter().position(|s| pos < s.right).unwrap_or(last);
        let mut right = self.segments[i].clone();
        (right.left, right.middle, right.left_color, right.left_type) = (pos, (pos + right.right) / 2.0, color, EndColor::Fixed);
        let left = &mut self.segments[i];
        (left.right, left.middle, left.right_color, left.right_type) = (pos, (left.left + pos) / 2.0, color, EndColor::Fixed);
        self.segments.insert(i + 1, right);
        i
    }

    /// 以下是漸層編輯器對一段連續片段(`first..=last`)的操作,移植自 `gimpgradient.c` 的 `gimp_gradient_segment_range_*`。
    /// `flip`:左右翻面,球面遞增 / 遞減與兩種 HSV 方向互換。
    pub fn flip(&mut self, first: usize, last: usize) {
        let (left, right) = (self.segments[first].left, self.segments[last].right);
        let mirror = |x: f64| left + right - x;
        self.segments[first..=last].reverse();
        for s in &mut self.segments[first..=last] {
            (s.left, s.middle, s.right) = (mirror(s.right), mirror(s.middle), mirror(s.left));
            std::mem::swap(&mut s.left_color, &mut s.right_color);
            std::mem::swap(&mut s.left_type, &mut s.right_type);
            s.kind = match s.kind {
                SegmentType::SphereIncreasing => SegmentType::SphereDecreasing,
                SegmentType::SphereDecreasing => SegmentType::SphereIncreasing,
                k => k,
            };
            s.color = match s.color {
                SegmentColor::HsvCcw => SegmentColor::HsvCw,
                SegmentColor::HsvCw => SegmentColor::HsvCcw,
                c => c,
            };
        }
        (self.segments[first].left, self.segments[last].right) = (left, right);
    }

    /// `replicate`:把整段壓成 `times` 份重複排列。
    pub fn replicate(&mut self, first: usize, last: usize, times: usize) {
        if times < 2 {
            return;
        }
        let (left, right) = (self.segments[first].left, self.segments[last].right);
        let factor = 1.0 / times as f64;
        let mut out = Vec::new();
        for i in 0..times {
            let start = left + i as f64 * factor * (right - left);
            let at = |x: f64| start + factor * (x - left);
            out.extend(self.segments[first..=last].iter().map(|s| Segment { left: at(s.left), middle: at(s.middle), right: at(s.right), ..s.clone() }));
        }
        out[0].left = left;
        out.last_mut().expect("at least two copies").right = right;
        self.segments.splice(first..=last, out);
    }

    /// `split_midpoint`:每個片段在它的中點切成兩段。
    pub fn split_midpoints(&mut self, first: usize, last: usize, fg: Rgba, bg: Rgba) {
        for i in (first..=last).rev() {
            let middle = self.segments[i].middle;
            self.split_at(middle, fg, bg);
        }
    }

    /// `split_uniform`:每個片段切成 `parts` 等份,切點的顏色取原片段在該處的值(固定色)。
    pub fn split_uniform(&mut self, first: usize, last: usize, parts: usize, fg: Rgba, bg: Rgba) {
        if parts < 2 {
            return;
        }
        for i in (first..=last).rev() {
            let seg = self.segments[i].clone();
            let step = (seg.right - seg.left) / parts as f64;
            let at = |k: usize| seg.left + k as f64 * step;
            let out: Vec<Segment> = (0..parts)
                .map(|k| {
                    let mut s = seg.clone();
                    (s.left, s.right) = (at(k), if k + 1 == parts { seg.right } else { at(k + 1) });
                    s.middle = (s.left + s.right) / 2.0;
                    if k > 0 {
                        (s.left_color, s.left_type) = (self.color_at(s.left, false, fg, bg), EndColor::Fixed);
                    }
                    if k + 1 < parts {
                        (s.right_color, s.right_type) = (self.color_at(s.right, false, fg, bg), EndColor::Fixed);
                    }
                    s
                })
                .collect();
            self.segments.splice(i..=i, out);
        }
    }

    /// `redistribute_handles`:片段等寬,中點置中。
    pub fn redistribute(&mut self, first: usize, last: usize) {
        let (left, right) = (self.segments[first].left, self.segments[last].right);
        let len = (right - left) / (last - first + 1) as f64;
        for (i, s) in self.segments[first..=last].iter_mut().enumerate() {
            (s.left, s.right) = (left + i as f64 * len, left + (i + 1) as f64 * len);
            s.middle = (s.left + s.right) / 2.0;
        }
        (self.segments[first].left, self.segments[last].right) = (left, right);
    }

    /// `recenter_handles`:每個片段的中點移到正中間。
    pub fn recenter(&mut self, first: usize, last: usize) {
        for s in &mut self.segments[first..=last] {
            s.middle = (s.left + s.right) / 2.0;
        }
    }

    /// 鄰段緊貼著這一段的端點顏色(`right`:右端的下一段,否則左端的前一段);頭尾相接
    /// (`gradient_editor_load_*_cmd_callback` 的 neighbor's endpoint)。
    pub fn neighbor_end(&self, first: usize, last: usize, right: bool) -> (Rgba, EndColor) {
        let n = self.segments.len();
        if right {
            let s = &self.segments[(last + 1) % n];
            (s.left_color, s.left_type)
        } else {
            let s = &self.segments[(first + n - 1) % n];
            (s.right_color, s.right_type)
        }
    }

    /// 這一段另一端的顏色(`right` 是要載入的那一端)。
    pub fn other_end(&self, first: usize, last: usize, right: bool) -> (Rgba, EndColor) {
        if right {
            (self.segments[first].left_color, self.segments[first].left_type)
        } else {
            (self.segments[last].right_color, self.segments[last].right_type)
        }
    }

    /// 載入端點顏色:換掉一端的顏色與類型,整段的顏色與不透明度再從左端漸變到右端
    /// (`gradient_editor_load_*_cmd_callback` 之後的 `gimp_gradient_segment_range_blend`)。
    pub fn load_end(&mut self, first: usize, last: usize, right: bool, color: Rgba, kind: EndColor) {
        let s = &mut self.segments[if right { last } else { first }];
        if right {
            (s.right_color, s.right_type) = (color, kind);
        } else {
            (s.left_color, s.left_type) = (color, kind);
        }
        self.blend(first, last, true);
        self.blend(first, last, false);
    }

    /// `blend`:讓整段的顏色(`colors`)或不透明度(否則)從最左端漸變到最右端(sRGB 值線性內插)。
    pub fn blend(&mut self, first: usize, last: usize, colors: bool) {
        let (left, len) = (self.segments[first].left, self.segments[last].right - self.segments[first].left);
        let (from, to) = (self.segments[first].left_color, self.segments[last].right_color);
        for s in &mut self.segments[first..=last] {
            for (c, x) in [(&mut s.left_color, s.left), (&mut s.right_color, s.right)] {
                let t = ((x - left) / len) as f32;
                let mix = |a: f32, b: f32| a + t * (b - a);
                if colors {
                    (c.r, c.g, c.b) = (mix(from.r, to.r), mix(from.g, to.g), mix(from.b, to.b));
                } else {
                    c.a = mix(from.a, to.a);
                }
            }
        }
    }

    /// 拿掉色標 `i`(`gimp_gradient_segment_range_merge` 兩段):中點置中,曲線或混色方式不同時回到線性 / RGB。
    pub fn remove_stop(&mut self, i: usize) {
        if i + 1 >= self.segments.len() {
            return;
        }
        let right = self.segments.remove(i + 1);
        let s = &mut self.segments[i];
        (s.right, s.right_color, s.right_type) = (right.right, right.right_color, right.right_type);
        s.middle = (s.left + s.right) / 2.0;
        if right.kind != s.kind {
            s.kind = SegmentType::Linear;
        }
        if right.color != s.color {
            s.color = SegmentColor::Rgb;
        }
    }

    /// 把色標 `i` 移到 `pos`(限在兩側片段內),兩段的中點依比例跟著移(`gimp_gradient_segment_range_compress`)。
    pub fn move_stop(&mut self, i: usize, pos: f64) {
        if i + 1 >= self.segments.len() {
            return;
        }
        let pos = pos.clamp(self.segments[i].left, self.segments[i + 1].right);
        for (s, left, right) in [(i, self.segments[i].left, pos), (i + 1, pos, self.segments[i + 1].right)] {
            let s = &mut self.segments[s];
            let len = s.right - s.left;
            let at = if len > EPSILON { (s.middle - s.left) / len } else { 0.5 };
            (s.left, s.middle, s.right) = (left, left + (right - left) * at, right);
        }
    }

    pub fn set_middle(&mut self, segment: usize, pos: f64) {
        if let Some(s) = self.segments.get_mut(segment) {
            s.middle = pos.clamp(s.left, s.right);
        }
    }

    /// 色標 `i` 兩側都設成固定色 `color`。
    pub fn set_stop_color(&mut self, i: usize, color: Rgba) {
        if i + 1 >= self.segments.len() {
            return;
        }
        (self.segments[i].right_color, self.segments[i].right_type) = (color, EndColor::Fixed);
        (self.segments[i + 1].left_color, self.segments[i + 1].left_type) = (color, EndColor::Fixed);
    }

    fn segment_at(&self, pos: f64) -> &Segment {
        let last = self.segments.len() - 1;
        let i = self.segments.iter().position(|s| pos < s.right).unwrap_or(last);
        &self.segments[i]
    }
}

fn linear_factor(middle: f64, pos: f64) -> f64 {
    if pos <= middle {
        if middle < EPSILON { 0.0 } else { 0.5 * pos / middle }
    } else {
        let (pos, middle) = (pos - middle, 1.0 - middle);
        if middle < EPSILON { 1.0 } else { 0.5 + 0.5 * pos / middle }
    }
}

fn curved_factor(middle: f64, pos: f64) -> f64 {
    if middle < EPSILON {
        1.0
    } else if 1.0 - middle < EPSILON {
        0.0
    } else {
        (-std::f64::consts::LN_2 * pos.ln() / middle.ln()).exp()
    }
}

/// R'G'B' → HSV(都在 0..1,色相也是)。
fn to_hsv(c: Rgba) -> [f64; 3] {
    let (r, g, b) = (c.r as f64, c.g as f64, c.b as f64);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let v = max;
    let s = if max > 0.0 { d / max } else { 0.0 };
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    [h, s, v]
}

fn from_hsv([h, s, v]: [f64; 3]) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let (i, f) = (h.floor(), h - h.floor());
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let (r, g, b) = match i as i32 % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [r as f32, g as f32, b as f32]
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

    fn ggr(kind: i32) -> Gradient {
        Gradient::parse_ggr(&format!("GIMP Gradient\nName: t\n1\n0.0 0.5 1.0 0 0 0 1 1 1 1 1 {kind} 0 0 0\n"), "f").unwrap()
    }

    #[test]
    fn the_default_gradient_runs_from_foreground_to_background() {
        let g = Gradient::fg_to_bg();
        let (fg, bg) = (Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
        assert_eq!(g.color_at(0.0, false, fg, bg), fg);
        assert_eq!(g.color_at(1.0, false, fg, bg), bg);
        assert_eq!(g.color_at(0.5, false, fg, bg).r, 0.5);
        // reverse swaps the ends; the transparent variant keeps the colour and drops alpha towards the end.
        assert_eq!(g.color_at(0.0, true, fg, bg), bg);
        let t = Gradient::fg_to_transparent().color_at(1.0, false, fg, bg);
        assert_eq!((t.r, t.a), (1.0, 0.0));
    }

    #[test]
    fn segment_curves_follow_the_gimp_factors() {
        // Linear, middle 0.5: the midpoint is half way; with the middle moved the half-way point moves with it.
        assert_eq!(ggr(0).color_at(0.25, false, BLACK, WHITE).r, 0.25);
        let g = Gradient::parse_ggr("GIMP Gradient\n1\n0 0.25 1 0 0 0 1 1 1 1 1 0 0\n", "f").unwrap();
        assert_eq!(g.color_at(0.25, false, BLACK, WHITE).r, 0.5);
        // Step: black until the middle, white from it.
        assert_eq!(ggr(5).color_at(0.49, false, BLACK, WHITE).r, 0.0);
        assert_eq!(ggr(5).color_at(0.5, false, BLACK, WHITE).r, 1.0);
        // Sine: (sin(-pi/2 + pi * 0.25) + 1) / 2.
        let sine = ggr(2).color_at(0.25, false, BLACK, WHITE).r as f64;
        assert!((sine - ((-std::f64::consts::FRAC_PI_2 + std::f64::consts::FRAC_PI_4).sin() + 1.0) / 2.0).abs() < 1e-6);
        // Curved with middle 0.5: exp(-ln2 * ln(pos) / ln(0.5)) = pos.
        assert!((ggr(1).color_at(0.3, false, BLACK, WHITE).r - 0.3).abs() < 1e-6);
        // Sphere increasing at 0.5: sqrt(1 - 0.5²).
        assert!((ggr(3).color_at(0.5, false, BLACK, WHITE).r - 0.75f32.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn hsv_segments_go_round_the_hue_circle_the_requested_way() {
        let red = "1 0 0 1";
        let blue = "0 0 1 1";
        let line = |dir: i32| format!("GIMP Gradient\n1\n0 0.5 1 {red} {blue} 0 {dir}\n");
        // Red (hue 0) to blue (hue 2/3): counter-clockwise goes up through green, clockwise down through magenta.
        let ccw = Gradient::parse_ggr(&line(1), "f").unwrap().color_at(0.5, false, BLACK, WHITE);
        let cw = Gradient::parse_ggr(&line(2), "f").unwrap().color_at(0.5, false, BLACK, WHITE);
        assert!(ccw.g > 0.99 && ccw.r < 0.01 && ccw.b < 0.01, "{ccw:?}");
        assert!(cw.g < 0.1 && cw.r > 0.9 && cw.b > 0.9, "{cw:?}");
    }

    #[test]
    fn a_ggr_file_is_checked() {
        assert!(Gradient::parse_ggr("nope", "f").is_err());
        assert!(Gradient::parse_ggr("GIMP Gradient\n0\n", "f").is_err());
        let g = Gradient::parse_ggr("GIMP Gradient\n1\n0 0.5 1 0 0 0 1 1 1 1 1 0 0\n", "file.ggr").unwrap();
        assert_eq!(g.name, "file.ggr");
    }
}
