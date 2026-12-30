//! 顏色面板。

use super::*;

/// The Color tab: saturation / brightness area with the hue slider, the common colours, the two colours with a hex field
/// and the picker, and the alpha. It edits the foreground colour, or the background after pressing that swatch. The alpha
/// belongs to the colour (painting multiplies it with the brush), so the painting tools have no opacity option of their own.
/// One row of the colour history, padded with empty places so the swatches keep the palette's width.
pub(super) fn color_history() -> Vec<(usize, Option<[u8; 3]>)> {
    // Read through the model so the row follows each refresh.
    let _ = model().revision;
    let used = app_core::color_history::colors();
    if used.is_empty() {
        return Vec::new();
    }
    (0..10).map(|i| (i, used.get(i).copied())).collect()
}

/// 顏色面板的選色器(GIMP 的 color selector 分頁)。
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Picker {
    #[default]
    Area,
    Wheel,
    Watercolor,
}

/// 色輪與水彩圖的邊長(面板寬扣掉內距)。
pub(super) const SELECTOR_SIZE: u32 = 200;

/// 色輪最後設定的 HSV 與它得到的顏色:灰色沒有色相,顏色沒被別處改掉時沿用。
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct WheelHsv(pub(super) Option<([u8; 3], [f64; 3])>);

/// 水彩的壓力(GIMP 的 `pressure_adjust`,滑桿 0..200,100 是 1 倍)。
#[derive(Clone, Copy, PartialEq)]
pub(super) struct WaterPressure(pub(super) f64);

impl Default for WaterPressure {
    fn default() -> Self {
        Self(100.0)
    }
}

/// 正在色輪的環(`true`)或三角形上拖曳;水彩:上一個點。
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct SelectorDrag {
    pub(super) ring: bool,
    pub(super) last: (f64, f64),
}

pub(super) fn edited_rgb() -> [u8; 3] {
    let m = model();
    if global::<EditBg>().get().0 { m.background } else { m.foreground }
}

pub(super) fn wheel_hsv() -> [f64; 3] {
    let now = edited_rgb();
    match global::<WheelHsv>().get().0 {
        Some((rgb, hsv)) if rgb == now => hsv,
        _ => app_core::color_selectors::rgb_to_hsv(now.map(|v| f64::from(v) / 255.0)),
    }
}

/// 換掉正在編輯的顏色,保留 Alpha。
pub(super) fn set_edited(rgb: [f64; 3]) {
    let (s, bg) = (session(), global::<EditBg>().get().0);
    let a = if bg { s.host().background() } else { s.host().foreground() }.a;
    let [r, g, b] = rgb.map(|v| v as f32);
    s.set_color(bg, gimp_engine::Rgba { r, g, b, a });
    refresh_model();
}

/// 色相環只產生一次:同一個 `ImageSrc` 不會重新載入。
pub(super) fn wheel_ring() -> ImageSrc {
    thread_local! {
        static RING: ImageSrc = ImageSrc::rgba(SELECTOR_SIZE, SELECTOR_SIZE, app_core::color_selectors::ring_image(SELECTOR_SIZE));
    }
    RING.with(Clone::clone)
}

/// 目前色相的 S/V 三角形(RGB 在三個頂點之間線性內插)與兩個標記。
pub(super) fn wheel_overlay() -> Painter {
    use app_core::color_selectors as cs;
    use nsh_core::canvas::{CanvasGradient, Composite};
    let size = f64::from(SELECTOR_SIZE);
    let hsv = wheel_hsv();
    let [h, s, v] = cs::triangle(size, hsv[0]);
    let at = |(x, y): (f64, f64)| nsh_core::geometry::point(px(x as f32), px(y as f32));
    let path = move |p: Painter| p.begin_path().move_to(px(h.0 as f32), px(h.1 as f32)).line_to(px(s.0 as f32), px(s.1 as f32)).line_to(px(v.0 as f32), px(v.1 as f32)).close_path();
    // 一個頂點的權重:對邊上是 0、頂點上是 1,垂直於對邊線性增加。
    let weight = |top: (f64, f64), a: (f64, f64), b: (f64, f64), color: nsh_core::Hsla| {
        let d = (b.0 - a.0, b.1 - a.1);
        let t = ((top.0 - a.0) * d.0 + (top.1 - a.1) * d.1) / (d.0 * d.0 + d.1 * d.1);
        CanvasGradient::linear(at((a.0 + d.0 * t, a.1 + d.1 * t)), at(top)).add_color_stop(nsh_core::geometry::Percentage(0.0), rgb(0x000000)).add_color_stop(nsh_core::geometry::Percentage(1.0), color)
    };
    let [r, g, b] = cs::hsv_to_rgb(hsv[0], 1.0, 1.0).map(|c| (c * 255.0).round() as u32);
    // 黑底上把「純色的權重」與「白的權重」相加,就是三個頂點之間的內插。
    let mut p = path(Painter::new()).fill_color(rgb(0x000000)).fill().composite(Composite::Lighter);
    p = path(p).fill_style(weight(h, s, v, rgb(r << 16 | g << 8 | b).into())).fill();
    p = path(p).fill_style(weight(v, h, s, rgb(0xffffff).into())).fill().composite(Composite::SourceOver);
    for (i, (x, y)) in cs::marks(size, hsv).into_iter().enumerate() {
        // 三角形裡的標記在亮色上用黑圈。
        let color = if i == 1 && hsv[2] > 0.5 { 0x000000 } else { 0xffffff };
        p = p.stroke_color(rgb(color)).line_width(px(1.6)).begin_path().arc(px(x as f32), px(y as f32), px(4.0), 0.0, std::f32::consts::TAU).stroke();
    }
    p
}

