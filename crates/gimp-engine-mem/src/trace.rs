//! Select > To Path 的曲線擬合:像素輪廓 → 貝茲樣條。
//!
//! 來源(GPL-3.0-or-later):`plug-ins/selection-to-path/fit.c`(`fitted_splines`、`split_at_corners`、`find_corners`、
//! `find_vectors`、`remove_adjacent_corners`、`filter`、`fit_curve`)。參數取它的預設值:`corner_threshold` 100、
//! `corner_always_threshold` 60、`corner_surround` 4、`filter_iteration_count` 4、`filter_percent` .33、`filter_surround` 2、
//! `error_threshold` .4、`line_threshold` .5、`tangent_surround` 3。
//!
//! 對齊的部分:輪廓取每個像素邊的格點(不先簡化)、轉角偵測(`find_corners`:以前後 `corner_surround` 點的向量和求夾角,
//! 夾角 ≤ 100° 且為附近最小者,或 ≤ 60°)、在轉角把輪廓切成曲線、`remove_knee_points`(去掉階梯的凸角點)、曲線平滑
//! (`filter`:每點加上前後鄰點差的 `filter_percent` 倍,含 alternative surround;轉角端點不動)、擬合後最大誤差不得超過
//! `error_threshold`、`spline_linear_enough` 的直線判定(曲線上各點到弦的平均距離 < `line_threshold`)、
//! `change_bad_lines`(同一條曲線有三次曲線時,不夠直的直線改回曲線)、`align`(靠近的端點座標對齊)。
//! 進階選項(`TraceOptions`,Select > To Path 的 Advanced)對應 GIMP 外掛的同名參數。
//!
//! **未對齊**:(1)擬合不是 `fit_with_least_squares`(它的 subdivide 搜尋與 reparameterize 門檻:
//! `subdivide-*`、`reparametrize-*` 這幾個參數用不到),而是標準的 Schneider 最小平方三次貝茲加牛頓重新參數化、在最大誤差點
//! 遞迴切開,所以錨點的數量與位置可能與 GIMP 不同。(2)`remove_adjacent_corners` 簡化成「相鄰的轉角只留前一個」。
//! (3)`filter_angle` 照搬(含 `fmod(angle, 1990)` 實際上不會取餘數);`filter-secondary-surround` 在原始碼裡是死碼,沒有。

use gimp_engine::command::TraceOptions;
use gimp_engine::{PathNode, PathStroke, Point};

type P = (f32, f32);

type O = TraceOptions;

fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}

fn add(a: P, b: P) -> P {
    (a.0 + b.0, a.1 + b.1)
}

fn mul(a: P, k: f32) -> P {
    (a.0 * k, a.1 * k)
}

fn dot(a: P, b: P) -> f32 {
    a.0 * b.0 + a.1 * b.1
}

fn len(a: P) -> f32 {
    dot(a, a).sqrt()
}

fn norm(a: P) -> P {
    let l = len(a);
    if l > 1e-9 { (a.0 / l, a.1 / l) } else { (0.0, 0.0) }
}

/// 把只留轉折頂點的迴圈補回每個格點(逐單位步)。
fn dense(corners: &[Point]) -> Vec<P> {
    let mut out = Vec::new();
    for i in 0..corners.len() {
        let (a, b) = (corners[i], corners[(i + 1) % corners.len()]);
        let steps = (b.x - a.x).abs().max((b.y - a.y).abs());
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            out.push((a.x as f32 + (b.x - a.x) as f32 * t, a.y as f32 + (b.y - a.y) as f32 * t));
        }
    }
    out
}

/// `find_vectors` + `Vangle`:點 `i` 到前後各 `corner_surround` 個點的差向量和,兩者的夾角(度;直線 = 180)。
fn corner_angle(pts: &[P], i: usize, o: &O) -> f32 {
    let n = pts.len();
    let (mut v_in, mut v_out) = ((0.0, 0.0), (0.0, 0.0));
    for k in 1..=o.corner_surround as usize {
        v_in = add(v_in, sub(pts[(i + n - k % n) % n], pts[i]));
        v_out = add(v_out, sub(pts[(i + k) % n], pts[i]));
    }
    dot(norm(v_in), norm(v_out)).clamp(-1.0, 1.0).acos().to_degrees()
}

