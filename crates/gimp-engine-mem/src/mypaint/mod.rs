//! MyPaint 畫筆:libmypaint 的筆刷動態引擎([`brush`])畫在 GIMP 自己的 surface([`surface`])上。
//!
//! 移植自 libmypaint(ISC,Copyright (C) 2007-2012 Martin Renold and contributors):`mypaint-brush.c`、
//! `mypaint-mapping.c`、`helpers.c`、`rng-double.c`(Knuth 的 `ran_array`);GIMP(GPL-3.0-or-later):
//! `app/paint/gimpmybrushsurface.c`、`gimpmybrushcore.c`。
//! 未對齊:沒有對稱繪畫、視圖縮放 / 旋轉固定 1 / 0、沒有筆桿旋轉、不理會色版開關與「擴張圖層」。

mod brush;
mod surface;
mod tables;

use gimp_engine::command::{BrushSettings, MyPaintBrush, StrokeSample};
use gimp_engine::Rect;

use crate::selection::Selection;
use crate::state::Layer;

/// 一筆進行中的 MyPaint 筆劃。
pub(crate) struct MyStroke {
    brush: brush::Brush,
    no_erasing: bool,
    last_ms: Option<u32>,
}

impl MyStroke {
    /// `gimp_mybrush_core_create_brushes`:筆刷設定之上蓋前景色(`restore_color` 的筆刷用自己的顏色)。
    pub fn new(settings: &MyPaintBrush, paint: &BrushSettings, has_alpha: bool) -> Self {
        Self { brush: brush::Brush::new(settings, paint.color, has_alpha), no_erasing: settings.no_erasing, last_ms: None }
    }

    /// 一個指標事件(圖層座標)。回傳圖層座標的髒矩形。
    pub fn motion(&mut self, layer: &mut Layer, at: (f32, f32), sample: &StrokeSample, selection: Option<&Selection>) -> Option<Rect> {
        let mut surface = surface::Surface::new(layer, selection, self.no_erasing);
        let pressure = sample.pressure.clamp(0.0, 1.0);
        let dt = match self.last_ms {
            // `gimp_mybrush_core_motion` 的第一個事件:假裝游標停了很久,接著走 15 ms。
            None => {
                self.brush.stroke_to(&mut surface, at, pressure, sample.tilt, 1.0);
                0.015
            }
            Some(last) => sample.time_ms.saturating_sub(last) as f64 * 0.001,
        };
        self.last_ms = Some(sample.time_ms);
        self.brush.stroke_to(&mut surface, at, pressure, sample.tilt, dt);
        surface.dirty
    }
}
