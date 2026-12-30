//! 把 `Command` 套用到工作副本(`Work`)。交易提交前,所有修改都只發生在這裡。


use gimp_engine::command::PaintMode;
use crate::layermask;
use crate::linear::Light;
use crate::linear;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gimp_engine::command::{BrushSettings, LayerPosition, SelectionShape, StrokeSample};
use gimp_engine::extension::{LayerEntry, PixelBuffer, PixelTile, ProcedureContext};
use gimp_engine::{
    Command, CommandOutcome, DocId, EngineError, Guide, GuideId, GuideStyle, ImageAccess, LayerId, LayerKind, Orientation, PixelFormat, Point, ProcedureCall,
    ProcedureRegistry, Rect, Result, Rgba, Size, TileCoord, Value,
};

use std::collections::HashMap;
use crate::brush::{coords_direction, BrushLibrary, BrushMask, BrushPipe, BrushSource, MaskU8, PipeCoords, PipeState, StampBrush};
use crate::interpolate::{BrushAxes, Interpolator};
use crate::selection::{blend_px, blend_tile, FlatPixels, LayerPixels, Selection};
use crate::state::{tile_mut, Layer, Pad, State, TileData, STORE_TILE};

/// 一筆進行中的筆劃。
struct Stroke {
    /// *Emulate brush dynamics*:速度依走過的距離除以這個長度(整條筆劃)。
    velocity_over: Option<f32>,
    layer: LayerId,
    /// 編輯目標是通道:筆劃畫在它的替身圖層上(`channel::stand_in`),寫回通道而不是圖層遮罩。
    channel: Option<gimp_engine::ChannelId>,
    /// 編輯目標是圖層遮罩:筆劃畫在遮罩的替身圖層上(見 `layermask::both`),每個 segment 之後把動到的分塊寫回遮罩。
    stand_in: Option<Layer>,
    brush: BrushSettings,
    /// 筆刷遮罩的來源(`BrushSettings::brush` 的名稱在落筆時解析,中途換筆刷不影響這一筆)。
    source: BrushSource,
    /// 取點狀態(`None` = 還沒蓋第一個印章);跨 segment 保持間距連續。
    interp: Option<Interpolator>,
    /// 上一個指標位置的狀態(印章的壓力、速度等在兩個位置之間線性內插)。
    motion: Option<crate::dynamics::Motion>,
    /// 這一筆碰過的儲存分塊。
    tiles: HashMap<TileCoord, StrokeTile>,
    /// 目前大小的筆刷遮罩與子像素快取(大小隨壓力變,變了才重算)。
    /// 每個對稱筆畫(原筆畫、水平、垂直、中心)各一份,因為各自有自己的翻轉 / 旋轉。
    stamps: Vec<Option<((f32, f32, f32, f32), StampBrush)>>,
    /// 仿製 / 修復的來源;`None` = 一般筆刷。
    clone: Option<Arc<crate::clone::Sampler>>,
    /// 塗抹 / 模糊 / 加深之類的效果;`None` = 一般筆刷。
    retouch: Option<crate::retouch::Retouch>,
    /// MyPaint 畫筆;有它時不蓋筆刷印章。
    mypaint: Option<Box<crate::mypaint::MyStroke>>,
    /// 墨水筆;有它時不蓋筆刷印章。
    ink: Option<crate::ink::Ink>,
    /// 噴槍的流量(每個印章覆蓋率的倍數);一般筆刷是 1。
    flow: f32,
    /// Anti erase:`brush.erase` 成立時把 Alpha 加回來而不是擦掉。
    anti: bool,
    /// 最後一個指標事件,`StrokeStamp` 用。
    last_sample: Option<StrokeSample>,
    /// 筆刷管線:管線本身、選取狀態與上一個指標座標(算方向用)。`source` 是管線的代表筆刷(縮放比與軸取自它),
    /// 實際蓋印章的是 `state.current` 那一支。
    pipe: Option<(Arc<BrushPipe>, PipeState, Option<PipeCoords>)>,
    /// Expand layers:下筆時圖層先放大到涵蓋畫布,收筆時裁到這裡記的範圍。
    expand: Option<Expanding>,
}

/// 擴展中的圖層:原本的範圍、照 `gimp_paint_core_expand_drawable` 隨印章長大的範圍(文件座標)。
struct Expanding {
    original: Rect,
    wanted: Rect,
    canvas: Rect,
    rule: gimp_engine::command::Expand,
}

impl Expanding {
    /// 印章的外框(文件座標)超出 `wanted` 的那一側多長「超出量 + amount」,但不超過畫布。
    fn dab(&mut self, x1: i32, y1: i32, x2: i32, y2: i32) {
        let amount = self.rule.amount as i32;
        let w = self.wanted;
        let (mut left, mut top, mut right, mut bottom) = (w.x, w.y, w.x + w.w as i32, w.y + w.h as i32);
        // 整個印章在畫布外就不擴展。
        let c = self.canvas;
        if x2 < c.x || y2 < c.y || x1 > c.x + c.w as i32 || y1 > c.y + c.h as i32 {
            return;
        }
        if x1 < left && left > c.x {
            left = (x1 - amount).max(c.x);
        }
        if y1 < top && top > c.y {
            top = (y1 - amount).max(c.y);
        }
        if x2 > right && right < c.x + c.w as i32 {
            right = (x2 + amount).min(c.x + c.w as i32);
        }
        if y2 > bottom && bottom < c.y + c.h as i32 {
            bottom = (y2 + amount).min(c.y + c.h as i32);
        }
        self.wanted = Rect::new(left, top, (right - left) as u32, (bottom - top) as u32);
    }
}

/// 把圖層(與遮罩)換到文件座標的 `rect`;新增區域透明(沒有 Alpha 的圖層填背景色),
/// 遮罩新增區域依 `mask_white`。
fn resize_to(work: &mut Work, doc: DocId, layer: LayerId, rect: Rect, mask_white: bool) -> Result<()> {
    let l = work.state.layer(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
    let before = l.doc_rect();
    if before == rect {
        return Ok(());
    }
    let fill = (!l.has_alpha).then(|| color_px(work.state.format, work.state.light(), Rgba { a: 1.0, ..work.background }));
    // 保留區(舊圖層座標)與舊範圍在新圖層裡的位置。
    let keep = Rect::new(rect.x - before.x, rect.y - before.y, rect.w, rect.h);
    let old = Rect::new(-keep.x, -keep.y, before.w, before.h);
    let l = work.state.layer_mut(layer).expect("checked above");
    layermask::both(l, |lay, is_mask| {
        crate::crop::resize_layer(lay, keep);
        if is_mask && mask_white {
            let white = vec![255u8; lay.bpp];
            crate::crop::fill_outside(lay, old, &white);
        }
        Ok(())
    })?;
    l.offset = gimp_engine::Point { x: rect.x, y: rect.y };
    if let Some(px) = fill {
        crate::crop::make_opaque(l, &px);
    }
    work.mark_dirty(before);
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(())
}

/// 整筆累積的覆蓋率往 `cap` 靠近;已超過的不退回。
fn accumulate(before: f32, cov: f32, cap: f32) -> f32 {
    if before < cap { before + (cap - before) * cov } else { before }
}

/// 一筆進行中、一個儲存分塊的狀態(GIMP `GIMP_PAINT_CONSTANT`:`gimppaintcore.c` 的 `gimp_paint_core_paste`)。
pub(crate) struct StrokeTile {
    /// 下筆前的像素(`None` = 全透明)。
    pub original: Option<TileData>,
    /// 累積的覆蓋率(0..=65535),`m += (1 − m) × 印章覆蓋率`(`gimp-gegl-loops.cc` 的
    /// `gimp_gegl_combine_mask_weird`,沒有筆刷動態時 `paint_opacity` = 1)。
    pub mask: Vec<u16>,
}

/// 交易的工作副本。`state` 是可變的整份狀態(分塊以 `Arc` 共享,所以複製很便宜)。
pub struct Work {
    pub state: State,
    pub dirty: Option<Rect>,
    pub structure_changed: bool,
    /// 自上次發布即時預覽以來新增的髒區域與結構變動(預覽只需要增量)。
    pub delta: Option<Rect>,
    pub structure_delta: bool,
    /// 選取遮罩被改了(提交時要發 `SelectionChanged`,即使沒有像素變動也要建立歷史步驟)。
    pub selection_changed: bool,
    /// 交易裡選過作用中圖層 / 做過其他事:只選圖層不是一個復原步驟(GIMP 也不是)。
    pub activated: bool,
    pub edited: bool,
    /// 畫布大小變了(裁切):提交時快取整個丟掉。
    pub resized: bool,
    /// 這個交易裁切了影像(新畫布在舊座標下的矩形):提交時鏡射軸跟著搬移。
    pub cropped: Option<Rect>,
    /// 這個交易翻轉或旋轉了影像(變換與變換前的尺寸):提交時鏡射軸跟著變換。
    pub xform: Option<(crate::imgxform::ImageOp, Size)>,
    /// 影像縮放的新舊尺寸(鏡射對稱軸跟著縮放)。
    pub scaled: Option<(Size, Size)>,
    /// 任意角度旋轉影像:矩陣與新舊尺寸,提交時鏡射參考線跟著轉。
    pub turned: Option<([f64; 6], Size, Size)>,
    /// 引擎的背景色(`MemEngine::set_background`),交易開始時取得。
    pub background: Rgba,
    stroke: Option<Stroke>,
    /// 索引色影像裡已經對回色表的分塊;分塊被改寫時(寫時複製)指標會不同。
    snapped: HashMap<(LayerId, TileCoord), TileData>,
    pub next_layer_id: Arc<AtomicU64>,
}

pub struct Env<'a> {
    pub doc: DocId,
    pub registry: &'a ProcedureRegistry,
    pub brushes: &'a BrushLibrary,
    pub is_cancelled: &'a (dyn Fn() -> bool + Sync),
    pub progress: &'a (dyn Fn(f32, &str) + Sync),
    /// 啟用中的分量(R、G、B、A)。
    pub active: [bool; 4],
}

pub fn union(a: Option<Rect>, b: impl Into<Option<Rect>>) -> Option<Rect> {
    let Some(b) = b.into() else { return a };
    if b.is_empty() {
        return a;
    }
    Some(match a {
        None => b,
        Some(a) => {
            let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
            let (x1, y1) = ((a.x + a.w as i32).max(b.x + b.w as i32), (a.y + a.h as i32).max(b.y + b.h as i32));
            Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
        }
    })
}

/// `gimp_image_set_colormap_entry` / `add_colormap_entry` / `delete_colormap_entry`。
///
/// 未對齊:這裡的像素存顏色而不是索引,所以色表裡有兩個相同的色時分不出哪個像素用哪一個(改色會一起改,
/// 刪掉其中一個不算「使用中」)。
fn edit_colormap(work: &mut Work, change: gimp_engine::command::ColormapChange) -> Result<(), EngineError> {
    use gimp_engine::command::ColormapChange;
    let Some(map) = work.state.colormap.clone() else { return Err(EngineError::NotAllowed("the image is not indexed".into())) };
    let mut colors = map.colors.clone();
    let missing = || EngineError::NotAllowed("there is no such colormap entry".into());
    let opaque = |p: &[u8], c: [u8; 3]| p[3] != 0 && p[..3] == c;
    match change {
        ColormapChange::Add(color) => {
            if colors.len() >= 256 {
                return Err(EngineError::NotAllowed("the colormap is full".into()));
            }
            colors.push(color);
        }
        ColormapChange::Delete(index) => {
            let old = *colors.get(index).ok_or_else(missing)?;
            if colors.len() == 1 {
                return Err(EngineError::NotAllowed("the last colormap entry cannot be deleted".into()));
            }
            colors.remove(index);
            let used = !colors.contains(&old) && work.state.layers.iter().filter(|l| l.kind != LayerKind::Group).any(|l| l.tiles.values().any(|t| t.chunks_exact(4).any(|p| opaque(p, old))));
            if used {
                return Err(EngineError::NotAllowed("this color is used by the image".into()));
            }
        }
        ColormapChange::Reorder(order) => {
            let mut sorted = order.clone();
            sorted.sort_unstable();
            if !sorted.into_iter().eq(0..colors.len()) {
                return Err(EngineError::NotAllowed("the new order must list every colormap entry once".into()));
            }
            colors = order.iter().map(|&i| map.colors[i]).collect();
        }
        ColormapChange::Replace(new) => {
            if new.is_empty() || new.len() > 256 {
                return Err(EngineError::NotAllowed("a colormap needs 1 to 256 colors".into()));
            }
            // 像素存的是顏色:依它在舊色表的位置換成新色;新色表沒有那個位置就拒絕。
            let moves: std::collections::HashMap<[u8; 3], Option<[u8; 3]>> = colors.iter().enumerate().rev().map(|(i, &c)| (c, new.get(i).copied())).collect();
            for layer in work.state.layers.iter_mut().filter(|l| l.kind != LayerKind::Group) {
                for tile in layer.tiles.values_mut() {
                    for p in tile_mut(tile).chunks_exact_mut(4).filter(|p| p[3] != 0) {
                        match moves.get(&[p[0], p[1], p[2]]) {
                            Some(Some(c)) => p[..3].copy_from_slice(c),
                            Some(None) => return Err(EngineError::NotAllowed("the palette has fewer colors than the image uses".into())),
                            None => {}
                        }
                    }
                }
            }
            colors = new;
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
        }
        ColormapChange::Set { index, color } => {
            let old = std::mem::replace(colors.get_mut(index).ok_or_else(missing)?, color);
            if old != color {
                for layer in work.state.layers.iter_mut().filter(|l| l.kind != LayerKind::Group) {
                    for tile in layer.tiles.values_mut().filter(|t| t.chunks_exact(4).any(|p| opaque(p, old))) {
                        for p in tile_mut(tile).chunks_exact_mut(4).filter(|p| opaque(p, old)) {
                            p[..3].copy_from_slice(&color);
                        }
                    }
                }
                let size = work.state.size;
                work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            }
        }
    }
    work.state.colormap = Some(crate::indexed::Colormap::new(colors));
    work.mark_structure();
    Ok(())
}

impl Work {
    pub fn new(state: State, next_layer_id: Arc<AtomicU64>) -> Self {
        // 交易開始時的分塊本來就在色表上。
        let snapped = match state.colormap {
            Some(_) => state.layers.iter().flat_map(|l| l.tiles.iter().map(|(&c, t)| ((l.id, c), t.clone()))).collect(),
            None => HashMap::new(),
        };
        Self { snapped, state, dirty: None, structure_changed: false, delta: None, structure_delta: false, selection_changed: false, activated: false, edited: false, resized: false, cropped: None, xform: None, scaled: None, turned: None, background: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, stroke: None, next_layer_id }
    }

    /// 索引色影像:把改過的分塊對回色表(群組的像素是投影,不動)。
    pub fn enforce_colormap(&mut self) {
        let Some(map) = self.state.colormap.clone() else { return };
        for layer in self.state.layers.iter_mut().filter(|l| l.kind != LayerKind::Group) {
            for (&coord, tile) in layer.tiles.iter_mut() {
                let key = (layer.id, coord);
                if self.snapped.get(&key).is_some_and(|t| Arc::ptr_eq(t, tile)) {
                    continue;
                }
                map.snap(tile_mut(tile));
                self.snapped.insert(key, tile.clone());
            }
        }
    }

    pub fn mark_structure(&mut self) {
        self.structure_changed = true;
        self.structure_delta = true;
    }

    pub fn mark_dirty(&mut self, doc_rect: Rect) {
        self.dirty = union(self.dirty, doc_rect);
        self.delta = union(self.delta, doc_rect);
    }

    pub fn new_layer_id(&self) -> LayerId {
        LayerId(self.next_layer_id.fetch_add(1, Ordering::Relaxed))
    }

    fn layer(&self, id: LayerId, doc: DocId) -> Result<&Layer> {
        self.state.layer(id).ok_or(EngineError::LayerNotFound(doc, id))
    }

    pub(crate) fn insert_at(&mut self, layer: Layer, at: LayerPosition, doc: DocId) -> Result<()> {
        let (idx, parent) = self.state.slot_for(at, doc)?;
        let mut layer = layer;
        layer.parent = parent;
        self.state.layers.insert(idx, layer);
        Ok(())
    }
}

/// 參考線的識別碼(跨文件不重複)。
static NEXT_GUIDE: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_effect_id() -> gimp_engine::EffectId {
    static NEXT_EFFECT: AtomicU64 = AtomicU64::new(1);
    gimp_engine::EffectId(NEXT_EFFECT.fetch_add(1, Ordering::Relaxed))
}

pub fn next_guide_id() -> GuideId {
    GuideId(NEXT_GUIDE.fetch_add(1, Ordering::Relaxed))
}

