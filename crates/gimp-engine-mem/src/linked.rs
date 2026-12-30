//! 連結圖層的變換(`gimplinklayer.c`:`gimp_link_layer_transform`、`_scale`、`_flip`、`_rotate`):來源檔的像素沒被改過時,
//! 之後的縮放、旋轉、翻轉、變形累積成一個矩陣,重新載入時對來源套一次(品質不會一次次變差),XCF 以 `PROP_TRANSFORM` 存。
//!
//! 矩陣把來源影像的座標對到文件座標。圖層的位置以圖層自己的位移為準(矩陣的平移只取決定形狀的部分),所以移動圖層
//! 不必更新矩陣。有選取時的變形作用在浮動選取上,不記矩陣(同 GIMP);多次變形的插值只留最後一次(同 GIMP)。

use std::collections::HashMap;
use std::sync::Arc;

use gimp_engine::command::Command;
use gimp_engine::{Interpolation, LayerId, Point, Rect, Rotation, Size, TileCoord};

use crate::state::{Link, State, TileData};
use crate::transform::{transformed_bounds, widen, Matrix};

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// 這個命令怎麼改變圖層的形狀。
enum Shape {
    By(Matrix, Interpolation),
    /// 依圖層前後的大小比例。
    Resize(Interpolation),
}

/// 命令執行前記下的連結圖層。
pub(crate) struct Before {
    shape: Shape,
    layers: Vec<(LayerId, Arc<Link>, HashMap<TileCoord, TileData>, Size, Point)>,
}

pub(crate) fn before(state: &State, cmd: &Command) -> Option<Before> {
    let turn = |sin: f64, cos: f64| -> Matrix { [cos, sin, -sin, cos, 0.0, 0.0, 0.0, 0.0, 1.0] };
    let quarter = |r: Rotation| match r {
        Rotation::Cw90 => turn(1.0, 0.0),
        Rotation::Ccw90 => turn(-1.0, 0.0),
        Rotation::Half => turn(0.0, -1.0),
    };
    let mirror = |horizontal: bool| -> Matrix {
        let (x, y) = if horizontal { (-1.0, 1.0) } else { (1.0, -1.0) };
        [x, 0.0, 0.0, y, 0.0, 0.0, 0.0, 0.0, 1.0]
    };
    let free = state.selection.is_none();
    let shape = match cmd {
        Command::Transform { matrix, interpolation, .. } if free => Shape::By(widen(*matrix), *interpolation),
        Command::Flip { horizontal, .. } if free => Shape::By(mirror(*horizontal), Interpolation::None),
        Command::FlipLayer { horizontal, .. } | Command::FlipImage { horizontal, .. } => Shape::By(mirror(*horizontal), Interpolation::None),
        Command::RotateLayer { rotation, .. } | Command::RotateImage { rotation, .. } => Shape::By(quarter(*rotation), Interpolation::None),
        Command::TransformImage { matrix, interpolation, .. } => Shape::By(crate::transform::widen(*matrix), *interpolation),
        Command::RotateImageBy { degrees, interpolation, .. } => {
            let (s, c) = (*degrees as f64).to_radians().sin_cos();
            Shape::By(turn(s, c), *interpolation)
        }
        Command::ScaleImage { interpolation, .. } | Command::ScaleLayer { interpolation, .. } => Shape::Resize(*interpolation),
        _ => return None,
    };
    // 手繪改過的連結圖層已經和來源脫鉤,不記。
    let layers: Vec<_> = state
        .layers
        .iter()
        .filter_map(|l| l.link.as_ref().filter(|k| !k.modified(&l.tiles)).map(|k| (l.id, k.clone(), l.tiles.clone(), l.size, l.offset)))
        .collect();
    (!layers.is_empty()).then_some(Before { shape, layers })
}

/// 命令改到的連結圖層:把這次的變換乘進矩陣,目前的像素當成「沒改過」的內容。
pub(crate) fn after(state: &mut State, before: Before) {
    let light = state.light();
    for (id, link, tiles, size, offset) in before.layers {
        let Some(l) = state.layers.iter_mut().find(|l| l.id == id) else { continue };
        let same = l.size == size && tiles.len() == l.tiles.len() && tiles.iter().all(|(k, t)| l.tiles.get(k).is_some_and(|u| Arc::ptr_eq(t, u)));
        if same {
            continue;
        }
        let placed = placed(&link, offset);
        let (by, interpolation) = match before.shape {
            Shape::By(m, i) => (m, i),
            Shape::Resize(i) => ([l.size.w as f64 / size.w as f64, 0.0, 0.0, l.size.h as f64 / size.h as f64, 0.0, 0.0, 0.0, 0.0, 1.0], i),
        };
        // 翻轉、90 度旋轉不取樣,保留先前的插值。
        let interpolation = match (interpolation, link.transform) {
            (Interpolation::None, Some((_, last))) => last,
            (i, _) => i,
        };
        let transform = Some((multiply(&by, &placed), interpolation));
        // 內嵌來源:不用這次取樣的結果,從來源重算。
        let image = link.embedded.as_ref().and_then(|e| e.image.as_ref()).filter(|i| i.bpp == l.bpp && i.raw == l.raw);
        if let Some(fresh) = image.and_then(|i| crate::smart::render(i, transform, light).ok()) {
            (l.tiles, l.size) = (fresh.tiles, fresh.size);
        }
        l.link = Some(Arc::new(Link { rendered: l.tiles.clone(), transform, ..(*link).clone() }));
    }
}

/// 圖層目前在文件上的矩陣:存下的矩陣平移到圖層的位移。XCF 寫的就是這個(`transform-offsets` 為 0)。
pub(crate) fn placed(link: &Link, offset: Point) -> Matrix {
    let m = link.transform.map_or(IDENTITY, |(m, _)| m);
    let at = transformed_bounds(&m, Rect::new(0, 0, link.source.w, link.source.h));
    multiply(&[1.0, 0.0, 0.0, 1.0, (offset.x - at.x) as f64, (offset.y - at.y) as f64, 0.0, 0.0, 1.0], &m)
}

/// `a · b`(先套 `b`)。矩陣是 `[a, b, c, d, e, f, g, h, i]`:`x' = (a x + c y + e) / w`、`w = g x + h y + i`。
pub(crate) fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    let rows = |m: &Matrix| [[m[0], m[2], m[4]], [m[1], m[3], m[5]], [m[6], m[7], m[8]]];
    let (a, b) = (rows(a), rows(b));
    let p: [[f64; 3]; 3] = std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()));
    [p[0][0], p[1][0], p[0][1], p[1][1], p[0][2], p[1][2], p[2][0], p[2][1], p[2][2]]
}
