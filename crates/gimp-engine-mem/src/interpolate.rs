//! 筆劃的取點:兩個指標位置之間該在哪些位置蓋印章。
//!
//! 移植自 GIMP `app/paint/gimpbrushcore.c` 的 `gimp_brush_core_interpolate` 與 `gimp_avoid_exact_integer`
//! (GPL-3.0-or-later),以及 `gimppaintcore.c` 的 `last_paint`、`distance` 記錄。
//!
//! 距離以「筆刷座標」計:位移投影到筆刷的兩軸(縮放後再依角度轉),`dist = ½ √(xd² + yd²)`,所以間距 1.0 =
//! 一個筆刷直徑(生成式筆刷是半徑的兩倍)。三種情況:
//! - 間距大(常見):照間距等距取點;
//! - 間距小於一個像素:「條紋原則」,每個像素條紋一個點,細線不會斷,但點會比間距密;
//! - 幾乎沒動:不畫。
//!
//! 未對齊:抖動(`jitter`,動態選項,預設 0)與動態間距(`GIMP_DYNAMICS_OUTPUT_SPACING`)沒有;
//! 指標位置只有位置與壓力,傾斜 / 滾輪 / 速度的線性內插沒有(我們沒有用到它們的動態)。

const EPSILON: f64 = 0.00001;

/// 一個要蓋印章的位置,`t` 是 0..1 之間的進度(壓力等其他量依它線性內插,同 GIMP 的 `p = n / num_points`)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dab {
    pub pos: (f64, f64),
    pub progress: f64,
}

/// 一筆進行中的取點狀態。
#[derive(Clone, Debug)]
pub struct Interpolator {
    /// 上一個指標位置(`last_coords`,已避開整數)。
    last: (f64, f64),
    /// 上一個印章的位置(`last_paint`),開始時 -1e6。
    last_paint: (f64, f64),
    /// 已走過的距離(`paint_core->distance`,筆刷座標)。
    distance: f64,
}

/// `gimp_avoid_exact_integer`:決策演算法對剛好是整數的座標不穩,把它推離整數一點點。
fn avoid_exact_integer(x: f64) -> f64 {
    let integral = x.floor();
    let fractional = x - integral;
    if fractional < EPSILON {
        integral + EPSILON
    } else if fractional > 1.0 - EPSILON {
        integral + (1.0 - EPSILON)
    } else {
        x
    }
}

/// `gimp_vector2_rotate`。
fn rotate(v: (f64, f64), alpha: f64) -> (f64, f64) {
    (alpha.cos() * v.0 + alpha.sin() * v.1, alpha.cos() * v.1 - alpha.sin() * v.0)
}

/// 筆刷的座標軸(`gimp_brush_get_x_axis` / `_y_axis` 乘上縮放,再依 `core->angle` 轉)。
#[derive(Clone, Copy, Debug)]
pub struct BrushAxes {
    pub x: (f64, f64),
    pub y: (f64, f64),
    /// `core->scale`。
    pub scale: f64,
    /// `core->angle`(圈,= −角度 / 360,不折回 0..1)。
    pub turns: f64,
}

impl Interpolator {
    /// 按下:在 `start` 蓋第一個印章之後呼叫(`last_paint` 就是這一點)。
    pub fn begin(start: (f64, f64)) -> Self {
        Interpolator { last: start, last_paint: start, distance: 0.0 }
    }