/// `find_corners`。
fn find_corners(pts: &[P], o: &O) -> Vec<usize> {
    let n = pts.len();
    let surround = o.corner_surround as usize;
    let mut corners: Vec<usize> = Vec::new();
    let mut p = 0;
    while p < n {
        let mut angle = corner_angle(pts, p, o);
        if angle <= o.corner_threshold {
            let (mut best_angle, mut best_index) = (angle, p);
            let mut equally_good: Vec<usize> = Vec::new();
            let (mut q, mut i) = (p, p + 1);
            loop {
                if angle <= o.corner_always_threshold && q >= p {
                    corners.push(q);
                }
                if i >= best_index + surround || i >= n {
                    break;
                }
                q = i % n;
                angle = corner_angle(pts, q, o);
                if (angle - best_angle).abs() <= 1e-3 {
                    equally_good.push(q);
                } else if angle < best_angle {
                    best_angle = angle;
                    best_index = q;
                    i = q;
                    equally_good.clear();
                }
                i += 1;
            }
            if best_angle > o.corner_always_threshold && best_index >= p {
                corners.push(best_index);
                corners.extend(equally_good);
            }
            p = if q < p { n } else { q };
        }
        p += 1;
    }
    // `remove_adjacent_corners`(簡化):相鄰的轉角只留前一個。
    corners.sort_unstable();
    corners.dedup();
    let mut kept: Vec<usize> = Vec::new();
    for c in corners {
        if kept.last().is_none_or(|&l| c != l + 1) {
            kept.push(c);
        }
    }
    if kept.len() > 1 && kept[0] == 0 && *kept.last().unwrap() == n - 1 {
        kept.pop();
    }
    kept
}

/// `remove_knee_points`:去掉單位步長階梯上、轉向與整圈同向的點(凸角)。開放曲線的兩端不動。
/// `clockwise` 是整圈的轉向(螢幕座標、y 向下,面積為正 = 順時針)。
fn remove_knees(curve: &[P], cyclic: bool, clockwise: bool) -> Vec<P> {
    let n = curve.len();
    let offset = if cyclic { 0 } else { 1 };
    if n < 3 {
        return curve.to_vec();
    }
    let mut previous = curve[if cyclic { n - 1 } else { 0 }];
    let mut out = Vec::new();
    if !cyclic {
        out.push(curve[0]);
    }
    for i in offset..n - offset {
        let (current, next) = (curve[i], curve[(i + 1) % n]);
        let (pd, nd) = (sub(previous, current), sub(next, current));
        let one_zero = |v: P| (v.0 == 0.0 && v.1 != 0.0) || (v.1 == 0.0 && v.0 != 0.0);
        let knee = one_zero(pd)
            && one_zero(nd)
            && if clockwise {
                (pd.0 == -1.0 && nd.1 == 1.0) || (pd.1 == 1.0 && nd.0 == 1.0) || (pd.0 == 1.0 && nd.1 == -1.0) || (pd.1 == -1.0 && nd.0 == -1.0)
            } else {
                (pd.1 == 1.0 && nd.0 == -1.0) || (pd.0 == 1.0 && nd.1 == 1.0) || (pd.1 == -1.0 && nd.0 == 1.0) || (pd.0 == -1.0 && nd.1 == -1.0)
            };
        if !knee {
            previous = current;
            out.push(current);
        }
    }
    if !cyclic {
        out.push(curve[n - 1]);
    }
    out
}

