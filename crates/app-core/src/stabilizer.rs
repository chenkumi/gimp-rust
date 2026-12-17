//! 筆劃穩定器:把指標的原始取樣整理成要交給引擎的點。
//!
//! 位置在引擎之外、`Session` 把指標移動轉成 `StrokeSegment` 之前;引擎只收取樣序列,不知道有穩定器。
//! 內建的實作與日後的 plugin 都實作 [`StrokeStabilizer`]。
//!
//! 實測的輸入有兩種相反的問題(見 `docs/engine-api-draft.md`〈筆劃穩定器〉):
//! 慢筆時相鄰事件只隔 1 到 2 點,整數座標的量化雜訊讓方向亂跳,要**濾掉**([`OneEuro`]);
//! 快甩時相鄰事件隔 40 到 115 點,折線有稜角,要**補曲線**([`CurveFill`])。
//!
//! 引擎的筆刷是破壞性的(畫上去收不回),所以這裡的演算法都不預看,輸出不會被日後的取樣修改。

pub type Pt = (f32, f32);

/// 一個原始指標取樣:影像座標與距筆劃開始的秒數。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawSample {
    pub pos: Pt,
    pub time: f32,
}

/// 整個筆劃不變的資訊。
#[derive(Clone, Copy, Debug)]
pub struct StrokeContext {
    /// 每個螢幕像素等於幾個影像像素(1 / 縮放),用來把影像座標換成螢幕像素。
    pub image_per_screen: f32,
    /// 補點的間距(影像像素)。
    pub step: f32,
}

/// 筆劃穩定器。每個筆劃使用一個新的實例,按 `begin` → 多次 `push` → `finish` 的順序呼叫。
pub trait StrokeStabilizer: Send {
    /// 筆劃的第一個點(引擎已經在這裡畫了第一筆,不必輸出)。
    fn begin(&mut self, first: RawSample, ctx: &StrokeContext);
    /// 新的原始取樣;回傳接在已輸出點之後、要畫的點(可為空)。
    fn push(&mut self, sample: RawSample, ctx: &StrokeContext) -> Vec<Pt>;
    /// 指標放開:回傳收尾的點,讓筆劃停在指標最後的位置。
    fn finish(&mut self, ctx: &StrokeContext) -> Vec<Pt>;
}

/// 內建穩定器的種類,UI 用它切換;日後 plugin 會以同樣方式登錄。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StabilizerKind {
    /// 原始取樣點,直線相連。
    Raw,
    /// 只在長線段補曲線(修快甩的稜角)。
    Curve,
    /// 只做速度自適應低通(修慢筆的抖動)。預設:手測與 Smooth+Curve 看不出差別,而且較簡單。
    #[default]
    Smooth,
    /// 先低通再補曲線。
    SmoothCurve,
}

impl StabilizerKind {
    pub const ALL: [StabilizerKind; 4] =
        [StabilizerKind::Raw, StabilizerKind::Curve, StabilizerKind::Smooth, StabilizerKind::SmoothCurve];

    pub fn label(self) -> &'static str {
        match self {
            StabilizerKind::Raw => "Raw",
            StabilizerKind::Curve => "Curve",
            StabilizerKind::Smooth => "Smooth",
            StabilizerKind::SmoothCurve => "Smooth+Curve",
        }
    }

    pub fn create(self) -> Box<dyn StrokeStabilizer> {
        match self {
            StabilizerKind::Raw => Box::new(Passthrough),
            StabilizerKind::Curve => Box::new(CurveFill::default()),
            StabilizerKind::Smooth => Box::new(OneEuro::default()),
            StabilizerKind::SmoothCurve => Box::new(Chain::new(Box::new(OneEuro::default()), Box::new(CurveFill::default()))),
        }
    }
}

// ───────────────────────────── Passthrough ─────────────────────────────

/// 不處理:輸出就是輸入。
pub struct Passthrough;

impl StrokeStabilizer for Passthrough {
    fn begin(&mut self, _: RawSample, _: &StrokeContext) {}
    fn push(&mut self, s: RawSample, _: &StrokeContext) -> Vec<Pt> {
        vec![s.pos]
    }
    fn finish(&mut self, _: &StrokeContext) -> Vec<Pt> {
        Vec::new()
    }
}

// ───────────────────────────── One Euro ─────────────────────────────

