//! 用引擎命令組出來的影像 / 圖層腳本。
//!
//! 移植自 GIMP(GPL-3.0-or-later)`plug-ins/common/{crop-zealous,align-layers,guillotine,tile}.c` 與
//! `plug-ins/script-fu/scripts/{addborder,add-bevel,round-corners,selection-round,guides-from-rule,
//! reverse-layers,fuzzyborder,drop-shadow,perspective-shadow,paste-as-brush,paste-as-pattern}.scm`。
//! 與 GIMP 的差異:陰影與羽化後的模糊用本引擎的高斯模糊;一個腳本是一個 Undo 步驟。

use gimp_engine::command::{LayerPatch, LayerPosition, SelectionOp, SelectionShape, StrokeSample};
use gimp_engine::{BlendMode, ChannelId, Command, Engine, EngineError, Interpolation, LayerId, LayerInfo, LayerKind, Orientation, PathInfo, PathNode, PathStroke, Point, ProcedureCall, Rect, Rgba, Size, Transaction, Value};

use super::Session;

/// `align-layers.c` 的排列方式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlignStyle {
    #[default]
    None,
    Collect,
    /// Left to right / top to bottom.
    Forward,
    /// Right to left / bottom to top.
    Backward,
    Grid,
}

/// 圖層上用來對齊的點。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlignBase {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlignOptions {
    pub horizontal: AlignStyle,
    pub horizontal_base: AlignBase,
    pub vertical: AlignStyle,
    pub vertical_base: AlignBase,
    pub grid: i32,
    pub ignore_bottom: bool,
    pub use_bottom: bool,
}