fn no_guide(id: GuideId) -> EngineError {
    EngineError::InvalidArgument { name: "guide".into(), reason: format!("no guide {}", id.0) }
}

/// 灰階文件裡的顏色:亮度(`gimp_image_convert_type` 轉灰階用 babl 的 R'G'B' → Y')。**未能對齊原始碼**:babl 不在本機,
/// 這裡用 sRGB 原色的亮度係數,在線性光算出亮度再編碼回 sRGB;若 babl 的 Y' 另有算法,灰階文件的筆刷顏色會差幾個色階。
pub fn gray_of(c: Rgba) -> Rgba {
    let dec = |v: f32| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let y = 0.212_672_9 * dec(c.r.clamp(0.0, 1.0)) + 0.715_152_2 * dec(c.g.clamp(0.0, 1.0)) + 0.072_175 * dec(c.b.clamp(0.0, 1.0));
    let v = if y <= 0.003_130_8 { 12.92 * y } else { 1.055 * y.powf(1.0 / 2.4) - 0.055 };
    Rgba { r: v, g: v, b: v, a: c.a }
}

/// 文件格式裡的顏色:灰階文件的像素一律 R = G = B,所以所有顏色的入口(筆刷、填色、新文件的背景)都經這裡。
pub fn color_u8_in(format: gimp_engine::PixelFormat, light: Light, c: Rgba) -> [u8; 4] {
    color_u8(to_stored(light, if format.is_gray() { gray_of(c) } else { c }))
}

/// 顏色是以 sRGB 編碼選的;線性儲存的圖層要存線性值(alpha 不變)。
fn to_stored(light: Light, c: Rgba) -> Rgba {
    if !light.raw() {
        return c;
    }
    let dec = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    Rgba { r: dec(c.r), g: dec(c.g), b: dec(c.b), a: c.a }
}

