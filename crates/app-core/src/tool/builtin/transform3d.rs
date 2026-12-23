//! 3D Transform 的數學與拖曳行為(GPL-3.0-or-later)。移植自 `app/core/gimp-transform-3d-utils.c`
//! (`gimp_transform_3d_matrix` 與旋轉的合成、分解)與 `app/display/gimptooltransform3dgrid.c`
//! (`_motion_vanishing_point`、`_motion_move`、`_motion_rotate`)、`gimptransform3dtool.c` 的 `_prepare`(預設值)。
//!
//! 操作同 GIMP 的 Unified 模式:框內拖曳移動、框外拖曳旋轉、拖曳消失點;按住 Ctrl 改成沿 Z 軸。
//! 未對齊:沒有區域座標系(Shift)與限制軸;旋轉順序固定 X → Y → Z;軸心固定在中心;鏡頭只以視角設定;沒有路徑與影像類型。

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

fn euler(angle: [f64; 3]) -> M3 {
    let [x, y, z] = angle;
    mul(rotation([0.0, 0.0, z]), mul(rotation([0.0, y, 0.0]), rotation([x, 0.0, 0.0])))
}

/// `euler` 的反運算。
fn decompose(m: M3) -> [f64; 3] {
    let y = (-m[2][0]).clamp(-1.0, 1.0).asin();
    let x = m[2][1].atan2(m[2][2]);
    let z = m[1][0].atan2(m[0][0]);
    // `rotation` 的角度是負向的。
    [-x, -y, -z]
}

impl Three {
    pub fn new(center: P) -> Self {
        Self { offset: [0.0; 3], angle: [0.0; 3], camera: (center.0 as f64, center.1 as f64), view: 45f64.to_radians() }
    }

    /// 平面(z = 0)上的點經旋轉(繞 `pivot`)、位移與透視後的位置;跑到鏡頭後面時 `None`。`size` 是被變形物的寬高。
    pub fn project(&self, p: P, pivot: P, size: (f32, f32)) -> Option<P> {
        let r = euler(self.angle);
        let q = [p.0 as f64 - pivot.0 as f64, p.1 as f64 - pivot.1 as f64, 0.0];
        let at: [f64; 3] = std::array::from_fn(|i| (0..3).map(|k| r[i][k] * q[k]).sum::<f64>() + [pivot.0 as f64, pivot.1 as f64, 0.0][i] + self.offset[i]);
        let focal = (size.0.max(size.1) as f64 / (2.0 * (self.view / 2.0).tan())).max(0.01);
        // 相機在 z = -focal。
        let w = 1.0 + at[2] / focal;
        if w <= 1e-6 {
            return None;
        }
        let (cx, cy) = self.camera;
        Some((((at[0] - cx) / w + cx) as f32, ((at[1] - cy) / w + cy) as f32))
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
        self.angle = decompose(mul(rotation(omega), euler(self.angle)));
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
    fn euler_angles_survive_a_round_trip_and_a_z_drag_follows_the_pointer() {
        let angle = [0.3, -0.4, 0.5];
        let back = decompose(euler(angle));
        assert!(angle.iter().zip(back).all(|(a, b)| (a - b).abs() < 1e-9), "{back:?}");
        // 軸心右邊拖到下方(螢幕上順時針 90°):右邊中點跟到下方。
        let t = Three::new(PIVOT).rotated((90.0, 50.0), (50.0, 90.0), PIVOT, 1.0, true);
        let p = t.project((100.0, 50.0), PIVOT, SIZE).unwrap();
        assert!((p.0 - 50.0).abs() < 1e-3 && (p.1 - 100.0).abs() < 1e-3, "{p:?}");
    }
}
