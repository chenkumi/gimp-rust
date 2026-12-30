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
//! - 只支援 8 / 16 位元整數、像素存 sRGB 編碼值的文件(因為投影的結果要原樣存回圖層)。
//! - 群組的圖層遮罩:可以新增、顯示/停用、用筆刷在遮罩上畫(編輯目標是遮罩時);不能 Apply(群組沒有像素)、不能用
//!   填色/漸層等其他工具畫在群組遮罩上。群組範圍改變時,遮罩依文件座標對齊重新取樣,新增的範圍是白(可見)。
//! - 穿透(pass-through,`gimpoperationpassthrough.c`,行為同 REPLACE):群組沒有自己的合成,內部圖層直接與下方圖層混合。
//!   群組不透明度 100% 且沒有遮罩時,`projected` 把內容展開成同層圖層;有遮罩或不透明度不到 100% 時,結果是
//!   「下方的累加結果」與「疊上內容後的累加結果」依「不透明度 × 遮罩」逐像素內插(預乘值直接內插,與 REPLACE 的
//!   `new_alpha`/`ratio` 公式代數上相同)。可見內容全是 Normal 模式時這與隔離群組的 Normal 合成結果相同(GIMP 的
//!   `gimp_group_layer_get_effective_mode` 也在這個條件下化簡成 Normal),所以只在內容有非 Normal 的混合模式時才走內插路徑
//!   (`Layer::pass`,`composite.rs`)。內插路徑未對齊:合併向下對穿透群組直接拒絕(同 GIMP);合併可見/整平改用隔離群組(GIMP 的做法未逐項核對)。
//!   「顯示遮罩」(`show`)的群組當 Normal 隔離群組顯示遮罩的灰階(`gimp_layer_update_effective_mode`:顯示遮罩時有效模式是 Normal)。
//!   新群組的預設是影像的預設圖層模式 Normal(與 GIMP 相同,見 `Command::NewLayerGroup` 的實作)。
//! - 投影以整個群組範圍為單位快取:改動群組內的圖層,會重算整個群組(不是只重算被改的分塊)。
//! - 投影經「預乘 → 非預乘」轉換,半透明邊緣的顏色可能與逐層合成差 1 個色階。
//! - 合併向下與合併可見圖層把群組當成一個圖層(穿透群組不能合併向下);合併可見只處理最上層,沒有 `merge_active_group`。開啟為圖層在有群組時仍不可用。

