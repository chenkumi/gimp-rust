//! 圖層合成與顯示分塊快取。
//!
//! - 顯示分塊 512px,輸出 **BGRA8、預乘 alpha、sRGB 編碼**。文件的 `BlendSpace::Linear` 在線性光下合成(見
//!   `linear.rs`),`Perceptual` 直接在編碼值上混合。
//! - mip 層級 ≥1 由下一層的 4 個分塊 2×2 平均(線性光,見 `linear::downsample_row`)而來,**不會重新讀圖層**。
//! - 快取以髒區域失效;分塊版本在每次重算時遞增。第 0 層的缺漏分塊會以多執行緒平行合成。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;

use gimp_engine::render::{DisplayTileKey, RenderBatch, RenderRequest, RenderedTile, TilePixels, TileVersion};
use gimp_engine::{BlendMode, DisplayFormat, EngineError, LayerId, Rect, Result, Revision, TileCoord};

use crate::linear::Light;
use crate::apply::intersect;
use crate::linear;
use crate::state::{Layer, State, STORE_TILE};

pub const DISPLAY_TILE: u32 = 512;

static NEXT_VERSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 版本號全域遞增:不同快取各自算出的分塊不可能撞號。
pub(crate) fn next_version() -> u64 {
    NEXT_VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

static THREADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 預設的運算執行緒數:留兩個核心給介面與繪製(GIMP 的 `num-processors` 預設是全部核心)。
pub fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).saturating_sub(2).max(1)
}

/// 引擎運算用的執行緒數。
pub fn threads() -> usize {
    match THREADS.load(std::sync::atomic::Ordering::Relaxed) {
        0 => default_threads(),
        n => n,
    }
}

/// 啟動時設定一次,要在任何運算之前:rayon 的池建好後大小不能改,所以改設定要重新啟動才生效。
pub fn set_threads(n: usize) {
    THREADS.store(n, std::sync::atomic::Ordering::Relaxed);
    // 合成池以外的 `par_iter` 走 rayon 的全域池;已經建好(測試裡)就沿用。
    let _ = rayon::ThreadPoolBuilder::new().num_threads(threads()).build_global();
}

/// 合成專用的常駐執行緒池。不用 rayon 的全域池,避免和呼叫端(UI 框架)互搶;
/// 執行緒常駐,所以每個執行緒的暫存緩衝(`SCRATCH`)能跨次渲染重用,省掉新配置記憶體的分頁錯誤。
pub(crate) fn pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .thread_name(|i| format!("gimp-composite-{i}"))
            .num_threads(threads())
            .build()
            .expect("composite thread pool")
    })
}

thread_local! {
    /// 累加器用的暫存緩衝(每個執行緒一份)。
    static SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// 各階段累計耗時(奈秒),基準分析用。`cpu_*` 是各執行緒耗時加總,`wall_*` 是呼叫端實際等待的時間。
pub mod profile {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    macro_rules! counters { ($($name:ident),*) => {
        $(pub static $name: AtomicU64 = AtomicU64::new(0);)*
        #[derive(Clone, Copy, Debug, Default)]
        #[allow(non_snake_case)]
        pub struct Profile { $(pub $name: u64,)* }
        pub fn snapshot() -> Profile { Profile { $($name: $name.load(Relaxed),)* } }
    } }
    counters!(WALL_L0, WALL_L0_STORE, WALL_MIP, CPU_INIT, CPU_BLEND, CPU_SNAPSHOT, CPU_SWAP, CPU_MIP_GATHER, CPU_MIP_AVG, CPU_MIP_INSERT);

    pub fn add(c: &AtomicU64, t: Instant) {
        c.fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
    }
}

#[derive(Clone)]
pub struct CachedTile {
    pub version: u64,
    pub width: u32,
    pub height: u32,
    /// BGRA8 預乘。
    pub data: Arc<[u8]>,
    /// 最近一次使用的序號(LRU 逐出用)。
    pub used: u64,
}

/// 一個第 0 層分塊的「前綴快取」:疊完由下往上前 `k` 層之後的累加狀態(格式見 `Composed::snapshot`)。
///
/// 為什麼是前綴而不是「上方快取」:上方圖層的混合結果取決於背景,獨立合成會算錯;
/// 前綴只是同一個迴圈做到一半的狀態,對任何混合模式都精確。有效性靠圖層世代號判斷,不靠髒區域,
/// 所以 Undo/Redo 回到舊狀態也能命中,也不會把別的圖層的修改誤判成有效。
#[derive(Clone)]
struct Prefix {
    size: (u32, u32),
    /// 上次合成時,由下往上每個圖層的 (id, 世代號)。
    sig: Vec<(LayerId, u64)>,
    k: usize,
    data: Arc<[u8]>,
    /// 最近一次使用的序號(LRU 逐出用)。
    used: u64,
}

/// 顯示分塊快取的預設上限(約 512 MiB = 2048 個 512×512 BGRA 分塊)。
pub const DEFAULT_TILE_BUDGET: usize = 512 << 20;

/// 前綴快取的預設上限。線性合成的累加器每像素 8 位元組:8000×6000 的 fit 檢視約需 384 MiB。
pub const DEFAULT_PREFIX_BUDGET: usize = 512 << 20;

#[derive(Clone)]
pub struct CompositeCache {
    map: HashMap<DisplayTileKey, CachedTile>,
    cold: crate::cold::ColdTiles,
    prefixes: HashMap<(u32, u32), Prefix>,
    /// 前綴快取的位元組上限;超過時逐出最久沒用的分塊前綴(那些分塊下次編輯會從第 0 層重疊一次)。
    pub prefix_budget: usize,
    prefix_bytes: usize,
    use_clock: u64,
    /// 顯示分塊快取的位元組上限;每次 `render` 結束時逐出最久沒用、且不屬於本次請求的分塊。
    pub tile_budget: usize,
    tile_bytes: usize,
    /// 統計:累計重算的分塊數(基準與測試用)。
    pub recomputed: u64,
    /// 統計:累計實際混合的圖層次數(分塊 × 圖層)。
    pub layer_blends: u64,
    /// 關閉時每個分塊都從第 0 層重算(基準對照與測試用)。
    pub no_prefix: bool,
}

impl Default for CompositeCache {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            cold: Default::default(),
            prefixes: HashMap::new(),
            prefix_budget: DEFAULT_PREFIX_BUDGET,
            prefix_bytes: 0,
            use_clock: 0,
            tile_budget: DEFAULT_TILE_BUDGET,
            tile_bytes: 0,
            recomputed: 0,
            layer_blends: 0,
            no_prefix: false,
        }
    }
}

pub fn level_dim(n: u32, level: u8) -> u32 {
    (n + (1u32 << level) - 1) >> level
}

impl CompositeCache {
    /// 套用一個髒區域(文件座標):與它相交的分塊失效。
    pub fn apply_dirty(&mut self, region: Rect) {
        self.invalidate(region);
    }

    pub fn park(&mut self) {
        if !self.map.is_empty() {
            self.cold = crate::cold::ColdTiles::park(std::mem::take(&mut self.map));
        }
        self.tile_bytes = 0;
        self.prefixes.clear();
        self.prefix_bytes = 0;
    }

    pub fn clear(&mut self) {
        self.cold = Default::default();
        self.map.clear();
        self.tile_bytes = 0;
        self.prefixes.clear();
        self.prefix_bytes = 0;
    }

    pub fn tile_bytes(&self) -> usize {
        self.tile_bytes
    }

    /// 改變顯示分塊的上限並立刻逐出到符合。
    pub fn set_tile_budget(&mut self, bytes: usize) {
        self.tile_budget = bytes;
        self.evict_tiles(&HashSet::new());
    }

    /// 逐出最久沒用的顯示分塊,直到符合上限;`keep` 內的分塊(本次請求要回傳的)不逐出,
    /// 所以單次請求比上限大時,快取會暫時超過上限,但回傳的內容一定完整。
    /// 被逐出的分塊下次被要求時會重算並得到新版本號,前端因此會重新取得像素,不會拿到過期資料。
    fn evict_tiles(&mut self, keep: &HashSet<DisplayTileKey>) {
        if self.tile_bytes <= self.tile_budget {
            return;
        }
        let mut order: Vec<(DisplayTileKey, u64)> =
            self.map.iter().filter(|(k, _)| !keep.contains(k)).map(|(k, t)| (*k, t.used)).collect();
        order.sort_by_key(|(_, used)| *used);
        for (key, _) in order {
            if self.tile_bytes <= self.tile_budget {
                break;
            }
            if let Some(t) = self.map.remove(&key) {
                self.tile_bytes -= t.data.len();
            }
        }
    }

    pub fn prefix_bytes(&self) -> usize {
        self.prefix_bytes
    }

    /// 改變上限並立刻逐出到符合。
    pub fn set_prefix_budget(&mut self, bytes: usize) {
        self.prefix_budget = bytes;
        self.evict_prefixes();
    }

