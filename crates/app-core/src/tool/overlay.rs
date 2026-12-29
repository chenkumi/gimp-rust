//! Overlays are drawn by the front end on top of the image; they are not document content, and changing them never
//! invalidates an image tile.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayStyle {
    /// Black / white dashes (selection rubber band).
    Rubber,
    Guide,
    Handle,
    /// 密集的變形網格:半透明灰色實線。虛線會產生太多頂點,超過上限的部分會消失。
    Mesh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleKind {
    Square,
    Circle,
    /// 被選取的錨點(路徑工具):方形外再框一圈。
    Selected,
}

/// Coordinates are image coordinates.
#[derive(Clone, Debug, PartialEq)]
pub enum OverlayShape {
    Polyline { points: Vec<(f32, f32)>, closed: bool },
    Rect { from: (f32, f32), to: (f32, f32) },
    Ellipse { from: (f32, f32), to: (f32, f32) },
    /// A rectangle with quarter-circle corners of `radius` (capped at half the shorter side when drawn, see
    /// [`round_rect_outline`](crate::tool::builtin::select::round_rect_outline)).
    RoundRect { from: (f32, f32), to: (f32, f32), radius: f32 },
    /// Everything outside the rectangle (inside the image) is darkened, so the part that stays stands out (the crop
    /// tool's `highlight`).
    Shade { keep: ((f32, f32), (f32, f32)), opacity: f32 },
    Handle { at: (f32, f32), kind: HandleKind },
    /// 拖曳選取時,螞蟻線整個平移(影像座標)。
    ShiftSelection { by: (f32, f32) },
    Crosshair { at: (f32, f32) },
    /// 變形網格的線段 `[x0, y0, x1, y1]`。上萬條,各自一個形狀太貴。
    Mesh(Vec<[f32; 4]>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overlay {
    pub shapes: Vec<(OverlayStyle, OverlayShape)>,
}

impl Overlay {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn single(style: OverlayStyle, shape: OverlayShape) -> Self {
        Self { shapes: vec![(style, shape)] }
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }
}