use std::borrow::Cow;
use std::collections::{hash_map::DefaultHasher, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gimp_engine::command::LayerPosition;
use gimp_engine::{BlendMode, Command, CommandOutcome, DocId, EngineError, LayerId, LayerInfo, LayerKind, Point, Rect, Result, Size, TileCoord};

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

/// 群組的濾鏡都是可以直接套在累加結果上的點運算(沒有自己的混合模式)。
pub(crate) fn adjusts_backdrop(l: &Layer) -> bool {
    l.has_effects() && l.effects.iter().filter(|e| e.enabled).all(|e| e.mode.is_none() && crate::colorprocs::point_function(&e.procedure, &e.args.iter().cloned().collect()).is_some())
}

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
            let mut rect = self.layers[i + 1..i + n].iter().fold(None, |r, l| union(r, l.doc_rect()));
            // 穿透群組的調整作用到下方所有像素,範圍(遮罩跟著它)含整個畫布;只含調整的群組否則是空的。
            if self.layers[i].blend == BlendMode::PassThrough && adjusts_backdrop(&self.layers[i]) {
                rect = union(rect, Rect::new(0, 0, self.size.w, self.size.h));
            }
            let (offset, size) = rect.map_or((Point { x: 0, y: 0 }, Size { w: 0, h: 0 }), |r| (Point { x: r.x, y: r.y }, Size { w: r.w, h: r.h }));
            let g = &mut self.layers[i];
            if g.offset != offset || g.size != size {
                if g.mask.is_some() {
                    realign_mask(g, offset, size);
                }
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
        self.projected_with(true)
    }

    /// `true_pass` 為假時,有遮罩或不透明度不到 100% 的穿透群組一律當 Normal 隔離群組投影成像素(合併、整平用,
    /// 因為結果要原樣存成一個圖層)。
    pub fn projected_with(&self, true_pass: bool) -> Cow<'_, State> {
        if !self.has_groups() && !self.layers.iter().any(|l| l.has_effects()) {
            return Cow::Borrowed(self);
        }
        let mut out = self.clone();
        out.layers.clear();
        self.project_range(0, self.layers.len(), &mut out.layers, true_pass);
        Cow::Owned(out)
    }

    /// 群組裡的圖層投影成合成用的狀態(只合併群組內的圖層時用);群組本身的不透明度、模式與遮罩不算在內。
    pub(crate) fn projected_group(&self, group: gimp_engine::LayerId) -> State {
        let mut out = self.clone();
        out.layers.clear();
        if let Some(i) = self.index_of(group) {
            self.project_range(i + 1, i + self.subtree_len(i), &mut out.layers, true);
        }
        out
    }

    /// `[from, to)` 這一段同層的圖層:群組換成投影後的普通圖層;可見、不透明度 100%、沒有遮罩的穿透群組不投影,
    /// 直接把內容展開成同層的圖層(與下方圖層混合)。
    fn project_range(&self, from: usize, to: usize, out: &mut Vec<Layer>, true_pass: bool) {
        let mut i = from;
        while i < to {
            let n = self.subtree_len(i);
            let l = &self.layers[i];
            if l.kind != LayerKind::Group {
                let mut shown = l.clone();
                if let Some(e) = shown.effected.take() {
                    shown.tiles = e.tiles.clone();
                    if e.mask.is_some() {
                        shown.mask = None;
                    }
                    let r = e.grow.around(shown.doc_rect());
                    shown.offset = gimp_engine::Point { x: r.x, y: r.y };
                    shown.size = gimp_engine::Size { w: r.w, h: r.h };
                    shown.effects.clear();
                }
                out.push(shown);
            } else if l.blend == BlendMode::PassThrough && l.mask.is_none() && l.opacity >= 1.0 && !l.has_effects() {
                if l.visible {
                    self.project_range(i + 1, i + n, out, true_pass);
                }
            } else if true_pass && !self.format.is_float() && l.blend == BlendMode::PassThrough && l.mask.is_none() && adjusts_backdrop(l) {
                // 穿透群組上的調整(PSD 的調整圖層):畫完子層後直接套在累加結果上,所以下方群組外的圖層也受影響。
                if l.visible && l.opacity > 0.0 {
                    let mut children = Vec::new();
                    self.project_range(i + 1, i + n, &mut children, true_pass);
                    let mut h = DefaultHasher::new();
                    l.generation.hash(&mut h);
                    for c in &children {
                        (c.id.0, c.generation).hash(&mut h);
                    }
                    let mut layer = Layer::new(l.id, l.name.clone(), l.size).with_format(self.format, self.light());
                    layer.opacity = l.opacity;
                    layer.offset = l.offset;
                    layer.effects = l.effects.clone();
                    layer.generation = h.finish();
                    layer.pass = Some(Arc::new(children));
                    out.push(layer);
                }
            } else if true_pass && l.blend == BlendMode::PassThrough && !l.has_effects() && !l.mask.as_ref().is_some_and(|m| m.show) && self.needs_backdrop(i, n) {
                if l.visible && l.opacity > 0.0 && l.size.w > 0 && l.size.h > 0 {
                    let mut children = Vec::new();
                    self.project_range(i + 1, i + n, &mut children, true_pass);
                    let mut h = DefaultHasher::new();
                    l.generation.hash(&mut h);
                    for c in &children {
                        (c.id.0, c.generation).hash(&mut h);
                    }
                    let mut layer = Layer::new(l.id, l.name.clone(), l.size).with_format(self.format, self.light());
                    layer.opacity = l.opacity;
                    layer.offset = l.offset;
                    layer.mask = l.mask.clone();
                    layer.generation = h.finish();
                    layer.pass = Some(Arc::new(children));
                    out.push(layer);
                }
            } else {
                out.push(self.project_group(i, n, false));
            }
            i += n;
        }
    }

    /// 群組合成結果的指紋:範圍與每個後代的內容版本。
    pub(crate) fn group_key(&self, i: usize, n: usize) -> u64 {
        let g = &self.layers[i];
        let mut h = DefaultHasher::new();
        (g.offset.x, g.offset.y, g.size.w, g.size.h).hash(&mut h);
        for l in &self.layers[i + 1..i + n] {
            (l.id.0, l.generation).hash(&mut h);
        }
        h.finish()
    }

    /// 穿透群組(索引 `i`,連同後代共 `n` 格)的可見內容有沒有非 Normal 的混合模式(有的話結果取決於下方的圖層)。
    fn needs_backdrop(&self, i: usize, n: usize) -> bool {
        self.layers[i + 1..i + n].iter().any(|l| l.visible && l.opacity > 0.0 && (l.flags.clip_to_backdrop || l.flags.clip_to_layer || !matches!(l.blend, BlendMode::Normal)))
    }

    /// 群組(索引 `i`,連同後代共 `n` 格)合成後的普通圖層:保有群組的 ID 與屬性,像素是後代合成的結果。
    /// 看不見的群組(`force` 為假時)不需要像素,回傳空圖層。
    pub(crate) fn project_group(&self, i: usize, n: usize, force: bool) -> Layer {
        let g = &self.layers[i];
        let mut out = Layer::new(g.id, g.name.clone(), g.size).with_format(self.format, self.light());
        out.visible = g.visible;
        out.locked = g.locked;
        out.flags = g.flags;
        out.opacity = g.opacity;
        // 沒有資格穿透的群組(有遮罩或不透明度不到 100%)當 Normal 隔離群組合成。
        out.blend = if g.blend == BlendMode::PassThrough { BlendMode::Normal } else { g.blend };
        out.offset = g.offset;
        out.generation = g.generation;
        out.mask = g.mask.clone();
        if g.size.w == 0 || g.size.h == 0 || (!force && (!g.visible || g.opacity <= 0.0)) {
            return out;
        }
        // 群組自己的非破壞性濾鏡:套用後的像素在命令之後就算好了(`apply::refresh_effects`)。
        if let Some(e) = &g.effected {
            out.tiles = e.tiles.clone();
            if e.mask.is_some() {
                out.mask = None;
            }
            return out;
        }
        let descendants = &self.layers[i + 1..i + n];
        let key = self.group_key(i, n);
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
        let flat = crate::flatten_stored(&tmp);
        crate::imgxform::set_pixels(&mut out, g.size, &flat.data);
        let mut c = cache().lock().unwrap();
        if c.len() >= CACHE_LIMIT {
            c.clear();
        }
        c.insert(key, Arc::new(out.tiles.clone()));
        out
    }
}

