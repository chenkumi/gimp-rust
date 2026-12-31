//! 筆刷動態,移植自 GIMP(GPL-3.0-or-later):`app/core/gimpdynamicsoutput.c`
//! (`gimp_dynamics_output_get_linear_value` / `_angular_value`:啟用的輸入各自查曲線後取平均)、
//! `app/display/gimpmotionbuffer.c`(速度與方向)、`app/paint/gimppaintoptions.c` `gimp_paint_options_get_fade`,
//! 預設組合取自 `data/dynamics/*.gdyn`。
//!
//! 與 GIMP 的差異:輸出與曲線的限制見 [`CustomDynamics`];速度以**影像像素**計(GIMP 用螢幕像素,引擎不知道縮放);
//! 淡出長度固定 100 px、不重複不反向(GIMP 的預設值);隨機輸入由位置決定(GIMP 用 `g_random`)。

use gimp_engine::command::{CustomDynamics, Dynamics};

/// `VELOCITY_UNIT` 與 `SMOOTH_FACTOR`。
const VELOCITY_UNIT: f32 = 3.0;
const SMOOTH: f32 = 0.3;

/// 指標目前的狀態;每個指標事件更新一次,印章之間線性內插。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Motion {
    pub pressure: f32,
    /// 0..=1;第一個事件是 1。
    pub velocity: f32,
    /// 移動方向(圈,0..1,0 = 向右、順時針)。
    pub direction: f32,
    pub tilt: (f32, f32),
    /// 從下筆起走過的距離(px)。
    pub distance: f32,
    /// Fade options;下筆時從筆刷設定帶入。
    pub fade: gimp_engine::command::Fade,
    pos: (f32, f32),
    time_ms: u32,
    delta_ms: f32,
    /// 顯示倍率(螢幕像素 / 影像像素)。
    pub zoom: f32,
}

impl Motion {
    pub fn begin(pos: (f32, f32), time_ms: u32, pressure: f32, tilt: (f32, f32)) -> Self {
        Self { pressure, velocity: 1.0, direction: 0.0, tilt, distance: 0.0, fade: Default::default(), pos, time_ms, delta_ms: 0.0, zoom: 1.0 }
    }

    pub fn next(mut self, pos: (f32, f32), time_ms: u32, pressure: f32, tilt: (f32, f32)) -> Self {
        let (dx, dy) = (pos.0 - self.pos.0, pos.1 - self.pos.1);
        let distance = dx.hypot(dy);
        (self.pressure, self.tilt) = (pressure, tilt);
        if distance == 0.0 {
            return self;
        }
        self.delta_ms = self.delta_ms * (1.0 - SMOOTH) + time_ms.saturating_sub(self.time_ms) as f32 * SMOOTH;
        if self.delta_ms > 0.0 {
            let raw = distance * self.zoom / self.delta_ms / VELOCITY_UNIT;
            let w = raw.min(SMOOTH);
            self.velocity = (self.velocity * (1.0 - w) + raw * w).min(1.0);
        }
        self.direction = (dy.atan2(dx) / std::f32::consts::TAU).rem_euclid(1.0);
        (self.pos, self.time_ms, self.distance) = (pos, time_ms, self.distance + distance);
        self
    }

    /// `gimp_paint_options_get_fade`:走過的距離除以淡出長度,超過 1 之後依重複方式。
    pub fn fade_position(&self) -> f32 {
        use gimp_engine::command::FadeRepeat as R;
        let mut pos = if self.fade.length > 0.0 { self.distance / self.fade.length } else { 1.0 };
        if pos > 1.0 {
            pos = match self.fade.repeat {
                R::None => 1.0,
                R::Truncate => 0.0,
                R::Triangular if (pos as i64) & 1 == 1 => 1.0 - pos.fract(),
                R::Triangular | R::Sawtooth => pos.fract(),
            };
        }
        if self.fade.reverse { 1.0 - pos } else { pos }
    }

