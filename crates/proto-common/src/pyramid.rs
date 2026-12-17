use std::collections::HashMap;

/// 每個分塊的邊長(該層像素)。
pub const TILE: u32 = 512;

/// (mip 層, 分塊 x, 分塊 y)
pub type TileKey = (u8, u32, u32);

struct Level {
    w: u32,
    h: u32,
    /// 緊密排列的 BGRA8(不透明,故預乘與否相同)。
    px: Vec<u8>,
}

/// 影像 mip 金字塔 + 每個分塊的版本號(用來讓 UI 判斷是否要重新上傳)。
pub struct Pyramid {
    levels: Vec<Level>,
    versions: HashMap<TileKey, u64>,
    counter: u64,
}

impl Pyramid {
    /// 以程序化圖樣產生 w×h 的測試影像,並建立到 ≤TILE 為止的 mip 鏈。
    pub fn generate(w: u32, h: u32) -> Self {
        let mut px = vec![0u8; (w as usize) * (h as usize) * 4];
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let rows_per = (h as usize).div_ceil(threads).max(1);
        std::thread::scope(|s| {
            for (ci, chunk) in px.chunks_mut(rows_per * w as usize * 4).enumerate() {
                s.spawn(move || {
                    for (ri, row) in chunk.chunks_mut(w as usize * 4).enumerate() {
                        let y = (ci * rows_per + ri) as u32;
                        for x in 0..w {
                            let (b, g, r) = pattern(x, y, w, h);
                            let o = x as usize * 4;
                            row[o] = b;
                            row[o + 1] = g;
                            row[o + 2] = r;
                            row[o + 3] = 255;
                        }
                    }
                });
            }
        });

        let mut levels = vec![Level { w, h, px }];
        while levels.last().is_some_and(|l| l.w > TILE || l.h > TILE) {
            let prev = levels.last().expect("non-empty");
            let (nw, nh) = ((prev.w / 2).max(1), (prev.h / 2).max(1));
            let mut next = Level { w: nw, h: nh, px: vec![0; nw as usize * nh as usize * 4] };
            downsample(prev, &mut next, 0, 0, nw, nh);
            levels.push(next);
        }
        Self { levels, versions: HashMap::new(), counter: 0 }
    }

    pub fn width(&self) -> u32 {
        self.levels[0].w
    }
    pub fn height(&self) -> u32 {
        self.levels[0].h
    }
    pub fn max_level(&self) -> usize {
        self.levels.len() - 1
    }
    pub fn level_size(&self, level: usize) -> (u32, u32) {
        (self.levels[level].w, self.levels[level].h)
    }
    pub fn memory_mib(&self) -> usize {
        self.levels.iter().map(|l| l.px.len()).sum::<usize>() >> 20
    }

    /// 該層的分塊範圍 `(x, y, w, h)`(該層像素)。
    pub fn tile_rect(&self, level: usize, tx: u32, ty: u32) -> (u32, u32, u32, u32) {
        let l = &self.levels[level];
        let (x, y) = (tx * TILE, ty * TILE);
        (x, y, TILE.min(l.w - x), TILE.min(l.h - y))
    }