/// One Euro filter(Casiez 等人 2012),在**螢幕像素**上運算:速度慢時截止頻率低、濾得重,
/// 速度快時截止頻率升高、幾乎不落後。位置的雜訊才不會被放大成方向的跳動。
pub struct OneEuro {
    /// 靜止時的截止頻率(Hz)。越小越平滑、越落後。
    pub min_cutoff: f32,
    /// 截止頻率隨速度(螢幕像素/秒)增加的係數。越大快筆越不落後。
    pub beta: f32,
    /// 速度估計本身的截止頻率(Hz)。
    pub d_cutoff: f32,
    state: Option<OneEuroState>,
    last_raw: Pt,
    last_out: Pt,
}

struct OneEuroState {
    x: Pt,
    dx: Pt,
    t: f32,
}

impl Default for OneEuro {
    fn default() -> Self {
        Self::new(1.5, 0.03)
    }
}

impl OneEuro {
    pub fn new(min_cutoff: f32, beta: f32) -> Self {
        Self { min_cutoff, beta, d_cutoff: 1.0, state: None, last_raw: (0.0, 0.0), last_out: (0.0, 0.0) }
    }

    fn alpha(cutoff: f32, dt: f32) -> f32 {
        let tau = 1.0 / (2.0 * std::f32::consts::PI * cutoff.max(1e-3));
        1.0 / (1.0 + tau / dt)
    }
}

impl StrokeStabilizer for OneEuro {
    fn begin(&mut self, first: RawSample, ctx: &StrokeContext) {
        let k = 1.0 / ctx.image_per_screen;
        self.state = Some(OneEuroState { x: (first.pos.0 * k, first.pos.1 * k), dx: (0.0, 0.0), t: first.time });
        self.last_raw = first.pos;
        self.last_out = first.pos;
    }

    fn push(&mut self, s: RawSample, ctx: &StrokeContext) -> Vec<Pt> {
        self.last_raw = s.pos;
        let Some(st) = self.state.as_mut() else {
            self.begin(s, ctx);
            return vec![s.pos];
        };
        let (k, ips) = (1.0 / ctx.image_per_screen, ctx.image_per_screen);
        let dt = (s.time - st.t).max(0.001);
        let x = (s.pos.0 * k, s.pos.1 * k);
        let a_d = Self::alpha(self.d_cutoff, dt);
        let raw_dx = ((x.0 - st.x.0) / dt, (x.1 - st.x.1) / dt);
        st.dx = (st.dx.0 + a_d * (raw_dx.0 - st.dx.0), st.dx.1 + a_d * (raw_dx.1 - st.dx.1));
        let speed = (st.dx.0 * st.dx.0 + st.dx.1 * st.dx.1).sqrt();
        let a = Self::alpha(self.min_cutoff + self.beta * speed, dt);
        st.x = (st.x.0 + a * (x.0 - st.x.0), st.x.1 + a * (x.1 - st.x.1));
        st.t = s.time;
        let out = (st.x.0 * ips, st.x.1 * ips);
        self.last_out = out;
        vec![out]
    }

    fn finish(&mut self, _: &StrokeContext) -> Vec<Pt> {
        // 低通會落後指標;放開時補一段直線,筆劃才停在指標最後的位置。
        let (dx, dy) = (self.last_raw.0 - self.last_out.0, self.last_raw.1 - self.last_out.1);
        if dx * dx + dy * dy > 1e-6 {
            vec![self.last_raw]
        } else {
            Vec::new()
        }
    }
}

// ───────────────────────────── Curve fill ─────────────────────────────

/// 在稀疏的點之間補曲線,修快甩的稜角。短於 [`Smoother::MIN_CHORD_SCREEN_PX`] 螢幕像素的線段維持直線。
#[derive(Default)]
pub struct CurveFill {
    smoother: Smoother,
    last: Pt,
}

impl StrokeStabilizer for CurveFill {
    fn begin(&mut self, first: RawSample, _: &StrokeContext) {
        self.smoother = Smoother::default();
        self.last = first.pos;
    }

    fn push(&mut self, s: RawSample, ctx: &StrokeContext) -> Vec<Pt> {
        let min_chord = Smoother::MIN_CHORD_SCREEN_PX * ctx.image_per_screen;
        let pts = self.smoother.segment(self.last, s.pos, ctx.step, min_chord);
        if !pts.is_empty() {
            self.last = s.pos;
        }
        pts
    }

    fn finish(&mut self, _: &StrokeContext) -> Vec<Pt> {
        Vec::new()
    }
}

