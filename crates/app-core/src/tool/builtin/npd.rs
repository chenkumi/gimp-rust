//! N 點變形的網格模型。
//!
//! 移植自 GEGL(GPL-3.0-or-later):`libs/npd/graphics.c`(`npd_create_mesh`)、`lattice_cut.c`、
//! `deformation.c`(ARAP / ASAP)、`npd_common.c`(控制點、MLS 權重)。座標是圖層座標。
//! `npd_find_edges` + `npd_cut_edges` 的分組改用等價的寫法:格點周圍的格子只經由「不是全透明」的共用邊相連。

use rayon::prelude::*;

pub type Point = (f32, f32);

const EPSILON: f32 = 0.00001;
/// `control_point_radius`
pub const RADIUS: f32 = 6.0;

pub struct Model {
    /// 每格四角(左上、右上、右下、左下)的原位與現位。
    pub reference: Vec<[Point; 4]>,
    pub current: Vec<[Point; 4]>,
    weights: Vec<[f32; 4]>,
    /// 重疊在同一位置的角:`(格子, 角)`。
    groups: Vec<Vec<(u32, u8)>>,
    /// 網格線:不重複的邊(兩端的格子與角)。畫網格用,建立時算一次。
    edges: Vec<[(u32, u8); 2]>,
    /// 控制點:所屬的組與位置。
    pub controls: Vec<(usize, Point)>,
}

impl Model {
    /// `opaque(x, y)`:像素不是全透明。
    pub fn new(width: u32, height: u32, square: u32, opaque: impl Fn(i64, i64) -> bool) -> Self {
        let (w, h, s) = (width as i64, height as i64, square.max(1) as i64);
        let (cols, rows) = ((w + s - 1) / s, (h + s - 1) / s);
        let inside = |x: i64, y: i64| x >= 0 && y >= 0 && x < w && y < h && opaque(x, y);
        let mut cell = vec![None; (cols * rows) as usize];
        let mut reference = Vec::new();
        for cy in 0..rows {
            for cx in 0..cols {
                if (cy * s..(cy + 1) * s).any(|y| (cx * s..(cx + 1) * s).any(|x| inside(x, y))) {
                    cell[(cy * cols + cx) as usize] = Some(reference.len() as u32);
                    let (x0, y0, x1, y1) = ((cx * s) as f32, (cy * s) as f32, ((cx + 1) * s) as f32, ((cy + 1) * s) as f32);
                    reference.push([(x0, y0), (x1, y0), (x1, y1), (x0, y1)]);
                }
            }
        }
        let empty_edge = |(x1, y1): (i64, i64), (x2, y2): (i64, i64)| (y1.min(y2) * s..=y1.max(y2) * s).all(|y| (x1.min(x2) * s..=x1.max(x2) * s).all(|x| !inside(x, y)));
        let mut groups = Vec::new();
        for r in 0..=rows {
            for c in 0..=cols {
                // 依序:左上、右上、右下、左下的格子,以及它在該格的角。
                let around = [(r - 1, c - 1, 2u8), (r - 1, c, 3), (r, c, 0), (r, c - 1, 1)];
                // 相鄰兩格之間的邊:上、右、下、左(從這個格點出發)。
                let ends = [(c, r - 1), (c + 1, r), (c, r + 1), (c - 1, r)];
                let joined: [bool; 4] = std::array::from_fn(|i| {
                    let (x, y) = ends[i];
                    x >= 0 && y >= 0 && x <= cols && y <= rows && !empty_edge((c, r), (x, y))
                });
                let mut label = [0, 1, 2, 3];
                for (edge, (a, b)) in [(0, 1), (1, 2), (2, 3), (3, 0)].into_iter().enumerate() {
                    if joined[edge] {
                        let (keep, drop) = (label[a], label[b]);
                        label.iter_mut().filter(|l| **l == drop).for_each(|l| *l = keep);
                    }
                }
                for group in 0..4 {
                    let members: Vec<(u32, u8)> = around
                        .iter()
                        .zip(label)
                        .filter(|&(&(y, x, _), l)| l == group && x >= 0 && y >= 0 && x < cols && y < rows)
                        .filter_map(|(&(y, x, corner), _)| cell[(y * cols + x) as usize].map(|q| (q, corner)))
                        .collect();
                    if !members.is_empty() {
                        groups.push(members);
                    }
                }
            }
        }
        // 兩端屬於同一對角組的邊是同一條(被切開的地方分屬不同組,各畫各的)。
        let mut group_of = vec![[0usize; 4]; reference.len()];
        for (g, members) in groups.iter().enumerate() {
            for &(q, c) in members {
                group_of[q as usize][c as usize] = g;
            }
        }
        let mut seen = std::collections::HashSet::new();
        let mut edges = Vec::new();
        for (q, corners) in group_of.iter().enumerate() {
            for c in 0..4 {
                let n = (c + 1) % 4;
                if seen.insert((corners[c].min(corners[n]), corners[c].max(corners[n]))) {
                    edges.push([(q as u32, c as u8), (q as u32, n as u8)]);
                }
            }
        }
        Self { current: reference.clone(), weights: vec![[1.0; 4]; reference.len()], reference, groups, edges, controls: Vec::new() }
    }