    fn evict_prefixes(&mut self) {
        if self.prefix_bytes <= self.prefix_budget {
            return;
        }
        let mut order: Vec<((u32, u32), u64)> = self.prefixes.iter().map(|(k, p)| (*k, p.used)).collect();
        order.sort_by_key(|(_, used)| *used);
        for (key, _) in order {
            if self.prefix_bytes <= self.prefix_budget {
                break;
            }
            if let Some(p) = self.prefixes.remove(&key) {
                self.prefix_bytes -= p.data.len();
            }
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// 讓與 `dirty`(文件座標)相交的分塊失效。
    pub fn invalidate(&mut self, dirty: Rect) {
        self.cold = Default::default();
        self.map.retain(|k, _| {
            let span = (DISPLAY_TILE as i64) << k.level;
            let (x0, y0) = (k.tx as i64 * span, k.ty as i64 * span);
            let (x1, y1) = (x0 + span, y0 + span);
            let (dx1, dy1) = (dirty.x as i64 + dirty.w as i64, dirty.y as i64 + dirty.h as i64);
            let intersects = (dirty.x as i64) < x1 && (dirty.y as i64) < y1 && dx1 > x0 && dy1 > y0;
            !intersects
        });
        self.tile_bytes = self.map.values().map(|t| t.data.len()).sum();
    }

    pub fn render(&mut self, st: &State, revision: Revision, req: &RenderRequest, known: &[TileVersion]) -> Result<RenderBatch> {
        if req.format != DisplayFormat::Bgra8 {
            return Err(EngineError::UnsupportedFormat("the in-memory engine only renders Bgra8".into()));
        }
        // 群組先投影成普通圖層,之後的逐分塊合成與前綴快取都只看得到普通圖層。
        let projected = st.projected();
        let st = &*projected;
        let level = req.level;
        let (lw, lh) = (level_dim(st.size.w, level), level_dim(st.size.h, level));
        // 請求範圍(文件座標)→ 該層像素範圍 → 分塊格範圍。
        let r = intersect(req.region, Rect::new(0, 0, st.size.w, st.size.h));
        if r.is_empty() {
            return Ok(RenderBatch { revision, format: DisplayFormat::Bgra8, tiles: vec![], unchanged: vec![], pending: false });
        }
        let lx0 = (r.x as u32) >> level;
        let ly0 = (r.y as u32) >> level;
        let lx1 = level_dim((r.x as u32) + r.w, level).min(lw);
        let ly1 = level_dim((r.y as u32) + r.h, level).min(lh);
        let (tx0, ty0) = (lx0 / DISPLAY_TILE, ly0 / DISPLAY_TILE);
        let (tx1, ty1) = ((lx1 - 1) / DISPLAY_TILE, (ly1 - 1) / DISPLAY_TILE);

        let wanted: Vec<DisplayTileKey> = (ty0..=ty1)
            .flat_map(|ty| (tx0..=tx1).map(move |tx| DisplayTileKey { level, tx, ty }))
            .collect();

        for &key in &wanted {
            if !self.map.contains_key(&key) && let Some(tile) = self.cold.load(key) {
                self.tile_bytes += tile.data.len();
                self.map.insert(key, tile);
            }
        }
        self.ensure_level0(st, &wanted);
        self.ensure_mips(st, &wanted);
        let known: HashMap<DisplayTileKey, u64> = known.iter().map(|k| (k.key, k.version)).collect();

        let mut tiles = Vec::new();
        let mut unchanged = Vec::new();
        let keep: HashSet<DisplayTileKey> = wanted.iter().copied().collect();
        let t_mip = std::time::Instant::now();
        for key in wanted {
            let t = self.get_or_compute(st, key);
            if known.get(&key) == Some(&t.version) {
                unchanged.push(key);
            } else {
                tiles.push(RenderedTile {
                    key,
                    tile_size: DISPLAY_TILE,
                    width: t.width,
                    height: t.height,
                    version: t.version,
                    pixels: TilePixels::Cpu(t.data.clone()),
                });
            }
        }
        profile::add(&profile::WALL_MIP, t_mip);
        self.evict_tiles(&keep);
        Ok(RenderBatch { revision, format: DisplayFormat::Bgra8, tiles, unchanged, pending: false })
    }

    /// 找出所有需要的第 0 層分塊,缺的以多執行緒平行合成。
    fn ensure_level0(&mut self, st: &State, wanted: &[DisplayTileKey]) {
        let mut need: HashSet<DisplayTileKey> = HashSet::new();
        for k in wanted {
            let span = 1u32 << k.level;
            let (w0, h0) = (level_dim(st.size.w, 0), level_dim(st.size.h, 0));
            for ty in (k.ty * span)..((k.ty + 1) * span) {
                for tx in (k.tx * span)..((k.tx + 1) * span) {
                    if tx * DISPLAY_TILE < w0 && ty * DISPLAY_TILE < h0 {
                        let key0 = DisplayTileKey { level: 0, tx, ty };
                        if !self.map.contains_key(&key0) && (k.level == 0 || !self.map.contains_key(k)) {
                            need.insert(key0);
                        }
                    }
                }
            }
        }
        let need: Vec<DisplayTileKey> = need.into_iter().collect();
        if need.is_empty() {
            return;
        }
        let t_l0 = std::time::Instant::now();
        let prefixes = &self.prefixes;
        let use_prefix = !self.no_prefix;
        let results: Vec<(DisplayTileKey, Composed, Option<Prefix>)> = pool().install(|| {
            need.par_iter()
                .map(|k| {
                    let prev = prefixes.get(&(k.tx, k.ty));
                    let (c, p) = compose_with_prefix(st, k.tx, k.ty, if use_prefix { prev } else { None });
                    (*k, c, p)
                })
                .collect()
        });        profile::add(&profile::WALL_L0, t_l0);
        let t_store = std::time::Instant::now();
        for (key, c, prefix) in results {
            self.store_l0(key, c, prefix);
        }
        profile::add(&profile::WALL_L0_STORE, t_store);
    }

    fn store_l0(&mut self, key: DisplayTileKey, c: Composed, prefix: Option<Prefix>) -> CachedTile {
        self.layer_blends += c.blends as u64;
        if let Some(old) = self.prefixes.remove(&(key.tx, key.ty)) {
            self.prefix_bytes -= old.data.len();
        }
        if let Some(mut p) = prefix.filter(|p| !self.no_prefix && p.data.len() <= self.prefix_budget) {
            self.use_clock += 1;
            p.used = self.use_clock;
            self.prefix_bytes += p.data.len();
            self.prefixes.insert((key.tx, key.ty), p);
            self.evict_prefixes();
        }
        self.insert(key, c.w, c.h, c.bgra)
    }

    fn insert(&mut self, key: DisplayTileKey, width: u32, height: u32, data: Arc<[u8]>) -> CachedTile {
        // 預覽快取是已提交快取的複本,兩邊各自重算的分塊不可能撞號。
        let version = next_version();
        self.recomputed += 1;
        self.use_clock += 1;
        let t = CachedTile { version, width, height, data, used: self.use_clock };
        self.tile_bytes += t.data.len();
        if let Some(old) = self.map.insert(key, t.clone()) {
            self.tile_bytes -= old.data.len();
        }
        t
    }

    fn get_or_compute(&mut self, st: &State, key: DisplayTileKey) -> CachedTile {
        self.use_clock += 1;
        let now = self.use_clock;
        if let Some(t) = self.map.get_mut(&key) {
            t.used = now;
            return t.clone();
        }
        if key.level == 0 {
            let prev = if self.no_prefix { None } else { self.prefixes.get(&(key.tx, key.ty)) };
            let (c, p) = compose_with_prefix(st, key.tx, key.ty, prev);
            return self.store_l0(key, c, p);
        }
        // 第 n 層 = 第 n-1 層 4 個分塊的 2×2 平均。
        let (w, h) = mip_tile_size(st, key);
        let children = self.mip_children(st, key);
        let t_avg = std::time::Instant::now();
        let out = downsample(&children, w, h);
        profile::add(&profile::CPU_MIP_AVG, t_avg);
        self.insert(key, w, h, out)
    }

    /// 第 n 層分塊的 4 個子分塊(第 n-1 層);超出影像範圍的為 `None`。呼叫前子分塊必須已在快取內,否則遞迴合成。
    fn mip_children(&mut self, st: &State, key: DisplayTileKey) -> [Option<CachedTile>; 4] {
        let lvl = key.level;
        let (plw, plh) = (level_dim(st.size.w, lvl - 1), level_dim(st.size.h, lvl - 1));
        let mut out: [Option<CachedTile>; 4] = [None, None, None, None];
        for cy in 0..2 {
            for cx in 0..2 {
                let (ctx, cty) = (key.tx * 2 + cx, key.ty * 2 + cy);
                if ctx * DISPLAY_TILE >= plw || cty * DISPLAY_TILE >= plh {
                    continue;
                }
                out[(cy * 2 + cx) as usize] = Some(self.get_or_compute(st, DisplayTileKey { level: lvl - 1, tx: ctx, ty: cty }));
            }
        }
        out
    }

    /// 列出 `key` 之下所有還沒快取的分塊,子分塊在前(後序)。第 0 層不列(由 `ensure_level0` 負責)。
    fn plan_mips(&self, st: &State, key: DisplayTileKey, seen: &mut HashSet<DisplayTileKey>, out: &mut Vec<DisplayTileKey>) {
        if key.level == 0 || self.map.contains_key(&key) || !seen.insert(key) {
            return;
        }
        let lvl = key.level;
        let (plw, plh) = (level_dim(st.size.w, lvl - 1), level_dim(st.size.h, lvl - 1));
        for cy in 0..2 {
            for cx in 0..2 {
                let (ctx, cty) = (key.tx * 2 + cx, key.ty * 2 + cy);
                if ctx * DISPLAY_TILE < plw && cty * DISPLAY_TILE < plh {
                    self.plan_mips(st, DisplayTileKey { level: lvl - 1, tx: ctx, ty: cty }, seen, out);
                }
            }
        }
        out.push(key);
    }

    /// 以多執行緒算出所有缺的 mip 分塊:同一層級的分塊互相獨立,層級之間由低到高。
    fn ensure_mips(&mut self, st: &State, wanted: &[DisplayTileKey]) {
        let (mut seen, mut order) = (HashSet::new(), Vec::new());
        for k in wanted {
            self.plan_mips(st, *k, &mut seen, &mut order);
        }
        let mut by_level: std::collections::BTreeMap<u8, Vec<DisplayTileKey>> = Default::default();
        for k in order {
            by_level.entry(k.level).or_default().push(k);
        }
        for (_, keys) in by_level {
            let jobs: Vec<(DisplayTileKey, (u32, u32), [Option<CachedTile>; 4])> =
                keys.into_iter().map(|k| (k, mip_tile_size(st, k), self.mip_children(st, k))).collect();
            let t = std::time::Instant::now();
            let done: Vec<(DisplayTileKey, u32, u32, Arc<[u8]>)> = pool().install(|| {
                jobs.par_iter().map(|(k, (w, h), ch)| (*k, *w, *h, downsample(ch, *w, *h))).collect()
            });            profile::add(&profile::CPU_MIP_AVG, t);
            for (k, w, h, data) in done {
                self.insert(k, w, h, data);
            }
        }
    }
}

fn mip_tile_size(st: &State, key: DisplayTileKey) -> (u32, u32) {
    let (lw, lh) = (level_dim(st.size.w, key.level), level_dim(st.size.h, key.level));
    let (x0, y0) = (key.tx * DISPLAY_TILE, key.ty * DISPLAY_TILE);
    (DISPLAY_TILE.min(lw - x0), DISPLAY_TILE.min(lh - y0))
}

/// 4 個子分塊(左上、右上、左下、右下)做 2×2 平均,輸出 `w`×`h`。
/// 子分塊在奇數邊緣缺的那一列/行視為 0(與先前的畫布補零實作相同)。
fn downsample(children: &[Option<CachedTile>; 4], w: u32, h: u32) -> Arc<[u8]> {
    let mut out = zeroed_arc((w * h * 4) as usize);
    let o = Arc::get_mut(&mut out).expect("unique");
    let half = DISPLAY_TILE / 2;
    for oy in 0..h {
        let (cy, ry) = ((oy * 2) / DISPLAY_TILE, (oy * 2) % DISPLAY_TILE);
        for cx in 0..2u32 {
            let Some(child) = &children[(cy * 2 + cx) as usize] else { continue };
            let (ox0, ox1) = (cx * half, w.min(cx * half + half));
            if ox0 >= ox1 || ry >= child.height {
                continue;
            }
            let row = |r: u32| &child.data[(r * child.width * 4) as usize..((r + 1) * child.width * 4) as usize];
            let r0 = row(ry);
            // 缺的列、行視為全透明。
            let blank = [0u8; DISPLAY_TILE as usize * 4];
            let r1 = if ry + 1 < child.height { row(ry + 1) } else { &blank[..r0.len()] };
            let dst = &mut o[((oy * w + ox0) * 4) as usize..((oy * w + ox1) * 4) as usize];
            let full = ((ox1 - ox0) as usize).min(child.width as usize / 2);
            linear::downsample_row(&mut dst[..full * 4], &r0[..full * 8], &r1[..full * 8]);
            // 奇數寬度的最後一個輸出像素:右半邊視為全透明。
            if (full as u32) < ox1 - ox0 {
                let pad = |r: &[u8]| {
                    let mut p = [0u8; 8];
                    p[..4].copy_from_slice(&r[full * 8..full * 8 + 4]);
                    p
                };
                linear::downsample_row(&mut dst[full * 4..full * 4 + 4], &pad(r0), &pad(r1));
            }
        }
    }
    out
}
fn signature(st: &State) -> Vec<(LayerId, u64)> {
    st.layers.iter().rev().map(|l| (l.id, l.generation)).collect()
}

/// 合成一個第 0 層分塊,盡量從前綴快取接續,並回傳更新後的前綴。
///
/// 設 `j` = 目前狀態與上次合成的第一個差異位置(由下往上):
/// - `j >= k`:快取的前 `k` 層沒變,從 `k` 接著疊;若 `j > k`,順便把快照移到剛被改過的第 `j` 層之前,
///   下次再改同一層就只需要重疊它和它上面的層。
/// - `j < k`:被改的層在快照之下,快照作廢,從頭疊並把新快照放在 `j`。
/// - 沒有快取:快照放在作用中圖層之前(最常被編輯的那一層)。
fn compose_with_prefix(st: &State, tx: u32, ty: u32, prev: Option<&Prefix>) -> (Composed, Option<Prefix>) {
    let (mut c, prefix) = compose_with_prefix_layers(st, tx, ty, prev);
    // 通道疊在圖層之上,不進前綴快取(快取只含圖層)。
    crate::channel::overlay_tile(st, tx, ty, &mut c);
    (c, prefix)
}

fn compose_with_prefix_layers(st: &State, tx: u32, ty: u32, prev: Option<&Prefix>) -> (Composed, Option<Prefix>) {
    let sig = signature(st);
    let n = sig.len();
    let size = (st.size.w, st.size.h);
    let prev = prev.filter(|p| p.size == size);

    let Some(p) = prev else {
        let active = st.active.and_then(|id| sig.iter().position(|(l, _)| *l == id));
        let k = active.unwrap_or(n.saturating_sub(1));
        return full_with_snapshot(st, tx, ty, sig, k);
    };
    let j = sig.iter().zip(&p.sig).take_while(|(a, b)| a == b).count();
    if j < p.k {
        return full_with_snapshot(st, tx, ty, sig, j);
    }
    // 快取的前綴仍有效:從 k 接著疊。
    let snap = (j > p.k).then_some(j);
    let c = compose_tile(st, tx, ty, false, Some((p.k, &p.data)), snap);
    let prefix = match &c.snapshot {
        Some(data) => Prefix { size, sig, k: j, data: Arc::from(data.as_slice()), used: 0 },
        None => Prefix { size, sig, k: p.k, data: p.data.clone(), used: 0 },
    };
    (Composed { snapshot: None, ..c }, Some(prefix))
}

fn full_with_snapshot(st: &State, tx: u32, ty: u32, sig: Vec<(LayerId, u64)>, k: usize) -> (Composed, Option<Prefix>) {
    // k = 0 的快照等於空白畫布,沒有意義。
    let want = (k > 0).then_some(k);
    let c = compose_tile(st, tx, ty, false, None, want);
    let size = (st.size.w, st.size.h);
    let prefix = c.snapshot.as_ref().map(|d| Prefix { size, sig, k, data: Arc::from(d.as_slice()), used: 0 });
    (Composed { snapshot: None, ..c }, prefix)
}
/// 合成第 0 層的一個顯示分塊:由下往上混合所有可見圖層,輸出 BGRA8 預乘。
pub fn composite_l0(st: &State, tx: u32, ty: u32) -> (u32, u32, Vec<u8>) {
    composite_l0_with(st, tx, ty, false)
}

/// `force_general = true` 時所有混合模式都走 f32 一般公式(測試用的對照基準)。
pub(crate) fn composite_l0_with(st: &State, tx: u32, ty: u32, force_general: bool) -> (u32, u32, Vec<u8>) {
    let c = compose_tile(st, tx, ty, force_general, None, None);
    (c.w, c.h, c.bgra.to_vec())
}

pub(crate) struct Composed {
    pub w: u32,
    pub h: u32,
    /// BGRA8 預乘。直接配置成 `Arc<[u8]>`,快取存放時不必再複製一次。
    pub bgra: Arc<[u8]>,
    /// 疊到 `snapshot_at` 層之前的累加狀態(預乘;`Perceptual` 是 RGBA8,`Linear` 是線性 RGBA16),要求時才有。
    pub snapshot: Option<Vec<u8>>,
    /// 實際混合了幾個圖層(統計用)。
    pub blends: u32,
}

/// 合成一個第 0 層顯示分塊。
///
/// - `start = Some((p, acc))`:`acc` 是疊完由下往上前 `p` 層的累加狀態,從第 `p` 層接著疊。
/// - `snapshot_at = Some(k)`:在疊第 `k` 層之前(k = 層數時為最後)複製一份累加狀態,供日後當前綴。
///
/// 圖層索引一律由下往上(`State.layers` 是由上往下存)。
pub(crate) fn compose_tile(
    st: &State,
    tx: u32,
    ty: u32,
    force_general: bool,
    start: Option<(usize, &[u8])>,
    snapshot_at: Option<usize>,
) -> Composed {
    if st.format.is_float() {
        return crate::fcomp::compose_tile(st, tx, ty, start, snapshot_at);
    }
    let (x0, y0) = ((tx * DISPLAY_TILE) as i32, (ty * DISPLAY_TILE) as i32);
    let (w, h) = (DISPLAY_TILE.min(st.size.w - x0 as u32), DISPLAY_TILE.min(st.size.h - y0 as u32));
    let region = Rect::new(x0, y0, w, h);
    // 預乘累加器。
    let light = st.light();
    let bpp = if light.on() { linear::BPP } else { 4 };
    let t_init = std::time::Instant::now();
    // 累加器取用本執行緒的暫存緩衝(用完放回),避免每個分塊都新配置 1 MiB 而吃分頁錯誤。
    let n = (w * h) as usize * bpp;
    let mut acc = SCRATCH.with(|s| std::mem::take(&mut *s.borrow_mut()));
    acc.clear();
    let first = match start {
        Some((p, data)) => {
            acc.extend_from_slice(data);
            p
        }
        None => {
            acc.resize(n, 0);
            0
        }
    };
    profile::add(&profile::CPU_INIT, t_init);
    let t_blend = std::time::Instant::now();
    let mut snap_ns = 0u64;
    let mut snapshot = None;
    let mut blends = 0;

    let mut knockout = Knockout::new(&st.layers);
    // 挖空要知道群組進入時的累加結果,不能從前綴快取接著疊。
    let first = if knockout.is_some() { acc.iter_mut().for_each(|v| *v = 0); 0 } else { first };

    for (i, layer) in st.layers.iter().rev().enumerate() {
        if i < first {
            continue;
        }
        if snapshot_at == Some(i) {
            let t = std::time::Instant::now();
            snapshot = Some(acc.clone());
            snap_ns += t.elapsed().as_nanos() as u64;
        }
        if let Some(k) = &mut knockout {
            k.enter(i, &acc);
        }
        let base = knockout.as_ref().and_then(|k| k.base(layer));
        blends += draw(&mut acc, base, region, layer, force_general, light);
    }
    if snapshot_at == Some(st.layers.len()) {
        snapshot = Some(acc.clone());
    }
    if let Some((base, fill)) = st.layers.last().and_then(|b| Some((b, b.flags.clip_fill?))) {
        fade_clip_base(&mut acc, region, base, &st.layers[..st.layers.len() - 1], fill, force_general, light);
    }

    profile::CPU_SNAPSHOT.fetch_add(snap_ns, std::sync::atomic::Ordering::Relaxed);
    profile::CPU_BLEND.fetch_add((t_blend.elapsed().as_nanos() as u64).saturating_sub(snap_ns), std::sync::atomic::Ordering::Relaxed);
    // RGBA -> BGRA(仍是預乘),同一趟直接寫進最終的 `Arc<[u8]>`(交換與複製合併成一次走訪)。
    let t_swap = std::time::Instant::now();
    let mut bgra = zeroed_arc(acc.len() / bpp * 4);
    let out = Arc::get_mut(&mut bgra).expect("unique");
    if light.on() {
        linear::to_bgra(out, &acc);
    } else {
        for (d, s) in out.chunks_exact_mut(4).zip(acc.chunks_exact(4)) {
            d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
        }
    }
    profile::add(&profile::CPU_SWAP, t_swap);
    SCRATCH.with(|s| *s.borrow_mut() = acc);
    Composed { w, h, bgra, snapshot, blends }
}
/// 剪裁底層的填色不透明度:`acc` 是底層以全部覆蓋率合成的結果,扣掉「底層沒被上面蓋住、又被填色淡掉」的部分:
/// `acc − (1 − fill) · base · Π(1 − a_i)`(預乘;`a_i` 是各剪裁圖層的覆蓋率)。
fn fade_clip_base(acc: &mut [u8], region: Rect, base: &Layer, above: &[Layer], fill: u8, force_general: bool, light: Light) {
    let wide = light.on();
    let (step, max) = if wide { (2, 65535.0) } else { (1, 255.0) };
    let value = |b: &[u8], i: usize| if wide { f32::from(u16::from_le_bytes([b[i * 2], b[i * 2 + 1]])) } else { f32::from(b[i]) };
    let alone = |layer: &Layer| {
        let mut plain = layer.clone();
        (plain.blend, plain.flags.clip_to_backdrop, plain.flags.clip_to_layer) = (BlendMode::Normal, false, false);
        let mut out = vec![0u8; acc.len()];
        blend_layer(&mut out, region, &plain, force_general, light);
        out
    };
    let under = alone(base);
    let mut uncovered = vec![1.0f32; acc.len() / step / 4];
    for layer in above {
        let shown = alone(layer);
        for (p, k) in uncovered.iter_mut().enumerate() {
            *k *= 1.0 - value(&shown, p * 4 + 3) / max;
        }
    }
    let lost = 1.0 - f32::from(fill) / 255.0;
    for (p, &k) in uncovered.iter().enumerate() {
        for i in p * 4..p * 4 + 4 {
            let v = (value(acc, i) - lost * k * value(&under, i)).max(0.0);
            let v = (v + 0.5) as u16;
            if wide {
                acc[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
            } else {
                acc[i] = v as u8;
            }
        }
    }
}

/// 把一個圖層疊到累加器上;回傳實際混合了幾個圖層(統計用)。穿透群組(`Layer::pass`)先存下下方的累加結果,
/// 疊完內容後依「不透明度 × 遮罩」在兩者之間內插。
fn blend_layer(acc: &mut Vec<u8>, region: Rect, layer: &Layer, force_general: bool, light: Light) -> u32 {
    if !layer.visible {
        return 0;
    }
    if let Some(ranges) = &layer.flags.blend_if {
        return blend_if(acc, region, layer, force_general, light, ranges);
    }
    if layer.flags.clip_to_layer && layer.pass.is_none() {
        return blend_clipped(acc, region, layer, force_general, light);
    }
    if layer.opacity <= 0.0 {
        return 0;
    }
    // 套調整的穿透群組影響整個畫面,不只自己的範圍。
    let part = if reaches_backdrop(layer) { region } else { intersect(region, layer.doc_rect()) };
    if part.is_empty() {
        return 0;
    }
    if let Some(children) = &layer.pass {
        let backdrop = acc.clone();
        let mut n = 1;
        for child in children.iter().rev() {
            n += draw(acc, Some(&backdrop), region, child, force_general, light);
        }
        for effect in layer.effects.iter().filter(|e| e.enabled) {
            adjust(acc, region, effect, light);
        }
        lerp_pass_through(acc, &backdrop, region, part, layer, light);
        return n;
    }
    // 只走這個圖層確實有配置的分塊(稀疏圖層幾乎免費)。
    let local = Rect::new(part.x - layer.offset.x, part.y - layer.offset.y, part.w, part.h);
    for coord in Layer::coords_in(local) {
        let masked;
        let tile: &[u8] = match &layer.mask {
            Some(m) if m.show || m.apply => {
                let Some(t) = crate::layermask::composite_tile(layer, m, coord, layer.tiles.get(&coord).map(|t| &t[..])) else { continue };
                masked = t;
                &masked
            }
            _ => match layer.tiles.get(&coord) {
                Some(t) => t,
                None => continue,
            },
        };
        blend_tile(acc, region, layer, coord, tile, local, force_general, light);
    }
    1
}

/// clip-to-layer 與 intersection(`gimpoperationlayermode-composite.c`):先照這個模式的預設疊,再扣掉下方影像在圖層
/// 範圍之外的部分。預乘值:Normal 預設是 union = `S(1−ab) + Bk(1−as) + B·as·ab`,其他模式是 clip-to-backdrop =
/// `Bk(1−as) + B·as·ab`。clip-to-layer = `S(1−ab) + B·as·ab`、alpha = `as`;intersection = `B·as·ab`、
/// alpha = `as·ab`。`S` 是圖層單獨疊在空白上的結果。
fn blend_clipped(acc: &mut Vec<u8>, region: Rect, layer: &Layer, force_general: bool, light: Light) -> u32 {
    let mut union = layer.clone();
    union.flags.clip_to_layer = false;
    union.flags.clip_to_backdrop = false;
    let backdrop = acc.clone();
    let n = blend_layer(acc, region, &union, force_general, light);
    let mut alone = vec![0u8; acc.len()];
    union.blend = BlendMode::Normal;
    blend_layer(&mut alone, region, &union, force_general, light);
    let both = layer.flags.clip_to_backdrop;
    let is_union = matches!(layer.blend, BlendMode::Normal);
    // 8 位元累加器或 16 位元(線性光)累加器。
    let wide = light.on();
    let (step, max) = if wide { (2, 65535.0) } else { (1, 255.0) };
    let get = |b: &[u8], i: usize| if wide { f32::from(u16::from_le_bytes([b[i * 2], b[i * 2 + 1]])) } else { f32::from(b[i]) };
    for i in (0..acc.len() / step).step_by(4) {
        let (ab, a) = (get(&backdrop, i + 3) / max, get(&alone, i + 3) / max);
        let alpha = if both { a * ab } else { a };
        for c in 0..4 {
            let v = if c == 3 {
                alpha * max
            } else {
                let mut v = get(acc, i + c) - get(&backdrop, i + c) * (1.0 - a);
                // 結果裡要不要有「圖層蓋到空白處」的部分,和疊出來的結果本來有沒有。
                if is_union != !both {
                    let own = get(&alone, i + c) * (1.0 - ab);
                    v += if is_union { -own } else { own };
                }
                v.clamp(0.0, alpha * max)
            };
            let v = (v + 0.5) as u16;
            if wide {
                acc[(i + c) * 2..(i + c) * 2 + 2].copy_from_slice(&v.to_le_bytes());
            } else {
                acc[i + c] = v as u8;
            }
        }
    }
    n
}

fn reaches_backdrop(layer: &Layer) -> bool {
    layer.pass.as_ref().is_some_and(|children| !layer.effects.is_empty() || children.iter().any(reaches_backdrop))
}

/// 調整濾鏡直接套在累加結果上;遮罩是畫布座標。
fn adjust(acc: &mut [u8], region: Rect, effect: &gimp_engine::EffectInfo, light: Light) {
    use crate::colorprocs::Space;
    let Some((space, f)) = crate::colorprocs::point_function(&effect.procedure, &effect.args.iter().cloned().collect()) else { return };
    let wide = light.on();
    let (step, max) = if wide { (2, 65535.0) } else { (1, 255.0) };
    let stored = if wide { Space::Linear } else { Space::NonLinear };
    let opacity = effect.opacity.clamp(0.0, 1.0);
    for p in 0..acc.len() / step / 4 {
        let weight = match &effect.mask {
            None => opacity,
            Some(m) => {
                let (x, y) = (region.x + (p % region.w as usize) as i32, region.y + (p / region.w as usize) as i32);
                let inside = x >= 0 && y >= 0 && (x as u32) < m.size.w && (y as u32) < m.size.h;
                if inside { opacity * f32::from(m.data[y as usize * m.size.w as usize + x as usize]) / 255.0 } else { 0.0 }
            }
        };
        let at = |c: usize| (p * 4 + c) * step;
        let read = |acc: &[u8], c: usize| if wide { f32::from(u16::from_le_bytes([acc[at(c)], acc[at(c) + 1]])) / max } else { f32::from(acc[at(c)]) / max };
        let old: [f32; 4] = std::array::from_fn(|c| read(acc, c));
        if weight <= 0.0 || old[3] <= 0.0 {
            continue;
        }
        let rgb = crate::colorprocs::convert([old[0] / old[3], old[1] / old[3], old[2] / old[3]], stored, space);
        let o = f([rgb[0], rgb[1], rgb[2], old[3]]);
        let back = crate::colorprocs::convert([o[0], o[1], o[2]], space, stored);
        let new = [back[0] * o[3], back[1] * o[3], back[2] * o[3], o[3]];
        for c in 0..4 {
            let v = ((old[c] + (new[c].clamp(0.0, 1.0) - old[c]) * weight) * max + 0.5) as u16;
            if wide {
                acc[at(c)..at(c) + 2].copy_from_slice(&v.to_le_bytes());
            } else {
                acc[at(c)] = v as u8;
            }
        }
    }
}

/// 有沒有挖空的圖層(含穿透群組裡的)。
pub(crate) fn knocks_out(layers: &[Layer]) -> bool {
    layers.iter().any(|l| l.flags.knockout.is_some() || l.pass.as_ref().is_some_and(|c| knocks_out(c)))
}

/// 由下往上合成時的挖空基底。穿透群組的子層是攤平在清單裡的:群組裡挖空的圖層挖到該群組進入時的累加結果,
/// 根層的挖到最底下的 Background 圖層(沒有 Alpha),沒有 Background 時是透明。
pub(crate) struct Knockout<T> {
    /// (由下往上的索引, 在那裡進入的群組)。
    starts: Vec<(usize, LayerId)>,
    entries: Vec<(LayerId, Vec<T>)>,
    /// 第 0 層是 Background:疊完它的累加結果就是根層的基底。
    background: bool,
    root: Option<Vec<T>>,
}

impl<T: Clone> Knockout<T> {
    pub(crate) fn new(layers: &[Layer]) -> Option<Self> {
        if !knocks_out(layers) {
            return None;
        }
        let mut starts = Vec::new();
        for group in layers.iter().filter(|l| l.flags.knockout.is_some()).filter_map(|l| l.parent) {
            if let Some(at) = layers.iter().rev().position(|l| l.parent == Some(group)) {
                starts.push((at, group));
            }
        }
        let background = layers.last().is_some_and(|l| !l.has_alpha);
        Some(Self { starts, entries: Vec::new(), background, root: None })
    }

    /// 在疊第 `i` 層之前呼叫。
    pub(crate) fn enter(&mut self, i: usize, acc: &[T]) {
        if i == 1 && self.background {
            self.root = Some(acc.to_vec());
        }
        for &(_, group) in self.starts.iter().filter(|s| s.0 == i) {
            self.entries.push((group, acc.to_vec()));
        }
    }

    pub(crate) fn base(&self, layer: &Layer) -> Option<&[T]> {
        match layer.parent {
            Some(group) => self.entries.iter().find(|e| e.0 == group).map(|e| e.1.as_slice()),
            None => self.root.as_deref(),
        }
    }
}

/// 疊一個圖層;挖空的圖層先把形狀內的累加結果換回 `initial`(`None` = 透明)。
fn draw(acc: &mut Vec<u8>, initial: Option<&[u8]>, region: Rect, layer: &Layer, force_general: bool, light: Light) -> u32 {
    let Some(fill) = layer.flags.knockout else { return blend_layer(acc, region, layer, force_general, light) };
    if !layer.visible {
        return 0;
    }
    let mut plain = layer.clone();
    plain.flags.knockout = None;
    let mut shape = plain.clone();
    (shape.blend, shape.opacity) = (BlendMode::Normal, 1.0);
    (shape.flags.clip_to_backdrop, shape.flags.clip_to_layer) = (false, false);
    let mut alone = vec![0u8; acc.len()];
    blend_layer(&mut alone, region, &shape, force_general, light);
    let wide = light.on();
    let (step, max) = if wide { (2, 65535.0) } else { (1, 255.0) };
    let value = |b: &[u8], i: usize| if wide { f32::from(u16::from_le_bytes([b[i * 2], b[i * 2 + 1]])) } else { f32::from(b[i]) };
    for i in (0..acc.len() / step).step_by(4) {
        let k = value(&alone, i + 3) / max * layer.opacity.clamp(0.0, 1.0);
        if k <= 0.0 {
            continue;
        }
        for c in i..i + 4 {
            let below = initial.map_or(0.0, |b| value(b, c));
            let v = (value(acc, c) + (below - value(acc, c)) * k + 0.5) as u16;
            if wide {
                acc[c * 2..c * 2 + 2].copy_from_slice(&v.to_le_bytes());
            } else {
                acc[c] = v as u8;
            }
        }
    }
    plain.opacity *= f32::from(fill) / 255.0;
    blend_layer(acc, region, &plain, force_general, light)
}

/// 混合範圍:照常疊上去,再依圖層自己與下方的像素值決定每個像素保留多少。
fn blend_if(acc: &mut Vec<u8>, region: Rect, layer: &Layer, force_general: bool, light: Light, ranges: &gimp_engine::BlendIf) -> u32 {
    let mut plain = layer.clone();
    plain.flags.blend_if = None;
    let backdrop = acc.clone();
    let n = blend_layer(acc, region, &plain, force_general, light);
    if n == 0 {
        return 0;
    }
    let mut alone = vec![0u8; acc.len()];
    (plain.blend, plain.opacity) = (BlendMode::Normal, 1.0);
    (plain.flags.clip_to_backdrop, plain.flags.clip_to_layer) = (false, false);
    blend_layer(&mut alone, region, &plain, force_general, light);
    let wide = light.on();
    let bpp = if wide { linear::BPP } else { 4 };
    let value = |b: &[u8], c: usize| if wide { u16::from_le_bytes([b[c * 2], b[c * 2 + 1]]) } else { u16::from(b[c]) };
    // 預乘的累加像素 → sRGB 編碼的直接 RGB 與 alpha。
    let straight = |p: &[u8]| {
        let a = value(p, 3);
        let max = if wide { 65535u32 } else { 255 };
        let rgb = [0, 1, 2].map(|c| {
            let v = (u32::from(value(p, c)) * max + u32::from(a) / 2).checked_div(u32::from(a)).unwrap_or(0).min(max) as u16;
            f32::from(if wide { linear::srgb8(v) } else { v as u8 })
        });
        (rgb, f32::from(a) / max as f32)
    };
    for ((d, bk), own) in acc.chunks_exact_mut(bpp).zip(backdrop.chunks_exact(bpp)).zip(alone.chunks_exact(bpp)) {
        if d == bk {
            continue;
        }
        let ((src, _), (dst, da)) = (straight(own), straight(bk));
        let w = crate::blend::blend_if_weight(ranges, src, dst, da);
        for c in 0..4 {
            let (b, a) = (f32::from(value(bk, c)), f32::from(value(d, c)));
            let v = (b + (a - b) * w + 0.5) as u16;
            if wide {
                d[c * 2..c * 2 + 2].copy_from_slice(&v.to_le_bytes());
            } else {
                d[c] = v as u8;
            }
        }
    }
    n
}

/// 穿透群組的最後一步(`gimp:pass-through` = REPLACE):`acc = backdrop + (acc − backdrop) · w`,
/// `w` = 群組不透明度 × 遮罩(沒有遮罩或遮罩停用時只有不透明度)。預乘值逐通道內插,結果與 REPLACE 的 alpha/顏色公式相同。
/// 只處理群組範圍內的像素(範圍外內容沒有變)。
fn lerp_pass_through(acc: &mut [u8], backdrop: &[u8], region: Rect, part: Rect, group: &Layer, light: Light) {
    let bpp = if light.on() { linear::BPP } else { 4 };
    let opacity = group.opacity.clamp(0.0, 1.0);
    let mask = group.mask.as_ref().filter(|m| m.apply);
    let mut cached: Option<(gimp_engine::TileCoord, Option<&crate::state::TileData>)> = None;
    for y in part.y..part.y + part.h as i32 {
        for x in part.x..part.x + part.w as i32 {
            let w = match mask {
                None => opacity,
                Some(m) => {
                    let (lx, ly) = (x - group.offset.x, y - group.offset.y);
                    let coord = gimp_engine::TileCoord { tx: lx.div_euclid(STORE_TILE as i32), ty: ly.div_euclid(STORE_TILE as i32) };
                    let tile = match cached {
                        Some((c, t)) if c == coord => t,
                        _ => {
                            let t = m.tiles.get(&coord);
                            cached = Some((coord, t));
                            t
                        }
                    };
                    let v = tile.map_or(0.0, |t| crate::layermask::get(t, (ly.rem_euclid(STORE_TILE as i32) as usize) * STORE_TILE as usize + lx.rem_euclid(STORE_TILE as i32) as usize));
                    opacity * v
                }
            };
            let at = ((y - region.y) as usize * region.w as usize + (x - region.x) as usize) * bpp;
            if bpp == 4 {
                for c in 0..4 {
                    let (b, a) = (backdrop[at + c] as f32, acc[at + c] as f32);
                    acc[at + c] = (b + (a - b) * w + 0.5) as u8;
                }
            } else {
                for c in 0..4 {
                    let i = at + c * 2;
                    let (b, a) = (u16::from_le_bytes([backdrop[i], backdrop[i + 1]]) as f32, u16::from_le_bytes([acc[i], acc[i + 1]]) as f32);
                    acc[i..i + 2].copy_from_slice(&((b + (a - b) * w + 0.5) as u16).to_le_bytes());
                }
            }
        }
    }
}

/// 配置 `n` 個零位元組的 `Arc<[u8]>`(唯一擁有者,可用 `Arc::get_mut` 寫入),不經過 `Vec` 的額外複製。
fn zeroed_arc(n: usize) -> Arc<[u8]> {
    // SAFETY: 全零位元組是 `u8` 的有效值。
    unsafe { Arc::<[u8]>::new_zeroed_slice(n).assume_init() }
}

/// 四捨五入的 x / 255(x ≤ 255·255)。
#[inline(always)]
fn d255(x: u32) -> u32 {
    let t = x + 128;
    (t + (t >> 8)) >> 8
}

#[allow(clippy::too_many_arguments)]
fn blend_tile(
    acc: &mut [u8],
    region: Rect,
    layer: &Layer,
    coord: TileCoord,
    tile: &[u8],
    local: Rect,
    force_general: bool,
    light: Light,
) {
    let tr = Layer::tile_rect(coord);
    let part = intersect(local, tr);
    let opacity = (layer.opacity.clamp(0.0, 1.0) * 65535.0 + 0.5) as u32;
    let alpha_mode = crate::blend::changes_alpha(layer.blend);
    let kernel = if force_general && !alpha_mode { Kernel::Reference } else { Kernel::of(layer.blend) };
    // 剪裁到下方的 Normal 圖層走「只改顏色」的核心(各深度的非 Normal 核心給 Normal 就是這個算式)。
    let clip = layer.flags.clip_to_backdrop && matches!(layer.blend, BlendMode::Normal | BlendMode::PassThrough);
    let kernel = if clip { Kernel::Extended } else { kernel };
    if crate::blend::has_space_override(layer.blend, &layer.flags) {
        spaced_tile(acc, region, layer, tr, tile, part, light);
        return;
    }
    let mut dice = crate::blend::Dice::default();
    let bpp = layer.bpp;
    let n = part.w as usize * bpp;
    for y in part.y..part.y + part.h as i32 {
        let ti = (((y - tr.y) * STORE_TILE as i32 + (part.x - tr.x)) as usize) * bpp;
        let (dx, dy) = (part.x + layer.offset.x - region.x, y + layer.offset.y - region.y);
        let pixel = (dy as u32 * region.w + dx as u32) as usize;
        let src = &tile[ti..ti + n];
        // Dissolve 的亂數看影像座標。
        let at = (part.x + layer.offset.x, y + layer.offset.y);
        if alpha_mode && (bpp == 8 || light.on()) {
            let dst = &mut acc[pixel * linear::BPP..][..part.w as usize * linear::BPP];
            linear::alpha_row(light, dst, src, bpp, opacity, layer.blend, at, &mut dice);
            continue;
        }
        if bpp == 8 {
            // 16 位元圖層只在線性光合成(`NewDocument` 與 XCF 讀入都不給 16 位元的感知空間文件)。
            debug_assert!(light.on());
            let dst = &mut acc[pixel * linear::BPP..][..part.w as usize * linear::BPP];
            match kernel {
                Kernel::Normal => linear::normal_row16(light, dst, src, opacity),
                _ => linear::mode_row16(light, dst, src, opacity, layer.blend),
            }
            continue;
        }
        if light.on() {
            let dst = &mut acc[pixel * linear::BPP..][..part.w as usize * linear::BPP];
            // `Kernel::Normal` 也涵蓋未知模式。
            match kernel {
                Kernel::Normal => linear::normal_row(light, dst, src, opacity),
                _ => linear::mode_row(light, dst, src, opacity, layer.blend),
            }
            continue;
        }
        let dst = &mut acc[pixel * 4..][..n];
        match kernel {
            Kernel::Normal => normal_row(dst, src, opacity),
            Kernel::Mode(m) => mode_row(dst, src, opacity, m),
            Kernel::Reference => reference_row(dst, src, opacity, layer.blend),
            Kernel::Extended => extended_row(dst, src, opacity, layer.blend),
            Kernel::Alpha => alpha_row(dst, src, opacity, layer.blend, at, &mut dice),
        }
    }
}

/// 有自己的混合 / 合成空間的圖層:逐像素走 [`crate::blend::over_in_space`]。累加器是預乘的 8 位元,或線性光的 16 位元。
fn spaced_tile(acc: &mut [u8], region: Rect, layer: &Layer, tr: Rect, tile: &[u8], part: Rect, light: Light) {
    let opacity = layer.opacity.clamp(0.0, 1.0);
    let (bpp, wide) = (layer.bpp, light.on());
    for y in part.y..part.y + part.h as i32 {
        for x in part.x..part.x + part.w as i32 {
            let ti = (((y - tr.y) * STORE_TILE as i32 + (x - tr.x)) as usize) * bpp;
            let value = |c: usize| if bpp == 8 { f32::from(u16::from_le_bytes([tile[ti + c * 2], tile[ti + c * 2 + 1]])) / 65535.0 } else { f32::from(tile[ti + c]) / 255.0 };
            let sa = value(3) * opacity;
            if sa <= 0.0 {
                continue;
            }
            let (dx, dy) = (x + layer.offset.x - region.x, y + layer.offset.y - region.y);
            let pixel = (dy as u32 * region.w + dx as u32) as usize;
            let max = if wide { 65535.0 } else { 255.0 };
            let step = if wide { 2 } else { 1 };
            let d = &mut acc[pixel * 4 * step..][..4 * step];
            let p: [f32; 4] = std::array::from_fn(|c| if wide { f32::from(u16::from_le_bytes([d[c * 2], d[c * 2 + 1]])) / max } else { f32::from(d[c]) / max });
            // 線性儲存與感知文件的儲存值就是合成空間的值;sRGB 儲存的線性光文件要解碼。
            let cs = std::array::from_fn(|c| if light == Light::Srgb { crate::fcomp::decode(value(c)) } else { value(c) });
            let out = crate::blend::over_in_space(layer.blend, &layer.flags, wide, p, cs, sa);
            for c in 0..4 {
                let v = (out[c].clamp(0.0, out[3].min(1.0)) * max + 0.5) as u16;
                if wide {
                    d[c * 2..c * 2 + 2].copy_from_slice(&v.to_le_bytes());
                } else {
                    d[c] = v as u8;
                }
            }
        }
    }
}

/// 每層選一次的混合核心。
#[derive(Clone, Copy)]
enum Kernel {
    /// 整數 source-over。
    Normal,
    /// 無除法、可向量化的 f32 核心(模式為編譯期常數)。
    Mode(u8),
    /// 逐像素的 f32 一般公式,只當測試的對照基準。
    Reference,
    /// 原本六個以外的模式(`blend.rs`),逐像素。
    Extended,
    /// 會改變 alpha 的模式,逐像素。
    Alpha,
}

const M_MULTIPLY: u8 = 0;
const M_SCREEN: u8 = 1;
const M_DARKEN: u8 = 2;
const M_LIGHTEN: u8 = 3;
const M_DIFFERENCE: u8 = 4;
const M_OVERLAY: u8 = 5;

impl Kernel {
    fn of(mode: BlendMode) -> Self {
        match mode {
            BlendMode::Multiply => Kernel::Mode(M_MULTIPLY),
            BlendMode::Screen => Kernel::Mode(M_SCREEN),
            BlendMode::Darken => Kernel::Mode(M_DARKEN),
            BlendMode::Lighten => Kernel::Mode(M_LIGHTEN),
            BlendMode::Difference => Kernel::Mode(M_DIFFERENCE),
            BlendMode::Overlay => Kernel::Mode(M_OVERLAY),
            // `blend_fn` 對 Normal 與未知模式都是 B = cs,數學上就是 Normal。
            BlendMode::Normal | BlendMode::PassThrough => Kernel::Normal,
            m if crate::blend::changes_alpha(m) => Kernel::Alpha,
            _ => Kernel::Extended,
        }
    }
}
/// Normal 混合的整數快速路徑(預乘 source-over)。`opacity` 為 0..=65535 的定點數。
///
/// 無分支:`out = d255(src·sa) + d255(dst·(255−sa))` 在 sa=0(= dst)與 sa=255(= src)時天然正確,
/// alpha 通道視為來源值 255,所以四個通道用同一條算式,編譯器才能向量化。
fn normal_row(dst: &mut [u8], src: &[u8], opacity: u32) {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: 已偵測到 AVX2。
        return unsafe { normal_row_avx2(dst, src, opacity) };
    }
    normal_row_dispatch(dst, src, opacity);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn normal_row_avx2(dst: &mut [u8], src: &[u8], opacity: u32) {
    normal_row_dispatch(dst, src, opacity);
}

#[inline(always)]
fn normal_row_dispatch(dst: &mut [u8], src: &[u8], opacity: u32) {
    if opacity >= 65535 {
        normal_row_impl::<true>(dst, src, opacity);
    } else {
        normal_row_impl::<false>(dst, src, opacity);
    }
}

#[inline(always)]
fn normal_row_impl<const FULL: bool>(dst: &mut [u8], src: &[u8], opacity: u32) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let a = s[3] as u32;
        let sa = if FULL { a } else { (a * opacity + 32767) / 65535 };
        let inv = 255 - sa;
        let sv = [s[0] as u32, s[1] as u32, s[2] as u32, 255];
        for c in 0..4 {
            d[c] = (d255(sv[c] * sa) + d255(d[c] as u32 * inv)).min(255) as u8;
        }
    }
}
/// 非 Normal 混合:預乘域、無除法的 f32 核心。合成模式是 GIMP 預設的 clip-to-backdrop
/// (`gimpoperationlayermode-composite.c`):結果的 alpha 等於背景的 alpha。
///
/// 令 p = 背景預乘值(= cb·ab),則 ab·B(cb,cs) 都能直接用 p 表示(見 `x` 的各分支),不必還原未預乘背景色。
/// 輸出:co = as·x + p·(1−as);ao = ab。
fn mode_row(dst: &mut [u8], src: &[u8], opacity: u32, mode: u8) {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: 已偵測到 AVX2。
        return unsafe {
            match mode {
                M_MULTIPLY => mode_row_avx2::<M_MULTIPLY>(dst, src, opacity),
                M_SCREEN => mode_row_avx2::<M_SCREEN>(dst, src, opacity),
                M_DARKEN => mode_row_avx2::<M_DARKEN>(dst, src, opacity),
                M_LIGHTEN => mode_row_avx2::<M_LIGHTEN>(dst, src, opacity),
                M_DIFFERENCE => mode_row_avx2::<M_DIFFERENCE>(dst, src, opacity),
                _ => mode_row_avx2::<M_OVERLAY>(dst, src, opacity),
            }
        };
    }
    match mode {
        M_MULTIPLY => mode_row_impl::<M_MULTIPLY>(dst, src, opacity),
        M_SCREEN => mode_row_impl::<M_SCREEN>(dst, src, opacity),
        M_DARKEN => mode_row_impl::<M_DARKEN>(dst, src, opacity),
        M_LIGHTEN => mode_row_impl::<M_LIGHTEN>(dst, src, opacity),
        M_DIFFERENCE => mode_row_impl::<M_DIFFERENCE>(dst, src, opacity),
        _ => mode_row_impl::<M_OVERLAY>(dst, src, opacity),
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn mode_row_avx2<const M: u8>(dst: &mut [u8], src: &[u8], opacity: u32) {
    mode_row_impl::<M>(dst, src, opacity);
}

#[inline(always)]
fn mode_row_impl<const M: u8>(dst: &mut [u8], src: &[u8], opacity: u32) {
    const K: f32 = 1.0 / 255.0;
    let op = opacity as f32 / 65535.0;
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let sa = s[3] as f32 * K * op;
        let ab = d[3] as f32 * K;
        let inv = 1.0 - sa;
        // alpha(`d[3]`)保持背景值。
        for c in 0..3 {
            let cs = s[c] as f32 * K;
            let p = d[c] as f32 * K;
            let x = match M {
                M_MULTIPLY => p * cs,
                M_SCREEN => p + cs * ab - p * cs,
                M_DARKEN => p.min(cs * ab),
                M_LIGHTEN => p.max(cs * ab),
                M_DIFFERENCE => (p - cs * ab).abs(),
                _ => {
                    let lo = 2.0 * p * cs;
                    let hi = ab - 2.0 * (ab - p) * (1.0 - cs);
                    if 2.0 * p <= ab { lo } else { hi }
                }
            };
            let v = sa * x + p * inv;
            d[c] = (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
}
/// 感知混合文件裡會改變 alpha 的模式;`at` 是這一列第一個像素的影像座標。
fn alpha_row(dst: &mut [u8], src: &[u8], opacity: u32, mode: BlendMode, at: (i32, i32), dice: &mut crate::blend::Dice) {
    let op = opacity as f32 / 65535.0;
    for (i, (d, s)) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)).enumerate() {
        let sa = s[3] as f32 / 255.0 * op;
        let roll = dice.roll(mode, at.0 + i as i32, at.1);
        if sa <= 0.0 {
            continue;
        }
        let p = std::array::from_fn(|c| d[c] as f32 / 255.0);
        let out = crate::blend::over_alpha_premultiplied(mode, p, std::array::from_fn(|c| s[c] as f32 / 255.0), sa, roll, op, false);
        for c in 0..4 {
            d[c] = (out[c] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
}

/// 感知混合文件的其他模式(clip-to-backdrop,同 [`mode_row`],逐像素)。
fn extended_row(dst: &mut [u8], src: &[u8], opacity: u32, mode: BlendMode) {
    let op = opacity as f32 / 65535.0;
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let (sa, ab) = (s[3] as f32 / 255.0 * op, d[3] as f32 / 255.0);
        if sa <= 0.0 || ab <= 0.0 {
            continue;
        }
        let cb: [f32; 3] = std::array::from_fn(|c| (d[c] as f32 / 255.0 / ab).min(1.0));
        let b = crate::blend::encoded(mode, cb, std::array::from_fn(|c| s[c] as f32 / 255.0));
        for c in 0..3 {
            let v = sa * ab * b[c].clamp(0.0, 1.0) + d[c] as f32 / 255.0 * (1.0 - sa);
            d[c] = (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
}

/// 一般公式(所有混合模式,f32,逐像素、有除法與分支)。只當對照基準。累加器以 u8 預乘儲存,每個圖層後量化一次。
fn reference_row(dst: &mut [u8], src: &[u8], opacity: u32, blend: BlendMode) {
    let op = opacity as f32 / 65535.0;
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let sa = s[3] as f32 / 255.0 * op;
        if sa <= 0.0 {
            continue;
        }
        let srgb = [s[0] as f32 / 255.0, s[1] as f32 / 255.0, s[2] as f32 / 255.0];
        let ba = d[3] as f32 / 255.0;
        let backdrop = if ba > 1e-6 {
            [d[0] as f32 / 255.0 / ba, d[1] as f32 / 255.0 / ba, d[2] as f32 / 255.0 / ba]
        } else {
            [0.0; 3]
        };
        // Normal(與未知模式)是聯集:co = cs·as + cb·ab·(1−as);其他模式 clip-to-backdrop:alpha 不變。
        let clip = !matches!(Kernel::of(blend), Kernel::Normal);
        for c in 0..3 {
            let b = blend_fn(blend, backdrop[c], srgb[c]);
            let cb_premul = d[c] as f32 / 255.0;
            let outside = if clip { 0.0 } else { srgb[c] * sa * (1.0 - ba) };
            d[c] = q(outside + sa * ba * b + cb_premul * (1.0 - sa));
        }
        if !clip {
            d[3] = q(sa + ba * (1.0 - sa));
        }
    }
}
pub(crate) fn blend_fn(mode: BlendMode, cb: f32, cs: f32) -> f32 {
    match mode {
        BlendMode::Multiply => cb * cs,
        BlendMode::Screen => cb + cs - cb * cs,
        BlendMode::Darken => cb.min(cs),
        BlendMode::Lighten => cb.max(cs),
        BlendMode::Difference => (cb - cs).abs(),
        BlendMode::Overlay => {
            if cb <= 0.5 {
                2.0 * cb * cs
            } else {
                1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
            }
        }
        _ => cs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::STORE_TILE;
    use gimp_engine::{BlendSpace, ColorSpace, LayerId, PixelFormat, Size};

    /// Deterministic pseudo-random bytes.
    fn lcg(seed: &mut u64) -> u8 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (*seed >> 33) as u8
    }

    fn random_layer(id: u64, size: Size, seed: &mut u64, opacity: f32, mode: BlendMode) -> Layer {
        let mut l = Layer::new(LayerId(id), format!("L{id}"), size);
        l.opacity = opacity;
        l.blend = mode;
        for coord in Layer::coords_in(l.local_rect()) {
            let t = l.tile_for_write(coord);
            for p in t.chunks_exact_mut(4) {
                // A mix of fully transparent, fully opaque and partial alpha pixels.
                let a = match lcg(seed) % 4 {
                    0 => 0,
                    1 => 255,
                    _ => lcg(seed),
                };
                p.copy_from_slice(&[lcg(seed), lcg(seed), lcg(seed), a]);
            }
        }
        l
    }

    fn doc(layers: Vec<Layer>, size: Size) -> State {
        State {
            colormap: None,
            name: "t".into(),
            size,
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            icc_profile: None,
            hidden_profile: None,
            blend_space: BlendSpace::Perceptual,
            layers,
            channels: vec![],
            active_channel: None,
            quick_mask: false,
            quick_mask_inverted: false,
            quick_mask_color: crate::channel::QUICK_MASK_COLOR,
            paths: vec![],
            active_path: None,
            sample_points: vec![],
            active: None,
            selection: None,
            guides: vec![],
            grid: Default::default(),
            resolution: Default::default(),
            unit: Default::default(),
            comment: String::new(),
            extra: Default::default(),
        }
    }

    #[test]
    fn canvas_draft_is_replaced_by_exact_tiles_after_an_opacity_change() {
        use gimp_engine::{Command, Engine, command::LayerPatch};
        let size = Size { w: 2048, h: 2048 };
        let mut top = Layer::new(LayerId(1), "top".into(), size);
        top.fill_solid(&[255, 0, 0, 255], true);
        let bottom = Layer::new(LayerId(2), "bottom".into(), size);
        let engine = crate::MemEngine::new();
        let slot = engine.inner.make_slot(doc(vec![top, bottom], size), true);
        let request = RenderRequest {
            doc: slot.id, level: 1, region: Rect::new(0, 0, size.w, size.h),
            output: ColorSpace::SRGB, format: DisplayFormat::Bgra8, prefer_gpu: false, include_pending: true,
        };
        assert!(engine.interactive_tiles(&request, &[]).unwrap().pending);
        engine.execute(Command::SetLayer {
            doc: slot.id, layer: LayerId(1), patch: LayerPatch { opacity: Some(0.5), ..Default::default() },
        }).unwrap();
        let draft = engine.interactive_tiles(&request, &[]).unwrap();
        assert!(draft.pending);
        let exact = engine.interactive_tiles(&request, &[]).unwrap();
        assert!(!exact.pending);
        assert!(exact.tiles.iter().all(|t| t.key.level == request.level));
        let pixels = |batch: &RenderBatch| match &batch.tiles[0].pixels {
            TilePixels::Cpu(bytes) => bytes[..4].to_vec(),
            _ => panic!(),
        };
        assert_eq!(pixels(&draft), pixels(&exact));
        engine.park_display_cache(slot.id).unwrap();
        assert_eq!(engine.stats(slot.id).unwrap().display_bytes, 0);
        assert_eq!(pixels(&engine.render_tiles(&request, &[]).unwrap()), pixels(&exact));
    }

    #[test]
    fn filter_draft_is_reduced_and_does_not_change_source_pixels() {
        use gimp_engine::{Command, DocId, ProcedureCall, Value};
        let size = Size { w: 2048, h: 2048 };
        let mut layer = Layer::new(LayerId(1), "background".into(), size);
        layer.fill_solid(&[64, 64, 64, 255], true);
        let mut st = doc(vec![layer], size);
        st.active = Some(LayerId(1));
        let env = crate::apply::Env {
            doc: DocId(1),
            registry: &crate::procs::builtin_registry(),
            brushes: &crate::brush::BrushLibrary::default(),
            is_cancelled: &|| false,
            progress: &|_, _| {},
            active: [true; 4],
        };
        let mut filter = ProcedureCall::new("gimp:brightness-contrast");
        filter.args.push(("brightness".into(), Value::Float(64.0)));
        filter.args.push(("contrast".into(), Value::Float(0.0)));
        let cmd = Command::AddEffect { doc: env.doc, layer: LayerId(1), filter, at: None };
        let batch = crate::preview::filter_draft(&st, &cmd, &env, Revision(1)).unwrap();
        assert!(batch.pending);
        assert_eq!(batch.tiles.len(), 1);
        assert_eq!(batch.tiles[0].key.level, 2);
        let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!() };
        assert!(data[0] > 64);
        assert_eq!(st.layers[0].tiles.values().next().unwrap()[0], 64);
        st.quick_mask = true;
        assert!(crate::preview::filter_draft(&st, &cmd, &env, Revision(1)).is_none());
    }

    #[test]
    fn normal_fast_path_matches_the_f32_reference() {
        let size = Size { w: 300, h: 200 };
        let mut seed = 7;
        let ops = [1.0, 0.5, 0.37, 1.0, 0.8, 0.2];
        let layers: Vec<Layer> =
            ops.iter().enumerate().map(|(i, &o)| random_layer(i as u64 + 1, size, &mut seed, o, BlendMode::Normal)).collect();
        let st = doc(layers, size);
        let (_, _, fast) = composite_l0_with(&st, 0, 0, false);
        let (_, _, slow) = composite_l0_with(&st, 0, 0, true);
        let worst = fast.iter().zip(&slow).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
        // Both quantise to 8 bits after every layer, but with different rounding: a few levels at most over 6 layers.
        assert!(worst <= 4, "fast path deviates from the reference by {worst} levels");
        let exact = fast.iter().zip(&slow).filter(|(a, b)| a == b).count() as f64 / fast.len() as f64;
        assert!(exact > 0.5, "only {:.0}% of channel values are identical", exact * 100.0);
    }

    #[test]
    fn every_blend_mode_kernel_matches_the_reference() {
        let size = Size { w: 300, h: 200 };
        let modes = [
            BlendMode::Normal,
            BlendMode::Multiply,
            BlendMode::Screen,
            BlendMode::Overlay,
            BlendMode::Darken,
            BlendMode::Lighten,
            BlendMode::Difference,
        ];
        for mode in modes {
            // Same random backdrop (two Normal layers), then one layer in the mode under test on top.
            let mut seed = 11;
            let mut layers: Vec<Layer> = (0..2).map(|i| random_layer(i + 1, size, &mut seed, 0.9, BlendMode::Normal)).collect();
            layers.push(random_layer(3, size, &mut seed, 0.7, mode));
            layers.reverse(); // the state stores layers top first
            let st = doc(layers, size);
            let (_, _, fast) = composite_l0_with(&st, 0, 0, false);
            let (_, _, slow) = composite_l0_with(&st, 0, 0, true);
            let worst = fast.iter().zip(&slow).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
            // Whole pipeline: `force_general` also routes the two Normal backdrop layers through the reference, whose
            // different 8-bit rounding shifts the backdrop by 1-2 levels, and Overlay amplifies that. The strict
            // per-kernel bound is in `each_kernel_matches_the_reference_on_a_single_row`.
            assert!(worst <= 6, "{mode:?}: pipeline deviates from the reference by {worst} levels");
        }
    }

    #[test]
    fn each_kernel_matches_the_reference_on_a_single_row() {
        // Valid premultiplied backdrops (colour <= alpha), random sources and opacities.
        let cases: [(&str, BlendMode, Option<u8>); 7] = [
            ("Normal", BlendMode::Normal, None),
            ("Multiply", BlendMode::Multiply, Some(M_MULTIPLY)),
            ("Screen", BlendMode::Screen, Some(M_SCREEN)),
            ("Overlay", BlendMode::Overlay, Some(M_OVERLAY)),
            ("Darken", BlendMode::Darken, Some(M_DARKEN)),
            ("Lighten", BlendMode::Lighten, Some(M_LIGHTEN)),
            ("Difference", BlendMode::Difference, Some(M_DIFFERENCE)),
        ];
        for (name, mode, m) in cases {
            for opacity in [65535u32, 45875, 20000] {
                let mut seed = 5;
                let mut worst = 0;
                for _ in 0..50_000 {
                    let s = [lcg(&mut seed), lcg(&mut seed), lcg(&mut seed), lcg(&mut seed)];
                    let ab = lcg(&mut seed);
                    let mut p = || ((lcg(&mut seed) as u32 * ab as u32) / 255) as u8;
                    let d0 = [p(), p(), p(), ab];
                    let (mut a, mut b) = (d0, d0);
                    match m {
                        Some(m) => mode_row(&mut a, &s, opacity, m),
                        None => normal_row(&mut a, &s, opacity),
                    }
                    reference_row(&mut b, &s, opacity, mode);
                    worst = worst.max((0..4).map(|c| (a[c] as i32 - b[c] as i32).abs()).max().unwrap());
                }
                assert!(worst <= 1, "{name} at opacity {opacity}: kernel deviates from the reference by {worst} levels");
            }
        }
    }
    /// The prefix cache holds the 16-bit linear accumulator.
    #[test]
    fn resuming_a_linear_composite_from_a_snapshot_is_exact() {
        let size = Size { w: 300, h: 200 };
        let mut seed = 13;
        let modes = [BlendMode::Normal, BlendMode::Screen, BlendMode::Normal];
        let layers: Vec<Layer> = modes.iter().enumerate().map(|(i, &m)| random_layer(i as u64 + 1, size, &mut seed, 0.6, m)).collect();
        let mut st = doc(layers, size);
        st.blend_space = BlendSpace::Linear;
        let full = compose_tile(&st, 0, 0, false, None, Some(2));
        let resumed = compose_tile(&st, 0, 0, false, Some((2, full.snapshot.as_deref().expect("snapshot"))), None);
        assert_eq!(full.bgra, resumed.bgra);
    }

    #[test]
    fn opaque_normal_layer_is_a_plain_copy() {
        let size = Size { w: 64, h: 64 };
        let mut seed = 3;
        let mut top = random_layer(2, size, &mut seed, 1.0, BlendMode::Normal);
        for coord in Layer::coords_in(top.local_rect()) {
            for p in top.tile_for_write(coord).chunks_exact_mut(4) {
                p[3] = 255;
            }
        }
        let bottom = random_layer(1, size, &mut seed, 0.6, BlendMode::Normal);
        let st = doc(vec![top.clone(), bottom], size);
        let (_, _, out) = composite_l0(&st, 0, 0);
        let t = top.tiles.values().next().unwrap();
        // BGRA of the top layer's first pixel.
        assert_eq!(&out[0..4], &[t[2], t[1], t[0], 255]);
        let _ = STORE_TILE;
    }
}

#[cfg(test)]
mod composite_mode_tests {
    use gimp_engine::command::{LayerPatch, LayerPosition, SelectionOp, SelectionShape};
    use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, LayerKind, PixelFormat, Rect, Rgba, Size, Unit};

    /// 圖層指定混合 / 合成空間的結果,期望值是 GIMP 3.2.8 合併同樣兩層得到的位元組。
    #[test]
    fn per_layer_spaces_match_gimp() {
        use gimp_engine::{BlendMode as M, BlendSpace as B};
        for format in [PixelFormat::RGBA8, PixelFormat::RGBA_F32] {
            let e = crate::MemEngine::new();
            let d = e.execute(Command::NewDocument { size: Size { w: 1, h: 1 }, format, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: None, resolution: Default::default(), unit: Unit::Pixel, icc_profile: None }).unwrap().created_docs[0];
            let rgba = |v: [u8; 4]| Rgba { r: v[0] as f32 / 255.0, g: v[1] as f32 / 255.0, b: v[2] as f32 / 255.0, a: v[3] as f32 / 255.0 };
            let bottom = e.document(d).unwrap().layers[0].id;
            e.execute(Command::Fill { doc: d, layer: bottom, color: rgba([200, 90, 30, 180]) }).unwrap();
            let top = e.execute(Command::AddLayer { doc: d, name: "top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
            e.execute(Command::Fill { doc: d, layer: top, color: rgba([60, 170, 220, 140]) }).unwrap();
            let cases = [
                (M::Normal, None, Some(B::Perceptual), [111, 141, 150, 221]),
                (M::Screen, Some(B::Linear), None, [202, 149, 170, 180]),
                (M::Multiply, Some(B::Perceptual), None, [143, 75, 28, 180]),
                (M::Screen, None, Some(B::Perceptual), [207, 150, 137, 180]),
                (M::Overlay, Some(B::Linear), Some(B::Perceptual), [157, 85, 34, 180]),
                (M::Normal, None, None, [135, 147, 180, 221]),
            ];
            for (mode, blend, comp, expected) in cases {
                e.execute(Command::SetLayer { doc: d, layer: top, patch: LayerPatch { blend: Some(mode), blend_space: Some(blend), composite_space: Some(comp), ..Default::default() } }).unwrap();
                let flat = e.flatten(d).unwrap().data;
                // 浮點文件的像素是線性的 f32;顏色換回 sRGB 再比。
                let flat: Vec<u8> = if format == PixelFormat::RGBA_F32 {
                    flat.chunks(4).enumerate().map(|(c, v)| {
                        let v = f32::from_le_bytes(v.try_into().unwrap());
                        ((if c == 3 { v } else { crate::fcomp::encode(v) }) * 255.0 + 0.5) as u8
                    }).collect()
                } else {
                    flat
                };
                assert!(flat.iter().zip(expected).all(|(&a, b)| a.abs_diff(b) <= 1), "{mode:?} {blend:?} {comp:?} {format:?}: {flat:?} vs {expected:?}");
            }
        }
    }

    /// 舊版 Dodge / Divide / Burn 的除以零,期望值是 GIMP 3.2.8 量到的(`SAFE_CLAMP` 把 NaN 給 0,Burn 的三元式給 1)。
    #[test]
    fn legacy_division_edges_match_gimp() {
        use gimp_engine::BlendMode as M;
        let e = crate::MemEngine::new();
        let d = e.execute(Command::NewDocument { size: Size { w: 1, h: 1 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: None, resolution: Default::default(), unit: Unit::Pixel, icc_profile: None }).unwrap().created_docs[0];
        let gray = |v: f32| Rgba { r: v, g: v, b: v, a: 1.0 };
        let bottom = e.document(d).unwrap().layers[0].id;
        let top = e.execute(Command::AddLayer { doc: d, name: "top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
        for (mode, b, l, expected) in [(M::LegacyDodge, 0.0, 1.0, 0), (M::LegacyDivide, 0.0, 0.0, 0), (M::LegacyBurn, 1.0, 0.0, 255)] {
            e.execute(Command::Fill { doc: d, layer: bottom, color: gray(b) }).unwrap();
            e.execute(Command::Fill { doc: d, layer: top, color: gray(l) }).unwrap();
            e.execute(Command::SetLayer { doc: d, layer: top, patch: LayerPatch { blend: Some(mode), ..Default::default() } }).unwrap();
            assert_eq!(e.flatten(d).unwrap().data[0], expected, "{mode:?} backdrop {b} layer {l}");
        }
    }

    /// 左半是紅色背景;上面圖層在中間兩欄是藍色。四種模式在四欄的結果。
    #[test]
    fn the_four_composite_modes_cover_what_gimp_covers() {
        for (blend_space, format) in [(BlendSpace::Linear, PixelFormat::RGBA8), (BlendSpace::Perceptual, PixelFormat::RGBA8), (BlendSpace::Linear, PixelFormat::RGBA_F32)] {
            let e = crate::MemEngine::new();
            let d = e.execute(Command::NewDocument { size: Size { w: 4, h: 1 }, format, color_space: ColorSpace::SRGB, blend_space, background: None, resolution: Default::default(), unit: Unit::Pixel, icc_profile: None }).unwrap().created_docs[0];
            let paint = |layer, x, color| {
                e.execute(Command::Select { doc: d, shape: SelectionShape::Rect(Rect::new(x, 0, 2, 1)), op: SelectionOp::Replace }).unwrap();
                e.execute(Command::Fill { doc: d, layer, color }).unwrap();
                e.execute(Command::Select { doc: d, shape: SelectionShape::None, op: SelectionOp::Replace }).unwrap();
            };
            let bottom = e.document(d).unwrap().layers[0].id;
            paint(bottom, 0, Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
            let top = e.execute(Command::AddLayer { doc: d, name: "top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
            paint(top, 1, Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
            let seen = |backdrop, own| {
                e.execute(Command::SetLayer { doc: d, layer: top, patch: LayerPatch { clip_to_backdrop: Some(backdrop), clip_to_layer: Some(own), ..Default::default() } }).unwrap();
                let flat = e.flatten(d).unwrap().data;
                // 浮點文件的像素是 f32。
                let flat: Vec<u8> = if format == PixelFormat::RGBA_F32 { flat.chunks(4).map(|v| (f32::from_le_bytes(v.try_into().unwrap()) * 255.0 + 0.5) as u8).collect() } else { flat };
                flat.chunks(4).map(|p| match (p[0], p[2], p[3]) { (_, _, 0) => '.', (255, 0, 255) => 'r', (0, 255, 255) => 'b', _ => '?' }).collect::<String>()
            };
            assert_eq!(seen(false, false), "rbb.", "union");
            assert_eq!(seen(true, false), "rb..", "clip to backdrop");
            assert_eq!(seen(false, true), ".bb.", "clip to layer");
            assert_eq!(seen(true, true), ".b..", "intersection");
            // Union 對非 Normal 模式不是預設值,要明確指定才會露出圖層超出背景的部分。
            e.execute(Command::SetLayer { doc: d, layer: top, patch: LayerPatch { blend: Some(gimp_engine::BlendMode::Multiply), clip_to_backdrop: Some(false), clip_to_layer: Some(false), ..Default::default() } }).unwrap();
            assert_eq!(e.flatten(d).unwrap().data.chunks(if format == PixelFormat::RGBA_F32 { 16 } else { 4 }).map(|p| p.iter().any(|v| *v != 0)).collect::<Vec<_>>(), [true, true, false, false], "auto multiply clips to the backdrop");
            e.execute(Command::SetLayer { doc: d, layer: top, patch: LayerPatch { composite_union: Some(true), ..Default::default() } }).unwrap();
            assert_eq!(e.flatten(d).unwrap().data.chunks(if format == PixelFormat::RGBA_F32 { 16 } else { 4 }).map(|p| p.iter().any(|v| *v != 0)).collect::<Vec<_>>(), [true, true, true, false], "union multiply keeps the layer");
        }
    }
}
