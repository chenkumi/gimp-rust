//! Curves 對話框背後的編輯模型:五條曲線(Value、Red、Green、Blue、Alpha)的控制點與滑鼠編輯規則。
//!
//! 來源(GPL-3.0-or-later):`app/widgets/gimpcurveview.c`(`button_press`:按下時取 16 像素內最近的點,沒有就在該處加點、
//! 並記下左右鄰點的 x 當作拖曳界線與抓取偏移;`motion_notify`:拖曳中的點 x 必須嚴格落在左右鄰點之間,否則刪掉該點;
//! `constrain` 把 y 吸到曲線上;`key_press`:左右選鄰點、上下以 1/255(Shift 16/255)移動、Delete 刪除),
//! `app/core/gimpcurve.c`(`get_closest_point`:距離相同取索引小的、`add_point`、`set_point` 夾在鄰點 x 之間)。
//!
//! 控制點可標為角點(`gimp_curve_set_point_type`:新點沿用選取點的型別,按下既有的點不變);角點引擎端不跟鄰點平滑。
//! 未對齊:沒有自由繪製曲線;控制點上限 64 個(引擎的 `curve_points`),GIMP 沒有上限;游標座標讀數按住時顯示游標位置,
//! 放開後顯示選取點的座標(沒有懸停讀數)。

use gimp_engine_mem::curve_samples_typed;

pub const CHANNELS: [(&str, &str); 5] = [("value", "Value"), ("red", "Red"), ("green", "Green"), ("blue", "Blue"), ("alpha", "Alpha")];
/// 引擎 `gimp:curves` 每條曲線的控制點上限。
pub const MAX_POINTS: usize = 64;
/// `POINT_MAX_DISTANCE`:抓取控制點的螢幕像素距離。
pub const GRAB_DISTANCE: f64 = 16.0;

type Curve = Vec<(f64, f64)>;

fn identity() -> Curve {
    vec![(0.0, 0.0), (1.0, 1.0)]
}

/// 正在拖曳的點:抓取偏移與左右鄰點的 x(`view->leftmost` / `rightmost`,端點用 −1 與 2)。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grab {
    offset: (f64, f64),
    left: f64,
    right: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CurveEditor {
    curves: [Curve; 5],
    /// 與 `curves` 的點一一對應:是否為角點。
    corners: [Vec<bool>; 5],
    channel: usize,
    selected: Option<usize>,
    grab: Option<Grab>,
    /// 曲線有改過就加一,畫面用它判斷何時重畫。
    pub serial: u64,
    /// 背景直方圖用對數刻度(`gimp_histogram_view_set_scale`)。
    pub log_scale: bool,
    /// The colour last picked from the image, per channel (`gimp_curves_tool_color_picked`); the graph marks the
    /// current channel's.
    picked: [Option<f64>; 5],
}

impl Default for CurveEditor {
    fn default() -> Self {
        Self { curves: std::array::from_fn(|_| identity()), corners: std::array::from_fn(|_| vec![false; 2]), channel: 0, selected: None, grab: None, serial: 0, log_scale: false, picked: [None; 5] }
    }
}

impl CurveEditor {
    pub fn channel(&self) -> usize {
        self.channel
    }

    pub fn set_channel(&mut self, channel: usize) {
        if channel < 5 && channel != self.channel {
            self.channel = channel;
            self.selected = None;
            self.grab = None;
            self.serial += 1;
        }
    }