    /// 與影像座標矩形 (x0,y0)-(x1,y1) 相交的分塊(座標為原圖像素,內部換算成該層)。
    pub fn visible_tiles(&self, level: usize, x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<(u32, u32)> {
        let l = &self.levels[level];
        let s = (1u32 << level) as f32;
        let (lx0, ly0) = ((x0 / s).max(0.0), (y0 / s).max(0.0));
        let (lx1, ly1) = ((x1 / s).min(l.w as f32), (y1 / s).min(l.h as f32));
        if lx1 <= lx0 || ly1 <= ly0 {
            return Vec::new();
        }
        let tx0 = lx0 as u32 / TILE;
        let ty0 = ly0 as u32 / TILE;
        let tx1 = ((lx1.ceil() as u32).saturating_sub(1)) / TILE;
        let ty1 = ((ly1.ceil() as u32).saturating_sub(1)) / TILE;
        let mut out = Vec::new();
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                out.push((tx, ty));
            }
        }
        out
    }

    pub fn version(&self, key: TileKey) -> u64 {
        self.versions.get(&key).copied().unwrap_or(0)
    }

    /// 複製一個分塊的 BGRA 像素(緊密排列),回傳 `(w, h, bytes)`。
    pub fn copy_tile(&self, level: usize, tx: u32, ty: u32) -> (u32, u32, Vec<u8>) {
        let l = &self.levels[level];
        let (x, y, w, h) = self.tile_rect(level, tx, ty);
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in y..y + h {
            let start = ((row * l.w + x) * 4) as usize;
            out.extend_from_slice(&l.px[start..start + (w * 4) as usize]);
        }
        (w, h, out)
    }

    /// 壓力負載:在原圖的矩形上做可分離方框模糊,更新 mip 並遞增受影響分塊的版本。
    /// 回傳受影響的 (層, 分塊) 數量。
    pub fn blur_rect(&mut self, x: u32, y: u32, w: u32, h: u32, radius: u32) -> usize {
        let (x, y, w, h) = self.clamp_rect(x, y, w, h);
        if w == 0 || h == 0 {
            return 0;
        }
        box_blur(&mut self.levels[0], x, y, w, h, radius);
        let (mut rx0, mut ry0, mut rx1, mut ry1) = (x, y, x + w, y + h);
        let mut touched = self.bump(0, rx0, ry0, rx1, ry1);
        for lv in 1..self.levels.len() {
            rx0 /= 2;
            ry0 /= 2;
            rx1 = rx1.div_ceil(2);
            ry1 = ry1.div_ceil(2);
            let (before, after) = self.levels.split_at_mut(lv);
            let next = &mut after[0];
            rx1 = rx1.min(next.w);
            ry1 = ry1.min(next.h);
            downsample(&before[lv - 1], next, rx0, ry0, rx1, ry1);
            touched += self.bump(lv, rx0, ry0, rx1, ry1);
        }
        touched
    }

    fn clamp_rect(&self, x: u32, y: u32, w: u32, h: u32) -> (u32, u32, u32, u32) {
        let l = &self.levels[0];
        let x = x.min(l.w);
        let y = y.min(l.h);
        (x, y, w.min(l.w - x), h.min(l.h - y))
    }

    fn bump(&mut self, level: usize, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
        if x1 <= x0 || y1 <= y0 {
            return 0;
        }
        self.counter += 1;
        let v = self.counter;
        let (tx0, ty0) = (x0 / TILE, y0 / TILE);
        let (tx1, ty1) = ((x1 - 1) / TILE, (y1 - 1) / TILE);
        let mut n = 0;
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                self.versions.insert((level as u8, tx, ty), v);
                n += 1;
            }
        }
        n
    }
}

fn pattern(x: u32, y: u32, w: u32, h: u32) -> (u8, u8, u8) {
    let r = (x as u64 * 255 / w as u64) as u8;
    let g = (y as u64 * 255 / h as u64) as u8;
    let checker = (((x / 64) + (y / 64)) & 1) as u8;
    let mut b = 70 + checker * 130;
    // 細節:同心圓與雜訊,讓模糊與縮放都看得出差異。
    let (dx, dy) = (x as f32 - w as f32 * 0.5, y as f32 - h as f32 * 0.5);
    let ring = ((dx * dx + dy * dy).sqrt() / 24.0).sin();
    if ring > 0.92 {
        b = 255;
    }
    let n = hash(x, y) as u8 >> 5;
    (b.saturating_add(n), g.saturating_add(n), r.saturating_add(n))
}

fn hash(x: u32, y: u32) -> u32 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^ (h >> 12)
}

