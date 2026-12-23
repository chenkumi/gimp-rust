//! libmypaint 的筆刷引擎(`mypaint-brush.c`,非 legacy、感知空間的 `mypaint_brush_stroke_to_2`)。

use gimp_engine::command::MyPaintBrush;
use gimp_engine::Rgba;

use super::surface::{rgb_to_spectral, spectral_to_rgb, Dab, Surface, EPSILON};
use super::tables as s;

const RADIUS_MIN: f32 = 0.2;
const RADIUS_MAX: f32 = 1000.0;
const GRID_SIZE: f32 = 256.0;
const BUCKETS: usize = 64;

/// `rng-double.c`:Knuth 的 lagged Fibonacci 產生器(libmypaint 用的 KK=10、LL=7、QUALITY=19)。
struct Rng {
    state: [f64; 10],
    buf: [f64; 19],
    next: usize,
}

impl Rng {
    fn fill(state: &mut [f64; 10], out: &mut [f64]) {
        const KK: usize = 10;
        const LL: usize = 7;
        let sum = |a: f64, b: f64| (a + b) - (a + b).trunc();
        out[..KK].copy_from_slice(state);
        for j in KK..out.len() {
            out[j] = sum(out[j - KK], out[j - LL]);
        }
        let mut j = out.len();
        for i in 0..LL {
            state[i] = sum(out[j - KK], out[j - LL]);
            j += 1;
        }
        for i in LL..KK {
            state[i] = sum(out[j - KK], state[i - LL]);
            j += 1;
        }
    }

    fn new(seed: i64) -> Self {
        const KK: usize = 10;
        const LL: usize = 7;
        let sum = |a: f64, b: f64| (a + b) - (a + b).trunc();
        let ulp = (1.0 / (1u64 << 30) as f64) / (1u64 << 22) as f64;
        let mut u = [0.0f64; KK + KK - 1];
        let mut ss = 2.0 * ulp * ((seed & 0x3fff_ffff) + 2) as f64;
        for v in u.iter_mut().take(KK) {
            *v = ss;
            ss += ss;
            if ss >= 1.0 {
                ss -= 1.0 - 2.0 * ulp;
            }
        }
        u[1] += ulp;
        let (mut s, mut t) = (seed & 0x3fff_ffff, 6);
        while t > 0 {
            for j in (1..KK).rev() {
                u[j + j] = u[j];
                u[j + j - 1] = 0.0;
            }
            for j in (KK..=KK + KK - 2).rev() {
                u[j - (KK - LL)] = sum(u[j - (KK - LL)], u[j]);
                u[j - KK] = sum(u[j - KK], u[j]);
            }
            if s & 1 == 1 {
                for j in (1..=KK).rev() {
                    u[j] = u[j - 1];
                }
                u[0] = u[KK];
                u[LL] = sum(u[LL], u[KK]);
            }
            if s != 0 {
                s >>= 1;
            } else {
                t -= 1;
            }
        }
        let mut state = [0.0; KK];
        state[KK - LL..].copy_from_slice(&u[..LL]);
        state[..KK - LL].copy_from_slice(&u[LL..KK]);
        for _ in 0..10 {
            Self::fill(&mut state, &mut u);
        }
        Self { state, buf: [0.0; 19], next: 10 }
    }

    fn next(&mut self) -> f64 {
        if self.next >= 10 {
            Self::fill(&mut self.state, &mut self.buf);
            self.next = 0;
        }
        self.next += 1;
        self.buf[self.next - 1]
    }

    /// `rand_gauss`
    fn gauss(&mut self) -> f32 {
        let sum: f64 = (0..4).map(|_| self.next()).sum();
        (sum * 1.73205080757 - 3.46410161514) as f32
    }
}

/// `mod_arith`
fn wrap(a: f32, n: f32) -> f32 {
    a - n * (a / n).floor()
}

/// `smallest_angular_difference`
fn angle_difference(a: f32, b: f32) -> f32 {
    let d = wrap(b - a + 180.0, 360.0) - 180.0;
    d + if d > 180.0 { -360.0 } else if d < -180.0 { 360.0 } else { 0.0 }
}

fn exp_decay(time_constant: f32, t: f32) -> f32 {
    if time_constant <= 0.001 { 0.0 } else { (-t / time_constant).exp() }
}