    pub fn points(&self) -> &[(f64, f64)] {
        &self.curves[self.channel]
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// 目前這條曲線的 256 個取樣(畫曲線用)。
    pub fn samples(&self) -> Vec<f64> {
        let typed: Vec<_> = self.points().iter().zip(&self.corners[self.channel]).map(|(p, &c)| (p.0, p.1, c)).collect();
        curve_samples_typed(&typed)
    }

    /// 這條曲線是否和預設(對角線)不同。
    pub fn changed(&self, channel: usize) -> bool {
        self.curves[channel] != identity() || self.corners[channel].iter().any(|&c| c)
    }

    pub fn toggle_log_scale(&mut self) {
        self.log_scale = !self.log_scale;
        self.serial += 1;
    }

    /// 選取的點是不是角點。
    pub fn selected_is_corner(&self) -> bool {
        self.selected.is_some_and(|i| self.corners[self.channel].get(i).copied().unwrap_or(false))
    }

    /// 切換選取點的型別(平滑 / 角點)。
    pub fn toggle_corner(&mut self) {
        if let Some(i) = self.selected {
            let c = &mut self.corners[self.channel][i];
            *c = !*c;
            self.serial += 1;
        }
    }

    pub fn reset_channel(&mut self) {
        self.curves[self.channel] = identity();
        self.corners[self.channel] = vec![false; 2];
        self.selected = None;
        self.grab = None;
        self.serial += 1;
    }

    /// `gimp:curves` 的參數:每條曲線的點數與座標。
    pub fn args(&self) -> Vec<(&'static str, f64)> {
        let mut out = Vec::new();
        for (c, (key, _)) in CHANNELS.iter().enumerate() {
            let pts = &self.curves[c];
            out.push((arg_key(key, "n", 0), pts.len() as f64));
            for (i, &(x, y)) in pts.iter().enumerate() {
                out.push((arg_key(key, "x", i), x));
                out.push((arg_key(key, "y", i), y));
                out.push((arg_key(key, "c", i), if self.corners[c][i] { 1.0 } else { 0.0 }));
            }
        }
        out
    }

    /// [`Self::args`] 的反向:編輯堆疊裡的 Curves 濾鏡時載入它的曲線。
    pub fn load(&mut self, args: &[(String, f64)]) {
        let get = |name: &str| args.iter().find(|(k, _)| k == name).map(|&(_, v)| v);
        for (c, (key, _)) in CHANNELS.iter().enumerate() {
            let n = get(arg_key(key, "n", 0)).map_or(0, |v| v as usize).min(MAX_POINTS);
            let mut points = identity();
            let mut corners = vec![false; 2];
            if n >= 2 {
                points = (0..n).map(|i| (get(arg_key(key, "x", i)).unwrap_or(1.0), get(arg_key(key, "y", i)).unwrap_or(1.0))).collect();
                corners = (0..n).map(|i| get(arg_key(key, "c", i)).is_some_and(|v| v != 0.0)).collect();
            }
            (self.curves[c], self.corners[c]) = (points, corners);
        }
        (self.selected, self.grab) = (None, None);
        self.serial += 1;
    }

    /// 一條曲線的文字形式(筆刷動態的選項):每點 `x,y`(百分比),角點再加 `,c`,以空白分隔。
    pub fn to_text(&self) -> String {
        let percent = |v: f64| (v * 1000.0).round() / 10.0;
        let points = self.points().iter().zip(&self.corners[self.channel]);
        points.map(|(&(x, y), &c)| format!("{},{}{}", percent(x), percent(y), if c { ",c" } else { "" })).collect::<Vec<_>>().join(" ")
    }

    /// [`Self::to_text`] 的反向;也接受舊的形式(x = 0、25、50、75、100 的五個高度)。讀不懂的是直線。
    pub fn from_text(text: &str) -> Self {
        let number = |v: &str| v.parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 100.0) / 100.0);
        let words: Vec<&str> = text.split_whitespace().collect();
        let points: Option<Vec<((f64, f64), bool)>> = if text.contains(',') {
            words.iter().map(|w| {
                let mut parts = w.split(',');
                Some(((number(parts.next()?)?, number(parts.next()?)?), parts.next() == Some("c")))
            }).collect()
        } else if words.len() == 5 {
            words.iter().enumerate().map(|(i, w)| Some(((i as f64 * 0.25, number(w)?), false))).collect()
        } else {
            None
        };
        let mut editor = Self::default();
        if let Some(mut points) = points.filter(|p| (2..=MAX_POINTS).contains(&p.len())) {
            points.sort_by(|a, b| a.0.0.total_cmp(&b.0.0));
            (editor.curves[0], editor.corners[0]) = points.into_iter().unzip();
        }
        editor
    }

    /// 曲線在 `x` 的高度(`gimp_curve_map_value`)。
    fn height_at(&self, x: f64) -> f64 {
        let s = self.samples();
        let t = x.clamp(0.0, 1.0) * (s.len() - 1) as f64;
        let (i, f) = (t.floor() as usize, t.fract());
        if i + 1 >= s.len() { s[s.len() - 1] } else { s[i] * (1.0 - f) + s[i + 1] * f }
    }

    /// `gimp_curve_get_closest_point`:距離不超過 `max` 的最近一點,距離相同取索引小的。
    fn closest(&self, x: f64, y: f64, max: f64) -> Option<usize> {
        let mut best = None;
        let mut d2 = max * max;
        for (i, &(px, py)) in self.points().iter().enumerate().rev() {
            let p = (x - px).powi(2) + (y - py).powi(2);
            if p <= d2 {
                best = Some(i);
                d2 = p;
            }
        }
        best
    }

    /// 按下(`x`、`y` 為 0..1,y 向上,`size` 是圖的像素邊長,`constrain` = Ctrl)。
    pub fn press(&mut self, x: f64, y: f64, size: f64, constrain: bool) {
        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        let near = self.closest(x, y, GRAB_DISTANCE / size.max(1.0));
        let inherit = self.selected_is_corner();
        let i = match near {
            Some(i) => i,
            None if self.points().len() >= MAX_POINTS => return,
            None => {
                let y = if constrain { self.height_at(x) } else { y };
                let pts = &mut self.curves[self.channel];
                let i = pts.iter().position(|p| p.0 > x).unwrap_or(pts.len());
                pts.insert(i, (x, y));
                self.corners[self.channel].insert(i, inherit);
                i
            }
        };
        let pts = self.points();
        let left = if i > 0 { pts[i - 1].0 } else { -1.0 };
        let right = pts.get(i + 1).map_or(2.0, |p| p.0);
        let (px, py) = pts[i];
        self.grab = Some(Grab { offset: (px - x, py - y), left, right });
        self.selected = Some(i);
        self.serial += 1;
    }

    /// 拖曳:點的 x 要嚴格落在左右鄰點之間,否則刪掉它。
    pub fn drag(&mut self, x: f64, y: f64, constrain: bool) {
        let (Some(g), Some(i)) = (self.grab, self.selected) else { return };
        let x = (x + g.offset.0).clamp(0.0, 1.0);
        let mut y = (y + g.offset.1).clamp(0.0, 1.0);
        if constrain {
            y = self.height_at(x);
        }
        if x > g.left && x < g.right {
            let pts = &mut self.curves[self.channel];
            // `gimp_curve_set_point`:夾在相鄰點的 x 之間。
            let lo = if i > 0 { pts[i - 1].0 } else { 0.0 };
            let hi = pts.get(i + 1).map_or(1.0, |p| p.0);
            pts[i] = (x.clamp(lo, hi), y);
        } else {
            self.curves[self.channel].remove(i);
            self.corners[self.channel].remove(i);
            self.selected = None;
            self.grab = None;
        }
        self.serial += 1;
    }

    pub fn release(&mut self) {
        self.grab = None;
    }

    /// A colour picked from the image: its value on every channel (`alpha` = `None` without an alpha channel).
    pub fn pick(&mut self, rgb: [f64; 3], alpha: Option<f64>) {
        let [r, g, b] = rgb;
        self.picked = [Some(r.max(g).max(b)), Some(r), Some(g), Some(b), alpha];
    }

    pub fn picked(&self) -> Option<f64> {
        self.picked[self.channel]
    }

    /// `gimp_curves_tool_button_release`: a point where the picked value is, on the current channel (Shift) or on every
    /// channel (Ctrl). It lies on the curve as it is, so nothing changes until it is moved.
    pub fn add_picked(&mut self, all: bool) {
        let (channel, corner) = (self.channel, self.selected_is_corner());
        for c in if all { 0..5 } else { channel..channel + 1 } {
            let Some(x) = self.picked[c] else { continue };
            self.channel = c;
            let found = self.points().iter().position(|p| (p.0 - x).abs() < 1e-6);
            let i = match found {
                Some(i) => i,
                None if self.points().len() >= MAX_POINTS => continue,
                None => {
                    let y = self.height_at(x);
                    let i = self.points().iter().position(|p| p.0 > x).unwrap_or(self.points().len());
                    self.curves[c].insert(i, (x, y));
                    self.corners[c].insert(i, corner);
                    i
                }
            };
            if c == channel {
                self.selected = Some(i);
            }
        }
        self.channel = channel;
        self.serial += 1;
    }

    /// 方向鍵與 Delete(`gimp_curve_view_key_press`):左右換選取點,上下移動 y,Delete 刪除。回傳是否處理。
    pub fn key(&mut self, key: CurveKey, shift: bool) -> bool {
        let (Some(i), None) = (self.selected, self.grab) else { return false };
        let n = self.points().len();
        match key {
            CurveKey::Left if i > 0 => self.selected = Some(i - 1),
            CurveKey::Right if i + 1 < n => self.selected = Some(i + 1),
            CurveKey::Up | CurveKey::Down => {
                let step = if shift { 16.0 / 255.0 } else { 1.0 / 255.0 };
                let p = &mut self.curves[self.channel][i];
                p.1 = (p.1 + if key == CurveKey::Up { step } else { -step }).clamp(0.0, 1.0);
            }
            CurveKey::Delete => {
                self.curves[self.channel].remove(i);
                self.corners[self.channel].remove(i);
                self.selected = None;
            }
            _ => return false,
        }
        self.serial += 1;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveKey {
    Left,
    Right,
    Up,
    Down,
    Delete,
}


/// `ApplyProcedure` 的參數名要 `&'static str`:`value-n`、`red-x3` 這幾十個名字各只配置一次。
fn arg_key(channel: &str, axis: &str, i: usize) -> &'static str {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, OnceLock};
    static KEYS: OnceLock<Mutex<BTreeMap<String, &'static str>>> = OnceLock::new();
    let name = if axis == "n" { format!("{channel}-n") } else { format!("{channel}-{axis}{i}") };
    let mut keys = KEYS.get_or_init(Default::default).lock().unwrap();
    keys.entry(name.clone()).or_insert_with(|| Box::leak(name.into_boxed_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> CurveEditor {
        CurveEditor::default()
    }

    #[test]
    fn response_curve_text_round_trips_and_reads_the_old_five_heights() {
        let text = "0,0 75,25,c 100,100";
        assert_eq!(CurveEditor::from_text(text).to_text(), text);
        assert_eq!(CurveEditor::from_text("0 25 50 75 100").to_text(), "0,0 25,25 50,50 75,75 100,100");
        assert_eq!(CurveEditor::from_text("nonsense").to_text(), "0,0 100,100");
    }

    #[test]
    fn a_picked_colour_marks_and_adds_points_on_the_curves() {
        let mut e = editor();
        e.pick([0.25, 0.5, 0.75], None);
        assert_eq!(e.picked(), Some(0.75), "Value takes the largest channel");
        e.add_picked(false);
        assert_eq!((e.points().len(), e.selected()), (3, Some(1)));
        e.add_picked(true);
        e.set_channel(1);
        assert_eq!(e.points()[1], (0.25, 0.25));
        e.set_channel(4);
        assert_eq!((e.picked(), e.points().len()), (None, 2));
    }

    #[test]
    fn pressing_away_from_the_points_adds_one_at_that_height() {
        let mut e = editor();
        e.press(0.5, 0.8, 256.0, false);
        assert_eq!(e.points(), &[(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)]);
        assert_eq!(e.selected(), Some(1));
    }

    #[test]
    fn pressing_within_16_pixels_of_a_point_grabs_it_without_adding() {
        let mut e = editor();
        e.press(0.03, 0.03, 256.0, false); // 約 11 像素
        assert_eq!((e.points().len(), e.selected()), (2, Some(0)));
        e.drag(0.0, 0.4, false);
        // 抓取偏移:點原本在 (0, 0),按下在 (0.03, 0.03),所以拖到 (0, 0.4) 時點在 (−0.03 → 0, 0.37)。
        assert_eq!(e.points()[0].0, 0.0);
        assert!((e.points()[0].1 - 0.37).abs() < 1e-9);
    }

    #[test]
    fn dragging_a_point_onto_or_past_its_neighbour_deletes_it() {
        let mut e = editor();
        e.press(0.5, 0.5, 256.0, false);
        e.release();
        e.press(0.25, 0.25, 256.0, false);
        e.drag(0.5, 0.25, false); // x 等於右鄰點:不是嚴格小於,所以刪除
        assert_eq!(e.points(), &[(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)]);
        assert_eq!(e.selected(), None);
    }

    #[test]
    fn the_end_points_are_never_deleted_by_moving_sideways_inside_the_range() {
        let mut e = editor();
        e.press(0.0, 0.0, 256.0, false);
        e.drag(0.0, 0.3, false);
        assert_eq!(e.points(), &[(0.0, 0.3), (1.0, 1.0)]);
    }

    #[test]
    fn arrow_keys_move_the_selected_point_and_delete_removes_it() {
        let mut e = editor();
        e.press(0.5, 0.5, 256.0, false);
        e.release();
        assert!(e.key(CurveKey::Up, false));
        assert!((e.points()[1].1 - (0.5 + 1.0 / 255.0)).abs() < 1e-12);
        assert!(e.key(CurveKey::Right, false) && e.selected() == Some(2));
        assert!(e.key(CurveKey::Left, false) && e.key(CurveKey::Delete, false));
        assert_eq!(e.points().len(), 2);
        assert!(!e.key(CurveKey::Up, false), "nothing selected");
    }

    #[test]
    fn the_arguments_carry_every_channel_so_the_engine_sees_the_edited_curve() {
        let mut e = editor();
        e.press(0.5, 0.8, 256.0, false);
        let args = e.args();
        let get = |k: &str| args.iter().find(|a| a.0 == k).map(|a| a.1);
        assert_eq!((get("value-n"), get("value-x1"), get("value-y1")), (Some(3.0), Some(0.5), Some(0.8)));
        assert_eq!((get("alpha-n"), get("alpha-y1")), (Some(2.0), Some(1.0)));
    }

    #[test]
    fn at_most_64_points() {
        let mut e = editor();
        for i in 1..80 {
            e.press(i as f64 / 81.0, 0.5, 10000.0, false);
            e.release();
        }
        assert_eq!(e.points().len(), MAX_POINTS);
    }

    #[test]
    fn a_new_point_inherits_the_selected_points_type_and_the_flag_reaches_the_arguments() {
        let mut e = editor();
        e.press(0.5, 0.8, 1000.0, false);
        e.toggle_corner();
        e.release();
        e.press(0.8, 0.3, 1000.0, false);
        assert!(e.selected_is_corner());
        let args = e.args();
        let get = |k: &str| args.iter().find(|a| a.0 == k).map(|a| a.1);
        assert_eq!((get("value-c0"), get("value-c1"), get("value-c2")), (Some(0.0), Some(1.0), Some(1.0)));
        e.release();
        e.key(CurveKey::Delete, false);
        assert_eq!(e.args().iter().filter(|a| a.0.starts_with("value-c")).count(), 3);
    }
}
