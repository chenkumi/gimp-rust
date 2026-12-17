//! 只有圖層位移改變時的低解析度即時預覽(移動圖層的拖曳)。
//!
//! 一般路徑是「第 0 層合成 → 逐層縮小」:移動一個大圖層時整張圖失效,8000×6000 每幀約 150 ms。這裡改成先把各圖層
//! 縮到要求的顯示層級(每次交易每層級一次),再直接在該層級合成,工作量約為原本的 4^level 分之一。
//!
//! 這是**近似值**,只用於交易中的預覽:先縮小再合成在邊緣與半透明處和提交後略有差異,位移四捨五入到該層級的像素
//! (誤差不超過半個顯示像素)。不寫入正式的分塊快取。GIMP 沒有這條路徑:它每次移動都以原解析度重算,再分塊在閒置時
//! 逐步更新畫面(`app/core/gimpprojection.c`)。

use std::collections::HashMap;
use std::sync::Arc;


use gimp_engine::render::{DisplayTileKey, RenderBatch, RenderRequest, RenderedTile, TilePixels, TileVersion};
use gimp_engine::{BlendSpace, DisplayFormat, LayerId, Point, Rect, Revision, Size, TileCoord};
use rayon::prelude::*;

use crate::apply::intersect;
use crate::composite::{compose_tile, level_dim, next_version, pool, CachedTile, DISPLAY_TILE};
use crate::linear;
use crate::state::{Layer, State, TileData, STORE_TILE};

/// 超過這個層級就不走快速路徑(一個縮小後的像素要能完整落在一個儲存分塊內)。
const MAX_LEVEL: u8 = 6;

/// 交易中的低解析度預覽狀態。
#[derive(Default)]
pub struct MovePreview {
    /// (圖層, 層級) → 縮小後的分塊。只要圖層像素沒變就可重用。
    layers: HashMap<(LayerId, u8), Arc<HashMap<TileCoord, TileData>>>,
    /// 目前位置下合成好的顯示分塊;位置一變就清掉。
    tiles: HashMap<DisplayTileKey, CachedTile>,
}

/// `pending` 和 `committed` 是否只差在圖層位移(且確實有移動)。
pub fn only_offsets_differ(committed: &State, pending: &State) -> bool {
    committed.size == pending.size
        && committed.blend_space == pending.blend_space
        && committed.layers.len() == pending.layers.len()
        && committed.layers.iter().zip(&pending.layers).all(|(a, b)| {
            a.id == b.id
                && a.visible == b.visible
                && a.opacity == b.opacity
                && a.blend == b.blend
                && a.size == b.size
                && a.tiles.len() == b.tiles.len()
                && a.tiles.iter().all(|(k, t)| b.tiles.get(k).is_some_and(|u| Arc::ptr_eq(t, u)))
        })
        && committed.layers.iter().zip(&pending.layers).any(|(a, b)| a.offset != b.offset)
}

impl MovePreview {
    pub fn supports(level: u8) -> bool {
        (1..=MAX_LEVEL).contains(&level)
    }

    /// 位置改變了:合成好的分塊作廢,縮小過的圖層保留。
    pub fn moved(&mut self) {
        self.tiles.clear();
    }

