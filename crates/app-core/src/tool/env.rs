//! The read-only snapshot a tool gets with every event.

use gimp_engine::{DocId, LayerId, Rect, Rgba, Size};

use super::ToolOptions;
use crate::LayerRow;

/// Synchronous pixel reads (colour picker, hover readout). Runs on the engine thread of the front end, so it must be
/// cheap: one pixel, from cached tiles, never a whole-canvas composite.
pub trait ToolQuery {
    /// `at` in document coordinates; `merged` samples the composite, otherwise the active layer. `None` outside the
    /// image (or layer). With `radius > 0` the result is the average of the square of side `2 * radius + 1`. Reads committed content only (no pending preview), un-premultiplied, in the document's colour space.
    fn sample_pixel(&self, at: (i32, i32), merged: bool, radius: u32) -> Option<Rgba>;

    /// The topmost visible layer with a non-transparent pixel at `at` (document coordinates), committed content only.
    fn pick_layer(&self, _at: (i32, i32)) -> Option<LayerId> {
        None
    }

    /// A handle on `layer`'s pixels that stays usable from another document (the clone source).
    fn source_handle(&self, _layer: LayerId) -> Option<SourceHandle> {
        None
    }

    /// Tells this document's [`SourceHandle`]s from other documents'.
    fn image_key(&self) -> u64 {
        0
    }
}

/// Reads the source layer (or, with `true`, its whole image merged) in full precision, with where it starts.
pub type ReadSource = dyn Fn(bool) -> Option<(gimp_engine::extension::PixelBuffer, gimp_engine::Point)> + Send + Sync;

#[derive(Clone)]
pub struct SourceHandle {
    pub image: u64,
    pub read: std::sync::Arc<ReadSource>,
}

pub struct ToolEnv<'a> {
    pub doc: DocId,
    /// If it changes during an interaction the tool must re-validate its state.
    pub revision: u64,
    pub doc_size: Size,
    pub active_layer: Option<LayerId>,
    pub layers: &'a [LayerRow],
    pub quick_mask: bool,
    pub selection_bounds: Option<Rect>,
    pub selection_gen: u64,
    /// The path the Paths tool edits (`None` = there is none yet).
    pub path: Option<&'a gimp_engine::PathInfo>,
    /// All the document's paths (the Paths tool picks one by clicking on it).
    pub paths: &'a [gimp_engine::PathInfo],
    /// The image's guides (Align picks one as its reference).
    pub guides: &'a [gimp_engine::Guide],
    /// The pencil's own options, for tools that stroke outlines with it.
    pub pencil: Option<&'a ToolOptions>,
    /// The active gradient (what the Gradient tool draws).
    pub gradient: Option<&'a std::sync::Arc<gimp_engine::Gradient>>,
    /// The active pattern (what Bucket Fill's pattern mode fills with).
    pub pattern: Option<&'a std::sync::Arc<gimp_engine::Pattern>>,
    /// How the canvas is turned and flipped on screen (a brush locked to the view follows it).
    pub view: crate::tool::ViewTurn,
    /// The active font family (what the Text tool writes in).
    pub font: &'a str,
    /// Commands of this document that have not finished yet. The environment may be older than the commands the tool
    /// just sent.
    pub in_flight: usize,
    /// Image pixels per screen pixel of the view, for steps given in screen pixels.
    pub image_per_screen: f32,
    pub fg: Rgba,
    pub bg: Rgba,
    /// This tool's current option values.
    pub options: &'a ToolOptions,
    /// The document's unit and resolution (the rulers' unit; Measure reads lengths in it).
    pub unit: gimp_engine::Unit,
    pub resolution: gimp_engine::Resolution,
    pub query: &'a dyn ToolQuery,
}