    /// 指標移到 `current`:回傳這一段要蓋的印章位置。
    pub fn interpolate(&mut self, current: (f64, f64), spacing: f64, axes: BrushAxes) -> Vec<Dab> {
        let last = (avoid_exact_integer(self.last.0), avoid_exact_integer(self.last.1));
        let current = (avoid_exact_integer(current.0), avoid_exact_integer(current.1));
        let delta = (current.0 - last.0, current.1 - last.1);
        if delta == (0.0, 0.0) {
            return Vec::new();
        }

        // 位移在筆刷座標的長度。
        let alpha = axes.turns * std::f64::consts::PI * 2.0;
        let axis = |a: (f64, f64)| {
            let v = rotate((a.0 * axes.scale, a.1 * axes.scale), alpha);
            let mag = (v.0 * v.0 + v.1 * v.1).sqrt();
            (delta.0 * v.0 + delta.1 * v.1) / (mag * mag)
        };
        let (xd, yd) = (axis(axes.x), axis(axes.y));
        let dist = 0.5 * (xd * xd + yd * yd).sqrt();
        let initial = self.distance;
        let mut total = dist + initial;

        let (st_factor, st_offset) = if delta.0 * delta.0 > delta.1 * delta.1 { (delta.0, last.0 - 0.5) } else { (delta.1, last.1 - 0.5) };

        let (t0, dt, num_points);
        if st_factor.abs() > dist / spacing {
            // 條紋原則會讓點比正式間距更密;間距大時改用正式間距(常見情況)。
            dt = spacing / dist;
            let n = (initial / spacing + 1.0 + EPSILON) as i64;
            t0 = (n as f64 * spacing - initial) / dist;
            num_points = 1 + ((1.0 + EPSILON - t0) / dt).floor() as i64;
            // 沒有點可畫、而且只沿一個軸移動:不更新位置與距離,讓一像素一像素餵進來的曲線間距更準。
            if num_points == 0 && (delta.0 == 0.0 || delta.1 == 0.0) {
                return Vec::new();
            }
        } else if st_factor.abs() < EPSILON {
            // 幾乎沒動:不畫,也不更新。
            return Vec::new();
        } else {
            let direction: i64 = if st_factor > 0.0 { 1 } else { -1 };
            // 第一個與最後一個條紋:把起點與終點四捨五入到最近的條紋中心。
            let mut s0 = (st_offset + 0.5).floor() as i64;
            let mut sn = (st_offset + st_factor + 0.5).floor() as i64;
            let t0_ = (s0 as f64 - st_offset) / st_factor;
            let tn_ = (sn as f64 - st_offset) / st_factor;
            let (x, y) = ((last.0 + t0_ * delta.0).floor() as i64, (last.1 + t0_ * delta.1).floor() as i64);
            if t0_ < 0.0 && !(x == last.0.floor() as i64 && y == last.1.floor() as i64) {
                // 例外 A:第一個條紋的位置被外插到別的像素格,不畫。
                s0 += direction;
            } else if x == self.last_paint.0.floor() as i64 && y == self.last_paint.1.floor() as i64 {
                // 例外 B:和上一條線最後畫的在同一個像素格,也不畫。
                s0 += direction;
            }
            let (x, y) = ((last.0 + tn_ * delta.0).floor() as i64, (last.1 + tn_ * delta.1).floor() as i64);
            if tn_ > 1.0 && !(x == current.0.floor() as i64 && y == current.1.floor() as i64) {
                // 例外 C:最後一個條紋被外插到別的像素格,不畫。
                sn -= direction;
            }
            let t0_ = (s0 as f64 - st_offset) / st_factor;
            let tn_ = (sn as f64 - st_offset) / st_factor;
            dt = direction as f64 / st_factor;
            t0 = t0_;
            num_points = 1 + direction * (sn - s0);
            if num_points >= 1 {
                // 讓下一條線覺得最後畫的點剛好在間距的整數倍上,避免條紋與正式間距切換時出現接縫。
                if tn_ < 1.0 {
                    total = initial + tn_ * dist;
                }
                total = spacing * (total / spacing + 0.5).trunc();
                total += (1.0 - tn_) * dist;
            }
        }

        let mut dabs = Vec::new();
        for n in 0..num_points.max(0) {
            let t = t0 + n as f64 * dt;
            let pos = (last.0 + t * delta.0, last.1 + t * delta.1);
            dabs.push(Dab { pos, progress: n as f64 / num_points as f64 });
            self.last_paint = pos;
        }
        self.last = current;
        self.distance = total;
        dabs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 預設筆刷(51 px,縮放 1):軸 (25, 0)、(0, 25),所以 1.0 的間距 = 50 px。
    const AXES: BrushAxes = BrushAxes { x: (25.0, 0.0), y: (0.0, 25.0), scale: 1.0, turns: 0.0 };

    fn xs(d: &[Dab]) -> Vec<f64> {
        d.iter().map(|d| (d.pos.0 * 100.0).round() / 100.0).collect()
    }

    /// 間距 0.1 = 5 px:從 10.5 走 20 px,每 5 px 一個,終點剛好有一個。
    #[test]
    fn a_wide_spacing_puts_dabs_at_the_official_distance() {
        let mut i = Interpolator::begin((10.5, 10.5));
        let d = i.interpolate((30.5, 10.5), 0.1, AXES);
        assert_eq!(xs(&d), vec![15.5, 20.5, 25.5, 30.5]);
        assert!(d.iter().all(|d| d.pos.1 == 10.5));
        // 接著再走 7 px:距離是接續的,下一個點在 35.5,不是從頭算。
        let d = i.interpolate((37.5, 10.5), 0.1, AXES);
        assert_eq!(xs(&d), vec![35.5]);
    }

    /// 間距小於一個像素:條紋原則,每個像素條紋一個點;起點已蓋過所以不重複。
    #[test]
    fn a_tiny_spacing_gives_one_dab_per_pixel_stripe() {
        let mut i = Interpolator::begin((10.5, 10.5));
        let d = i.interpolate((30.5, 10.5), 0.01, AXES);
        assert_eq!(d.len(), 20);
        assert_eq!(xs(&d)[0], 11.5);
        assert_eq!(xs(&d)[19], 30.5);
        // 往回走也一樣(方向 −1)。
        let d = i.interpolate((20.5, 10.5), 0.01, AXES);
        assert_eq!(xs(&d)[0], 29.5);
        assert_eq!(d.len(), 10);
    }

    /// 沒有移動(或移動小到沒有條紋可畫)不產生印章,也不更新狀態。
    #[test]
    fn no_movement_makes_no_dab() {
        let mut i = Interpolator::begin((10.5, 10.5));
        assert!(i.interpolate((10.5, 10.5), 0.1, AXES).is_empty());
        assert!(i.interpolate((10.5, 10.5001), 0.01, AXES).is_empty());
        // 一次走 1 px、間距 5 px:還沒到,沒有點;累積 5 次後才有一個。
        let mut n = 0;
        for k in 1..=5 {
            n += i.interpolate((10.5 + k as f64, 10.5), 0.1, AXES).len();
        }
        assert_eq!(n, 1, "one dab after 5 px of single-pixel steps");
    }

    /// 非方形筆刷:間距依各軸長度,橫向走比縱向走的點更疏(寬的軸 = 筆刷長邊)。
    #[test]
    fn the_spacing_follows_the_brush_axes() {
        let wide = BrushAxes { x: (20.0, 0.0), y: (0.0, 5.0), scale: 1.0, turns: 0.0 };
        let across = {
            let mut i = Interpolator::begin((50.5, 50.5));
            i.interpolate((90.5, 50.5), 0.5, wide).len()
        };
        let down = {
            let mut i = Interpolator::begin((50.5, 50.5));
            i.interpolate((50.5, 90.5), 0.5, wide).len()
        };
        assert!(down > across, "{down} vs {across}");
        // 轉 90° 後兩個方向對調。
        let turned = BrushAxes { turns: 0.25, ..wide };
        let mut i = Interpolator::begin((50.5, 50.5));
        assert_eq!(i.interpolate((50.5, 90.5), 0.5, turned).len(), across);
    }

    /// `gimp_avoid_exact_integer`:剛好在整數上的座標被推開一點點。
    #[test]
    fn exact_integers_are_nudged() {
        assert_eq!(avoid_exact_integer(10.0), 10.0 + EPSILON);
        assert_eq!(avoid_exact_integer(10.5), 10.5);
        assert!((avoid_exact_integer(10.999999) - (11.0 - EPSILON)).abs() < 1e-12);
    }
}
