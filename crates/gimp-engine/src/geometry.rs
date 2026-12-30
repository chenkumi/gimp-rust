//! 幾何與色彩基本型別。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub w: u32,
    pub h: u32,
}

/// 以像素為單位的矩形(圖層或文件座標,左上為原點)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    /// 兩個矩形重疊的部分;不重疊時寬高為 0(位置是兩者左上角的較大值)。
    pub fn intersect(self, other: Self) -> Self {
        let (x0, y0) = (self.x.max(other.x), self.y.max(other.y));
        let (x1, y1) = ((self.x + self.w as i32).min(other.x + other.w as i32), (self.y + self.h as i32).min(other.y + other.h as i32));
        if x1 <= x0 || y1 <= y0 { Self::new(x0, y0, 0, 0) } else { Self::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32) }
    }

    /// 向四周擴張 `margin` 像素(濾鏡的 `required_input_region` 常用)。
    pub fn inflate(&self, margin: u32) -> Self {
        Self {
            x: self.x - margin as i32,
            y: self.y - margin as i32,
            w: self.w + 2 * margin,
            h: self.h + 2 * margin,
        }
    }
}

/// **儲存**分塊的格座標(不是顯示分塊)。分塊邊長由引擎決定、由 `ImageAccess::tile_size` 回報,
/// 呼叫端不可假設為任何固定值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileCoord {
    pub tx: i32,
    pub ty: i32,
}

/// 未預乘的浮點色彩,0.0–1.0,數值意義依**所屬文件的色彩空間**而定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const TRANSPARENT: Self = Self { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    pub const WHITE: Self = Self { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    pub const BLACK: Self = Self { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
}

/// 2D 仿射矩陣 `[a, b, c, d, tx, ty]`:x' = a·x + c·y + tx,y' = b·x + d·y + ty。
pub type Affine = [f32; 6];

/// 投影變形 `[a, b, c, d, tx, ty, g, h]`:w = g·x + h·y + 1,x' = (a·x + c·y + tx) / w,y' = (b·x + d·y + ty) / w。
/// `g = h = 0` 就是 [`Affine`]。
pub type Projective = [f32; 8];

/// 仿射矩陣當作投影變形。
pub fn projective([a, b, c, d, tx, ty]: Affine) -> Projective {
    [a, b, c, d, tx, ty, 0.0, 0.0]
}
