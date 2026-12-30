//! 文件狀態:圖層 + 稀疏分塊儲存。
//!
//! `State` 的 `clone()` 很便宜:分塊以 `Arc<[u8]>` 共享,只有被寫入的分塊才會複製(Copy-on-Write)。
//! Undo 因此只需要保留每一步之後的 `Arc<State>`,共享沒變動的分塊。

use std::collections::HashMap;
use std::sync::Arc;

use crate::selection::Selection;
use gimp_engine::model::DocumentInfo;
use gimp_engine::{
    BlendMode, BlendSpace, ColorSpace, DocId, EffectInfo, HistoryId, LayerId, LayerInfo, LayerKind, PixelFormat,
    Point, Rect, Revision, Size, TileCoord,
};

/// 儲存分塊邊長。**實作細節**:公開 API 只透過 `ImageAccess::tile_size()` 回報它。
pub const STORE_TILE: u32 = 256;

/// 儲存每像素的位元組數:8 位元是 RGBA8 的 4,16 位元是 4 個小端 `u16` 的 8,32 位元浮點是 4 個小端 `f32` 的 16。
/// 不等於 `PixelFormat::bytes_per_pixel()`:灰階文件也存 RGBA(R = G = B)。
pub const fn storage_bpp(format: PixelFormat) -> usize {
    match format.precision {
        gimp_engine::Precision::U8 => 4,
        gimp_engine::Precision::U16 => 8,
        _ => 16,
    }
}

/// RGBA8(非預乘),`STORE_TILE`² 像素,邊緣分塊也是滿格(超出圖層範圍的部分保持全 0)。
pub type TileData = Arc<[u8]>;

