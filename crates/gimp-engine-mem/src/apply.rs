//! 把 `Command` 套用到工作副本(`Work`)。交易提交前,所有修改都只發生在這裡。

use gimp_engine::BlendSpace;
use crate::linear;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gimp_engine::command::{BrushSettings, LayerPosition, SelectionShape, StrokeSample};
use gimp_engine::extension::{PixelBuffer, PixelTile, ProcedureContext};
use gimp_engine::{
    Command, CommandOutcome, DocId, EngineError, ImageAccess, LayerId, LayerKind, PixelFormat, Point, ProcedureCall,
    ProcedureRegistry, Rect, Result, Rgba, Size, TileCoord, Value,
};

use std::collections::HashMap;
use crate::selection::{blend_px, blend_tile, FlatPixels, LayerPixels, Selection};
use crate::state::{tile_mut, Layer, State, TileData, STORE_TILE};

/// 一筆進行中的筆劃。
struct Stroke {
    layer: LayerId,
    brush: BrushSettings,
    last: Option<(f32, f32)>,
    /// 距離下一個印章還差多少像素(跨 segment 保持間距連續)。
    carry: f32,
    /// 這一筆碰過的儲存分塊。
    tiles: HashMap<TileCoord, StrokeTile>,
    /// 目前半徑的印章剖面(半徑隨壓力變,變了才重算)。
    profile: (f32, Vec<f32>),
}

/// 一筆進行中、一個儲存分塊的狀態(GIMP `GIMP_PAINT_CONSTANT`:`gimppaintcore.c` 的 `gimp_paint_core_paste`)。
struct StrokeTile {
    /// 下筆前的像素(`None` = 全透明)。
    original: Option<TileData>,
    /// 累積的覆蓋率(0..=65535),`m += (1 − m) × 印章覆蓋率`(`gimp-gegl-loops.cc` 的
    /// `gimp_gegl_combine_mask_weird`,沒有筆刷動態時 `paint_opacity` = 1)。
    mask: Vec<u16>,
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
    stroke: Option<Stroke>,
    next_layer_id: Arc<AtomicU64>,
}

pub struct Env<'a> {
    pub doc: DocId,
    pub registry: &'a ProcedureRegistry,
    pub is_cancelled: &'a (dyn Fn() -> bool + Sync),
    pub progress: &'a (dyn Fn(f32, &str) + Sync),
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