pub(super) fn color_wheel() -> impl IntoElement {
    use app_core::color_selectors as cs;
    let size = f64::from(SELECTOR_SIZE);
    view()
        .w(px(SELECTOR_SIZE as f32))
        .h(px(SELECTOR_SIZE as f32))
        .relative()
        .test_id("color-wheel")
        .child(image(wheel_ring).w_full().h_full())
        .child(canvas(wheel_overlay).absolute().top_0().left_0().w_full().h_full())
        .on_touch(move |e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            if !matches!(e.phase, TouchPhase::Start | TouchPhase::Move) {
                flush_move();
                return;
            }
            let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            let (x, y) = (f64::from(p.location.x.0), f64::from(p.location.y.0));
            let mut drag = global::<SelectorDrag>().get_untracked();
            if e.phase == TouchPhase::Start {
                drag.ring = cs::in_ring(size, x, y);
                global::<SelectorDrag>().set(drag);
            }
            // 拖曳中只套用最新的位置(見 `latest_move`);按下時立即套用。
            let apply = move || {
                let mut hsv = wheel_hsv();
                if drag.ring {
                    hsv[0] = cs::hue_at(size, x, y);
                } else {
                    (hsv[1], hsv[2]) = cs::sv_at(size, hsv[0], x, y);
                }
                let rgb = cs::hsv_to_rgb(hsv[0], hsv[1], hsv[2]);
                set_edited(rgb);
                global::<WheelHsv>().set(WheelHsv(Some((edited_rgb(), hsv))));
            };
            if e.phase == TouchPhase::Move {
                latest_move(apply);
            } else {
                apply();
            }
        })
}

pub(super) fn watercolor() -> impl IntoElement {
    let size = f64::from(SELECTOR_SIZE);
    let palette = view()
        .w(px(SELECTOR_SIZE as f32))
        .h(px(SELECTOR_SIZE as f32))
        .test_id("watercolor")
        .child(image(|| ImageSrc::rgba(SELECTOR_SIZE, SELECTOR_SIZE, app_core::color_selectors::water_image(SELECTOR_SIZE, SELECTOR_SIZE))).w_full().h_full())
        .on_touch(move |e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            if !matches!(e.phase, TouchPhase::Start | TouchPhase::Move) {
                return;
            }
            let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            let at = (f64::from(p.location.x.0) / size, f64::from(p.location.y.0) / size);
            let mut drag = global::<SelectorDrag>().get_untracked();
            // 點一下放固定的量,拖曳依移動的距離(GIMP 再乘筆壓)。Shift 是擦掉。
            let much = if e.phase == TouchPhase::Start { 0.05 } else { (at.0 - drag.last.0).hypot(at.1 - drag.last.1) };
            drag.last = at;
            global::<SelectorDrag>().set(drag);
            let much = much * global::<WaterPressure>().get_untracked().0 / 100.0;
            set_edited(app_core::color_selectors::add_pigment(edited_rgb().map(|v| f64::from(v) / 255.0), e.modifiers.shift, at.0, at.1, much));
        });
    view()
        .flex_col()
        .gap(px(GAP))
        .child(palette)
        .child(panel::slider_row("Pressure", "", || global::<WaterPressure>().get().0, (0.0, 200.0), 200.0, 1.0, |v| global::<WaterPressure>().set(WaterPressure(v.clamp(0.0, 200.0)))))
}

