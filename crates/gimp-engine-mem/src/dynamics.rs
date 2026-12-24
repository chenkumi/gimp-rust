//! 筆刷動態,移植自 GIMP(GPL-3.0-or-later):`app/core/gimpdynamicsoutput.c`
//! (`gimp_dynamics_output_get_linear_value` / `_angular_value`:啟用的輸入各自查曲線後取平均)、
//! `app/display/gimpmotionbuffer.c`(速度與方向)、`app/paint/gimppaintoptions.c` `gimp_paint_options_get_fade`,
//! 預設組合取自 `data/dynamics/*.gdyn`。
//!
//! 與 GIMP 的差異:只有大小、不透明度、角度三個輸出,自訂動態的曲線固定是直線;速度以**影像像素**計(GIMP 用螢幕像素,引擎不知道縮放);
//! 淡出長度固定 100 px、不重複不反向(GIMP 的預設值);沒有隨機、滾輪、旋轉輸入。

use gimp_engine::command::{CustomDynamics, Dynamics};

/// `VELOCITY_UNIT` 與 `SMOOTH_FACTOR`。
const VELOCITY_UNIT: f32 = 3.0;
const SMOOTH: f32 = 0.3;
/// `DEFAULT_FADE_LENGTH`。
const FADE_LENGTH: f32 = 100.0;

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
    pos: (f32, f32),
    time_ms: u32,
    delta_ms: f32,
}

impl Motion {
    pub fn begin(pos: (f32, f32), time_ms: u32, pressure: f32, tilt: (f32, f32)) -> Self {
        Self { pressure, velocity: 1.0, direction: 0.0, tilt, distance: 0.0, pos, time_ms, delta_ms: 0.0 }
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
            let raw = distance / self.delta_ms / VELOCITY_UNIT;
            let w = raw.min(SMOOTH);
            self.velocity = (self.velocity * (1.0 - w) + raw * w).min(1.0);
        }
        self.direction = (dy.atan2(dx) / std::f32::consts::TAU).rem_euclid(1.0);
        (self.pos, self.time_ms, self.distance) = (pos, time_ms, self.distance + distance);
        self
    }

    /// `t` = 0 回傳 `self`,1 回傳 `to`。
    pub fn lerp(&self, to: &Motion, t: f32) -> Motion {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Motion {
            pressure: mix(self.pressure, to.pressure),
            velocity: mix(self.velocity, to.velocity),
            distance: mix(self.distance, to.distance),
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

/// 傾斜方向轉成圈數(`gimp_dynamics_output_get_angular_value` 的 tilt 分支)。
fn tilt_turns((x, y): (f32, f32)) -> f32 {
    let t = if x == 0.0 {
        if y > 0.0 { 0.25 } else if y < 0.0 { 0.75 } else { 0.0 }
    } else {
        (-y / x).atan() / std::f32::consts::TAU + if x > 0.0 { 0.5 } else { 0.0 }
    };
    (t + 0.5).rem_euclid(1.0)
}

/// `gimp_dynamics_output_get_linear_value` / `_angular_value`:啟用的輸入取平均;沒有啟用的輸入回傳 `None`。
fn average(inputs: u8, m: &Motion, angular: bool) -> Option<f32> {
    let (tx, ty) = (m.tilt.0 / 90.0, m.tilt.1 / 90.0);
    let values = [
        (CustomDynamics::PRESSURE, m.pressure.clamp(0.0, 1.0)),
        (CustomDynamics::VELOCITY, 1.0 - m.velocity.clamp(0.0, 1.0)),
        (CustomDynamics::DIRECTION, if angular { m.direction } else { (m.direction + 0.5).rem_euclid(1.0) }),
        (CustomDynamics::TILT, if angular { tilt_turns(m.tilt) } else { (1.0 - tx.hypot(ty)).clamp(0.0, 1.0) }),
        (CustomDynamics::FADE, (m.distance / FADE_LENGTH).clamp(0.0, 1.0)),
    ];
    let used: Vec<f32> = values.iter().filter(|v| inputs & v.0 != 0).map(|v| v.1).collect();
    (!used.is_empty()).then(|| used.iter().sum::<f32>() / used.len() as f32)
}

pub(crate) fn factors(dynamics: Dynamics, m: &Motion) -> Factors {
    let none = Factors { size: 1.0, opacity: 1.0, angle: 0.0 };
    let pressure = m.pressure.clamp(0.0, 1.0);
    let fast = 1.0 - m.velocity.clamp(0.0, 1.0);
    let fade = (m.distance / FADE_LENGTH).clamp(0.0, 1.0);
    match dynamics {
        Dynamics::Off => none,
        Dynamics::PressureSize => Factors { size: pressure, ..none },
        Dynamics::PressureOpacity => Factors { opacity: curve(&PRESSURE_OPACITY, pressure), ..none },
        Dynamics::Basic => Factors { opacity: (pressure + fade) / 2.0, size: fast, angle: tilt_turns(m.tilt) },
        Dynamics::VelocityTapering => Factors { opacity: fast, size: fast, ..none },
        Dynamics::FadeTapering => Factors { opacity: fade, size: fade, ..none },
        Dynamics::TiltAngle => Factors { angle: tilt_turns(m.tilt), ..none },
        Dynamics::TrackDirection => Factors { angle: m.direction, ..none },
        Dynamics::Custom(c) => Factors {
            size: average(c.size, m, false).unwrap_or(1.0),
            opacity: average(c.opacity, m, false).unwrap_or(1.0),
            angle: average(c.angle, m, true).unwrap_or(0.0),
        },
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
    fn custom_dynamics_average_the_chosen_inputs() {
        let m = Motion::begin((0.0, 0.0), 0, 0.5, (0.0, 0.0));
        let c = CustomDynamics { size: CustomDynamics::PRESSURE | CustomDynamics::TILT, opacity: CustomDynamics::VELOCITY, angle: 0 };
        // 壓力 0.5 與直立的筆(1.0)平均;第一個事件速度是 1 → 0。
        assert_eq!(factors(Dynamics::Custom(c), &m), Factors { size: 0.75, opacity: 0.0, angle: 0.0 });
    }

    #[test]
    fn the_pressure_opacity_curve_passes_its_points() {
        for (x, y) in PRESSURE_OPACITY {
            assert!((curve(&PRESSURE_OPACITY, x) - y).abs() < 1e-5);
        }
    }
}