    /// `t` = 0 回傳 `self`,1 回傳 `to`。
    pub fn lerp(&self, to: &Motion, t: f32) -> Motion {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Motion {
            pressure: mix(self.pressure, to.pressure),
            velocity: mix(self.velocity, to.velocity),
            distance: mix(self.distance, to.distance),
            fade: self.fade,
            ..*to
        }
    }
}

/// 一個印章的倍數;`angle` 是加到筆刷上的圈數。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Factors {
    pub size: f32,
    pub opacity: f32,
    pub angle: f32,
    pub hardness: f32,
    /// -1..1,套在長寬比上;`None` = 沒啟用。
    pub aspect: Option<f32>,
    /// `None` = 沒啟用(見 [`spacing`])。
    pub spacing: Option<f32>,
    pub flow: f32,
    pub rate: f32,
    /// 漸層上的位置;`None` = 顏色輸出沒啟用。
    pub color: Option<f32>,
    /// 取代筆刷力道;`None` = 沒啟用。
    pub force: Option<f32>,
    pub jitter: f32,
}

impl Default for Factors {
    fn default() -> Self {
        Self { size: 1.0, opacity: 1.0, angle: 0.0, hardness: 1.0, aspect: None, spacing: None, flow: 1.0, rate: 1.0, color: None, force: None, jitter: 1.0 }
    }
}

/// 動態間距(`gimp_brush_core_interpolate`):原本的間距是下限,上限是 200%。
pub(crate) fn spacing(base: f64, f: &Factors) -> f64 {
    f.spacing.map_or(base, |v| (base + (2.0 - base) * (1.0 - v as f64)).max(base))
}

/// 抖動的偏移(`gimp_brush_core_interpolate`):距離 [0, 抖動量 × 動態)、方向隨機,乘上筆刷的半寬 / 半高。
/// GIMP 用 `g_random`;這裡由位置決定。
pub(crate) fn jitter(amount: f32, f: &Factors, m: &Motion, half: (f64, f64)) -> (f64, f64) {
    let distance = (amount * f.jitter * random(m, 101)) as f64;
    let (sin, cos) = (random(m, 102) as f64 * std::f64::consts::TAU).sin_cos();
    (distance * sin * half.0, distance * cos * half.1)
}

/// `[0, 1)` 的值,由印章的位置與 `salt` 決定。
fn random(m: &Motion, salt: u32) -> f32 {
    let mut h = m.distance.to_bits() ^ m.pos.0.to_bits().rotate_left(11) ^ m.pos.1.to_bits().rotate_left(22) ^ salt.wrapping_mul(0x9e37_79b9);
    for _ in 0..3 {
        h = (h ^ (h >> 16)).wrapping_mul(0x45d9_f3b5);
    }
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// `Pressure Opacity` 的壓力曲線控制點(`data/dynamics/Basic/Pressure-Opacity.gdyn`)。
const PRESSURE_OPACITY: [(f32, f32); 4] = [(0.0, 0.0), (0.277533, 0.14359), (0.682819, 0.825641), (1.0, 1.0)];

/// 控制點之間用 Catmull-Rom 風格的三次曲線(`gimpcurve.c` `gimp_curve_plot`:切線取相鄰兩點的斜率,端點用單側)。
fn curve(points: &[(f32, f32)], x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let n = points.len();
    let i = points.windows(2).position(|w| x <= w[1].0).unwrap_or(n - 2);
    let (p1, p2) = (points[i], points[i + 1]);
    let dx = p2.0 - p1.0;
    if dx <= 0.0 {
        return p1.1;
    }
    let chord = (p2.1 - p1.1) / dx;
    let slope = |a: (f32, f32), b: (f32, f32)| (b.1 - a.1) / (b.0 - a.0);
    let m1 = if i > 0 { slope(points[i - 1], p2) } else { chord };
    let m2 = if i + 2 < n { slope(p1, points[i + 2]) } else { chord };
    let t = (x - p1.0) / dx;
    let (t2, t3) = (t * t, t * t * t);
    let y = (2.0 * t3 - 3.0 * t2 + 1.0) * p1.1 + (t3 - 2.0 * t2 + t) * dx * m1 + (-2.0 * t3 + 3.0 * t2) * p2.1 + (t3 - t2) * dx * m2;
    y.clamp(0.0, 1.0)
}

/// 自訂曲線的取樣表上線性內插(`gimp_curve_map_value_inline`)。
fn sampled(curve: &[u8], x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0) * (curve.len() - 1) as f32;
    let i = (t as usize).min(curve.len() - 2);
    let f = t - i as f32;
    (curve[i] as f32 * (1.0 - f) + curve[i + 1] as f32 * f) / 255.0
}