/// Which sliders the Color tab shows, and the values last set with them: a colour without saturation has no hue (and CMYK has
/// many spellings), so the sliders keep what was set for as long as the colour is still the one they made.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Scales {
    pub(super) scale: color_scales::Scale,
    pub(super) set: Option<([f32; 3], [f32; 4])>,
}

pub(super) fn scale_values() -> [f32; 4] {
    let m = model();
    let [r, g, b] = if global::<EditBg>().get().0 { m.background } else { m.foreground };
    let (scales, rgb) = (global::<Scales>().get(), [r, g, b].map(|v| f32::from(v) / 255.0));
    match scales.set {
        // The model holds bytes.
        Some((set, values)) if set.iter().zip(rgb).all(|(a, b)| (a - b).abs() < 1.0 / 255.0) => values,
        _ => scales.scale.values(rgb),
    }
}

/// One channel of the colour being edited (GIMP's FG/BG editor scales).
pub(super) fn scale_slider(label: &'static str, max: f64, channel: usize) -> impl IntoElement {
    panel::slider_row(label, "", move || f64::from(scale_values()[channel]).round(), (0.0, max), max, 1.0, move |v| {
        let (s, bg) = (session(), global::<EditBg>().get().0);
        let scale = global::<Scales>().get().scale;
        let c = if bg { s.host().background() } else { s.host().foreground() };
        let mut values = scale_values();
        values[channel] = v.clamp(0.0, max) as f32;
        let [r, g, b] = scale.rgb(values);
        global::<Scales>().set(Scales { scale, set: Some(([r, g, b], values)) });
        s.set_color(bg, gimp_engine::Rgba { r, g, b, a: c.a });
        refresh_model();
    })
}

/// The choice of scales and their sliders.
pub(super) fn scale_sliders() -> impl IntoElement {
    use color_scales::Scale;
    let modes = [("RGB", Scale::Rgb), ("LCh", Scale::Lch), ("HSV", Scale::Hsv), ("CMYK", Scale::Cmyk)];
    let chips = panel::segmented("Color scale", modes.into_iter().map(|(name, scale)| {
        (name, Box::new(move || global::<Scales>().get().scale == scale) as Box<dyn Fn() -> bool>, Box::new(move || global::<Scales>().set(Scales { scale, set: None })) as Box<dyn Fn()>)
    }).collect());
    let mut column = view().flex_col().gap(px(PANEL_GAP)).child(chips);
    for (_, scale) in modes {
        column = column.child(when(
            move || global::<Scales>().get().scale == scale,
            move || {
                let mut sliders = view().flex_col().gap(px(PANEL_GAP));
                for (channel, &(label, max)) in scale.channels().iter().enumerate() {
                    sliders = sliders.child(scale_slider(label, max, channel));
                }
                sliders
            },
        ));
    }
    column
}