    /// 目前的網格線 `[x0, y0, x1, y1]`,平移 `by`。
    pub fn lines(&self, by: Point) -> Vec<[f32; 4]> {
        self.edges
            .iter()
            .map(|&[(q, c), (r, d)]| {
                let (a, b) = (self.current[q as usize][c as usize], self.current[r as usize][d as usize]);
                [a.0 + by.0, a.1 + by.1, b.0 + by.0, b.1 + by.1]
            })
            .collect()
    }

    fn position(&self, group: usize) -> Point {
        let (q, c) = self.groups[group][0];
        self.current[q as usize][c as usize]
    }

    /// 半徑內的控制點(兩軸各自比較)。
    pub fn control_at(&self, at: Point) -> Option<usize> {
        self.controls.iter().position(|(_, p)| (p.0 - at.0).abs() < RADIUS && (p.1 - at.1).abs() < RADIUS)
    }

    /// `npd_add_control_point`:釘在最近的格點上;那裡已有控制點就不加。
    pub fn add_control(&mut self, at: Point, mls: Option<f32>) -> Option<usize> {
        let distance = |g: usize| {
            let p = self.position(g);
            (p.0 - at.0).powi(2) + (p.1 - at.1).powi(2)
        };
        let Some(closest) = (0..self.groups.len()).min_by(|&a, &b| distance(a).total_cmp(&distance(b))) else { return None };
        let p = self.position(closest);
        if let Some(there) = self.control_at(p) {
            return Some(there);
        }
        self.controls.push((closest, p));
        self.weigh(mls);
        Some(self.controls.len() - 1)
    }

    pub fn remove_last(&mut self, mls: Option<f32>) {
        self.controls.pop();
        self.weigh(mls);
    }

    /// `npd_compute_MLS_weights`;`None` = 不用 MLS(權重都是 1)。
    pub fn weigh(&mut self, mls: Option<f32>) {
        for g in 0..self.groups.len() {
            let (q, c) = self.groups[g][0];
            let here = self.reference[q as usize][c as usize];
            let weight = match mls {
                Some(alpha) if !self.controls.is_empty() => {
                    let nearest = self
                        .controls
                        .iter()
                        .map(|&(cg, _)| {
                            let (q, c) = self.groups[cg][0];
                            let p = self.reference[q as usize][c as usize];
                            (p.0 - here.0).powi(2) + (p.1 - here.1).powi(2)
                        })
                        .fold(f32::INFINITY, f32::min);
                    1.0 / if nearest.abs() < EPSILON { EPSILON } else { nearest }.powf(alpha)
                }
                _ => 1.0,
            };
            for &(q, c) in &self.groups[g] {
                self.weights[q as usize][c as usize] = weight;
            }
        }
    }