/// 圖層內容的世代號(generation)。每次可變存取(`State::layer_mut`)都換一個全域唯一的新值;
/// 複製圖層(歷史狀態共享)保留原值,所以「同一個 (id, generation)」永遠代表同樣的內容。合成前綴快取靠它判斷有效性。
static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub fn next_gen() -> u64 {
    GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// 浮動選取從哪裡來,取消時用來還原(分塊以 `Arc` 共享,所以保留很便宜)。
pub struct FloatOrigin {
    /// 剪下之前附著圖層的分塊。
    pub tiles: HashMap<TileCoord, TileData>,
    /// 剪下之後附著圖層的世代號;之後被改過就不能整個還原。
    pub target_gen: u64,
    /// 剪下之前的選取。
    pub selection: Option<Arc<Selection>>,
    /// 剪下的範圍(文件座標)。
    pub area: Rect,
}

/// 文字或連結圖層點陣化前的樣子。
pub struct Rasterized {
    pub kind: gimp_engine::LayerKind,
    pub text: Option<Arc<gimp_engine::TextParams>>,
    pub link: Option<Arc<Link>>,
    /// 點陣化當時的大小(連結圖層的 `rendered` 是照它排的)。
    pub size: Size,
}

#[derive(Clone)]
pub struct Layer {
    pub id: LayerId,
    pub generation: u64,
    pub name: String,
    pub kind: LayerKind,
    pub visible: bool,
    pub locked: bool,
    pub flags: gimp_engine::LayerFlags,
    pub opacity: f32,
    pub blend: BlendMode,
    pub offset: Point,
    pub size: Size,
    /// 有 Alpha 色版;沒有時所有像素的 Alpha 都是不透明(見 `LayerInfo::has_alpha`)。
    pub has_alpha: bool,
    /// 每像素的儲存位元組數(`storage_bpp`);分塊的長度是 `STORE_TILE`² × 它。
    pub bpp: usize,
    /// 像素存線性值(線性精度,`Light::Raw`);否則存 sRGB 編碼值。
    pub raw: bool,
    /// 稀疏:沒寫過的分塊不存在,視為全透明。
    pub tiles: HashMap<TileCoord, TileData>,
    pub effects: Vec<EffectInfo>,
    /// 效果堆疊套在像素上的結果(`apply::refresh_effects`);`tiles` 永遠是沒套效果的原始像素。
    pub effected: Option<Arc<Effected>>,
    /// 浮動選取:附著的圖層。`Some` 的圖層就是浮動圖層(同時最多一個)。
    pub floating_of: Option<LayerId>,
    pub float_origin: Option<Arc<FloatOrigin>>,
    /// 圖層遮罩(見 `layermask.rs`)。
    pub mask: Option<LayerMask>,
    /// 文字圖層的內容(`kind == Text`),見 `text.rs`。
    pub text: Option<Arc<gimp_engine::TextParams>>,
    /// 向量圖層的內容(`kind == Vector`),見 `vector.rs`。
    pub vector: Option<Arc<crate::vector::Vector>>,
    /// 連結圖層的來源。
    pub link: Option<Arc<Link>>,
    /// 點陣化前的內容(Revert Rasterize 用)。
    pub rasterized: Option<Arc<Rasterized>>,
    /// 所在的群組(`kind == Group` 的圖層)。`State.layers` 是依樹狀前序攤平的清單:群組後面緊接著它的所有後代,見 `group.rs`。
    pub parent: Option<LayerId>,
    /// 只出現在 `projected()` 的結果裡:要和下方圖層一起合成的穿透群組內容(由上到下)。合成時先存下群組下方的累加結果,
    /// 疊完內容後依「不透明度 × 遮罩」在兩者之間內插(`gimp:pass-through`,見 `group.rs` 檔頭)。
    pub pass: Option<Arc<Vec<Layer>>>,
}

/// 連結圖層的來源檔,與從它算出的分塊(共享 `Arc`,沒改過就不佔額外記憶體)。
#[derive(Clone)]
pub struct Link {
    pub path: std::path::PathBuf,
    pub rendered: HashMap<TileCoord, TileData>,
    /// 來源影像的大小。
    pub source: Size,
    /// 累積的變換(見 `linked.rs`)。
    pub transform: Option<(crate::transform::Matrix, gimp_engine::Interpolation)>,
    /// 智慧型物件的內嵌來源;外部檔案的連結圖層沒有,`path` 對內嵌的只是檔名。
    pub embedded: Option<Arc<crate::smart::Embedded>>,
}

impl Link {
    pub fn modified(&self, tiles: &HashMap<TileCoord, TileData>) -> bool {
        tiles.len() != self.rendered.len() || tiles.iter().any(|(k, t)| !self.rendered.get(k).is_some_and(|r| Arc::ptr_eq(r, t)))
    }
}

/// 效果堆疊的輸出分塊,與算出它時圖層的世代號。
pub struct Effected {
    pub from: u64,
    pub tiles: HashMap<TileCoord, TileData>,
    /// 算出 `tiles` 時的原始分塊(共享 `Arc`)、效果與位置:只有部分分塊變了時,據此只重算那些分塊。
    pub source: HashMap<TileCoord, TileData>,
    pub effects: Vec<EffectInfo>,
    pub area: Rect,
    /// 不裁切的濾鏡往圖層外長出的範圍:`tiles` 以(圖層左上角 − (left, top))為原點。
    pub grow: Pad,
    /// `tiles` 是先套過圖層遮罩算出來的(`LayerFlags::mask_before_effects`):合成時不可再套一次遮罩。
    /// 存當時的遮罩分塊,用來判斷遮罩是否改過。
    pub mask: Option<HashMap<TileCoord, TileData>>,
}

/// 緩衝區四邊各比圖層大多少像素。
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Pad {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Pad {
    /// 圖層矩形往外長之後的矩形。
    pub fn around(self, r: Rect) -> Rect {
        Rect::new(r.x - self.left as i32, r.y - self.top as i32, r.w + self.left + self.right, r.h + self.top + self.bottom)
    }
}

impl Layer {
    pub fn has_effects(&self) -> bool {
        self.effects.iter().any(|e| e.enabled)
    }
}

/// 圖層遮罩:8 位元灰階,稀疏分塊(沒配置的分塊 = 0)。
#[derive(Clone)]
pub struct LayerMask {
    pub tiles: HashMap<TileCoord, TileData>,
    /// 顯示遮罩本身而不是圖層(`gimp_layer_set_show_mask`)。
    pub show: bool,
    /// 遮罩有作用(`gimp_layer_set_apply_mask`;false = 停用)。
    pub apply: bool,
    /// 編輯目標是遮罩而不是圖層(`gimp_layer_set_edit_mask`)。
    pub edit: bool,
    /// 「Paste Into Selection」的裁切:遮罩由這個選取(文件座標)在圖層目前位置取樣而得,附帶取樣時的圖層位移;
    /// 圖層移動後重算(`layermask::reclip`),裁切範圍因此留在原處。這種遮罩不是使用者的圖層遮罩,介面不顯示。
    pub clip: Option<(Arc<crate::selection::Selection>, Point)>,
    /// 遮罩跟著路徑(`layermask::sync_vector`)。
    pub vector: Option<crate::layermask::VectorLink>,
}

#[derive(Clone)]
pub struct State {
    pub name: String,
    /// 索引色影像的色表(`indexed.rs`)。
    pub colormap: Option<Arc<crate::indexed::Colormap>>,
    pub size: Size,
    pub format: PixelFormat,
    pub color_space: ColorSpace,
    /// 嵌入的 ICC 描述檔(只保留,不轉換)。
    pub icc_profile: Option<Arc<Vec<u8>>>,
    /// 「Use sRGB Profile」暫時收起的描述檔(GIMP 的 hidden profile,不寫進檔案)。
    pub hidden_profile: Option<Arc<Vec<u8>>>,
    pub blend_space: BlendSpace,
    /// 由上到下。
    pub layers: Vec<Layer>,
    /// 自訂通道(`channel.rs`),依建立順序;Undo 快照以 `Arc` 共享遮罩。
    pub channels: Vec<crate::channel::Channel>,
    /// 編輯目標是通道時它的 ID(筆刷與填色畫在它上面);`None` = 編輯目標是圖層。
    pub active_channel: Option<gimp_engine::ChannelId>,
    /// Quick Mask 開著,與它標記被選取的區域(`GimpImage` 的 `quick_mask_state` / `quick_mask_inverted`)。
    pub quick_mask: bool,
    pub quick_mask_color: gimp_engine::Rgba,
    pub quick_mask_inverted: bool,
    /// 路徑(`path.rs`),依建立順序;`active_path` 是路徑工具編輯的那一條。
    pub paths: Vec<gimp_engine::PathInfo>,
    pub active_path: Option<gimp_engine::PathId>,
    /// 取樣點(`gimp_image_add_sample_point_at_pos`),依建立順序。
    pub sample_points: Vec<gimp_engine::SamplePoint>,
    pub active: Option<LayerId>,
    /// `None` = 沒有選取(寫入不受限)。Undo 快照以 `Arc` 共享遮罩。
    pub selection: Option<Arc<Selection>>,
    /// 參考線;Undo 快照跟著狀態一起複製(很小)。
    pub guides: Vec<gimp_engine::Guide>,
    pub grid: gimp_engine::Grid,
    pub resolution: gimp_engine::Resolution,
    pub unit: gimp_engine::Unit,
    pub comment: String,
    /// 開檔時保留、存檔時原樣寫回的資料(XCF 不認得的影像 parasite,GIMP 的 metadata 也在裡面)。
    pub extra: std::sync::Arc<Vec<gimp_engine::extension::ExtraBlock>>,
}

/// 取得分塊的可寫切片;分塊被別的歷史狀態共享時才會複製。
pub fn tile_mut(tile: &mut TileData) -> &mut [u8] {
    if Arc::get_mut(tile).is_none() {
        *tile = Arc::from(&tile[..]);
    }
    Arc::get_mut(tile).expect("unique after copy")
}

pub fn zero_tile(bpp: usize) -> TileData {
    Arc::from(vec![0u8; (STORE_TILE * STORE_TILE) as usize * bpp])
}

impl Layer {
    /// Identical full tiles share their backing bytes until the first write.
    pub fn fill_solid(&mut self, pixel: &[u8], pad_edges: bool) {
        let side = STORE_TILE as usize;
        let row = pixel.repeat(side);
        let full: TileData = row.repeat(side).into();
        let mut edges = HashMap::new();
        for coord in Self::coords_in(self.local_rect()) {
            let w = (self.size.w - coord.tx as u32 * STORE_TILE).min(STORE_TILE) as usize;
            let h = (self.size.h - coord.ty as u32 * STORE_TILE).min(STORE_TILE) as usize;
            let tile = if pad_edges || (w == side && h == side) {
                &full
            } else {
                edges.entry((w, h)).or_insert_with(|| {
                    let mut bytes = vec![0; full.len()];
                    for line in bytes.chunks_exact_mut(row.len()).take(h) {
                        let len = w * pixel.len();
                        line[..len].copy_from_slice(&row[..len]);
                    }
                    TileData::from(bytes)
                })
            };
            self.tiles.insert(coord, tile.clone());
        }
    }

    pub fn new(id: LayerId, name: String, size: Size) -> Self {
        Self {
            id,
            generation: next_gen(),
            name,
            kind: LayerKind::Raster,
            visible: true,
            locked: false,
            flags: Default::default(),
            opacity: 1.0,
            blend: BlendMode::Normal,
            offset: Point { x: 0, y: 0 },
            size,
            has_alpha: true,
            bpp: 4,
            raw: false,
            tiles: HashMap::new(),
            effects: Vec::new(),
            effected: None,
            floating_of: None,
            float_origin: None,
            mask: None,
            text: None,
            vector: None,
            link: None,
            rasterized: None,
            parent: None,
            pass: None,
        }
    }

    /// 依文件格式與儲存方式設定儲存位元組數與編碼(新圖層一律先是 8 位元的 sRGB 編碼)。
    pub fn with_format(mut self, format: PixelFormat, light: crate::linear::Light) -> Self {
        self.bpp = storage_bpp(format);
        self.raw = light.raw();
        self
    }

    /// 圖層在**圖層座標**下的範圍(左上為原點)。
    pub fn local_rect(&self) -> Rect {
        Rect::new(0, 0, self.size.w, self.size.h)
    }

    /// 圖層在**文件座標**下的範圍。
    pub fn doc_rect(&self) -> Rect {
        Rect::new(self.offset.x, self.offset.y, self.size.w, self.size.h)
    }

    pub fn tile_rect(coord: TileCoord) -> Rect {
        Rect::new(coord.tx * STORE_TILE as i32, coord.ty * STORE_TILE as i32, STORE_TILE, STORE_TILE)
    }

    /// 與 `rect`(圖層座標)相交的所有分塊座標。
    pub fn coords_in(rect: Rect) -> impl Iterator<Item = TileCoord> {
        let t = STORE_TILE as i32;
        let (x1, y1) = (rect.x + rect.w as i32, rect.y + rect.h as i32);
        let (tx0, ty0) = (rect.x.div_euclid(t), rect.y.div_euclid(t));
        let (tx1, ty1) = ((x1 - 1).div_euclid(t), (y1 - 1).div_euclid(t));
        let empty = rect.is_empty();
        (ty0..=ty1)
            .flat_map(move |ty| (tx0..=tx1).map(move |tx| TileCoord { tx, ty }))
            .filter(move |_| !empty)
    }

    /// 取得(必要時建立)可寫的分塊。
    pub fn tile_for_write(&mut self, coord: TileCoord) -> &mut [u8] {
        let bpp = self.bpp;
        let t = self.tiles.entry(coord).or_insert_with(|| zero_tile(bpp));
        tile_mut(t)
    }

    pub fn info(&self) -> LayerInfo {
        LayerInfo {
            id: self.id,
            name: self.name.clone(),
            kind: self.kind.clone(),
            visible: self.visible,
            locked: self.locked,
            flags: self.flags,
            opacity: self.opacity,
            blend: self.blend,
            offset: self.offset,
            size: self.size,
            has_alpha: self.has_alpha,
            has_mask: self.mask.as_ref().is_some_and(|m| m.clip.is_none()),
            mask_show: self.mask.as_ref().is_some_and(|m| m.show),
            mask_edit: self.mask.as_ref().is_some_and(|m| m.edit),
            mask_apply: self.mask.as_ref().is_none_or(|m| m.apply),
            vector_mask: self.mask.as_ref().and_then(|m| m.vector.as_ref()).map(|v| (v.path, v.feather)),
            effects: self.effects.clone(),
            floating: self.floating_of.is_some(),
            children: Vec::new(),
            text: self.text.clone(),
            vector: self.vector.as_ref().map(|v| v.params.clone()),
            link: self.link.as_ref().map(|k| gimp_engine::LinkInfo {
                path: k.path.clone(),
                modified: k.modified(&self.tiles),
                embedded: k.embedded.is_some(),
                source: k.source,
                // XCF 要的是放到目前位置的矩陣。
                transform: k.transform.map(|(_, i)| (crate::linked::placed(k, self.offset), i)),
            }),
        }
    }
}

impl State {
    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    /// 可變存取視為內容可能改變,所以換新世代號。
    pub fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        let l = self.layers.iter_mut().find(|l| l.id == id)?;
        l.generation = next_gen();
        Some(l)
    }

    /// 合成的空間與像素的儲存方式(見 `linear::Light`)。
    pub fn light(&self) -> crate::linear::Light {
        // 浮點文件在記憶體裡永遠存線性值(`float_storage_is_encoded` 的文件只在進出檔案與描述檔轉換的邊界才編碼)。
        if self.format.is_float() {
            return crate::linear::Light::Raw;
        }
        crate::linear::Light::of(self.blend_space, self.color_space.transfer)
    }

    /// 浮點文件的傳遞函數是非線性的(XCF 的 `*_NON_LINEAR` 精度):檔案裡與描述檔轉換時看到的是 sRGB 編碼值,
    /// 記憶體裡的運算(合成、筆刷、濾鏡)仍用線性值,所以只在邊界轉換。
    pub fn float_storage_is_encoded(&self) -> bool {
        self.format.is_float() && self.color_space.transfer != gimp_engine::TransferFunction::Linear
    }

    pub fn index_of(&self, id: LayerId) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    pub fn info(&self, id: DocId, revision: Revision, history: HistoryId, saved: Option<HistoryId>) -> DocumentInfo {
        DocumentInfo {
            colormap: self.colormap.as_ref().map(|m| m.colors.clone()),
            id,
            name: self.name.clone(),
            size: self.size,
            format: self.format,
            color_space: self.color_space,
            icc_profile: self.icc_profile.clone(),
            has_hidden_profile: self.hidden_profile.is_some(),
            simulation: Default::default(),
            blend_space: self.blend_space,
            layers: self.layer_tree(),
            channels: self.channels.iter().map(crate::channel::Channel::info).collect(),
            active_channel: self.active_channel,
            quick_mask: self.quick_mask,
            quick_mask_inverted: self.quick_mask_inverted,
            paths: self.paths.clone(),
            active_path: self.active_path,
            sample_points: self.sample_points.clone(),
            active_layer: self.active,
            selection_bounds: self.selection.as_ref().map(|s| s.bounds()),
            revision,
            history,
            saved_history: saved,
            guides: self.guides.clone(),
            grid: self.grid,
            resolution: self.resolution,
            unit: self.unit,
            comment: self.comment.clone(),
        }
    }

    /// 已配置的分塊總數(測試與基準用,證明稀疏儲存確實只配置寫過的部分)。
    pub fn allocated_tiles(&self) -> usize {
        self.layers.iter().flat_map(|l| l.tiles.values()).map(|tile| tile.as_ptr()).collect::<std::collections::HashSet<_>>().len()
    }
}

#[cfg(test)]
mod solid_tests {
    use super::*;

    #[test]
    fn solid_tiles_share_until_written_and_preserve_edge_padding() {
        let mut layer = Layer::new(LayerId(1), String::new(), Size { w: STORE_TILE * 2 + 1, h: STORE_TILE });
        let key = |tx| TileCoord { tx, ty: 0 };
        layer.fill_solid(&[7; 4], false);
        assert!(Arc::ptr_eq(&layer.tiles[&key(0)], &layer.tiles[&key(1)]));
        assert_eq!(&layer.tiles[&key(2)][..8], &[7, 7, 7, 7, 0, 0, 0, 0]);
        layer.tile_for_write(key(0))[0] = 42;
        assert_eq!(layer.tiles[&key(1)][0], 7);
        layer.fill_solid(&[9; 4], true);
        assert!(Arc::ptr_eq(&layer.tiles[&key(0)], &layer.tiles[&key(2)]));
    }
}