pub(super) fn color_panel() -> impl IntoElement {
    let editing_bg = || global::<EditBg>().get().0;
    let color_of = |background: bool| {
        let m = model();
        let [r, g, b] = if background { m.background } else { m.foreground };
        rgb(u32::from_be_bytes([0, r, g, b]))
    };
    let alpha = move || {
        let m = model();
        if editing_bg() { m.background_alpha } else { m.foreground_alpha }
    };
    let swatch = move |background: bool| {
        view()
            .focusable(true)
            .w(px(PANEL_H))
            .h(px(PANEL_H))
            .border_2()
            .border_color(move || rgb(if editing_bg() == background { ON_ACCENT() } else { BORDER() }))
            .bg(move || color_of(background))
            .drag_value(move || {
                let m = model();
                nsh_core::DragValue::new(DragColor(if background { m.background } else { m.foreground }))
            })
            .on_press(move || global::<EditBg>().set(EditBg(background)))
    };
    // Sets the colour being edited, keeping its alpha.
    let set_rgb = move |r: f32, g: f32, b: f32| {
        session().set_color(editing_bg(), gimp_engine::Rgba { r, g, b, a: alpha() });
        refresh_model();
    };
    // The whole grid is one component (`GAP` to its neighbours); the swatches in it are `SWATCH_GAP` apart.
    let mut swatches = view().flex_col().gap(px(PANEL_TIGHT));
    for line in PALETTE.chunks(10) {
        let mut row = view().flex_row().gap(px(PANEL_TIGHT));
        for &c in line {
            row = row.child(view().focusable(true).label(format!("#{c:06x}")).drag_value(nsh_core::DragValue::new(DragColor(rgb_bytes(c)))).flex_1().h(px(24.0)).bg(rgb(c)).on_press(move || {
                let [_, r, g, b] = c.to_be_bytes();
                set_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
            }));
        }
        swatches = swatches.child(row);
    }
    color_picker_widget()
        .value(move || Some(Hsla::from(color_of(editing_bg()))))
        .on_change(move |e: &ColorPickerEvent| {
            if let ColorPickerEvent::Change(value, _) = e {
                let c = nsh_core::Rgba::from(*value);
                set_rgb(c.r, c.g, c.b);
            }
        })
        .child(
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(panel::segmented("Color picker", [("Area", Picker::Area), ("Wheel", Picker::Wheel), ("Watercolor", Picker::Watercolor)].into_iter().map(|(name, picker)| {
                    (name, Box::new(move || global::<Picker>().get() == picker) as Box<dyn Fn() -> bool>, Box::new(move || global::<Picker>().set(picker)) as Box<dyn Fn()>)
                }).collect()))
                .child(when(
                    || global::<Picker>().get() == Picker::Area,
                    || 
                    view()
                        .flex_row()
                        .gap(px(PANEL_GAP))
                        // 選色圓圈超出色彩區的部分直接裁掉,不另留邊距。
                        .child(color_area().accessibility_label("Saturation and brightness").flex_1().h(px(150.0)).overflow_hidden().thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).border_2().border_color(rgb(ON_ACCENT()))))
                        .child(
                            color_slider()
                                .color_space(ColorSpace::Hsb)
                                .channel(ColorChannel::Hue)
                                .axis(Axis::Vertical)
                                .accessibility_label("Hue")
                                .w(px(18.0))
                                .h(px(150.0))
                                .items_center()
                                .track_style(|s| s.w(px(10.0)).h(px(150.0)).rounded(px(5.0)))
                                .thumb_style(|s| s.size(px(14.0)).rounded(px(7.0)).border_2().border_color(rgb(ON_ACCENT()))),
                        ),
                ))
                .child(when(|| global::<Picker>().get() == Picker::Wheel, color_wheel))
                .child(when(|| global::<Picker>().get() == Picker::Watercolor, watercolor))
                .child(swatches)
                // GIMP's Color History: the colours painted with, newest first.
                .child(when(
                    || !color_history().is_empty(),
                    move || {
                        view().flex_row().gap(px(PANEL_TIGHT)).child(each(color_history, |c: &(usize, Option<[u8; 3]>)| (c.0, c.1), move |c: ReadSignal<(usize, Option<[u8; 3]>)>, _| {
                            let color = move || c.get().1;
                            view()
                                .focusable(true)
                                .label(move || color().map_or_else(String::new, |[r, g, b]| format!("History #{r:02x}{g:02x}{b:02x}")))
                                .flex_1()
                                .h(px(24.0))
                                .bg(move || color().map_or_else(|| rgb(PANEL()), |[r, g, b]| rgb(u32::from_be_bytes([0, r, g, b]))))
                                .on_press(move || {
                                    if let Some([r, g, b]) = c.get_untracked().1 {
                                        set_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
                                    }
                                })
                        }))
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(PANEL_GAP))
                        .child(swatch(false))
                        .child(swatch(true))
                        .child(
                            color_field().accessibility_label("Hex colour").flex_1().h(px(PANEL_H)).px_2().rounded(px(RADIUS)).bg(rgb(BTN())).border_1().border_color(rgb(BORDER())).text_color(rgb(TEXT())),
                        )
                        .child(button()
                            .w(px(PANEL_H))
                            .h(px(PANEL_H))
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .bg(move || rgb(if model().tool_id.as_ref().is_some_and(|t| t.0 == color_picker::COLOR_PICKER) { BTN_ON() } else { BTN() }))
                            .text_color(move || rgb(fg_on(model().tool_id.as_ref().is_some_and(|t| t.0 == color_picker::COLOR_PICKER))))
                            .on_press(|| set_tool(&ToolId::new(color_picker::COLOR_PICKER)))
                            .tooltip(hint(|| "Color Picker".into()))
                            .child(icon_fg("picker", 20.0, || model().tool_id.as_ref().is_some_and(|t| t.0 == color_picker::COLOR_PICKER)))),
                )
                .child(scale_sliders())
                .child(panel::slider_row("Alpha", "%", move || (alpha() * 100.0).round() as f64, (0.0, 100.0), 100.0, 1.0, move |v| {
                    let s = session();
                    let c = if editing_bg() { s.host().background() } else { s.host().foreground() };
                    s.set_color(editing_bg(), gimp_engine::Rgba { a: (v / 100.0) as f32, ..c });
                    refresh_model();
                })),
        )
}