/// 文件格式的一個像素的儲存位元組:8 位元是 RGBA8,16 位元是小端 RGBA16(都是非預乘、sRGB 編碼)。
pub fn color_px(format: gimp_engine::PixelFormat, light: Light, c: Rgba) -> Vec<u8> {
    if format.precision == gimp_engine::Precision::U8 {
        return color_u8_in(format, light, c).to_vec();
    }
    let c = to_stored(light, if format.is_gray() { gray_of(c) } else { c });
    if format.is_float() {
        // 半精度文件以 f32 儲存,但輸入的值先量化到半精度可表示的值。
        let half = format.precision == gimp_engine::Precision::F16;
        return [c.r, c.g, c.b, c.a].iter().flat_map(|v| { let v = v.clamp(0.0, 1.0); if half { crate::fcomp::quantize_half(v) } else { v }.to_le_bytes() }).collect();
    }
    [c.r, c.g, c.b, c.a].iter().flat_map(|v| ((v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_le_bytes()).collect()
}

pub fn color_u8(c: Rgba) -> [u8; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    [q(c.r), q(c.g), q(c.b), q(c.a)]
}

fn shape_label(shape: &SelectionShape) -> &'static str {
    match shape {
        SelectionShape::All => "Select All",
        SelectionShape::None => "Select None",
        SelectionShape::Invert => "Invert Selection",
        SelectionShape::Feather { .. } => "Feather Selection",
        SelectionShape::Grow { .. } => "Grow Selection",
        SelectionShape::Translate { .. } => "Move Selection",
        SelectionShape::Transform { .. } => "Transform Selection",
        SelectionShape::Shrink { .. } => "Shrink Selection",
        SelectionShape::Border { .. } => "Border Selection",
        SelectionShape::Sharpen => "Sharpen Selection",
        SelectionShape::RemoveHoles => "Remove Holes",
        SelectionShape::Rect(_) => "Rectangle Select",
        SelectionShape::Ellipse { .. } => "Ellipse Select",
        SelectionShape::RoundRect { .. } => "Rounded Rectangle Select",
        SelectionShape::Polygon { .. } => "Free Select",
        SelectionShape::Matting { .. } => "Foreground Select",
        SelectionShape::Feathered { shape, .. } => shape_label(shape),
        SelectionShape::FromLayerAlpha(_) => "Alpha to Selection",
        SelectionShape::FromLayerMask(_) => "Mask to Selection",
        SelectionShape::FromChannel(_) => "Channel to Selection",
        SelectionShape::FromPath(_) => "Path to Selection",
        SelectionShape::Wand { options, .. } if !options.contiguous => "Select by Color",
        SelectionShape::Wand { .. } => "Fuzzy Select",
    }
}

/// 命令的 Undo 標籤(歷史面板顯示用)。
pub fn label_of(cmd: &Command) -> String {
    match cmd {
        Command::AddLayer { .. } => "Add Layer",
        Command::AddTextLayer { .. } => "Add Text Layer",
        Command::SetText { .. } => "Edit Text",
        Command::AddVectorLayer { .. } => "Add Vector Layer",
        Command::SetVectorLayer { .. } => "Edit Vector Layer",
        Command::RemoveLayer { .. } => "Remove Layer",
        Command::DuplicateLayer { .. } => "Duplicate Layer",
        Command::MoveLayer { .. } => "Move Layer",
        Command::MergeGroup { .. } => "Merge Layer Group",
        Command::MergeDown { .. } => "Merge Down",
        Command::ResizeLayer { .. } => "Resize Layer",
        Command::ScaleImage { .. } => "Scale Image",
        Command::ScaleLayer { .. } => "Scale Layer",
        Command::FlattenImage { .. } => "Flatten Image",
        Command::AddAlphaChannel { .. } => "Add Alpha Channel",
        Command::RemoveAlphaChannel { .. } => "Remove Alpha Channel",
        Command::MergeVisibleLayers { .. } => "Merge Visible Layers",
        Command::ImportLayers { .. } => "Open as Layers",
        Command::ImportLinkLayer { .. } => "Open as Link Layer",
        Command::ReloadLink { .. } => "Reload Linked Layer",
        Command::FlipImage { horizontal, .. } => crate::imgxform::ImageOp::from_flip(*horizontal).label(),
        Command::RotateImage { rotation, .. } => crate::imgxform::ImageOp::Rot(*rotation).label(),
        Command::RotateImageBy { .. } => "Rotate Image",
        Command::TransformImage { .. } => "Transform Image",
        Command::Rasterize { .. } => "Rasterize Layers",
        Command::RevertRasterize { .. } => "Revert Rasterize",
        Command::FlipLayer { horizontal: true, .. } => "Flip Layer Horizontally",
        Command::FlipLayer { .. } => "Flip Layer Vertically",
        Command::RotateLayer { rotation: gimp_engine::Rotation::Cw90, .. } => "Rotate Layer 90° clockwise",
        Command::RotateLayer { rotation: gimp_engine::Rotation::Ccw90, .. } => "Rotate Layer 90° counter-clockwise",
        Command::RotateLayer { .. } => "Rotate Layer 180°",
        Command::AlignLayers { .. } => "Arrange Objects",
        Command::SetLayer { .. } => "Layer Attributes",
        Command::SetActiveLayer { .. } => "Select Layer",
        Command::SetActiveChannel { .. } => "Select Channel",
        Command::SetChannelProps { .. } => "Edit Channel Attributes",
        Command::SetChannelLock { .. } => "Lock/Unlock Channel",
        Command::NewLayer { .. } => "New Layer",
        Command::FillChannel { .. } => "Fill Channel",
        Command::SetQuickMask { enabled: true, .. } => "Enable Quick Mask",
        Command::SetQuickMask { enabled: false, .. } => "Disable Quick Mask",
        Command::SetQuickMaskInverted { .. } => "Configure Quick Mask",
        Command::SetQuickMaskStyle { .. } | Command::SetQuickMaskColor { .. } => "Configure Quick Mask",
        Command::AddGuide { orientation: Orientation::Horizontal, .. } => "Add Horizontal Guide",
        Command::AddGuide { .. } => "Add Vertical Guide",
        Command::SetGrid { .. } => "Grid",
        Command::SetResolution { .. } => "Change Image Resolution",
        Command::SetImageComment { .. } => "Set Image Comment",
        Command::AssignProfile { profile: Some(_), .. } => "Assign color profile",
        Command::AssignProfile { .. } => "Discard color profile",
        Command::ConvertProfile { .. } => "Color profile conversion",
        Command::MoveGuide { .. } => "Move Guide",
        Command::RemoveGuide { .. } => "Remove Guide",
        Command::AddSamplePoint { .. } => "Add Sample Point",
        Command::MoveSamplePoint { .. } => "Move Sample Point",
        Command::RemoveSamplePoint { .. } => "Remove Sample Point",
        Command::SetSamplePointMode { .. } => "Change Sample Point Mode",
        Command::Crop { delete_pixels: true, .. } => "Crop Image",
        Command::ResizeCanvas { .. } => "Resize Image",
        Command::Crop { .. } => "Resize Image",
        Command::Fill { .. } => "Fill",
        Command::SeamlessClone { .. } => "Seamless Clone",
        Command::MeshWarp { .. } => "N-Point Deformation",
        Command::CageTransform { .. } => "Cage Transform",
        Command::StrokeSelection { .. } => "Stroke Selection",
        Command::SaveSelectionToChannel { .. } => "Selection to Channel",
        Command::DeleteChannel { .. } => "Delete Channel",
        Command::RenameChannel { .. } => "Rename Channel",
        Command::DuplicateChannel { .. } => "Duplicate Channel",
        Command::LayerFromChannel { .. } => "Drop New Layer",
        Command::EditPath { .. } => "Edit Path",
        Command::TransformPath { .. } => "Transform Path",
        Command::SetActivePath { .. } => "Select Path",
        Command::SetPathVisible { .. } => "Path Visibility",
        Command::SetPathLock { .. } => "Lock/Unlock Path",
        Command::SetItemColorTag { .. } => "Set Item Color Tag",
        Command::DeletePath { .. } => "Delete Path",
        Command::RenamePath { .. } => "Rename Path",
        Command::DuplicatePath { .. } => "Duplicate Path",
        Command::NewChannel { .. } => "New Channel",
        Command::MoveChannel { by, .. } => if *by < 0 { "Raise Channel" } else { "Lower Channel" },
        Command::AddPath { .. } => "New Path",
        Command::MovePath { by, .. } => if *by < 0 { "Raise Path" } else { "Lower Path" },
        Command::MergeVisiblePaths { .. } => "Merge Visible Paths",
        Command::ImportPaths { .. } => "Import Paths",
        Command::SelectionToPath { .. } => "Selection to Path",
        Command::TextToPath { along, .. } => if along.is_some() { "Text along Path" } else { "Text to Path" },
        Command::DistortSelection { .. } => "Distort Selection",
        Command::FillPath { .. } => "Fill Path",
        Command::DrawShape { .. } => "Add Shape",
        Command::StrokePath { .. } => "Stroke Path",
        Command::StrokeWithBrush { source: gimp_engine::StrokeSource::Selection, .. } => "Stroke Selection",
        Command::StrokeWithBrush { .. } => "Stroke Path",
        Command::BucketFill { .. } => "Bucket Fill",
        Command::Gradient { .. } => "Gradient",
        Command::PatternFill { .. } => "Fill with Pattern",
        Command::Transform { matrix, .. } if matrix[6] != 0.0 || matrix[7] != 0.0 => "Perspective",
        // 兩個軸變形後不垂直就是傾斜。
        Command::Transform { matrix, .. } if (matrix[0] * matrix[2] + matrix[1] * matrix[3]).abs() > 1e-3 => "Shear",
        // 沒有非對角項時是縮放與平移;但兩軸等量反向(a == d < 0)就是 180° 旋轉。
        Command::Transform { matrix, .. } if matrix[1] == 0.0 && matrix[2] == 0.0 && !(matrix[0] < 0.0 && matrix[0] == matrix[3]) => {
            "Scale"
        }
        Command::Transform { .. } => "Rotate",
        Command::Warp { .. } => "Warp transform",
        Command::Flip { horizontal: true, .. } => "Flip horizontally",
        Command::Flip { horizontal: false, .. } => "Flip vertically",
        Command::SetLayerMask { mask: Some(_), .. } => "Add Layer Mask",
        Command::SetVectorMask { .. } => "Mask from Path",
        Command::SetLayerMask { mask: None, .. } => "Delete Layer Mask",
        Command::ApplyLayerMask { .. } => "Apply Layer Mask",
        Command::SetMaskState { .. } => "Layer Mask Options",
        Command::FillMask { .. } => "Fill Layer Mask",
        Command::FloatSelection { .. } | Command::CopyFloatSelection { .. } => "Float Selection",
        Command::MoveSelectedPixels { .. } => "Move Selection",
        Command::NewLayerFromVisible { .. } => "New from Visible",
        Command::WaveletDecompose { .. } => "Wavelet Decompose",
        Command::SetMetadata { .. } => "Edit Metadata",
        Command::ReplacePixels { .. } => "Recompose",
        Command::CropLayerToContent { .. } => "Crop Layer to Content",
        Command::CropImageToContent { .. } => "Resize Image",
        Command::Paste { floating: true, .. } | Command::PasteInto { .. } | Command::PasteNamedInto { .. } | Command::PasteNamed { floating: true, .. } | Command::PasteInView { floating: true, .. } => "Paste",
        Command::PasteInView { .. } => "Paste as New Layer",
        Command::PasteNamed { .. } => "Paste as New Layer",
        Command::FillSelectionOutline { .. } => "Fill Selection Outline",
        Command::Paste { .. } => "Paste as New Layer",
        Command::AnchorFloating { .. } => "Anchor Floating Selection",
        Command::FloatingToLayer { .. } => "Floating Selection to Layer",
        Command::CancelFloating { .. } => "Cancel Floating Selection",
        Command::ApplyFilter { filter, .. } => return format!("Filter {}", filter.name),
        Command::AddEffect { filter, .. } => return format!("Add Filter {}", filter.name),
        Command::SetEffect { .. } | Command::SetEffectBlend { .. } => "Edit Filter",
        Command::RemoveEffect { .. } => "Remove Filter",
        Command::MoveEffect { .. } => "Reorder Filter",
        Command::MergeEffects { .. } => "Merge Filters",
        Command::CloneBegin { source, .. } => if source.heal { "Heal" } else { "Clone" },
        Command::RetouchBegin { effect, .. } => match effect {
            gimp_engine::command::RetouchEffect::Smudge { .. } => "Smudge",
            gimp_engine::command::RetouchEffect::Blur { .. } => "Blur",
            gimp_engine::command::RetouchEffect::Sharpen { .. } => "Sharpen",
            gimp_engine::command::RetouchEffect::Dodge { .. } => "Dodge",
            gimp_engine::command::RetouchEffect::Burn { .. } => "Burn",
        },
        Command::RetouchSetEffect { .. } | Command::StrokeBegin { .. } | Command::StrokeSegment { .. } | Command::StrokeStamp { .. } | Command::StrokeEnd { .. } => "Paint Stroke",
        Command::AirbrushBegin { .. } => "Airbrush",
        Command::AntiEraseBegin { .. } => "Anti Erase",
        Command::InkBegin { .. } => "Ink",
        Command::MyPaintBegin { .. } => "MyPaint Brush",
        Command::ConvertToIndexed { .. } => "Convert Image to Indexed",
        Command::ConvertToRgb { .. } => "Convert Image to RGB",
        Command::ConvertToGrayscale { .. } => "Convert Image to Grayscale",
        Command::ConvertPrecision { .. } => "Convert Image Precision",
        Command::SetUseSrgbProfile { on: true, .. } => "Enable 'Use sRGB Profile'",
        Command::SetUseSrgbProfile { .. } => "Disable 'Use sRGB Profile'",
        Command::EditColormap { change, .. } => match change {
            gimp_engine::command::ColormapChange::Set { .. } => "Change Colormap entry",
            gimp_engine::command::ColormapChange::Add(_) => "Add Color to Colormap",
            gimp_engine::command::ColormapChange::Delete(_) => "Delete Colormap entry",
            gimp_engine::command::ColormapChange::Reorder(_) => "Rearrange Colormap",
            gimp_engine::command::ColormapChange::Replace(_) => "Set Colormap",
        },
        Command::Call(c) => return c.name.clone(),
        Command::Select { shape, .. } => shape_label(shape),
        _ => "Edit",
    }
    .to_owned()
}

/// 16 位元文件目前能做的命令:圖層、參考線、格線、解析度、選取、填色、筆刷、油漆桶、翻轉、裁切、浮動選取。
/// 其餘運算(遮罩、效果堆疊……)還只會讀寫 8 位元的儲存,
/// 對 16 位元文件必須明確拒絕,不能讓它們把 8 位元的假設套在 16 位元的分塊上。
/// 每支援一個運算就加進這裡(順序見 `docs/gimp_new_file_phase3_design.md` 的 3b)。
fn supports_16_bit(cmd: &Command) -> bool {
    match cmd {
        Command::AddLayer { .. }
        | Command::AddTextLayer { .. }
        | Command::SetText { .. }
        | Command::AddVectorLayer { .. }
        | Command::SetVectorLayer { .. }
        | Command::SetLayerMask { .. }
        | Command::SetVectorMask { .. }
        | Command::ApplyLayerMask { .. }
        | Command::SetMaskState { .. }
        | Command::FillMask { .. }
        | Command::RemoveLayer { .. }
        | Command::DuplicateLayer { .. }
        | Command::MoveLayer { .. }
        | Command::MergeGroup { .. }
        | Command::SetLayer { .. }
        | Command::SetActiveLayer { .. }
        | Command::SetActiveChannel { .. }
        | Command::SetChannelProps { .. }
        | Command::SetChannelLock { .. }
        | Command::NewLayer { .. }
        | Command::FillChannel { .. }
        | Command::SetQuickMask { .. }
        | Command::SetQuickMaskInverted { .. }
        | Command::SetQuickMaskStyle { .. }
        | Command::SetQuickMaskColor { .. }
        | Command::Fill { .. }
        | Command::SeamlessClone { .. }
        | Command::MeshWarp { .. }
        | Command::CageTransform { .. }
        | Command::StrokeSelection { .. }
        | Command::FillSelectionOutline { .. }
        | Command::EditPath { .. }
        | Command::SetActivePath { .. }
        | Command::SetPathVisible { .. }
        | Command::SetPathLock { .. }
        | Command::SetItemColorTag { .. }
        | Command::AddEffect { .. }
        | Command::SetEffect { .. }
        | Command::SetEffectBlend { .. }
        | Command::RemoveEffect { .. }
        | Command::MoveEffect { .. }
        | Command::MergeEffects { .. }
        | Command::DeletePath { .. }
        | Command::RenamePath { .. }
        | Command::DuplicatePath { .. }
        | Command::NewChannel { .. }
        | Command::MoveChannel { .. }
        | Command::AddPath { .. }
        | Command::MovePath { .. }
        | Command::MergeVisiblePaths { .. }
        | Command::ImportPaths { .. }
        | Command::SelectionToPath { .. }
        | Command::TextToPath { .. }
        | Command::FillPath { .. }
        | Command::DrawShape { .. }
        | Command::StrokePath { .. }
        | Command::StrokeWithBrush { .. }
        | Command::SaveSelectionToChannel { .. }
        | Command::DeleteChannel { .. }
        | Command::RenameChannel { .. }
        | Command::DuplicateChannel { .. }
        | Command::LayerFromChannel { .. }
        | Command::BucketFill { .. }
        | Command::Gradient { .. }
        | Command::PatternFill { .. }
        | Command::Transform { .. }
        | Command::Warp { .. }
        | Command::ApplyFilter { .. }
        | Command::Call(_)
        | Command::Flip { .. }
        | Command::ResizeLayer { .. }
        | Command::ScaleImage { .. }
        | Command::ScaleLayer { .. }
        | Command::AddAlphaChannel { .. }
        | Command::FlipImage { .. }
        | Command::RotateImage { .. }
        | Command::RotateImageBy { .. }
        | Command::TransformImage { .. }
        | Command::Rasterize { .. }
        | Command::RevertRasterize { .. }
        | Command::FlipLayer { .. }
        | Command::RotateLayer { .. }
        | Command::Crop { .. }
        | Command::ResizeCanvas { .. }
        | Command::FloatSelection { .. }
        | Command::CopyFloatSelection { .. }
        | Command::MoveSelectedPixels { .. }
        | Command::MergeDown { .. }
        | Command::MergeVisibleLayers { .. }
        | Command::FlattenImage { .. }
        | Command::RemoveAlphaChannel { .. }
        | Command::ImportLayers { .. }
        | Command::TransformPath { .. }
        | Command::DistortSelection { .. }
        | Command::AlignLayers { .. }
        | Command::NewLayerFromVisible { .. }
        | Command::WaveletDecompose { .. }
        | Command::CropLayerToContent { .. }
        | Command::CropImageToContent { .. }
        | Command::AnchorFloating { .. }
        | Command::CancelFloating { .. }
        | Command::FloatingToLayer { .. }
        | Command::AddGuide { .. }
        | Command::MoveGuide { .. }
        | Command::RemoveGuide { .. }
        | Command::AddSamplePoint { .. }
        | Command::MoveSamplePoint { .. }
        | Command::RemoveSamplePoint { .. }
        | Command::SetSamplePointMode { .. }
        | Command::SetGrid { .. }
        | Command::SetResolution { .. }
        | Command::SetImageComment { .. }
        | Command::AssignProfile { .. }
        | Command::ConvertProfile { .. }
        | Command::ConvertToGrayscale { .. }
        | Command::ConvertPrecision { .. }
        | Command::SetUseSrgbProfile { .. }
        | Command::CloneBegin { .. }
        | Command::RetouchBegin { .. }
        | Command::AirbrushBegin { .. }
        | Command::AntiEraseBegin { .. }
        | Command::InkBegin { .. }
        | Command::MyPaintBegin { .. }
        | Command::StrokeStamp { .. }
        | Command::StrokeBegin { .. }
        | Command::StrokeSegment { .. }
        | Command::RetouchSetEffect { .. }
        | Command::StrokeEnd { .. }
        | Command::SetMirrorGuide { .. } => true,
        // 魔術棒在 8 位元視圖上比較顏色(見 `flatten8`)。
        Command::Select { .. } => true,
        _ => false,
    }
}

/// 32 位元浮點文件目前能做的命令(其餘見 `docs/gimp_new_file_phase3_design.md` 3b 第 3 步的進度)。
fn supports_float(cmd: &Command) -> bool {
    matches!(
        cmd,
        Command::AddLayer { .. }
            | Command::SetLayerMask { .. }
            | Command::SetVectorMask { .. }
            | Command::ApplyLayerMask { .. }
            | Command::SetMaskState { .. }
            | Command::FillMask { .. }
            | Command::RemoveLayer { .. }
            | Command::DuplicateLayer { .. }
            | Command::MoveLayer { .. }
            | Command::SetLayer { .. }
            | Command::SetActiveLayer { .. }
            | Command::SetActiveChannel { .. }
            | Command::SetChannelProps { .. }
            | Command::SetChannelLock { .. }
            | Command::NewLayer { .. }
            | Command::FillChannel { .. }
            | Command::SetQuickMask { .. }
            | Command::SetQuickMaskInverted { .. }
            | Command::SetQuickMaskStyle { .. }
            | Command::SetQuickMaskColor { .. }
            | Command::Fill { .. }
            | Command::StrokeSelection { .. }
            | Command::FillSelectionOutline { .. }
            | Command::EditPath { .. }
            | Command::SetActivePath { .. }
            | Command::SetPathVisible { .. }
            | Command::SetPathLock { .. }
            | Command::SetItemColorTag { .. }
            | Command::AddEffect { .. }
            | Command::SetEffect { .. }
            | Command::SetEffectBlend { .. }
            | Command::RemoveEffect { .. }
            | Command::MoveEffect { .. }
            | Command::MergeEffects { .. }
            | Command::DeletePath { .. }
            | Command::RenamePath { .. }
            | Command::DuplicatePath { .. }
            | Command::NewChannel { .. }
            | Command::MoveChannel { .. }
            | Command::AddPath { .. }
            | Command::MovePath { .. }
            | Command::MergeVisiblePaths { .. }
            | Command::ImportPaths { .. }
            | Command::SelectionToPath { .. }
            | Command::TextToPath { .. }
            | Command::FillPath { .. }
            | Command::DrawShape { .. }
            | Command::StrokePath { .. }
            | Command::StrokeWithBrush { .. }
            | Command::SaveSelectionToChannel { .. }
            | Command::DeleteChannel { .. }
            | Command::RenameChannel { .. }
            | Command::DuplicateChannel { .. }
            | Command::LayerFromChannel { .. }
            | Command::BucketFill { .. }
            | Command::Gradient { .. }
            | Command::PatternFill { .. }
            | Command::Transform { .. }
            | Command::Warp { .. }
            | Command::ApplyFilter { .. }
            | Command::Call(_)
            | Command::CloneBegin { .. }
            | Command::RetouchBegin { .. }
            | Command::AirbrushBegin { .. }
            | Command::AntiEraseBegin { .. }
            | Command::InkBegin { .. }
            | Command::MyPaintBegin { .. }
            | Command::StrokeStamp { .. }
            | Command::StrokeBegin { .. }
            | Command::StrokeSegment { .. }
            | Command::RetouchSetEffect { .. }
            | Command::StrokeEnd { .. }
            | Command::Flip { .. }
            | Command::ResizeLayer { .. }
            | Command::ScaleImage { .. }
            | Command::ScaleLayer { .. }
            | Command::AddAlphaChannel { .. }
            | Command::FlipImage { .. }
            | Command::RotateImage { .. }
            | Command::RotateImageBy { .. }
            | Command::TransformImage { .. }
            | Command::Rasterize { .. }
            | Command::RevertRasterize { .. }
            | Command::FlipLayer { .. }
            | Command::RotateLayer { .. }
            | Command::Crop { .. }
            | Command::ResizeCanvas { .. }
            | Command::FloatSelection { .. }
        | Command::CopyFloatSelection { .. }
        | Command::MoveSelectedPixels { .. }
        | Command::MergeDown { .. }
        | Command::MergeVisibleLayers { .. }
        | Command::FlattenImage { .. }
        | Command::RemoveAlphaChannel { .. }
        | Command::ImportLayers { .. }
        | Command::TransformPath { .. }
        | Command::DistortSelection { .. }
        | Command::AlignLayers { .. }
        | Command::AddTextLayer { .. }
        | Command::SetText { .. }
        | Command::AddVectorLayer { .. }
        | Command::SetVectorLayer { .. }
        | Command::MergeGroup { .. }
        | Command::NewLayerFromVisible { .. }
        | Command::CropLayerToContent { .. }
        | Command::CropImageToContent { .. }
            | Command::AnchorFloating { .. }
            | Command::CancelFloating { .. }
            | Command::FloatingToLayer { .. }
            | Command::AddGuide { .. }
            | Command::MoveGuide { .. }
            | Command::RemoveGuide { .. }
            | Command::AddSamplePoint { .. }
            | Command::MoveSamplePoint { .. }
            | Command::RemoveSamplePoint { .. }
            | Command::SetSamplePointMode { .. }
            | Command::SetGrid { .. }
            | Command::SetResolution { .. }
            | Command::SetImageComment { .. }
            | Command::AssignProfile { .. }
            | Command::ConvertProfile { .. }
            | Command::ConvertToGrayscale { .. }
            | Command::ConvertPrecision { .. }
            | Command::SetUseSrgbProfile { .. }
            | Command::SetMirrorGuide { .. }
            | Command::Select { .. }
    )
}

/// 套用一個命令。文件層級命令(New/Open/Save/Export/Close)由引擎處理,不會走到這裡。
/// 會把透明像素寫進圖層的運算:對沒有 Alpha 色版的圖層,事後要把結果變回不透明(見 `crop::make_opaque`)。
fn may_leave_transparency(cmd: &Command) -> bool {
    matches!(
        cmd,
        Command::Transform { .. }
            | Command::Warp { .. }
            | Command::Flip { .. }
            | Command::ApplyFilter { .. }
            | Command::Call(_)
            | Command::Fill { .. }
            | Command::StrokeSelection { .. }
            | Command::FillSelectionOutline { .. }
            | Command::FillPath { .. }
            | Command::DrawShape { .. }
            | Command::StrokePath { .. }
            | Command::SaveSelectionToChannel { .. }
            | Command::DeleteChannel { .. }
            | Command::RenameChannel { .. }
            | Command::DuplicateChannel { .. }
            | Command::LayerFromChannel { .. }
            | Command::FloatSelection { .. }
        | Command::CopyFloatSelection { .. }
        | Command::MoveSelectedPixels { .. }
        | Command::NewLayerFromVisible { .. }
        | Command::CropLayerToContent { .. }
        | Command::CropImageToContent { .. }
            | Command::AnchorFloating { .. }
            | Command::CancelFloating { .. }
            | Command::FloatingToLayer { .. }
    )
}

/// 執行一個命令。對沒有 Alpha 色版的圖層(GIMP 的圖層緩衝區沒有 alpha 分量),運算寫出的透明像素在這裡統一
/// 處理:完全透明 = 背景色(清除、變形露出的邊緣、浮動選取剪掉的洞),其餘半透明的只是把 alpha 設成不透明
/// (濾鏡邊緣的殘值)。GIMP 在各個運算裡各自處理,結果相同,只在半透明邊緣的顏色上可能差一點點。
pub fn apply(work: &mut Work, cmd: Command, env: &Env<'_>) -> Result<CommandOutcome> {
    // clip-to-layer 的圖層讓自己範圍之外的下方影像消失:它出現、消失或改變時整張圖都要重算。
    let clipping = |work: &Work| work.state.layers.iter().any(|l| l.flags.clip_to_layer);
    let had = clipping(work);
    let out = apply_linked(work, cmd, env)?;
    if (had || clipping(work)) && (work.dirty.is_some() || work.structure_changed) {
        let size = work.state.size;
        work.mark_dirty(Rect::new(0, 0, size.w, size.h));
    }
    Ok(out)
}

fn apply_linked(work: &mut Work, cmd: Command, env: &Env<'_>) -> Result<CommandOutcome> {
    let linked = crate::linked::before(&work.state, &cmd);
    let out = apply_command(work, cmd, env)?;
    if let Some(linked) = linked {
        crate::linked::after(&mut work.state, linked);
    }
    let mut changed = crate::vector::sync(&mut work.state);
    changed.extend(crate::layermask::sync_vector(&mut work.state));
    if !changed.is_empty() {
        if work.state.has_groups() {
            work.state.refresh_groups();
        }
        for rect in changed {
            work.mark_dirty(rect);
        }
        work.mark_structure();
    }
    refresh_effects(work, env)?;
    crate::layermask::reclip(&mut work.state);
    Ok(out)
}

/// 像素或效果變了的圖層重算效果堆疊的輸出。效果是逐像素或範圍有限的鄰域濾鏡時只重算受影響的儲存分塊([`refresh_tiles`]);
/// 否則整層重算(未對齊:GIMP 一律只重算髒區域),髒區域是整個圖層。
pub(crate) fn refresh_effects(work: &mut Work, env: &Env<'_>) -> Result<()> {
    // 由後往前:群組排在後代前面,後代(含它們的濾鏡)要先算好。
    for i in (0..work.state.layers.len()).rev() {
        let layer = &work.state.layers[i];
        let group = layer.kind == LayerKind::Group;
        let n = if group { work.state.subtree_len(i) } else { 1 };
        let from = if group { work.state.group_key(i, n) ^ layer.generation.rotate_left(32) } else { layer.generation };
        let empty = layer.size.w == 0 || layer.size.h == 0;
        let stale = if layer.has_effects() && !empty { layer.effected.as_ref().is_none_or(|e| e.from != from) } else { layer.effected.is_some() };
        if !stale {
            continue;
        }
        let (rect, id) = (layer.doc_rect(), layer.id);
        let effects: Vec<_> = layer.effects.iter().filter(|e| e.enabled).cloned().collect();
        // 先取走舊的輸出:群組的合成不能把自己上次的濾鏡結果算進去。
        let old = work.state.layers[i].effected.take();
        let effected = if effects.is_empty() || empty {
            None
        } else {
            // 群組的濾鏡套在後代合成出來的像素上;群組自己的遮罩、不透明度與模式在濾鏡之後。
            let mut source = if group { work.state.project_group(i, n, true) } else { work.state.layer(id).ok_or(EngineError::LayerNotFound(env.doc, id))?.clone() };
            if group {
                (source.visible, source.opacity, source.blend, source.mask) = (true, 1.0, gimp_engine::BlendMode::Normal, None);
                (source.flags.clip_to_backdrop, source.flags.clip_to_layer, source.flags.union) = (false, false, false);
            }
            // 群組的濾鏡維持裁切。
            let (steps, grow) = if group { (Vec::new(), Pad::default()) } else { effect_steps(env, &source, &effects) };
            // 緩衝區長大過、又有裁切濾鏡時,各濾鏡看到的範圍不同,分塊重算做不到。
            let mixed = steps.iter().any(|&g| g != Pad::default()) && effects.iter().any(|e| e.clip);
            let old_grow = old.as_ref().map_or_else(Pad::default, |e| e.grow);
            if !mixed && grow == old_grow && refresh_tiles(work, env, i, old, &source, from, &effects, grow)? {
                continue;
            }
            let (kept, area) = (source.tiles.clone(), source.doc_rect());
            let tiles = run_effects(work, env, source, &effects, &[], &steps)?;
            work.mark_dirty(grow.around(rect));
            work.mark_dirty(old_grow.around(rect));
            Some(std::sync::Arc::new(crate::state::Effected { from, tiles, source: kept, effects, area, grow }))
        };
        work.state.layers[i].effected = effected;
        work.mark_dirty(rect);
    }
    Ok(())
}

/// 每一邊最多長多少。
const MAX_PAD: u32 = 4096;

/// 不裁切的濾鏡把範圍 `now` 變成多大(GEGL 各運算的 bounding box):下方陰影往位移方向長;邊緣延伸
/// (`abyss-policy` 不是 none)的高斯模糊和看整層的濾鏡不變;其他往四邊長取樣半徑。
fn extent(env: &Env<'_>, e: &gimp_engine::EffectInfo, now: Pad) -> Pad {
    let number = |key: &str, default: f64| {
        e.args.iter().find(|(k, _)| k == key).and_then(|(_, v)| match v {
            Value::Float(v) => Some(*v),
            Value::Int(v) => Some(*v as f64),
            _ => None,
        }).unwrap_or(default)
    };
    // 高斯核的半徑(`gauss_kernel`)。
    let reach = |sigma: f64| (sigma.max(0.0) * 4.0).ceil();
    let [left, top, right, bottom] = match e.procedure.as_str() {
        "gimp:drop-shadow" => {
            let (x, y) = (number("x", 20.0).round(), number("y", 20.0).round());
            let r = reach(number("radius", 10.0)) + number("grow-radius", 0.0).trunc();
            [r - x, r - y, r + x, r + y]
        }
        "gimp:gaussian-blur-fir" if number("abyss-policy", 1.0) != 0.0 => return now,
        "gimp:gaussian-blur-fir" => {
            let (x, y) = (reach(number("std-dev-x", 1.5)), reach(number("std-dev-y", 1.5)));
            [x, y, x, y]
        }
        _ => {
            let m = margin(env, e);
            // 看整層的濾鏡(`WHOLE_LAYER`)不知道輸出範圍,維持原樣。
            if m >= 1 << 20 {
                return now;
            }
            [m as f64; 4]
        }
    };
    let add = |now: u32, by: f64| (now as f64 + by.max(0.0)).min(MAX_PAD as f64) as u32;
    Pad { left: add(now.left, left), top: add(now.top, top), right: add(now.right, right), bottom: add(now.bottom, bottom) }
}

/// 濾鏡向外取樣幾個像素;逐像素的和沒宣告的是 0。
fn margin(env: &Env<'_>, e: &gimp_engine::EffectInfo) -> u32 {
    env.registry.get(&e.procedure).and_then(|p| p.tile_margin(&e.args.iter().cloned().collect())).unwrap_or(0)
}

/// 加上濾鏡時沒指定 `filter-clip` 要不要裁切:會取樣鄰近像素的裁切。色彩類不裁切(同 GIMP 介面的預設;
/// 裁切會清掉前面濾鏡畫到圖層外的像素),本來就要畫到圖層外的樣式類也不裁切。只看濾鏡、不看參數值,介面的
/// 勾選框預設才穩定。
pub(crate) fn clips_by_default(registry: &ProcedureRegistry, procedure: &str) -> bool {
    !matches!(procedure, "gimp:drop-shadow" | "gimp:bevel-emboss" | "gimp:satin" | "gimp:pattern-stroke")
        && registry.get(procedure).and_then(|p| p.tile_margin(&Default::default())).is_some_and(|m| m > 0)
}

/// 濾鏡結果整個取代輸入(沒有遮罩、不透明度 100%、取代模式)。
fn replaces(e: &gimp_engine::EffectInfo) -> bool {
    e.mask.is_none() && e.opacity >= 1.0 && e.mode.is_none()
}

/// 每個濾鏡執行時緩衝區比圖層大多少,以及整串做完剩多少。逐個濾鏡裁切(`gimpdrawablefilter.c`,
/// GPL-3.0-or-later):不裁切的濾鏡往外長([`extent`]),之後的濾鏡看得到那些像素;裁切的濾鏡把自己的輸出裁回圖層,
/// 不透明度 100%、取代模式時圖層外就此清空(`gimpoperationreplace.c`),否則圖層外留著先前的結果。逐像素的濾鏡也一樣。
/// 有圖層遮罩時一律不長(遮罩是圖層大小)。濾鏡遮罩以外的像素不受那個濾鏡影響(圖層外是 0),所以帶遮罩的濾鏡
/// 不往外長、也不清掉圖層外。
fn effect_steps(env: &Env<'_>, layer: &Layer, effects: &[gimp_engine::EffectInfo]) -> (Vec<Pad>, Pad) {
    if layer.mask.is_some() {
        return (Vec::new(), Pad::default());
    }
    let mut now = Pad::default();
    let steps = effects
        .iter()
        .map(|e| {
            if !e.clip && e.mask.is_none() {
                now = extent(env, e, now);
            }
            let during = now;
            if e.clip && replaces(e) {
                now = Pad::default();
            }
            during
        })
        .collect();
    (steps, now)
}

/// 把比圖層大 `from` 的緩衝區改成大 `to`;`size` 是原本的圖層大小。
fn regrow(layer: &mut Layer, size: Size, from: Pad, to: Pad) {
    if from != to {
        let r = to.around(Rect::new(0, 0, size.w, size.h));
        crate::crop::resize_layer(layer, Rect::new(r.x + from.left as i32, r.y + from.top as i32, r.w, r.h));
    }
}

/// 把圖層本身往外長。
fn grow_layer(layer: &mut Layer, grow: Pad) {
    let size = layer.size;
    regrow(layer, size, Pad::default(), grow);
}

/// 只依像素本身、與位置和其他像素無關的濾鏡。
const POINTWISE: [&str; 10] = [
    "gimp:invert", "gimp:brightness-contrast", "gimp:curves", "gimp:levels", "gimp:hue-saturation",
    "gimp:color-balance", "gimp:colorize", "gimp:posterize", "gimp:threshold", "gimp:desaturate",
];

/// 只重算原始像素(`layer`:圖層本身,或群組的合成結果)變了的分塊。全是逐像素濾鏡時,每個分塊當成一個分塊大小的
/// 小圖層跑效果堆疊;有鄰域濾鏡時只算受影響的分塊。`grow` 是不裁切的濾鏡讓圖層各邊長多少
/// (舊結果必須是用同樣的值算的)。不適用時回傳 `false`。
#[allow(clippy::too_many_arguments)]
fn refresh_tiles(work: &mut Work, env: &Env<'_>, i: usize, old: Option<std::sync::Arc<crate::state::Effected>>, layer: &Layer, from: u64, effects: &[gimp_engine::EffectInfo], grow: Pad) -> Result<bool> {
    let Some(old) = old else { return Ok(false) };
    let plain = |e: &gimp_engine::EffectInfo| e.mask.is_none() && e.mode.is_none();
    let pointwise = effects.iter().all(|e| POINTWISE.contains(&e.procedure.as_str()) && plain(e));
    // 鄰域濾鏡各自要讀周圍 `margin` 內的像素;串接時往後累加:變動分塊周圍「總和」內的輸出分塊要重算,
    // 而前面的濾鏡要多算後面濾鏡會讀到的那一圈。
    let margins: Option<Vec<u32>> = effects
        .iter()
        .map(|e| match POINTWISE.contains(&e.procedure.as_str()) {
            true if plain(e) && (pointwise || e.opacity >= 1.0) => Some(0),
            false if plain(e) && e.opacity >= 1.0 => env.registry.get(&e.procedure).and_then(|p| p.tile_margin(&e.args.iter().cloned().collect())),
            _ => None,
        })
        .collect();
    let Some(margins) = margins else { return Ok(false) };
    let margin = margins.iter().fold(0u32, |sum, &m| sum.saturating_add(m)).min(1 << 20);
    if effects.is_empty() || old.effects != effects || old.area != layer.doc_rect() {
        return Ok(false);
    }
    // 有些運算(填色)整層換新分塊,指標不同再比內容。
    let same = |c: &TileCoord| matches!((old.source.get(c), layer.tiles.get(c)), (Some(a), Some(b)) if std::sync::Arc::ptr_eq(a, b) || a == b);
    let changed: std::collections::HashSet<TileCoord> = old.source.keys().chain(layer.tiles.keys()).copied().filter(|c| !same(c)).collect();
    // 大半都變了(整層操作、格式轉換)就整層重算。分母是圖層範圍的分塊數:透明圖層只有幾塊有內容時,畫一筆不該整層重算。
    if changed.len() * 2 > Layer::coords_in(Rect::new(0, 0, layer.size.w, layer.size.h)).count() {
        return Ok(false);
    }
    let (mut tiles, origin) = (old.tiles.clone(), TileCoord { tx: 0, ty: 0 });
    let bounds = Rect::new(0, 0, layer.size.w, layer.size.h);
    if !pointwise {
        // 以下是長大後的圖層座標;原始分塊的位置平移了 `grow`。
        let (gx, gy) = (grow.left as i32, grow.top as i32);
        let full = Rect::new(0, 0, layer.size.w + grow.left + grow.right, layer.size.h + grow.top + grow.bottom);
        let moved: Vec<Rect> = changed
            .iter()
            .map(|&t| {
                let r = Layer::tile_rect(t);
                Rect::new(r.x + gx, r.y + gy, r.w, r.h)
            })
            .collect();
        let touches = |c: &TileCoord| {
            moved.iter().any(|&t| {
                let r = intersect(Layer::tile_rect(*c).inflate(margin), t);
                r.w > 0 && r.h > 0
            })
        };
        let all: Vec<TileCoord> = Layer::coords_in(full).collect();
        let affected: Vec<TileCoord> = all.iter().copied().filter(touches).collect();
        if affected.len() * 2 > all.len() {
            return Ok(false);
        }
        // 受影響分塊的外框一次算完(分塊間平行);每個分塊讀到的窗口和整層重算時相同,結果逐位元一樣。
        let rects: Vec<Rect> = affected.iter().map(|&c| intersect(Layer::tile_rect(c), full)).collect();
        let union = rects.iter().copied().reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            Rect::new(x, y, ((a.x + a.w as i32).max(b.x + b.w as i32) - x) as u32, ((a.y + a.h as i32).max(b.y + b.h as i32) - y) as u32)
        });
        if let Some(union) = union {
            let mut after = margin;
            let regions: Vec<Rect> = margins
                .iter()
                .map(|&m| {
                    after = after.saturating_sub(m);
                    intersect(union.inflate(after), full)
                })
                .collect();
            let mut input = layer.clone();
            grow_layer(&mut input, grow);
            let mut computed = run_effects(work, env, input, effects, &regions, &[])?;
            for (&coord, region) in affected.iter().zip(rects) {
                match computed.remove(&coord) {
                    Some(t) => tiles.insert(coord, t),
                    None => tiles.remove(&coord),
                };
                work.mark_dirty(Rect::new(layer.offset.x - gx + region.x, layer.offset.y - gy + region.y, region.w, region.h));
            }
        }
    }
    for &coord in changed.iter().filter(|_| pointwise) {
        let r = intersect(Layer::tile_rect(coord), bounds);
        if r.w == 0 || r.h == 0 {
            continue;
        }
        let mut part = layer.clone();
        part.offset = Point { x: layer.offset.x + r.x, y: layer.offset.y + r.y };
        part.size = Size { w: r.w, h: r.h };
        part.tiles = layer.tiles.get(&coord).map(|t| (origin, t.clone())).into_iter().collect();
        part.mask = None;
        match run_effects(work, env, part, effects, &[], &[])?.remove(&origin) {
            Some(t) => tiles.insert(coord, t),
            None => tiles.remove(&coord),
        };
        let at = Rect::new(layer.offset.x + r.x, layer.offset.y + r.y, r.w, r.h);
        work.mark_dirty(at);
    }
    work.state.layers[i].effected = Some(std::sync::Arc::new(crate::state::Effected { from, tiles, source: layer.tiles.clone(), effects: effects.to_vec(), area: old.area, grow }));
    Ok(true)
}