/// 群組範圍改變時,讓遮罩維持在同一個文件座標上:新範圍內舊遮罩涵蓋之外的部分填白(255,可見)。
fn realign_mask(g: &mut Layer, offset: Point, size: Size) {
    let Some(old) = crate::layermask::pixels(g) else { return };
    let (nw, nh) = (size.w as usize, size.h as usize);
    let n = crate::layermask::bytes(g);
    let white: Vec<u8> = match n {
        1 => vec![255],
        2 => vec![255, 255],
        _ => 1.0f32.to_le_bytes().to_vec(),
    };
    let mut data = white.repeat(nw * nh);
    let (dx, dy) = (g.offset.x - offset.x, g.offset.y - offset.y);
    for y in 0..g.size.h as i32 {
        for x in 0..g.size.w as i32 {
            let (nx, ny) = (x + dx, y + dy);
            if nx >= 0 && ny >= 0 && (nx as usize) < nw && (ny as usize) < nh {
                let (d, s) = ((ny as usize * nw + nx as usize) * n, (y as usize * g.size.w as usize + x as usize) * n);
                data[d..d + n].copy_from_slice(&old.data[s..s + n]);
            }
        }
    }
    let m = g.mask.as_ref().map(|m| (m.show, m.edit, m.apply)).unwrap_or((false, false, true));
    g.mask = Some(crate::layermask::from_pixels(&gimp_engine::extension::PixelBuffer { size, format: old.format, data }, m, n));
}

/// 命令要改的圖層像素(群組沒有像素,這些命令對群組不適用)。
pub fn pixel_target(cmd: &Command) -> Option<LayerId> {
    match cmd {
        Command::ResizeLayer { layer, .. }
        | Command::ScaleLayer { layer, .. }
        | Command::FlipLayer { layer, .. }
        | Command::RotateLayer { layer, .. }
        | Command::AddAlphaChannel { layer, .. }
        | Command::RemoveAlphaChannel { layer, .. }
        | Command::ApplyLayerMask { layer, .. }
        | Command::ApplyFilter { layer, .. }
        | Command::Transform { layer, .. }
        | Command::Warp { layer, .. }
        | Command::Flip { layer, .. }
        | Command::FloatSelection { layer, .. }
        | Command::Copy { layer, .. }
        | Command::Fill { layer, .. }
        | Command::StrokeSelection { layer, .. }
        | Command::FillPath { layer, .. }
        | Command::DrawShape { layer, new_layer: None, .. }
        | Command::StrokePath { layer, .. }
        | Command::StrokeWithBrush { layer, .. }
        | Command::BucketFill { layer, .. }
        | Command::PatternFill { layer, .. }
        | Command::SetText { layer, .. }
        | Command::SetVectorLayer { layer, .. }
        | Command::Gradient { layer, .. }
        | Command::StrokeBegin { layer, .. }
        | Command::CloneBegin { layer, .. }
        | Command::RetouchBegin { layer, .. }
        | Command::AirbrushBegin { layer, .. }
        | Command::AntiEraseBegin { layer, .. } | Command::InkBegin { layer, .. } => Some(*layer),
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
    if let Some(t) = target.and_then(|t| work.state.index_of(t))
        && (idx..idx + n).contains(&t) {
            return Err(EngineError::NotAllowed("a layer cannot be moved relative to itself or into its own group".into()));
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