impl Default for AlignOptions {
    fn default() -> Self {
        Self { horizontal: AlignStyle::None, horizontal_base: AlignBase::Start, vertical: AlignStyle::None, vertical_base: AlignBase::Start, grid: 10, ignore_bottom: true, use_bottom: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Script {
    ZealousCrop,
    AlignVisibleLayers(AlignOptions),
    ReverseLayerOrder,
    AddBorder { x: u32, y: u32, color: Rgba, delta: i32, allow_resize: bool },
    AddBevel { thickness: u32, copy: bool, keep_bump: bool },
    RoundCorners { radius: u32, shadow: bool, shadow_x: i32, shadow_y: i32, blur: u32, background: bool, copy: bool },
    /// Select > Rounded Rectangle; the radius is a percentage of half the shorter side.
    RoundedSelection { radius: f32, concave: bool },
    /// Image > Guides > New Guides from Rule: 0 centre lines, 1 thirds, 2 fifths, 3 golden sections.
    GuidesFromRule(u32),
    SliceUsingGuides,
    FuzzyBorder { color: Rgba, size: u32, blur: bool, granularity: f64, shadow: bool, weight: f64, copy: bool, flatten: bool },
    /// Filters > Light and Shadow > Perspective (`script-fu-perspective-shadow`). `angle` 以度計;`distance` 與
    /// `length` 是選取高度的倍數。
    PerspectiveShadow { angle: f64, distance: f64, length: f64, blur: u32, color: Rgba, opacity: f32, interpolation: Interpolation, allow_resize: bool },
    /// Filters > Decor > Old Photo (`script-fu-old-photo`)。
    OldPhoto { defocus: bool, border: u32, sepia: bool, mottle: bool, copy: bool },
    /// Filters > Map > Tile.
    Tile { width: u32, height: u32, new_image: bool },
    /// `script-fu-gradient-example`(Custom Gradient):新影像,棋盤底上鋪目前的漸層。
    GradientExample { width: u32, height: u32, reverse: bool },
    /// `pagecurl.c`。`edge`:0 右下、1 左下、2 左上、3 右上;`colors`:0 前景 / 背景、1 目前漸層、2 反向漸層。
    PageCurl { edge: u32, horizontal: bool, shade: bool, opacity: f64, colors: u32 },
    /// `curve-bend.c`。`upper` / `lower`:外形線左、中、右的高度(0–1,0.5 = 不彎);`rotation` 以度計。
    CurveBend { upper: [f64; 3], lower: [f64; 3], rotation: f64, smoothing: bool, antialias: bool, copy: bool },
    /// `spyro-plus.py`(齒輪記法)。
    Spyrograph(Spyro),
    /// Gfig 的精簡版(`plug-ins/gfig`):在選取範圍(沒有時為整張影像)內產生一個形狀路徑;`paint` 時同時用前景色描到新圖層。
    /// 未對齊:沒有互動繪圖編輯器、形狀樣式與 .fig 檔;要修改形狀用路徑工具,填色用「路徑轉選取」。
    Shape { shape: Shape, sides: u32, turns: f32, paint: bool, width: f32 },
    /// `script-fu-font-map`(Render Font Map)。未對齊:`filter` 是不分大小寫的子字串(GIMP 是 regexp);每個標籤是一個文字圖層
    /// (GIMP 併成一個 Labels 圖層)。
    FontMap { text: String, use_name: bool, labels: bool, filter: String, size: u32, border: u32, active_colors: bool },
}

type Tx = Box<dyn Transaction>;
type Result<T> = std::result::Result<T, EngineError>;

const CLEAR: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

fn opaque(r: f32, g: f32, b: f32) -> Rgba {
    Rgba { r, g, b, a: 1.0 }
}

fn find(layers: &[LayerInfo], active: LayerId) -> Option<&LayerInfo> {
    layers.iter().find_map(|l| if l.id == active { Some(l) } else { find(&l.children, active) })
}

/// Visible raster layers, top first (`align_layers_spread_visibles_layers` walks into groups).
fn visible<'a>(layers: &'a [LayerInfo], out: &mut Vec<&'a LayerInfo>) {
    for l in layers.iter().filter(|l| l.visible) {
        if l.kind == LayerKind::Group { visible(&l.children, out) } else { out.push(l) }
    }
}

impl Session {
    /// Runs a script; returns the new documents it made (each wants its own tab).
    pub fn run_script(&self, script: Script) -> Vec<Session> {
        match self.try_script(script) {
            Ok(created) => {
                self.sync_done("script", std::time::Instant::now());
                created
            }
            Err(e) => {
                self.fail(e);
                Vec::new()
            }
        }
    }

    /// One transaction around `body`: one undo step, nothing left behind on failure.
    fn atomically(&self, label: &str, body: impl FnOnce(&mut Tx) -> Result<()>) -> Result<()> {
        let mut tx = self.0.engine.transaction(self.0.doc, label)?;
        body(&mut tx)?;
        tx.commit()?;
        Ok(())
    }

    fn active_info(&self) -> Result<(gimp_engine::DocumentInfo, LayerInfo)> {
        let info = (*self.0.engine.document(self.0.doc)?).clone();
        let id = self.model().layers.iter().find(|l| l.active).map(|l| l.id);
        let layer = id.and_then(|id| find(&info.layers, id)).cloned().ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
        Ok((info, layer))
    }

    fn try_script(&self, script: Script) -> Result<Vec<Session>> {
        let doc = self.0.doc;
        match script {
            Script::ZealousCrop => self.zealous_crop()?,
            Script::PerspectiveShadow { angle, distance, length, blur, color, opacity, interpolation, allow_resize } => self.perspective_shadow(angle, distance, length, blur, color, opacity, interpolation, allow_resize)?,
            Script::AlignVisibleLayers(options) => self.align_visible(options)?,
            Script::ReverseLayerOrder => {
                let info = self.0.engine.document(doc)?;
                let layers: Vec<LayerId> = info.layers.iter().filter(|l| !l.floating).map(|l| l.id).collect();
                // Bottom up, each layer goes to the bottom.
                self.atomically("Reverse Layer Order", |tx| {
                    let mut bottom = *layers.last().ok_or_else(|| EngineError::NotAllowed("no layers".into()))?;
                    for &layer in layers.iter().rev().skip(1) {
                        tx.execute(Command::MoveLayer { doc, layer, to: LayerPosition::Below(bottom) })?;
                        bottom = layer;
                    }
                    Ok(())
                })?;
            }
            Script::AddBorder { x, y, color, delta, allow_resize } => self.add_border(x, y, color, delta, allow_resize)?,
            Script::AddBevel { thickness, copy, keep_bump } => {
                return self.maybe_on_copy(copy, |s| s.add_bevel(thickness, keep_bump));
            }
            Script::RoundCorners { radius, shadow, shadow_x, shadow_y, blur, background, copy } => {
                let fill = self.host().background();
                return self.maybe_on_copy(copy, |s| s.round_corners(radius, shadow.then_some((shadow_x, shadow_y, blur)), background.then_some(fill)));
            }
            Script::RoundedSelection { radius, concave } => self.rounded_selection(radius, concave)?,
            Script::GuidesFromRule(rule) => {
                let size = self.0.engine.document(doc)?.size;
                let (w, h) = (size.w as f64, size.h as f64);
                let fractions: Vec<f64> = match rule {
                    0 => vec![0.5],
                    1 => vec![1.0 / 3.0, 2.0 / 3.0],
                    2 => vec![0.2, 0.4, 0.6, 0.8],
                    _ => {
                        let s = 5f64.sqrt();
                        vec![(1.0 + s) / (3.0 + s), 2.0 / (3.0 + s)]
                    }
                };
                self.atomically("New Guides from Rule", |tx| {
                    for f in fractions {
                        tx.execute(Command::AddGuide { doc, orientation: Orientation::Horizontal, position: (h * f + 1e-9) as i32 })?;
                        tx.execute(Command::AddGuide { doc, orientation: Orientation::Vertical, position: (w * f + 1e-9) as i32 })?;
                    }
                    Ok(())
                })?;
            }
            Script::SliceUsingGuides => return self.slice_using_guides(),
            Script::FuzzyBorder { color, size, blur, granularity, shadow, weight, copy, flatten } => {
                return self.maybe_on_copy(copy, |s| s.fuzzy_border(color, size, blur, granularity, shadow.then_some(weight), flatten));
            }
            Script::OldPhoto { defocus, border, sepia, mottle, copy } => {
                return self.maybe_on_copy(copy, |s| s.old_photo(defocus, border, sepia, mottle));
            }
            Script::Tile { width, height, new_image } => return self.tile(width, height, new_image),
            Script::PageCurl { edge, horizontal, shade, opacity, colors } => self.page_curl(edge, horizontal, shade, opacity, colors)?,
            Script::CurveBend { upper, lower, rotation, smoothing, antialias, copy } => {
                return self.maybe_on_copy(copy, |s| s.curve_bend(upper, lower, rotation, smoothing, antialias));
            }
            Script::Spyrograph(spyro) => self.spyrograph(spyro)?,
            Script::Shape { shape, sides, turns, paint, width } => self.shape(shape, sides, turns, paint, width)?,
            Script::GradientExample { width, height, reverse } => return self.gradient_example(width, height, reverse),
            Script::FontMap { text, use_name, labels, filter, size, border, active_colors } => return self.font_map(&text, use_name, labels, &filter, size, border, active_colors),
        }
        Ok(Vec::new())
    }

    /// GIMP's "Work on copy": the script runs on a duplicate, which is returned for a new tab.
    fn maybe_on_copy(&self, copy: bool, run: impl FnOnce(&Session) -> Result<()>) -> Result<Vec<Session>> {
        if !copy {
            run(self)?;
            return Ok(Vec::new());
        }
        let target = self.duplicate()?;
        // The copy keeps which layer was active.
        run(&target)?;
        target.sync_done("script", std::time::Instant::now());
        Ok(vec![target])
    }

    /// `crop-zealous.c`: removes the rows and columns of the active layer that are one colour, then crops the image to
    /// what is left.
    fn zealous_crop(&self) -> Result<()> {
        let (_, layer) = self.active_info()?;
        let (w, h) = (layer.size.w as usize, layer.size.h as usize);
        let pixels = self.0.engine.read_layer(self.0.doc, layer.id, Rect::new(layer.offset.x, layer.offset.y, layer.size.w, layer.size.h))?.0;
        let at = |x: usize, y: usize| &pixels.data[(y * w + x) * 4..][..4];
        // Two fully transparent pixels are equal whatever their colour.
        let same = |a: &[u8], b: &[u8]| (layer.has_alpha && a[3] == 0 && b[3] == 0) || a == b;
        let rows: Vec<usize> = (0..h).filter(|&y| (1..w).any(|x| !same(at(0, y), at(x, y)))).collect();
        let cols: Vec<usize> = (0..w).filter(|&x| (1..h).any(|y| !same(at(x, 0), at(x, y)))).collect();
        if rows.is_empty() || cols.is_empty() || (rows.len() == h && cols.len() == w) {
            return Err(EngineError::NotAllowed("Nothing to crop.".into()));
        }
        let list = |v: &[usize]| Value::List(v.iter().map(|&i| Value::Int(i as i64)).collect());
        let filter = ProcedureCall::new("gimp:compact").arg("rows", list(&rows)).arg("cols", list(&cols));
        let doc = self.0.doc;
        let selected = self.0.engine.document(doc)?.selection_bounds.is_some();
        self.atomically("Zealous Crop", |tx| {
            let saved = if selected { Some(save_selection(tx, doc)?) } else { None };
            tx.execute(Command::ApplyFilter { doc, layer: layer.id, filter, region: None })?;
            if let Some(channel) = saved {
                restore_selection(tx, doc, channel)?;
            }
            tx.execute(Command::Crop { doc, rect: Rect::new(0, 0, cols.len() as u32, rows.len() as u32), delete_pixels: true })?;
            Ok(())
        })
    }

    fn align_visible(&self, o: AlignOptions) -> Result<()> {
        let doc = self.0.doc;
        let info = self.0.engine.document(doc)?;
        let mut layers = Vec::new();
        visible(&info.layers, &mut layers);
        if layers.len() < 2 {
            return Err(EngineError::NotAllowed("Not enough layers to align.".into()));
        }
        // The bottom layer of the image (inside groups too).
        let mut background = info.layers.last().ok_or_else(|| EngineError::NotAllowed("no layers".into()))?;
        while let Some(child) = background.children.last() {
            background = child;
        }
        if o.ignore_bottom && layers.last().is_some_and(|l| l.id == background.id) {
            layers.pop();
        }
        let base = |base: AlignBase, size: u32| match base {
            AlignBase::Start => 0,
            AlignBase::Center => size as i32 / 2,
            AlignBase::End => size as i32,
        };
        let anchor = |l: &LayerInfo| (base(o.horizontal_base, l.size.w), base(o.vertical_base, l.size.h));
        let points: Vec<(i32, i32)> = layers.iter().map(|l| (l.offset.x + anchor(l).0, l.offset.y + anchor(l).1)).collect();
        let (mut min_x, mut min_y) = (points.iter().map(|p| p.0).min().unwrap_or(0), points.iter().map(|p| p.1).min().unwrap_or(0));
        let (max_x, max_y) = (points.iter().map(|p| p.0).max().unwrap_or(0), points.iter().map(|p| p.1).max().unwrap_or(0));
        let (mut base_x, mut base_y) = (0, 0);
        if o.use_bottom {
            let a = anchor(background);
            (min_x, min_y) = (background.offset.x + a.0, background.offset.y + a.1);
            (base_x, base_y) = (min_x, min_y);
        }
        let n = layers.len() as i32;
        let (step_x, step_y) = if n > 1 { ((max_x - min_x) / (n - 1), (max_y - min_y) / (n - 1)) } else { (0, 0) };
        if matches!(o.horizontal, AlignStyle::Forward | AlignStyle::Backward) {
            base_x = min_x;
        }
        if matches!(o.vertical, AlignStyle::Forward | AlignStyle::Backward) {
            base_y = min_y;
        }
        let grid = o.grid.max(1);
        let place = |style: AlignStyle, at: i32, anchor: i32, base: i32, step: i32, i: i32| match style {
            AlignStyle::None => at,
            AlignStyle::Collect => base - anchor,
            AlignStyle::Forward => base + i * step - anchor,
            AlignStyle::Backward => base + (n - i - 1) * step - anchor,
            AlignStyle::Grid => grid * ((at + anchor + grid / 2) / grid) - anchor,
        };
        self.atomically("Align Visible Layers", |tx| {
            for (i, l) in layers.iter().enumerate() {
                let a = anchor(l);
                let offset = Point { x: place(o.horizontal, l.offset.x, a.0, base_x, step_x, i as i32), y: place(o.vertical, l.offset.y, a.1, base_y, step_y, i as i32) };
                if offset != l.offset && !l.flags.lock_position {
                    tx.execute(Command::SetLayer { doc, layer: l.id, patch: LayerPatch { offset: Some(offset), ..Default::default() } })?;
                }
            }
            Ok(())
        })
    }

    fn add_border(&self, x: u32, y: u32, color: Rgba, delta: i32, allow_resize: bool) -> Result<()> {
        let doc = self.0.doc;
        let size = self.0.engine.document(doc)?.size;
        let (outer, inner) = if allow_resize {
            (Size { w: size.w + 2 * x, h: size.h + 2 * y }, size)
        } else {
            (size, Size { w: size.w.saturating_sub(2 * x), h: size.h.saturating_sub(2 * y) })
        };
        let shade = |d: f32| {
            let c = |v: f32| ((v * 255.0 + d).round().clamp(0.0, 255.0)) / 255.0;
            opaque(c(color.r), c(color.g), c(color.b))
        };
        let (fx, fy, ix, iy, ow, oh) = (x as f32, y as f32, inner.w as f32, inner.h as f32, outer.w as f32, outer.h as f32);
        let d = delta as f32;
        let sides = [
            (vec![(0.0, 0.0), (fx, fy), (fx + ix, fy), (ow, 0.0), (0.0, 0.0)], shade(d)),
            (vec![(0.0, 0.0), (fx, fy), (fx, fy + iy), (0.0, oh), (0.0, 0.0)], shade(d / 2.0)),
            (vec![(ow, 0.0), (fx + ix, fy), (fx + ix, fy + iy), (ow, oh), (ow, 0.0)], shade(-d / 2.0)),
            (vec![(0.0, oh), (fx, fy + iy), (fx + ix, fy + iy), (ow, oh), (0.0, oh)], shade(-d)),
        ];
        self.atomically("Add Border", |tx| {
            if allow_resize {
                tx.execute(Command::ResizeCanvas { doc, size: outer, offset: Point { x: x as i32, y: y as i32 } })?;
            }
            let layer = new_layer(tx, doc, "Border Layer", LayerPosition::Top, outer, Point { x: 0, y: 0 }, color.a, None)?;
            for (points, color) in sides {
                select(tx, doc, SelectionOp::Replace, SelectionShape::Polygon { points, antialias: false })?;
                tx.execute(Command::Fill { doc, layer, color })?;
            }
            select(tx, doc, SelectionOp::Replace, SelectionShape::None)
        })
    }

    fn add_bevel(&self, thickness: u32, keep_bump: bool) -> Result<()> {
        let doc = self.0.doc;
        let (info, layer) = self.active_info()?;
        // Past half the layer (plus the feathering) the selection is empty, where the script stops shrinking.
        let thickness = thickness.min((layer.size.w.min(layer.size.h) + 5) / 2);
        let had_selection = info.selection_bounds.is_some();
        self.atomically("Add Bevel", |tx| {
            let size = Size { w: layer.size.w + 2, h: layer.size.h + 2 };
            let offset = Point { x: layer.offset.x - 1, y: layer.offset.y - 1 };
            if !had_selection {
                select(tx, doc, SelectionOp::Replace, SelectionShape::FromLayerAlpha(layer.id))?;
            }
            let saved = save_selection(tx, doc)?;
            select(tx, doc, SelectionOp::Replace, SelectionShape::Feather { radius: 2.0 })?;
            let black = opaque(0.0, 0.0, 0.0);
            let bump = new_layer(tx, doc, "Bumpmap", LayerPosition::Above(layer.id), size, offset, 1.0, Some(black))?;
            for index in 1..thickness {
                let grey = (index * 255 / thickness) as f32 / 255.0;
                tx.execute(Command::Fill { doc, layer: bump, color: opaque(grey, grey, grey) })?;
                select(tx, doc, SelectionOp::Replace, SelectionShape::Shrink { radius: 1 })?;
            }
            tx.execute(Command::Fill { doc, layer: bump, color: opaque(1.0, 1.0, 1.0) })?;
            select(tx, doc, SelectionOp::Replace, SelectionShape::None)?;
            let filter = [("azimuth", 125.0), ("elevation", 45.0), ("depth", 3.0), ("type", 1.0), ("compensate", 1.0), ("ambient", 0.0)]
                .into_iter()
                .fold(ProcedureCall::new("gimp:bump-map").arg("aux", Value::Layer(bump)), |f, (k, v)| f.arg(k, Value::Float(v)));
            tx.execute(Command::ApplyFilter { doc, layer: layer.id, filter, region: None })?;
            if had_selection {
                select(tx, doc, SelectionOp::Replace, SelectionShape::FromChannel(saved))?;
            }
            tx.execute(Command::DeleteChannel { doc, channel: saved })?;
            if keep_bump {
                tx.execute(Command::SetLayer { doc, layer: bump, patch: LayerPatch { visible: Some(false), ..Default::default() } })?;
            } else {
                tx.execute(Command::RemoveLayer { doc, layer: bump })?;
            }
            tx.execute(Command::SetActiveLayer { doc, layer: layer.id })?;
            Ok(())
        })
    }

    fn round_corners(&self, radius: u32, shadow: Option<(i32, i32, u32)>, background: Option<Rgba>) -> Result<()> {
        let doc = self.0.doc;
        let (info, layer) = self.active_info()?;
        let (w, h, r) = (info.size.w as i32, info.size.h as i32, radius as i32);
        self.atomically("Round Corners", |tx| {
            if !layer.has_alpha {
                tx.execute(Command::AddAlphaChannel { doc, layer: layer.id })?;
            }
            select(tx, doc, SelectionOp::Replace, SelectionShape::None)?;
            if radius > 0 {
                let corners = [(0, 0, 0, 0), (w - r, 0, w - 2 * r, 0), (0, h - r, 0, h - 2 * r), (w - r, h - r, w - 2 * r, h - 2 * r)];
                for (i, (x, y, ex, ey)) in corners.into_iter().enumerate() {
                    let op = if i == 0 { SelectionOp::Replace } else { SelectionOp::Add };
                    select(tx, doc, op, SelectionShape::Rect(Rect::new(x, y, radius, radius)))?;
                    select(tx, doc, SelectionOp::Subtract, SelectionShape::Ellipse { rect: Rect::new(ex, ey, 2 * radius, 2 * radius), antialias: true })?;
                }
                tx.execute(Command::Fill { doc, layer: layer.id, color: CLEAR })?;
                select(tx, doc, SelectionOp::Replace, SelectionShape::None)?;
            }
            let (mut size, mut shift) = (info.size, Point { x: 0, y: 0 });
            let mut shadow_layer = None;
            if let Some((tx_, ty, blur)) = shadow {
                // `script-fu-drop-shadow` on the layer's alpha: the image grows to hold the shadow.
                let b = blur as i32;
                select(tx, doc, SelectionOp::Replace, SelectionShape::FromLayerAlpha(layer.id))?;
                let bounds = layer.offset;
                let (sw, sh) = (layer.size.w as i32 + 2 * b, layer.size.h as i32 + 2 * b);
                let (mut ox, mut oy) = (bounds.x - b, bounds.y - b);
                let (mut nw, mut nh) = (w, h);
                if ox + tx_ < 0 {
                    shift.x = -(ox + tx_);
                    ox = -tx_;
                    nw += shift.x;
                }
                if oy + ty < 0 {
                    shift.y = -(oy + ty);
                    oy = -ty;
                    nh += shift.y;
                }
                nw = nw.max(sw + ox + tx_);
                nh = nh.max(sh + oy + ty);
                size = Size { w: nw as u32, h: nh as u32 };
                tx.execute(Command::ResizeCanvas { doc, size, offset: shift })?;
                let s = new_layer(tx, doc, "Drop Shadow", LayerPosition::Below(layer.id), Size { w: sw as u32, h: sh as u32 }, Point { x: ox, y: oy }, 0.8, None)?;
                tx.execute(Command::Fill { doc, layer: s, color: opaque(0.0, 0.0, 0.0) })?;
                select(tx, doc, SelectionOp::Replace, SelectionShape::None)?;
                if blur >= 1 {
                    let std_dev = Value::Float(0.32 * blur as f64);
                    let filter = ProcedureCall::new("gimp:gaussian-blur").arg("std-dev-x", std_dev.clone()).arg("std-dev-y", std_dev);
                    tx.execute(Command::ApplyFilter { doc, layer: s, filter, region: None })?;
                }
                tx.execute(Command::SetLayer { doc, layer: s, patch: LayerPatch { offset: Some(Point { x: ox + tx_, y: oy + ty }), ..Default::default() } })?;
                shadow_layer = Some(s);
            }
            if let Some(color) = background {
                let below = shadow_layer.unwrap_or(layer.id);
                new_layer(tx, doc, "Background", LayerPosition::Below(below), size, Point { x: 0, y: 0 }, 1.0, Some(color))?;
            }
            tx.execute(Command::SetActiveLayer { doc, layer: layer.id })?;
            Ok(())
        })
    }

    /// 圖層上 alpha 不為 0 的像素的外框(文件座標)。
    fn alpha_bounds(&self, layer: &LayerInfo) -> Result<Option<Rect>> {
        let (w, h) = (layer.size.w as usize, layer.size.h as usize);
        let pixels = self.0.engine.read_layer(self.0.doc, layer.id, Rect::new(layer.offset.x, layer.offset.y, layer.size.w, layer.size.h))?.0;
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for (i, p) in pixels.data.chunks_exact(4).enumerate() {
            if p[3] > 0 {
                (x0, y0, x1, y1) = (x0.min(i % w), y0.min(i / w), x1.max(i % w + 1), y1.max(i / w + 1));
            }
        }
        Ok((x1 > x0).then(|| Rect::new(layer.offset.x + x0 as i32, layer.offset.y + y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32)))
    }

    #[allow(clippy::too_many_arguments)]
    fn perspective_shadow(&self, angle: f64, distance: f64, length: f64, blur: u32, color: Rgba, opacity: f32, interpolation: Interpolation, allow_resize: bool) -> Result<()> {
        let doc = self.0.doc;
        let (info, layer) = self.active_info()?;
        let alpha = angle.to_radians();
        let length = length.abs();
        let mut distance = if distance > 24.0 { 999999.0 } else { distance };
        if distance == length {
            distance += 0.01;
        }
        let selected = info.selection_bounds.is_some();
        // 沒有選取時,圖層不透明部分的外框(腳本以 alpha 建選取後取它的範圍)。
        let b = match info.selection_bounds {
            Some(b) => b,
            None => self.alpha_bounds(&layer)?.ok_or_else(|| EngineError::NotAllowed("the layer is empty".into()))?,
        };
        self.atomically("Perspective Shadow", |tx| {
            if !layer.has_alpha {
                tx.execute(Command::AddAlphaChannel { doc, layer: layer.id })?;
            }
            let saved = if selected { Some(save_selection(tx, doc)?) } else { None };
            if !selected {
                select(tx, doc, SelectionOp::Replace, SelectionShape::FromLayerAlpha(layer.id))?;
            }
            let (sx, sy, sw, sh) = (b.x as f64, b.y as f64, b.w as f64, b.h as f64);
            let (abs_length, half_bottom) = (length * sh, sw / 2.0);
            let half_top = half_bottom * ((distance - length) / distance);
            let x0 = sx + (half_bottom - half_top) + alpha.cos() * abs_length;
            let y0 = sy + (sh - alpha.sin() * abs_length);
            // 左上、右上、左下、右下。
            let mut to = [(x0, y0), (x0 + 2.0 * half_top, y0), (sx, sy + sh), (sx + sw, sy + sh)];
            let (min_x, max_x) = (to[0].0.min(to[2].0), to[1].0.max(to[3].0));
            let (min_y, max_y) = (to[0].1.min(to[2].1), to[1].1.max(to[3].1));
            let r = blur as f64;
            let (width, height) = (max_x - min_x + 2.0 * r, max_y - min_y + 2.0 * r);
            let (off_x, off_y) = (min_x - r, min_y - r);

            let shadow = new_layer(tx, doc, "Perspective Shadow", LayerPosition::Below(layer.id), Size { w: b.w, h: b.h }, Point { x: b.x, y: b.y }, opacity.clamp(0.0, 1.0), None)?;
            tx.execute(Command::Fill { doc, layer: shadow, color })?;
            select(tx, doc, SelectionOp::Replace, SelectionShape::None)?;

            let mut shift = (0.0, 0.0);
            if allow_resize {
                shift = ((-off_x).max(0.0).ceil(), (-off_y).max(0.0).ceil());
                let mut size = (info.size.w as f64 + shift.0, info.size.h as f64 + shift.1);
                for p in &mut to {
                    *p = (p.0 + shift.0, p.1 + shift.1);
                }
                // `gimp-image-resize` 拿到的 `shadow-offset` 是平移前的值,照腳本原樣。
                size.0 = size.0.max(width + off_x);
                size.1 = size.1.max(height + off_y);
                let offset = Point { x: shift.0 as i32, y: shift.1 as i32 };
                tx.execute(Command::ResizeCanvas { doc, size: Size { w: size.0.round() as u32, h: size.1.round() as u32 }, offset })?;
            }
            let (ox, oy) = (sx + shift.0, sy + shift.1);
            let p = |x: f64, y: f64| (x as f32, y as f32);
            let from = [p(ox, oy), p(ox + sw, oy), p(ox, oy + sh), p(ox + sw, oy + sh)];
            let matrix = crate::tool::builtin::quad_tool::homography(from, to.map(|(x, y)| p(x, y))).ok_or_else(|| EngineError::NotAllowed("the shadow cannot be projected".into()))?;
            tx.execute(Command::Transform { doc, layer: shadow, matrix, interpolation, resize: Default::default() })?;

            if blur >= 1 {
                let grown = Size { w: width.round() as u32, h: height.round() as u32 };
                let offset = Point { x: (off_x + shift.0).round() as i32, y: (off_y + shift.1).round() as i32 };
                tx.execute(Command::ResizeLayer { doc, layer: shadow, size: grown, offset, fill: None })?;
                let filter = ProcedureCall::new("gimp:gaussian-blur").arg("std-dev-x", Value::Float(0.32 * r)).arg("std-dev-y", Value::Float(0.32 * r));
                tx.execute(Command::ApplyFilter { doc, layer: shadow, filter, region: None })?;
            }
            match saved {
                Some(channel) => {
                    restore_selection(tx, doc, channel)?;
                    tx.execute(Command::Fill { doc, layer: shadow, color: CLEAR })?;
                }
                None => {
                    tx.execute(Command::MoveLayer { doc, layer: layer.id, to: LayerPosition::Top })?;
                }
            }
            tx.execute(Command::SetActiveLayer { doc, layer: layer.id })?;
            Ok(())
        })
    }

    fn rounded_selection(&self, radius: f32, concave: bool) -> Result<()> {
        let doc = self.0.doc;
        let info = self.0.engine.document(doc)?;
        let b = info.selection_bounds.unwrap_or(Rect::new(0, 0, info.size.w, info.size.h));
        let radius = (radius / 100.0).clamp(0.0, 1.0);
        let cut = (1.0 + radius * (b.w.min(b.h) as f32 / 2.0)) as u32;
        let c = cut as i32;
        let (x1, y1, x2, y2) = (b.x, b.y, b.x + b.w as i32, b.y + b.h as i32);
        let ellipse = |x, y| SelectionShape::Ellipse { rect: Rect::new(x, y, 2 * cut, 2 * cut), antialias: true };
        self.atomically("Rounded Rectangle", |tx| {
            select(tx, doc, if info.selection_bounds.is_some() { SelectionOp::Add } else { SelectionOp::Replace }, SelectionShape::Rect(b))?;
            for (x, y) in [(x1 - c, y1 - c), (x1 - c, y2 - c), (x2 - c, y1 - c), (x2 - c, y2 - c)] {
                select(tx, doc, SelectionOp::Subtract, ellipse(x, y))?;
            }
            if !concave {
                for (x, y) in [(x1, y1), (x1, y2 - 2 * c), (x2 - 2 * c, y1), (x2 - 2 * c, y2 - 2 * c)] {
                    select(tx, doc, SelectionOp::Add, ellipse(x, y))?;
                }
            }
            Ok(())
        })
    }

    /// `guillotine.c`: one new image per cell of the guides, without the guides.
    fn slice_using_guides(&self) -> Result<Vec<Session>> {
        let info = self.0.engine.document(self.0.doc)?;
        let cuts = |orientation, end: u32| {
            let mut v: Vec<i32> = info.guides.iter().filter(|g| g.orientation == orientation).map(|g| g.position).chain([0, end as i32]).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        if info.guides.is_empty() {
            return Err(EngineError::NotAllowed("there are no guides".into()));
        }
        let (xs, ys) = (cuts(Orientation::Vertical, info.size.w), cuts(Orientation::Horizontal, info.size.h));
        let mut out = Vec::new();
        for y in ys.windows(2) {
            for x in xs.windows(2) {
                let slice = self.duplicate()?;
                let doc = slice.0.doc;
                let guides: Vec<_> = slice.0.engine.document(doc)?.guides.iter().map(|g| g.id).collect();
                slice.atomically("Slice Using Guides", |tx| {
                    tx.execute(Command::Crop { doc, rect: Rect::new(x[0], y[0], (x[1] - x[0]) as u32, (y[1] - y[0]) as u32), delete_pixels: true })?;
                    // The crop drops the guides that fall outside.
                    for guide in guides {
                        let _ = tx.execute(Command::RemoveGuide { doc, guide });
                    }
                    Ok(())
                })?;
                slice.sync_done("script", std::time::Instant::now());
                out.push(slice);
            }
        }
        Ok(out)
    }

    fn fuzzy_border(&self, color: Rgba, size: u32, blur: bool, granularity: f64, shadow: Option<f64>, flatten: bool) -> Result<()> {
        self.atomically("Fuzzy Border", |tx| self.fuzzy_border_in(tx, color, size, blur, granularity, shadow, flatten))
    }

    /// `old-photo.scm`:整平、柔焦、白色模糊邊框、泛黃、斑駁,一個復原步驟。
    fn old_photo(&self, defocus: bool, border: u32, sepia: bool, mottle: bool) -> Result<()> {
        let doc = self.0.doc;
        let size = self.0.engine.document(doc)?.size;
        let background = self.host().background();
        self.atomically("Old Photo", |tx| {
            let flatten = |tx: &mut Tx| -> Result<LayerId> {
                tx.execute(Command::FlattenImage { doc, background })?.created_layers.first().copied().ok_or_else(|| EngineError::NotAllowed("the image was not flattened".into()))
            };
            let filter = |tx: &mut Tx, layer: LayerId, call: ProcedureCall| tx.execute(Command::ApplyFilter { doc, layer, filter: call, region: None });
            let blur = |std: f64| ProcedureCall::new("gimp:gaussian-blur-fir").arg("std-dev-x", Value::Float(std)).arg("std-dev-y", Value::Float(std));
            select(tx, doc, SelectionOp::Replace, SelectionShape::None)?;
            let layer = flatten(tx)?;
            if defocus {
                filter(tx, layer, blur(0.48))?;
            }
            if border > 0 {
                tx.execute(Command::SetActiveLayer { doc, layer })?;
                self.fuzzy_border_in(tx, opaque(1.0, 1.0, 1.0), border, true, 8.0, None, true)?;
            }
            let layer = flatten(tx)?;
            if sepia {
                filter(tx, layer, ProcedureCall::new("gimp:desaturate").arg("mode", Value::Int(0)))?;
                // 腳本的 -0.078125 / -0.15625,換成這裡的 ±127 範圍。
                filter(tx, layer, ProcedureCall::new("gimp:brightness-contrast").arg("brightness", Value::Float(-0.078125 * 127.0)).arg("contrast", Value::Float(-0.15625 * 127.0)))?;
                filter(tx, layer, ProcedureCall::new("gimp:color-balance").arg("cyan-red-shadows", Value::Float(30.0)).arg("yellow-blue-shadows", Value::Float(-30.0)).arg("preserve-luminosity", Value::Bool(true)))?;
            }
            if mottle {
                let spot = new_layer(tx, doc, "Mottle", LayerPosition::Top, size, Point { x: 0, y: 0 }, 1.0, None)?;
                tx.execute(Command::SetLayer { doc, layer: spot, patch: LayerPatch { blend: Some(BlendMode::Darken), ..Default::default() } })?;
                let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as i64);
                let noise = [("red", 0.0), ("green", 0.0), ("blue", 0.0), ("alpha", 0.5)].into_iter().fold(ProcedureCall::new("gimp:noise-rgb"), |c, (k, v)| c.arg(k, Value::Float(v)));
                filter(tx, spot, noise.arg("independent", Value::Bool(true)).arg("correlated", Value::Bool(false)).arg("linear", Value::Bool(true)).arg("seed", Value::Int(seed)))?;
                filter(tx, spot, blur(1.6))?;
                flatten(tx)?;
            }
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn fuzzy_border_in(&self, tx: &mut Tx, color: Rgba, size: u32, blur: bool, granularity: f64, shadow: Option<f64>, flatten: bool) -> Result<()> {
        let doc = self.0.doc;
        let (info, _) = self.active_info()?;
        let (w, h) = (info.size.w, info.size.h);
        let granularity = granularity.max(1.0);
        let small = Size { w: ((w as f64 / granularity) as u32).max(1), h: ((h as f64 / granularity) as u32).max(1) };
        let background = self.host().background();
        select(tx, doc, SelectionOp::Replace, SelectionShape::None)?;
        let layer = new_layer(tx, doc, "layer 1", LayerPosition::Top, info.size, Point { x: 0, y: 0 }, 1.0, None)?;
        // `chris-color-edge`: paints a frame `width` pixels wide.
        let edge = |tx: &mut Tx, width: u32| -> Result<()> {
            select(tx, doc, SelectionOp::Replace, SelectionShape::All)?;
            select(tx, doc, SelectionOp::Replace, SelectionShape::Shrink { radius: width })?;
            select(tx, doc, SelectionOp::Replace, SelectionShape::Invert)?;
            tx.execute(Command::Fill { doc, layer, color })?;
            select(tx, doc, SelectionOp::Replace, SelectionShape::None)
        };
        let filter = |tx: &mut Tx, layer: LayerId, call: ProcedureCall| tx.execute(Command::ApplyFilter { doc, layer, filter: call, region: None });
        let scale = |tx: &mut Tx, layer: LayerId, size: Size| tx.execute(Command::ScaleLayer { doc, layer, size, interpolation: Interpolation::Cubic });
        edge(tx, size)?;
        scale(tx, layer, small)?;
        tx.execute(Command::SetLayer { doc, layer, patch: LayerPatch { offset: Some(Point { x: 0, y: 0 }), ..Default::default() } })?;
        let amount = (size as f64 / granularity).round();
        filter(tx, layer, ProcedureCall::new("gimp:noise-spread").arg("amount-x", Value::Float(amount)).arg("amount-y", Value::Float(amount)).arg("seed", Value::Int(1)))?;
        edge(tx, 1)?;
        scale(tx, layer, info.size)?;
        tx.execute(Command::SetLayer { doc, layer, patch: LayerPatch { offset: Some(Point { x: 0, y: 0 }), ..Default::default() } })?;
        select(tx, doc, SelectionOp::Replace, SelectionShape::FromLayerAlpha(layer))?;
        select(tx, doc, SelectionOp::Replace, SelectionShape::Invert)?;
        tx.execute(Command::Fill { doc, layer, color: CLEAR })?;
        select(tx, doc, SelectionOp::Replace, SelectionShape::Invert)?;
        tx.execute(Command::Fill { doc, layer, color: CLEAR })?;
        tx.execute(Command::Fill { doc, layer, color })?;
        select(tx, doc, SelectionOp::Replace, SelectionShape::None)?;
        edge(tx, 1)?;
        if blur {
            filter(tx, layer, ProcedureCall::new("gimp:gaussian-blur").arg("radius", Value::Float(size as f64)))?;
        }
        if let Some(weight) = shadow {
            // The sharp copy stays on top; the layer under it becomes the shadow.
            tx.execute(Command::DuplicateLayer { doc, layer })?;
            scale(tx, layer, Size { w: w.saturating_sub(size).max(1), h: h.saturating_sub(size).max(1) })?;
            filter(tx, layer, ProcedureCall::new("gimp:desaturate").arg("mode", Value::Int(0)))?;
            filter(tx, layer, ProcedureCall::new("gimp:brightness-contrast").arg("brightness", Value::Float(63.5)).arg("contrast", Value::Float(63.5)))?;
            filter(tx, layer, ProcedureCall::new("gimp:invert"))?;
            let half = (size / 2) as i32;
            tx.execute(Command::ResizeLayer { doc, layer, size: info.size, offset: Point { x: half, y: half }, fill: None })?;
            tx.execute(Command::SetLayer { doc, layer, patch: LayerPatch { offset: Some(Point { x: 0, y: 0 }), ..Default::default() } })?;
            filter(tx, layer, ProcedureCall::new("gimp:gaussian-blur").arg("radius", Value::Float(size as f64 / 2.0)))?;
            tx.execute(Command::SetLayer { doc, layer, patch: LayerPatch { opacity: Some((weight / 100.0) as f32), ..Default::default() } })?;
        }
        if flatten {
            tx.execute(Command::FlattenImage { doc, background })?;
        }
        Ok(())
    }

    /// `tile.c`: the image (or a new one) grows to `width × height`, filled with copies of the active layer.
    fn page_curl(&self, edge: u32, horizontal: bool, shade: bool, opacity: f64, colors: u32) -> Result<()> {
        let doc = self.0.doc;
        let (info, layer) = self.active_info()?;
        let bounds = Rect { x: layer.offset.x, y: layer.offset.y, w: layer.size.w, h: layer.size.h };
        let s = info.selection_bounds.unwrap_or(bounds);
        let (x0, y0) = (s.x.max(bounds.x), s.y.max(bounds.y));
        let (x1, y1) = ((s.x + s.w as i32).min(bounds.x + bounds.w as i32), (s.y + s.h as i32).min(bounds.y + bounds.h as i32));
        if x1 <= x0 || y1 <= y0 {
            return Err(EngineError::NotAllowed("the selection does not overlap the layer".into()));
        }
        let fg = self.host().foreground();
        let bg = self.host().background();
        let gradient = self.host().gradient().unwrap_or_else(|| std::sync::Arc::new(gimp_engine::Gradient::fg_to_bg()));
        let shape = |name: &str| ProcedureCall::new(name).arg("edge", Value::Int(i64::from(edge))).arg("orientation", Value::Int(i64::from(horizontal)));
        let mut curl = shape("gimp:page-curl-layer").arg("shade", Value::Bool(shade)).arg("opacity", Value::Float(opacity)).arg("fg-color", Value::Color(fg)).arg("bg-color", Value::Color(bg));
        if colors > 0 {
            // `gimp_gradient_get_uniform_samples`:256 個等距取樣。
            let samples = (0..256)
                .flat_map(|i| {
                    let t = f64::from(i) / 255.0;
                    let c = gradient.color_at(t, colors == 2, fg, bg);
                    [c.r, c.g, c.b, c.a].map(|v| Value::Float(f64::from(v)))
                })
                .collect();
            curl = curl.arg("samples", Value::List(samples));
        }
        let clear = shape("gimp:page-curl-clear");
        self.atomically("Page Curl", |tx| {
            if !layer.has_alpha {
                tx.execute(Command::AddAlphaChannel { doc, layer: layer.id })?;
            }
            let size = Size { w: (x1 - x0) as u32, h: (y1 - y0) as u32 };
            let new = new_layer(tx, doc, "Curl Layer", LayerPosition::Above(layer.id), size, Point { x: x0, y: y0 }, 1.0, None)?;
            tx.execute(Command::ApplyFilter { doc, layer: new, filter: curl, region: None })?;
            tx.execute(Command::ApplyFilter { doc, layer: layer.id, filter: clear, region: None })?;
            Ok(())
        })
    }

    fn curve_bend(&self, upper: [f64; 3], lower: [f64; 3], rotation: f64, smoothing: bool, antialias: bool) -> Result<()> {
        let doc = self.0.doc;
        let (_, layer) = self.active_info()?;
        let mut filter = ProcedureCall::new("gimp:curve-bend").arg("smoothing", Value::Bool(smoothing)).arg("antialias", Value::Bool(antialias));
        for (side, ys) in [("upper", upper), ("lower", lower)] {
            for (name, y) in ["left", "middle", "right"].into_iter().zip(ys) {
                filter = filter.arg(&format!("{side}-{name}"), Value::Float(y));
            }
        }
        let centre = |l: &LayerInfo| (l.offset.x + l.size.w as i32 / 2, l.offset.y + l.size.h as i32 / 2);
        let (cx, cy) = centre(&layer);
        let turn = |degrees: f64, (x, y): (i32, i32)| {
            let (sin, cos) = (degrees.to_radians().sin() as f32, degrees.to_radians().cos() as f32);
            let (x, y) = (x as f32, y as f32);
            gimp_engine::geometry::projective([cos, sin, -sin, cos, x - cos * x + sin * y, y - sin * x - cos * y])
        };
        self.atomically("Curve Bend", |tx| {
            if !layer.has_alpha {
                tx.execute(Command::AddAlphaChannel { doc, layer: layer.id })?;
            }
            let rotate = |tx: &mut Tx, matrix| tx.execute(Command::Transform { doc, layer: layer.id, matrix, interpolation: Interpolation::Linear, resize: Default::default() }).map(|_| ());
            if rotation != 0.0 {
                rotate(tx, turn(rotation, (cx, cy)))?;
            }
            // 交易中的圖層大小:旋轉後由結果重新量。
            let current = if rotation != 0.0 {
                let (w, h) = (layer.size.w as f64, layer.size.h as f64);
                let (s, c) = (rotation.to_radians().sin().abs(), rotation.to_radians().cos().abs());
                let size = Size { w: (w * c + h * s).ceil() as u32, h: (w * s + h * c).ceil() as u32 };
                let offset = Point { x: cx - size.w as i32 / 2, y: cy - size.h as i32 / 2 };
                tx.execute(Command::ResizeLayer { doc, layer: layer.id, size, offset: Point { x: 0, y: 0 }, fill: None })?;
                tx.execute(Command::SetLayer { doc, layer: layer.id, patch: LayerPatch { offset: Some(offset), ..Default::default() } })?;
                (size, offset)
            } else {
                (layer.size, layer.offset)
            };
            let (size, offset) = current;
            let (up, down) = gimp_engine_mem::curve_bend_extents(&filter.args.iter().cloned().collect(), size.w, size.h);
            let grown = Size { w: size.w, h: size.h + up + down };
            tx.execute(Command::ResizeLayer { doc, layer: layer.id, size: grown, offset: Point { x: 0, y: up as i32 }, fill: None })?;
            // 中心留在原處。
            tx.execute(Command::SetLayer { doc, layer: layer.id, patch: LayerPatch { offset: Some(Point { x: offset.x, y: offset.y + size.h as i32 / 2 - grown.h as i32 / 2 }), ..Default::default() } })?;
            tx.execute(Command::ApplyFilter { doc, layer: layer.id, filter: filter.clone().arg("source-height", Value::Int(i64::from(size.h))), region: None })?;
            if rotation != 0.0 {
                rotate(tx, turn(-rotation, (cx, cy)))?;
            }
            Ok(())
        })
    }

    fn spyrograph(&self, p: Spyro) -> Result<()> {
        let doc = self.0.doc;
        let (info, layer) = self.active_info()?;
        let area = info.selection_bounds.unwrap_or(Rect { x: 0, y: 0, w: info.size.w, h: info.size.h });
        let points = spyro_points(&p, area);
        let color = self.host().foreground();
        let mut brush = crate::brush(p.width, false);
        (brush.color, brush.hard, brush.hardness, brush.spacing) = (color, true, 1.0, 0.05);
        let samples = points.iter().enumerate().map(|(i, &pos)| StrokeSample { pos, pressure: 1.0, tilt: (0.0, 0.0), time_ms: i as u32 }).collect::<Vec<_>>();
        self.atomically("Spyrogimp", |tx| {
            let new = new_layer(tx, doc, "Spyro Layer", LayerPosition::Above(layer.id), info.size, Point { x: 0, y: 0 }, 1.0, None)?;
            tx.execute(Command::StrokeBegin { doc, layer: new, brush: brush.clone() })?;
            tx.execute(Command::StrokeSegment { doc, samples: samples.clone() })?;
            tx.execute(Command::StrokeEnd { doc })?;
            Ok(())
        })
    }

    fn shape(&self, shape: Shape, sides: u32, turns: f32, paint: bool, width: f32) -> Result<()> {
        let doc = self.0.doc;
        let (info, layer) = self.active_info()?;
        let area = info.selection_bounds.unwrap_or(Rect { x: 0, y: 0, w: info.size.w, h: info.size.h });
        let stroke = shape_stroke(shape, sides, turns, area);
        let points = stroke.flatten();
        let color = self.host().foreground();
        let mut brush = crate::brush(width.max(1.0), false);
        (brush.color, brush.hard, brush.hardness, brush.spacing) = (color, true, 1.0, 0.05);
        let samples = points.iter().enumerate().map(|(i, &pos)| StrokeSample { pos, pressure: 1.0, tilt: (0.0, 0.0), time_ms: i as u32 }).collect::<Vec<_>>();
        self.atomically("Gfig", |tx| {
            tx.execute(Command::AddPath { doc, name: shape.name().into(), strokes: vec![stroke.clone()] })?;
            if paint {
                let new = new_layer(tx, doc, "GFig", LayerPosition::Above(layer.id), info.size, Point { x: 0, y: 0 }, 1.0, None)?;
                tx.execute(Command::StrokeBegin { doc, layer: new, brush: brush.clone() })?;
                tx.execute(Command::StrokeSegment { doc, samples: samples.clone() })?;
                tx.execute(Command::StrokeEnd { doc })?;
            }
            Ok(())
        })
    }

    /// 影像地圖(`plug-ins/imagemap/imap_main.c` 的 `save_as_csim` / `save_as_cern` / `save_as_ncsa`):
    /// 每個路徑筆劃是一個區域,路徑名稱是網址。
    pub fn export_image_map(&self, format: MapFormat, image_name: &str) -> Result<String> {
        let info = self.0.engine.document(self.0.doc)?;
        Ok(image_map(&info.paths, format, image_name, info.size))
    }

    fn gradient_example(&self, width: u32, height: u32, reverse: bool) -> Result<Vec<Session>> {
        let gradient = self.host().gradient().unwrap_or_else(|| std::sync::Arc::new(gimp_engine::Gradient::fg_to_bg()));
        // 分兩行:兩個 `host()` 鎖在同一個陳述式裡會互鎖。
        let fg = self.host().foreground();
        let bg = self.host().background();
        let size = (width.clamp(1, 2000), height.clamp(1, 2000));
        let target = Session::new_blank(size, Default::default(), gimp_engine::Unit::Pixel, Some(opaque(1.0, 1.0, 1.0)), gimp_engine::PixelFormat::RGBA8, gimp_engine::ColorSpace::SRGB, None);
        let doc = target.0.doc;
        let layer = target.0.engine.document(doc)?.layers[0].id;
        let grey = |v: f32| Value::Color(opaque(v, v, v));
        let checks = ProcedureCall::new("gimp:checkerboard").arg("x", Value::Int(8)).arg("y", Value::Int(8)).arg("color1", grey(2.0 / 3.0)).arg("color2", grey(1.0 / 3.0));
        target.atomically("Gradient Example", |tx| {
            tx.execute(Command::SetLayer { doc, layer, patch: LayerPatch { name: Some("Gradient example".into()), ..Default::default() } })?;
            tx.execute(Command::ApplyFilter { doc, layer, filter: checks, region: None })?;
            let options = gimp_engine::command::GradientOptions { reverse, ..Default::default() };
            tx.execute(Command::Gradient { doc, layer, gradient, start: (0.0, 0.0), end: (f64::from(size.0 - 1), 0.0), options, fg, bg, opacity: 1.0, mode: Default::default() })?;
            Ok(())
        })?;
        target.0.engine.clear_history(doc)?;
        target.sync_done("script", std::time::Instant::now());
        Ok(vec![target])
    }

    #[allow(clippy::too_many_arguments)]
    fn font_map(&self, text: &str, use_name: bool, labels: bool, filter: &str, size: u32, border: u32, active_colors: bool) -> Result<Vec<Session>> {
        let filter = filter.to_lowercase();
        let fonts: Vec<String> = crate::resources::system_fonts().into_iter().filter(|f| f.to_lowercase().contains(&filter)).collect();
        if fonts.is_empty() {
            return Err(EngineError::NotAllowed("no font matches the filter".into()));
        }
        let size = size.clamp(2, 1000) as f32;
        let label_size = (size / 2.0).floor();
        let (mut ink, mut paper) = (opaque(0.0, 0.0, 0.0), opaque(1.0, 1.0, 1.0));
        if active_colors {
            ink = self.host().foreground();
            paper = self.host().background();
        }
        let format = if active_colors { gimp_engine::PixelFormat::RGBA8 } else { gimp_engine::PixelFormat::GRAY_A8 };
        let target = Session::new_blank((1, 1), Default::default(), gimp_engine::Unit::Pixel, Some(paper), format, gimp_engine::ColorSpace::SRGB, None);
        let doc = target.0.doc;
        let background = target.0.engine.document(doc)?.layers[0].id;
        let params = |text: &str, font: &str, size: f32| gimp_engine::TextParams { text: text.into(), font: font.into(), size, color: ink, ..Default::default() };
        // 先把每段文字放上去量大小(`gimp-text-get-extents-font`),再決定畫布與位置。
        target.atomically("Font Map", |tx| {
            for font in &fonts {
                tx.execute(Command::AddTextLayer { doc, text: params(if use_name { font } else { text }, font, size), at: Point { x: 0, y: 0 } })?;
                if labels {
                    tx.execute(Command::AddTextLayer { doc, text: params(font, font, label_size), at: Point { x: 0, y: 0 } })?;
                }
            }
            Ok(())
        })?;
        let info = target.0.engine.document(doc)?;
        // 圖層清單由上到下;依加入順序(由下往上)取。
        let added: Vec<LayerInfo> = info.layers.iter().rev().filter(|l| l.id != background).cloned().collect();
        let per_font = 1 + usize::from(labels);
        let width = added.iter().step_by(per_font).map(|l| l.size.w).max().unwrap_or(1);
        let line = added.iter().step_by(per_font).map(|l| l.size.h).max().unwrap_or(1) as i32;
        let border = border.min(200) as i32 + if labels { label_size as i32 / 2 } else { 0 };
        let step = line + if labels { label_size as i32 } else { 0 };
        let canvas = Size { w: width + 2 * border as u32, h: (step * fonts.len() as i32 + 2 * border) as u32 };
        target.atomically("Font Map", |tx| {
            tx.execute(Command::ResizeCanvas { doc, size: canvas, offset: Point { x: 0, y: 0 } })?;
            tx.execute(Command::ResizeLayer { doc, layer: background, size: canvas, offset: Point { x: 0, y: 0 }, fill: Some(paper) })?;
            for (i, pair) in added.chunks(per_font).enumerate() {
                let y = border + i as i32 * step;
                tx.execute(Command::SetLayer { doc, layer: pair[0].id, patch: LayerPatch { offset: Some(Point { x: border, y }), ..Default::default() } })?;
                if let Some(label) = pair.get(1) {
                    let at = Point { x: border - label_size as i32 / 2, y: y + line - label_size as i32 / 2 };
                    tx.execute(Command::SetLayer { doc, layer: label.id, patch: LayerPatch { offset: Some(at), ..Default::default() } })?;
                }
            }
            Ok(())
        })?;
        target.0.engine.clear_history(doc)?;
        target.sync_done("script", std::time::Instant::now());
        Ok(vec![target])
    }

    fn tile(&self, width: u32, height: u32, new_image: bool) -> Result<Vec<Session>> {
        let (_, layer) = self.active_info()?;
        let size = Size { w: width.max(1), h: height.max(1) };
        let (target, created) = if new_image {
            let copy = self.duplicate()?;
            (copy.clone(), vec![copy])
        } else {
            (self.clone(), Vec::new())
        };
        let doc = target.0.doc;
        let id = target.model().layers.iter().find(|l| l.active).map(|l| l.id).ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
        let others: Vec<LayerId> = if new_image { target.0.engine.document(doc)?.layers.iter().filter(|l| l.id != id).map(|l| l.id).collect() } else { Vec::new() };
        let filter = ProcedureCall::new("gimp:tile").arg("width", Value::Int(layer.size.w as i64)).arg("height", Value::Int(layer.size.h as i64));
        target.atomically("Tile", |tx| {
            for other in others {
                tx.execute(Command::RemoveLayer { doc, layer: other })?;
            }
            tx.execute(Command::ResizeCanvas { doc, size, offset: Point { x: 0, y: 0 } })?;
            if new_image {
                tx.execute(Command::SetLayer { doc, layer: id, patch: LayerPatch { name: Some("Background".into()), offset: Some(Point { x: 0, y: 0 }), opacity: Some(1.0), blend: Some(BlendMode::Normal), visible: Some(true), ..Default::default() } })?;
            }
            let offset = if new_image { Point { x: 0, y: 0 } } else { layer.offset };
            tx.execute(Command::ResizeLayer { doc, layer: id, size, offset: Point { x: 0, y: 0 }, fill: None })?;
            tx.execute(Command::SetLayer { doc, layer: id, patch: LayerPatch { offset: Some(offset), ..Default::default() } })?;
            tx.execute(Command::ApplyFilter { doc, layer: id, filter, region: None })?;
            Ok(())
        })?;
        target.sync_done("script", std::time::Instant::now());
        Ok(created)
    }

    /// Edit > Paste as > New Brush: the clipboard as a `.gbr`, added to the library and picked.
    pub fn paste_as_brush(&self, name: &str, spacing: u32) {
        self.paste_as_resource(name, true, spacing)
    }

    /// Edit > Paste as > New Pattern.
    pub fn paste_as_pattern(&self, name: &str) {
        self.paste_as_resource(name, false, 0)
    }

    fn paste_as_resource(&self, name: &str, brush: bool, spacing: u32) {
        let result = Session::from_clipboard().map_err(|e| e.to_string()).and_then(|clip| {
            let info = clip.0.engine.document(clip.0.doc).map_err(|e| e.to_string())?;
            let size = info.size;
            let pixels = clip.0.engine.read_layer(clip.0.doc, info.layers[0].id, Rect::new(0, 0, size.w, size.h)).map_err(|e| e.to_string())?.0;
            let file: String = name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).collect();
            let file = if file.trim().is_empty() { "resource".to_owned() } else { file.trim().to_owned() };
            let dir = std::env::temp_dir().join(format!("gimp-rust-paste-{}", std::process::id()));
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join(format!("{file}.{}", if brush { "gbr" } else { "pat" }));
            let gray = info.format.is_gray();
            std::fs::write(&path, resource_bytes(name, size, &pixels.data, brush, gray, spacing)).map_err(|e| e.to_string())?;
            Ok(path)
        });
        match result {
            Ok(path) => {
                self.dispatch(super::Intent::ImportResource(path.clone()));
                std::fs::remove_file(path).ok();
            }
            Err(e) => self.fail(format!("Paste failed: {e}")),
        }
    }
}

/// A `.gbr` (version 2) or `.pat` (version 1) file of RGBA pixels. A grey brush is stored as a mask with white as
/// empty (`file-gbr-export`), after flattening on white.
fn resource_bytes(name: &str, size: Size, rgba: &[u8], brush: bool, gray: bool, spacing: u32) -> Vec<u8> {
    let mask = brush && gray;
    let fields = if brush { 7 } else { 6 };
    let header = fields * 4 + name.len() as u32 + 1;
    let mut out = Vec::with_capacity(header as usize + rgba.len());
    for v in [header, if brush { 2 } else { 1 }, size.w, size.h, if mask { 1 } else { 4 }] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(if brush { b"GIMP" } else { b"GPAT" });
    if brush {
        out.extend_from_slice(&spacing.to_be_bytes());
    }
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    if mask {
        out.extend(rgba.chunks_exact(4).map(|p| {
            let grey = (p[0] as u32 * p[3] as u32 + 255 * (255 - p[3] as u32) + 127) / 255;
            (255 - grey) as u8
        }));
    } else {
        out.extend_from_slice(rgba);
    }
    out
}

fn select(tx: &mut Tx, doc: gimp_engine::DocId, op: SelectionOp, shape: SelectionShape) -> Result<()> {
    tx.execute(Command::Select { doc, op, shape }).map(|_| ())
}

fn save_selection(tx: &mut Tx, doc: gimp_engine::DocId) -> Result<ChannelId> {
    tx.execute(Command::SaveSelectionToChannel { doc })?.created_channels.first().copied().ok_or_else(|| EngineError::NotAllowed("the selection was not saved".into()))
}

fn restore_selection(tx: &mut Tx, doc: gimp_engine::DocId, channel: ChannelId) -> Result<()> {
    select(tx, doc, SelectionOp::Replace, SelectionShape::FromChannel(channel))?;
    tx.execute(Command::DeleteChannel { doc, channel }).map(|_| ())
}

#[allow(clippy::too_many_arguments)]
fn new_layer(tx: &mut Tx, doc: gimp_engine::DocId, name: &str, at: LayerPosition, size: Size, offset: Point, opacity: f32, fill: Option<Rgba>) -> Result<LayerId> {
    tx.execute(Command::NewLayer { doc, name: name.into(), at, size, offset, opacity, blend: BlendMode::Normal, fill })?
        .created_layers
        .first()
        .copied()
        .ok_or_else(|| EngineError::NotAllowed("the layer was not created".into()))
}

/// Spyrogimp 的參數,預設值同 `PatternParameters`。
/// 未對齊:只有齒輪記法(沒有玩具組與視覺記法)、固定齒輪只有圓 / 多邊星 / 正弦 / 凸塊(沒有齒條、外框與選取)、
/// 只用前景色的鉛筆描(沒有其他描邊工具、長漸層與路徑存檔)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spyro {
    /// 0 Spyrograph、1 Epitrochoid、2 Sine、3 Lissajous。
    pub curve: u32,
    /// 0 圓、1 多邊星、2 正弦、3 凸塊。
    pub shape: u32,
    pub outer_teeth: u32,
    pub inner_teeth: u32,
    /// 筆孔在內齒輪半徑上的位置(%)。
    pub hole_percent: f32,
    pub sides: u32,
    pub morph: f32,
    pub pattern_rotation: f32,
    pub shape_rotation: f32,
    pub equal_w_h: bool,
    pub margin: f32,
    pub width: f32,
}

impl Default for Spyro {
    fn default() -> Self {
        Self { curve: 0, shape: 0, outer_teeth: 96, inner_teeth: 36, hole_percent: 100.0, sides: 5, morph: 0.5, pattern_rotation: 0.0, shape_rotation: 0.0, equal_w_h: false, margin: 0.0, width: 1.0 }
    }
}

/// `ComputedParameters` 與各 `CurveType.get_strokes`:折線的點(影像座標)。
pub fn spyro_points(p: &Spyro, area: Rect) -> Vec<(f32, f32)> {
    use std::f64::consts::{PI, TAU};
    let (fixed, moving) = (u64::from(p.outer_teeth.max(1)), u64::from(p.inner_teeth.max(1)));
    let gcd = |mut a: u64, mut b: u64| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    let lines = fixed / gcd(fixed, moving) * moving;
    let petals = (lines / moving) as f64;
    let margin = f64::from(p.margin);
    let (x1, y1) = (f64::from(area.x) + margin, f64::from(area.y) + margin);
    let (x2, y2) = (f64::from(area.x) + f64::from(area.w) - margin, f64::from(area.y) + f64::from(area.h) - margin);
    let (mut hx, mut hy) = ((x2 - x1) / 2.0, (y2 - y1) / 2.0);
    let (cx, cy) = ((x1 + x2) / 2.0, (y1 + y2) / 2.0);
    if p.equal_w_h {
        hx = hx.min(hy);
        hy = hx;
    }
    let radians = |d: f32| f64::from(if d >= 0.0 { d } else { d + 360.0 }).to_radians();
    let (turn, shape_turn) = (radians(p.pattern_rotation), radians(p.shape_rotation));
    let (f, m) = (fixed as f64, moving as f64);
    // 內齒輪半徑:外圈周長 = 齒數 × 齒寬。
    let gear = TAU * hx.min(hy) / f * m / TAU;
    let hole = f64::from(p.hole_percent) / 100.0 * gear;
    let oangle_factor = TAU / f;
    let iangle_factor = oangle_factor * match p.curve {
        0 => -(f - m) / m,
        1 => (f + m) / m,
        _ => f / m,
    };
    let (sides, morph) = (f64::from(p.sides.max(3)), f64::from(p.morph));
    let each = TAU / sides;
    let half = each / 2.0;
    let factor = |oangle: f64| {
        let m0 = (oangle + shape_turn) % each;
        let poly = |a: f64| half.cos() / (if a > half { each - a } else { a }).cos();
        match p.shape {
            1 => {
                let f = poly(m0);
                f - morph * (1.0 - f) * (1.0 + (sides - 3.0) * 2.0)
            }
            2 => 1.0 - morph * ((m0 * sides).cos() + 1.0),
            3 => poly(m0) - morph * (1.0 - (m0 / 2.0 * sides).cos().abs()),
            _ => 1.0,
        }
    };
    let centre = |oangle: f64, dist: f64| {
        let f = factor(oangle);
        (cx + (hx - dist) * f * oangle.cos(), cy + (hy - dist) * f * oangle.sin())
    };
    // 點數上限,避免互質的大齒數拖住介面。
    (0..=lines.min(200_000))
        .map(|tooth| {
            let t = tooth as f64;
            let (x, y) = match p.curve {
                2 => {
                    let oangle = (t * oangle_factor + turn) % TAU;
                    centre(oangle, gear + (t * iangle_factor).sin() * hole)
                }
                3 => {
                    let oangle = (t * oangle_factor + turn + TAU / petals / 4.0) % TAU;
                    (cx + hx * oangle.cos(), cy + hy * (t * iangle_factor).cos())
                }
                _ => {
                    let iangle = (t * iangle_factor + turn) % TAU;
                    let (x, y) = centre((t * oangle_factor + turn) % (2.0 * PI), gear);
                    (x + hole * iangle.cos(), y + hole * iangle.sin())
                }
            };
            (x as f32, y as f32)
        })
        .collect()
}

/// Gfig 的形狀。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Line,
    Rectangle,
    Circle,
    Ellipse,
    Arc,
    Polygon,
    Star,
    Spiral,
}

impl Shape {
    pub const ALL: [Shape; 8] = [Shape::Line, Shape::Rectangle, Shape::Circle, Shape::Ellipse, Shape::Arc, Shape::Polygon, Shape::Star, Shape::Spiral];

    pub fn name(self) -> &'static str {
        match self {
            Shape::Line => "Line",
            Shape::Rectangle => "Rectangle",
            Shape::Circle => "Circle",
            Shape::Ellipse => "Ellipse",
            Shape::Arc => "Arc",
            Shape::Polygon => "Polygon",
            Shape::Star => "Star",
            Shape::Spiral => "Spiral",
        }
    }
}

/// 內接於 `area` 的形狀;`sides` 是多邊形邊數 / 星形尖數,`turns` 是螺線圈數。
pub fn shape_stroke(shape: Shape, sides: u32, turns: f32, area: Rect) -> PathStroke {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    let (l, t, w, h) = (area.x as f32, area.y as f32, area.w as f32, area.h as f32);
    let (cx, cy) = (l + w / 2.0, t + h / 2.0);
    let corners = |p: Vec<(f32, f32)>, closed| PathStroke { nodes: p.into_iter().map(PathNode::corner).collect(), closed };
    let round = w.min(h) / 2.0;
    let around = |angle: f32, r: f32| (cx + r * angle.cos(), cy + r * angle.sin());
    // 四分之一圓弧的貝茲近似;`count` 個四分之一。
    let ellipse = |rx: f32, ry: f32, count: usize, closed: bool| {
        const K: f32 = 0.552_284_8;
        let nodes = (0..count + usize::from(!closed))
            .map(|i| {
                let (s, c) = (i as f32 * FRAC_PI_2).sin_cos();
                let pos = (cx + rx * c, cy + ry * s);
                let tangent = (-rx * s * K, ry * c * K);
                PathNode { pos, handle_in: (pos.0 - tangent.0, pos.1 - tangent.1), handle_out: (pos.0 + tangent.0, pos.1 + tangent.1) }
            })
            .collect();
        PathStroke { nodes, closed }
    };
    let sides = sides.clamp(3, 200);
    match shape {
        Shape::Line => corners(vec![(l, t), (l + w, t + h)], false),
        Shape::Rectangle => corners(vec![(l, t), (l + w, t), (l + w, t + h), (l, t + h)], true),
        Shape::Circle => ellipse(round, round, 4, true),
        Shape::Ellipse => ellipse(w / 2.0, h / 2.0, 4, true),
        Shape::Arc => ellipse(w / 2.0, h / 2.0, 2, false),
        Shape::Polygon => corners((0..sides).map(|i| around(i as f32 * TAU / sides as f32 - FRAC_PI_2, round)).collect(), true),
        Shape::Star => corners((0..sides * 2).map(|i| around(i as f32 * PI / sides as f32 - FRAC_PI_2, if i % 2 == 0 { round } else { round / 2.0 })).collect(), true),
        Shape::Spiral => {
            let turns = turns.clamp(0.25, 50.0);
            let steps = (turns * 36.0).ceil() as u32;
            corners((0..=steps).map(|i| around(i as f32 / steps as f32 * turns * TAU, round * i as f32 / steps as f32)).collect(), false)
        }
    }
}

/// 影像地圖的格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapFormat {
    Csim,
    Cern,
    Ncsa,
}