/// 在只有這一層的暫時文件上依序執行濾鏡,回傳結果分塊(不受目前選取範圍影響)。`regions` 是每個濾鏡要算的範圍,
/// 空的就是整層。`steps` 是 [`effect_steps`] 的外擴量:`layer` 傳未長大的圖層,結果的分塊以最後剩下的外擴量為準;
/// 空的表示照 `layer` 現在的大小執行。
fn run_effects(work: &Work, env: &Env<'_>, mut layer: Layer, effects: &[gimp_engine::EffectInfo], regions: &[Rect], steps: &[Pad]) -> Result<std::collections::HashMap<TileCoord, TileData>> {
    let (id, size) = (layer.id, layer.size);
    (layer.locked, layer.parent, layer.floating_of, layer.effected) = (false, None, None, None);
    layer.effects.clear();
    let mut state = work.state.clone();
    state.layers = vec![layer];
    (state.selection, state.active) = (None, Some(id));
    let mut alone = Work::new(state, work.next_layer_id.clone());
    alone.background = work.background;
    let mut grown = Pad::default();
    for (n, e) in effects.iter().enumerate() {
        if let Some(&grow) = steps.get(n) {
            regrow(&mut alone.state.layers[0], size, grown, grow);
            grown = grow;
        }
        let before = alone.state.layers[0].clone();
        let call = ProcedureCall { name: e.procedure.clone(), args: e.args.clone() };
        run_procedure(&mut alone, env, &call, Some(id), regions.get(n).copied())?;
        if e.clip && grown != Pad::default() {
            let layer = &mut alone.state.layers[0];
            let empty = vec![0; layer.bpp];
            crate::crop::fill_outside(layer, Rect::new(grown.left as i32, grown.top as i32, size.w, size.h), &empty);
        }
        if e.opacity < 1.0 || e.mode.is_some() || e.mask.is_some() {
            blend_effect(&mut alone, env, before, e, grown)?;
        }
    }
    // 最後一個是整層清掉外面的裁切濾鏡時,緩衝區縮回圖層大小。
    if let Some((&last, e)) = steps.last().zip(effects.last())
        && e.clip && replaces(e)
    {
        regrow(&mut alone.state.layers[0], size, last, Pad::default());
    }
    Ok(alone.state.layers.remove(0).tiles)
}

/// 濾鏡遮罩在一個分塊上的值(乘過不透明度);遮罩以外是 0。`grown` 是緩衝區比圖層大多少(遮罩是圖層座標)。
fn effect_weight(e: &gimp_engine::EffectInfo, coord: TileCoord, grown: Pad) -> Vec<u8> {
    let t = STORE_TILE as i32;
    let opacity = e.opacity.clamp(0.0, 1.0);
    let flat = (opacity * 255.0).round() as u8;
    let Some(mask) = &e.mask else { return vec![flat; (t * t) as usize] };
    let (w, h) = (mask.size.w as i32, mask.size.h as i32);
    let r = Layer::tile_rect(coord);
    (0..t * t)
        .map(|i| {
            let (x, y) = (r.x + i % t - grown.left as i32, r.y + i / t - grown.top as i32);
            let v = if x >= 0 && y >= 0 && x < w && y < h { mask.data[(y * w + x) as usize] } else { 0 };
            (v as f32 * opacity).round() as u8
        })
        .collect()
}