    /// `npd_deform_model`:`iterations` 次。`asap` = 盡量相似(可縮放),否則盡量剛性。
    pub fn deform(&mut self, iterations: u32, asap: bool) {
        for _ in 0..iterations {
            for &(group, at) in &self.controls {
                for &(q, c) in &self.groups[group] {
                    self.current[q as usize][c as usize] = at;
                }
            }
            // 每個格子各自獨立,平行算;接著各組取平均(先平行算出,再寫回)。
            self.current
                .par_iter_mut()
                .with_min_len(512)
                .zip(&self.reference)
                .zip(&self.weights)
                .for_each(|((current, reference), weights)| fit(reference, current, weights, asap));
            let current = &self.current;
            let means: Vec<Point> = self
                .groups
                .par_iter()
                .with_min_len(512)
                .map(|group| {
                    let (mut x, mut y) = (0.0, 0.0);
                    for &(q, c) in group {
                        x += current[q as usize][c as usize].0;
                        y += current[q as usize][c as usize].1;
                    }
                    (x / group.len() as f32, y / group.len() as f32)
                })
                .collect();
            for (group, mean) in self.groups.iter().zip(means) {
                if group.len() < 2 {
                    continue;
                }
                for &(q, c) in group {
                    self.current[q as usize][c as usize] = mean;
                }
            }
        }
    }
}

/// `npd_compute_ARSAP_transformation`:把格子換成「原格經旋轉(ASAP 加縮放)與平移後最接近現況」的樣子。
fn fit(reference: &[Point; 4], current: &mut [Point; 4], weights: &[f32; 4], asap: bool) {
    let centre = |points: &[Point; 4]| {
        let (mut x, mut y, mut total) = (0.0, 0.0, 0.0);
        for (p, w) in points.iter().zip(weights) {
            (x, y, total) = (x + w * p.0, y + w * p.1, total + w);
        }
        (x / total, y / total)
    };
    let (pc, qc) = (centre(reference), centre(current));
    let (mut a, mut b, mut size) = (0.0f32, 0.0f32, 0.0f32);
    for i in 0..4 {
        let (px, py) = (reference[i].0 - pc.0, reference[i].1 - pc.1);
        let (qx, qy) = (current[i].0 - qc.0, current[i].1 - qc.1);
        a += weights[i] * (px * qx + py * qy);
        b += weights[i] * (px * qy - py * qx);
        size += weights[i] * (px * px + py * py);
    }
    let mut mu = if asap { size } else { a.hypot(b) };
    if mu.abs() < EPSILON {
        mu = EPSILON;
    }
    let (r1, r2) = (a / mu, -b / mu);
    let x0 = qc.0 - (r1 * pc.0 + r2 * pc.1);
    let y0 = qc.1 - (-r2 * pc.0 + r1 * pc.1);
    for i in 0..4 {
        let p = reference[i];
        current[i] = (r1 * p.0 + r2 * p.1 + x0, -r2 * p.0 + r1 * p.1 + y0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transparent_gap_cuts_the_lattice_and_a_control_moves_only_its_part() {
        // 兩塊 20×20,中間隔一整格透明。
        let mut m = Model::new(60, 20, 20, |x, _| !(20..=40).contains(&x));
        assert_eq!((m.reference.len(), m.groups.len()), (2, 8));
        m.add_control((0.0, 0.0), None);
        m.controls[0].1 = (5.0, 3.0);
        m.deform(100, false);
        // 被拖的角到位,格子保持 20×20(單一控制點時可以轉)。
        let [a, b, c, _] = m.current[0];
        assert!((a.0 - 5.0).abs() < 0.01 && (a.1 - 3.0).abs() < 0.01, "{a:?}");
        assert!(((b.0 - a.0).hypot(b.1 - a.1) - 20.0).abs() < 0.01 && ((c.0 - b.0).hypot(c.1 - b.1) - 20.0).abs() < 0.01, "{:?}", m.current[0]);
        assert_eq!(m.current[1], m.reference[1]);
    }

    #[test]
    fn two_controls_rotate_rigidly() {
        let mut m = Model::new(40, 40, 20, |_, _| true);
        assert_eq!(m.groups.len(), 9);
        m.add_control((0.0, 0.0), None);
        m.add_control((40.0, 0.0), None);
        // 像拖曳一樣分段繞左上角轉 90 度。
        for step in 1..=10 {
            let angle = (step as f32 * 9.0).to_radians();
            m.controls[1].1 = (40.0 * angle.cos(), 40.0 * angle.sin());
            m.deform(100, false);
        }
        m.deform(1000, false);
        let corner = m.current[3][2];
        assert!((corner.0 + 40.0).abs() < 0.5 && (corner.1 - 40.0).abs() < 0.5, "{corner:?}");
    }
}