    pub fn render(&mut self, st: &State, revision: Revision, req: &RenderRequest, known: &[TileVersion]) -> RenderBatch {
        let level = req.level;
        let mut batch = RenderBatch { revision, format: DisplayFormat::Bgra8, tiles: vec![], unchanged: vec![], pending: true };
        let r = intersect(req.region, Rect::new(0, 0, st.size.w, st.size.h));
        if r.is_empty() {
            return batch;
        }
        let shadow = self.shadow(st, level);
        let (tx0, ty0) = (((r.x as u32) >> level) / DISPLAY_TILE, ((r.y as u32) >> level) / DISPLAY_TILE);
        let tx1 = (level_dim(r.x as u32 + r.w, level).min(shadow.size.w) - 1) / DISPLAY_TILE;
        let ty1 = (level_dim(r.y as u32 + r.h, level).min(shadow.size.h) - 1) / DISPLAY_TILE;
        let wanted: Vec<DisplayTileKey> =
            (ty0..=ty1).flat_map(|ty| (tx0..=tx1).map(move |tx| DisplayTileKey { level, tx, ty })).collect();

        let missing: Vec<DisplayTileKey> = wanted.iter().copied().filter(|k| !self.tiles.contains_key(k)).collect();
        let done: Vec<(DisplayTileKey, CachedTile)> = pool().install(|| {
            missing
                .par_iter()
                .map(|&key| {
                    let c = compose_tile(&shadow, key.tx, key.ty, false, None, None);
                    (key, CachedTile { version: next_version(), width: c.w, height: c.h, data: c.bgra, used: 0 })
                })
                .collect()
        });
        self.tiles.extend(done);

        let known: HashMap<DisplayTileKey, u64> = known.iter().map(|k| (k.key, k.version)).collect();
        for key in wanted {
            let t = &self.tiles[&key];
            if known.get(&key) == Some(&t.version) {
                batch.unchanged.push(key);
            } else {
                batch.tiles.push(RenderedTile {
                    key,
                    tile_size: DISPLAY_TILE,
                    width: t.width,
                    height: t.height,
                    version: t.version,
                    pixels: TilePixels::Cpu(t.data.clone()),
                });
            }
        }
        batch
    }

    /// 把整份狀態縮到 `level`,讓一般的分塊合成可以直接用。
    fn shadow(&mut self, st: &State, level: u8) -> State {
        let factor = 1u32 << level;
        let linear_light = st.blend_space == BlendSpace::Linear;
        let layers = st
            .layers
            .iter()
            .map(|l| {
                let tiles = self
                    .layers
                    .entry((l.id, level))
                    .or_insert_with(|| Arc::new(if l.visible { shrink(l, factor, linear_light) } else { HashMap::new() }))
                    .clone();
                let round = |v: i32| (v + factor as i32 / 2).div_euclid(factor as i32);
                Layer {
                    tiles: (*tiles).clone(),
                    size: Size { w: level_dim(l.size.w, level), h: level_dim(l.size.h, level) },
                    offset: Point { x: round(l.offset.x), y: round(l.offset.y) },
                    ..l.clone()
                }
            })
            .collect();
        State {
            size: Size { w: level_dim(st.size.w, level), h: level_dim(st.size.h, level) },
            layers,
            selection: None,
            ..st.clone()
        }
    }
}

/// 圖層的分塊以 `factor`×`factor` 平均縮小(非預乘 RGBA8;顏色依 alpha 加權,線性光文件在線性值上平均)。
fn shrink(layer: &Layer, factor: u32, linear_light: bool) -> HashMap<TileCoord, TileData> {
    let f = factor as i32;
    let mut targets: Vec<TileCoord> = layer.tiles.keys().map(|c| TileCoord { tx: c.tx.div_euclid(f), ty: c.ty.div_euclid(f) }).collect();
    targets.sort_by_key(|c| (c.ty, c.tx));
    targets.dedup();
    let (size, factor) = (STORE_TILE as usize, factor as usize);
    let part = size / factor;
    pool().install(|| {
        targets
            .par_iter()
            .map(|&target| {
                let mut out = vec![0u8; size * size * 4];
                for sy in 0..factor {
                    for sx in 0..factor {
                        let source = TileCoord { tx: target.tx * f + sx as i32, ty: target.ty * f + sy as i32 };
                        let Some(src) = layer.tiles.get(&source) else { continue };
                        for y in 0..part {
                            for x in 0..part {
                                let block = (0..factor).flat_map(|j| {
                                    let row = ((y * factor + j) * size + x * factor) * 4;
                                    src[row..row + factor * 4].chunks_exact(4)
                                });
                                let at = ((sy * part + y) * size + sx * part + x) * 4;
                                linear::average_straight(&mut out[at..at + 4], block, factor * factor, linear_light);
                            }
                        }
                    }
                }
                (target, TileData::from(out))
            })
            .collect()
    })
}