/// 濾鏡結果(`alone` 唯一的圖層)依不透明度、混合模式與遮罩蓋回輸入(`before`)。
/// Replace 用選取範圍的分塊混合;其他模式把結果當成上層圖層向下合併。
fn blend_effect(alone: &mut Work, env: &Env<'_>, before: Layer, e: &gimp_engine::EffectInfo, grown: Pad) -> Result<()> {
    let light = alone.state.light();
    let mut after = alone.state.layers.remove(0);
    let coords: std::collections::HashSet<TileCoord> = before.tiles.keys().chain(after.tiles.keys()).copied().collect();
    let Some(mode) = e.mode else {
        let empty = vec![0u8; (STORE_TILE * STORE_TILE) as usize * before.bpp];
        for coord in coords {
            let mask = effect_weight(e, coord, grown);
            let old = before.tiles.get(&coord).map(|t| &t[..]);
            let new = after.tiles.get(&coord).map_or(&empty[..], |t| &t[..]);
            let blended = match before.bpp {
                16 => crate::selection::blend_tile_f32(old, new, &mask),
                8 => crate::selection::blend_tile16(old, new, &mask, light),
                _ => crate::selection::blend_tile(old, new, &mask, light),
            };
            after.tiles.insert(coord, blended.into());
        }
        alone.state.layers.push(after);
        return Ok(());
    };
    let mut bottom = before;
    (bottom.visible, bottom.opacity, bottom.blend, bottom.mask) = (true, 1.0, gimp_engine::BlendMode::Normal, None);
    (bottom.flags.clip_to_backdrop, bottom.flags.clip_to_layer, bottom.flags.union) = (false, false, false);
    bottom.id = alone.new_layer_id();
    let bytes = crate::layermask::bytes(&after);
    let mask = e.mask.as_deref().map(|m| {
        let mut data = vec![0u8; (after.size.w * after.size.h) as usize];
        let g = grown.left as usize;
        for (y, row) in data.chunks_exact_mut(after.size.w as usize).skip(grown.top as usize).enumerate().take(m.size.h as usize) {
            let n = row.len().saturating_sub(g).min(m.size.w as usize);
            row[g..g + n].copy_from_slice(&m.data[y * m.size.w as usize..][..n]);
        }
        crate::layermask::from_pixels(&gimp_engine::extension::PixelBuffer { size: after.size, format: gimp_engine::PixelFormat::GRAY8, data }, (false, false, true), bytes)
    });
    let top = after.id;
    (after.visible, after.opacity, after.blend, after.mask) = (true, e.opacity.clamp(0.0, 1.0), mode, mask);
    alone.state.layers = vec![after, bottom];
    let mut out = CommandOutcome::default();
    crate::merge::merge_down(alone, env.doc, top, &mut out)?;
    // 合併結果沿用下層的 id;後面的濾鏡仍要找得到原本的圖層。
    alone.state.layers[0].id = top;
    alone.state.active = Some(top);
    Ok(())
}

/// 對話框 Blending Options 的兩個參數:不透明度 0..100(預設 100)、模式是 `BlendMode::LIST` 的序號(預設 Replace)。
fn filter_blend(filter: &gimp_engine::ProcedureCall) -> (f32, Option<gimp_engine::BlendMode>) {
    let number = |key: &str| {
        filter.args.iter().find(|(k, _)| k == key).and_then(|(_, v)| match v {
            Value::Float(v) => Some(*v),
            Value::Int(v) => Some(*v as f64),
            _ => None,
        })
    };
    let opacity = (number("filter-opacity").unwrap_or(100.0) / 100.0).clamp(0.0, 1.0) as f32;
    let mode = number("filter-mode").filter(|i| *i >= 0.0).and_then(|i| gimp_engine::BlendMode::LIST.get(i as usize)).map(|&(m, _)| m);
    (opacity, mode)
}

fn filter_clip(args: &[(String, Value)]) -> Option<bool> {
    args.iter().find(|(k, _)| k == "filter-clip").map(|(_, v)| !matches!(v, Value::Float(v) if *v == 0.0) && !matches!(v, Value::Bool(false) | Value::Int(0)))
}

/// 效果命令的共同檢查:圖層存在、有自己的像素、沒有鎖定。
fn effect_layer(work: &mut Work, id: LayerId, doc: DocId) -> Result<&mut Layer> {
    let l = work.layer(id, doc)?;
    if l.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    let rect = l.doc_rect();
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(work.state.layer_mut(id).expect("just checked"))
}

fn effect_index(layer: &Layer, effect: gimp_engine::EffectId) -> Result<usize> {
    layer.effects.iter().position(|e| e.id == effect).ok_or_else(|| EngineError::NotAllowed("there is no such filter".into()))
}

/// 圖層或它的任何一層群組符合 `lock`。
fn locked_in(state: &crate::state::State, id: LayerId, lock: impl Fn(&Layer) -> bool) -> bool {
    let mut next = Some(id);
    while let Some(l) = next.and_then(|id| state.layer(id)) {
        if lock(l) {
            return true;
        }
        next = l.parent;
    }
    false
}

/// 會改變單一圖層位置或幾何的命令。
fn moves_layer(cmd: &Command) -> Option<LayerId> {
    match cmd {
        Command::Transform { layer, .. }
        | Command::Flip { layer, .. }
        | Command::FlipLayer { layer, .. }
        | Command::RotateLayer { layer, .. }
        | Command::ScaleLayer { layer, .. }
        | Command::ResizeLayer { layer, .. } => Some(*layer),
        _ => None,
    }
}

/// 畫圖類的命令要保留鎖定圖層的 Alpha;改幾何、尺寸或刻意改 Alpha 的不受限。
fn keeps_alpha(cmd: &Command) -> bool {
    moves_layer(cmd).is_none()
        && !matches!(
            cmd,
            Command::ApplyLayerMask { .. }
                | Command::AddAlphaChannel { .. }
                | Command::RemoveAlphaChannel { .. }
                | Command::MergeDown { .. }
                | Command::MergeGroup { .. }
                | Command::SetText { .. }
                | Command::AddVectorLayer { .. }
                | Command::SetVectorLayer { .. }
        )
}

/// 不能全部改寫的圖層:執行命令前的分塊(只複製 `Arc`)與要放回原值的分量(R、G、B、A)。
type Masked = (LayerId, Size, Point, std::collections::HashMap<gimp_engine::TileCoord, crate::state::TileData>, [bool; 4]);

fn masked_layers(state: &crate::state::State, active: [bool; 4]) -> Vec<Masked> {
    // 分量開關只對 RGB 影像有意義。
    let active = if state.format.is_gray() { [true; 4] } else { active };
    state
        .layers
        .iter()
        .filter(|l| l.kind != LayerKind::Group)
        .filter_map(|l| {
            let mut keep = active.map(|on| !on);
            keep[3] |= l.has_alpha && locked_in(state, l.id, |l| l.flags.lock_alpha);
            // 沒有 Alpha 色版的圖層,Alpha 一律不透明,不必保護。
            keep[3] &= l.has_alpha;
            keep.contains(&true).then(|| (l.id, l.size, l.offset, l.tiles.clone(), keep))
        })
        .collect()
}

/// `gimp_layer_get_active_mask`:畫圖只寫啟用的分量(鎖定 Alpha 時沒有 Alpha),所以把改過的分塊裡其餘的分量放回原值。
fn restore_masked(state: &mut crate::state::State, kept: Vec<Masked>) {
    for (id, size, offset, before, keep) in kept {
        let Some(l) = state.layers.iter_mut().find(|l| l.id == id && l.size == size && l.offset == offset) else { continue };
        let bpp = l.bpp;
        let comp = bpp / 4;
        for (coord, tile) in l.tiles.iter_mut() {
            let old = before.get(coord);
            if old.is_some_and(|o| std::sync::Arc::ptr_eq(o, tile)) {
                continue;
            }
            let mut px = tile.to_vec();
            for (i, p) in px.chunks_exact_mut(bpp).enumerate() {
                for c in (0..4).filter(|&c| keep[c]) {
                    let at = c * comp..(c + 1) * comp;
                    match old {
                        Some(o) => p[at.clone()].copy_from_slice(&o[i * bpp + at.start..i * bpp + at.end]),
                        None => p[at].fill(0),
                    }
                }
            }
            *tile = px.into();
        }
    }
}

/// 新路徑放在清單最上面並成為目前路徑。
fn add_path(work: &mut Work, name: &str, strokes: Vec<gimp_engine::PathStroke>) {
    let id = crate::path::next_id(&work.state.paths);
    let name = unique_name(work.state.paths.iter().map(|p| p.name.as_str()), name, "Path");
    work.state.paths.insert(0, gimp_engine::PathInfo { id, name, visible: true, strokes, color_tag: 0, locks: Default::default() });
    work.state.active_path = Some(id);
    work.mark_structure();
}

fn apply_command(work: &mut Work, cmd: Command, env: &Env<'_>) -> Result<CommandOutcome> {
    if matches!(cmd, Command::SetActiveLayer { .. }) {
        work.activated = true;
    } else {
        work.edited = true;
    }
    if crate::float::has_floating(&work.state) {
        // `layers-actions.c`:浮動選取期間這些圖層操作是停用的。
        if matches!(
            cmd,
            Command::DuplicateLayer { .. }
                | Command::MoveLayer { .. }
                | Command::MergeDown { .. }
                | Command::MergeGroup { .. }
                | Command::AddLayer { kind: LayerKind::Group, .. }
                | Command::AddAlphaChannel { .. }
                | Command::RemoveAlphaChannel { .. }
                | Command::SetLayerMask { .. }
                | Command::SetVectorMask { .. }
                | Command::ApplyLayerMask { .. }
                | Command::SetMaskState { .. }
                | Command::ConvertToIndexed { .. }
                | Command::FlattenImage { .. }
                | Command::MergeVisibleLayers { .. }
        ) {
            return Err(EngineError::NotAllowed("anchor the floating selection first".into()));
        }
        // `layers_new_cmd_callback`:「新增圖層」把浮動選取變成一般圖層。
        if let Command::AddLayer { doc, .. } = cmd {
            let id = work.state.layers.iter().find(|l| l.floating_of.is_some()).expect("has a floating selection").id;
            let mut out = apply_inner(work, Command::FloatingToLayer { doc }, env)?;
            out.created_layers.push(id);
            return Ok(out);
        }
    }
    let watch = may_leave_transparency(&cmd) && work.state.layers.iter().any(|l| !l.has_alpha);
    let before: Vec<(LayerId, u64)> = if watch { work.state.layers.iter().filter(|l| !l.has_alpha).map(|l| (l.id, l.generation)).collect() } else { Vec::new() };
    if let Some(id) = crate::group::pixel_target(&cmd) {
        // 填色類命令的編輯目標是通道或圖層遮罩:畫在灰階替身上,再寫回(群組的遮罩也一樣)。
        if matches!(cmd, Command::Fill { .. } | Command::BucketFill { .. } | Command::PatternFill { .. } | Command::Gradient { .. } | Command::StrokeSelection { .. } | Command::FillPath { .. } | Command::StrokePath { .. })
            && let Some(target) = gray_target(work, id) {
                return apply_on_gray(work, cmd, env, id, target);
            }
        // 群組的遮罩可以用筆刷畫(編輯目標是遮罩時)。
        let mask_brush = matches!(cmd, Command::StrokeBegin { .. } | Command::StrokeWithBrush { .. }) && work.state.layer(id).is_some_and(|l| l.mask.as_ref().is_some_and(|m| m.edit));
        if !mask_brush && work.state.layer(id).is_some_and(|l| l.kind == LayerKind::Group) {
            return Err(EngineError::NotAllowed("a layer group has no pixels of its own".into()));
        }
    }
    // 鎖定向下傳給群組裡的圖層(`gimp_item_real_is_content_locked` / `_position_locked`)。`Copy` 只讀像素。
    if let Some(id) = crate::group::pixel_target(&cmd).filter(|_| !matches!(cmd, Command::Copy { .. }))
        && locked_in(&work.state, id, |l| l.locked) {
            return Err(EngineError::NotAllowed("layer is locked".into()));
        }
    if let Some(id) = moves_layer(&cmd)
        && locked_in(&work.state, id, |l| l.flags.lock_position) {
            return Err(EngineError::NotAllowed("layer position is locked".into()));
        }
    let kept = if keeps_alpha(&cmd) { masked_layers(&work.state, env.active) } else { Vec::new() };
    let out = apply_inner(work, cmd, env)?;
    restore_masked(&mut work.state, kept);
    if work.state.has_groups() {
        work.state.refresh_groups();
    }
    for (id, generation) in before {
        let Some(l) = work.state.layer(id) else { continue };
        if l.generation != generation && !l.has_alpha {
            let px = color_px(work.state.format, work.state.light(), Rgba { a: 1.0, ..work.background });
            // 世代號不變:運算已經換過了,浮動選取靠它判斷「圖層在浮動後有沒有被改過」。
            let l = work.state.layers.iter_mut().find(|l| l.id == id).expect("just found");
            crate::crop::make_opaque(l, &px);
        }
    }
    Ok(out)
}

/// `distress-selection.scm` 的流程:選取的 Alpha 放在一張暫存圖層上 → 縮小 `granularity` 倍 → noise-spread →
/// 高斯模糊(標準差 `0.32 · smooth`,不平滑的方向為 0)→ 放大回原尺寸 → threshold-alpha → 高斯模糊 0.32 → 圖層 Alpha 變成選取。
/// 縮放用三次內插(`gimp-context-set-defaults` 的預設)。未對齊:`gegl:gaussian-blur` 的 `filter = auto` 用這裡的 FIR 模糊;
/// 暫存圖層的尺寸是 `round(寬 / granularity)`(script 傳浮點數,GIMP 取整數),所以放大回來的邊界可能差一個像素。
#[allow(clippy::too_many_arguments)]
fn distort_selection(work: &mut Work, env: &Env<'_>, threshold: f32, spread: u32, granularity: u32, smooth: f32, smooth_h: bool, smooth_v: bool, seed: u32) -> Result<()> {
    use gimp_engine::command::{LayerPosition, SelectionOp, SelectionShape};
    if work.state.selection.is_none() {
        return Err(EngineError::NotAllowed("there is no selection to distort".into()));
    }
    let doc = env.doc;
    let (w, h) = (work.state.size.w as f32, work.state.size.h as f32);
    let filter = |name: &str, args: Vec<(&str, f64)>| {
        let mut c = gimp_engine::command::ProcedureCall::new(name);
        c.args = args.into_iter().map(|(k, v)| (k.to_string(), Value::Float(v))).collect();
        c
    };
    // 暫存圖層:選取內填色(Alpha = 選取的覆蓋率),選取外保持透明。
    let previous = work.state.active;
    let id = apply_inner(work, Command::AddLayer { doc, name: "Distress Scratch Layer".into(), kind: LayerKind::Raster, at: LayerPosition::Top }, env)?.created_layers[0];
    let bg = Rgba { a: 1.0, ..work.background };
    let result = (|| -> Result<()> {
        apply_inner(work, Command::Fill { doc, layer: id, color: bg }, env)?;
        apply_inner(work, Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }, env)?;
        let scale = |work: &mut Work, sx: f32, sy: f32| apply_inner(work, Command::Transform { doc, layer: id, matrix: [sx, 0.0, 0.0, sy, 0.0, 0.0, 0.0, 0.0], interpolation: gimp_engine::Interpolation::Cubic, resize: Default::default() }, env);
        let g = granularity as f32;
        scale(work, (w / g).round().max(1.0) / w, (h / g).round().max(1.0) / h)?;
        apply_inner(work, Command::ApplyFilter { doc, layer: id, filter: filter("gimp:noise-spread", vec![("amount-x", spread as f64), ("amount-y", spread as f64), ("seed", seed as f64)]), region: None }, env)?;
        let radius = |on: bool| if on { 0.32 * smooth as f64 } else { 0.0 };
        apply_inner(work, Command::ApplyFilter { doc, layer: id, filter: filter("gimp:gaussian-blur-fir", vec![("std-dev-x", radius(smooth_h)), ("std-dev-y", radius(smooth_v))]), region: None }, env)?;
        let size = work.state.layer(id).map(|l| l.size).ok_or(EngineError::LayerNotFound(doc, id))?;
        scale(work, w / size.w.max(1) as f32, h / size.h.max(1) as f32)?;
        apply_inner(work, Command::ApplyFilter { doc, layer: id, filter: filter("gimp:threshold-alpha", vec![("value", threshold as f64)]), region: None }, env)?;
        apply_inner(work, Command::ApplyFilter { doc, layer: id, filter: filter("gimp:gaussian-blur-fir", vec![("std-dev-x", 0.32), ("std-dev-y", 0.32)]), region: None }, env)?;
        apply_inner(work, Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::FromLayerAlpha(id) }, env)?;
        Ok(())
    })();
    apply_inner(work, Command::RemoveLayer { doc, layer: id }, env)?;
    work.state.active = previous;
    result
}

/// 填色類命令寫進的灰階目標:作用中的通道,或編輯目標為遮罩的圖層遮罩。
#[derive(Clone, Copy)]
enum GrayTarget {
    Channel(gimp_engine::ChannelId),
    Mask,
}

#[derive(Clone, Copy)]
enum GrayTransform {
    Matrix(gimp_engine::Projective, gimp_engine::Interpolation),
    Flip(bool),
}

