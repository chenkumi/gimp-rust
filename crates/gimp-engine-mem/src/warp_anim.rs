//! Warp 工具的 Create Animation:`gimp_warp_tool_animate`(`app/tools/gimpwarptool.c`)。
//!
//! 新影像(大小 = 圖層大小)的第一格是未變形的圖層,第 `i` 格(`i = 1…n-1`)是把位移圖乘上 `i / (n - 1)`(`gimp:scalar-multiply`)
//! 再套用的結果,每格各一個圖層,名稱 `Frame i`,後面的格在上層(`gimp_image_add_layer` 放在最上面)。每格不透明度 100%、Normal、可見、位移 (0, 0)。
//!
//! 未對齊:GIMP 先把工具的預覽提交,動畫之後工具仍留在原地;這裡只產生新影像,不動來源文件。選取範圍不帶進新影像,
//! 所以每一格都是整個位移圖的結果(GIMP 的 `gimp_gegl_apply_operation` 也沒帶選取)。

use std::sync::Arc;

use gimp_engine::warp::WarpMap;
use gimp_engine::{BlendMode, EngineError, Interpolation, LayerId, LayerKind, Point, Result};

use crate::state::{Layer, State};

fn plain(mut l: Layer, id: LayerId, name: String) -> Layer {
    l.id = id;
    l.name = name;
    l.generation = crate::state::next_gen();
    l.kind = LayerKind::Raster;
    l.visible = true;
    l.locked = false;
    l.opacity = 1.0;
    l.blend = BlendMode::Normal;
    l.offset = Point { x: 0, y: 0 };
    l.mask = None;
    l.effects.clear();
    l.floating_of = None;
    l.float_origin = None;
    l.parent = None;
    l.pass = None;
    l.text = None;
    l
}

/// 動畫的新影像狀態。
pub(crate) fn animation_state(src: &State, layer: LayerId, map: &WarpMap, interpolation: Interpolation, frames: u32) -> Result<State> {
    let l = src.layer(layer).ok_or_else(|| EngineError::InvalidArgument { name: "layer".into(), reason: "no such layer".into() })?;
    if l.kind == LayerKind::Group {
        return Err(EngineError::NotAllowed("Cannot warp layer groups.".into()));
    }
    if frames < 2 {
        return Err(EngineError::InvalidArgument { name: "frames".into(), reason: "at least two frames".into() });
    }
    let light = src.light();
    let mut st = src.clone();
    st.size = l.size;
    st.channels.clear();
    st.active_channel = None;
    st.quick_mask = false;
    st.paths.clear();
    st.active_path = None;
    st.sample_points.clear();
    st.guides.clear();
    st.selection = None;
    st.layers.clear();
    let first = plain(l.clone(), LayerId(1), "Frame 1".into());
    let mut stack = vec![first.clone()];
    for i in 1..frames {
        let mut frame = plain(first.clone(), LayerId(i as u64 + 1), format!("Frame {}", i + 1));
        let scaled = map.scaled(i as f32 / (frames - 1) as f32);
        crate::warp::warp_layer(&mut frame, &scaled, interpolation, light, None, None)?;
        stack.push(frame);
    }
    // 由上到下:最後一格在最上面。
    stack.reverse();
    st.active = stack.first().map(|l| l.id);
    st.layers = stack;
    st.name = format!("{} (animation)", src.name);
    Ok(st)
}