/// 傾斜方向轉成圈數(`gimp_dynamics_output_get_angular_value` 的 tilt 分支)。
fn tilt_turns((x, y): (f32, f32)) -> f32 {
    let t = if x == 0.0 {
        if y > 0.0 { 0.25 } else if y < 0.0 { 0.75 } else { 0.0 }
    } else {
        (-y / x).atan() / std::f32::consts::TAU + if x > 0.0 { 0.5 } else { 0.0 }
    };
    (t + 0.5).rem_euclid(1.0)
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Linear,
    Angular,
    Aspect,
}

/// `gimp_dynamics_output_get_linear_value` / `_angular_value` / `_aspect_value`:啟用的輸入各自查曲線後取平均;
/// 沒有啟用的輸入回傳 `None`。
fn average(c: &CustomDynamics, output: usize, m: &Motion, kind: Kind) -> Option<f32> {
    let inputs = c.inputs[output];
    if inputs == 0 {
        return None;
    }
    let (tx, ty) = (m.tilt.0 / 90.0, m.tilt.1 / 90.0);
    let fast = m.velocity.clamp(0.0, 1.0);
    let mut sign = 1.0;
    let (mut total, mut count) = (0.0, 0);
    for i in 0..CustomDynamics::INPUTS {
        let bit = 1u8 << i;
        if inputs & bit == 0 {
            continue;
        }
        let x = match bit {
            CustomDynamics::PRESSURE => m.pressure,
            CustomDynamics::VELOCITY => if kind == Kind::Aspect { fast } else { 1.0 - fast },
            CustomDynamics::DIRECTION => if kind == Kind::Linear { (m.direction + 0.5).rem_euclid(1.0) } else { m.direction },
            CustomDynamics::TILT => match kind {
                Kind::Angular => tilt_turns(m.tilt),
                Kind::Linear => 1.0 - tx.hypot(ty),
                Kind::Aspect => tx.abs().max(ty.abs()),
            },
            CustomDynamics::FADE => m.fade_position(),
            _ => random(m, output as u32),
        };
        let mut v = sampled(&c.curves[output][i], x);
        // 長寬比的方向輸入只決定正負號。
        if kind == Kind::Aspect && bit == CustomDynamics::DIRECTION {
            if v > 0.875 || (v > 0.0 && v < 0.125) || (v > 0.375 && v < 0.625) {
                sign = -1.0;
            }
            v = 1.0;
        }
        total += v;
        count += 1;
    }
    (count > 0).then_some(sign * total / count as f32)
}