fn transform_gray(work: &mut Work, doc: DocId, layer: LayerId, op: GrayTransform) -> Result<()> {
    let size = work.state.size;
    let (w, h) = (size.w as f64, size.h as f64);
    match gray_target(work, layer) {
        Some(GrayTarget::Channel(id)) => {
            let c = work.state.channels.iter_mut().find(|c| c.id == id).expect("found by gray_target");
            if c.lock_position || c.lock_pixels {
                return Err(EngineError::NotAllowed("the channel is locked".into()));
            }
            let Some(mask) = c.mask.clone() else { return Ok(()) };
            let new = match op {
                GrayTransform::Flip(true) => mask.transformed(&crate::transform::widen_affine([-1.0, 0.0, 0.0, 1.0, w as f32, 0.0]), gimp_engine::Interpolation::None),
                GrayTransform::Flip(false) => mask.transformed(&crate::transform::widen_affine([1.0, 0.0, 0.0, -1.0, 0.0, h as f32]), gimp_engine::Interpolation::None),
                GrayTransform::Matrix(m, i) if m[6] != 0.0 || m[7] != 0.0 => {
                    let m = crate::transform::widen(m);
                    check_horizon(&m, mask.bounds())?;
                    mask.warped(&m, i)
                }
                GrayTransform::Matrix(m, i) => mask.transformed(&crate::transform::widen_affine([m[0], m[1], m[2], m[3], m[4], m[5]]), i),
            };
            c.mask = new.map(Arc::new);
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Some(GrayTarget::Mask) => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
            if l.flags.lock_position || l.locked {
                return Err(EngineError::NotAllowed("layer is locked".into()));
            }
            let Some(mut stand) = layermask::stand_in_native(l) else { return Ok(()) };
            match op {
                GrayTransform::Flip(horizontal) => {
                    crate::flip::flip_layer(&mut stand, horizontal)?;
                }
                GrayTransform::Matrix(m, i) => {
                    crate::transform::transform_layer(&mut stand, None, &crate::transform::widen(m), i, crate::linear::Light::Off, None, gimp_engine::command::TransformResize::Clip)?;
                }
            }
            let area = stand.local_rect();
            layermask::sync_tiles(l, &stand, area);
            let area = l.doc_rect();
            work.mark_dirty(area);
            work.mark_structure();
        }
        None => {}
    }
    Ok(())
}

fn gray_target(work: &Work, layer: LayerId) -> Option<GrayTarget> {
    if let Some(c) = work.state.active_channel.filter(|c| work.state.channels.iter().any(|x| x.id == *c)) {
        return Some(GrayTarget::Channel(c));
    }
    work.state.layer(layer).and_then(|l| l.mask.as_ref().filter(|m| m.edit).map(|_| GrayTarget::Mask))
}

/// 填色、漸層、油漆桶、圖樣填色與描線畫在通道或圖層遮罩上(`GimpDrawable` 是通道 / 遮罩時 GIMP 直接對它的緩衝區運算,
/// 灰階值就是像素亮度):命令照常對一個 RGBA8 的替身圖層運算(替身暫時換掉真正的圖層),完成後取每個像素的亮度
/// (Rec. 709,對儲存值,同 `layermask::gray_u8`)寫回。顏色的 Alpha 因此是與原值的混合;替身不透明,透明區域不存在。
/// 16 位元整數與浮點的影像:圖層遮罩以文件精度運算與寫回;通道仍是 8 位元,替身換成文件的格式,寫回前量化回 8 位元。
/// 未對齊:彩色填色取亮度而不是 GIMP 的 Y 轉換(同筆刷在遮罩上的作法);線性光混合的文件裡,部分透明的顏色在線性值上混合
/// (8 位元的感知文件是在編碼值上混合),與 GIMP 的 Y 緩衝區細節未逐項核對。
fn apply_on_gray(work: &mut Work, cmd: Command, env: &Env<'_>, id: LayerId, target: GrayTarget) -> Result<CommandOutcome> {
    let size = work.state.size;
    let idx = work.state.index_of(id).ok_or(EngineError::LayerNotFound(env.doc, id))?;
    let mut stand = match target {
        GrayTarget::Channel(c) => {
            let ch = work.state.channels.iter().find(|x| x.id == c).expect("checked");
            crate::channel::stand_in(size, ch)
        }
        GrayTarget::Mask => layermask::stand_in_native(&work.state.layers[idx]).ok_or_else(|| EngineError::NotAllowed("the layer has no mask".into()))?,
    };
    stand.id = id;
    stand.parent = work.state.layers[idx].parent;
    let (format, light) = (work.state.format, work.state.light());
    // 遮罩的替身本來就是文件精度;通道是 8 位元,要換格式。
    if matches!(target, GrayTarget::Channel(_)) {
        stand = stand_in_format(stand, format, light);
    }
    let real = std::mem::replace(&mut work.state.layers[idx], stand);
    let result = apply_inner(work, cmd, env);
    let mut stand = std::mem::replace(&mut work.state.layers[idx], real);
    let out = result?;
    // R = G = B = 亮度,寫回(RGBA8)。
    let deep_mask = matches!(target, GrayTarget::Mask);
    for t in stand.tiles.values_mut() {
        *t = TileData::from(if deep_mask { gray_tile(t, format.precision) } else { gray_tile_u8(t, format.precision) });
    }
    let area = stand.local_rect();
    match target {
        GrayTarget::Channel(c) => {
            let ch = work.state.channels.iter_mut().find(|x| x.id == c).expect("checked");
            crate::channel::sync(size, ch, &stand, area);
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
        }
        GrayTarget::Mask => {
            let l = work.state.layer_mut(id).ok_or(EngineError::LayerNotFound(env.doc, id))?;
            layermask::sync_tiles(l, &stand, area);
            let r = l.doc_rect();
            work.mark_dirty(r);
        }
    }
    Ok(out)
}

/// RGBA8 的替身圖層換成文件的儲存格式。
fn stand_in_format(mut stand: Layer, format: gimp_engine::PixelFormat, light: crate::linear::Light) -> Layer {
    use gimp_engine::Precision;
    if format.precision == Precision::U8 {
        return stand;
    }
    stand = stand.with_format(format, light);
    for t in stand.tiles.values_mut() {
        let mut out = Vec::with_capacity(t.len() / 4 * crate::state::storage_bpp(format));
        for p in t.chunks_exact(4) {
            for &c in p {
                if format.precision == Precision::U16 {
                    out.extend_from_slice(&(c as u16 * 257).to_le_bytes());
                } else {
                    out.extend_from_slice(&(c as f32 / 255.0).to_le_bytes());
                }
            }
        }
        *t = TileData::from(out);
    }
    stand
}

/// 替身圖層的一個分塊(文件的格式)→ RGBA8,R = G = B = 亮度(Rec. 709,對儲存值)、Alpha 255。
fn gray_tile_u8(tile: &[u8], precision: gimp_engine::Precision) -> Vec<u8> {
    let n = match precision {
        gimp_engine::Precision::U8 => 1,
        gimp_engine::Precision::U16 => 2,
        _ => 4,
    };
    let narrow = |v: &[u8]| match n {
        1 => v[0],
        2 => ((u16::from_le_bytes([v[0], v[1]]) as u32 * 255 + 32767) / 65535) as u8,
        _ => (f32::from_le_bytes([v[0], v[1], v[2], v[3]]) * 255.0 + 0.5) as u8,
    };
    gray_tile(tile, precision).chunks_exact(4 * n).flat_map(|p| { let v = narrow(p); [v, v, v, 255] }).collect()
}

/// 每個像素換成亮度:R = G = B,不透明,精度不變。
fn gray_tile(tile: &[u8], precision: gimp_engine::Precision) -> Vec<u8> {
    let rgb = |p: &[u8]| -> [f32; 3] {
        match precision {
            gimp_engine::Precision::U8 => [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0],
            gimp_engine::Precision::U16 => std::array::from_fn(|c| u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]) as f32 / 65535.0),
            _ => std::array::from_fn(|c| f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]])),
        }
    };
    let bpp = match precision {
        gimp_engine::Precision::U8 => 4,
        gimp_engine::Precision::U16 => 8,
        _ => 16,
    };
    tile.chunks_exact(bpp)
        .flat_map(|p| {
            let [r, g, b] = rgb(p);
            let y = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
            let sample = |v: f32| match precision {
                gimp_engine::Precision::U8 => vec![(v * 255.0 + 0.5) as u8],
                gimp_engine::Precision::U16 => ((v * 65535.0 + 0.5) as u16).to_le_bytes().to_vec(),
                _ => v.to_le_bytes().to_vec(),
            };
            let (v, one) = (sample(y), sample(1.0));
            [v.clone(), v.clone(), v, one].concat()
        })
        .collect()
}

/// `gimp_item_rename` + `gimp_item_tree_uniquefy_name` (gimpitem.c / gimpitemtree.c): an empty name becomes the
/// default, trailing whitespace goes, and a name another item has gets the next free "#n" (keeping leading zeros).
fn unique_name<'a>(others: impl Iterator<Item = &'a str> + Clone, name: &str, default: &str) -> String {
    let name = name.trim_end();
    let name = if name.is_empty() { default } else { name };
    let taken = |n: &str| others.clone().any(|o| o == n);
    if !taken(name) {
        return name.to_owned();
    }
    let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (mut base, mut number, mut width) = (name, 0u64, 1);
    if let Some(head) = name[..name.len() - digits].strip_suffix('#').filter(|_| digits > 0) {
        let tail = &name[name.len() - digits..];
        if tail.starts_with('0') {
            width = digits;
        }
        number = tail.parse().unwrap_or(0);
        base = head.strip_suffix(' ').unwrap_or(head);
    }
    loop {
        number += 1;
        let next = format!("{base} #{number:0width$}");
        if !taken(&next) {
            return next;
        }
    }
}

/// GEGL 運算的 `needs-alpha` 屬性(`gimp_drawable_filter_set_add_alpha`):套到沒有 alpha 色版的圖層時加上 alpha。
fn needs_alpha(procedure: &str) -> bool {
    matches!(procedure, "gimp:color-to-alpha" | "gegl:color-to-alpha" | "gimp:long-shadow" | "gegl:long-shadow")
}

mod layers;
mod channels;
mod vector;
mod geometry;
mod paint;
mod stroke;
use stroke::stroke_segment;
mod image;
mod effects;

fn apply_inner(work: &mut Work, cmd: Command, env: &Env<'_>) -> Result<CommandOutcome> {
    if work.state.format.precision != gimp_engine::Precision::U8 && !supports_16_bit(&cmd) {
        return Err(EngineError::NotAllowed("this operation does not support high bit depth images yet".into()));
    }
    if work.state.format.is_float() && !supports_float(&cmd) {
        return Err(EngineError::NotAllowed("this operation does not support floating point images yet".into()));
    }
    let mut out = CommandOutcome::default();
    match cmd {
        cmd @ (Command::WaveletDecompose { .. } | Command::ReplacePixels { .. } | Command::AddLayer { .. } | Command::NewLayer { .. } | Command::RemoveLayer { .. } | Command::DuplicateLayer { .. } | Command::MoveLayer { .. } | Command::MergeGroup { .. } | Command::AlignLayers { .. } | Command::SetLayer { .. } | Command::SetActiveLayer { .. } | Command::MergeDown { .. } | Command::MergeVisibleLayers { .. } | Command::AddAlphaChannel { .. } | Command::RemoveAlphaChannel { .. } | Command::FlattenImage { .. } | Command::NewLayerFromVisible { .. } | Command::MoveSelectedPixels { .. } | Command::CopyFloatSelection { .. } | Command::FloatSelection { .. } | Command::AnchorFloating { .. } | Command::CancelFloating { .. } | Command::FloatingToLayer { .. }) => layers::apply(work, cmd, env, &mut out)?,
        cmd @ (Command::SetActiveChannel { .. } | Command::SetChannelProps { .. } | Command::SetChannelLock { .. } | Command::FillChannel { .. } | Command::SetQuickMask { .. } | Command::SetQuickMaskColor { .. } | Command::SetQuickMaskStyle { .. } | Command::SetQuickMaskInverted { .. } | Command::SaveSelectionToChannel { .. } | Command::RenameChannel { .. } | Command::DuplicateChannel { .. } | Command::LayerFromChannel { .. } | Command::DeleteChannel { .. } | Command::NewChannel { .. } | Command::MoveChannel { .. } | Command::DistortSelection { .. } | Command::SetLayerMask { .. } | Command::SetVectorMask { .. } | Command::ApplyLayerMask { .. } | Command::SetMaskState { .. } | Command::FillMask { .. }) => channels::apply(work, cmd, env, &mut out)?,
        cmd @ (Command::AddTextLayer { .. } | Command::SetText { .. } | Command::AddVectorLayer { .. } | Command::SetVectorLayer { .. } | Command::Rasterize { .. } | Command::RevertRasterize { .. } | Command::EditPath { .. } | Command::SetActivePath { .. } | Command::SetItemColorTag { .. } | Command::SetPathLock { .. } | Command::SetPathVisible { .. } | Command::RenamePath { .. } | Command::DuplicatePath { .. } | Command::AddPath { .. } | Command::MovePath { .. } | Command::MergeVisiblePaths { .. } | Command::ImportPaths { .. } | Command::DeletePath { .. } | Command::SelectionToPath { .. } | Command::TextToPath { .. } | Command::TransformPath { .. } | Command::DrawShape { .. } | Command::FillPath { .. } | Command::StrokePath { .. }) => vector::apply(work, cmd, env, &mut out)?,
        cmd @ (Command::Transform { .. } | Command::Flip { .. } | Command::Warp { .. } | Command::FlipImage { .. } | Command::RotateImage { .. } | Command::TransformImage { .. } | Command::RotateImageBy { .. } | Command::FlipLayer { .. } | Command::RotateLayer { .. } | Command::ResizeLayer { .. } | Command::ScaleImage { .. } | Command::ScaleLayer { .. } | Command::Crop { .. } | Command::ResizeCanvas { .. } | Command::CropLayerToContent { .. } | Command::CropImageToContent { .. }) => geometry::apply(work, cmd, env, &mut out)?,
        cmd @ (Command::BucketFill { .. } | Command::PatternFill { .. } | Command::Gradient { .. } | Command::FillSelectionOutline { .. } | Command::Fill { .. } | Command::StrokeSelection { .. } | Command::StrokeBegin { .. } | Command::AirbrushBegin { .. } | Command::MyPaintBegin { .. } | Command::InkBegin { .. } | Command::AntiEraseBegin { .. } | Command::CloneBegin { .. } | Command::RetouchBegin { .. } | Command::StrokeWithBrush { .. } | Command::StrokeSegment { .. } | Command::StrokeStamp { .. } | Command::RetouchSetEffect { .. } | Command::StrokeEnd { .. }) => paint::apply(work, cmd, env)?,
        cmd @ (Command::SetMetadata { .. } | Command::AddGuide { .. } | Command::SetImageComment { .. } | Command::SetResolution { .. } | Command::AssignProfile { .. } | Command::ConvertProfile { .. } | Command::SetGrid { .. } | Command::AddSamplePoint { .. } | Command::MoveSamplePoint { .. } | Command::SetSamplePointMode { .. } | Command::RemoveSamplePoint { .. } | Command::MoveGuide { .. } | Command::RemoveGuide { .. } | Command::ConvertToIndexed { .. } | Command::EditColormap { .. } | Command::ConvertToRgb { .. } | Command::ConvertToGrayscale { .. } | Command::ConvertPrecision { .. } | Command::SetUseSrgbProfile { .. }) => image::apply(work, cmd, env, &mut out)?,
        cmd @ (Command::AddEffect { .. } | Command::SetEffect { .. } | Command::SetEffectBlend { .. } | Command::RemoveEffect { .. } | Command::MoveEffect { .. } | Command::MergeEffects { .. } | Command::ApplyFilter { .. } | Command::Call(..)) => effects::apply(work, cmd, env, &mut out)?,
        Command::Select { op, shape, .. } => {
            // 新的選取會先錨定浮動選取(GIMP 的選取工具同樣如此)。
            // 錨定會移除浮動圖層,所以參照它的來源圖層要先改指向錨定目標(像素已併入目標)。
            let shape = retarget_sources(&work.state, shape);
            anchor_floating(work, env)?;
            let size = work.state.size;
            let old = work.state.selection.clone();
            let result: Option<Selection> = match shape {
                SelectionShape::None => None,
                // 沒有選取時反選 = 全選(與 GIMP 相同)。
                SelectionShape::Invert => match &old {
                    Some(s) => s.invert(),
                    None => Some(Selection::all(size)),
                },
                SelectionShape::Feather { radius } if radius > 0.0 => old.as_deref().and_then(|s| s.feather(radius)),
                SelectionShape::Feather { .. } => return Ok(out),
                SelectionShape::Grow { radius } => old.as_deref().and_then(|s| s.grow(radius)),
                SelectionShape::Translate { dx: 0, dy: 0 } => return Ok(out),
                SelectionShape::Translate { dx, dy } => old.as_deref().and_then(|s| s.translate(dx, dy)),
                SelectionShape::Transform { matrix, interpolation } => match old.as_deref() {
                    Some(s) if matrix[6] != 0.0 || matrix[7] != 0.0 => {
                        let m = crate::transform::widen(matrix);
                        check_horizon(&m, s.bounds())?;
                        s.warped(&m, interpolation)
                    }
                    Some(s) => {
                        let affine = [matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5]];
                        s.transformed(&crate::transform::widen_affine(affine), interpolation)
                    }
                    None => None,
                },
                SelectionShape::Shrink { radius } => old.as_deref().and_then(|s| s.shrink(radius, false)),
                SelectionShape::Border { radius, style, edge_lock } => old.as_deref().and_then(|s| s.border(radius, style, edge_lock)),
                SelectionShape::Sharpen => old.as_deref().and_then(|s| s.sharpen()),
                SelectionShape::RemoveHoles => old.as_deref().and_then(|s| s.remove_holes()),
                shape => {
                    let new = new_selection(work, env, shape)?;
                    Selection::combine(old.as_deref(), op, new)
                }
            };
            if old.is_none() && result.is_none() {
                return Ok(out); // 沒有選取、結果也沒有:不建立歷史步驟
            }
            work.state.selection = result.map(Arc::new);
            work.selection_changed = true;
        }
        other => {
            return Err(EngineError::NotAllowed(format!("not implemented by the in-memory engine: {other:?}").chars().take(120).collect()));
        }
    }
    Ok(out)
}

