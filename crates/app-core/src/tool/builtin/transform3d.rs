//! 3D Transform 的數學與拖曳行為(GPL-3.0-or-later)。移植自 `app/core/gimp-transform-3d-utils.c`
//! (`gimp_transform_3d_matrix` 與旋轉的合成、分解)與 `app/display/gimptooltransform3dgrid.c`
//! (`_motion_vanishing_point`、`_motion_move`、`_motion_rotate`)、`gimptransform3dtool.c` 的 `_prepare`(預設值)。
//!
//! 操作同 GIMP 的 Unified 模式:框內拖曳移動、框外拖曳旋轉、拖曳消失點;按住 Ctrl 改成沿 Z 軸,Shift 限制單一軸。
//! 區域座標系(Alt)是 `_motion_move` / `_motion_rotate` 的 `local_frame`;軸心是 `gimp_transform_3d_tool_pivot_changed`。
//! 未對齊:GIMP 逐事件累加,這裡一律從拖曳起點算;軸心只有九個位置;鏡頭只以視角設定;沒有路徑與影像類型。

/// `PIXELS_PER_REVOLUTION`。
const PIXELS_PER_REVOLUTION: f64 = 1000.0;

type M3 = [[f64; 3]; 3];
type P = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Three {
    pub offset: [f64; 3],
    /// 弧度。
    pub angle: [f64; 3],
    /// 消失點(影像座標)。
    pub camera: (f64, f64),
    /// 水平或垂直視角(弧度),以較長的邊為準。
    pub view: f64,
    /// `rotation_order`:0..6,見 [`permutation`]。
    pub order: u8,
    /// 軸心在被變形物外框上的位置(0..=1);位移是相對於這個軸心的。
    pub anchor: (f64, f64),
}

/// `gimp_transform_3d_rotation_order_to_permutation`:依序繞哪三個軸轉(0 = X)。
fn permutation(order: u8) -> [usize; 3] {
    let shift = (order >> 1) as usize;
    let mut p = [0; 3];
    for i in 0..3 {
        p[if order & 1 == 1 { 2 - i } else { i }] = (i + shift) % 3;
    }
    p
}

/// 繞 `axis` 軸(長度是角度)旋轉。`gimp_transform_3d_vector3_rotate` 的方向與右手定則相反。
fn rotation(axis: [f64; 3]) -> M3 {
    let angle = axis.iter().map(|v| v * v).sum::<f64>().sqrt();
    let mut m = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    if angle == 0.0 {
        return m;
    }
    let [x, y, z] = axis.map(|v| v / angle);
    let (s, c) = (-angle).sin_cos();
    let t = 1.0 - c;
    m = [
        [t * x * x + c, t * x * y - s * z, t * x * z + s * y],
        [t * x * y + s * z, t * y * y + c, t * y * z - s * x],
        [t * x * z - s * y, t * y * z + s * x, t * z * z + c],
    ];
    m
}