/// 直角、沒有控制柄、四邊與座標軸平行的封閉筆劃是 `rect`,其餘攤平成 `poly`。
/// 未對齊:沒有區域編輯器與 `circle`(圓形路徑以多邊形輸出)、讀回地圖檔、預設網址與作者 / 說明欄。
pub fn image_map(paths: &[PathInfo], format: MapFormat, image_name: &str, size: Size) -> String {
    let title = image_name.rsplit_once('.').map_or(image_name, |p| p.0);
    let escape = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
    let mut out = match format {
        MapFormat::Csim => format!("<img src=\"{}\" width=\"{}\" height=\"{}\" border=\"0\" usemap=\"#{}\" />\n\n<map name=\"{}\">\n", escape(image_name), size.w, size.h, escape(title), escape(title)),
        MapFormat::Cern => format!("-:Image map file\nTITLE:{title}\nFORMAT:cern\n"),
        MapFormat::Ncsa => format!("#$-:Image map file\n#$TITLE:{title}\n#$FORMAT:ncsa\n"),
    };
    if format == MapFormat::Cern {
        // CERN 的註解行以 `#$` 開頭。
        out = out.lines().map(|l| format!("#${l}\n")).collect();
    }
    for path in paths {
        for stroke in &path.strokes {
            let mut p: Vec<(i32, i32)> = stroke.flatten().iter().map(|p| (p.0.round() as i32, p.1.round() as i32)).collect();
            p.dedup();
            if p.len() > 1 && p.first() == p.last() {
                p.pop();
            }
            if p.len() < 3 {
                continue;
            }
            let straight = stroke.nodes.iter().all(|n| n.handle_in == n.pos && n.handle_out == n.pos);
            let rect = (straight && p.len() == 4 && (0..4).all(|i| p[i].0 == p[(i + 1) % 4].0 || p[i].1 == p[(i + 1) % 4].1)).then(|| {
                let xs = p.iter().map(|q| q.0);
                let ys = p.iter().map(|q| q.1);
                (xs.clone().min().unwrap_or(0), ys.clone().min().unwrap_or(0), xs.max().unwrap_or(0), ys.max().unwrap_or(0))
            });
            let url = path.name.as_str();
            let join = |f: &dyn Fn(&(i32, i32)) -> String, sep: &str| p.iter().map(f).collect::<Vec<_>>().join(sep);
            let line = match (format, rect) {
                (MapFormat::Csim, Some((a, b, c, d))) => format!("<area shape=\"rect\" coords=\"{a},{b},{c},{d}\" alt=\"\" href=\"{}\" />", escape(url)),
                (MapFormat::Csim, None) => format!("<area shape=\"poly\" coords=\"{}\" alt=\"\" href=\"{}\" />", join(&|q| format!("{},{}", q.0, q.1), ","), escape(url)),
                (MapFormat::Cern, Some((a, b, c, d))) => format!("rect ({a},{b}) ({c},{d}) {url}"),
                (MapFormat::Cern, None) => format!("poly {} ({},{}) {url}", join(&|q| format!("({},{})", q.0, q.1), " "), p[0].0, p[0].1),
                (MapFormat::Ncsa, Some((a, b, c, d))) => format!("rect {url} {a},{b} {c},{d}"),
                (MapFormat::Ncsa, None) => format!("poly {url} {} {},{}", join(&|q| format!("{},{}", q.0, q.1), " "), p[0].0, p[0].1),
            };
            out.push_str(&line);
            out.push('\n');
        }
    }
    if format == MapFormat::Csim {
        out.push_str("</map>\n");
    }
    out
}
