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
use crate::state::{tile_mut, Layer, State, TileData, STORE_TILE};

/// 一筆進行中的筆劃。
struct Stroke {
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
            // 不裁切的濾鏡往外長:各濾鏡的取樣半徑累加。群組、有圖層遮罩或濾鏡遮罩時維持裁切(遮罩是圖層大小)。
            // 裁切的濾鏡不取樣鄰近像素(色彩類)時不影響外擴;會取樣的話整串維持裁切(還不能逐個濾鏡裁切)。
            let grow = if group { 0 } else { effects_grow(env, &source, &effects) };
            let old_grow = old.as_ref().map_or(0, |e| e.grow);
            if grow == old_grow && refresh_tiles(work, env, i, old, &source, from, &effects, grow)? {
                continue;
            }
            let (kept, area) = (source.tiles.clone(), source.doc_rect());
            let mut input = source;
            grow_layer(&mut input, grow);
            let tiles = run_effects(work, env, input, &effects, &[])?;
            work.mark_dirty(rect.inflate(grow.max(old_grow)));
            Some(std::sync::Arc::new(crate::state::Effected { from, tiles, source: kept, effects, area, grow }))
        };
        work.state.layers[i].effected = effected;
        work.mark_dirty(rect);
    }
    Ok(())
}

/// 不裁切的濾鏡往外長多少像素:各濾鏡的取樣半徑累加。有圖層遮罩或濾鏡遮罩時維持裁切(遮罩是圖層大小)。
/// 裁切的濾鏡不取樣鄰近像素(色彩類)時不影響外擴;會取樣的話整串維持裁切(還不能逐個濾鏡裁切)。
fn effects_grow(env: &Env<'_>, layer: &Layer, effects: &[gimp_engine::EffectInfo]) -> u32 {
    let margin = |e: &gimp_engine::EffectInfo| env.registry.get(&e.procedure).and_then(|p| p.tile_margin(&e.args.iter().cloned().collect())).unwrap_or(0);
    if layer.mask.is_some() || effects.iter().any(|e| e.mask.is_some() || (e.clip && margin(e) > 0)) {
        return 0;
    }
    effects.iter().filter(|e| !e.clip).map(margin).fold(0u32, u32::saturating_add).min(4096)
}

/// 往四邊各加 `grow` 像素。
fn grow_layer(layer: &mut Layer, grow: u32) {
    if grow > 0 {
        let keep = Rect::new(-(grow as i32), -(grow as i32), layer.size.w + 2 * grow, layer.size.h + 2 * grow);
        crate::crop::resize_layer(layer, keep);
    }
}

/// 只依像素本身、與位置和其他像素無關的濾鏡。
const POINTWISE: [&str; 10] = [
    "gimp:invert", "gimp:brightness-contrast", "gimp:curves", "gimp:levels", "gimp:hue-saturation",
    "gimp:color-balance", "gimp:colorize", "gimp:posterize", "gimp:threshold", "gimp:desaturate",
];

