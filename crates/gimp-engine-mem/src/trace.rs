//! Select > To Path 的曲線擬合:像素輪廓 → 貝茲樣條。
//!
//! 來源(GPL-3.0-or-later):`plug-ins/selection-to-path/fit.c`(`fitted_splines`、`split_at_corners`、`find_corners`、
//! `find_vectors`、`remove_adjacent_corners`、`filter`、`fit_curve`)。參數取它的預設值:`corner_threshold` 100、
//! `corner_always_threshold` 60、`corner_surround` 4、`filter_iteration_count` 4、`filter_percent` .33、`filter_surround` 2、
//! `error_threshold` .4、`line_threshold` .5、`tangent_surround` 3。
//!
//! 對齊的部分:輪廓取每個像素邊的格點(不先簡化)、轉角偵測(`find_corners`:以前後 `corner_surround` 點的向量和求夾角,
//! 夾角 ≤ 100° 且為附近最小者,或 ≤ 60°)、在轉角把輪廓切成曲線、曲線平滑(`filter`:每點加上前後鄰點差的 `filter_percent`
//! 倍,轉角端點不動)、擬合後最大誤差不得超過 `error_threshold`。
//!
//! **未對齊**:(1)沒有 `remove_knee_points`、`filter` 的 alternative surround、`change_bad_lines`、`align`;
//! `remove_adjacent_corners` 簡化成「相鄰的轉角只留前一個」。(2)擬合不是 `fit_with_least_squares`(它的 subdivide
//! 搜尋與 reparameterize 門檻),而是標準的 Schneider 最小平方三次貝茲加牛頓重新參數化、在最大誤差點遞迴切開;
//! 所以錨點的數量與位置可能與 GIMP 不同。(3)直線判定:該段所有點離弦不超過 `line_threshold` 就用沒有控制柄的直線。
//! (4)沒有 Select > To Path 的進階選項(各參數固定為預設值)。

use gimp_engine::{PathNode, PathStroke, Point};

type P = (f32, f32);

const CORNER_THRESHOLD: f32 = 100.0;
const CORNER_ALWAYS_THRESHOLD: f32 = 60.0;
const CORNER_SURROUND: usize = 4;
const FILTER_ITERATIONS: usize = 4;
const FILTER_PERCENT: f32 = 0.33;
const FILTER_SURROUND: usize = 2;
const ERROR_THRESHOLD: f32 = 0.4;
const LINE_THRESHOLD: f32 = 0.5;
const TANGENT_SURROUND: usize = 3;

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

/// `find_vectors` + `Vangle`:點 `i` 到前後各 `CORNER_SURROUND` 個點的差向量和,兩者的夾角(度;直線 = 180)。
fn corner_angle(pts: &[P], i: usize) -> f32 {
    let n = pts.len();
    let (mut v_in, mut v_out) = ((0.0, 0.0), (0.0, 0.0));
    for k in 1..=CORNER_SURROUND {
        v_in = add(v_in, sub(pts[(i + n - k % n) % n], pts[i]));
        v_out = add(v_out, sub(pts[(i + k) % n], pts[i]));
    }
    dot(norm(v_in), norm(v_out)).clamp(-1.0, 1.0).acos().to_degrees()
}