fn mul(a: M3, b: M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn euler(angle: [f64; 3], order: u8) -> M3 {
    let [a, b, c] = permutation(order);
    let about = |axis: usize| rotation(std::array::from_fn(|i| if i == axis { angle[axis] } else { 0.0 }));
    mul(about(c), mul(about(b), about(a)))
}

/// `euler` 的反運算(Tait-Bryan 分解;順序是奇排列時非對角項變號)。
fn decompose(m: M3, order: u8) -> [f64; 3] {
    let [a, b, c] = permutation(order);
    let parity = if b == (a + 1) % 3 { 1.0 } else { -1.0 };
    let mut angle = [0.0; 3];
    angle[b] = (-parity * m[c][a]).clamp(-1.0, 1.0).asin();
    angle[a] = (parity * m[c][b]).atan2(m[c][c]);
    angle[c] = (parity * m[b][a]).atan2(m[a][a]);
    // `rotation` 的角度是負向的。
    angle.map(|v| -v)
}

impl Three {
    pub fn new(center: P) -> Self {
        Self { offset: [0.0; 3], angle: [0.0; 3], camera: (center.0 as f64, center.1 as f64), view: 45f64.to_radians(), order: 0, anchor: (0.5, 0.5) }
    }

    fn focal(&self, size: (f32, f32)) -> f64 {
        (size.0.max(size.1) as f64 / (2.0 * (self.view / 2.0).tan())).max(0.01)
    }

    /// 外框左上角 `min`、寬高 `size` 時的軸心。
    pub fn pivot(&self, min: P, size: (f32, f32)) -> P {
        (min.0 + self.anchor.0 as f32 * size.0, min.1 + self.anchor.1 as f32 * size.1)
    }

    /// 換軸心,形狀不變:位移補上舊旋轉把新軸心移走的量(`_pivot_changed`)。
    pub fn pivoted(mut self, anchor: (f64, f64), min: P, size: (f32, f32)) -> Self {
        let old = self.pivot(min, size);
        self.anchor = anchor;
        let new = self.pivot(min, size);
        let r = euler(self.angle, self.order);
        let d = [(new.0 - old.0) as f64, (new.1 - old.1) as f64, 0.0];
        for i in 0..3 {
            self.offset[i] += (0..3).map(|k| r[i][k] * d[k]).sum::<f64>() - d[i];
        }
        self
    }

    /// [`Self::project`] 的反向:畫面上的點在原平面(z = 0)上的位置。
    fn unproject(&self, s: P, pivot: P, size: (f32, f32)) -> Option<(f64, f64)> {
        let (r, f) = (euler(self.angle, self.order), self.focal(size));
        let (d, p) = ([s.0 as f64 - self.camera.0, s.1 as f64 - self.camera.1], [pivot.0 as f64, pivot.1 as f64]);
        let c = [self.camera.0, self.camera.1];
        let a: [[f64; 2]; 2] = std::array::from_fn(|i| std::array::from_fn(|j| r[i][j] - d[i] * r[2][j] / f));
        let b: [f64; 2] = std::array::from_fn(|i| d[i] * (1.0 + self.offset[2] / f) - p[i] - self.offset[i] + c[i]);
        let det = a[0][0] * a[1][1] - a[0][1] * a[1][0];
        if det.abs() < 1e-12 {
            return None;
        }
        Some((p[0] + (b[0] * a[1][1] - a[0][1] * b[1]) / det, p[1] + (a[0][0] * b[1] - b[0] * a[1][0]) / det))
    }

    /// 區域座標系的平移量:指標兩個位置在原平面上的差。
    pub fn local_delta(&self, from: P, to: P, pivot: P, size: (f32, f32)) -> Option<(f64, f64)> {
        let (a, b) = (self.unproject(from, pivot, size)?, self.unproject(to, pivot, size)?);
        Some((b.0 - a.0, b.1 - a.1))
    }

    /// 沿自己的 X、Y 軸移動。
    pub fn moved_local(mut self, d: (f64, f64)) -> Self {
        let r = euler(self.angle, self.order);
        for i in 0..3 {
            self.offset[i] += r[i][0] * d.0 + r[i][1] * d.1;
        }
        self
    }

    /// 沿自己的 Z 軸(朝畫面右方的那一向)移動 `amount`。
    pub fn moved_along_normal(mut self, amount: f64) -> Self {
        let r = euler(self.angle, self.order);
        let sign = if r[0][2] < 0.0 { -1.0 } else { 1.0 };
        for i in 0..3 {
            self.offset[i] += r[i][2] * sign * amount;
        }
        self
    }

    /// 區域座標系的旋轉量(繞自己的 X、Y 軸):把螢幕上的拖曳換到投影後兩軸的基底。
    pub fn local_turn(&self, from: P, to: P, pivot: P, size: (f32, f32), screen_per_image: f32) -> Option<(f64, f64)> {
        let o = self.project(pivot, pivot, size)?;
        let axis = |p: P| {
            let a = self.project(p, pivot, size)?;
            let (x, y) = ((a.0 - o.0) as f64, (a.1 - o.1) as f64);
            let n = x.hypot(y);
            (n > 1e-9).then_some((x / n, y / n))
        };
        let (u, v) = (axis((pivot.0 + 1.0, pivot.1))?, axis((pivot.0, pivot.1 + 1.0))?);
        let det = u.0 * v.1 - v.0 * u.1;
        if det.abs() < 1e-9 {
            return None;
        }
        let (x, y) = (-(to.1 - from.1) as f64, (to.0 - from.0) as f64);
        let k = screen_per_image as f64 * std::f64::consts::TAU / PIXELS_PER_REVOLUTION;
        Some(((v.1 * x - v.0 * y) / det * k, (u.0 * y - u.1 * x) / det * k))
    }

    /// 繞自己的軸旋轉 `omega`(先轉,再套原本的角度)。
    pub fn turned_local(mut self, omega: [f64; 3]) -> Self {
        self.angle = decompose(mul(euler(self.angle, self.order), rotation(omega)), self.order);
        self
    }

    /// 鏡頭看到的是正面時 +1,背面時 -1(繞自己的 Z 軸拖曳時方向要跟著指標)。
    pub fn facing(&self, pivot: P, size: (f32, f32)) -> f64 {
        let r = euler(self.angle, self.order);
        let p = [pivot.0 as f64, pivot.1 as f64, 0.0];
        let o: [f64; 3] = std::array::from_fn(|i| p[i] + self.offset[i] - r[i][0] * p[0] - r[i][1] * p[1]);
        let c = [self.camera.0, self.camera.1, -self.focal(size)];
        if (0..3).map(|i| (c[i] - o[i]) * r[i][2]).sum::<f64>() <= 0.0 { 1.0 } else { -1.0 }
    }

    /// 平面(z = 0)上的點經旋轉(繞 `pivot`)、位移與透視後的位置;跑到鏡頭後面時 `None`。`size` 是被變形物的寬高。
    pub fn project(&self, p: P, pivot: P, size: (f32, f32)) -> Option<P> {
        let r = euler(self.angle, self.order);
        let q = [p.0 as f64 - pivot.0 as f64, p.1 as f64 - pivot.1 as f64, 0.0];
        let at: [f64; 3] = std::array::from_fn(|i| (0..3).map(|k| r[i][k] * q[k]).sum::<f64>() + [pivot.0 as f64, pivot.1 as f64, 0.0][i] + self.offset[i]);
        let focal = self.focal(size);
        // 相機在 z = -focal。
        let w = 1.0 + at[2] / focal;
        if w <= 1e-6 {
            return None;
        }
        let (cx, cy) = self.camera;
        Some((((at[0] - cx) / w + cx) as f32, ((at[1] - cy) / w + cy) as f32))
    }

    /// 換旋轉順序,方向不變(`gimp_transform_3d_tool_rotation_order_clicked`)。
    pub fn reordered(mut self, order: u8) -> Self {
        if order != self.order {
            self.angle = decompose(euler(self.angle, self.order), order);
            self.order = order;
        }
        self
    }

    /// 框內拖曳:XY 平面上移動;`depth` 時水平位移改成沿 Z。
    pub fn moved(mut self, from: P, to: P, depth: bool) -> Self {
        if depth {
            self.offset[2] += (to.0 - from.0) as f64;
        } else {
            self.offset[0] += (to.0 - from.0) as f64;
            self.offset[1] += (to.1 - from.1) as f64;
        }
        self
    }

    /// 框外拖曳:指標走多少螢幕像素轉多少(1000 像素一圈);`depth` 時繞投影後的軸心轉。
    pub fn rotated(mut self, from: P, to: P, pivot: P, screen_per_image: f32, depth: bool) -> Self {
        let omega = if depth {
            let angle = |p: P| ((p.1 - pivot.1) as f64).atan2((p.0 - pivot.0) as f64);
            let mut d = angle(to) - angle(from);
            d -= (d / std::f64::consts::TAU).round() * std::f64::consts::TAU;
            [0.0, 0.0, -d]
        } else {
            let k = screen_per_image as f64 * std::f64::consts::TAU / PIXELS_PER_REVOLUTION;
            [-(to.1 - from.1) as f64 * k, (to.0 - from.0) as f64 * k, 0.0]
        };
        self.angle = decompose(mul(rotation(omega), euler(self.angle, self.order)), self.order);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f32, f32) = (100.0, 100.0);
    const PIVOT: P = (50.0, 50.0);

    #[test]
    fn nothing_changes_by_default_and_depth_shrinks_towards_the_vanishing_point() {
        let t = Three::new(PIVOT);
        assert_eq!(t.project((0.0, 0.0), PIVOT, SIZE), Some((0.0, 0.0)));
        // 往後退一個焦距:到消失點的距離減半。
        let focal = 100.0 / (2.0 * (22.5f64.to_radians()).tan());
        let far = Three { offset: [0.0, 0.0, focal], ..t }.project((0.0, 0.0), PIVOT, SIZE).unwrap();
        assert!((far.0 - 25.0).abs() < 1e-3 && (far.1 - 25.0).abs() < 1e-3, "{far:?}");
    }

    #[test]
    fn another_pivot_keeps_the_shape_and_local_moves_follow_the_plane() {
        let t = Three { angle: [0.3, -0.4, 0.5], offset: [5.0, 6.0, 7.0], ..Three::new(PIVOT) };
        let moved = t.pivoted((0.0, 1.0), (0.0, 0.0), SIZE);
        let at = |t: Three| t.project((80.0, 20.0), t.pivot((0.0, 0.0), SIZE), SIZE).unwrap();
        assert!((at(t).0 - at(moved).0).abs() < 1e-3 && (at(t).1 - at(moved).1).abs() < 1e-3);
        // 抓著平面上的一點拖:它跟著指標走。
        let (from, to) = (at(t), (at(t).0 + 9.0, at(t).1 - 4.0));
        let dragged = at(t.moved_local(t.local_delta(from, to, PIVOT, SIZE).unwrap()));
        assert!((dragged.0 - to.0).abs() < 1e-3 && (dragged.1 - to.1).abs() < 1e-3, "{dragged:?} {to:?}");
    }

    #[test]
    fn euler_angles_survive_a_round_trip_and_a_z_drag_follows_the_pointer() {
        let angle = [0.3, -0.4, 0.5];
        for order in 0..6 {
            let back = decompose(euler(angle, order), order);
            assert!(angle.iter().zip(back).all(|(a, b)| (a - b).abs() < 1e-9), "{order}: {back:?}");
        }
        // Another order keeps the orientation.
        let t = Three { angle, ..Three::new(PIVOT) };
        let (a, b) = (t.project((0.0, 0.0), PIVOT, SIZE).unwrap(), t.reordered(3).project((0.0, 0.0), PIVOT, SIZE).unwrap());
        assert!((a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3, "{a:?} {b:?}");
        // 軸心右邊拖到下方(螢幕上順時針 90°):右邊中點跟到下方。
        let t = Three::new(PIVOT).rotated((90.0, 50.0), (50.0, 90.0), PIVOT, 1.0, true);
        let p = t.project((100.0, 50.0), PIVOT, SIZE).unwrap();
        assert!((p.0 - 50.0).abs() < 1e-3 && (p.1 - 100.0).abs() < 1e-3, "{p:?}");
    }

    #[test]
    fn a_negative_angle_z_turns_clockwise_on_the_image() {
        let t = super::Three { angle: [0.0, 0.0, -std::f64::consts::FRAC_PI_2], ..super::Three::new((50.0, 50.0)) };
        let (x, y) = t.project((60.0, 50.0), (50.0, 50.0), (100.0, 100.0)).unwrap();
        assert!((x - 50.0).abs() < 1e-3 && (y - 60.0).abs() < 1e-3, "{x} {y}");
    }
}