pub(crate) fn factors(dynamics: Dynamics, m: &Motion) -> Factors {
    let none = Factors::default();
    let pressure = m.pressure.clamp(0.0, 1.0);
    let fast = 1.0 - m.velocity.clamp(0.0, 1.0);
    let fade = m.fade_position();
    match dynamics {
        Dynamics::Off => none,
        Dynamics::PressureSize => Factors { size: pressure, ..none },
        Dynamics::PressureOpacity => Factors { opacity: curve(&PRESSURE_OPACITY, pressure), ..none },
        Dynamics::Basic => Factors { opacity: (pressure + fade) / 2.0, size: fast, angle: tilt_turns(m.tilt), ..none },
        Dynamics::VelocityTapering => Factors { opacity: fast, size: fast, ..none },
        Dynamics::FadeTapering => Factors { opacity: fade, size: fade, ..none },
        Dynamics::TiltAngle => Factors { angle: tilt_turns(m.tilt), ..none },
        Dynamics::TrackDirection => Factors { angle: m.direction, ..none },
        Dynamics::Custom(c) => {
            let linear = |output| average(&c, output, m, Kind::Linear);
            Factors {
                size: linear(CustomDynamics::SIZE).unwrap_or(1.0),
                opacity: linear(CustomDynamics::OPACITY).unwrap_or(1.0),
                angle: average(&c, CustomDynamics::ANGLE, m, Kind::Angular).unwrap_or(0.0),
                hardness: linear(CustomDynamics::HARDNESS).unwrap_or(1.0),
                aspect: average(&c, CustomDynamics::ASPECT, m, Kind::Aspect),
                spacing: linear(CustomDynamics::SPACING),
                flow: linear(CustomDynamics::FLOW).unwrap_or(1.0),
                rate: linear(CustomDynamics::RATE).unwrap_or(1.0),
                color: linear(CustomDynamics::COLOR),
                force: linear(CustomDynamics::FORCE),
                jitter: linear(CustomDynamics::JITTER).unwrap_or(1.0),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_follow_their_inputs() {
        let mut m = Motion::begin((0.0, 0.0), 0, 0.5, (0.0, 0.0));
        assert_eq!(factors(Dynamics::PressureSize, &m).size, 0.5);
        assert_eq!(factors(Dynamics::VelocityTapering, &m).size, 0.0, "the first event counts as fast");
        m = m.next((50.0, 0.0), 1000, 0.5, (0.0, 0.0));
        // 300 ms 的平滑時間走 50 px:50 / 300 / 3 = 0.0556,與上一個值 1.0 混合。
        assert!((m.velocity - 0.9475).abs() < 1e-3, "{}", m.velocity);
        assert_eq!((m.distance, factors(Dynamics::FadeTapering, &m).size), (50.0, 0.5));
        assert_eq!(m.next((50.0, 10.0), 1100, 0.5, (0.0, 0.0)).direction, 0.25);
    }

    #[test]
    fn custom_dynamics_average_the_chosen_inputs_through_their_curves() {
        let m = Motion::begin((0.0, 0.0), 0, 0.5, (0.0, 0.0));
        let mut c = CustomDynamics::default();
        c.inputs[CustomDynamics::SIZE] = CustomDynamics::PRESSURE | CustomDynamics::TILT;
        c.inputs[CustomDynamics::OPACITY] = CustomDynamics::VELOCITY;
        c.inputs[CustomDynamics::HARDNESS] = CustomDynamics::PRESSURE;
        c.curves[CustomDynamics::HARDNESS][0] = std::array::from_fn(|k| if k == CustomDynamics::SAMPLES - 1 { 255 } else { 0 });
        let f = factors(Dynamics::Custom(c), &m);
        // 壓力 0.5 與直立的筆(1.0)平均(直線曲線);第一個事件速度是 1 → 0。
        assert!((f.size - 0.75).abs() < 0.005, "{}", f.size);
        assert_eq!((f.opacity, f.hardness, f.angle, f.flow), (0.0, 0.0, 0.0, 1.0));
        assert_eq!((f.aspect, f.spacing), (None, None));
        assert_eq!(spacing(0.1, &Factors { spacing: Some(0.0), ..f }), 2.0);
        assert_eq!(spacing(0.1, &Factors { spacing: Some(1.0), ..f }), 0.1);
    }

    #[test]
    fn the_pressure_opacity_curve_passes_its_points() {
        for (x, y) in PRESSURE_OPACITY {
            assert!((curve(&PRESSURE_OPACITY, x) - y).abs() < 1e-5);
        }
    }
}
