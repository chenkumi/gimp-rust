//! 群組圖層(`GimpGroupLayer`)。
//!
//! `State.layers` 仍是一份平的清單,但依樹狀**前序**排列(由上到下):群組圖層後面緊接著它的所有後代,
//! 每個圖層以 `parent` 指回所在的群組。這樣不在群組裡的圖層與既有的所有程式(索引、Undo、XCF)不變。
//!
//! 群組本身沒有像素,範圍(`offset` / `size`)是後代範圍的聯集(`gimp_group_layer_update_size`,見 `refresh_groups`)。
//! 合成時先把每個最上層的群組**投影**成一個普通圖層(`projected`):群組內的圖層依群組自己的混合順序合成成一張圖,
//! 再用群組的不透明度、混合模式與可見性當作一般圖層疊上去(GIMP 的群組預設是隔離群組,結果相同)。
//!
//! **未能對齊 GIMP 之處**:
//! - 只支援 8 位元、像素存 sRGB 編碼值的文件(與合併圖層相同的限制,因為投影的結果要原樣存回圖層)。
//! - 群組沒有圖層遮罩、也沒有「穿透」(pass-through)模式;群組內的圖層不能與群組外的圖層混合。
//! - 投影以整個群組範圍為單位快取:改動群組內的圖層,會重算整個群組(不是只重算被改的分塊)。
//! - 投影經「預乘 → 非預乘」轉換,半透明邊緣的顏色可能與逐層合成差 1 個色階。
//! - 合併向下與合併可見圖層在有群組時不可用(`Merge Layer Group` 與 `Flatten Image` 可用)。