impl Work {
    pub fn new(state: State, next_layer_id: Arc<AtomicU64>) -> Self {
        Self { state, dirty: None, structure_changed: false, delta: None, structure_delta: false, selection_changed: false, stroke: None, next_layer_id }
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

    fn insert_at(&mut self, layer: Layer, at: LayerPosition, doc: DocId) -> Result<()> {
        let idx = match at {
            LayerPosition::Top => 0,
            LayerPosition::Above(id) => self.state.index_of(id).ok_or(EngineError::LayerNotFound(doc, id))?,
            LayerPosition::Below(id) => self.state.index_of(id).ok_or(EngineError::LayerNotFound(doc, id))? + 1,
            LayerPosition::IntoGroup(_) => return Err(EngineError::NotAllowed("group layers are not implemented".into())),
        };
        self.state.layers.insert(idx, layer);
        Ok(())
    }
}

pub fn color_u8(c: Rgba) -> [u8; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    [q(c.r), q(c.g), q(c.b), q(c.a)]
}

/// 命令的 Undo 標籤(歷史面板顯示用)。
pub fn label_of(cmd: &Command) -> String {
    match cmd {
        Command::AddLayer { .. } => "Add Layer",
        Command::RemoveLayer { .. } => "Remove Layer",
        Command::DuplicateLayer { .. } => "Duplicate Layer",
        Command::MoveLayer { .. } => "Move Layer",
        Command::SetLayer { .. } => "Layer Attributes",
        Command::SetActiveLayer { .. } => "Select Layer",
        Command::Fill { .. } => "Fill",
        Command::BucketFill { .. } => "Bucket Fill",
        // 只有縮放與平移時沒有非對角項。
        Command::Transform { matrix, .. } if matrix[1] == 0.0 && matrix[2] == 0.0 => "Scale",
        Command::Transform { .. } => "Rotate",
        Command::Flip { horizontal: true, .. } => "Flip horizontally",
        Command::Flip { horizontal: false, .. } => "Flip vertically",
        Command::FloatSelection { .. } => "Float Selection",
        Command::AnchorFloating { .. } => "Anchor Floating Selection",
        Command::FloatingToLayer { .. } => "Floating Selection to Layer",
        Command::CancelFloating { .. } => "Cancel Floating Selection",
        Command::ApplyFilter { filter, .. } => return format!("Filter {}", filter.name),
        Command::StrokeBegin { .. } | Command::StrokeSegment { .. } | Command::StrokeEnd { .. } => "Paint Stroke",
        Command::Call(c) => return c.name.clone(),
        Command::Select { shape, .. } => match shape {
            SelectionShape::All => "Select All",
            SelectionShape::None => "Select None",
            SelectionShape::Invert => "Invert Selection",
            SelectionShape::Feather { .. } => "Feather Selection",
            SelectionShape::Grow { .. } => "Grow Selection",
            SelectionShape::Shrink { .. } => "Shrink Selection",
            SelectionShape::Rect(_) => "Rectangle Select",
            SelectionShape::Ellipse { .. } => "Ellipse Select",
            SelectionShape::FromLayerAlpha(_) => "Alpha to Selection",
            SelectionShape::Wand { options, .. } if !options.contiguous => "Select by Color",
            SelectionShape::Wand { .. } => "Fuzzy Select",
        },
        _ => "Edit",
    }
    .to_owned()
}

/// 套用一個命令。文件層級命令(New/Open/Save/Export/Close)由引擎處理,不會走到這裡。
pub fn apply(work: &mut Work, cmd: Command, env: &Env<'_>) -> Result<CommandOutcome> {
    let mut out = CommandOutcome::default();
    match cmd {
        Command::AddLayer { name, kind, at, .. } => {
            if kind != LayerKind::Raster {
                return Err(EngineError::NotAllowed("only raster layers are implemented".into()));
            }
            let layer = Layer::new(work.new_layer_id(), name, work.state.size);
            out.created_layers.push(layer.id);
            work.state.active = Some(layer.id);
            work.insert_at(layer, at, env.doc)?;
            work.mark_structure();
        }
        Command::RemoveLayer { layer, .. } => {
            let idx = work.state.index_of(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let removed = work.state.layers.remove(idx);
            crate::float::detach_from(&mut work.state, layer);
            if work.state.active == Some(layer) {
                work.state.active = work.state.layers.first().map(|l| l.id);
            }
            work.mark_dirty(removed.doc_rect());
            work.mark_structure();
        }
        Command::DuplicateLayer { layer, .. } => {
            let idx = work.state.index_of(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let mut copy = work.state.layers[idx].clone(); // 分塊以 Arc 共享,幾乎不花記憶體
            copy.id = work.new_layer_id();
            copy.floating_of = None;
            copy.float_origin = None;
            copy.name = format!("{} copy", copy.name);
            out.created_layers.push(copy.id);
            work.mark_dirty(copy.doc_rect());
            work.state.layers.insert(idx, copy);
            work.mark_structure();
        }
        Command::MoveLayer { layer, to, .. } => {
            let idx = work.state.index_of(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let l = work.state.layers.remove(idx);
            let rect = l.doc_rect();
            work.insert_at(l, to, env.doc)?;
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::SetLayer { layer, patch, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let before = l.doc_rect();
            if let Some(v) = patch.name {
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
            work.state.active = Some(layer);
            work.mark_structure();
        }
        Command::Select { op, shape, .. } => {
            // 新的選取會先錨定浮動選取(GIMP 的選取工具同樣如此)。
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
                SelectionShape::Shrink { radius } => old.as_deref().and_then(|s| s.shrink(radius, false)),
                shape => {
                    let new = match shape {
                        SelectionShape::All => Some(Selection::all(size)),
                        SelectionShape::Rect(r) => Selection::rect(size, r),
                        SelectionShape::Ellipse { rect, antialias } => Selection::ellipse(size, rect, antialias),
                        SelectionShape::FromLayerAlpha(id) => Selection::from_layer_alpha(size, work.layer(id, env.doc)?),
                        SelectionShape::Wand { at, options, .. } if options.sample_merged => {
                            let flat = crate::flatten(&work.state);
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
                        | SelectionShape::Shrink { .. } => unreachable!("handled above"),
                    };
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
        Command::Transform { layer, matrix, interpolation, .. } => {
            let layer = float_if_selected(work, env, layer, &mut out)?;
            let linear_light = work.state.blend_space == BlendSpace::Linear;
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let changed = crate::transform::transform_layer(l, None, &crate::transform::widen(matrix), interpolation, linear_light, None)?;
            if !changed.is_empty() {
                // 圖層大小與位置可能改變。
                work.structure_changed = true;
                work.mark_dirty(changed);
            }
        }
        Command::Flip { layer, horizontal, .. } => {
            let layer = float_if_selected(work, env, layer, &mut out)?;
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let changed = crate::flip::flip_layer(l, horizontal)?;
            work.mark_dirty(changed);
        }
        Command::FloatSelection { layer, .. } => {
            let id = float_selection(work, env, layer)?;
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
        Command::BucketFill { layer, at, color, opacity, options, .. } => {
            work.layer(layer, env.doc)?;
            let mut rgba = color_u8(color);
            rgba[3] = (rgba[3] as f32 * opacity.clamp(0.0, 1.0) + 0.5) as u8;
            if let Some(changed) = crate::bucket::bucket_fill(&mut work.state, layer, at, rgba, &options)? {
                work.mark_dirty(changed);
            }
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
            let linear_light = work.state.blend_space == BlendSpace::Linear;
            fill_layer(work.state.layer_mut(layer).expect("checked"), color_u8(color), sel.as_deref(), linear_light);
            work.mark_dirty(rect);
        }
        Command::ApplyFilter { layer, filter, region, .. } => {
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
        Command::StrokeBegin { layer, brush, .. } => {
            let l = work.layer(layer, env.doc)?;
            if l.locked {
                return Err(EngineError::NotAllowed("layer is locked".into()));
            }
            work.stroke = Some(Stroke { layer, brush, last: None, carry: 0.0, tiles: HashMap::new(), profile: (0.0, Vec::new()) });
        }
        Command::StrokeSegment { samples, .. } => stroke_segment(work, &samples, env.doc)?,
        Command::StrokeEnd { .. } => {
            work.stroke = None;
        }
        other => {
            return Err(EngineError::NotAllowed(format!("not implemented by the in-memory engine: {other:?}").chars().take(120).collect()));
        }
    }
    Ok(out)
}

/// 把 `layer` 上的選取剪成浮動選取並清除選取;回傳浮動圖層。
fn float_selection(work: &mut Work, env: &Env<'_>, layer: LayerId) -> Result<LayerId> {
    let id = work.new_layer_id();
    let selection = work.state.selection.clone();
    let linear_light = work.state.blend_space == BlendSpace::Linear;
    let rect = crate::float::float_selection(&mut work.state, env.doc, layer, id, selection.as_ref(), linear_light)?;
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
    let id = float_selection(work, env, layer)?;
    out.created_layers.push(id);
    Ok(id)
}

/// 有浮動選取就錨定;回傳是否有錨定。
fn anchor_floating(work: &mut Work, env: &Env<'_>) -> Result<bool> {
    if !crate::float::has_floating(&work.state) {
        return Ok(false);
    }
    let linear_light = work.state.blend_space == BlendSpace::Linear;
    let rect = crate::float::anchor(&mut work.state, env.doc, linear_light)?;
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(true)
}

fn fill_layer(layer: &mut Layer, rgba: [u8; 4], sel: Option<&Selection>, linear_light: bool) {
    let (w, h) = (layer.size.w as i32, layer.size.h as i32);
    let off = layer.offset;
    for coord in Layer::coords_in(layer.local_rect()) {
        let (ox, oy) = (coord.tx * STORE_TILE as i32, coord.ty * STORE_TILE as i32);
        let mut fresh = vec![0u8; (STORE_TILE * STORE_TILE * 4) as usize];
        for ly in 0..STORE_TILE as i32 {
            let y = oy + ly;
            for lx in 0..STORE_TILE as i32 {
                let x = ox + lx;
                if x < w && y < h {
                    let i = ((ly * STORE_TILE as i32 + lx) * 4) as usize;
                    fresh[i..i + 4].copy_from_slice(&rgba);
                }
            }
        }
        let data = match sel {
            None => fresh,
            Some(s) => {
                let tr = Layer::tile_rect(coord);
                let doc = Rect::new(tr.x + off.x, tr.y + off.y, STORE_TILE, STORE_TILE);
                let mut mask = vec![0u8; (STORE_TILE * STORE_TILE) as usize];
                s.fill_mask(doc, &mut mask);
                blend_tile(layer.tiles.get(&coord).map(|t| &t[..]), &fresh, &mask, linear_light)
            }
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
    let mut image = WorkImage { work };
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

/// `ImageAccess` 的實作:程序只能透過它碰像素,寫入自動標記髒區域。
struct WorkImage<'a> {
    work: &'a mut Work,
}

impl WorkImage<'_> {
    fn layer(&self, id: LayerId) -> Result<&Layer> {
        self.work.state.layer(id).ok_or(EngineError::LayerNotFound(DocId(0), id))
    }
}

impl ImageAccess for WorkImage<'_> {
    fn tile_size(&self) -> u32 {
        STORE_TILE
    }

    fn layer_format(&self, layer: LayerId) -> Result<PixelFormat> {
        self.layer(layer)?;
        Ok(PixelFormat::RGBA8)
    }

    fn layer_rect(&self, layer: LayerId) -> Result<Rect> {
        Ok(self.layer(layer)?.local_rect())
    }

    fn read_tile(&self, layer: LayerId, coord: TileCoord) -> Result<Option<PixelTile>> {
        let l = self.layer(layer)?;
        Ok(l.tiles.get(&coord).map(|data| PixelTile {
            coord,
            rect: Layer::tile_rect(coord),
            format: PixelFormat::RGBA8,
            data: data.clone(),
        }))
    }

    fn write_tile(&mut self, layer: LayerId, tile: &PixelTile) -> Result<()> {
        let linear_light = self.work.state.blend_space == BlendSpace::Linear;
        let sel = self.work.state.selection.clone();
        let l = self.work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(DocId(0), layer))?;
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
                let blended = blend_tile(l.tiles.get(&tile.coord).map(|t| &t[..]), &tile.data, &mask, linear_light);
                l.tiles.insert(tile.coord, Arc::from(blended));
            }
        }
        self.work.mark_dirty(doc);
        Ok(())
    }

    fn read_region(&self, layer: LayerId, region: Rect) -> Result<PixelBuffer> {
        let l = self.layer(layer)?;
        let mut data = vec![0u8; (region.w * region.h * 4) as usize];
        for coord in Layer::coords_in(region) {
            let Some(tile) = l.tiles.get(&coord) else { continue };
            let tr = Layer::tile_rect(coord);
            let (x0, y0) = (region.x.max(tr.x), region.y.max(tr.y));
            let (x1, y1) = ((region.x + region.w as i32).min(tr.x + tr.w as i32), (region.y + region.h as i32).min(tr.y + tr.h as i32));
            for y in y0..y1 {
                let src = (((y - tr.y) * STORE_TILE as i32 + (x0 - tr.x)) * 4) as usize;
                let dst = (((y - region.y) * region.w as i32 + (x0 - region.x)) * 4) as usize;
                let n = ((x1 - x0) * 4) as usize;
                data[dst..dst + n].copy_from_slice(&tile[src..src + n]);
            }
        }
        Ok(PixelBuffer { size: Size { w: region.w, h: region.h }, format: PixelFormat::RGBA8, data })
    }

    fn write_region(&mut self, layer: LayerId, at: Point, pixels: &PixelBuffer) -> Result<()> {
        let region = Rect::new(at.x, at.y, pixels.size.w, pixels.size.h);
        let linear_light = self.work.state.blend_space == BlendSpace::Linear;
        let sel = self.work.state.selection.clone();
        let l = self.work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(DocId(0), layer))?;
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
                let dst = (((y - tr.y) * STORE_TILE as i32 + (part.x - tr.x)) * 4) as usize;
                let src = (((y - region.y) * region.w as i32 + (part.x - region.x)) * 4) as usize;
                if sel.is_none() {
                    let n = (part.w * 4) as usize;
                    tile[dst..dst + n].copy_from_slice(&pixels.data[src..src + n]);
                } else {
                    let mrow = ((y - part.y) as u32 * part.w) as usize;
                    for k in 0..part.w as usize {
                        let (d, s2) = (dst + k * 4, src + k * 4);
                        let r = blend_px(
                            [tile[d], tile[d + 1], tile[d + 2], tile[d + 3]],
                            [pixels.data[s2], pixels.data[s2 + 1], pixels.data[s2 + 2], pixels.data[s2 + 3]],
                            mask[mrow + k],
                            linear_light,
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

// ───────────────────────── 筆刷 ─────────────────────────

fn stroke_segment(work: &mut Work, samples: &[StrokeSample], doc: DocId) -> Result<()> {
    let Some(mut stroke) = work.stroke.take() else {
        return Err(EngineError::NotAllowed("no stroke in progress".into()));
    };
    let sel = work.state.selection.clone();
    let linear_light_doc = work.state.blend_space == BlendSpace::Linear;
    let result = (|| -> Result<()> {
        let layer = work.state.layer_mut(stroke.layer).ok_or(EngineError::LayerNotFound(doc, stroke.layer))?;
        let off = layer.offset;
        let mut dirty: Option<Rect> = None;
        let rgba = color_u8(stroke.brush.color);
        let linear_light = linear_light_doc;
        for s in samples {
            let (x, y) = (s.pos.0 - off.x as f32, s.pos.1 - off.y as f32);
            let radius = (stroke.brush.size * 0.5 * (0.25 + 0.75 * s.pressure.clamp(0.0, 1.0))).max(0.5);
            let step = (stroke.brush.spacing.max(0.02) * stroke.brush.size).max(1.0);
            if stroke.profile.0 != radius {
                stroke.profile = (radius, brush_profile(radius, stroke.brush.hardness));
            }
            let profile = &stroke.profile.1;
            match stroke.last {
                None => {
                    dirty = union(dirty, stamp(layer, &mut stroke.tiles, x, y, radius, profile, &stroke.brush, rgba, sel.as_deref(), linear_light));
                    stroke.carry = step;
                }
                Some((lx, ly)) => {
                    let (dx, dy) = (x - lx, y - ly);
                    let dist = (dx * dx + dy * dy).sqrt();
                    let mut d = stroke.carry;
                    while d <= dist {
                        let t = if dist > 0.0 { d / dist } else { 1.0 };
                        let tiles = &mut stroke.tiles;
                        dirty = union(dirty, stamp(layer, tiles, lx + dx * t, ly + dy * t, radius, profile, &stroke.brush, rgba, sel.as_deref(), linear_light));
                        d += step;
                    }
                    stroke.carry = d - dist;
                }
            }
            stroke.last = Some((x, y));
        }
        if let Some(r) = dirty {
            work.mark_dirty(Rect::new(r.x + off.x, r.y + off.y, r.w, r.h));
        }
        Ok(())
    })();
    work.stroke = Some(stroke);
    result
}

/// 圓形筆刷由中心往外的覆蓋率,索引是 `距離 × OVERSAMPLING`。
///
/// 移植自 GIMP `app/core/gimpbrushgenerated.c` 的 `gauss` 與 `gimp_brush_generated_calc_lut`
/// (GPL-3.0-or-later):剖面是 `gauss((d / r) ^ (0.4 / (1 − hardness)))`,再以 1 px 寬的窗平均(抗鋸齒)。
fn brush_profile(radius: f32, hardness: f32) -> Vec<f32> {
    let (radius, hardness) = (radius as f64, hardness.clamp(0.0, 1.0) as f64);
    let exponent = if 1.0 - hardness < 4e-7 { 1e6 } else { 0.4 / (1.0 - hardness) };
    let gauss = |f: f64| if f < 0.5 { 1.0 - 2.0 * f * f } else { 2.0 * (1.0 - f) * (1.0 - f) };
    let at = |d: f64| if d > radius { 0.0 } else { gauss((d / radius).powf(exponent)) };
    let n = OVERSAMPLING;
    let length = n * (1.0 + (2.0 * (radius + 1.0).ceil().powi(2)).sqrt()).ceil() as usize;
    (0..length)
        .map(|x| {
            let d = x as f64 / n as f64;
            let sum: f64 = (0..n).map(|k| at((d + (k as f64 + 0.5) / n as f64 - 0.5).abs())).sum();
            (sum / n as f64) as f32
        })
        .collect()
}

const OVERSAMPLING: usize = 4;

/// 蓋一個圓形印章(圖層座標),回傳受影響的矩形(圖層座標)。
#[allow(clippy::too_many_arguments)]
fn stamp(
    layer: &mut Layer,
    tiles: &mut HashMap<TileCoord, StrokeTile>,
    cx: f32,
    cy: f32,
    radius: f32,
    profile: &[f32],
    brush: &BrushSettings,
    rgba: [u8; 4],
    sel: Option<&Selection>,
    linear_light: bool,
) -> Option<Rect> {
    let off = layer.offset;
    let bounds = intersect(
        Rect::new((cx - radius).floor() as i32 - 1, (cy - radius).floor() as i32 - 1, (radius * 2.0).ceil() as u32 + 3, (radius * 2.0).ceil() as u32 + 3),
        layer.local_rect(),
    );
    if bounds.is_empty() {
        return None;
    }
    // 整筆的不透明度(顏色本身的 alpha 也算在內)。
    let opacity = brush.opacity.clamp(0.0, 1.0) * (rgba[3] as f32 / 255.0);
    for coord in Layer::coords_in(bounds) {
        let tr = Layer::tile_rect(coord);
        let part = intersect(bounds, tr);
        // 第一次碰到這個分塊時,在寫入前留下原始內容。
        let stroke_tile = tiles.entry(coord).or_insert_with(|| StrokeTile {
            original: layer.tiles.get(&coord).cloned(),
            mask: vec![0; (STORE_TILE * STORE_TILE) as usize],
        });
        let tile = layer.tile_for_write(coord);
        for y in part.y..part.y + part.h as i32 {
            for x in part.x..part.x + part.w as i32 {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let d = (dx * dx + dy * dy).sqrt();
                let cov = if d < radius + 1.0 {
                    profile.get((d * OVERSAMPLING as f32).round_ties_even() as usize).copied().unwrap_or(0.0)
                } else {
                    0.0
                };
                // GIMP `gimp_brush_core_solidify_mask`:8 位元遮罩非零就是 1。
                let cov = match brush.hard {
                    true if cov * 255.0 >= 0.5 => 1.0,
                    true => 0.0,
                    false => cov,
                };
                if cov <= 0.0 {
                    continue;
                }
                // 選取遮罩限制整筆的結果(0 = 完全不畫),不是每個印章的覆蓋率。
                let m = sel.map_or(255, |s| s.get(x + off.x, y + off.y));
                if m == 0 {
                    continue;
                }
                let k = ((y - tr.y) * STORE_TILE as i32 + (x - tr.x)) as usize;
                let i = k * 4;
                // constant:累積覆蓋率後蓋回下筆前的像素;incremental:直接疊在目前的像素上。
                let (covered, old): (f32, [u8; 4]) = if brush.incremental {
                    (cov, [tile[i], tile[i + 1], tile[i + 2], tile[i + 3]])
                } else {
                    let before = stroke_tile.mask[k] as f32 / 65535.0;
                    let covered = before + (1.0 - before) * cov;
                    stroke_tile.mask[k] = (covered * 65535.0 + 0.5) as u16;
                    (covered, stroke_tile.original.as_ref().map_or([0; 4], |t| [t[i], t[i + 1], t[i + 2], t[i + 3]]))
                };
                let a = covered * opacity * (m as f32 / 255.0);
                let da = old[3] as f32 / 255.0;
                if brush.erase {
                    tile[i + 3] = (da * (1.0 - a) * 255.0 + 0.5) as u8;
                } else if a > 0.0 {
                    let oa = a + da * (1.0 - a);
                    for c in 0..3 {
                        let dc = old[c] as f32;
                        let sc = rgba[c] as f32;
                        tile[i + c] = if linear_light {
                            linear::over_straight(old[c], rgba[c], a, da, oa)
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

#[cfg(test)]
mod tests {
    use super::brush_profile;

    /// GIMP's generated brush: half coverage on the rim of a hard brush, `gauss((d / r) ^ 0.8)` at hardness 0.5.
    #[test]
    fn the_brush_profile_is_gimps() {
        let hard = brush_profile(10.0, 1.0);
        assert_eq!((hard[0], hard[36], hard[40], hard[44]), (1.0, 1.0, 0.5, 0.0));
        let soft = brush_profile(10.0, 0.5);
        assert!((soft[20] - 0.362).abs() < 0.01, "{}", soft[20]);
    }
}