pub(super) fn rgb_to_hsv([r, g, b]: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = [r, g, b].map(|v| v.clamp(0.0, 1.0));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let delta = max - min;
    if delta <= 0.0001 {
        return [0.0, 0.0, max];
    }
    let mut h = if r == max {
        let h = (g - b) / delta;
        if h < 0.0 { h + 6.0 } else { h }
    } else if g == max {
        2.0 + (b - r) / delta
    } else {
        4.0 + (r - g) / delta
    };
    h /= 6.0;
    [h, delta / max, max]
}

fn hsv_to_rgb([h, s, v]: [f32; 3]) -> [f32; 3] {
    let (h, s, v) = (h - h.floor(), s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    if s == 0.0 {
        return [v, v, v];
    }
    let hue = if h == 1.0 { 0.0 } else { h } * 6.0;
    let f = hue - hue.trunc();
    let (w, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match hue as i32 {
        0 => [v, t, w],
        1 => [q, v, w],
        2 => [w, v, t],
        3 => [w, q, v],
        4 => [t, w, v],
        _ => [v, w, q],
    }
}

pub(super) fn rgb_to_hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = [r, g, b].map(|v| v.clamp(0.0, 1.0));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    if max == min {
        return [0.0, 0.0, l];
    }
    let delta = max - min;
    let s = if l <= 0.5 { delta / (max + min) } else { delta / (2.0 - max - min) };
    let mut h = if r == max { (g - b) / delta } else if g == max { 2.0 + (b - r) / delta } else { 4.0 + (r - g) / delta };
    h /= 6.0;
    [if h < 0.0 { h + 1.0 } else { h }, s, l]
}

pub(super) fn hsl_to_rgb([h, s, l]: [f32; 3]) -> [f32; 3] {
    let (h, s, l) = (h - h.floor(), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    if s == 0.0 {
        return [l, l, l];
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let m1 = 2.0 * l - m2;
    [h * 6.0 + 2.0, h * 6.0, h * 6.0 - 2.0].map(|mut hue| {
        if hue > 6.0 {
            hue -= 6.0;
        } else if hue < 0.0 {
            hue += 6.0;
        }
        if hue < 1.0 {
            m1 + (m2 - m1) * hue
        } else if hue < 3.0 {
            m2
        } else if hue < 4.0 {
            m1 + (m2 - m1) * (4.0 - hue)
        } else {
            m1
        }
    })
}

/// `mix_colors`:兩個 RGBA 依 `fac` 混合,`paint` 是光譜混合的比重。
fn mix_colors(a: [f32; 4], b: [f32; 4], fac: f32, paint: f32) -> [f32; 4] {
    let (opa_a, opa_b) = (fac, 1.0 - fac);
    let mut out = [0.0, 0.0, 0.0, (opa_a * a[3] + opa_b * b[3]).clamp(0.0, 1.0)];
    let sfac_a = if a[3] == 0.0 { 0.0 } else { opa_a * a[3] / (a[3] + b[3] * opa_b) };
    if paint > 0.0 {
        let (sa, sb) = (rgb_to_spectral([a[0], a[1], a[2]]), rgb_to_spectral([b[0], b[1], b[2]]));
        let rgb = spectral_to_rgb(&std::array::from_fn(|i| sa[i].powf(sfac_a) * sb[i].powf(1.0 - sfac_a)));
        out[..3].copy_from_slice(&rgb);
    }
    if paint < 1.0 {
        for i in 0..3 {
            out[i] = out[i] * paint + (1.0 - paint) * (a[i] * opa_a + b[i] * opa_b);
        }
    }
    out
}

/// 一個設定:基準值加上每個輸入的折線(`MyPaintMapping`)。
#[derive(Clone, Default)]
struct Mapping {
    base: f32,
    curves: Vec<(usize, Vec<(f32, f32)>)>,
}

impl Mapping {
    fn value(&self, inputs: &[f32]) -> f32 {
        self.curves.iter().fold(self.base, |sum, (input, p)| {
            let x = inputs[*input];
            let ((mut x0, mut y0), (mut x1, mut y1)) = (p[0], p[1]);
            let mut i = 2;
            while i < p.len() && x > x1 {
                (x0, y0) = (x1, y1);
                (x1, y1) = p[i];
                i += 1;
            }
            sum + if x0 == x1 || y0 == y1 { y0 } else { (y1 * (x - x0) + y0 * (x1 - x)) / (x1 - x0) }
        })
    }
}

/// `MYPAINT_BRUSH_STATE_*`
#[derive(Clone, Copy, Default)]
struct State {
    x: f32,
    y: f32,
    pressure: f32,
    partial_dabs: f32,
    actual_radius: f32,
    actual_x: f32,
    actual_y: f32,
    norm_dx_slow: f32,
    norm_dy_slow: f32,
    speed1_slow: f32,
    speed2_slow: f32,
    stroke: f32,
    stroke_started: bool,
    custom_input: f32,
    dab_ratio: f32,
    dab_angle: f32,
    direction_dx: f32,
    direction_dy: f32,
    declination: f32,
    ascension: f32,
    viewzoom: f32,
    direction_angle_dx: f32,
    direction_angle_dy: f32,
    flip: f32,
    gridmap_x: f32,
    gridmap_y: f32,
    declination_x: f32,
    declination_y: f32,
    dabs_per_basic_radius: f32,
    dabs_per_actual_radius: f32,
    dabs_per_second: f32,
}

#[derive(Clone, Copy, Default)]
struct Bucket {
    smudge: [f32; 4],
    previous: [f32; 4],
    recentness: f32,
}

/// 一次內插步進的增量。
struct Step {
    ddab: f32,
    dx: f32,
    dy: f32,
    dpressure: f32,
    declination: f32,
    ascension: f32,
    dtime: f32,
    declination_x: f32,
    declination_y: f32,
}

pub(super) struct Brush {
    settings: Vec<Mapping>,
    /// 這一步各設定算出的值。
    values: [f32; 64],
    state: State,
    buckets: Vec<Bucket>,
    rng: Rng,
    random_input: f32,
    speed_gamma: [f32; 2],
    speed_m: [f32; 2],
    speed_q: [f32; 2],
    skip: f32,
    skip_last: (f32, f32),
    skipped_dtime: f64,
    reset_requested: bool,
}

impl Brush {
    /// `mypaint_brush_from_defaults` + 筆刷檔的設定 + GIMP 蓋上的顏色。
    pub fn new(brush: &MyPaintBrush, color: Rgba, has_alpha: bool) -> Self {
        let mut settings: Vec<Mapping> = s::SETTINGS.iter().map(|&(_, def)| Mapping { base: def, curves: Vec::new() }).collect();
        settings[s::OPAQUE_MULTIPLY].curves.push((0, vec![(0.0, 0.0), (1.0, 1.0)]));
        for setting in &brush.settings {
            let Some(id) = s::SETTINGS.iter().position(|(n, _)| *n == setting.name) else { continue };
            settings[id].base = setting.base;
            for (input, points) in &setting.inputs {
                let Some(input) = s::INPUTS.iter().position(|n| n == input) else { continue };
                settings[id].curves.retain(|c| c.0 != input);
                if points.len() >= 2 {
                    settings[id].curves.push((input, points.clone()));
                }
            }
        }
        if settings[s::RESTORE_COLOR].base == 0.0 {
            let hsv = rgb_to_hsv([color.r, color.g, color.b]);
            (settings[s::COLOR_H].base, settings[s::COLOR_S].base, settings[s::COLOR_V].base) = (hsv[0], hsv[1], hsv[2]);
        }
        if !has_alpha {
            settings[s::ERASER].base = 0.0;
        }
        // 本專案的透明度跟著顏色走(GIMP 這裡乘的是工具的 Opacity)。
        settings[s::OPAQUE].base *= color.a;
        // `settings_base_values_have_changed`
        let (mut speed_gamma, mut speed_m, mut speed_q) = ([0.0; 2], [0.0; 2], [0.0; 2]);
        for i in 0..2 {
            let gamma = settings[if i == 0 { s::SPEED1_GAMMA } else { s::SPEED2_GAMMA }].base.exp();
            let c1 = (45.0 + gamma).ln();
            let m = 0.015 * (45.0 + gamma);
            (speed_gamma[i], speed_m[i], speed_q[i]) = (gamma, m, 0.5 - m * c1);
        }
        let mut brush = Self {
            settings,
            values: [0.0; 64],
            state: State::default(),
            buckets: vec![Bucket::default(); BUCKETS],
            rng: Rng::new(1000),
            random_input: 0.0,
            speed_gamma,
            speed_m,
            speed_q,
            skip: 0.0,
            skip_last: (0.0, 0.0),
            skipped_dtime: 0.0,
            reset_requested: true,
        };
        brush.reset();
        brush
    }

    /// `brush_reset`
    fn reset(&mut self) {
        self.skip = 0.0;
        self.skip_last = (0.0, 0.0);
        self.skipped_dtime = 0.0;
        self.state = State { flip: -1.0, ..State::default() };
        self.buckets.fill(Bucket::default());
    }

    fn base(&self, id: usize) -> f32 {
        self.settings[id].base
    }

    /// `update_states_and_setting_values`
    fn update(&mut self, step: &Step) {
        let dtime = if step.dtime <= 0.0 { 0.001 } else { step.dtime };
        let base_radius = self.base(s::RADIUS_LOGARITHMIC).exp();
        let gain = self.base(s::PRESSURE_GAIN_LOG).exp();
        let threshold = self.base(s::STROKE_THRESHOLD);
        let brush_radius = self.base(s::RADIUS_LOGARITHMIC);
        let v = &self.values;
        let st = &mut self.state;
        st.x += step.dx;
        st.y += step.dy;
        st.pressure += step.dpressure;
        st.dabs_per_basic_radius = v[s::DABS_PER_BASIC_RADIUS];
        st.dabs_per_actual_radius = v[s::DABS_PER_ACTUAL_RADIUS];
        st.dabs_per_second = v[s::DABS_PER_SECOND];
        st.declination += step.declination;
        st.ascension += step.ascension;
        st.declination_x += step.declination_x;
        st.declination_y += step.declination_y;
        st.viewzoom = 1.0;
        {
            let (x, y) = (st.actual_x, st.actual_y);
            let size = v[s::GRIDMAP_SCALE].exp() * GRID_SIZE;
            st.gridmap_x = wrap((x * v[s::GRIDMAP_SCALE_X]).abs(), size) / size * GRID_SIZE;
            st.gridmap_y = wrap((y * v[s::GRIDMAP_SCALE_Y]).abs(), size) / size * GRID_SIZE;
            if x < 0.0 {
                st.gridmap_x = GRID_SIZE - st.gridmap_x;
            }
            if y < 0.0 {
                st.gridmap_y = GRID_SIZE - st.gridmap_y;
            }
        }
        if st.pressure <= 0.0 {
            st.pressure = 0.0;
        }
        let pressure = st.pressure;
        if !st.stroke_started && pressure > threshold + 0.0001 {
            st.stroke_started = true;
            st.stroke = 0.0;
        } else if st.stroke_started && pressure <= threshold * 0.9 + 0.0001 {
            st.stroke_started = false;
        }
        let norm_dx = step.dx / dtime * st.viewzoom;
        let norm_dy = step.dy / dtime * st.viewzoom;
        let norm_speed = norm_dx.hypot(norm_dy);
        let norm_dist = (step.dx / dtime / base_radius).hypot(step.dy / dtime / base_radius) * dtime;

        let direction = st.direction_dy.atan2(st.direction_dx);
        let direction_360 = st.direction_angle_dy.atan2(st.direction_angle_dx).to_degrees();
        // 順序同 `tables::INPUTS`。
        let inputs: [f32; 18] = [
            pressure * gain,
            (self.speed_gamma[0] + st.speed1_slow).ln() * self.speed_m[0] + self.speed_q[0],
            (self.speed_gamma[1] + st.speed2_slow).ln() * self.speed_m[1] + self.speed_q[1],
            self.random_input,
            st.stroke.min(1.0),
            wrap(direction.to_degrees() + 180.0, 180.0),
            st.declination,
            wrap(st.ascension + 180.0, 360.0) - 180.0,
            st.custom_input,
            (direction_360 + 360.0) % 360.0,
            angle_difference(st.ascension, wrap(direction_360 + 90.0, 360.0)),
            st.declination_x,
            st.declination_y,
            st.gridmap_x.clamp(0.0, GRID_SIZE),
            st.gridmap_y.clamp(0.0, GRID_SIZE),
            brush_radius - (base_radius / st.viewzoom).ln(),
            0.0,
            brush_radius,
        ];
        for (value, setting) in self.values.iter_mut().zip(&self.settings) {
            *value = setting.value(&inputs);
        }
        let v = &self.values;

        {
            let fac = 1.0 - exp_decay(v[s::SLOW_TRACKING_PER_DAB], step.ddab);
            st.actual_x += (st.x - st.actual_x) * fac;
            st.actual_y += (st.y - st.actual_y) * fac;
        }
        st.speed1_slow += (norm_speed - st.speed1_slow) * (1.0 - exp_decay(v[s::SPEED1_SLOWNESS], dtime));
        st.speed2_slow += (norm_speed - st.speed2_slow) * (1.0 - exp_decay(v[s::SPEED2_SLOWNESS], dtime));
        {
            let time_constant = ((v[s::OFFSET_BY_SPEED_SLOWNESS] * 0.01).exp() - 1.0).max(0.002);
            let fac = 1.0 - exp_decay(time_constant, dtime);
            st.norm_dx_slow += (norm_dx - st.norm_dx_slow) * fac;
            st.norm_dy_slow += (norm_dy - st.norm_dy_slow) * fac;
        }
        {
            let (mut dx, mut dy) = (step.dx * st.viewzoom, step.dy * st.viewzoom);
            let fac = 1.0 - exp_decay((v[s::DIRECTION_FILTER] * 0.5).exp() - 1.0, dx.hypot(dy));
            let (old_x, old_y) = (st.direction_dx, st.direction_dy);
            st.direction_angle_dx += (dx - st.direction_angle_dx) * fac;
            st.direction_angle_dy += (dy - st.direction_angle_dy) * fac;
            if (old_x - dx).powi(2) + (old_y - dy).powi(2) > (old_x + dx).powi(2) + (old_y + dy).powi(2) {
                (dx, dy) = (-dx, -dy);
            }
            st.direction_dx += (dx - st.direction_dx) * fac;
            st.direction_dy += (dy - st.direction_dy) * fac;
        }
        st.custom_input += (v[s::CUSTOM_INPUT] - st.custom_input) * (1.0 - exp_decay(v[s::CUSTOM_INPUT_SLOWNESS], 0.1));
        {
            let frequency = (-v[s::STROKE_DURATION_LOGARITHMIC]).exp();
            let stroke = (st.stroke + norm_dist * frequency).max(0.0);
            let wrap_at = 1.0 + v[s::STROKE_HOLDTIME].max(0.0);
            st.stroke = if stroke >= wrap_at && wrap_at > 9.9 + 1.0 {
                1.0
            } else if stroke >= wrap_at {
                stroke % wrap_at
            } else {
                stroke
            };
        }
        st.actual_radius = v[s::RADIUS_LOGARITHMIC].exp().clamp(RADIUS_MIN, RADIUS_MAX);
        st.dab_ratio = v[s::ELLIPTICAL_DAB_RATIO];
        st.dab_angle = wrap(v[s::ELLIPTICAL_DAB_ANGLE] + 180.0, 180.0) - 180.0;
    }

    /// `directional_offsets`
    fn offsets(&self, base_radius: f32, flip: f32) -> (f32, f32) {
        let v = &self.values;
        let mult = v[s::OFFSET_MULTIPLIER].exp();
        if !mult.is_finite() {
            return (0.0, 0.0);
        }
        let (mut dx, mut dy) = (v[s::OFFSET_X], v[s::OFFSET_Y]);
        let adjust = v[s::OFFSET_ANGLE_ADJ];
        let direction = self.state.direction_angle_dy.atan2(self.state.direction_angle_dx).to_degrees();
        let angle = (direction - 90.0) % 360.0;
        let ascension = self.state.ascension;
        let mut add = |degrees: f32, length: f32| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            dx += cos * length;
            dy += sin * length;
        };
        let flip = flip.trunc();
        add(angle + adjust, v[s::OFFSET_ANGLE]);
        add(ascension + adjust, v[s::OFFSET_ANGLE_ASC]);
        add(-adjust, v[s::OFFSET_ANGLE_VIEW]);
        add(angle + adjust * flip, v[s::OFFSET_ANGLE_2].max(0.0) * flip);
        add(ascension + adjust * flip, flip * v[s::OFFSET_ANGLE_2_ASC].max(0.0));
        add(-adjust, flip * v[s::OFFSET_ANGLE_2_VIEW].max(0.0));
        let base = base_radius * mult;
        ((dx * base).clamp(-3240.0, 3240.0), (dy * base).clamp(-3240.0, 3240.0))
    }

    /// `update_smudge_color`;`false` = 這個印章不要畫。
    fn update_smudge(&mut self, surface: &Surface, bucket: usize, length: f32, x: f32, y: f32, radius: f32, legacy: bool, paint: f32) -> bool {
        let mut update = length.max(0.01);
        let bucket = &mut self.buckets[bucket];
        let recentness = bucket.recentness * update;
        bucket.recentness = recentness;
        let color = if recentness < (0.5 * update).powf(self.values[s::SMUDGE_LENGTH_LOG]).min(1.0) + 1e-16 {
            if recentness == 0.0 {
                update = 0.0;
            }
            bucket.recentness = 1.0;
            let radius = (radius * self.values[s::SMUDGE_RADIUS_LOG].exp()).clamp(RADIUS_MIN, RADIUS_MAX);
            let color = surface.get_color(x, y, radius, if legacy { -1.0 } else { paint });
            let limit = self.values[s::SMUDGE_TRANSPARENCY];
            if (limit > 0.0 && color[3] < limit) || (limit < 0.0 && color[3] > -limit) {
                return false;
            }
            bucket.previous = color;
            color
        } else {
            bucket.previous
        };
        let a = color[3];
        if legacy {
            let fac_new = (1.0 - update) * a;
            for c in 0..3 {
                bucket.smudge[c] = update * bucket.smudge[c] + fac_new * color[c];
            }
            bucket.smudge[3] = (update * bucket.smudge[3] + fac_new).clamp(0.0, 1.0);
        } else if a > EPSILON * 10.0 {
            bucket.smudge = mix_colors(bucket.smudge, color, update, paint);
        } else {
            bucket.smudge[3] = (bucket.smudge[3] + a) / 2.0;
        }
        true
    }

    /// `prepare_and_draw_dab`
    fn draw(&mut self, surface: &mut Surface) {
        let st = self.state;
        let v = self.values;
        let mut opaque = (v[s::OPAQUE].max(0.0) * v[s::OPAQUE_MULTIPLY]).clamp(0.0, 1.0);
        let linearize = self.base(s::OPAQUE_LINEARIZE);
        if linearize != 0.0 {
            let dabs = ((st.dabs_per_actual_radius + st.dabs_per_basic_radius) * 2.0).max(1.0);
            let per_pixel = 1.0 + linearize * (dabs - 1.0);
            opaque = 1.0 - (1.0 - opaque).powf(1.0 / per_pixel);
        }
        let (mut x, mut y) = (st.actual_x, st.actual_y);
        let base_radius = self.base(s::RADIUS_LOGARITHMIC).exp();
        let offset = self.offsets(base_radius, st.flip);
        x += offset.0;
        y += offset.1;
        if v[s::OFFSET_BY_SPEED] != 0.0 {
            x += st.norm_dx_slow * v[s::OFFSET_BY_SPEED] * 0.1 / st.viewzoom;
            y += st.norm_dy_slow * v[s::OFFSET_BY_SPEED] * 0.1 / st.viewzoom;
        }
        if v[s::OFFSET_BY_RANDOM] != 0.0 {
            let amp = v[s::OFFSET_BY_RANDOM].max(0.0);
            x += self.rng.gauss() * amp * base_radius;
            y += self.rng.gauss() * amp * base_radius;
        }
        let mut radius = st.actual_radius;
        if v[s::RADIUS_BY_RANDOM] != 0.0 {
            let noise = self.rng.gauss() * v[s::RADIUS_BY_RANDOM];
            radius = (v[s::RADIUS_LOGARITHMIC] + noise).exp().clamp(RADIUS_MIN, RADIUS_MAX);
            let correction = (st.actual_radius / radius).powi(2);
            if correction <= 1.0 {
                opaque *= correction;
            }
        }
        let paint = v[s::PAINT_MODE];
        let legacy = paint <= 0.0 && self.settings[s::PAINT_MODE].curves.is_empty();
        let mut color = hsv_to_rgb([self.base(s::COLOR_H), self.base(s::COLOR_S), self.base(s::COLOR_V)]);
        let bucket = (v[s::SMUDGE_BUCKET].round().max(0.0) as usize).min(BUCKETS - 1);
        let length = v[s::SMUDGE_LENGTH];
        if length < 1.0
            && (v[s::SMUDGE] != 0.0 || !self.settings[s::SMUDGE].curves.is_empty())
            && !self.update_smudge(surface, bucket, length, (x + 0.5).floor(), (y + 0.5).floor(), radius, legacy, paint)
        {
            return;
        }
        let mut target_alpha = 1.0f32;
        if v[s::SMUDGE] > 0.0 {
            // `apply_smudge`
            let smudge = self.buckets[bucket].smudge;
            let factor = v[s::SMUDGE].min(1.0);
            target_alpha = ((1.0 - factor) + factor * smudge[3]).clamp(0.0, 1.0);
            if target_alpha > 0.0 {
                if legacy {
                    for c in 0..3 {
                        color[c] = (factor * smudge[c] + (1.0 - factor) * color[c]) / target_alpha;
                    }
                } else {
                    let mixed = mix_colors(smudge, [color[0], color[1], color[2], 1.0], factor, paint);
                    color.copy_from_slice(&mixed[..3]);
                }
            } else {
                color = [1.0, 0.0, 0.0];
            }
        }
        if v[s::ERASER] != 0.0 {
            target_alpha *= 1.0 - v[s::ERASER];
        }
        if v[s::CHANGE_COLOR_H] != 0.0 || v[s::CHANGE_COLOR_HSV_S] != 0.0 || v[s::CHANGE_COLOR_V] != 0.0 {
            let mut hsv = rgb_to_hsv(color);
            hsv[0] += v[s::CHANGE_COLOR_H];
            hsv[1] += hsv[1] * hsv[2] * v[s::CHANGE_COLOR_HSV_S];
            hsv[2] += v[s::CHANGE_COLOR_V];
            color = hsv_to_rgb(hsv);
        }
        if v[s::CHANGE_COLOR_L] != 0.0 || v[s::CHANGE_COLOR_HSL_S] != 0.0 {
            let mut hsl = rgb_to_hsl(color);
            hsl[2] += v[s::CHANGE_COLOR_L];
            hsl[1] += hsl[1] * (1.0 - hsl[2]).abs().min(hsl[2].abs()) * 2.0 * v[s::CHANGE_COLOR_HSL_S];
            color = hsl_to_rgb(hsl);
        }
        let mut hardness = v[s::HARDNESS].clamp(0.0, 1.0);
        let fadeout = v[s::ANTI_ALIASING];
        if radius * (1.0 - hardness) < fadeout {
            let optical = radius - (1.0 - hardness) * radius / 2.0;
            hardness = (optical - fadeout / 2.0) / (optical + fadeout / 2.0);
            radius = fadeout / (1.0 - hardness);
        }
        let snap = v[s::SNAP_TO_PIXEL];
        if snap > 0.0 {
            x += (x.floor() + 0.5 - x) * snap;
            y += (y.floor() + 0.5 - y) * snap;
            let mut snapped = ((radius * 2.0).round() / 2.0).max(0.5);
            if snap > 0.9999 {
                snapped -= 0.0001;
            }
            radius += (snapped - radius) * snap;
        }
        surface.draw_dab(&Dab {
            x,
            y,
            radius,
            color,
            opaque,
            hardness,
            alpha: target_alpha,
            aspect: st.dab_ratio,
            angle: st.dab_angle,
            colorize: v[s::COLORIZE],
            posterize: v[s::POSTERIZE],
            posterize_num: v[s::POSTERIZE_NUM],
            paint,
        });
    }

    /// `count_dabs_to`(非 legacy)
    fn dabs_to(&mut self, x: f32, y: f32, dt: f32) -> f32 {
        let base_radius = self.base(s::RADIUS_LOGARITHMIC).exp().clamp(RADIUS_MIN, RADIUS_MAX);
        if self.state.actual_radius == 0.0 {
            self.state.actual_radius = base_radius;
        }
        let st = &self.state;
        let (dx, dy) = (x - st.x, y - st.y);
        let dist = if st.dab_ratio > 1.0 {
            let (sn, cs) = st.dab_angle.to_radians().sin_cos();
            let yyr = (dy * cs - dx * sn) * st.dab_ratio;
            let xxr = dy * sn + dx * cs;
            yyr.hypot(xxr)
        } else {
            dx.hypot(dy)
        };
        let or_base = |state: f32, id: usize| if state != 0.0 && !state.is_nan() { state } else { self.base(id) };
        let seconds = if st.dabs_per_second.is_nan() { self.base(s::DABS_PER_SECOND) } else { st.dabs_per_second };
        dist / st.actual_radius * or_base(st.dabs_per_actual_radius, s::DABS_PER_ACTUAL_RADIUS)
            + dist / base_radius * or_base(st.dabs_per_basic_radius, s::DABS_PER_BASIC_RADIUS)
            + dt * seconds
    }

    /// `mypaint_brush_stroke_to_internal`
    pub fn stroke_to(&mut self, surface: &mut Surface, at: (f32, f32), pressure: f32, tilt: (f32, f32), dtime: f64) {
        const MAX_DTIME: f64 = 5.0;
        let (mut x, mut y) = at;
        let (mut ascension, mut declination, mut declination_x, mut declination_y) = (0.0, 90.0, 90.0, 90.0);
        if tilt.0 != 0.0 || tilt.1 != 0.0 {
            let (tx, ty) = (tilt.0.clamp(-1.0, 1.0), tilt.1.clamp(-1.0, 1.0));
            ascension = (-tx).atan2(ty).to_degrees();
            declination = 90.0 - tx.hypot(ty) * 60.0;
            (declination_x, declination_y) = (tx * 60.0, ty * 60.0);
        }
        let mut pressure = pressure.max(0.0);
        if !(x.is_finite() && y.is_finite()) || x.abs() > 1e7 || y.abs() > 1e7 {
            (x, y, pressure) = (0.0, 0.0, 0.0);
        }
        let mut dtime = if dtime <= 0.0 { 0.0001 } else { dtime };
        if dtime > 0.100 && pressure > 0.0 && self.state.pressure == 0.0 {
            self.stroke_to(surface, (x, y), 0.0, (90.0, 0.0), dtime - 0.0001);
            dtime = 0.0001;
        }
        if self.skip > 0.001 {
            let dist = (self.skip_last.0 - x).hypot(self.skip_last.1 - y);
            self.skip_last = (x, y);
            self.skipped_dtime += dtime;
            self.skip -= dist;
            dtime = self.skipped_dtime;
            if self.skip > 0.001 && !(dtime > MAX_DTIME || self.reset_requested) {
                return;
            }
            (self.skip, self.skip_last, self.skipped_dtime) = (0.0, (0.0, 0.0), 0.0);
        }
        if self.base(s::TRACKING_NOISE) != 0.0 {
            let noise = self.base(s::RADIUS_LOGARITHMIC).exp() * self.base(s::TRACKING_NOISE);
            if noise > 0.001 {
                self.skip = 0.5 * noise;
                self.skip_last = (x, y);
                x += noise * self.rng.gauss();
                y += noise * self.rng.gauss();
            }
        }
        let fac = 1.0 - exp_decay(self.base(s::SLOW_TRACKING), (100.0 * dtime) as f32);
        x = self.state.x + (x - self.state.x) * fac;
        y = self.state.y + (y - self.state.y) * fac;
        if dtime > MAX_DTIME || self.reset_requested {
            self.reset_requested = false;
            self.reset();
            self.random_input = self.rng.next() as f32;
            let st = &mut self.state;
            (st.x, st.y, st.pressure, st.actual_x, st.actual_y) = (x, y, pressure, x, y);
            st.stroke = 1.0;
            return;
        }
        let mut dtime_left = dtime as f32;
        let mut dabs_moved = self.state.partial_dabs;
        let mut dabs_todo = self.dabs_to(x, y, dtime_left);
        let toward = |brush: &Brush, frac: f32, ddab: f32, dtime: f32| {
            let st = &brush.state;
            Step {
                ddab,
                dx: frac * (x - st.x),
                dy: frac * (y - st.y),
                dpressure: frac * (pressure - st.pressure),
                declination: frac * (declination - st.declination),
                declination_x: frac * (declination_x - st.declination_x),
                declination_y: frac * (declination_y - st.declination_y),
                ascension: frac * angle_difference(st.ascension, ascension),
                dtime,
            }
        };
        // 速度失控的防呆(不在原始碼裡):一個事件最多這麼多個印章。
        let mut budget = 20_000;
        while dabs_moved + dabs_todo >= 1.0 && budget > 0 {
            budget -= 1;
            let ddab = if dabs_moved > 0.0 { 1.0 - std::mem::take(&mut dabs_moved) } else { 1.0 };
            let frac = ddab / dabs_todo;
            let step = toward(self, frac, ddab, frac * dtime_left);
            self.update(&step);
            self.state.flip *= -1.0;
            self.draw(surface);
            self.random_input = self.rng.next() as f32;
            dtime_left -= step.dtime;
            dabs_todo = self.dabs_to(x, y, dtime_left);
        }
        let step = toward(self, 1.0, dabs_todo, dtime_left);
        self.update(&step);
        self.state.partial_dabs = dabs_moved + dabs_todo;
        self.rng.next();
    }
}