use std::borrow::Cow;
use std::collections::{hash_map::DefaultHasher, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gimp_engine::command::LayerPosition;
use gimp_engine::{Command, CommandOutcome, DocId, EngineError, LayerId, LayerInfo, LayerKind, Point, Result, Size, TileCoord};

use crate::apply::{union, Work};
use crate::state::{next_gen, Layer, State, TileData};

type Pixels = Arc<HashMap<TileCoord, TileData>>;

/// 投影結果的快取:鍵是群組範圍與所有後代 `(id, 世代號)` 的雜湊。世代號全域唯一(`next_gen`),
/// 所以同一個鍵一定是同樣的像素,各文件與各歷史狀態可以共用。
fn cache() -> &'static Mutex<HashMap<u64, Pixels>> {
    static CACHE: OnceLock<Mutex<HashMap<u64, Pixels>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

const CACHE_LIMIT: usize = 48;

impl State {
    pub fn has_groups(&self) -> bool {
        self.layers.iter().any(|l| l.kind == LayerKind::Group)
    }

    /// `l` 是不是 `ancestor` 的後代。
    fn is_under(&self, l: &Layer, ancestor: LayerId) -> bool {
        let mut p = l.parent;
        while let Some(id) = p {
            if id == ancestor {
                return true;
            }
            p = self.layer(id).and_then(|x| x.parent);
        }
        false
    }

    /// 索引 `i` 的圖層連同所有後代佔幾格(沒有後代時是 1)。
    pub fn subtree_len(&self, i: usize) -> usize {
        let id = self.layers[i].id;
        let mut n = 1;
        while self.layers.get(i + n).is_some_and(|l| self.is_under(l, id)) {
            n += 1;
        }
        n
    }

    /// `at` 對應的插入位置(平清單的索引)與父群組。`Below` 一個群組是放在整個群組之後。
    pub fn slot_for(&self, at: LayerPosition, doc: DocId) -> Result<(usize, Option<LayerId>)> {
        let find = |id: LayerId| self.index_of(id).ok_or(EngineError::LayerNotFound(doc, id));
        Ok(match at {
            LayerPosition::Top => (0, None),
            LayerPosition::Above(id) => {
                let i = find(id)?;
                (i, self.layers[i].parent)
            }
            LayerPosition::Below(id) => {
                let i = find(id)?;
                (i + self.subtree_len(i), self.layers[i].parent)
            }
            LayerPosition::IntoGroup(id) => {
                let i = find(id)?;
                if self.layers[i].kind != LayerKind::Group {
                    return Err(EngineError::NotAllowed("the layer is not a layer group".into()));
                }
                (i + 1, Some(id))
            }
        })
    }

    /// 群組的範圍是後代範圍的聯集(沒有後代時是空的)。內層的群組先算,所以由後往前走。
    pub fn refresh_groups(&mut self) {
        for i in (0..self.layers.len()).rev() {
            if self.layers[i].kind != LayerKind::Group {
                continue;
            }
            let n = self.subtree_len(i);
            let rect = self.layers[i + 1..i + n].iter().fold(None, |r, l| union(r, l.doc_rect()));
            let (offset, size) = rect.map_or((Point { x: 0, y: 0 }, Size { w: 0, h: 0 }), |r| (Point { x: r.x, y: r.y }, Size { w: r.w, h: r.h }));
            let g = &mut self.layers[i];
            if g.offset != offset || g.size != size {
                g.offset = offset;
                g.size = size;
                g.generation = next_gen();
            }
        }
    }

    /// 給 `DocumentInfo` 用的圖層樹(由上到下,子層放在群組的 `children`)。
    pub fn layer_tree(&self) -> Vec<LayerInfo> {
        if !self.has_groups() {
            return self.layers.iter().map(Layer::info).collect();
        }
        self.tree_of(0, self.layers.len())
    }

    fn tree_of(&self, mut i: usize, end: usize) -> Vec<LayerInfo> {
        let mut out = Vec::new();
        while i < end {
            let n = self.subtree_len(i);
            let mut info = self.layers[i].info();
            if n > 1 {
                info.children = self.tree_of(i + 1, i + n);
            }
            out.push(info);
            i += n;
        }
        out
    }

    /// 合成用的狀態:每個最上層的群組換成一個已經合成好的普通圖層(沒有群組時原樣借用)。
    /// 呼叫端應該在逐分塊合成**之前**呼叫一次,不要在分塊迴圈裡呼叫。
    pub fn projected(&self) -> Cow<'_, State> {
        if !self.has_groups() {
            return Cow::Borrowed(self);
        }
        let mut out = self.clone();
        out.layers.clear();
        let mut i = 0;
        while i < self.layers.len() {
            let n = self.subtree_len(i);
            out.layers.push(if self.layers[i].kind == LayerKind::Group { self.project_group(i, n, false) } else { self.layers[i].clone() });
            i += n;
        }
        Cow::Owned(out)
    }

    /// 群組(索引 `i`,連同後代共 `n` 格)合成後的普通圖層:保有群組的 ID 與屬性,像素是後代合成的結果。
    /// 看不見的群組(`force` 為假時)不需要像素,回傳空圖層。
    pub(crate) fn project_group(&self, i: usize, n: usize, force: bool) -> Layer {
        let g = &self.layers[i];
        let mut out = Layer::new(g.id, g.name.clone(), g.size).with_format(self.format, self.light());
        out.visible = g.visible;
        out.locked = g.locked;
        out.opacity = g.opacity;
        out.blend = g.blend;
        out.offset = g.offset;
        out.generation = g.generation;
        if g.size.w == 0 || g.size.h == 0 || (!force && (!g.visible || g.opacity <= 0.0)) {
            return out;
        }
        let descendants = &self.layers[i + 1..i + n];
        let mut h = DefaultHasher::new();
        (g.offset.x, g.offset.y, g.size.w, g.size.h).hash(&mut h);
        for l in descendants {
            (l.id.0, l.generation).hash(&mut h);
        }
        let key = h.finish();
        if let Some(tiles) = cache().lock().unwrap().get(&key) {
            out.tiles = (**tiles).clone();
            return out;
        }
        // 暫時的文件:只有後代(平移到以群組範圍左上角為原點),直接子層變成最上層。
        let mut tmp = self.clone();
        tmp.size = g.size;
        tmp.selection = None;
        tmp.channels.clear();
        tmp.quick_mask = false;
        tmp.layers = descendants
            .iter()
            .cloned()
            .map(|mut l| {
                l.offset = Point { x: l.offset.x - g.offset.x, y: l.offset.y - g.offset.y };
                if l.parent == Some(g.id) {
                    l.parent = None;
                }
                l
            })
            .collect();
        let flat = crate::flatten(&tmp);
        crate::imgxform::set_pixels(&mut out, g.size, &flat.data);
        let mut c = cache().lock().unwrap();
        if c.len() >= CACHE_LIMIT {
            c.clear();
        }
        c.insert(key, Arc::new(out.tiles.clone()));
        out
    }
}

/// 群組只有 8 位元、像素存 sRGB 編碼值的文件才支援(投影的結果要原樣存成圖層)。
pub fn check_supported(st: &State) -> Result<()> {
    if st.format.precision != gimp_engine::Precision::U8 || st.light().raw() {
        return Err(EngineError::NotAllowed("layer groups only support 8-bit images with non-linear pixel storage".into()));
    }
    Ok(())
}