/// 只重算原始像素(`layer`:圖層本身,或群組的合成結果)變了的分塊。全是逐像素濾鏡時,每個分塊當成一個分塊大小的
/// 小圖層跑效果堆疊;有鄰域濾鏡時只算受影響的分塊。`grow` 是不裁切的濾鏡讓圖層四邊各長多少
/// (舊結果必須是用同樣的值算的)。不適用時回傳 `false`。
#[allow(clippy::too_many_arguments)]
fn refresh_tiles(work: &mut Work, env: &Env<'_>, i: usize, old: Option<std::sync::Arc<crate::state::Effected>>, layer: &Layer, from: u64, effects: &[gimp_engine::EffectInfo], grow: u32) -> Result<bool> {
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
        let g = grow as i32;
        let full = Rect::new(0, 0, layer.size.w + 2 * grow, layer.size.h + 2 * grow);
        let moved: Vec<Rect> = changed
            .iter()
            .map(|&t| {
                let r = Layer::tile_rect(t);
                Rect::new(r.x + g, r.y + g, r.w, r.h)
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
            let mut computed = run_effects(work, env, input, effects, &regions)?;
            for (&coord, region) in affected.iter().zip(rects) {
                match computed.remove(&coord) {
                    Some(t) => tiles.insert(coord, t),
                    None => tiles.remove(&coord),
                };
                work.mark_dirty(Rect::new(layer.offset.x - g + region.x, layer.offset.y - g + region.y, region.w, region.h));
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
        match run_effects(work, env, part, effects, &[])?.remove(&origin) {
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
/// 空的就是整層。
fn run_effects(work: &Work, env: &Env<'_>, mut layer: Layer, effects: &[gimp_engine::EffectInfo], regions: &[Rect]) -> Result<std::collections::HashMap<TileCoord, TileData>> {
    let id = layer.id;
    (layer.locked, layer.parent, layer.floating_of, layer.effected) = (false, None, None, None);
    layer.effects.clear();
    let mut state = work.state.clone();
    state.layers = vec![layer];
    (state.selection, state.active) = (None, Some(id));
    let mut alone = Work::new(state, work.next_layer_id.clone());
    alone.background = work.background;
    for (n, e) in effects.iter().enumerate() {
        let before = alone.state.layers[0].clone();
        let call = ProcedureCall { name: e.procedure.clone(), args: e.args.clone() };
        run_procedure(&mut alone, env, &call, Some(id), regions.get(n).copied())?;
        if e.opacity < 1.0 || e.mode.is_some() || e.mask.is_some() {
            blend_effect(&mut alone, env, before, e)?;
        }
    }
    Ok(alone.state.layers.remove(0).tiles)
}

/// 濾鏡遮罩在一個分塊上的值(乘過不透明度);遮罩以外是 0。
fn effect_weight(e: &gimp_engine::EffectInfo, coord: TileCoord) -> Vec<u8> {
    let t = STORE_TILE as i32;
    let opacity = e.opacity.clamp(0.0, 1.0);
    let flat = (opacity * 255.0).round() as u8;
    let Some(mask) = &e.mask else { return vec![flat; (t * t) as usize] };
    let (w, h) = (mask.size.w as i32, mask.size.h as i32);
    let r = Layer::tile_rect(coord);
    (0..t * t)
        .map(|i| {
            let (x, y) = (r.x + i % t, r.y + i / t);
            let v = if x >= 0 && y >= 0 && x < w && y < h { mask.data[(y * w + x) as usize] } else { 0 };
            (v as f32 * opacity).round() as u8
        })
        .collect()
}

/// 濾鏡結果(`alone` 唯一的圖層)依不透明度、混合模式與遮罩蓋回輸入(`before`)。
/// Replace 用選取範圍的分塊混合;其他模式把結果當成上層圖層向下合併。
fn blend_effect(alone: &mut Work, env: &Env<'_>, before: Layer, e: &gimp_engine::EffectInfo) -> Result<()> {
    let light = alone.state.light();
    let mut after = alone.state.layers.remove(0);
    let coords: std::collections::HashSet<TileCoord> = before.tiles.keys().chain(after.tiles.keys()).copied().collect();
    let Some(mode) = e.mode else {
        let empty = vec![0u8; (STORE_TILE * STORE_TILE) as usize * before.bpp];
        for coord in coords {
            let mask = effect_weight(e, coord);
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
        for (y, row) in data.chunks_exact_mut(after.size.w as usize).enumerate().take(m.size.h as usize) {
            let n = row.len().min(m.size.w as usize);
            row[..n].copy_from_slice(&m.data[y * m.size.w as usize..][..n]);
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
        if matches!(cmd, Command::Fill { .. } | Command::BucketFill { .. } | Command::PatternFill { .. } | Command::Gradient { .. } | Command::StrokeSelection { .. } | Command::FillPath { .. } | Command::StrokePath { .. }) {
            if let Some(target) = gray_target(work, id) {
                return apply_on_gray(work, cmd, env, id, target);
            }
        }
        // 群組的遮罩可以用筆刷畫(編輯目標是遮罩時)。
        let mask_brush = matches!(cmd, Command::StrokeBegin { .. } | Command::StrokeWithBrush { .. }) && work.state.layer(id).is_some_and(|l| l.mask.as_ref().is_some_and(|m| m.edit));
        if !mask_brush && work.state.layer(id).is_some_and(|l| l.kind == LayerKind::Group) {
            return Err(EngineError::NotAllowed("a layer group has no pixels of its own".into()));
        }
    }
    // 鎖定向下傳給群組裡的圖層(`gimp_item_real_is_content_locked` / `_position_locked`)。`Copy` 只讀像素。
    if let Some(id) = crate::group::pixel_target(&cmd).filter(|_| !matches!(cmd, Command::Copy { .. })) {
        if locked_in(&work.state, id, |l| l.locked) {
            return Err(EngineError::NotAllowed("layer is locked".into()));
        }
    }
    if let Some(id) = moves_layer(&cmd) {
        if locked_in(&work.state, id, |l| l.flags.lock_position) {
            return Err(EngineError::NotAllowed("layer position is locked".into()));
        }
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

fn apply_inner(work: &mut Work, cmd: Command, env: &Env<'_>) -> Result<CommandOutcome> {
    if work.state.format.precision != gimp_engine::Precision::U8 && !supports_16_bit(&cmd) {
        return Err(EngineError::NotAllowed("this operation does not support high bit depth images yet".into()));
    }
    if work.state.format.is_float() && !supports_float(&cmd) {
        return Err(EngineError::NotAllowed("this operation does not support floating point images yet".into()));
    }
    let mut out = CommandOutcome::default();
    match cmd {
        Command::WaveletDecompose { doc, layer, scales, create_group, create_masks } => {
            let source = work.layer(layer, doc)?;
            if source.kind == LayerKind::Group || source.bpp != 4 || source.raw {
                return Err(EngineError::NotAllowed("wavelet decompose needs an 8-bit non-group layer".into()));
            }
            let (size, offset) = (source.size, source.offset);
            let (w, h) = (size.w as usize, size.h as usize);
            let mut current = crate::layer_pixels(source).data;
            let mut details = Vec::new();
            for level in 0..scales.clamp(1, 7) {
                let blurred = crate::wavelet::blur(&current, w, h, 1 << level);
                details.push(crate::wavelet::extract(&current, &blurred));
                current = blurred;
            }
            let at = if create_group {
                let group = apply_inner(work, Command::AddLayer { doc, name: "Decomposition".into(), kind: LayerKind::Group, at: LayerPosition::Above(layer) }, env)?.created_layers[0];
                out.created_layers.push(group);
                LayerPosition::IntoGroup(group)
            } else {
                LayerPosition::Above(layer)
            };
            // 由下往上建:剩餘層、最粗的細節 … 最細的細節。
            let count = details.len();
            let mut previous = None;
            for (index, pixels) in std::iter::once(current).chain(details.into_iter().rev()).enumerate() {
                let name = if index == 0 { "Residual".to_owned() } else { format!("Scale {}", count + 1 - index) };
                let at = match previous {
                    Some(below) if !create_group => LayerPosition::Above(below),
                    _ => at,
                };
                let id = apply_inner(work, Command::AddLayer { doc, name, kind: LayerKind::Raster, at }, env)?.created_layers[0];
                let new = work.state.layer_mut(id).ok_or(EngineError::LayerNotFound(doc, id))?;
                crate::imgxform::set_pixels(new, size, &pixels);
                new.offset = offset;
                if index > 0 {
                    new.blend = gimp_engine::BlendMode::LegacyGrainMerge;
                    if create_masks {
                        apply_inner(work, Command::SetLayerMask { doc, layer: id, mask: Some(gimp_engine::command::MaskInit::White), invert: false }, env)?;
                    }
                }
                previous = Some(id);
                out.created_layers.push(id);
            }
            work.mark_dirty(Rect::new(offset.x, offset.y, size.w, size.h));
            work.mark_structure();
        }
        Command::ReplacePixels { doc, layer, size, rgba, keep_alpha } => {
            let source = work.layer(layer, doc)?;
            if source.size != size || source.bpp != 4 || source.raw || rgba.len() != size.w as usize * size.h as usize * 4 {
                return Err(EngineError::NotAllowed("the source layer has changed since it was decomposed".into()));
            }
            let mut data = rgba.as_ref().clone();
            if keep_alpha {
                for (new, old) in data.chunks_exact_mut(4).zip(crate::layer_pixels(source).data.chunks_exact(4)) {
                    new[3] = old[3];
                }
            }
            let offset = source.offset;
            let target = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
            crate::imgxform::set_pixels(target, size, &data);
            work.mark_dirty(Rect::new(offset.x, offset.y, size.w, size.h));
        }
        Command::SetMetadata { values, .. } => {
            work.state.extra = std::sync::Arc::new(crate::metadata::with_fields(&work.state.extra, &values));
            work.mark_structure();
        }
        Command::AddLayer { name, kind, at, .. } => {
            if !matches!(kind, LayerKind::Raster | LayerKind::Group) {
                return Err(EngineError::NotAllowed("only raster layers and layer groups can be added this way".into()));
            }
            let mut layer = Layer::new(work.new_layer_id(), name, work.state.size).with_format(work.state.format, work.state.light());
            if kind == LayerKind::Group {
                layer.kind = LayerKind::Group;
                layer.size = Size { w: 0, h: 0 };
            }
            out.created_layers.push(layer.id);
            work.state.active = Some(layer.id);
            work.insert_at(layer, at, env.doc)?;
            work.mark_structure();
        }
        Command::NewLayer { name, at, size, offset, opacity, blend, fill, .. } => {
            if size.w < 1 || size.h < 1 || size.w > 262_144 || size.h > 262_144 {
                return Err(EngineError::NotAllowed("the layer size is out of range".into()));
            }
            let (format, light) = (work.state.format, work.state.light());
            let mut layer = Layer::new(work.new_layer_id(), name, size).with_format(format, light);
            (layer.offset, layer.opacity, layer.blend) = (offset, opacity.clamp(0.0, 1.0), blend);
            if let Some(color) = fill {
                layer.fill_solid(&color_px(format, light, color), false);
            }
            out.created_layers.push(layer.id);
            work.state.active = Some(layer.id);
            let area = layer.doc_rect();
            work.insert_at(layer, at, env.doc)?;
            work.mark_dirty(area);
            work.mark_structure();
        }
        Command::AddTextLayer { mut text, at, .. } => {
            text.dpi = work.state.resolution.y as f32;
            let r = crate::text::render(&text)?;
            let name: String = text.text.lines().next().unwrap_or("Text").chars().take(48).collect();
            let (format, light) = (work.state.format, work.state.light());
            let mut layer = Layer::new(work.new_layer_id(), name, r.size).with_format(format, light);
            layer.kind = LayerKind::Text;
            layer.offset = at;
            crate::text::paint(&mut layer, &r, text.color, format, light);
            layer.text = Some(std::sync::Arc::new(text));
            out.created_layers.push(layer.id);
            // GIMP 把新圖層放在目前圖層的上面。
            let position = match work.state.active.filter(|&a| work.state.index_of(a).is_some()) {
                Some(above) => gimp_engine::command::LayerPosition::Above(above),
                None => gimp_engine::command::LayerPosition::Top,
            };
            work.state.active = Some(layer.id);
            work.mark_dirty(layer.doc_rect());
            work.insert_at(layer, position, env.doc)?;
            work.mark_structure();
        }
        Command::SetText { layer, mut text, .. } => {
            text.dpi = work.state.resolution.y as f32;
            let (format, light) = (work.state.format, work.state.light());
            let before = {
                let l = work.layer(layer, env.doc)?;
                if l.text.is_none() {
                    return Err(EngineError::NotAllowed("the layer is not a text layer".into()));
                }
                if l.locked {
                    return Err(EngineError::NotAllowed("layer is locked".into()));
                }
                l.doc_rect()
            };
            let r = crate::text::render(&text)?;
            let l = work.state.layer_mut(layer).expect("checked");
            crate::text::paint(l, &r, text.color, format, light);
            l.name = text.text.lines().next().unwrap_or("Text").chars().take(48).collect();
            l.text = Some(std::sync::Arc::new(text));
            let after = l.doc_rect();
            work.mark_dirty(before);
            work.mark_dirty(after);
            work.mark_structure();
        }
        Command::AddVectorLayer { params, .. } => {
            let path = find_path_mut(&mut work.state, params.path)?;
            let (name, strokes) = (path.name.clone(), path.strokes.clone());
            let (canvas, format, light) = (work.state.size, work.state.format, work.state.light());
            let mut layer = Layer::new(work.new_layer_id(), name, canvas).with_format(format, light);
            crate::vector::render(&mut layer, std::sync::Arc::new(params), strokes, canvas, format, light);
            out.created_layers.push(layer.id);
            let position = match work.state.active.filter(|&a| work.state.index_of(a).is_some()) {
                Some(above) => gimp_engine::command::LayerPosition::Above(above),
                None => gimp_engine::command::LayerPosition::Top,
            };
            work.state.active = Some(layer.id);
            work.mark_dirty(layer.doc_rect());
            work.insert_at(layer, position, env.doc)?;
            work.mark_structure();
        }
        Command::SetVectorLayer { layer, params, .. } => {
            let strokes = find_path_mut(&mut work.state, params.path)?.strokes.clone();
            let (canvas, format, light) = (work.state.size, work.state.format, work.state.light());
            let l = work.layer(layer, env.doc)?;
            if l.vector.is_none() {
                return Err(EngineError::NotAllowed("the layer is not a vector layer".into()));
            }
            if l.locked {
                return Err(EngineError::NotAllowed("layer is locked".into()));
            }
            let before = l.doc_rect();
            let l = work.state.layer_mut(layer).expect("checked");
            crate::vector::render(l, std::sync::Arc::new(params), strokes, canvas, format, light);
            let after = l.doc_rect();
            work.mark_dirty(before);
            work.mark_dirty(after);
            work.mark_structure();
        }
        Command::RemoveLayer { layer, .. } => {
            crate::group::remove_layer(work, layer, env.doc)?;
            work.mark_structure();
        }
        Command::DuplicateLayer { layer, .. } => {
            crate::group::duplicate_layer(work, layer, env.doc, &mut out)?;
            work.mark_structure();
        }
        Command::MoveLayer { layer, to, .. } => {
            crate::group::move_layer(work, layer, to, env.doc)?;
            work.mark_structure();
        }
        Command::MergeGroup { layer, .. } => {
            crate::group::merge_group(work, layer, env.doc, &mut out)?;
            work.mark_structure();
        }
        Command::AlignLayers { layers, guides, paths, kind, reference, anchor, contents, .. } => {
            use crate::align::Item;
            let items: Vec<Item> = layers.into_iter().map(Item::Layer).chain(guides.into_iter().map(Item::Guide)).chain(paths.into_iter().map(Item::Path)).collect();
            for (item, dx, dy) in crate::align::translations(&work.state, env.doc, &items, kind, reference, anchor, contents)? {
                match item {
                    Item::Layer(layer) => {
                        let o = work.state.layer(layer).expect("measured above").offset;
                        let patch = gimp_engine::command::LayerPatch { offset: Some(Point { x: o.x + dx, y: o.y + dy }), ..Default::default() };
                        apply_inner(work, Command::SetLayer { doc: env.doc, layer, patch }, env)?;
                    }
                    Item::Guide(guide) => {
                        let g = work.state.guides.iter().find(|g| g.id == guide).expect("measured above");
                        let position = g.position + if g.orientation == Orientation::Vertical { dx } else { dy };
                        apply_inner(work, Command::MoveGuide { doc: env.doc, guide, position }, env)?;
                    }
                    Item::Path(id) => {
                        let path = find_path_mut(&mut work.state, id)?;
                        if path.locks.position {
                            return Err(EngineError::NotAllowed("the path is locked".into()));
                        }
                        for n in path.strokes.iter_mut().flat_map(|s| &mut s.nodes) {
                            for p in [&mut n.pos, &mut n.handle_in, &mut n.handle_out] {
                                *p = (p.0 + dx as f32, p.1 + dy as f32);
                            }
                        }
                        work.mark_structure();
                    }
                }
            }
        }
        Command::SetLayer { layer, mut patch, .. } => {
            // 群組的位置由子層決定:移動群組 = 把所有後代平移同樣的距離。
            let group = work.state.layer(layer).filter(|l| l.kind == LayerKind::Group).map(|l| l.offset);
            if let (Some(from), Some(to)) = (group, patch.offset.filter(|_| group.is_some())) {
                patch.offset = None;
                let idx = work.state.index_of(layer).expect("found above");
                let n = work.state.subtree_len(idx);
                let (dx, dy) = (to.x - from.x, to.y - from.y);
                for i in idx + 1..idx + n {
                    let id = work.state.layers[i].id;
                    let before = work.state.layers[i].doc_rect();
                    let l = work.state.layer_mut(id).expect("listed");
                    l.offset = Point { x: l.offset.x + dx, y: l.offset.y + dy };
                    let after = l.doc_rect();
                    work.mark_dirty(before);
                    work.mark_dirty(after);
                }
            }
            let name = patch.name.map(|n| unique_name(work.state.layers.iter().filter(|l| l.id != layer).map(|l| l.name.as_str()), &n, "Layer"));
            // `gimp_item_set_visible` / `gimp_item_is_position_locked`。
            let pinned = patch.offset.is_some() && locked_in(&work.state, layer, |l| l.flags.lock_position);
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            if pinned {
                return Err(EngineError::NotAllowed("layer position is locked".into()));
            }
            if l.flags.lock_visibility && patch.visible.is_some_and(|v| v != l.visible) {
                return Err(EngineError::NotAllowed("layer visibility is locked".into()));
            }
            let before = l.doc_rect();
            if let Some(v) = patch.lock_position {
                l.flags.lock_position = v;
            }
            if let Some(v) = patch.lock_alpha {
                l.flags.lock_alpha = v;
            }
            if let Some(v) = patch.lock_visibility {
                l.flags.lock_visibility = v;
            }
            if let Some(v) = patch.color_tag {
                l.flags.color_tag = v.min(8);
            }
            if let Some(v) = patch.blend_space {
                l.flags.blend_space = v;
            }
            if let Some(v) = patch.composite_space {
                l.flags.composite_space = v;
            }
            // 指定合成模式(含回到 Auto)會取代檔案帶來的 union。
            if patch.clip_to_backdrop.is_some() || patch.clip_to_layer.is_some() {
                l.flags.union = false;
            }
            if let Some(v) = patch.clip_to_backdrop {
                l.flags.clip_to_backdrop = v;
            }
            if let Some(v) = patch.clip_to_layer {
                l.flags.clip_to_layer = v;
            }
            if let Some(v) = patch.blend_if {
                l.flags.blend_if = v;
            }
            if let Some(v) = patch.clip_fill {
                l.flags.clip_fill = v;
            }
            if let Some(v) = patch.knockout {
                l.flags.knockout = v;
            }
            if let Some(v) = patch.composite_union {
                l.flags.union = v;
            }
            if let Some(v) = name {
                l.name = v;
            }
            if let Some(v) = patch.visible {
                l.visible = v;
            }
            if let Some(v) = patch.locked {
                l.locked = v;
            }
            if let Some(v) = patch.opacity {
                l.opacity = v.clamp(0.0, 1.0);
            }
            if let Some(v) = patch.blend {
                if v == gimp_engine::BlendMode::PassThrough && l.kind != LayerKind::Group {
                    return Err(EngineError::NotAllowed("only a layer group can use the pass through mode".into()));
                }
                l.blend = v;
            }
            if let Some(v) = patch.offset {
                l.offset = v;
            }
            let after = l.doc_rect();
            work.mark_dirty(before);
            work.mark_dirty(after);
            work.mark_structure();
        }
        Command::SetActiveLayer { layer, .. } => {
            work.layer(layer, env.doc)?;
            // 有浮動選取時它一直是作用中圖層(`gimp_image_set_selected_layers` 默默忽略)。
            if work.state.layers.iter().any(|l| l.floating_of.is_some() && l.id != layer) {
                return Ok(out);
            }
            work.state.active = Some(layer);
            work.state.active_channel = None;
            work.mark_structure();
        }
        Command::SetActiveChannel { channel, .. } => {
            if let Some(id) = channel {
                find_channel(&work.state, id)?;
            }
            work.state.active_channel = channel;
            work.mark_structure();
        }
        Command::SetChannelProps { channel, visible, color, show_masked, .. } => {
            let c = work.state.channels.iter_mut().find(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            let before = c.visible;
            c.visible = visible.unwrap_or(c.visible);
            c.color = color.unwrap_or(c.color);
            c.show_masked = show_masked.unwrap_or(c.show_masked);
            if before || c.visible {
                let full = Rect::new(0, 0, work.state.size.w, work.state.size.h);
                work.mark_dirty(full);
            }
            work.mark_structure();
        }
        Command::SetChannelLock { channel, pixels, position, .. } => {
            let c = work.state.channels.iter_mut().find(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            c.lock_pixels = pixels.unwrap_or(c.lock_pixels);
            c.lock_position = position.unwrap_or(c.lock_position);
            work.mark_structure();
        }
        Command::FillChannel { channel, value, .. } => {
            if find_channel(&work.state, channel)?.lock_pixels {
                return Err(EngineError::NotAllowed("the channel's pixels are locked".into()));
            }
            let size = work.state.size;
            let sel = work.state.selection.clone();
            let filled = crate::channel::filled(size, find_channel(&work.state, channel)?, value, sel.as_deref());
            let c = work.state.channels.iter_mut().find(|c| c.id == channel).expect("found above");
            c.mask = filled;
            if c.visible {
                work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            }
            work.mark_structure();
        }
        Command::SetQuickMask { enabled, .. } => set_quick_mask(work, enabled)?,
        Command::SetQuickMaskColor { color, .. } => {
            work.state.quick_mask_color = color;
            if let Some(c) = work.state.channels.iter_mut().find(|c| c.name == crate::channel::QUICK_MASK_NAME) {
                c.color = color;
            }
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Command::SetQuickMaskStyle { color, grayscale, .. } => {
            if let Some(c) = work.state.channels.iter_mut().find(|c| c.name == crate::channel::QUICK_MASK_NAME) {
                (c.color, c.grayscale) = (color, grayscale);
            }
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Command::SetQuickMaskInverted { inverted, .. } => {
            if work.state.quick_mask && inverted != work.state.quick_mask_inverted {
                // 通道當場反相,畫面上標記的區域才會對調(`gimp_image_quick_mask_invert`)。
                if let Some(c) = work.state.channels.iter_mut().find(|c| c.name == crate::channel::QUICK_MASK_NAME) {
                    c.mask = c.mask.as_deref().map_or_else(|| Some(Selection::all(work.state.size)), Selection::invert).map(std::sync::Arc::new);
                }
                let size = work.state.size;
                work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            }
            work.state.quick_mask_inverted = inverted;
            work.mark_structure();
        }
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
        // 有選取時先剪成浮動選取,變形與翻轉都作用在浮動圖層上(GIMP 的 `gimp_drawable_transform_paste`)。
        // 編輯目標是通道或圖層遮罩時只變形它(一律裁在原本的大小內)。未對齊:有選取時 GIMP 只變形選取的部分。
        Command::Transform { layer, matrix, interpolation, .. } if gray_target(work, layer).is_some() => {
            transform_gray(work, env.doc, layer, GrayTransform::Matrix(matrix, interpolation))?;
        }
        Command::Flip { layer, horizontal, .. } if gray_target(work, layer).is_some() => {
            transform_gray(work, env.doc, layer, GrayTransform::Flip(horizontal))?;
        }
        Command::Transform { layer, matrix, interpolation, resize, .. } => {
            let layer = float_if_selected(work, env, layer, &mut out)?;
            let light = work.state.light();
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let m = crate::transform::widen(matrix);
            let changed = layermask::both(l, |lay, is_mask| {
                crate::transform::transform_layer(lay, None, &m, interpolation, if is_mask { Light::Off } else { light }, None, resize).map(|r| r.0)
            })?;
            if !changed.is_empty() {
                // 圖層大小與位置可能改變。
                work.structure_changed = true;
                work.mark_dirty(changed);
            }
        }
        // Warp 是 `GimpDrawableFilter`:不浮動,結果依選取值與原圖層混合。
        Command::Warp { layer, map, interpolation, .. } => {
            let light = work.state.light();
            let selection = work.state.selection.clone();
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let (ox, oy) = (l.offset.x, l.offset.y);
            let sel_mask = selection.as_deref().map(|s| move |x: i32, y: i32| s.get(x + ox, y + oy));
            let sel_mask = sel_mask.as_ref().map(|m| m as crate::warp::MaskFn);
            // 圖層遮罩在編輯中時,被變形的繪圖物件是遮罩(GIMP 的 Warp 作用在目前的 drawable)。
            let changed = match l.mask.as_ref().filter(|m| m.edit).and_then(|_| layermask::stand_in(l)) {
                Some(mut stand) => {
                    let r = crate::warp::warp_layer(&mut stand, &*map, interpolation, crate::linear::Light::Off, sel_mask, None)?;
                    if !r.is_empty() {
                        layermask::sync_tiles(l, &stand, stand.local_rect());
                    }
                    r
                }
                None => crate::warp::warp_layer(l, &*map, interpolation, light, sel_mask, None)?,
            };
            if !changed.is_empty() {
                work.mark_dirty(changed);
            }
        }
        Command::Flip { layer, horizontal, .. } => {
            let layer = float_if_selected(work, env, layer, &mut out)?;
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let changed = layermask::both(l, |lay, _| crate::flip::flip_layer(lay, horizontal))?;
            work.mark_dirty(changed);
        }
        Command::FlipImage { horizontal, .. } => {
            anchor_floating(work, env)?;
            crate::imgxform::transform_image(work, crate::imgxform::ImageOp::from_flip(horizontal))?;
        }
        Command::RotateImage { rotation, .. } => {
            anchor_floating(work, env)?;
            crate::imgxform::transform_image(work, crate::imgxform::ImageOp::Rot(rotation))?;
        }
        Command::TransformImage { matrix, interpolation, resize, .. } => {
            anchor_floating(work, env)?;
            crate::imgxform::transform_image_by(work, &crate::transform::widen(matrix), interpolation, resize)?;
        }
        Command::RotateImageBy { degrees, interpolation, .. } => {
            anchor_floating(work, env)?;
            crate::imgxform::rotate_image_by(work, degrees, interpolation)?;
        }
        Command::Rasterize { layer, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            if l.text.is_none() && l.link.is_none() {
                return Err(EngineError::NotAllowed("only text and link layers can be rasterized".into()));
            }
            crate::imgxform::rasterize(l);
            work.mark_structure();
        }
        Command::RevertRasterize { layer, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let Some(was) = l.rasterized.take() else { return Err(EngineError::NotAllowed("the layer was not rasterized".into())) };
            (l.kind, l.generation) = (was.kind.clone(), crate::state::next_gen());
            if let Some(link) = &was.link {
                (l.tiles, l.size) = (link.rendered.clone(), was.size);
                l.link = Some(link.clone());
                let rect = l.doc_rect();
                work.mark_dirty(rect);
            }
            work.mark_structure();
            if let Some(text) = was.text.clone() {
                let l = work.state.layer_mut(layer).expect("checked");
                l.text = Some(text.clone());
                return apply_inner(work, Command::SetText { doc: env.doc, layer, text: (*text).clone() }, env);
            }
        }
        Command::FlipLayer { layer, horizontal, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let changed = layermask::both(l, |lay, _| crate::imgxform::flip_whole_layer(lay, horizontal))?;
            work.mark_dirty(changed);
        }
        Command::RotateLayer { layer, rotation, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let changed = layermask::both(l, |lay, _| crate::imgxform::rotate_whole_layer(lay, rotation))?;
            work.structure_changed = true;
            work.mark_dirty(changed);
        }
        Command::ResizeLayer { layer, size, offset, fill: new_area, .. } => {
            if size.w < 1 || size.h < 1 || size.w > 262_144 || size.h > 262_144 {
                return Err(EngineError::NotAllowed("the layer size is out of range".into()));
            }
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            if l.locked {
                return Err(EngineError::NotAllowed("layer is locked".into()));
            }
            let before = l.doc_rect();
            let (has_alpha, size_before) = (l.has_alpha, l.size);
            let fill = (!has_alpha).then(|| color_px(work.state.format, work.state.light(), Rgba { a: 1.0, ..work.background }));
            let new_area = new_area.map(|c| color_px(work.state.format, work.state.light(), c));
            let old = Rect::new(offset.x, offset.y, size_before.w, size_before.h);
            let l = work.state.layer_mut(layer).expect("checked above");
            // 保留區(舊圖層座標):新圖層左上角對到舊圖層的 `-offset`。
            let keep = Rect::new(offset.x.saturating_neg(), offset.y.saturating_neg(), size.w, size.h);
            layermask::both(l, |lay, _| Ok(crate::crop::resize_layer(lay, keep)))?;
            if let Some(px) = new_area {
                crate::crop::fill_outside(l, old, &px);
            }
            if let Some(px) = fill {
                crate::crop::make_opaque(l, &px);
            }
            let after = l.doc_rect();
            work.mark_dirty(before);
            work.mark_dirty(after);
            work.mark_structure();
        }
        Command::ScaleImage { size, interpolation, .. } => {
            anchor_floating(work, env)?;
            crate::scale::scale_image(work, size, interpolation)?;
        }
        Command::ScaleLayer { layer, size, interpolation, .. } => crate::scale::scale_layer(work, env.doc, layer, size, interpolation)?,
        Command::MergeDown { layer, .. } => crate::merge::merge_down(work, env.doc, layer, &mut out)?,
        Command::MergeVisibleLayers { merge, discard_invisible, active_group_only, .. } => {
            anchor_floating(work, env)?;
            crate::merge::merge_visible(work, merge, discard_invisible, active_group_only, &mut out)?;
        }
        Command::AddAlphaChannel { layer, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            l.has_alpha = true;
            work.mark_structure();
        }
        Command::RemoveAlphaChannel { layer, .. } => crate::merge::remove_alpha(work, env.doc, layer)?,
        Command::FlattenImage { background, .. } => {
            anchor_floating(work, env)?;
            crate::merge::flatten_image(work, background, &mut out)?;
        }
        Command::AddGuide { orientation, position, .. } => {
            let id = next_guide_id();
            work.state.guides.push(Guide { id, orientation, position, style: GuideStyle::Normal });
            work.structure_changed = true;
            out.created_guides.push(id);
        }
        Command::SetImageComment { comment, .. } => {
            if work.state.comment != comment {
                work.state.comment = comment;
                work.mark_structure();
            }
        }
        Command::SetResolution { resolution, unit, .. } => {
            use gimp_engine::model::{MAX_RESOLUTION, MIN_RESOLUTION};
            let bad = |v: f64| !(MIN_RESOLUTION..=MAX_RESOLUTION).contains(&v);
            if bad(resolution.x) || bad(resolution.y) {
                return Err(EngineError::InvalidArgument { name: "resolution".into(), reason: format!("resolution must be {MIN_RESOLUTION} to {MAX_RESOLUTION} ppi") });
            }
            let cur = work.state.resolution;
            let moved = (cur.x - resolution.x).abs() >= 1e-5 || (cur.y - resolution.y).abs() >= 1e-5;
            if moved || work.state.unit != unit {
                work.state.resolution = if moved { resolution } else { cur };
                work.state.unit = unit;
                work.structure_changed = true;
            }
        }
        Command::AssignProfile { profile, .. } => crate::colormgmt::assign(work, profile)?,
        Command::ConvertProfile { profile, intent, black_point_compensation, .. } => crate::colormgmt::convert(work, profile, intent, black_point_compensation, env)?,
        Command::SetGrid { grid, .. } => {
            let max = gimp_engine::model::MAX_GRID;
            let bad = |v: f64, lo: f64| !(lo..=max).contains(&v);
            if bad(grid.xspacing, 0.0) || bad(grid.yspacing, 0.0) || bad(grid.xoffset, -max) || bad(grid.yoffset, -max) {
                return Err(EngineError::InvalidArgument { name: "grid".into(), reason: format!("spacing must be 0 to {max} and offset -{max} to {max}") });
            }
            if work.state.grid != grid {
                work.state.grid = grid;
                work.structure_changed = true;
            }
        }
        Command::AddSamplePoint { x, y, .. } => {
            let size = work.state.size;
            if x < 0 || y < 0 || x >= size.w as i32 || y >= size.h as i32 {
                return Err(EngineError::NotAllowed("a sample point must be inside the image".into()));
            }
            let id = gimp_engine::SamplePointId(work.state.sample_points.iter().map(|p| p.id.0).max().map_or(1, |m| m + 1));
            work.state.sample_points.push(gimp_engine::SamplePoint { id, x, y, pick_mode: Default::default() });
            work.structure_changed = true;
        }
        Command::MoveSamplePoint { id, x, y, .. } => {
            let size = work.state.size;
            if x < 0 || y < 0 || x >= size.w as i32 || y >= size.h as i32 {
                return Err(EngineError::NotAllowed("a sample point must be inside the image".into()));
            }
            let p = work.state.sample_points.iter_mut().find(|p| p.id == id).ok_or_else(|| EngineError::NotAllowed("the sample point does not exist".into()))?;
            (p.x, p.y) = (x, y);
            work.structure_changed = true;
        }
        Command::SetSamplePointMode { id, mode, .. } => {
            let p = work.state.sample_points.iter_mut().find(|p| p.id == id).ok_or_else(|| EngineError::NotAllowed("the sample point does not exist".into()))?;
            p.pick_mode = mode;
            work.structure_changed = true;
        }
        Command::RemoveSamplePoint { id, .. } => {
            let at = work.state.sample_points.iter().position(|p| p.id == id).ok_or_else(|| EngineError::NotAllowed("the sample point does not exist".into()))?;
            work.state.sample_points.remove(at);
            work.structure_changed = true;
        }
        Command::MoveGuide { guide, position, .. } => {            let g = work.state.guides.iter_mut().find(|g| g.id == guide).ok_or_else(|| no_guide(guide))?;
            g.position = position;
            work.structure_changed = true;
        }
        Command::RemoveGuide { guide, .. } => {
            let at = work.state.guides.iter().position(|g| g.id == guide).ok_or_else(|| no_guide(guide))?;
            work.state.guides.remove(at);
            work.structure_changed = true;
        }
        Command::Crop { rect, delete_pixels, .. } => {
            anchor_floating(work, env)?;
            crate::crop::crop_image(work, env.doc, rect, delete_pixels)?;
        }
        // `gimp_image_resize` (Image > Canvas Size, layers: none): `offset` is where the old image's origin lands on the
        // new canvas, so the new canvas is the rectangle at `-offset` in the old coordinates, and the layers keep their
        // pixels (nothing is clipped or filled).
        Command::ResizeCanvas { size, offset, .. } => {
            anchor_floating(work, env)?;
            let rect = Rect::new(offset.x.saturating_neg(), offset.y.saturating_neg(), size.w, size.h);
            crate::crop::crop_image(work, env.doc, rect, false)?;
        }
        Command::NewLayerFromVisible { .. } => {
            anchor_floating(work, env)?;
            crate::merge::new_from_visible(work, &mut out)?;
        }
        Command::CropLayerToContent { layer, .. } => {
            let l = work.layer(layer, env.doc)?;
            let r = crate::merge::content_rect(l).ok_or_else(|| EngineError::NotAllowed("cannot crop: the layer has no content or is already cropped to it".into()))?;
            let size = gimp_engine::Size { w: r.w, h: r.h };
            // `ResizeLayer` 的 offset 是舊內容在新圖層裡的位置。
            let offset = gimp_engine::Point { x: -r.x, y: -r.y };
            let resize = Command::ResizeLayer { doc: env.doc, layer, size, offset, fill: None };
            return apply_inner(work, resize, env);
        }
        Command::CropImageToContent { .. } => {
            let visible = crate::merge::visible_layer(&work.state, LayerId(u64::MAX));
            let rect = crate::merge::content_rect(&visible).ok_or_else(|| EngineError::NotAllowed("cannot crop: the image has no content or is already cropped to it".into()))?;
            return apply_inner(work, Command::Crop { doc: env.doc, rect, delete_pixels: true }, env);
        }
        Command::MoveSelectedPixels { layer, offset, copy, .. } => {
            if work.state.selection.is_none() {
                return Err(EngineError::NotAllowed("there is no selection".into()));
            }
            let id = float_selection(work, env, layer, !copy)?;
            let floated = work.state.layer_mut(id).expect("just floated");
            let from = floated.doc_rect();
            floated.offset = Point { x: floated.offset.x + offset.x, y: floated.offset.y + offset.y };
            let to = floated.doc_rect();
            work.mark_dirty(from);
            work.mark_dirty(to);
            out.created_layers.push(id);
        }
        Command::CopyFloatSelection { layer, .. } => {
            let id = float_selection(work, env, layer, false)?;
            out.created_layers.push(id);
        }
        Command::FloatSelection { layer, .. } => {
            let id = float_selection(work, env, layer, true)?;
            out.created_layers.push(id);
        }
        Command::AnchorFloating { .. } => {
            if !anchor_floating(work, env)? {
                return Err(EngineError::NotAllowed("there is no floating selection".into()));
            }
        }
        Command::CancelFloating { .. } => {
            let rect = crate::float::cancel(&mut work.state, env.doc)?;
            work.selection_changed = true;
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::FloatingToLayer { .. } => {
            let rect = crate::float::to_layer(&mut work.state)?;
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::BucketFill { layer, at, also, color, opacity, options, mode, border, .. } => {
            work.layer(layer, env.doc)?;
            let mut px = color_px(work.state.format, work.state.light(), color);
            // alpha 是每像素最後的 1 個(8 位元)或 2 個(16 位元)位元組。
            let opacity = opacity.clamp(0.0, 1.0);
            if px.len() == 16 {
                let a = f32::from_le_bytes([px[12], px[13], px[14], px[15]]) * opacity;
                px[12..16].copy_from_slice(&a.to_le_bytes());
            } else if px.len() == 8 {
                let a = (u16::from_le_bytes([px[6], px[7]]) as f32 * opacity + 0.5) as u16;
                px[6..8].copy_from_slice(&a.to_le_bytes());
            } else {
                px[3] = (px[3] as f32 * opacity + 0.5) as u8;
            }
            let stroked = stroked_fill(work, env, layer, at, &also, Some(&px), &options, border)?;
            if let Some(changed) = crate::bucket::fill_with(&mut work.state, layer, at, &also, crate::bucket::Source::Color(&px), &options, mode, stroked)? {
                work.mark_dirty(changed);
            }
        }
        Command::PatternFill { layer, at, also, pattern, opacity, options, mode, border, .. } => {
            let bpp = work.layer(layer, env.doc)?.bpp;
            let (format, light) = (work.state.format, work.state.light());
            let mut table = Vec::with_capacity(pattern.w as usize * pattern.h as usize * bpp);
            for p in pattern.rgba.chunks_exact(4) {
                let c = Rgba { r: p[0] as f32 / 255.0, g: p[1] as f32 / 255.0, b: p[2] as f32 / 255.0, a: p[3] as f32 / 255.0 * opacity.clamp(0.0, 1.0) };
                table.extend(color_px(format, light, c));
            }
            let source = crate::bucket::Source::Pattern { w: pattern.w, h: pattern.h, table: &table };
            let stroked = stroked_fill(work, env, layer, at, &also, None, &options, border)?;
            if let Some(changed) = crate::bucket::fill_with(&mut work.state, layer, at, &also, source, &options, mode, stroked)? {
                work.mark_dirty(changed);
            }
        }
        Command::Gradient { layer, gradient, start, end, options, fg, bg, opacity, mode, .. } => {
            work.layer(layer, env.doc)?;
            if let Some(changed) = crate::gradient::gradient_fill(&mut work.state, layer, &gradient, start, end, &options, fg, bg, opacity, mode)? {
                work.mark_dirty(changed);
            }
        }
        // `gimp_selection_fill`:填的是選取邊界圍住的區域(門檻一半,同 `gimp_channel_boundary`),填色期間選取暫停
        // (`gimp_selection_suspend`),所以半透明的選取邊緣不影響結果。未對齊:只有單色,沒有圖樣與填色對話框。
        Command::FillSelectionOutline { layer, color, doc } => {
            let old = work.state.selection.clone();
            let Some(outline) = old.as_deref().and_then(|s| s.sharpen()) else {
                return Err(EngineError::NotAllowed("there is no selection to fill".into()));
            };
            work.state.selection = Some(std::sync::Arc::new(outline));
            let fill = Command::BucketFill { doc, layer, at: None, also: Vec::new(), color, opacity: 1.0, options: Default::default(), mode: Default::default(), border: None };
            let filled = apply_command(work, fill, env);
            work.state.selection = old;
            filled?;
        }
        Command::Fill { layer, color, .. } => {
            let rect = {
                let l = work.layer(layer, env.doc)?;
                if l.locked {
                    return Err(EngineError::NotAllowed("layer is locked".into()));
                }
                l.doc_rect()
            };
            let sel = work.state.selection.clone();
            let light = work.state.light();
            let px = color_px(work.state.format, work.state.light(), color);
            fill_layer(work.state.layer_mut(layer).expect("checked"), &px, sel.as_deref(), light);
            work.mark_dirty(rect);
        }
        // GIMP 沿選取邊界向量描線(`gimp_drawable_stroke_boundary`,cairo)。這裡取 `Selection::outline` 的封閉迴圈,
        // 與 Stroke Path 共用 `stroke_mask` 的線型(端點、轉角、斜接上限、虛線);邊界貼齊像素邊緣、不做 `gimp_boundary_simplify`,
        // 一律抗鋸齒,不裁在選取範圍內(兩側都畫)。
        Command::StrokeSelection { layer, width, color, style, .. } => {
            let rect = {
                let l = work.layer(layer, env.doc)?;
                if l.locked {
                    return Err(EngineError::NotAllowed("layer is locked".into()));
                }
                l.doc_rect()
            };
            let sel = work.state.selection.clone().ok_or_else(|| EngineError::NotAllowed("there is no selection to stroke".into()))?;
            let strokes: Vec<gimp_engine::PathStroke> = sel
                .outline()
                .iter()
                .map(|l| gimp_engine::PathStroke { nodes: l.iter().map(|p| gimp_engine::PathNode::corner((p.x as f32, p.y as f32))).collect(), closed: true })
                .collect();
            if let Some(band) = crate::path::stroke_mask(work.state.size, &strokes, width as f32, &style) {
                let light = work.state.light();
                let format = work.state.format;
                match &style.pattern {
                    Some(p) => {
                        let table = pattern_table(p, format, light);
                        fill_layer_tiled(work.state.layer_mut(layer).expect("checked"), &table, (p.w, p.h), Some(&band), light);
                    }
                    None => fill_layer(work.state.layer_mut(layer).expect("checked"), &color_px(format, light, color), Some(&band), light),
                }
                work.mark_dirty(rect);
            }
        }
        Command::SaveSelectionToChannel { .. } => {
            let id = crate::channel::next_id(&work.state.channels);
            // GIMP 的名稱是 "Selection Mask copy"(`gimp_selection_save`)。
            let mask = work.state.selection.clone();
            work.state.channels.push(crate::channel::Channel::saved(id, "Selection Mask copy".into(), mask));
            out.created_channels.push(id);
            work.mark_structure();
        }
        Command::RenameChannel { channel, name, .. } => {
            if name.trim().is_empty() {
                return Err(EngineError::NotAllowed("a channel needs a name".into()));
            }
            let c = work.state.channels.iter_mut().find(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            c.name = name;
            work.mark_structure();
        }
        Command::DuplicateChannel { channel, .. } => {
            let at = work.state.channels.iter().position(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            let mut copy = work.state.channels[at].clone();
            copy.id = crate::channel::next_id(&work.state.channels);
            copy.name = format!("{} copy", copy.name);
            work.state.channels.insert(at + 1, copy);
            work.mark_structure();
        }
        Command::LayerFromChannel { channel, .. } => {
            let c = work.state.channels.iter().find(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            let (name, mask) = (format!("{} copy", c.name), c.mask.clone());
            let (size, format, light) = (work.state.size, work.state.format, work.state.light());
            let mut values = vec![0u8; size.w as usize * size.h as usize];
            if let Some(m) = &mask {
                m.fill_mask(Rect::new(0, 0, size.w, size.h), &mut values);
            }
            let grey: Vec<Vec<u8>> = (0..=255u8).map(|v| f32::from(v) / 255.0).map(|v| color_px(format, light, Rgba { r: v, g: v, b: v, a: 1.0 })).collect();
            let data: Vec<u8> = values.iter().flat_map(|&v| grey[v as usize].iter().copied()).collect();
            let mut layer = Layer::new(work.new_layer_id(), name, size).with_format(format, light);
            crate::imgxform::set_pixels(&mut layer, size, &data);
            out.created_layers.push(layer.id);
            work.state.active = Some(layer.id);
            work.state.active_channel = None;
            work.insert_at(layer, gimp_engine::command::LayerPosition::Top, env.doc)?;
            work.mark_structure();
        }
        Command::DeleteChannel { channel, .. } => {
            let at = work.state.channels.iter().position(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            let gone = work.state.channels.remove(at);
            if work.state.active_channel == Some(channel) {
                work.state.active_channel = None;
            }
            // 刪掉 Quick Mask 通道就等於關掉 Quick Mask(選取範圍維持目前的樣子)。
            if gone.name == crate::channel::QUICK_MASK_NAME {
                work.state.quick_mask = false;
            }
            if gone.visible {
                let size = work.state.size;
                work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            }
            work.mark_structure();
        }
        Command::EditPath { strokes, .. } => {
            let id = match work.state.active_path.filter(|id| work.state.paths.iter().any(|p| p.id == *id)) {
                Some(id) => id,
                None => {
                    let id = crate::path::next_id(&work.state.paths);
                    work.state.paths.push(gimp_engine::PathInfo { id, name: "Unnamed".into(), visible: true, strokes: vec![], color_tag: 0, locks: Default::default() });
                    work.state.active_path = Some(id);
                    id
                }
            };
            let path = find_path_mut(&mut work.state, id)?;
            if path.locks.strokes {
                return Err(EngineError::NotAllowed("the path's strokes are locked".into()));
            }
            path.strokes = strokes;
            work.mark_structure();
        }
        Command::SetActivePath { path, .. } => {
            if let Some(id) = path {
                find_path_mut(&mut work.state, id)?;
            }
            work.state.active_path = path;
            work.mark_structure();
        }
        Command::SetItemColorTag { item, tag, .. } => {
            let tag = tag.min(8);
            match item {
                gimp_engine::command::TaggedItem::Channel(id) => {
                    work.state.channels.iter_mut().find(|c| c.id == id).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?.color_tag = tag;
                }
                gimp_engine::command::TaggedItem::Path(id) => find_path_mut(&mut work.state, id)?.color_tag = tag,
            }
            work.mark_structure();
        }
        Command::SetPathLock { path, strokes, position, visibility, .. } => {
            let locks = &mut find_path_mut(&mut work.state, path)?.locks;
            locks.strokes = strokes.unwrap_or(locks.strokes);
            locks.position = position.unwrap_or(locks.position);
            locks.visibility = visibility.unwrap_or(locks.visibility);
            work.mark_structure();
        }
        Command::SetPathVisible { path, visible, .. } => {
            if find_path_mut(&mut work.state, path)?.locks.visibility {
                return Err(EngineError::NotAllowed("the path's visibility is locked".into()));
            }
            find_path_mut(&mut work.state, path)?.visible = visible;
            work.mark_structure();
        }
        Command::RenamePath { path, name, .. } => {
            if name.trim().is_empty() {
                return Err(EngineError::NotAllowed("a path needs a name".into()));
            }
            find_path_mut(&mut work.state, path)?.name = name;
            work.mark_structure();
        }
        Command::DuplicatePath { path, .. } => {
            let at = work.state.paths.iter().position(|p| p.id == path).ok_or_else(|| EngineError::NotAllowed("the path does not exist".into()))?;
            let mut copy = work.state.paths[at].clone();
            copy.id = crate::path::next_id(&work.state.paths);
            copy.name = format!("{} copy", copy.name);
            work.state.active_path = Some(copy.id);
            work.state.paths.insert(at + 1, copy);
            work.mark_structure();
        }
        Command::NewChannel { .. } => {
            let id = crate::channel::next_id(&work.state.channels);
            let name = unique_name(work.state.channels.iter().map(|c| c.name.as_str()), "Channel", "Channel");
            let color = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.5 };
            work.state.channels.insert(0, crate::channel::Channel { id, name, mask: None, color, visible: true, show_masked: false, color_tag: 0, lock_pixels: false, lock_position: false, fine: None, grayscale: false });
            work.state.active_channel = Some(id);
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Command::MoveChannel { channel, by, .. } => {
            let at = work.state.channels.iter().position(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            let to = at.saturating_add_signed(by as isize).min(work.state.channels.len() - 1);
            let c = work.state.channels.remove(at);
            work.state.channels.insert(to, c);
            // 疊色的上下順序跟著清單。
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Command::AddPath { name, strokes, .. } => {
            add_path(work, &name, strokes);
        }
        Command::MovePath { path, by, .. } => {
            let at = work.state.paths.iter().position(|p| p.id == path).ok_or_else(|| EngineError::NotAllowed("the path does not exist".into()))?;
            let to = at.saturating_add_signed(by as isize).min(work.state.paths.len() - 1);
            let p = work.state.paths.remove(at);
            work.state.paths.insert(to, p);
            work.mark_structure();
        }
        Command::MergeVisiblePaths { .. } => {
            if work.state.paths.iter().filter(|p| p.visible).count() < 2 {
                return Err(EngineError::NotAllowed("there must be at least two visible paths to merge".into()));
            }
            // 合併後用第一條的名稱與位置。
            let at = work.state.paths.iter().position(|p| p.visible).expect("counted above");
            let mut target = work.state.paths[at].clone();
            target.strokes = work.state.paths.iter().filter(|p| p.visible).flat_map(|p| p.strokes.clone()).collect();
            target.id = crate::path::next_id(&work.state.paths);
            work.state.paths.retain(|p| !p.visible);
            work.state.active_path = Some(target.id);
            work.state.paths.insert(at, target);
            work.mark_structure();
        }
        Command::ImportPaths { svg, merge, scale, .. } => {
            let paths = crate::svg_paths::import(&svg, work.state.size, work.state.resolution, merge, scale)?;
            for (name, strokes) in paths {
                add_path(work, &name, strokes);
            }
        }
        Command::DeletePath { path, .. } => {
            let at = work.state.paths.iter().position(|p| p.id == path).ok_or_else(|| EngineError::NotAllowed("the path does not exist".into()))?;
            work.state.paths.remove(at);
            if work.state.active_path == Some(path) {
                work.state.active_path = None;
            }
            work.mark_structure();
        }
        Command::DistortSelection { threshold, spread, granularity, smooth, smooth_h, smooth_v, seed, .. } => {
            distort_selection(work, env, threshold, spread, granularity.max(1), smooth, smooth_h, smooth_v, seed)?;
        }
        Command::SelectionToPath { options, .. } => {
            let sel = work.state.selection.clone().ok_or_else(|| EngineError::NotAllowed("there is no selection to convert".into()))?;
            let strokes = crate::path::from_selection(&sel, &options);
            if strokes.is_empty() {
                return Err(EngineError::NotAllowed("the selection has no outline".into()));
            }
            let id = crate::path::next_id(&work.state.paths);
            work.state.paths.push(gimp_engine::PathInfo { id, name: "Selection".into(), visible: true, strokes, color_tag: 0, locks: Default::default() });
            work.state.active_path = Some(id);
            work.mark_structure();
        }
        Command::TextToPath { layer, along, .. } => {
            let l = work.state.layers.iter().find(|l| l.id == layer).ok_or_else(|| EngineError::NotAllowed("the layer does not exist".into()))?;
            let text = l.text.clone().ok_or_else(|| EngineError::NotAllowed("the layer is not a text layer".into()))?;
            let (name, (mut ox, mut oy), height) = (l.name.clone(), (l.offset.x as f32, l.offset.y as f32), l.size.h as f32);
            let mut strokes = crate::text::outline_strokes(&text)?;
            if let Some(target) = along {
                let target = find_path_mut(&mut work.state, target)?.strokes.clone();
                // GIMP 直接拿圖層座標的輪廓去彎,結果已落在目標路徑上(影像座標),不再加圖層位置。
                crate::path::warp_along(&target, &mut strokes, 0.5 * height)?;
                (ox, oy) = (0.0, 0.0);
            }
            // 輪廓是圖層座標,路徑是影像座標。
            for s in &mut strokes {
                for n in &mut s.nodes {
                    for p in [&mut n.pos, &mut n.handle_in, &mut n.handle_out] {
                        *p = (p.0 + ox, p.1 + oy);
                    }
                }
            }
            let id = crate::path::next_id(&work.state.paths);
            work.state.paths.push(gimp_engine::PathInfo { id, name, visible: true, strokes, color_tag: 0, locks: Default::default() });
            work.state.active_path = Some(id);
            work.mark_structure();
        }
        Command::TransformPath { matrix, .. } => {
            let id = work.state.active_path.ok_or_else(|| EngineError::NotAllowed("there is no active path".into()))?;
            let m = crate::transform::widen(matrix);
            // 錨點與控制柄逐點變形;越過地平線的點沒有位置,整個指令拒絕。
            let path = find_path_mut(&mut work.state, id)?;
            if path.locks.position || path.locks.strokes {
                return Err(EngineError::NotAllowed("the path is locked".into()));
            }
            let strokes = &mut path.strokes;
            if strokes.iter().flat_map(|s| &s.nodes).any(|n| [n.pos, n.handle_in, n.handle_out].iter().any(|p| crate::transform::map(&m, p.0 as f64, p.1 as f64).is_none())) {
                return Err(EngineError::NotAllowed("the transformation goes past the horizon".into()));
            }
            let map = |p: (f32, f32)| crate::transform::map(&m, p.0 as f64, p.1 as f64).map_or(p, |q| (q.0 as f32, q.1 as f32));
            for stroke in strokes {
                for n in &mut stroke.nodes {
                    (n.pos, n.handle_in, n.handle_out) = (map(n.pos), map(n.handle_in), map(n.handle_out));
                }
            }
            work.mark_structure();
        }
        Command::DrawShape { layer, new_layer, fallback, strokes, fill, fill_pattern, stroke, .. } => {
            if strokes.iter().all(|s| s.nodes.len() < 2) {
                return Err(EngineError::NotAllowed("not enough points to draw".into()));
            }
            let target = work.layer(layer, env.doc)?;
            let drawable = !target.locked && target.kind == LayerKind::Raster && target.link.is_none();
            let new_layer = new_layer.or_else(|| (!drawable).then_some(fallback));
            // 新圖層是向量圖層(`gimp_shape_tool_button_release`):路徑留在清單裡、名稱同形狀,一起算一個復原步驟。
            if let Some(name) = new_layer {
                add_path(work, &name, strokes);
                let path = work.state.paths[0].id;
                work.state.active = Some(layer);
                let stroke = stroke.map(|(color, width, style)| gimp_engine::VectorStroke { width, color, style });
                let params = gimp_engine::VectorParams { path, fill, fill_pattern, stroke };
                return apply_inner(work, Command::AddVectorLayer { doc: env.doc, params }, env);
            }
            if let Some(color) = fill {
                let mask = crate::path::to_selection(work.state.size, &strokes);
                paint_path_mask(work, env, layer, color, fill_pattern.as_deref(), mask)?;
            }
            if let Some((color, width, style)) = stroke.filter(|s| s.1 > 0.0) {
                let mask = crate::path::stroke_mask(work.state.size, &strokes, width, &style);
                paint_path_mask(work, env, layer, color, style.pattern.as_deref(), mask)?;
            }
        }
        Command::FillPath { layer, path, color, .. } => {
            let strokes = find_path_mut(&mut work.state, path)?.strokes.clone();
            if strokes.is_empty() {
                return Err(EngineError::NotAllowed("not enough points to fill".into()));
            }
            let mask = crate::path::to_selection(work.state.size, &strokes);
            paint_path_mask(work, env, layer, color, None, mask)?;
        }
        Command::StrokePath { layer, path, width, color, style, .. } => {
            let strokes = find_path_mut(&mut work.state, path)?.strokes.clone();
            if strokes.is_empty() {
                return Err(EngineError::NotAllowed("not enough points to stroke".into()));
            }
            let mask = crate::path::stroke_mask(work.state.size, &strokes, width as f32, &style);
            paint_path_mask(work, env, layer, color, style.pattern.as_deref(), mask)?;
        }
        // ── 非破壞性濾鏡堆疊(`gimpdrawablefilter.c`)──
        // 加入時的選取範圍存成濾鏡的遮罩;不透明度與混合模式用 `SetEffectBlend` 改。
        Command::AddEffect { layer, filter, at, .. } => {
            let proc = env.registry.get(&filter.name).ok_or_else(|| EngineError::UnknownProcedure(filter.name.clone()))?;
            if !proc.info().effect_capable {
                return Err(EngineError::NotAllowed("this filter cannot be used non-destructively".into()));
            }
            // 堆疊裡的參數一律完整:沒給的填程序的預設值(存成 XCF 時 GIMP 的預設不一定和我們相同)。
            let mut filter = filter;
            for p in &proc.info().params {
                if let Some(default) = &p.default {
                    if !filter.args.iter().any(|(k, _)| *k == p.name) {
                        filter.args.push((p.name.clone(), default.clone()));
                    }
                }
            }
            let id = next_effect_id();
            let selection = work.state.selection.clone();
            let l = effect_layer(work, layer, env.doc)?;
            let at = at.unwrap_or(l.effects.len()).min(l.effects.len());
            // 對話框的 Blending Options:`filter-opacity`(0..100)與 `filter-mode`(`BlendMode::LIST` 的序號)是
            // 效果本身的屬性,不是濾鏡參數。
            let (opacity, mode) = filter_blend(&filter);
            // `filter-clip` = 0:輸出可超出圖層(對話框的 Clip to layer);沒給就裁切。
            let clip = filter_clip(&filter.args).unwrap_or(true);
            let args = filter.args.into_iter().filter(|(k, _)| !matches!(k.as_str(), "layer" | "filter-opacity" | "filter-mode" | "filter-clip")).collect();
            // 有選取範圍時,它就是這個濾鏡的遮罩(`gimp_drawable_filter` 的 mask)。
            let mask = selection.and_then(|s| {
                let mut masked = Layer::new(l.id, "mask".into(), l.size);
                masked.mask = Some(crate::layermask::clip_to(&s, l.offset, l.size, crate::layermask::bytes(&l)));
                // 濾鏡遮罩是 8 位元。
                crate::layermask::pixels(&masked).map(|p| std::sync::Arc::new(gimp_engine::extension::PixelBuffer { size: p.size, format: gimp_engine::PixelFormat::GRAY8, data: crate::layermask::gray8(&p) }))
            });
            l.effects.insert(at, gimp_engine::EffectInfo { id, procedure: filter.name, args, enabled: true, opacity, mode, mask, clip });
            out.created_effects.push(id);
        }
        Command::SetEffect { layer, effect, args, enabled, .. } => {
            let l = effect_layer(work, layer, env.doc)?;
            let i = effect_index(l, effect)?;
            if let Some(mut args) = args {
                if let Some(clip) = filter_clip(&args) {
                    l.effects[i].clip = clip;
                    args.retain(|(k, _)| k != "filter-clip");
                }
                l.effects[i].args = args;
            }
            if let Some(enabled) = enabled {
                l.effects[i].enabled = enabled;
            }
        }
        Command::SetEffectBlend { layer, effect, opacity, mode, .. } => {
            if !(0.0..=1.0).contains(&opacity) || mode == Some(gimp_engine::BlendMode::PassThrough) {
                return Err(EngineError::InvalidArgument { name: "opacity".into(), reason: "the filter opacity or mode is out of range".into() });
            }
            let l = effect_layer(work, layer, env.doc)?;
            let i = effect_index(l, effect)?;
            (l.effects[i].opacity, l.effects[i].mode) = (opacity, mode);
        }
        Command::RemoveEffect { layer, effect, .. } => {
            let l = effect_layer(work, layer, env.doc)?;
            let i = effect_index(l, effect)?;
            l.effects.remove(i);
        }
        Command::MoveEffect { layer, effect, to, .. } => {
            let l = effect_layer(work, layer, env.doc)?;
            let i = effect_index(l, effect)?;
            let e = l.effects.remove(i);
            l.effects.insert(to.min(l.effects.len()), e);
        }
        // `gimp_drawable_merge_filter`:指定一個就只烘焙它(停用的也照做);全部時只烘焙啟用的,停用的丟掉。
        Command::MergeEffects { layer, effect, .. } => {
            let l = effect_layer(work, layer, env.doc)?;
            if l.kind == LayerKind::Group {
                return Err(EngineError::NotAllowed("a layer group has no pixels of its own".into()));
            }
            let chosen: Vec<_> = match effect {
                Some(e) => vec![l.effects.remove(effect_index(l, e)?)],
                None => std::mem::take(&mut l.effects).into_iter().filter(|e| e.enabled).collect(),
            };
            if chosen.iter().any(|e| needs_alpha(&e.procedure)) {
                work.state.layer_mut(layer).expect("checked").has_alpha = true;
            }
            let mut source = work.state.layer(layer).expect("checked").clone();
            // 不裁切的濾鏡併入時,圖層跟著長大。
            let grow = effects_grow(env, &source, &chosen);
            grow_layer(&mut source, grow);
            let (offset, size) = (source.offset, source.size);
            if grow > 0 {
                work.mark_dirty(Rect::new(offset.x, offset.y, size.w, size.h));
            }
            let tiles = run_effects(work, env, source, &chosen, &[])?;
            let l = work.state.layer_mut(layer).expect("checked");
            (l.tiles, l.offset, l.size) = (tiles, offset, size);
            if grow > 0 {
                l.has_alpha = true;
            }
            if l.text.take().is_some() {
                l.kind = LayerKind::Raster;
            }
        }
        Command::ApplyFilter { layer, filter, region, .. } if filter.args.iter().any(|(k, _)| matches!(k.as_str(), "filter-opacity" | "filter-mode" | "filter-clip")) => {
            // 帶混合選項的套用 = 加上效果再併入(`ApplyFilter` 的定義)。`region`(分割預覽)限在效果的遮罩裡。
            let effect = apply_inner(work, Command::AddEffect { doc: env.doc, layer, filter, at: None }, env)?.created_effects[0];
            if let Some(r) = region {
                let l = effect_layer(work, layer, env.doc)?;
                let (size, offset) = (l.size, l.offset);
                let i = effect_index(l, effect)?;
                let mut data = l.effects[i].mask.as_ref().map_or_else(|| vec![255; (size.w * size.h) as usize], |m| m.data.clone());
                for (n, v) in data.iter_mut().enumerate() {
                    let (x, y) = (offset.x + (n as u32 % size.w) as i32, offset.y + (n as u32 / size.w) as i32);
                    if x < r.x || y < r.y || x >= r.x + r.w as i32 || y >= r.y + r.h as i32 {
                        *v = 0;
                    }
                }
                l.effects[i].mask = Some(std::sync::Arc::new(gimp_engine::extension::PixelBuffer { size, format: gimp_engine::PixelFormat::GRAY8, data }));
            }
            out = apply_inner(work, Command::MergeEffects { doc: env.doc, layer, effect: Some(effect) }, env)?;
        }
        Command::ApplyFilter { layer, filter, region, .. } => {
            if needs_alpha(&filter.name) {
                if let Some(l) = work.state.layer_mut(layer) {
                    l.has_alpha = true;
                }
            }
            run_procedure(work, env, &filter, Some(layer), region)?;
        }
        Command::Call(call) => {
            let layer = call.args.iter().find_map(|(k, v)| match (k.as_str(), v) {
                ("layer", Value::Layer(id)) => Some(*id),
                _ => None,
            });
            let layer = layer.or(work.state.active);
            out.returns = run_procedure(work, env, &call, layer, None)?;
        }
        Command::StrokeBegin { layer, mut brush, .. } => {
            let l = work.layer(layer, env.doc)?;
            let target_channel = work.state.active_channel.and_then(|id| work.state.channels.iter().find(|c| c.id == id));
            if l.locked && target_channel.is_none() {
                return Err(EngineError::NotAllowed("layer is locked".into()));
            }
            if target_channel.is_some_and(|c| c.lock_pixels) {
                return Err(EngineError::NotAllowed("the channel's pixels are locked".into()));
            }
            let channel = target_channel.map(|c| c.id);
            // 編輯目標是遮罩或通道:畫的是灰階值(顏色的亮度 × 顏色的 Alpha),橡皮擦畫黑(0),都用 Normal。
            let stand_in = match target_channel {
                Some(c) => Some(crate::channel::stand_in(work.state.size, c)),
                None => l.mask.as_ref().filter(|m| m.edit).and_then(|_| layermask::stand_in(l)),
            };
            if stand_in.is_some() {
                if brush.erase {
                    brush.color = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
                }
                brush.erase = false;
            }
            // `gimp_eraser_get_paint_params`:沒有 Alpha 色版的圖層上,橡皮擦等於用背景色畫(Normal)。
            else if brush.erase && !l.has_alpha {
                brush.erase = false;
                brush.color = work.background;
            }
            let source = env
                .brushes
                .get(&brush.brush)
                .ok_or_else(|| EngineError::InvalidArgument { name: "brush".into(), reason: format!("unknown brush '{}'", brush.brush) })?;
            let pipe = match &source {
                BrushSource::Pipe(p) => Some((p.clone(), p.new_state(), None)),
                _ => None,
            };
            // Expand layers:只有直接畫在圖層上時(遮罩與通道的替身不擴展)。
            let expand = match brush.expand.filter(|_| stand_in.is_none() && channel.is_none()) {
                Some(rule) => {
                    let original = work.state.layer(layer).expect("checked").doc_rect();
                    let canvas = Rect::new(0, 0, work.state.size.w, work.state.size.h);
                    let (x0, y0) = (original.x.min(0), original.y.min(0));
                    let x1 = (original.x + original.w as i32).max(canvas.w as i32);
                    let y1 = (original.y + original.h as i32).max(canvas.h as i32);
                    resize_to(work, env.doc, layer, Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32), rule.mask_white)?;
                    Some(Expanding { original, wanted: original, canvas, rule })
                }
                None => None,
            };
            work.stroke = Some(Stroke { layer, channel, stand_in, brush, source, interp: None, motion: None, tiles: HashMap::new(), stamps: Default::default(), pipe, clone: None, retouch: None, mypaint: None, ink: None, flow: 1.0, anti: false, last_sample: None, expand });
        }
        Command::AirbrushBegin { layer, mut brush, flow, .. } => {
            brush.incremental = false;
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.flow = flow.clamp(0.0, 1.0);
            }
        }
        Command::ConvertToIndexed { palette, dither, dither_alpha, dither_text, remove_unused, .. } => {
            if work.state.colormap.is_some() {
                return Err(EngineError::NotAllowed("the image is already indexed".into()));
            }
            if work.state.format.precision != gimp_engine::Precision::U8 || work.state.light().raw() {
                return Err(EngineError::NotAllowed("only 8-bit non-linear images can be converted to indexed".into()));
            }
            let mut planes: Vec<crate::indexed::Plane> = work
                .state
                .layers
                .iter()
                .filter(|l| l.kind != LayerKind::Group)
                .map(|l| {
                    let (w, h) = (l.size.w as usize, l.size.h as usize);
                    let mut rgba = vec![0u8; w * h * 4];
                    for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
                        crate::clone::read(l, (i % w) as i32, (i / w) as i32, px);
                    }
                    crate::indexed::Plane { w, h, offset: (l.offset.x, l.offset.y), rgba, dither: dither_text || l.text.is_none() }
                })
                .collect();
            let map = crate::indexed::convert(&mut planes, &palette, dither, dither_alpha, remove_unused).ok_or_else(|| EngineError::NotAllowed("the palette is empty".into()))?;
            for (l, plane) in work.state.layers.iter_mut().filter(|l| l.kind != LayerKind::Group).zip(planes) {
                let (w, h) = (plane.w as i32, plane.h as i32);
                for coord in Layer::coords_in(l.local_rect()) {
                    let tr = Layer::tile_rect(coord);
                    let tile = l.tile_for_write(coord);
                    for y in tr.y.max(0)..(tr.y + tr.h as i32).min(h) {
                        let (x0, x1) = (tr.x.max(0), (tr.x + tr.w as i32).min(w));
                        let at = ((y - tr.y) * STORE_TILE as i32 + x0 - tr.x) as usize * 4;
                        let from = (y * w + x0) as usize * 4;
                        let n = (x1 - x0).max(0) as usize * 4;
                        tile[at..at + n].copy_from_slice(&plane.rgba[from..from + n]);
                    }
                }
            }
            // 灰階影像轉完是 RGB 色表。
            work.state.format = gimp_engine::PixelFormat::RGBA8;
            work.state.colormap = Some(map);
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Command::EditColormap { change, .. } => edit_colormap(work, change)?,
        Command::ConvertToRgb { .. } => {
            if work.state.format.is_gray() {
                crate::convert_image::gray_to_rgb(work)?;
            } else if work.state.colormap.take().is_none() {
                return Err(EngineError::NotAllowed("the image is already RGB".into()));
            }
            work.mark_structure();
        }
        Command::ConvertToGrayscale { .. } => crate::convert_image::to_grayscale(work)?,
        Command::ConvertPrecision { precision, linear, .. } => crate::convert_image::convert_precision(work, precision, linear)?,
        Command::SetUseSrgbProfile { on, .. } => crate::convert_image::use_srgb_profile(work, on)?,
        Command::MyPaintBegin { layer, mut brush, mypaint, .. } => {
            let l = work.layer(layer, env.doc)?;
            if work.state.active_channel.is_some() || l.mask.as_ref().is_some_and(|m| m.edit) {
                return Err(EngineError::NotAllowed("cannot paint a MyPaint brush onto a mask or a channel".into()));
            }
            let has_alpha = l.has_alpha;
            let stroke = crate::mypaint::MyStroke::new(&mypaint, &brush, has_alpha);
            brush.erase = false;
            brush.brush = "round".into();
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.mypaint = Some(Box::new(stroke));
            }
        }
        Command::InkBegin { layer, mut brush, ink, .. } => {
            brush.erase = false;
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.ink = Some(crate::ink::Ink::new(ink));
            }
        }
        Command::AntiEraseBegin { layer, mut brush, .. } => {
            brush.erase = false;
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.brush.erase = true;
                s.anti = true;
            }
        }
        Command::CloneBegin { layer, mut brush, source, external, .. } => {
            let l = work.layer(layer, env.doc)?;
            // 編輯目標是遮罩或通道時,「取自目前圖層」指的是那個遮罩 / 通道。
            let edited = match work.state.active_channel.and_then(|id| work.state.channels.iter().find(|c| c.id == id)) {
                Some(c) => Some(crate::channel::stand_in(work.state.size, c)),
                None => l.mask.as_ref().filter(|m| m.edit).and_then(|_| layermask::stand_in(l)),
            };
            let gray = edited.is_some();
            // 在下筆前取得來源,畫在自己身上時不會取到剛畫的像素。
            let pixels = match external {
                Some(gimp_engine::command::ExternalSource::Pattern(p)) if p.w > 0 && p.h > 0 => crate::clone::Pixels::Pattern(p, l.offset),
                Some(gimp_engine::command::ExternalSource::Pattern(_)) => return Err(EngineError::NotAllowed("the pattern is empty".into())),
                Some(gimp_engine::command::ExternalSource::Image { pixels, origin }) => crate::clone::Pixels::Image(pixels, origin),
                None if source.sample_merged => crate::clone::Pixels::Merged(crate::flatten(&work.state)),
                None => match edited.filter(|_| source.layer == layer) {
                    Some(stand) => crate::clone::Pixels::Layer(Box::new(stand)),
                    None => crate::clone::Pixels::Layer(Box::new(work.layer(source.layer, env.doc)?.clone())),
                },
            };
            brush.erase = false;
            brush.incremental = matches!(source.map, gimp_engine::command::SourceMap::Fixed(..));
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.clone = Some(Arc::new(crate::clone::Sampler { pixels, spec: source, gray }));
            }
        }
        Command::RetouchBegin { layer, mut brush, effect, .. } => {
            let l = work.layer(layer, env.doc)?;
            if work.state.active_channel.is_some() || l.mask.as_ref().is_some_and(|m| m.edit) {
                return Err(EngineError::NotAllowed("cannot retouch a mask or a channel".into()));
            }
            brush.erase = false;
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.retouch = Some(crate::retouch::Retouch::new(effect));
            }
        }
        Command::SetLayerMask { layer, mask, invert, .. } => {
            let sel = match mask {
                Some(gimp_engine::command::MaskInit::Channel(id)) => work.state.channels.iter().find(|c| c.id == id).ok_or_else(|| EngineError::NotAllowed("no such channel".into()))?.mask.clone(),
                _ => work.state.selection.clone(),
            };
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            match mask {
                Some(init) => {
                    if l.mask.is_some() {
                        return Err(EngineError::NotAllowed("the layer already has a mask".into()));
                    }
                    let transfer = init == gimp_engine::command::MaskInit::AlphaTransfer;
                    if transfer && l.locked {
                        return Err(EngineError::NotAllowed("layer is locked".into()));
                    }
                    let mut mask = layermask::create(l, init, sel.as_deref());
                    if invert {
                        layermask::invert(&mut mask, l.local_rect(), layermask::bytes(l));
                    }
                    if transfer {
                        layermask::clear_alpha(l);
                    }
                    l.mask = Some(mask);
                }
                None => {
                    if l.mask.take().is_none() {
                        return Err(EngineError::NotAllowed("the layer has no mask".into()));
                    }
                }
            }
            let rect = l.doc_rect();
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::SetVectorMask { layer, path, feather, .. } => {
            let strokes = work.state.paths.iter().find(|p| p.id == path).ok_or_else(|| EngineError::NotAllowed("no such path".into()))?.strokes.clone();
            let canvas = work.state.size;
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            if l.mask.as_ref().is_some_and(|m| m.vector.is_none()) {
                return Err(EngineError::NotAllowed("the layer already has a mask".into()));
            }
            let mut mask = layermask::from_path(canvas, l, path, feather.clamp(0.0, 500.0), &strokes).ok_or_else(|| EngineError::NotAllowed("the path encloses no area".into()))?;
            if let Some(old) = &l.mask {
                (mask.show, mask.apply) = (old.show, old.apply);
            }
            l.mask = Some(mask);
            l.generation = crate::state::next_gen();
            let rect = l.doc_rect();
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::ApplyLayerMask { layer, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            if l.mask.is_none() {
                return Err(EngineError::NotAllowed("the layer has no mask".into()));
            }
            if l.locked {
                return Err(EngineError::NotAllowed("layer is locked".into()));
            }
            layermask::apply_to_alpha(l);
            let rect = l.doc_rect();
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::SetMaskState { layer, show, edit, apply, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let m = l.mask.as_mut().ok_or_else(|| EngineError::NotAllowed("the layer has no mask".into()))?;
            m.show = show.unwrap_or(m.show);
            m.edit = edit.unwrap_or(m.edit);
            m.apply = apply.unwrap_or(m.apply);
            let rect = l.doc_rect();
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::FillMask { layer, value, .. } => {
            let sel = work.state.selection.clone();
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let rect = layermask::fill(l, value, sel.as_deref())?;
            work.mark_dirty(rect);
        }
        // 用繪圖工具描(`gimp_drawable_stroke_boundary` / `gimp_drawable_stroke_vectors` 的 PAINT_METHOD):沿折線的頂點送出
        // 筆劃樣本,間距、動態由筆刷決定;每條輪廓一筆。未對齊:壓力固定 1、沒有 Emulate brush dynamics。
        Command::StrokeWithBrush { layer, source, brush, .. } => {
            let lines: Vec<Vec<(f32, f32)>> = match source {
                gimp_engine::StrokeSource::Selection => {
                    let sel = work.state.selection.clone().ok_or_else(|| EngineError::NotAllowed("there is no selection to stroke".into()))?;
                    sel.outline().iter().map(|l| l.iter().map(|p| (p.x as f32, p.y as f32)).chain(std::iter::once((l[0].x as f32, l[0].y as f32))).collect()).collect()
                }
                gimp_engine::StrokeSource::Path(id) => find_path_mut(&mut work.state, id)?
                    .strokes
                    .iter()
                    .map(|s| {
                        let mut pts = s.flatten();
                        if s.closed {
                            pts.extend(pts.first().copied());
                        }
                        pts
                    })
                    .collect(),
            };
            let lines: Vec<_> = lines.into_iter().filter(|l| !l.is_empty()).collect();
            if lines.is_empty() {
                return Err(EngineError::NotAllowed("nothing to stroke".into()));
            }
            stroke_lines(work, env, layer, lines, &brush)?;
        }
        Command::StrokeSegment { samples, .. } => stroke_segment(work, &samples, env.doc, false)?,
        Command::StrokeStamp { .. } => {
            let last = work.stroke.as_ref().ok_or_else(|| EngineError::NotAllowed("no stroke in progress".into()))?.last_sample;
            if let Some(last) = last {
                stroke_segment(work, &[last], env.doc, true)?;
            }
        }
        Command::RetouchSetEffect { effect, .. } => {
            let retouch = work.stroke.as_mut().and_then(|s| s.retouch.as_mut()).ok_or_else(|| EngineError::NotAllowed("no retouch stroke in progress".into()))?;
            retouch.effect = effect;
        }
        Command::StrokeEnd { .. } => {
            if let Some(stroke) = work.stroke.take()
                && let Some(e) = stroke.expand
                && work.state.layer(stroke.layer).is_some_and(|l| l.doc_rect() != e.original || e.wanted != e.original)
            {
                resize_to(work, env.doc, stroke.layer, e.wanted, e.rule.mask_white)?;
            }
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
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w as i32).min(b.x + b.w as i32), (a.y + a.h as i32).min(b.y + b.h as i32));
    if x1 <= x0 || y1 <= y0 {
        Rect::new(0, 0, 0, 0)
    } else {
        Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
    }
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
fn stroke_lines(work: &mut Work, env: &Env<'_>, layer: LayerId, lines: Vec<Vec<(f32, f32)>>, brush: &gimp_engine::command::BrushSettings) -> Result<()> {
    for pts in lines {
        apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush: brush.clone() }, env)?;
        let samples: Vec<StrokeSample> = pts.iter().enumerate().map(|(i, &pos)| StrokeSample { pos, pressure: 1.0, tilt: (0.0, 0.0), time_ms: i as u32 * 10 }).collect();
        let r = stroke_segment(work, &samples, env.doc, false);
        work.stroke = None;
        r?;
    }
    Ok(())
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
        stroke_lines(work, env, id, lines, &brush)?;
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

/// `again` = 不是新的指標事件,只在目前位置再蓋一個印章(噴槍)。
fn stroke_segment(work: &mut Work, samples: &[StrokeSample], doc: DocId, again: bool) -> Result<()> {
    let Some(mut stroke) = work.stroke.take() else {
        return Err(EngineError::NotAllowed("no stroke in progress".into()));
    };
    let sel = work.state.selection.clone();
    let light_doc = work.state.light();
    let format = work.state.format;
    let mut stand_in = stroke.stand_in.take();
    let on_mask = stand_in.is_some();
    // 塗抹的合併取樣要看得到這一筆已經畫上去的部分:留一份狀態,每個印章後把目前圖層同步過去。
    // 合併取樣的修復也一樣:目的地是「目前」的合成(`gimpheal.c` 的 `dest_pickable` = 影像投影)。
    let live = stroke.retouch.as_ref().is_some_and(|r| matches!(r.effect, gimp_engine::command::RetouchEffect::Smudge { sample_merged: true, .. }))
        || stroke.clone.as_ref().is_some_and(|c| c.spec.heal && matches!(c.pixels, crate::clone::Pixels::Merged(_)));
    let mut merged_state = live.then(|| work.state.clone());
    let result = (|| -> Result<()> {
        let layer = match stand_in.as_mut() {
            Some(l) => l,
            None => work.state.layer_mut(stroke.layer).ok_or(EngineError::LayerNotFound(doc, stroke.layer))?,
        };
        let off = layer.offset;
        let mut dirty: Option<Rect> = None;
        // 一個顏色在各種精度下的值:(8 位元, 16 位元, 32 位元浮點, 感知值)。
        let colors = |color: Rgba| {
            let rgba = if on_mask { layermask::gray_u8(color) } else { color_u8_in(format, light_doc, color) };
            let px = color_px(format, light_doc, color);
            let rgba16: [u16; 4] = std::array::from_fn(|c| px.get(c * 2..c * 2 + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]])));
            let rgbaf: [f32; 4] = std::array::from_fn(|c| px.get(c * 4..c * 4 + 4).map_or(0.0, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            (rgba, rgba16, rgbaf, [color.r, color.g, color.b, color.a])
        };
        let base_colors = colors(stroke.brush.color);
        let light = if on_mask { Light::Off } else { light_doc };
        for s in samples {
            let (x, y) = (s.pos.0 - off.x as f32, s.pos.1 - off.y as f32);
            let pressure = s.pressure.clamp(0.0, 1.0);
            if let Some(my) = stroke.mypaint.as_mut() {
                dirty = union(dirty, my.motion(layer, (x, y), s, sel.as_deref()));
                continue;
            }
            if let Some(ink) = stroke.ink.as_mut() {
                dirty = union(dirty, ink.motion(layer, &mut stroke.tiles, (x, y), s, &stroke.brush, sel.as_deref(), light));
                continue;
            }
            // 筆刷管線:每個動作事件選一支筆刷(`gimp_brush_core_pre_paint`);原地不動而管線有「angular」維時不畫。
            if let Some((pipe, state, last)) = stroke.pipe.as_mut() {
                let mut cur = PipeCoords { x: x as f64, y: y as f64, pressure: pressure as f64, ..Default::default() };
                let prev = last.unwrap_or(cur);
                cur.direction = coords_direction(&prev, &cur);
                *last = Some(cur);
                if prev.x == cur.x && prev.y == cur.y && !pipe.wants_null_motion() {
                    continue;
                }
                let before = state.current;
                pipe.select_brush(state, &cur);
                if state.current != before {
                    stroke.stamps = Default::default();
                }
            }
            let motion = match stroke.motion {
                None => crate::dynamics::Motion::begin((x, y), s.time_ms, pressure, s.tilt),
                Some(m) => m.next((x, y), s.time_ms, pressure, s.tilt),
            };
            let mut motion = motion;
            motion.zoom = stroke.brush.view_zoom;
            motion.fade = stroke.brush.fade;
            let last = stroke.motion.replace(motion).unwrap_or(motion);
            let dynamics = stroke.brush.dynamics;
            // 動態縮放大小,至少 1 px。
            let size_of = |f: crate::dynamics::Factors| (stroke.brush.size * f.size).max(1.0);
            let spacing = stroke.brush.spacing.max(0.01) as f64;
            // 取點:第一個位置蓋一個印章;之後依 GIMP 的取點算法決定位置(見 `interpolate.rs`)。
            stroke.last_sample = Some(*s);
            let dabs: Vec<((f64, f64), crate::dynamics::Motion)> = match stroke.interp.as_mut() {
                Some(_) if again => vec![((x as f64, y as f64), motion)],
                None => {
                    stroke.interp = Some(Interpolator::begin((x as f64, y as f64)));
                    vec![((x as f64, y as f64), motion)]
                }
                Some(interp) => {
                    let (ax, ay) = stroke.source.axes();
                    let axes = BrushAxes {
                        x: ax,
                        y: ay,
                        scale: size_of(crate::dynamics::factors(dynamics, &motion)) as f64 / stroke.source.max_side() as f64,
                        turns: -(stroke.brush.angle as f64) / 360.0,
                    };
                    let spacing = crate::dynamics::spacing(spacing, &crate::dynamics::factors(dynamics, &motion));
                    let amount = stroke.brush.jitter;
                    let half = (ax.0.hypot(ax.1) * axes.scale, ay.0.hypot(ay.1) * axes.scale);
                    interp.interpolate((x as f64, y as f64), spacing, axes).into_iter().map(|d| {
                        let p = last.lerp(&motion, d.progress as f32);
                        if amount <= 0.0 {
                            return (d.pos, p);
                        }
                        let (dx, dy) = crate::dynamics::jitter(amount, &crate::dynamics::factors(dynamics, &p), &p, half);
                        ((d.pos.0 + dx, d.pos.1 + dy), p)
                    }).collect()
                }
            };
            // 對稱繪畫(`gimp_mirror_update_strokes` / `gimp_mirror_get_transform`):每個印章依序複製到
            // 原位置、水平、垂直、中心對稱的位置;後三個的筆刷變形是 (180°, 反射)、(0°, 反射)、(180°, 不反射)。
            let m = stroke.brush.mirror;
            let (axis_x, axis_y) = (m.x - off.x as f64, m.y - off.y as f64);
            for ((dx, dy), p) in dabs {
                let copies = m.copies((dx, dy), (axis_x, axis_y), (layer.size.w as f64, layer.size.h as f64));
                // 鏡射的編號固定是 0..4(關掉的軸留空)。
                if stroke.stamps.len() < copies.len().max(4) {
                    stroke.stamps.resize_with(copies.len().max(4), || None);
                }
                let f = crate::dynamics::factors(dynamics, &p);
                let (size, turn) = (size_of(f), f.angle * 360.0);
                let hardness = stroke.brush.hardness * f.hardness;
                // `gimpbrushcore.c`:長寬比是 0 時動態用整個範圍的一半(±10),否則當倍數。
                let base_aspect = stroke.brush.aspect_ratio;
                let aspect = f.aspect.map_or(base_aspect, |v| if base_aspect == 0.0 { 10.0 * v } else { base_aspect * v });
                // 顏色輸出:每個印章取漸層上的一色(`gimp_paintbrush_paint`)。
                let (rgba, rgba16, rgbaf, rgbaf_perceptual) = match (f.color, &stroke.brush.ramp) {
                    (Some(v), Some(ramp)) if !ramp.is_empty() => colors(ramp[(v.clamp(0.0, 1.0) * (ramp.len() - 1) as f32).round() as usize]),
                    _ => base_colors,
                };
                let force = f.force.unwrap_or(stroke.brush.force);
                // 力道是遮罩值的倍數(0.5 = 原遮罩);硬邊遮罩不受影響。
                let push = if stroke.brush.hard { 1.0 } else { 2.0 * force };
                for &(slot, (cx, cy), sym) in &copies {
                    if let Some(e) = stroke.expand.as_mut() {
                        let half = size as f64 / 2.0;
                        let (x1, y1) = ((cx + off.x as f64 - half).floor() as i32, (cy + off.y as f64 - half).floor() as i32);
                        e.dab(x1, y1, x1 + size.ceil() as i32 + 1, y1 + size.ceil() as i32 + 1);
                    }
                    // 視圖反射的筆刷:對稱的角度要反向(`gimp_brush_core_get_angle`)。
                    let sym = if stroke.brush.reflect { (-sym.0, !sym.1) } else { sym };
                    let mut cache = match stroke.stamps[slot].take() {
                        Some((k, b)) if k == (size, turn, hardness, aspect) => (k, b),
                        _ => {
                            let b = &stroke.brush;
                            match &stroke.pipe {
                                // 縮放比用整條管線的長邊,遮罩取目前選到的那支。
                                Some((pipe, state, _)) => {
                                    let current = BrushSource::Bitmap(pipe.brushes[state.current].clone());
                                    ((size, turn, hardness, aspect), StampBrush::with_scale(&current, size as f64 / stroke.source.max_side() as f64, aspect, b.angle - turn, hardness, sym))
                                }
                                None => ((size, turn, hardness, aspect), StampBrush::with_scale(&stroke.source, size as f64 / stroke.source.max_side() as f64, aspect, b.angle - turn, hardness, sym)),
                            }
                        }
                    };
                    let tiles = &mut stroke.tiles;
                    // 仿製的來源:複本跟著鏡射(`disable-transformation` 時只搬位置)。
                    let mirrored = !m.disable_transform && m.tiling.is_none() && m.mandala.is_none();
                    let flip = (mirrored && (slot == 2 || slot == 3), mirrored && (slot == 1 || slot == 3));
                    let doc_at = |x: f64, y: f64| (x as f32 + off.x as f32, y as f32 + off.y as f32);
                    let clone = stroke.clone.as_deref().map(|s| (s, s.map(doc_at(cx, cy), doc_at(dx, dy), flip)));
                    if let Some(r) = stroke.retouch.as_mut() {
                        r.rate_scale = f.rate;
                    }
                    let from_gradient = f.color.is_some() && stroke.brush.ramp.as_ref().is_some_and(|r| !r.is_empty());
                    let done = stroke.retouch.as_mut().map(|r| retouch_stamp(layer, tiles, cx as f32, cy as f32, &mut cache.1, &stroke.brush, sel.as_deref(), rgbaf_perceptual, from_gradient, merged_state.as_ref(), r, slot, f.opacity, push));
                    dirty = union(dirty, match clone {
                        _ if done.is_some() => done.flatten(),
                        Some((s, map)) if s.spec.heal => heal_stamp(layer, cx as f32, cy as f32, &mut cache.1, &stroke.brush, sel.as_deref(), light, s, map, push, merged_state.as_ref()),
                        _ => stamp(layer, tiles, cx as f32, cy as f32, &mut cache.1, &stroke.brush, rgba, rgba16, rgbaf, sel.as_deref(), light, clone, stroke.flow * f.flow, f.opacity, stroke.anti, push),
                    });
                    if let Some(m) = merged_state.as_mut() {
                        if let Some(l) = m.layer_mut(stroke.layer) {
                            *l = layer.clone();
                        }
                    }
                    stroke.stamps[slot] = Some(cache);
                }
            }
        }
        if let Some(r) = dirty {
            if on_mask {
                let stand = stand_in.as_ref().expect("on_mask");
                if let Some(id) = stroke.channel {
                    let size = work.state.size;
                    let c = work.state.channels.iter_mut().find(|c| c.id == id).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
                    crate::channel::sync(size, c, stand, r);
                } else {
                    let l = work.state.layer_mut(stroke.layer).ok_or(EngineError::LayerNotFound(doc, stroke.layer))?;
                    layermask::sync_tiles(l, stand, r);
                }
            }
            work.mark_dirty(Rect::new(r.x + off.x, r.y + off.y, r.w, r.h));
        }
        Ok(())
    })();
    stroke.stand_in = stand_in;
    work.stroke = Some(stroke);
    result
}

/// 一個修復印章(圖層座標):硬邊遮罩內解方程,軟邊遮罩貼回(`gimp_heal_motion`)。
#[allow(clippy::too_many_arguments)]
fn heal_stamp(
    layer: &mut Layer,
    cx: f32,
    cy: f32,
    brush_mask: &mut StampBrush,
    brush: &BrushSettings,
    sel: Option<&Selection>,
    light: Light,
    sampler: &crate::clone::Sampler,
    map: crate::clone::Map,
    force: f32,
    merged: Option<&crate::state::State>,
) -> Option<Rect> {
    let off = layer.offset;
    let origin = |m: &BrushMask| (cx.floor() as i32 - (m.w >> 1) as i32, cy.floor() as i32 - (m.h >> 1) as i32);
    let soft = brush_mask.mask_at(cx, cy, brush.hard);
    let ((sx, sy), sw, sh, soft) = (origin(soft), soft.w, soft.h, soft.data.clone());
    let area = intersect(Rect::new(sx, sy, sw as u32, sh as u32), layer.local_rect());
    if area.is_empty() {
        return None;
    }
    let hard = brush_mask.mask_at(cx, cy, true);
    let (hx, hy) = origin(hard);
    let inside = |x: i32, y: i32| {
        let (i, j) = (x - hx, y - hy);
        i >= 0 && j >= 0 && (i as usize) < hard.w && (j as usize) < hard.h && hard.data[j as usize * hard.w + i as usize] > 0.0
    };
    let opacity = brush.opacity.clamp(0.0, 1.0);
    let cover = |x: i32, y: i32| (soft[(y - sy) as usize * sw + (x - sx) as usize] * force).min(1.0) * opacity * sel.map_or(255, |s| s.get(x + off.x, y + off.y)) as f32 / 255.0;
    let merged = merged.map(|st| crate::merged_linear(st, Rect::new(area.x + off.x, area.y + off.y, area.w, area.h)));
    crate::clone::heal_dab(layer, sampler, area, map, inside, cover, light, merged.as_deref()).then_some(area)
}

/// 塗抹 / 模糊 / 加深之類的一個印章(圖層座標),見 `retouch.rs`。
#[allow(clippy::too_many_arguments)]
fn retouch_stamp(
    layer: &mut Layer,
    tiles: &mut HashMap<TileCoord, StrokeTile>,
    cx: f32,
    cy: f32,
    brush_mask: &mut StampBrush,
    brush: &BrushSettings,
    sel: Option<&Selection>,
    color: [f32; 4],
    // `color` 來自漸層(色彩動態);否則彩色筆刷用自己的像素圖。
    from_gradient: bool,
    merged: Option<&crate::state::State>,
    state: &mut crate::retouch::Retouch,
    // 對稱的第幾個複本(塗抹的累積緩衝各自獨立)與動態的不透明度倍數。
    slot: usize,
    dynamic_opacity: f32,
    force: f32,
) -> Option<Rect> {
    use gimp_engine::command::RetouchEffect;
    let off = layer.offset;
    let mask = brush_mask.mask_at(cx, cy, brush.hard);
    let (mx, my, mw, data) = (cx.floor() as i32 - (mask.w >> 1) as i32, cy.floor() as i32 - (mask.h >> 1) as i32, mask.w, mask.data.clone());
    let area = intersect(Rect::new(mx, my, mw as u32, mask.h as u32), layer.local_rect());
    if area.is_empty() {
        return None;
    }
    let cover = |x: i32, y: i32| (data[(y - my) as usize * mw + (x - mx) as usize] * force).min(1.0) * sel.map_or(255, |s| s.get(x + off.x, y + off.y)) as f32 / 255.0;
    // 只有加深 / 加亮有 constant 模式(`gimp_dodge_burn_motion` 依 `application_mode` 選來源)。
    let constant = !brush.incremental && matches!(state.effect, RetouchEffect::Dodge { .. } | RetouchEffect::Burn { .. });
    let merged = merged.map(|st| crate::merged_linear(st, Rect::new(area.x + off.x, area.y + off.y, area.w, area.h)));
    // 塗抹的 flow 混入什麼顏色(`gimp_smudge_motion`):漸層色、彩色筆刷的像素圖、前景色,依序。
    let pixmap = (!from_gradient && matches!(state.effect, RetouchEffect::Smudge { .. })).then(|| brush_mask.pixmap()).flatten();
    let ul = pixmap.as_ref().map(|p| pixmap_origin(p, cx, cy));
    let paint = |x: i32, y: i32| match (&pixmap, ul) {
        (Some(p), Some(ul)) => pixmap_at(p, ul, x, y),
        _ => color,
    };
    crate::retouch::dab(layer, state, slot, area, (cx, cy), brush.size, paint, merged.as_deref(), (brush.opacity * dynamic_opacity).clamp(0.0, 1.0), cover, constant.then_some(tiles));
    Some(area)
}

/// 彩色像素圖的左上角(`gimp_brush_core_color_area_with_pixmap`)。
fn pixmap_origin(p: &MaskU8, cx: f32, cy: f32) -> (i32, i32) {
    let adjust = |n: usize, c: f32| if n % 2 == 0 { (c + 0.5) as i32 - c.floor() as i32 } else { 0 };
    (cx.floor() as i32 - (p.w >> 1) as i32 + adjust(p.w, cx), cy.floor() as i32 - (p.h >> 1) as i32 + adjust(p.h, cy))
}

/// 像素圖在 `(x, y)` 的顏色(感知值,不透明);超出處取最近的邊緣像素。
fn pixmap_at(p: &MaskU8, (ux, uy): (i32, i32), x: i32, y: i32) -> [f32; 4] {
    let (px, py) = ((x - ux).clamp(0, p.w as i32 - 1) as usize, (y - uy).clamp(0, p.h as i32 - 1) as usize);
    let o = (py * p.w + px) * 3;
    let v = |c: usize| p.data[o + c] as f32 / 255.0;
    [v(0), v(1), v(2), 1.0]
}

/// 蓋一個印章(圖層座標),回傳受影響的矩形(圖層座標)。
///
/// 位置 = `floor(座標) − 遮罩寬 / 2`(`gimp_brush_core_paste_canvas`),遮罩是依座標小數部分取樣的
/// 子像素版本(鉛筆則是硬邊版本)。
#[allow(clippy::too_many_arguments)]
fn stamp(
    layer: &mut Layer,
    tiles: &mut HashMap<TileCoord, StrokeTile>,
    cx: f32,
    cy: f32,
    brush_mask: &mut StampBrush,
    brush: &BrushSettings,
    rgba: [u8; 4],
    rgba16: [u16; 4],
    rgbaf: [f32; 4],
    sel: Option<&Selection>,
    light: Light,
    clone: Option<(&crate::clone::Sampler, crate::clone::Map)>,
    flow: f32,
    // 動態不透明度:constant 模式下是覆蓋率的上限(`combine_paint_mask_to_canvas_mask`)。
    dyn_opacity: f32,
    anti: bool,
    // 力道:遮罩值的倍數(結果限制在 1)。
    force: f32,
) -> Option<Rect> {
    let off = layer.offset;
    let bpp = layer.bpp;
    let deep = layer.bpp == 8;
    let float = layer.bpp == 16;
    // 彩色筆刷:顏色取自變形後的像素圖(`gimp_brush_core_color_area_with_pixmap`),左上角是 `floor(座標) − 寬 / 2`,
    // 偶數邊長再加 `ROUND(座標) − floor(座標)`。遮罩之外、像素圖之外的地方 GIMP 不複製(沿用緩衝的舊內容),
    // 這裡取最近的邊緣像素。像素圖一律用 incremental(`gimp_paintbrush_real_get_paint_params`)。
    let pixmap = brush_mask.pixmap();
    let ul = pixmap.as_ref().map(|p| pixmap_origin(p, cx, cy));
    let mask: &BrushMask = brush_mask.mask_at(cx, cy, brush.hard);
    let (mx, my) = (cx.floor() as i32 - (mask.w >> 1) as i32, cy.floor() as i32 - (mask.h >> 1) as i32);
    let bounds = intersect(Rect::new(mx, my, mask.w as u32, mask.h as u32), layer.local_rect());
    if bounds.is_empty() {
        return None;
    }
    // 整筆的不透明度(前景色本身的 alpha 也算在內;彩色筆刷沒有前景色)。
    let color_alpha = if float { rgbaf[3] } else if deep { rgba16[3] as f32 / 65535.0 } else { rgba[3] as f32 / 255.0 };
    let opacity = brush.opacity.clamp(0.0, 1.0) * if pixmap.is_some() || clone.is_some() { 1.0 } else { color_alpha };
    let incremental = brush.incremental || (pixmap.is_some() && clone.is_none());
    for coord in Layer::coords_in(bounds) {
        let tr = Layer::tile_rect(coord);
        let part = intersect(bounds, tr);
        // 第一次碰到這個分塊時,在寫入前留下原始內容。
        let stroke_tile = tiles.entry(coord).or_insert_with(|| StrokeTile {
            original: layer.tiles.get(&coord).cloned(),
            mask: vec![0; (STORE_TILE * STORE_TILE) as usize],
        });
        let tile = layer.tile_for_write(coord);
        let mut dice = crate::blend::Dice::default();
        for y in part.y..part.y + part.h as i32 {
            for x in part.x..part.x + part.w as i32 {
                let cov = (mask.data[(y - my) as usize * mask.w + (x - mx) as usize] * force).min(1.0) * flow;
                if cov <= 0.0 {
                    continue;
                }
                // 選取遮罩限制整筆的結果(0 = 完全不畫),不是每個印章的覆蓋率。
                let m = sel.map_or(255, |s| s.get(x + off.x, y + off.y));
                if m == 0 {
                    continue;
                }
                // 仿製:超出來源的像素不畫,也不累積覆蓋率。來源的 Alpha 乘進覆蓋率。
                let cloned = match clone {
                    Some((s, map)) => match s.get_mapped(map, x + off.x, y + off.y, bpp, light) {
                        Some(px) => Some(px),
                        None => continue,
                    },
                    None => None,
                };
                let k = ((y - tr.y) * STORE_TILE as i32 + (x - tr.x)) as usize;
                // 繪圖模式:三種深度同一條路(`mode.rs`)。覆蓋率的累積方式與下面相同。
                if brush.mode != PaintMode::Normal && !brush.erase {
                    let px = |t: &[u8]| crate::mode::read(light, &t[k * bpp..k * bpp + bpp]);
                    let (covered, old) = if incremental {
                        (cov * dyn_opacity, px(tile))
                    } else {
                        let before = stroke_tile.mask[k] as f32 / 65535.0;
                        let covered = accumulate(before, cov, dyn_opacity);
                        stroke_tile.mask[k] = (covered * 65535.0 + 0.5) as u16;
                        (covered, stroke_tile.original.as_ref().map_or([0.0; 4], |t| px(t)))
                    };
                    let src = match (cloned.as_ref(), &pixmap, ul) {
                        (Some(px), ..) => crate::mode::read(light, &px[..bpp]),
                        (None, Some(p), Some((ux, uy))) => {
                            let (px, py) = ((x - ux).clamp(0, p.w as i32 - 1) as usize, (y - uy).clamp(0, p.h as i32 - 1) as usize);
                            let o = (py * p.w + px) * 3;
                            let v = |c: usize| if light.on() { crate::fcomp::decode(p.data[o + c] as f32 / 255.0) } else { p.data[o + c] as f32 / 255.0 };
                            [v(0), v(1), v(2), 1.0]
                        }
                        _ if float => rgbaf,
                        _ if deep => crate::mode::read(light, &rgba16.map(u16::to_le_bytes).concat()),
                        _ => crate::mode::read(light, &rgba),
                    };
                    let a = covered * opacity * (m as f32 / 255.0) * cloned.as_ref().map_or(1.0, |_| src[3]);
                    let roll = brush.mode.blend().map_or(0, |m| dice.roll(m, x, y));
                    crate::mode::paint(brush.mode, light, &mut tile[k * bpp..k * bpp + bpp], old, src, a, roll);
                    continue;
                }
                if float {
                    // 32 位元浮點:同一套算式,線性、非預乘的 f32(只在線性光合成,`NewDocument` 保證)。
                    let rd = |t: &[u8]| -> [f32; 4] { std::array::from_fn(|c| f32::from_le_bytes([t[k * 16 + c * 4], t[k * 16 + c * 4 + 1], t[k * 16 + c * 4 + 2], t[k * 16 + c * 4 + 3]])) };
                    let (covered, old) = if incremental {
                        (cov * dyn_opacity, rd(tile))
                    } else {
                        let before = stroke_tile.mask[k] as f32 / 65535.0;
                        let covered = accumulate(before, cov, dyn_opacity);
                        stroke_tile.mask[k] = (covered * 65535.0 + 0.5) as u16;
                        (covered, stroke_tile.original.as_ref().map_or([0.0; 4], |t| rd(t)))
                    };
                    let f = |px: &[u8; 16], c: usize| f32::from_le_bytes([px[c * 4], px[c * 4 + 1], px[c * 4 + 2], px[c * 4 + 3]]);
                    let a = covered * opacity * (m as f32 / 255.0) * cloned.as_ref().map_or(1.0, |px| f(px, 3));
                    let da = old[3];
                    let src: [f32; 4] = match (&pixmap, ul) {
                        _ if cloned.is_some() => std::array::from_fn(|c| f(cloned.as_ref().unwrap(), c)),
                        (Some(p), Some((ux, uy))) => {
                            let (px, py) = ((x - ux).clamp(0, p.w as i32 - 1) as usize, (y - uy).clamp(0, p.h as i32 - 1) as usize);
                            let o = (py * p.w + px) * 3;
                            [0, 1, 2].map(|c| crate::fcomp::decode(p.data[o + c] as f32 / 255.0)).into_iter().chain([1.0]).collect::<Vec<_>>().try_into().unwrap()
                        }
                        _ => rgbaf,
                    };
                    let mut out = old;
                    if brush.erase {
                        out[3] = if anti { da + (1.0 - da) * a } else { da * (1.0 - a) };
                    } else if a > 0.0 {
                        let oa = a + da * (1.0 - a);
                        for c in 0..3 {
                            out[c] = (src[c] * a + old[c] * da * (1.0 - a)) / oa.max(1e-6);
                        }
                        out[3] = oa;
                    }
                    for c in 0..4 {
                        tile[k * 16 + c * 4..k * 16 + c * 4 + 4].copy_from_slice(&out[c].to_le_bytes());
                    }
                    continue;
                }
                if deep {
                    // 16 位元:同一套算式,顏色與 alpha 用 16 位元;只在線性光合成(`NewDocument` 保證)。
                    let rd = |t: &[u8]| -> [u16; 4] { std::array::from_fn(|c| u16::from_le_bytes([t[k * 8 + c * 2], t[k * 8 + c * 2 + 1]])) };
                    let (covered, old) = if incremental {
                        (cov * dyn_opacity, rd(tile))
                    } else {
                        let before = stroke_tile.mask[k] as f32 / 65535.0;
                        let covered = accumulate(before, cov, dyn_opacity);
                        stroke_tile.mask[k] = (covered * 65535.0 + 0.5) as u16;
                        (covered, stroke_tile.original.as_ref().map_or([0; 4], |t| rd(t)))
                    };
                    let w = |px: &[u8; 16], c: usize| u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]);
                    let a = covered * opacity * (m as f32 / 255.0) * cloned.as_ref().map_or(1.0, |px| w(px, 3) as f32 / 65535.0);
                    let da = old[3] as f32 / 65535.0;
                    let src: [u16; 4] = match (&pixmap, ul) {
                        _ if cloned.is_some() => std::array::from_fn(|c| w(cloned.as_ref().unwrap(), c)),
                        (Some(p), Some((ux, uy))) => {
                            let (px, py) = ((x - ux).clamp(0, p.w as i32 - 1) as usize, (y - uy).clamp(0, p.h as i32 - 1) as usize);
                            let o = (py * p.w + px) * 3;
                            [linear::stored16(light, p.data[o]), linear::stored16(light, p.data[o + 1]), linear::stored16(light, p.data[o + 2]), 65535]
                        }
                        _ => rgba16,
                    };
                    let mut out = old;
                    if brush.erase {
                        out[3] = ((if anti { da + (1.0 - da) * a } else { da * (1.0 - a) }) * 65535.0 + 0.5) as u16;
                    } else if a > 0.0 {
                        let oa = a + da * (1.0 - a);
                        for c in 0..3 {
                            out[c] = linear::over_straight16(light, old[c], src[c], a, da, oa);
                        }
                        out[3] = (oa * 65535.0 + 0.5) as u16;
                    }
                    for c in 0..4 {
                        tile[k * 8 + c * 2..k * 8 + c * 2 + 2].copy_from_slice(&out[c].to_le_bytes());
                    }
                    continue;
                }
                let i = k * 4;
                // constant:累積覆蓋率後蓋回下筆前的像素;incremental:直接疊在目前的像素上。
                let (covered, old): (f32, [u8; 4]) = if incremental {
                    (cov * dyn_opacity, [tile[i], tile[i + 1], tile[i + 2], tile[i + 3]])
                } else {
                    let before = stroke_tile.mask[k] as f32 / 65535.0;
                    let covered = accumulate(before, cov, dyn_opacity);
                    stroke_tile.mask[k] = (covered * 65535.0 + 0.5) as u16;
                    (covered, stroke_tile.original.as_ref().map_or([0; 4], |t| [t[i], t[i + 1], t[i + 2], t[i + 3]]))
                };
                let a = covered * opacity * (m as f32 / 255.0) * cloned.as_ref().map_or(1.0, |px| px[3] as f32 / 255.0);
                let da = old[3] as f32 / 255.0;
                let rgba = match (&pixmap, ul) {
                    _ if cloned.is_some() => cloned.as_ref().map(|px| [px[0], px[1], px[2], px[3]]).unwrap(),
                    (Some(p), Some((ux, uy))) => {
                        let (px, py) = ((x - ux).clamp(0, p.w as i32 - 1) as usize, (y - uy).clamp(0, p.h as i32 - 1) as usize);
                        let o = (py * p.w + px) * 3;
                        [linear::stored8(light, p.data[o]), linear::stored8(light, p.data[o + 1]), linear::stored8(light, p.data[o + 2]), 255]
                    }
                    _ => rgba,
                };
                if brush.erase {
                    tile[i + 3] = ((if anti { da + (1.0 - da) * a } else { da * (1.0 - a) }) * 255.0 + 0.5) as u8;
                } else if a > 0.0 {
                    let oa = a + da * (1.0 - a);
                    for c in 0..3 {
                        let dc = old[c] as f32;
                        let sc = rgba[c] as f32;
                        tile[i + c] = if light.on() {
                            linear::over_straight(light, old[c], rgba[c], a, da, oa)
                        } else {
                            ((sc * a + dc * da * (1.0 - a)) / oa.max(1e-6) + 0.5) as u8
                        };
                    }
                    tile[i + 3] = (oa * 255.0 + 0.5) as u8;
                }
            }
        }
    }
    let _ = tile_mut; // 與 state 共用的輔助函式,此處僅確認匯入
    Some(bounds)
}