/// `find_curve_vectors`:點 `i` 前後各 `surround` 個點的差向量和(不繞過開放曲線的端點;後面取的點不多於前面的)和點數。
fn curve_vectors(curve: &[P], i: usize, cyclic: bool, surround: usize) -> (P, P, usize) {
    let n = curve.len();
    let avail_before = if cyclic { surround } else { i.min(surround) };
    let avail_after = if cyclic { surround } else { (n - 1 - i).min(surround) };
    let count = avail_before.min(avail_after);
    let (mut v_in, mut v_out) = ((0.0, 0.0), (0.0, 0.0));
    for k in 1..=count {
        v_in = add(v_in, sub(curve[(i + n - k) % n], curve[i]));
        v_out = add(v_out, sub(curve[(i + k) % n], curve[i]));
    }
    (v_in, v_out, count)
}

/// `filter_angle`(照搬,含 `fmod(angle, 1990)`)。
fn filter_angle(a: P, b: P) -> f32 {
    let mut angle = dot(norm(a), norm(b)).clamp(-1.0, 1.0).acos().to_degrees();
    angle %= 1990.0;
    if angle > 45.0 {
        angle = 90.0 - angle;
    }
    angle
}

/// `filter`:平滑一條曲線;開放曲線的兩端不動。
fn filter(curve: &mut [P], cyclic: bool, o: &O) {
    let n = curve.len();
    if n < 5 {
        return;
    }
    let offset = if cyclic { 0 } else { 1 };
    for _ in 0..o.filter_iteration_count {
        let old = curve.to_vec();
        for i in offset..n - offset {
            let (mut v_in, mut v_out, mut count) = curve_vectors(&old, i, cyclic, o.filter_surround as usize);
            let angle = filter_angle(v_in, v_out);
            let (a_in, a_out, a_count) = curve_vectors(&old, i, cyclic, o.filter_alternative_surround as usize);
            let angle_alt = filter_angle(a_in, a_out);
            let sum = add(a_in, a_out);
            if angle_alt - angle >= o.filter_epsilon && sum.0 != 0.0 && sum.1 != 0.0 {
                (v_in, v_out, count) = (a_in, a_out, a_count);
            }
            if count > 0 {
                curve[i] = add(old[i], mul(add(v_in, v_out), o.filter_percent / count as f32));
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Bez([P; 4]);

impl Bez {
    fn at(&self, t: f32) -> P {
        let [a, b, c, d] = self.0;
        let u = 1.0 - t;
        add(add(mul(a, u * u * u), mul(b, 3.0 * u * u * t)), add(mul(c, 3.0 * u * t * t), mul(d, t * t * t)))
    }

    fn d1(&self, t: f32) -> P {
        let [a, b, c, d] = self.0;
        let u = 1.0 - t;
        add(add(mul(sub(b, a), 3.0 * u * u), mul(sub(c, b), 6.0 * u * t)), mul(sub(d, c), 3.0 * t * t))
    }

    fn d2(&self, t: f32) -> P {
        let [a, b, c, d] = self.0;
        let u = 1.0 - t;
        add(mul(add(sub(c, mul(b, 2.0)), a), 6.0 * u), mul(add(sub(d, mul(c, 2.0)), b), 6.0 * t))
    }
}

/// 擬合出的一段:`linear` 時輸出沒有控制柄(控制點保留,`change_bad_lines` 可以改回曲線);`linearity` 越小越直。
#[derive(Clone, Copy)]
struct Spline {
    b: Bez,
    linear: bool,
    linearity: f32,
}

fn chord_params(pts: &[P]) -> Vec<f32> {
    let mut u = vec![0.0];
    for w in pts.windows(2) {
        u.push(u.last().unwrap() + len(sub(w[1], w[0])));
    }
    let total = *u.last().unwrap();
    if total > 0.0 {
        u.iter_mut().for_each(|v| *v /= total);
    }
    u
}

/// 以端點切線 `t1`、`t2` 與參數 `u` 求最小平方的三次貝茲(Schneider)。
fn generate(pts: &[P], u: &[f32], t1: P, t2: P) -> Bez {
    let (first, last) = (pts[0], pts[pts.len() - 1]);
    let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (p, &t) in pts.iter().zip(u) {
        let s = 1.0 - t;
        let a1 = mul(t1, 3.0 * s * s * t);
        let a2 = mul(t2, 3.0 * s * t * t);
        c00 += dot(a1, a1);
        c01 += dot(a1, a2);
        c11 += dot(a2, a2);
        let base = Bez([first, first, last, last]).at(t);
        let tmp = sub(*p, base);
        x0 += dot(a1, tmp);
        x1 += dot(a2, tmp);
    }
    let det = c00 * c11 - c01 * c01;
    let seg = len(sub(last, first));
    let (mut a1, mut a2) = if det.abs() > 1e-12 { ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det) } else { (0.0, 0.0) };
    if a1 < seg * 1e-3 || a2 < seg * 1e-3 {
        a1 = seg / 3.0;
        a2 = seg / 3.0;
    }
    Bez([first, add(first, mul(t1, a1)), add(last, mul(t2, a2)), last])
}

fn reparameterize(b: &Bez, pts: &[P], u: &[f32]) -> Vec<f32> {
    pts.iter()
        .zip(u)
        .map(|(&p, &t)| {
            let d = sub(b.at(t), p);
            let (d1, d2) = (b.d1(t), b.d2(t));
            let den = dot(d1, d1) + dot(d, d2);
            if den.abs() < 1e-9 { t } else { (t - dot(d, d1) / den).clamp(0.0, 1.0) }
        })
        .collect()
}

/// 最大平方誤差與其點的索引(不含端點)。
fn max_error(b: &Bez, pts: &[P], u: &[f32]) -> (f32, usize) {
    let (mut worst, mut at) = (0.0, pts.len() / 2);
    for i in 1..pts.len() - 1 {
        let d = sub(b.at(u[i]), pts[i]);
        let e = dot(d, d);
        if e >= worst {
            (worst, at) = (e, i);
        }
    }
    (worst, at)
}

fn line(a: P, b: P) -> Spline {
    Spline { b: Bez([a, a, b, b]), linear: true, linearity: 0.0 }
}

/// `spline_linear_enough`:曲線上各點(在它們的參數處)到起訖點連線的平均距離;`linearity` 再除以點數。
fn linear_enough(b: &Bez, u: &[f32], o: &O) -> Spline {
    let (a, e) = (b.0[0], b.0[3]);
    let d = sub(e, a);
    let l = len(d);
    let total: f32 = u
        .iter()
        .map(|&t| {
            let p = b.at(t);
            if l < 1e-9 { len(sub(p, a)) } else { ((p.0 - a.0) * d.1 - (p.1 - a.1) * d.0).abs() / l }
        })
        .sum();
    let mean = total / u.len() as f32;
    Spline { b: *b, linear: mean < o.line_threshold, linearity: mean / u.len() as f32 }
}

fn fit(pts: &[P], t1: P, t2: P, o: &O, out: &mut Vec<Spline>) {
    let n = pts.len();
    if n < 4 {
        out.push(line(pts[0], pts[n - 1]));
        return;
    }
    let limit = o.error_threshold * o.error_threshold;
    let mut u = chord_params(pts);
    let mut b = generate(pts, &u, t1, t2);
    let (mut err, mut at) = max_error(&b, pts, &u);
    for _ in 0..8 {
        if err <= limit {
            out.push(linear_enough(&b, &u, o));
            return;
        }
        u = reparameterize(&b, pts, &u);
        b = generate(pts, &u, t1, t2);
        (err, at) = max_error(&b, pts, &u);
    }
    if err <= limit {
        out.push(linear_enough(&b, &u, o));
        return;
    }
    let at = at.clamp(1, n - 2);
    let center = norm(sub(pts[at - 1], pts[at + 1]));
    fit(&pts[..=at], t1, center, o, out);
    fit(&pts[at..], mul(center, -1.0), t2, o, out);
}

/// 一條曲線(兩端是轉角或一圈的起訖點)擬合成貝茲段;`change_bad_lines` 在這裡做。
fn fit_curve(pts: &[P], cyclic: bool, o: &O) -> Vec<Spline> {
    let n = pts.len();
    let mut out = Vec::new();
    if n < 2 {
        return out;
    }
    let k = (o.tangent_surround as usize).min(n - 1);
    let (t1, t2) = if cyclic && n > 2 * k {
        let t = norm(sub(pts[k], pts[n - 1 - k]));
        (t, mul(t, -1.0))
    } else {
        (norm(sub(pts[k], pts[0])), norm(sub(pts[n - 1 - k], pts[n - 1])))
    };
    fit(pts, t1, t2, o, &mut out);
    // 有三次曲線時,不夠直的直線改回曲線。
    if out.iter().any(|s| !s.linear) {
        for s in &mut out {
            if s.linear && s.linearity > o.line_reversion_threshold {
                s.linear = false;
            }
        }
    }
    out
}

/// `align`:一圈擬合完後,同一段起訖點在某軸上相差不到 `align_threshold` 的,連同前一段終點、後一段起點一起對齊到中點。
fn align(sp: &mut [Spline], o: &O) {
    let m = sp.len();
    for _ in 0..100 {
        let mut changed = false;
        for i in 0..m {
            for axis in 0..2 {
                let get = |p: P| if axis == 0 { p.0 } else { p.1 };
                let (start, end) = (get(sp[i].b.0[0]), get(sp[i].b.0[3]));
                let delta = (end - start).abs();
                if delta > 1e-3 && delta <= o.align_threshold {
                    let mid = (start + end) / 2.0;
                    let set = |p: &mut P| if axis == 0 { p.0 = mid } else { p.1 = mid };
                    set(&mut sp[i].b.0[0]);
                    set(&mut sp[i].b.0[3]);
                    set(&mut sp[(i + m - 1) % m].b.0[3]);
                    set(&mut sp[(i + 1) % m].b.0[0]);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
}

/// 一圈輪廓(`Selection::outline` 的迴圈)擬合成一條封閉筆劃。
pub fn trace_loop(corners: &[Point], o: &O) -> Option<PathStroke> {
    let pts = dense(corners);
    let n = pts.len();
    if n < 3 {
        return None;
    }
    let area: f32 = (0..n).map(|i| pts[i].0 * pts[(i + 1) % n].1 - pts[(i + 1) % n].0 * pts[i].1).sum();
    let clockwise = area > 0.0;
    let found = if n > o.corner_surround as usize * 2 + 2 { find_corners(&pts, o) } else { Vec::new() };
    let mut curves: Vec<(Vec<P>, bool)> = Vec::new();
    if found.is_empty() {
        curves.push((pts.clone(), true));
    } else {
        for (k, &from) in found.iter().enumerate() {
            let to = found[(k + 1) % found.len()];
            let mut c = Vec::new();
            let mut i = from;
            loop {
                c.push(pts[i]);
                if i == to && (c.len() > 1 || found.len() == 1) {
                    break;
                }
                i = (i + 1) % n;
            }
            curves.push((c, false));
        }
    }
    let mut splines: Vec<Spline> = Vec::new();
    for (mut c, cyclic) in curves {
        if !o.keep_knees {
            c = remove_knees(&c, cyclic, clockwise);
        }
        filter(&mut c, cyclic, o);
        // 環狀曲線補上起點當終點,讓整圈從同一點開始、回到同一點。
        if cyclic {
            c.push(c[0]);
        }
        splines.extend(fit_curve(&c, cyclic, o));
    }
    if splines.len() < 2 {
        return None;
    }
    align(&mut splines, o);
    // 第 i 個錨點是第 i 段的起點;進入它的控制柄是前一段的第二個控制點(直線沒有控制柄)。
    let m = splines.len();
    let nodes = (0..m)
        .map(|i| {
            let (this, prev) = (&splines[i], &splines[(i + m - 1) % m]);
            let pos = this.b.0[0];
            PathNode {
                pos,
                handle_in: if prev.linear { pos } else { prev.b.0[2] },
                handle_out: if this.linear { pos } else { this.b.0[1] },
            }
        })
        .collect();
    Some(PathStroke { nodes, closed: true })
}