/// 把 `src` 的 2×2 平均寫入 `dst` 的矩形 (x0,y0)-(x1,y1)(皆為 dst 座標)。
fn downsample(src: &Level, dst: &mut Level, x0: u32, y0: u32, x1: u32, y1: u32) {
    for y in y0..y1.min(dst.h) {
        for x in x0..x1.min(dst.w) {
            let (sx, sy) = ((x * 2).min(src.w - 1), (y * 2).min(src.h - 1));
            let (sx1, sy1) = ((sx + 1).min(src.w - 1), (sy + 1).min(src.h - 1));
            let idx = |px: u32, py: u32| ((py * src.w + px) * 4) as usize;
            let (a, b, c, d) = (idx(sx, sy), idx(sx1, sy), idx(sx, sy1), idx(sx1, sy1));
            let o = ((y * dst.w + x) * 4) as usize;
            for k in 0..4 {
                let s = src.px[a + k] as u32 + src.px[b + k] as u32 + src.px[c + k] as u32 + src.px[d + k] as u32;
                dst.px[o + k] = (s / 4) as u8;
            }
        }
    }
}

/// 可分離方框模糊(滑動視窗),只處理矩形內部,邊緣夾住。
fn box_blur(l: &mut Level, x: u32, y: u32, w: u32, h: u32, radius: u32) {
    let (w, h, r) = (w as usize, h as usize, radius as usize);
    let stride = l.w as usize * 4;
    let (x, y) = (x as usize, y as usize);
    let mut tmp = vec![0u8; w * h * 4];
    let win = (2 * r + 1) as u32;

    for row in 0..h {
        let base = (y + row) * stride + x * 4;
        for ch in 0..4 {
            let get = |i: isize| -> u32 {
                let i = i.clamp(0, w as isize - 1) as usize;
                l.px[base + i * 4 + ch] as u32
            };
            let mut sum: u32 = (-(r as isize)..=r as isize).map(get).sum();
            for col in 0..w {
                tmp[(row * w + col) * 4 + ch] = (sum / win) as u8;
                sum += get(col as isize + r as isize + 1);
                sum -= get(col as isize - r as isize);
            }
        }
    }
    for col in 0..w {
        for ch in 0..4 {
            let get = |i: isize| -> u32 {
                let i = i.clamp(0, h as isize - 1) as usize;
                tmp[(i * w + col) * 4 + ch] as u32
            };
            let mut sum: u32 = (-(r as isize)..=r as isize).map(get).sum();
            for row in 0..h {
                l.px[(y + row) * stride + (x + col) * 4 + ch] = (sum / win) as u8;
                sum += get(row as isize + r as isize + 1);
                sum -= get(row as isize - r as isize);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_chain_ends_at_tile_size() {
        let p = Pyramid::generate(2000, 1500);
        let (w, h) = p.level_size(p.max_level());
        assert!(w <= TILE && h <= TILE);
        assert_eq!(p.level_size(1), (1000, 750));
    }

    #[test]
    fn blur_bumps_versions_only_where_touched() {
        let mut p = Pyramid::generate(2048, 2048);
        assert_eq!(p.version((0, 3, 3)), 0);
        p.blur_rect(0, 0, 600, 600, 4);
        assert!(p.version((0, 0, 0)) > 0);
        assert!(p.version((0, 1, 1)) > 0);
        assert_eq!(p.version((0, 3, 3)), 0);
        assert!(p.version((1, 0, 0)) > 0);
    }

    #[test]
    fn blur_smooths_a_hard_edge() {
        let mut p = Pyramid::generate(1024, 1024);
        let (_, _, before) = p.copy_tile(0, 0, 0);
        p.blur_rect(0, 0, 512, 512, 6);
        let (_, _, after) = p.copy_tile(0, 0, 0);
        assert_ne!(before, after);
    }

    #[test]
    fn visible_tiles_cover_the_rect() {
        let p = Pyramid::generate(2048, 1536);
        let t = p.visible_tiles(0, 0.0, 0.0, 2048.0, 1536.0);
        assert_eq!(t.len(), 4 * 3);
        assert_eq!(p.visible_tiles(0, 600.0, 600.0, 700.0, 700.0), vec![(1, 1)]);
        assert!(p.visible_tiles(0, -50.0, -50.0, -1.0, -1.0).is_empty());
    }
}