/// 把 `layer` 上的選取剪成浮動選取並清除選取;回傳浮動圖層。
fn float_selection(work: &mut Work, env: &Env<'_>, layer: LayerId, cut_image: bool) -> Result<LayerId> {
    let id = work.new_layer_id();
    let selection = work.state.selection.clone();
    let light = work.state.light();
    let rect = crate::float::float_selection(&mut work.state, env.doc, layer, id, selection.as_ref(), light, cut_image)?;
    if work.state.selection.take().is_some() {
        work.selection_changed = true;
    }
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(id)
}

/// 有選取時先浮動,回傳要操作的圖層(浮動圖層或原圖層)。
fn float_if_selected(work: &mut Work, env: &Env<'_>, layer: LayerId, out: &mut CommandOutcome) -> Result<LayerId> {
    let l = work.layer(layer, env.doc)?;
    if work.state.selection.is_none() || l.floating_of.is_some() {
        return Ok(layer);
    }
    if !l.visible {
        return Err(EngineError::NotAllowed("layer is not visible".into()));
    }
    let id = float_selection(work, env, layer, true)?;
    out.created_layers.push(id);
    Ok(id)
}

/// 產生新形狀的選取(尚未與現有選取合併)。`Feathered` 先單獨羽化新形狀(GIMP 的
/// `gimp_channel_select_rectangle` 等:羽化 `add_on` 再 `gimp_channel_combine_buffer`)。
fn new_selection(work: &Work, env: &Env<'_>, shape: SelectionShape) -> Result<Option<Selection>> {
    let size = work.state.size;
    Ok(match shape {
        SelectionShape::All => Some(Selection::all(size)),
        SelectionShape::Rect(r) => Selection::rect(size, r),
        SelectionShape::Ellipse { rect, antialias } => Selection::ellipse(size, rect, antialias),
        // 半徑上限同 GIMP 工具的 `MIN (corner_radius, MIN (w / 2.0, h / 2.0))`(兩軸共用同一個上限,避免變成橢圓);
        // 沒有圓角時與矩形相同(`rx <= EPSILON`)。
        SelectionShape::RoundRect { rect, radius, antialias } => {
            let r = (radius.max(0.0) as f64).min(rect.w as f64 / 2.0).min(rect.h as f64 / 2.0);
            Selection::ellipse_rect(size, rect, r, r, antialias)
        }
        SelectionShape::Polygon { points, antialias } => Selection::polygon(size, &points, antialias),
        SelectionShape::Feathered { shape, radius } => {
            if !matches!(
                *shape,
                SelectionShape::Rect(_) | SelectionShape::Ellipse { .. } | SelectionShape::RoundRect { .. } | SelectionShape::All
                    | SelectionShape::Polygon { .. }
                    | SelectionShape::FromLayerAlpha(_) | SelectionShape::FromLayerMask(_) | SelectionShape::FromChannel(_) | SelectionShape::FromPath(_) | SelectionShape::Wand { .. }
            ) {
                return Err(EngineError::NotAllowed("only a new shape can be feathered".into()));
            }
            let new = new_selection(work, env, *shape)?;
            if radius > 0.0 { new.and_then(|s| s.feather(radius)) } else { new }
        }
        SelectionShape::Matting { layer, outline, strokes, engine, iterations, levels, active_levels } => {
            crate::matting::select(size, work.layer(layer, env.doc)?, &outline, &strokes, engine, iterations.clamp(1, 10), (levels.clamp(1, 10), active_levels.clamp(1, 10)), env.is_cancelled)?
        }
        SelectionShape::FromLayerAlpha(id) => {
            let l = work.layer(id, env.doc)?;
            // 沒有 Alpha 色版 = 整層都不透明。
            if l.has_alpha { Selection::from_layer_alpha(size, l) } else { Selection::rect(size, l.doc_rect()) }
        }
        SelectionShape::FromLayerMask(id) => layermask::to_selection(size, work.layer(id, env.doc)?)?,
        SelectionShape::FromPath(id) => {
            let p = work.state.paths.iter().find(|p| p.id == id).ok_or_else(|| EngineError::NotAllowed("the path does not exist".into()))?;
            if p.strokes.is_empty() {
                return Err(EngineError::NotAllowed("not enough points to select".into()));
            }
            crate::path::to_selection(size, &p.strokes)
        }
        SelectionShape::FromChannel(id) => {
            let c = work.state.channels.iter().find(|c| c.id == id).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            c.mask.as_deref().cloned()
        }
        SelectionShape::Wand { at, options, .. } if options.sample_merged => {
            let flat = crate::flatten8(&work.state);
            let mut src = FlatPixels { w: flat.size.w as i32, h: flat.size.h as i32, data: &flat.data };
            Selection::wand(size, &mut src, Point { x: 0, y: 0 }, at, &options)
        }
        SelectionShape::Wand { layer, at, options } => {
            let l = work.layer(layer, env.doc)?;
            Selection::wand(size, &mut LayerPixels::new(l), l.offset, at, &options)
        }
        SelectionShape::None
        | SelectionShape::Invert
        | SelectionShape::Feather { .. }
        | SelectionShape::Grow { .. }
        | SelectionShape::Translate { .. }
        | SelectionShape::Transform { .. }
        | SelectionShape::Border { .. }
        | SelectionShape::Sharpen
        | SelectionShape::RemoveHoles
        | SelectionShape::Shrink { .. } => return Err(EngineError::NotAllowed("not a new shape".into())),
    })
}

/// 錨定會移除浮動圖層,所以參照它的來源圖層要先改指向錨定目標(包含包在 `Feathered` 裡的)。
fn retarget_sources(state: &State, shape: SelectionShape) -> SelectionShape {
    match shape {
        SelectionShape::FromLayerAlpha(id) => SelectionShape::FromLayerAlpha(anchor_target(state, id)),
        SelectionShape::FromLayerMask(id) => SelectionShape::FromLayerMask(anchor_target(state, id)),
        SelectionShape::Wand { layer, at, options } => SelectionShape::Wand { layer: anchor_target(state, layer), at, options },
        SelectionShape::Matting { layer, outline, strokes, engine, iterations, levels, active_levels } => SelectionShape::Matting { layer: anchor_target(state, layer), outline, strokes, engine, iterations, levels, active_levels },
        SelectionShape::Feathered { shape, radius } => {
            SelectionShape::Feathered { shape: Box::new(retarget_sources(state, *shape)), radius }
        }
        other => other,
    }
}

/// `layer` 若是浮動圖層,回傳它錨定後會併入的圖層;否則原樣回傳。
fn anchor_target(state: &State, layer: LayerId) -> LayerId {
    state.layers.iter().find(|l| l.id == layer).and_then(|l| l.floating_of).unwrap_or(layer)
}

/// 有浮動選取就錨定;回傳是否有錨定。
fn anchor_floating(work: &mut Work, env: &Env<'_>) -> Result<bool> {
    if !crate::float::has_floating(&work.state) {
        return Ok(false);
    }
    let light = work.state.light();
    let rect = crate::float::anchor(&mut work.state, env.doc, light)?;
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(true)
}

/// `px` 是一個像素的儲存位元組(`Layer::bpp` 個:RGBA8 或小端 RGBA16)。
pub(crate) fn fill_layer(layer: &mut Layer, px: &[u8], sel: Option<&Selection>, light: Light) {
    let bpp = layer.bpp;
    debug_assert_eq!(px.len(), bpp);
    let Some(selection) = sel else {
        layer.fill_solid(px, false);
        return;
    };
    let (w, h) = (layer.size.w as i32, layer.size.h as i32);
    let off = layer.offset;
    for coord in Layer::coords_in(layer.local_rect()) {
        let (ox, oy) = (coord.tx * STORE_TILE as i32, coord.ty * STORE_TILE as i32);
        let mut fresh = vec![0u8; (STORE_TILE * STORE_TILE) as usize * bpp];
        let p4 = <[u8; 4]>::try_from(px).ok();
        for ly in 0..STORE_TILE as i32 {
            let y = oy + ly;
            for lx in 0..STORE_TILE as i32 {
                let x = ox + lx;
                if x < w && y < h {
                    let i = ((ly * STORE_TILE as i32 + lx) as usize) * bpp;
                    match p4 {
                        Some(p4) => fresh[i..i + 4].copy_from_slice(&p4),
                        None => fresh[i..i + bpp].copy_from_slice(px),
                    }
                }
            }
        }
        let tr = Layer::tile_rect(coord);
        let doc = Rect::new(tr.x + off.x, tr.y + off.y, STORE_TILE, STORE_TILE);
        let mut mask = vec![0u8; (STORE_TILE * STORE_TILE) as usize];
        selection.fill_mask(doc, &mut mask);
        let old = layer.tiles.get(&coord).map(|t| &t[..]);
        let data = if bpp == 16 {
            crate::selection::blend_tile_f32(old, &fresh, &mask)
        } else if bpp == 8 {
            crate::selection::blend_tile16(old, &fresh, &mask, light)
        } else {
            blend_tile(old, &fresh, &mask, light)
        };
        layer.tiles.insert(coord, Arc::from(data));
    }
}

/// 圖樣轉成文件的像素格式。
fn pattern_table(p: &gimp_engine::pattern::Pattern, format: gimp_engine::PixelFormat, light: Light) -> Vec<u8> {
    p.rgba.chunks_exact(4).flat_map(|c| color_px(format, light, Rgba { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a: c[3] as f32 / 255.0 })).collect()
}

/// `fill_layer`,但像素取自對齊影像原點、平鋪的 `table`(`size` 是圖樣寬高)。
fn fill_layer_tiled(layer: &mut Layer, table: &[u8], size: (u32, u32), sel: Option<&Selection>, light: Light) {
    let bpp = layer.bpp;
    let Some(selection) = sel else { return };
    let (w, h) = (layer.size.w as i32, layer.size.h as i32);
    let off = layer.offset;
    for coord in Layer::coords_in(layer.local_rect()) {
        let (ox, oy) = (coord.tx * STORE_TILE as i32, coord.ty * STORE_TILE as i32);
        let mut fresh = vec![0u8; (STORE_TILE * STORE_TILE) as usize * bpp];
        for ly in 0..STORE_TILE as i32 {
            let y = oy + ly;
            for lx in 0..STORE_TILE as i32 {
                let x = ox + lx;
                if x < w && y < h {
                    let i = ((ly * STORE_TILE as i32 + lx) as usize) * bpp;
                    let tx = (x + off.x).rem_euclid(size.0 as i32) as usize;
                    let ty = (y + off.y).rem_euclid(size.1 as i32) as usize;
                    let at = (ty * size.0 as usize + tx) * bpp;
                    fresh[i..i + bpp].copy_from_slice(&table[at..at + bpp]);
                }
            }
        }
        let tr = Layer::tile_rect(coord);
        let doc = Rect::new(tr.x + off.x, tr.y + off.y, STORE_TILE, STORE_TILE);
        let mut mask = vec![0u8; (STORE_TILE * STORE_TILE) as usize];
        selection.fill_mask(doc, &mut mask);
        let old = layer.tiles.get(&coord).map(|t| &t[..]);
        let data = if bpp == 16 {
            crate::selection::blend_tile_f32(old, &fresh, &mask)
        } else if bpp == 8 {
            crate::selection::blend_tile16(old, &fresh, &mask, light)
        } else {
            blend_tile(old, &fresh, &mask, light)
        };
        layer.tiles.insert(coord, Arc::from(data));
    }
}
// ───────────────────────── 程序執行 ─────────────────────────

fn run_procedure(
    work: &mut Work,
    env: &Env<'_>,
    call: &ProcedureCall,
    layer: Option<LayerId>,
    region: Option<Rect>,
) -> Result<Vec<Value>> {
    if call.name == crate::gegl_graph::NAME {
        let pipeline = call.args.iter().find_map(|(k, v)| match v {
            Value::String(s) if k == "string" => Some(s.as_str()),
            _ => None,
        });
        // 先整串解析完再動像素:打錯字不會套到一半。
        for step in crate::gegl_graph::parse(pipeline.unwrap_or(""), env.registry)? {
            run_procedure(work, env, &step, layer, region)?;
        }
        return Ok(Vec::new());
    }
    let proc = env.registry.get(&call.name).ok_or_else(|| EngineError::UnknownProcedure(call.name.clone()))?.clone();
    if proc.info().needs_layer {
        let id = layer.ok_or_else(|| EngineError::NotAllowed("this procedure needs a layer".into()))?;
        let l = work.layer(id, env.doc)?;
        if l.locked {
            return Err(EngineError::NotAllowed("layer is locked".into()));
        }
    }
    // 有選取時,只處理選取外框(圖層座標);寫入時引擎還會依遮罩混合,所以邊緣與羽化仍然正確。
    let region = match (&work.state.selection, layer.and_then(|id| work.state.layer(id))) {
        (Some(s), Some(l)) => {
            let b = s.bounds();
            let in_layer = Rect::new(b.x - l.offset.x, b.y - l.offset.y, b.w, b.h);
            Some(region.map_or(in_layer, |r| intersect(r, in_layer)))
        }
        _ => region,
    };
    let args: BTreeMap<String, Value> = call.args.iter().cloned().collect();
    let mut image = WorkImage { work, env };
    let mut cx = ProcedureContext {
        doc: Some(env.doc),
        layer,
        region,
        image: &mut image,
        progress: env.progress,
        is_cancelled: env.is_cancelled,
    };
    proc.run(&mut cx, &args)
}

/// 每像素儲存位元組數 → 程序看到的像素格式(灰階文件也是 RGBA,見 `layer_format`)。
pub(crate) fn storage_format(bpp: usize) -> PixelFormat {
    match bpp {
        16 => PixelFormat::RGBA_F32,
        8 => PixelFormat::RGBA16,
        _ => PixelFormat::RGBA8,
    }
}

/// `ImageAccess` 的實作:程序只能透過它碰像素,寫入自動標記髒區域。
struct WorkImage<'a, 'e> {
    work: &'a mut Work,
    env: &'a Env<'e>,
}

impl WorkImage<'_, '_> {
    fn layer(&self, id: LayerId) -> Result<&Layer> {
        self.work.state.layer(id).ok_or(EngineError::LayerNotFound(DocId(0), id))
    }
}

impl ImageAccess for WorkImage<'_, '_> {
    fn layers(&self) -> Result<Vec<LayerEntry>> {
        Ok(self.work.state.layers.iter().map(|l| LayerEntry { id: l.id, name: l.name.clone(), writable: l.kind == LayerKind::Raster && !l.locked }).collect())
    }

    fn call(&mut self, layer: LayerId, call: &ProcedureCall) -> Result<()> {
        // 外掛不能再叫外掛,免得互相呼叫停不下來。
        if call.name.starts_with("plugin:") {
            return Err(EngineError::NotAllowed("a plug-in cannot call a plug-in".into()));
        }
        if self.layer(layer)?.kind != LayerKind::Raster {
            return Err(EngineError::NotAllowed("only raster layers can be changed".into()));
        }
        run_procedure(self.work, self.env, call, Some(layer), None).map(|_| ())
    }

    fn tile_size(&self) -> u32 {
        STORE_TILE
    }

    fn layer_format(&self, layer: LayerId) -> Result<PixelFormat> {
        self.layer(layer)?;
        // 儲存永遠是 RGBA8;灰階文件的像素 R = G = B,所以回報文件的格式,程序才知道顏色要先轉灰階。
        Ok(self.work.state.format)
    }

    fn layer_color_space(&self, layer: LayerId) -> Result<gimp_engine::ColorSpace> {
        self.layer(layer)?;
        // 浮點文件交給程序的像素永遠是線性值(`State::light`),所以回報線性的傳遞函數。
        let mut cs = self.work.state.color_space;
        if self.work.state.format.is_float() {
            cs.transfer = gimp_engine::TransferFunction::Linear;
        }
        Ok(cs)
    }