/// 命令要改的圖層像素(群組沒有像素,這些命令對群組不適用)。
pub fn pixel_target(cmd: &Command) -> Option<LayerId> {
    match cmd {
        Command::ResizeLayer { layer, .. }
        | Command::FlipLayer { layer, .. }
        | Command::RotateLayer { layer, .. }
        | Command::AddAlphaChannel { layer, .. }
        | Command::RemoveAlphaChannel { layer, .. }
        | Command::MergeDown { layer, .. }
        | Command::SetLayerMask { layer, .. }
        | Command::ApplyLayerMask { layer, .. }
        | Command::SetMaskState { layer, .. }
        | Command::FillMask { layer, .. }
        | Command::AddEffect { layer, .. }
        | Command::ApplyFilter { layer, .. }
        | Command::Transform { layer, .. }
        | Command::Flip { layer, .. }
        | Command::FloatSelection { layer, .. }
        | Command::Copy { layer, .. }
        | Command::Fill { layer, .. }
        | Command::StrokeSelection { layer, .. }
        | Command::FillPath { layer, .. }
        | Command::StrokePath { layer, .. }
        | Command::BucketFill { layer, .. }
        | Command::PatternFill { layer, .. }
        | Command::SetText { layer, .. }
        | Command::Gradient { layer, .. }
        | Command::StrokeBegin { layer, .. } => Some(*layer),
        _ => None,
    }
}

/// 移動圖層(連同後代)到 `to`。
pub fn move_layer(work: &mut Work, layer: LayerId, to: LayerPosition, doc: DocId) -> Result<()> {
    let idx = work.state.index_of(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
    let n = work.state.subtree_len(idx);
    let target = match to {
        LayerPosition::Top => None,
        LayerPosition::Above(id) | LayerPosition::Below(id) | LayerPosition::IntoGroup(id) => Some(id),
    };
    if let Some(t) = target.and_then(|t| work.state.index_of(t)) {
        if (idx..idx + n).contains(&t) {
            return Err(EngineError::NotAllowed("a layer cannot be moved relative to itself or into its own group".into()));
        }
    }
    let sub: Vec<Layer> = work.state.layers.drain(idx..idx + n).collect();
    let (at, parent) = work.state.slot_for(to, doc)?;
    for l in &sub {
        work.mark_dirty(l.doc_rect());
    }
    let mut sub = sub;
    sub[0].parent = parent;
    work.state.layers.splice(at..at, sub);
    Ok(())
}

/// 刪除圖層連同後代。
pub fn remove_layer(work: &mut Work, layer: LayerId, doc: DocId) -> Result<()> {
    let idx = work.state.index_of(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
    let n = work.state.subtree_len(idx);
    let removed: Vec<Layer> = work.state.layers.drain(idx..idx + n).collect();
    for r in &removed {
        crate::float::detach_from(&mut work.state, r.id);
        work.mark_dirty(r.doc_rect());
    }
    if removed.iter().any(|r| Some(r.id) == work.state.active) {
        work.state.active = work.state.layers.iter().find(|l| l.kind != LayerKind::Group).or(work.state.layers.first()).map(|l| l.id);
    }
    Ok(())
}

/// 複製圖層連同後代(新的 ID),放在原圖層的上面。
pub fn duplicate_layer(work: &mut Work, layer: LayerId, doc: DocId, out: &mut CommandOutcome) -> Result<()> {
    let idx = work.state.index_of(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
    let n = work.state.subtree_len(idx);
    let mut copies: Vec<Layer> = work.state.layers[idx..idx + n].to_vec(); // 分塊以 Arc 共享,幾乎不花記憶體
    let mut renamed: HashMap<LayerId, LayerId> = HashMap::new();
    for c in &mut copies {
        let new = work.new_layer_id();
        renamed.insert(c.id, new);
        c.id = new;
        c.floating_of = None;
        c.float_origin = None;
    }
    for c in copies.iter_mut().skip(1) {
        c.parent = c.parent.and_then(|p| renamed.get(&p).copied());
    }
    copies[0].name = format!("{} copy", copies[0].name);
    out.created_layers.push(copies[0].id);
    for c in &copies {
        work.mark_dirty(c.doc_rect());
    }
    work.state.layers.splice(idx..idx, copies);
    Ok(())
}

/// Layer > Merge Layer Group(`gimp_image_merge_group_layer`):群組換成一個普通圖層,保有群組的不透明度、混合模式與可見性。
pub fn merge_group(work: &mut Work, layer: LayerId, doc: DocId, out: &mut CommandOutcome) -> Result<()> {
    check_supported(&work.state)?;
    let idx = work.state.index_of(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
    if work.state.layers[idx].kind != LayerKind::Group {
        return Err(EngineError::NotAllowed("the layer is not a layer group".into()));
    }
    let n = work.state.subtree_len(idx);
    if work.state.layers[idx].size.w == 0 {
        return Err(EngineError::NotAllowed("the layer group is empty".into()));
    }
    let mut merged = work.state.project_group(idx, n, true);
    merged.kind = LayerKind::Raster;
    merged.parent = work.state.layers[idx].parent;
    merged.generation = next_gen();
    let removed: Vec<Layer> = work.state.layers.drain(idx..idx + n).collect();
    for l in &removed {
        work.mark_dirty(l.doc_rect());
    }
    out.created_layers.push(merged.id);
    work.state.active = Some(merged.id);
    work.state.layers.insert(idx, merged);
    Ok(())
}