/// 補曲線的核心:每段是穿過兩點的三次 Hermite 曲線。
///
/// 終點切線 = 本段方向再**朝前**轉半個「與前一段的轉角」(正在彎的曲線會繼續彎),下一段沿同一切線離開,
/// 所以接合處沒有折角,圓弧可以被還原。不預看,筆劃不會落後指標。
///
/// 實測:改用「前一段方向」當終點切線會讓每段變 S 形(鋸齒);對只有幾個像素長的線段做平滑會放大量化雜訊,
/// 所以短線段維持直線。
#[derive(Clone, Copy, Debug, Default)]
pub struct Smoother {
    heading: Option<Pt>,
    prev_chord: Option<Pt>,
}

impl Smoother {
    /// 短於這個長度(螢幕像素)的線段畫成直線:這種折角看不見,從它估出的轉角多半是量化雜訊。
    pub const MIN_CHORD_SCREEN_PX: f32 = 16.0;
    /// 外插的轉角上限(度),避免單一雜訊取樣把切線甩飛。
    const MAX_TURN_DEG: f32 = 45.0;

    /// 從 `a` 到 `b` 的點(不含 `a`、含 `b`),間距約 `step`;短於 `min_chord` 的線段為直線。
    pub fn segment(&mut self, a: Pt, b: Pt, step: f32, min_chord: f32) -> Vec<Pt> {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-3 {
            return Vec::new();
        }
        let chord = (dx / len, dy / len);
        let n = ((len / step.max(0.5)).ceil() as usize).clamp(1, 64);
        if len < min_chord {
            *self = Smoother::default();
            return (1..=n).map(|i| (a.0 + dx * i as f32 / n as f32, a.1 + dy * i as f32 / n as f32)).collect();
        }
        let rot = |v: Pt, ang: f32| (v.0 * ang.cos() - v.1 * ang.sin(), v.0 * ang.sin() + v.1 * ang.cos());
        let turn = self.prev_chord.map_or(0.0, |p| (p.0 * chord.1 - p.1 * chord.0).atan2(p.0 * chord.0 + p.1 * chord.1));
        let turn = turn.clamp(-Self::MAX_TURN_DEG.to_radians(), Self::MAX_TURN_DEG.to_radians());
        let end_dir = rot(chord, 0.5 * turn);
        // 沿前一條曲線抵達時的方向離開,除非它與本段方向差太多。
        let start_dir = match self.heading {
            Some(h) if h.0 * chord.0 + h.1 * chord.1 > 0.5 => h,
            _ => rot(chord, -0.5 * turn),
        };
        let (m0, m1) = ((start_dir.0 * len, start_dir.1 * len), (end_dir.0 * len, end_dir.1 * len));
        let pts = (1..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                let (t2, t3) = (t * t, t * t * t);
                let (h00, h10, h01, h11) = (2.0 * t3 - 3.0 * t2 + 1.0, t3 - 2.0 * t2 + t, -2.0 * t3 + 3.0 * t2, t3 - t2);
                (h00 * a.0 + h10 * m0.0 + h01 * b.0 + h11 * m1.0, h00 * a.1 + h10 * m0.1 + h01 * b.1 + h11 * m1.1)
            })
            .collect();
        self.heading = Some(end_dir);
        self.prev_chord = Some(chord);
        pts
    }
}

// ───────────────────────────── Chain ─────────────────────────────

/// 串接兩個穩定器:第一個的輸出當第二個的輸入。
pub struct Chain {
    first: Box<dyn StrokeStabilizer>,
    second: Box<dyn StrokeStabilizer>,
    last_time: f32,
}

impl Chain {
    pub fn new(first: Box<dyn StrokeStabilizer>, second: Box<dyn StrokeStabilizer>) -> Self {
        Self { first, second, last_time: 0.0 }
    }
}

impl StrokeStabilizer for Chain {
    fn begin(&mut self, first: RawSample, ctx: &StrokeContext) {
        self.last_time = first.time;
        self.first.begin(first, ctx);
        self.second.begin(first, ctx);
    }

    fn push(&mut self, s: RawSample, ctx: &StrokeContext) -> Vec<Pt> {
        self.last_time = s.time;
        let mid = self.first.push(s, ctx);
        mid.into_iter().flat_map(|p| self.second.push(RawSample { pos: p, time: s.time }, ctx)).collect()
    }