/// `find_corners`。
fn find_corners(pts: &[P]) -> Vec<usize> {
    let n = pts.len();
    let mut corners: Vec<usize> = Vec::new();
    let mut p = 0;
    while p < n {
        let mut angle = corner_angle(pts, p);
        if angle <= CORNER_THRESHOLD {
            let (mut best_angle, mut best_index) = (angle, p);
            let mut equally_good: Vec<usize> = Vec::new();
            let (mut q, mut i) = (p, p + 1);
            loop {
                if angle <= CORNER_ALWAYS_THRESHOLD && q >= p {
                    corners.push(q);
                }
                if i >= best_index + CORNER_SURROUND || i >= n {
                    break;
                }
                q = i % n;
                angle = corner_angle(pts, q);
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
            if best_angle > CORNER_ALWAYS_THRESHOLD && best_index >= p {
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

/// `filter`:平滑一條曲線;開放曲線的兩端不動。
fn filter(curve: &mut [P], cyclic: bool) {
    let n = curve.len();
    if n < 5 {
        return;
    }
    let offset = if cyclic { 0 } else { 1 };
    for _ in 0..FILTER_ITERATIONS {
        let old = curve.to_vec();
        for i in offset..n - offset {
            // 前後各取 `FILTER_SURROUND` 個點;開放曲線靠近端點時兩邊取一樣多。
            let count = if cyclic { FILTER_SURROUND } else { FILTER_SURROUND.min(i).min(n - 1 - i) };
            let mut sum = (0.0, 0.0);
            for k in 1..=count {
                sum = add(sum, sub(old[(i + n - k) % n], old[i]));
                sum = add(sum, sub(old[(i + k) % n], old[i]));
            }
            curve[i] = add(old[i], mul(sum, FILTER_PERCENT / count as f32));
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

fn line(a: P, b: P) -> Bez {
    Bez([a, a, b, b])
}

/// 這段點是否都離弦不超過 `LINE_THRESHOLD`。
fn straight(pts: &[P]) -> bool {
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let d = sub(b, a);
    let l = len(d);
    pts.iter().all(|&p| {
        let dist = if l < 1e-9 { len(sub(p, a)) } else { ((p.0 - a.0) * d.1 - (p.1 - a.1) * d.0).abs() / l };
        dist <= LINE_THRESHOLD
    })
}

fn fit(pts: &[P], t1: P, t2: P, out: &mut Vec<Bez>) {
    let n = pts.len();
    if n < 4 || straight(pts) {
        out.push(line(pts[0], pts[n - 1]));
        return;
    }
    let mut u = chord_params(pts);
    let mut b = generate(pts, &u, t1, t2);
    let (mut err, mut at) = max_error(&b, pts, &u);
    for _ in 0..8 {
        if err <= ERROR_THRESHOLD * ERROR_THRESHOLD {
            out.push(b);
            return;
        }
        u = reparameterize(&b, pts, &u);
        b = generate(pts, &u, t1, t2);
        (err, at) = max_error(&b, pts, &u);
    }
    if err <= ERROR_THRESHOLD * ERROR_THRESHOLD {
        out.push(b);
        return;
    }
    let at = at.clamp(1, n - 2);
    let center = norm(sub(pts[at - 1], pts[at + 1]));
    fit(&pts[..=at], t1, center, out);
    fit(&pts[at..], mul(center, -1.0), t2, out);
}

/// 一條曲線(兩端是轉角或一圈的起訖點)擬合成貝茲段。
fn fit_curve(pts: &[P], cyclic: bool) -> Vec<Bez> {
    let n = pts.len();
    let mut out = Vec::new();
    if n < 2 {
        return out;
    }
    let k = TANGENT_SURROUND.min(n - 1);
    let (t1, t2) = if cyclic && n > 2 * k {
        let t = norm(sub(pts[k], pts[n - 1 - k]));
        (t, mul(t, -1.0))
    } else {
        (norm(sub(pts[k], pts[0])), norm(sub(pts[n - 1 - k], pts[n - 1])))
    };
    fit(pts, t1, t2, &mut out);
    out
}

/// 一圈輪廓(`Selection::outline` 的迴圈)擬合成一條封閉筆劃。
pub fn trace_loop(corners: &[Point]) -> Option<PathStroke> {
    let pts = dense(corners);
    let n = pts.len();
    if n < 3 {
        return None;
    }
    let found = if n > CORNER_SURROUND * 2 + 2 { find_corners(&pts) } else { Vec::new() };
    let mut curves: Vec<(Vec<P>, bool)> = Vec::new();
    if found.is_empty() {
        let mut c = pts.clone();
        c.push(pts[0]);
        curves.push((c, true));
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
    let mut beziers: Vec<Bez> = Vec::new();
    for (mut c, cyclic) in curves {
        // 環狀曲線最後一點是重複的起點,不參與平滑。
        if cyclic {
            c.pop();
            filter(&mut c, true);
            c.push(c[0]);
        } else {
            filter(&mut c, false);
        }
        beziers.extend(fit_curve(&c, cyclic));
    }
    if beziers.len() < 2 {
        return None;
    }
    // 第 i 個錨點是第 i 段的起點;進入它的控制柄是前一段的第二個控制點。
    let m = beziers.len();
    let nodes = (0..m)
        .map(|i| PathNode { pos: beziers[i].0[0], handle_in: beziers[(i + m - 1) % m].0[2], handle_out: beziers[i].0[1] })
        .collect();
    Some(PathStroke { nodes, closed: true })
}