    fn layer_rect(&self, layer: LayerId) -> Result<Rect> {
        Ok(self.layer(layer)?.local_rect())
    }

    fn layer_offset(&self, layer: LayerId) -> Result<Point> {
        Ok(self.layer(layer)?.offset)
    }

    fn read_tile(&self, layer: LayerId, coord: TileCoord) -> Result<Option<PixelTile>> {
        let l = self.layer(layer)?;
        // 儲存格式:RGBA8,或 16 位元文件的小端 RGBA16。
        let format = storage_format(l.bpp);
        Ok(l.tiles.get(&coord).map(|data| PixelTile {
            coord,
            rect: Layer::tile_rect(coord),
            format,
            data: data.clone(),
        }))
    }

    fn selection_tile(&self, layer: LayerId, coord: TileCoord) -> Result<Option<Vec<u8>>> {
        let offset = self.layer(layer)?.offset;
        let Some(selection) = &self.work.state.selection else { return Ok(None) };
        let r = Layer::tile_rect(coord);
        let mut mask = vec![0u8; (STORE_TILE * STORE_TILE) as usize];
        selection.fill_mask(Rect::new(r.x + offset.x, r.y + offset.y, STORE_TILE, STORE_TILE), &mut mask);
        Ok(Some(mask))
    }

    fn write_tile(&mut self, layer: LayerId, tile: &PixelTile) -> Result<()> {
        let light = self.work.state.light();
        let sel = self.work.state.selection.clone();
        let l = self.work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(DocId(0), layer))?;
        if tile.data.len() != (STORE_TILE * STORE_TILE) as usize * l.bpp {
            return Err(EngineError::InvalidArgument { name: "tile".into(), reason: "the tile does not match the layer's pixel format".into() });
        }
        let r = Layer::tile_rect(tile.coord);
        let doc = Rect::new(r.x + l.offset.x, r.y + l.offset.y, r.w, r.h);
        match &sel {
            None => {
                l.tiles.insert(tile.coord, tile.data.clone());
            }
            Some(s) => {
                let mut mask = vec![0u8; (STORE_TILE * STORE_TILE) as usize];
                s.fill_mask(Rect::new(doc.x, doc.y, STORE_TILE, STORE_TILE), &mut mask);
                if mask.iter().all(|&m| m == 0) {
                    return Ok(()); // 整塊都在選取之外:什麼都不寫
                }
                let old = l.tiles.get(&tile.coord).map(|t| &t[..]);
                let blended = if l.bpp == 16 {
                    crate::selection::blend_tile_f32(old, &tile.data, &mask)
                } else if l.bpp == 8 {
                    crate::selection::blend_tile16(old, &tile.data, &mask, light)
                } else {
                    blend_tile(old, &tile.data, &mask, light)
                };
                l.tiles.insert(tile.coord, Arc::from(blended));
            }
        }
        self.work.mark_dirty(doc);
        Ok(())
    }

    fn read_region(&self, layer: LayerId, region: Rect) -> Result<PixelBuffer> {
        let l = self.layer(layer)?;
        let bpp = l.bpp;
        let mut data = vec![0u8; (region.w * region.h) as usize * bpp];
        for coord in Layer::coords_in(region) {
            let Some(tile) = l.tiles.get(&coord) else { continue };
            let tr = Layer::tile_rect(coord);
            let (x0, y0) = (region.x.max(tr.x), region.y.max(tr.y));
            let (x1, y1) = ((region.x + region.w as i32).min(tr.x + tr.w as i32), (region.y + region.h as i32).min(tr.y + tr.h as i32));
            for y in y0..y1 {
                let src = ((y - tr.y) * STORE_TILE as i32 + (x0 - tr.x)) as usize * bpp;
                let dst = ((y - region.y) * region.w as i32 + (x0 - region.x)) as usize * bpp;
                let n = (x1 - x0) as usize * bpp;
                data[dst..dst + n].copy_from_slice(&tile[src..src + n]);
            }
        }
        let format = storage_format(bpp);
        Ok(PixelBuffer { size: Size { w: region.w, h: region.h }, format, data })
    }

    fn write_region(&mut self, layer: LayerId, at: Point, pixels: &PixelBuffer) -> Result<()> {
        let region = Rect::new(at.x, at.y, pixels.size.w, pixels.size.h);
        let light = self.work.state.light();
        let sel = self.work.state.selection.clone();
        let l = self.work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(DocId(0), layer))?;
        let bpp = l.bpp;
        if pixels.data.len() != (pixels.size.w * pixels.size.h) as usize * bpp {
            return Err(EngineError::InvalidArgument { name: "pixels".into(), reason: "the buffer does not match the layer's pixel format".into() });
        }
        let clip = intersect(region, l.local_rect());
        if clip.is_empty() {
            return Ok(());
        }
        let off = l.offset;
        for coord in Layer::coords_in(clip) {
            let tr = Layer::tile_rect(coord);
            let part = intersect(clip, tr);
            let mut mask = Vec::new();
            if let Some(s) = &sel {
                mask = vec![0u8; (part.w * part.h) as usize];
                s.fill_mask(Rect::new(part.x + off.x, part.y + off.y, part.w, part.h), &mut mask);
                if mask.iter().all(|&m| m == 0) {
                    continue;
                }
            }
            let tile = l.tile_for_write(coord);
            for y in part.y..part.y + part.h as i32 {
                let dst = ((y - tr.y) * STORE_TILE as i32 + (part.x - tr.x)) as usize * bpp;
                let src = ((y - region.y) * region.w as i32 + (part.x - region.x)) as usize * bpp;
                if sel.is_none() {
                    let n = part.w as usize * bpp;
                    tile[dst..dst + n].copy_from_slice(&pixels.data[src..src + n]);
                } else {
                    let mrow = ((y - part.y) as u32 * part.w) as usize;
                    for k in 0..part.w as usize {
                        let (d, s2) = (dst + k * bpp, src + k * bpp);
                        if bpp == 16 {
                            let rd = |b: &[u8]| -> [f32; 4] { std::array::from_fn(|c| f32::from_le_bytes([b[c * 4], b[c * 4 + 1], b[c * 4 + 2], b[c * 4 + 3]])) };
                            let r = crate::selection::blend_px_f32(rd(&tile[d..d + 16]), rd(&pixels.data[s2..s2 + 16]), mask[mrow + k]);
                            for c in 0..4 {
                                tile[d + c * 4..d + c * 4 + 4].copy_from_slice(&r[c].to_le_bytes());
                            }
                            continue;
                        }
                        if bpp == 8 {
                            let rd = |b: &[u8]| -> [u16; 4] { std::array::from_fn(|c| u16::from_le_bytes([b[c * 2], b[c * 2 + 1]])) };
                            let r = crate::selection::blend_px16(rd(&tile[d..d + 8]), rd(&pixels.data[s2..s2 + 8]), mask[mrow + k], light);
                            for c in 0..4 {
                                tile[d + c * 2..d + c * 2 + 2].copy_from_slice(&r[c].to_le_bytes());
                            }
                            continue;
                        }
                        let r = blend_px(
                            [tile[d], tile[d + 1], tile[d + 2], tile[d + 3]],
                            [pixels.data[s2], pixels.data[s2 + 1], pixels.data[s2 + 2], pixels.data[s2 + 3]],
                            mask[mrow + k],
                            light,
                        );
                        tile[d..d + 4].copy_from_slice(&r);
                    }
                }
            }
        }
        let doc = Rect::new(clip.x + l.offset.x, clip.y + l.offset.y, clip.w, clip.h);
        self.work.mark_dirty(doc);
        Ok(())
    }
}

pub fn intersect(a: Rect, b: Rect) -> Rect {
    // 與 `Rect::intersect` 的差別:不重疊時回傳原點的空矩形。
    let r = a.intersect(b);
    if r.is_empty() { Rect::new(0, 0, 0, 0) } else { r }
}

fn find_path_mut(state: &mut State, id: gimp_engine::PathId) -> Result<&mut gimp_engine::PathInfo> {
    state.paths.iter_mut().find(|p| p.id == id).ok_or_else(|| EngineError::NotAllowed("the path does not exist".into()))
}

/// 用 `color` 畫 `mask`(路徑的填色或描線範圍),再受目前的選取範圍限制(`gimp_drawable_fill_path` / `stroke_path`)。
fn paint_path_mask(work: &mut Work, env: &Env, layer: LayerId, color: Rgba, pattern: Option<&gimp_engine::pattern::Pattern>, mask: Option<Selection>) -> Result<()> {
    let rect = {
        let l = work.layer(layer, env.doc)?;
        if l.locked {
            return Err(EngineError::NotAllowed("layer is locked".into()));
        }
        l.doc_rect()
    };
    let mask = match work.state.selection.as_deref() {
        Some(sel) => Selection::combine(Some(sel), gimp_engine::command::SelectionOp::Intersect, mask),
        None => mask,
    };
    if let Some(mask) = mask {
        let light = work.state.light();
        let format = work.state.format;
        let target = work.state.layer_mut(layer).expect("checked");
        match pattern {
            Some(p) => fill_layer_tiled(target, &pattern_table(p, format, light), (p.w, p.h), Some(&mask), light),
            None => fill_layer(target, &color_px(format, light, color), Some(&mask), light),
        }
        work.mark_dirty(rect);
    }
    Ok(())
}

fn find_channel(state: &State, id: gimp_engine::ChannelId) -> Result<&crate::channel::Channel> {
    state.channels.iter().find(|c| c.id == id).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))
}

/// `gimp_image_set_quick_mask_state`:開啟時把選取範圍複製成「Quick Mask」通道(沒有同名通道才建立)、清掉選取範圍、
/// 讓它成為編輯目標;關閉時把通道變成選取範圍並刪掉通道。
/// 未對齊:開啟時有浮動選取會被拒絕(GIMP 先把它轉成圖層);沒有記住開啟前選的是哪些圖層。
fn set_quick_mask(work: &mut Work, enabled: bool) -> Result<()> {
    use crate::channel::{Channel, QUICK_MASK_NAME};
    if work.state.quick_mask == enabled {
        return Ok(());
    }
    let size = work.state.size;
    let full = Rect::new(0, 0, size.w, size.h);
    let at = work.state.channels.iter().position(|c| c.name == QUICK_MASK_NAME);
    let inverted = work.state.quick_mask_inverted;
    let invert = |m: Option<std::sync::Arc<Selection>>| m.as_deref().map_or_else(|| Some(Selection::all(size)), Selection::invert).map(std::sync::Arc::new);
    if enabled {
        // GIMP(`gimp_image_set_quick_mask_state`):浮動選取先轉成一般圖層。
        if crate::float::has_floating(&work.state) {
            let rect = crate::float::to_layer(&mut work.state)?;
            work.mark_dirty(rect);
        }
        let id = match at {
            Some(i) => work.state.channels[i].id,
            None => {
                let id = crate::channel::next_id(&work.state.channels);
                let mut mask = work.state.selection.take();
                if inverted {
                    mask = invert(mask);
                }
                let mut c = Channel::saved(id, QUICK_MASK_NAME.into(), mask);
                c.color = work.state.quick_mask_color;
                c.visible = true;
                work.state.channels.push(c);
                id
            }
        };
        work.state.active_channel = Some(id);
    } else if let Some(i) = at {
        let mut c = work.state.channels.remove(i);
        if inverted {
            c.mask = invert(c.mask);
        }
        work.state.selection = c.mask;
        work.state.active_channel = None;
    }
    work.state.quick_mask = enabled;
    work.selection_changed = true;
    work.mark_dirty(full);
    work.mark_structure();
    Ok(())
}

/// 每條折線畫一筆。
fn stroke_lines(work: &mut Work, env: &Env<'_>, layer: LayerId, lines: Vec<Vec<(f32, f32)>>, brush: &gimp_engine::command::BrushSettings, emulate: bool) -> Result<()> {
    for pts in lines {
        apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush: brush.clone() }, env)?;
        let pts = if emulate { resample(&pts) } else { pts };
        let mut samples: Vec<StrokeSample> = pts.iter().enumerate().map(|(i, &pos)| StrokeSample { pos, pressure: 1.0, tilt: (0.0, 0.0), time_ms: i as u32 * 10 }).collect();
        if emulate {
            emulate_pressure(&mut samples);
            let length = pts.windows(2).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).sum::<f32>();
            if let Some(stroke) = work.stroke.as_mut() {
                stroke.velocity_over = (length > 0.0).then_some(length);
            }
        }
        let r = stroke_segment(work, &samples, env.doc, false);
        work.stroke = None;
        r?;
    }
    Ok(())
}

/// 折線每隔約 1 像素取一點。GIMP 的斜坡依點的序號計算,而它的點來自曲線細分(直線上只有少數幾點);
/// 這裡改成等距取點,讓斜坡依長度平均分布。
fn resample(line: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = line.first().copied().into_iter().collect();
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        let steps = (b.0 - a.0).hypot(b.1 - a.1).ceil().max(1.0) as usize;
        out.extend((1..=steps).map(|k| {
            let t = k as f32 / steps as f32;
            (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
        }));
    }
    out
}

/// `gimp_paint_core_stroke_emulate_dynamics`(`app/paint/gimppaintcore-stroke.c`,GPL-3.0-or-later)的壓力:
/// 前三分之一由 0 升起,後三分之一由 1 降下。速度(沿全程 0 到 1)由 `Stroke::velocity_over` 給。
fn emulate_pressure(samples: &mut [StrokeSample]) {
    let n = samples.len();
    let ramp = n / 3;
    if ramp == 0 {
        return;
    }
    let slope = 1.0 / ramp as f32;
    for i in 0..ramp {
        samples[i].pressure = i as f32 * slope;
    }
    for i in n - ramp..n {
        samples[i].pressure = 1.0 - (i - (n - ramp)) as f32 * slope;
    }
}

/// 外框折線接回起點。
fn closed_outline(sel: &Selection) -> Vec<Vec<(f32, f32)>> {
    sel.outline().iter().filter(|l| !l.is_empty()).map(|l| l.iter().chain(l.first()).map(|p| (p.x as f32, p.y as f32)).collect()).collect()
}

/// 線稿填色的 *Stroke borders*:沿填色區域(羽化前)的邊界用 `brush` 以白色描在暫存圖層上,
/// 描到的地方併進(羽化後的)區域。依 GIMP(GPL-3.0-or-later)`app/core/gimpdrawable-bucket-fill.c` 的
/// `gimp_drawable_get_line_art_fill_buffer`(`line_art_stroke`)。暫存圖層用完後整個狀態還原。
#[allow(clippy::too_many_arguments)]
fn stroked_fill(work: &mut Work, env: &Env<'_>, layer: LayerId, at: Option<Point>, also: &[Point], color: Option<&[u8]>, options: &gimp_engine::command::WandOptions, border: Option<Box<gimp_engine::command::BrushSettings>>) -> Result<Option<Selection>> {
    use gimp_engine::command::{LayerPosition, SelectionOp, SelectionShape};
    let (Some(brush), Some(at), true) = (border, at, options.line_art.is_some()) else { return Ok(None) };
    let Some(region) = crate::bucket::line_art_mask(&work.state, layer, at, also, color, options) else { return Ok(None) };
    let lines = closed_outline(&region);
    let feathered = if options.feather_radius > 0.0 { region.feather(options.feather_radius) } else { Some(region) };
    let Some(feathered) = feathered else { return Ok(None) };
    let saved = work.state.clone();
    let doc = env.doc;
    let result = (|| -> Result<Option<Selection>> {
        let id = apply_inner(work, Command::AddLayer { doc, name: "Stroke Border Scratch Layer".into(), kind: LayerKind::Raster, at: LayerPosition::Top }, env)?.created_layers[0];
        work.state.selection = None;
        work.state.active_channel = None;
        let mut brush = *brush;
        brush.color = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        brush.opacity = 1.0;
        brush.erase = false;
        brush.mode = Default::default();
        stroke_lines(work, env, id, lines, &brush, false)?;
        work.state.selection = Some(std::sync::Arc::new(feathered));
        apply_inner(work, Command::Select { doc, op: SelectionOp::Add, shape: SelectionShape::FromLayerAlpha(id) }, env)?;
        Ok(work.state.selection.as_deref().cloned())
    })();
    work.state = saved;
    result
}

/// 投影變形不可讓整個 `area` 跑到地平線後面(部分越過時裁切)。
fn check_horizon(m: &crate::transform::Matrix, area: Rect) -> Result<()> {
    if crate::transform::polygon(m, area).is_empty() {
        return Err(EngineError::NotAllowed("the transformation goes past the horizon".into()));
    }
    Ok(())
}

// ───────────────────────── 筆刷 ─────────────────────────