    fn finish(&mut self, ctx: &StrokeContext) -> Vec<Pt> {
        let t = self.last_time;
        let mid = self.first.finish(ctx);
        let mut out: Vec<Pt> = mid.into_iter().flat_map(|p| self.second.push(RawSample { pos: p, time: t }, ctx)).collect();
        out.extend(self.second.finish(ctx));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dist(a: Pt, b: Pt) -> f32 {
        ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
    }

    const CTX: StrokeContext = StrokeContext { image_per_screen: 1.0, step: 4.0 };

    /// 以固定間隔餵入 `points`,回傳完整輸出折線(含起點與收尾)。
    fn run(mut s: Box<dyn StrokeStabilizer>, points: &[Pt], dt: f32) -> Vec<Pt> {
        s.begin(RawSample { pos: points[0], time: 0.0 }, &CTX);
        let mut out = vec![points[0]];
        for (i, &p) in points.iter().enumerate().skip(1) {
            out.extend(s.push(RawSample { pos: p, time: i as f32 * dt }, &CTX));
        }
        out.extend(s.finish(&CTX));
        out
    }

    /// 折線的粗糙度:所有轉角(弧度)的絕對值總和。
    fn roughness(poly: &[Pt]) -> f32 {
        poly.windows(3)
            .filter_map(|w| {
                let (a, b) = ((w[1].0 - w[0].0, w[1].1 - w[0].1), (w[2].0 - w[1].0, w[2].1 - w[1].1));
                if (a.0 == 0.0 && a.1 == 0.0) || (b.0 == 0.0 && b.1 == 0.0) {
                    return None;
                }
                Some((a.0 * b.1 - a.1 * b.0).atan2(a.0 * b.0 + a.1 * b.1).abs())
            })
            .sum()
    }

    /// (最大折角度數, 彎曲方向翻轉次數)
    fn shape(poly: &[Pt]) -> (f32, usize) {
        let (mut worst, mut flips, mut sign) = (0.0f32, 0, 0.0f32);
        for w in poly.windows(3) {
            let (a, b) = ((w[1].0 - w[0].0, w[1].1 - w[0].1), (w[2].0 - w[1].0, w[2].1 - w[1].1));
            if (a.0 == 0.0 && a.1 == 0.0) || (b.0 == 0.0 && b.1 == 0.0) {
                continue;
            }
            let ang = (a.0 * b.1 - a.1 * b.0).atan2(a.0 * b.0 + a.1 * b.1);
            worst = worst.max(ang.abs().to_degrees());
            if ang.abs() > 0.02 {
                if sign != 0.0 && ang.signum() != sign {
                    flips += 1;
                }
                sign = ang.signum();
            }
        }
        (worst, flips)
    }

    /// 慢筆:沿斜直線移動,每個事件約 1.4 像素,座標量化成整數(實測的慢筆形態)。
    fn slow_quantised_line() -> Vec<Pt> {
        (0..200).map(|i| {
            let d = i as f32 * 1.4;
            ((d * 0.93).round(), (d * 0.37 + 100.0).round())
        }).collect()
    }

    #[test]
    fn passthrough_returns_the_input_unchanged() {
        let pts = slow_quantised_line();
        let out = run(Box::new(Passthrough), &pts, 0.016);
        assert_eq!(out, pts);
    }

    #[test]
    fn one_euro_removes_most_of_the_quantisation_jitter_of_a_slow_stroke() {
        let pts = slow_quantised_line();
        let raw = roughness(&pts);
        let out = run(Box::new(OneEuro::default()), &pts, 0.016);
        let smooth = roughness(&out);
        assert!(smooth < raw / 3.0, "roughness {raw:.1} rad raw, still {smooth:.1} rad after the filter");
        // 仍然貼著真正的直線(斜率 0.37/0.93)。
        let worst = out.iter().map(|p| {
            let (dx, dy) = (p.0, p.1 - 100.0);
            (dy * 0.93 - dx * 0.37).abs() // 直線方向單位化後的距離(0.93²+0.37²≈1)
        }).fold(0.0, f32::max);
        assert!(worst < 1.5, "wandered {worst:.2} px off the line");
    }

    #[test]
    fn one_euro_follows_a_fast_stroke_closely_and_ends_on_the_last_sample() {
        // 快甩:每 8 ms 移動 40 像素(5000 px/s)的直線。
        let pts: Vec<Pt> = (0..30).map(|i| (i as f32 * 40.0, 200.0 + i as f32 * 8.0)).collect();
        let out = run(Box::new(OneEuro::default()), &pts, 0.008);
        assert_eq!(*out.last().unwrap(), *pts.last().unwrap(), "must end on the pointer's last position");
        // 倒數第二個點(收尾前)落後指標不到 2 個事件的距離。
        let before_finish = out[out.len() - 2];
        assert!(dist(before_finish, *pts.last().unwrap()) < 60.0, "lags by {:.1} px", dist(before_finish, *pts.last().unwrap()));
    }

    #[test]
    fn curve_fill_makes_a_sparse_arc_smooth_and_leaves_short_chords_straight() {
        let (r, spacing) = (120.0f32, 40.0f32);
        let dtheta = spacing / r;
        let arc: Vec<Pt> = (0..14).map(|i| (r * (i as f32 * dtheta).sin(), r * (1.0 - (i as f32 * dtheta).cos()))).collect();
        let (raw_corner, _) = shape(&arc);
        let out = run(Box::new(CurveFill::default()), &arc, 0.008);
        let (corner, flips) = shape(&out);
        assert!(flips <= 2, "curvature flips: {flips} (a zigzag)");
        assert!(corner < raw_corner / 2.0, "corners were {raw_corner:.1} deg raw and still {corner:.1} deg");
        let worst = out.iter().map(|p| ((p.0.powi(2) + (p.1 - r).powi(2)).sqrt() - r).abs()).fold(0.0, f32::max);
        assert!(worst < 2.0, "wandered {worst:.2} px off the arc");

        // 慢筆的短線段不被平滑:輸出的每個點都在相鄰輸入點的連線上。
        let slow = slow_quantised_line();
        let out = run(Box::new(CurveFill::default()), &slow, 0.016);
        assert_eq!(out.len(), slow.len(), "1.4 px chords need no extra points at step 4");
    }

    #[test]
    fn curve_fill_joints_have_no_corner() {
        let mut s = Smoother::default();
        let first = s.segment((0.0, 0.0), (50.0, 0.0), 2.0, 16.0);
        let second = s.segment((50.0, 0.0), (90.0, 40.0), 2.0, 16.0);
        let arriving = (first[first.len() - 1].0 - first[first.len() - 2].0, first[first.len() - 1].1 - first[first.len() - 2].1);
        let leaving = (second[0].0 - 50.0, second[0].1);
        let cos = (arriving.0 * leaving.0 + arriving.1 * leaving.1) / (dist((0.0, 0.0), arriving) * dist((0.0, 0.0), leaving));
        assert!(cos > 0.95, "a visible corner at the joint: cos = {cos}");
        assert!(Smoother::default().segment((5.0, 5.0), (5.0, 5.0), 2.0, 16.0).is_empty());
    }

    #[test]
    fn every_kind_ends_where_the_pointer_ended_and_stays_finite() {
        let wavy: Vec<Pt> = (0..60).map(|i| (i as f32 * 12.0, 300.0 + 80.0 * (i as f32 * 0.3).sin())).collect();
        for kind in StabilizerKind::ALL {
            let out = run(kind.create(), &wavy, 0.008);
            assert!(out.iter().all(|p| p.0.is_finite() && p.1.is_finite()), "{kind:?} produced a non-finite point");
            let end = *out.last().unwrap();
            assert!(dist(end, *wavy.last().unwrap()) < 1.0, "{kind:?} ended {:.1} px from the pointer", dist(end, *wavy.last().unwrap()));
        }
    }

    #[test]
    fn zoom_scales_the_filter_with_screen_pixels() {
        // 同一條「螢幕上」的慢筆,在 4 倍縮小(1 螢幕像素 = 4 影像像素)下也要被濾順。
        let ctx = StrokeContext { image_per_screen: 4.0, step: 4.0 };
        let pts: Vec<Pt> = slow_quantised_line().iter().map(|p| (p.0 * 4.0, p.1 * 4.0)).collect();
        let mut s = OneEuro::default();
        s.begin(RawSample { pos: pts[0], time: 0.0 }, &ctx);
        let mut out = vec![pts[0]];
        for (i, &p) in pts.iter().enumerate().skip(1) {
            out.extend(s.push(RawSample { pos: p, time: i as f32 * 0.016 }, &ctx));
        }
        assert!(roughness(&out) < roughness(&pts) / 3.0);
    }
}
