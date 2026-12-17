use crate::viewport::Viewport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Warmup,
    /// 100% 縮放下沿圓形軌跡平移。
    Pan,
    /// 以視窗中心為錨點,在 0.1×–4× 之間縮放。
    ZoomSweep,
    /// 平移 + 每幀對視窗中心的區域做模糊(模擬濾鏡 / 筆刷持續修改影像)。
    PanWithBlur,
}

impl Phase {
    pub const MEASURED: [Phase; 3] = [Phase::Pan, Phase::ZoomSweep, Phase::PanWithBlur];

    pub fn name(self) -> &'static str {
        match self {
            Phase::Warmup => "warmup",
            Phase::Pan => "pan@100%",
            Phase::ZoomSweep => "zoom-sweep",
            Phase::PanWithBlur => "pan+blur",
        }
    }
}

const WARMUP_S: f32 = 1.5;
const PHASE_S: f32 = 4.0;

/// 決定性的自動化操作腳本:同一個時間 t 永遠得到同一個視口,兩個原型因此可比較。
pub struct Bench {
    img: (f32, f32),
    view: (f32, f32),
    pub stats: FrameStats,
}

impl Bench {
    pub fn new(img_w: u32, img_h: u32, view_w: f32, view_h: f32) -> Self {
        Self { img: (img_w as f32, img_h as f32), view: (view_w, view_h), stats: FrameStats::default() }
    }

    pub fn total_seconds() -> f32 {
        WARMUP_S + PHASE_S * Phase::MEASURED.len() as f32
    }

    pub fn phase_at(t: f32) -> Option<Phase> {
        if t < WARMUP_S {
            return Some(Phase::Warmup);
        }
        let i = ((t - WARMUP_S) / PHASE_S) as usize;
        Phase::MEASURED.get(i).copied()
    }

    /// 回傳 t 秒時的 (階段, 視口);腳本結束回傳 None。
    pub fn at(&self, t: f32) -> Option<(Phase, Viewport)> {
        let phase = Self::phase_at(t)?;
        let (iw, ih) = self.img;
        let (vw, vh) = self.view;
        let local = if phase == Phase::Warmup { t } else { (t - WARMUP_S) % PHASE_S };
        let vp = match phase {
            Phase::Warmup => Viewport::fit(iw, ih, vw, vh),
            Phase::Pan | Phase::PanWithBlur => {
                let a = local / PHASE_S * std::f32::consts::TAU;
                let (rx, ry) = ((iw - vw).max(0.0) * 0.4, (ih - vh).max(0.0) * 0.4);
                let (cx, cy) = (iw * 0.5, ih * 0.5);
                Viewport { zoom: 1.0, pan_x: -(cx + rx * a.cos() - vw * 0.5), pan_y: -(cy + ry * a.sin() - vh * 0.5) }
            }
            Phase::ZoomSweep => {
                let fit = Viewport::fit(iw, ih, vw, vh);
                let a = local / PHASE_S * std::f32::consts::TAU;
                let (lo, hi) = (0.1f32.ln(), 4.0f32.ln());
                let zoom = (lo + (hi - lo) * (0.5 - 0.5 * a.cos())).exp();
                let mut v = Viewport { zoom: fit.zoom, ..fit };
                v.zoom_at(vw * 0.5, vh * 0.5, zoom / fit.zoom);
                v
            }
        };
        Some((phase, vp))
    }

    /// 壓力階段每幀要模糊的原圖矩形(以視窗中心為準的 768×768)。
    pub fn blur_rect(vp: &Viewport, view_w: f32, view_h: f32) -> (u32, u32, u32, u32) {
        let (cx, cy) = vp.screen_to_image(view_w * 0.5, view_h * 0.5);
        let half = 384.0;
        ((cx - half).max(0.0) as u32, (cy - half).max(0.0) as u32, 768, 768)
    }
}

#[derive(Default)]
pub struct FrameStats {
    /// (階段, 幀間隔 ms, 本幀 CPU 工作 ms)
    samples: Vec<(Phase, f32, f32)>,
}

impl FrameStats {
    pub fn record(&mut self, phase: Phase, frame_ms: f32, work_ms: f32) {
        if phase != Phase::Warmup {
            self.samples.push((phase, frame_ms, work_ms));
        }
    }

    pub fn report(&self, label: &str) -> String {
        let mut out = format!("== {label} ==\n");
        out += &format!("{:<12} {:>6} {:>8} {:>8} {:>8} {:>8} {:>9}\n", "phase", "frames", "fps", "avg ms", "p95 ms", "max ms", "work ms");
        for phase in Phase::MEASURED {
            let mut dt: Vec<f32> = self.samples.iter().filter(|s| s.0 == phase).map(|s| s.1).collect();
            if dt.is_empty() {
                continue;
            }
            let work: f32 = self.samples.iter().filter(|s| s.0 == phase).map(|s| s.2).sum::<f32>() / dt.len() as f32;
            dt.sort_by(f32::total_cmp);
            let avg = dt.iter().sum::<f32>() / dt.len() as f32;
            let p95 = dt[((dt.len() as f32 * 0.95) as usize).min(dt.len() - 1)];
            out += &format!(
                "{:<12} {:>6} {:>8.1} {:>8.2} {:>8.2} {:>8.2} {:>9.2}\n",
                phase.name(),
                dt.len(),
                1000.0 / avg,
                avg,
                p95,
                dt[dt.len() - 1],
                work
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_is_deterministic_and_finite() {
        let b = Bench::new(8000, 6000, 1200.0, 800.0);
        assert_eq!(b.at(2.0), b.at(2.0));
        assert!(b.at(Bench::total_seconds() + 0.1).is_none());
        assert_eq!(Bench::phase_at(0.0), Some(Phase::Warmup));
        assert_eq!(Bench::phase_at(1.6), Some(Phase::Pan));
        assert_eq!(Bench::phase_at(6.0), Some(Phase::ZoomSweep));
        assert_eq!(Bench::phase_at(10.0), Some(Phase::PanWithBlur));
    }

    #[test]
    fn zoom_sweep_stays_in_range() {
        let b = Bench::new(8000, 6000, 1200.0, 800.0);
        let mut t = 5.5;
        while t < 9.4 {
            let (_, v) = b.at(t).unwrap();
            assert!(v.zoom > 0.09 && v.zoom < 4.1, "zoom {} at {t}", v.zoom);
            t += 0.1;
        }
    }
}
