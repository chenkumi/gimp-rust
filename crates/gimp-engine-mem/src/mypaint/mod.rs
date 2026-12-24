//! MyPaint 畫筆:libmypaint 的筆刷動態引擎([`brush`])畫在 GIMP 自己的 surface([`surface`])上。
//!
//! 移植自 libmypaint(ISC,Copyright (C) 2007-2012 Martin Renold and contributors):`mypaint-brush.c`、
//! `mypaint-mapping.c`、`helpers.c`、`rng-double.c`(Knuth 的 `ran_array`);GIMP(GPL-3.0-or-later):
//! `app/paint/gimpmybrushsurface.c`、`gimpmybrushcore.c`。
//! 對稱繪畫:每個複本一支自己的筆刷,只搬位置(同 GIMP,傾斜不跟著翻)。
//! 未對齊:視圖縮放 / 旋轉固定 1 / 0、沒有筆桿旋轉、不理會色版開關與「擴張圖層」。

mod brush;
mod surface;
mod tables;

use gimp_engine::command::{BrushSettings, Mirror, MyPaintBrush, StrokeSample};
use gimp_engine::{Rect, Rgba};

use crate::selection::Selection;
use crate::state::Layer;

/// 一筆進行中的 MyPaint 筆劃。
pub(crate) struct MyStroke {
    brushes: Vec<brush::Brush>,
    settings: MyPaintBrush,
    color: Rgba,
    has_alpha: bool,
    mirror: Mirror,
    no_erasing: bool,
    last_ms: Option<u32>,
}

impl MyStroke {
    /// `gimp_mybrush_core_create_brushes`:筆刷設定之上蓋前景色(`restore_color` 的筆刷用自己的顏色)。
    pub fn new(settings: &MyPaintBrush, paint: &BrushSettings, has_alpha: bool) -> Self {
        Self { brushes: Vec::new(), settings: settings.clone(), color: paint.color, has_alpha, mirror: paint.mirror, no_erasing: settings.no_erasing, last_ms: None }
    }

    /// 一個指標事件(圖層座標)。回傳圖層座標的髒矩形。
    pub fn motion(&mut self, layer: &mut Layer, at: (f32, f32), sample: &StrokeSample, selection: Option<&Selection>) -> Option<Rect> {
        let off = layer.offset;
        let axis = (self.mirror.x - off.x as f64, self.mirror.y - off.y as f64);
        let copies = self.mirror.copies((at.0 as f64, at.1 as f64), axis, (layer.size.w as f64, layer.size.h as f64));
        // 複本數改變時全部重來(`gimp_mybrush_core_create_brushes`)。
        if self.brushes.len() != copies.len() {
            self.brushes = copies.iter().map(|_| brush::Brush::new(&self.settings, self.color, self.has_alpha)).collect();
            self.last_ms = None;
        }
        let mut surface = surface::Surface::new(layer, selection, self.no_erasing);
        let pressure = sample.pressure.clamp(0.0, 1.0);
        let at = |i: usize| (copies[i].1.0 as f32, copies[i].1.1 as f32);
        let dt = match self.last_ms {
            // `gimp_mybrush_core_motion` 的第一個事件:假裝游標停了很久,接著走 15 ms。
            None => {
                for (i, brush) in self.brushes.iter_mut().enumerate() {
                    brush.stroke_to(&mut surface, at(i), pressure, sample.tilt, 1.0);
                }
                0.015
            }
            Some(last) => sample.time_ms.saturating_sub(last) as f64 * 0.001,
        };
        self.last_ms = Some(sample.time_ms);
        for (i, brush) in self.brushes.iter_mut().enumerate() {
            brush.stroke_to(&mut surface, at(i), pressure, sample.tilt, dt);
        }
        surface.dirty
    }
}
