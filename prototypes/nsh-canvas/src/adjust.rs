//! 顏色與濾鏡的調整對話框。

use super::*;

/// View > Display color management: rendering intents and black point compensation of the display transform.
/// The curve graph's side in pixels.
pub(super) const CURVE_SIZE: u32 = 256;
/// Half the side of a control point's square.
pub(super) const CURVE_HANDLE: f32 = 4.0;

/// The graph as a picture: the channel's histogram behind (`GimpCurveView` is a `GimpHistogramView`; linear or logarithmic),
/// the quarter grid, then the selected channel's curve.
pub(super) fn curve_picture() -> Painter {
    let side = CURVE_SIZE as f32;
    let editor = global::<CurvesDraft>().get().0;
    let _ = model().histogram_serial;
    let histogram = session().histogram();
    use app_core::HistogramChannel as H;
    let channel = [H::Value, H::Red, H::Green, H::Blue, H::Alpha][editor.channel().min(4)];
    let max = histogram.as_ref().map_or(0.0, |h| h.maximum(channel));
    let mut p = curve_grid(side, side);
    if let Some(h) = histogram.as_ref().filter(|_| max > 0.0) {
        p = p.fill_color(rgb(BTN()));
        for x in 0..CURVE_SIZE as usize {
            let v = h.value(channel, x * h.len() / CURVE_SIZE as usize);
            // `gimphistogramview.c`:對數刻度畫 log(value) 對 log(max)。
            let t = if editor.log_scale { if v > 1.0 { v.ln() / max.ln().max(f64::MIN_POSITIVE) } else { 0.0 } } else { v / max };
            let tall = (t.min(1.0) as f32 * (side - 1.0)).floor() + 1.0;
            if t > 0.0 {
                p = p.fill_rect(px(x as f32), px(side - tall), px(1.0), px(tall));
            }
        }
    }
    let tint = match editor.channel() {
        1 => CH_RED(),
        2 => CH_GREEN(),
        3 => CH_BLUE(),
        _ => TEXT(),
    };
    curve_line(p, &editor.samples(), side, side, tint)
}

thread_local! {
    /// 曲線圖上還沒套用的最後一次拖曳。
    pub(super) static LATEST_MOVE: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// 拖曳事件來得比套用快時只留最新的一個,由畫面的 tick 套用;逐一套用的話,放開後曲線還在慢慢追。
pub(super) fn latest_move(f: impl FnOnce() + 'static) {
    LATEST_MOVE.set(Some(Box::new(f)));
}

pub(super) fn flush_move() {
    let latest = LATEST_MOVE.take();
    if let Some(f) = latest {
        f();
    }
}

/// 曲線圖的格線(4×4)。直接畫在 `canvas` 上:每次重畫都換 `image` 的話,圖要重新載入才看得到。
pub(super) fn curve_grid(w: f32, h: f32) -> Painter {
    let mut p = Painter::new().fill_color(rgb(BG())).fill_rect(px(0.0), px(0.0), px(w), px(h)).fill_color(rgb(BORDER()));
    for i in 0..=4 {
        let at = |side: f32| (i as f32 * side / 4.0).floor().min(side - 1.0);
        p = p.fill_rect(px(at(w)), px(0.0), px(1.0), px(h)).fill_rect(px(0.0), px(at(h)), px(w), px(1.0));
    }
    p
}

/// 取樣好的曲線,畫滿 `w` × `h`。
pub(super) fn curve_line(p: Painter, samples: &[f64], w: f32, h: f32, color: u32) -> Painter {
    let mut p = p.stroke_color(rgb(color)).line_width(px(1.5)).begin_path();
    let last = (samples.len() - 1).max(1) as f32;
    for (i, v) in samples.iter().enumerate() {
        let (x, y) = (px(i as f32 / last * (w - 1.0) + 0.5), px((1.0 - v.clamp(0.0, 1.0) as f32) * (h - 1.0) + 0.5));
        p = if i == 0 { p.move_to(x, y) } else { p.line_to(x, y) };
    }
    p.stroke()
}

/// 回應曲線圖的寬度:填滿對話框(扣掉內距與邊框)。高度仍是 [`CURVE_SIZE`]。
pub(super) const RESPONSE_W: u32 = (DIALOG_WIDE - 2.0 * PAD - 2.0) as u32;

/// The dialog for one response curve of the brush dynamics: the same points as Curves, applied as they move.
pub(super) fn response_curve_dialog() -> impl IntoElement {
    // 面板要有焦點才收得到方向鍵與 Delete;在圖上按下時把焦點拿過來。
    let keys = nsh_core::element::element_ref();
    use app_core::curve_editor::{CurveEditor, CurveKey};
    let editor = || global::<ResponseCurve>().get().0.map_or_else(CurveEditor::default, |c| c.2);
    let edit = move |f: &dyn Fn(&mut CurveEditor)| {
        let Some((name, label, mut curve)) = global::<ResponseCurve>().get().0 else { return };
        let before = curve.serial;
        f(&mut curve);
        if curve.serial != before {
            set_option(&name, gimp_engine::Value::String(curve.to_text()));
        }
        global::<ResponseCurve>().set(ResponseCurve(Some((name, label, curve))));
    };
    let close = || global::<ResponseCurve>().set(ResponseCurve(None));
    let to_unit = |e: &nsh_core::TouchEvent| {
        let p = e.points.iter().find(|p| p.changed).or(e.points.first())?;
        let s = CURVE_SIZE as f64;
        Some((p.location.x.0 as f64 / RESPONSE_W as f64, 1.0 - p.location.y.0 as f64 / s))
    };
    let picture = move || {
        let (w, h) = (RESPONSE_W as f32, CURVE_SIZE as f32);
        curve_line(curve_grid(w, h), &editor().samples(), w, h, TEXT())
    };
    let handles = each(
        move || editor().points().iter().enumerate().map(|(i, p)| (i, *p)).collect::<Vec<_>>(),
        |h: &(usize, (f64, f64))| h.0,
        move |item: ReadSignal<(usize, (f64, f64))>, _| {
            view()
                .absolute()
                .w(px(CURVE_HANDLE * 2.0))
                .h(px(CURVE_HANDLE * 2.0))
                .left(move || px(item.get().1.0 as f32 * RESPONSE_W as f32 - CURVE_HANDLE))
                .top(move || px((1.0 - item.get().1.1) as f32 * CURVE_SIZE as f32 - CURVE_HANDLE))
                .border_1()
                .border_color(rgb(TEXT()))
                .bg(move || rgb(if editor().selected() == Some(item.get().0) { TEXT() } else { BG() }))
                .pointer_events(nsh_core::PointerEvents::None)
        },
    );
    let graph = view()
        .relative()
        .w(px(RESPONSE_W as f32))
        .h(px(CURVE_SIZE as f32))
        .test_id("response-curve-graph")
        .child(canvas(picture).w_full().h_full())
        .child(handles)
        .on_touch(move |e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            let Some((x, y)) = to_unit(e) else { return };
            match e.phase {
                TouchPhase::Start => {
                    keys.focus();
                    edit(&|c| c.press(x, y, RESPONSE_W as f64, e.modifiers.ctrl));
                }
                TouchPhase::Move => {
                    let ctrl = e.modifiers.ctrl;
                    latest_move(move || edit(&|c| c.drag(x, y, ctrl)));
                }
                _ => {
                    flush_move();
                    edit(&|c| c.release());
                }
            }
        });
    let content = panel()
        .min_w(px(DIALOG_WIDE))
        // 沒有焦點的面板收不到按鍵:方向鍵與 Delete 要靠這裡。
        .focusable(true)
        .element_ref(&keys)
        .on_key_down(move |e: &nsh_core::KeyEvent| {
            let key = match key_code(e).as_str() {
                "ArrowLeft" => CurveKey::Left,
                "ArrowRight" => CurveKey::Right,
                "ArrowUp" => CurveKey::Up,
                "ArrowDown" => CurveKey::Down,
                "Delete" => CurveKey::Delete,
                _ => return,
            };
            edit(&|c| {
                c.key(key, e.modifiers.shift);
            });
        })
        .child(closable_heading(|| global::<ResponseCurve>().get().0.map_or_else(String::new, |c| format!("Response Curve: {}", c.1)), close))
        .child(graph)
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(GAP))
                .child(chip(|| "Corner".into(), move || editor().selected_is_corner(), move || edit(&|c| c.toggle_corner())))
                .child(chip(|| "Reset".into(), || false, move || edit(&|c| c.reset_channel()))),
        );
    preview_overlay(|| global::<ResponseCurve>().get().0.is_some(), "Response curve", close, content)
}

/// The histogram strip of [`DialogSpec::histogram`]: the layer's bins (the channel the dialog picks, Value without one) in
/// linear scale as `gimphistogramview.c` draws them by default, and the marker parameters as vertical lines.
pub(super) fn adjust_histogram(a: &DialogSpec, markers: &'static [&'static str]) -> Painter {
    use app_core::HistogramChannel as H;
    const W: usize = 256;
    const HT: usize = 64;
    let _ = model().histogram_serial;
    let channel = if a.ranges.is_empty() {
        a.extras.iter().find(|e| e.key == "channel").map_or(0.0, |e| color_value(a.filter, e.key, e.default)) as usize
    } else {
        // Levels' channels: Value, Red, Green, Blue, Alpha.
        a.range()
    };
    let channel = [H::Value, H::Red, H::Green, H::Blue, H::Alpha, H::Luminance, H::Rgb][channel.min(6)];
    let histogram = session().histogram();
    let max = histogram.as_ref().map_or(0.0, |h| h.maximum(channel));
    let lines: Vec<usize> = markers
        .iter()
        .filter_map(|k| a.params.iter().chain(&a.ranged).find(|p| p.0 == *k))
        .map(|&(k, _, d, _)| {
            let key = if a.ranges.is_empty() || a.params.iter().any(|p| p.0 == k) { k } else { range_key(a.range(), k) };
            color_value(a.filter, key, d).round().clamp(0.0, 255.0) as usize
        })
        .collect();
    let mut lines = lines;
    if a.levels_tools {
        let value = |name: &'static str, default: f64| color_value(a.filter, range_key(a.range(), name), default);
        lines.push(app_core::levels_pick::gamma_position(value("low-input", 0.0), value("high-input", 255.0), value("gamma", 1.0)).round().clamp(0.0, 255.0) as usize);
    }
    // 外框 1 px,畫布是 254 × 62。
    let mut p = Painter::new()
        .scale(254.0 / W as f32, 62.0 / HT as f32)
        .fill_color(rgb(BG()))
        .fill_rect(px(0.0), px(0.0), px(W as f32), px(HT as f32))
        .fill_color(rgb(BTN()));
    if let Some(h) = histogram.as_ref().filter(|_| max > 0.0) {
        for x in 0..W {
            let t = h.value(channel, x * h.len() / W) / max;
            if t > 0.0 {
                let tall = (t.min(1.0) as f32 * (HT - 1) as f32).floor() + 1.0;
                p = p.fill_rect(px(x as f32), px(HT as f32 - tall), px(1.0), px(tall));
            }
        }
    }
    p = p.fill_color(rgb(TEXT()));
    for x in lines.into_iter().filter(|&x| x < W) {
        p = p.fill_rect(px(x as f32), px(0.0), px(1.0), px(HT as f32));
    }
    p
}

/// Levels' Auto (`levels_stretch_callback`, `gimp_levels_config_stretch`): the Value channel back to its defaults, and each of red,
/// green and blue stretched to the histogram's range (gamma 1, output 0–255).
pub(super) fn levels_auto(a: &DialogSpec) {
    use app_core::HistogramChannel as H;
    let Some(h) = session().histogram() else { return };
    let mut d = global::<ColorDraft>().get();
    let mut put = |ch: usize, name: &'static str, v: f64| {
        d.0.insert(color_key(a.filter, range_key(ch, name)), v);
    };
    for (name, v) in [("low-input", 0.0), ("high-input", 255.0), ("gamma", 1.0), ("low-output", 0.0), ("high-output", 255.0)] {
        put(0, name, v);
    }
    for (ch, hc) in [(1, H::Red), (2, H::Green), (3, H::Blue)] {
        let (low, high) = h.stretch_range(hc);
        for (name, v) in [("low-input", low * 255.0), ("high-input", high * 255.0), ("gamma", 1.0), ("low-output", 0.0), ("high-output", 255.0)] {
            put(ch, name, v);
        }
    }
    global::<ColorDraft>().set(d);
    a.preview();
}

/// A click while a Levels picker waits (`gimp_levels_tool_color_picked`): on the Value channel the pick goes to red, green and
/// blue (Value's own setting of that kind back to its default first); on another channel only to that channel.
pub(super) fn levels_picked(a: &DialogSpec, kind: app_core::levels_pick::Pick, color: gimp_engine::Rgba) {
    use app_core::levels_pick::{adjust, Input, Pick};
    let c = [color.r as f64, color.g as f64, color.b as f64, color.a as f64];
    let mut d = global::<ColorDraft>().get();
    let channel = a.range();
    let get = |d: &ColorDraft, ch: usize, name: &'static str, default: f64| d.0.get(color_key(a.filter, range_key(ch, name))).copied().unwrap_or(default);
    let put = |d: &mut ColorDraft, ch: usize, name: &'static str, v: f64| {
        d.0.insert(color_key(a.filter, range_key(ch, name)), v);
    };
    let channels: Vec<usize> = if channel == 0 {
        match kind {
            Pick::Black => put(&mut d, 0, "low-input", 0.0),
            Pick::Gray => put(&mut d, 0, "gamma", 1.0),
            Pick::White => put(&mut d, 0, "high-input", 255.0),
        }
        vec![1, 2, 3]
    } else {
        vec![channel]
    };
    for ch in channels {
        let input = Input { low: get(&d, ch, "low-input", 0.0) / 255.0, high: get(&d, ch, "high-input", 255.0) / 255.0, gamma: get(&d, ch, "gamma", 1.0) };
        let out = adjust(input, kind, ch, c);
        put(&mut d, ch, "low-input", out.low * 255.0);
        put(&mut d, ch, "high-input", out.high * 255.0);
        put(&mut d, ch, "gamma", out.gamma);
    }
    global::<ColorDraft>().set(d);
    a.preview();
}

/// The panel of one filter's dialog.
pub(super) fn adjust_panel(a: Rc<DialogSpec>) -> View {
    let close = |a: &DialogSpec| {
        session().preview_procedure(a.label, a.proc, None);
        global::<AdjustOpen>().set(AdjustOpen(None));
    };
    let mut p = panel().min_w(px(DIALOG_W)).child(closable_heading({ let l = a.label; move || l.to_owned() }, { let a = a.clone(); move || close(&a) }));
    // Everything between the title and the buttons; a filter with many options scrolls.
    let mut body = view().flex_col().gap(px(GAP));
    body = body.child(preset_row(a.clone()));
    let cells: Vec<(&'static str, f64)> = a.extras.iter().filter(|e| matches!(e.widget, ExtraWidget::Cell)).map(|e| (e.key, e.default)).collect();
    if cells.len() == 25 {
        // The keys run column by column (the letter is the column), as GIMP lays the matrix out.
        for y in 0..5 {
            let mut row = view().flex_row().gap(px(GAP));
            for x in 0..5 {
                let ((key, default), shown, set) = (cells[x * 5 + y], a.clone(), a.clone());
                row = row.child(number_field(FIELD_S, move || Some(color_value(shown.filter, key, default)), None, None, move |v| set.set(key, v)));
            }
            body = body.child(row);
        }
        let mut row = view().flex_row().flex_wrap().gap(px(GAP));
        // `convolution_matrix_rotate_flip`:(逆時針轉幾次 90°、是否再左右翻)。
        for (label, rotate, flip) in [("Rotate left", 1, false), ("Rotate right", 3, false), ("Flip horizontally", 0, true), ("Flip vertically", 2, true)] {
            let (s, cells) = (a.clone(), cells.clone());
            row = row.child(chip(move || label.into(), || false, move || {
                // m[x][y];鍵是一欄一欄排的。
                let mut m: [[f64; 5]; 5] = std::array::from_fn(|x| std::array::from_fn(|y| color_value(s.filter, cells[x * 5 + y].0, cells[x * 5 + y].1)));
                for _ in 0..rotate {
                    m = std::array::from_fn(|x| std::array::from_fn(|y| m[4 - y][x]));
                }
                if flip {
                    m.reverse();
                }
                for x in 0..5 {
                    for y in 0..5 {
                        set_color_value(s.filter, cells[x * 5 + y].0, m[x][y]);
                    }
                }
                s.preview();
            }));
        }
        body = body.child(row);
    }
    // 9-65:Newsprint 的鎖定(開啟時各色版取第一個色版的值,之後一起改)。
    if a.proc == "gimp:newsprint" {
        let mut row = view().flex_row().flex_wrap().gap(px(GAP));
        for (label, group) in [("Lock patterns", "pattern"), ("Lock periods", "period"), ("Lock angles", "angle")] {
            let s = a.clone();
            let lock = color_key(a.filter, newsprint_lock(group));
            row = row.child(chip(move || label.into(), move || global::<ColorDraft>().get().0.get(lock).is_some_and(|v| *v != 0.0), move || {
                let on = color_value(s.filter, newsprint_lock(group), 0.0) == 0.0;
                set_color_value(s.filter, newsprint_lock(group), f64::from(u8::from(on)));
                if on
                    && let Some((key, default)) = s.keys().into_iter().find(|k| k.0 == group) {
                        s.set(key, color_value(s.filter, key, default));
                    }
            }));
        }
        body = body.child(row);
    }
    // GIMP's Brightness-Contrast tool takes a drag on the image; the dialog gets out of the way meanwhile.
    if ["gimp:brightness-contrast", "gimp:vignette", "gimp:motion-blur-linear"].contains(&a.proc) {
        body = body.child(view().flex_row().child(chip(|| "Drag on image".into(), || false, || global::<AdjustDrag>().set(AdjustDrag(true)))));
    }
    if a.proc == "gimp:brightness-contrast" {
        let from = a.clone();
        body = body.child(view().flex_row().child(chip(|| "Edit as Levels".into(), || false, move || brightness_contrast_as_levels(&from))));
    }
    if a.levels_tools {
        let from = a.clone();
        body = body.child(view().flex_row().child(chip(|| "Edit as Curves".into(), || false, move || levels_as_curves(&from))));
    }
    if a.proc == "gegl:color-rotate" {
        let mut row = view().flex_row().flex_wrap().gap(px(GAP));
        for (label, from, to, clockwise) in [("Invert source range", "src-from", "src-to", "src-clockwise"), ("Invert destination range", "dest-from", "dest-to", "dest-clockwise")] {
            let s = a.clone();
            row = row.child(chip(move || label.into(), || false, move || {
                // `invert_segment_clicked`:兩端對調、方向反過來。
                let get = |k: &'static str| s.value(k, s.keys().into_iter().find(|p| p.0 == k).map_or(0.0, |p| p.1));
                let (alpha, beta, cw) = (get(from), get(to), get(clockwise));
                set_color_value(s.filter, from, beta);
                set_color_value(s.filter, to, alpha);
                s.set(clockwise, if cw != 0.0 { 0.0 } else { 1.0 });
            }));
        }
        body = body.child(row);
    }
    if !a.ranged.is_empty() {
        let s = a.clone();
        body = body.child(view().flex_row().child(chip(|| "Reset range".into(), || false, move || {
            let r = s.range();
            for &(name, _, default, _) in &s.ranged {
                set_color_value(s.filter, range_key(r, name), default);
            }
            s.preview();
        })));
    }
    if a.levels_tools {
        use app_core::levels_pick::Pick;
        let auto = a.clone();
        let mut row = view().flex_row().gap(px(GAP)).child(chip(|| "Auto".into(), || false, move || levels_auto(&auto)));
        for (label, kind) in [("Black", Pick::Black), ("Gray", Pick::Gray), ("White", Pick::White)] {
            row = row.child(chip(move || label.into(), || false, move || global::<AdjustPick>().set(AdjustPick(Some(PickTarget::Levels(kind))))));
        }
        body = body.child(row);
    }
    if !a.ranges.is_empty() {
        let (mut row, filter, n) = (radio_row(), a.filter, a.ranges.len());
        for (i, label) in a.ranges.iter().enumerate() {
            let s = a.clone();
            row = row.child(radio_chip(move || (*label).into(), move || (color_value(filter, "range", 0.0) as usize).min(n - 1) == i, move || s.set("range", i as f64)));
        }
        body = body.child(row);
    }
    // 每個欄位記下宣告位置;通用對話框收齊後依位置排。
    let position = |key: &str| a.declared.iter().position(|d| *d == key).unwrap_or(usize::MAX);
    let mut fields: Vec<(usize, View)> = Vec::new();
    for e in &a.extras {
        let (key, default, s) = (e.key, e.default, a.clone());
        let mut field = view().flex_col().gap(px(GAP));
        match &e.widget {
            ExtraWidget::Choice(title, choices) => {
                let (mut row, filter) = (radio_row(), s.filter);
                for (label, v) in choices.clone() {
                    let s = s.clone();
                    row = row.child(radio_chip(move || label.clone(), move || color_value(filter, key, default) == v, { let s = s.clone(); move || s.set(key, v) }));
                }
                field = field.child(text({ let t = title.clone(); move || t.clone() }).text_color(rgb(MUTED()))).child(row);
                if is_color_key(key) {
                    let s = s.clone();
                    field = field.child(view().flex_row().child(chip(
                        || "Pick".into(),
                        move || color_value(s.filter, key, default) >= app_core::PICKED_COLOR as f64,
                        move || global::<AdjustPick>().set(AdjustPick(Some(PickTarget::Color(key)))),
                    )));
                }
            }
            ExtraWidget::Layer(title, optional) => {
                let optional = *optional;
                field = field.child(text({ let t = title.clone(); move || t.clone() }).text_color(rgb(MUTED())));
                let mut row = radio_row();
                for (label, v) in input_layers(optional) {
                    let (shown, set) = (s.clone(), s.clone());
                    row = row.child(radio_chip(move || label.clone(), move || shown.value(key, default) == v, move || set.set(key, v)));
                }
                field = field.child(row);
            }
            ExtraWidget::Toggle(label) => {
                let (l, s2) = (label.clone(), s.clone());
                field = field.child(check_box(move || l.clone(), move || color_value(s.filter, key, default) != 0.0, move || s2.set(key, if color_value(s2.filter, key, default) != 0.0 { 0.0 } else { 1.0 })));
            }
            ExtraWidget::Cell => {}
        }
        fields.push((position(key), field));
    }
    if a.declared.is_empty() {
        for (_, field) in fields.drain(..) {
            body = body.child(field);
        }
    }
    if let Some(markers) = a.histogram {
        let s = a.clone();
        let mut graph = view().w(px(256.0)).h(px(64.0)).border_1().border_color(rgb(BORDER()));
        // Threshold: dragging across the histogram selects the range (`gimp_threshold_tool_histogram_range`).
        if a.filter == "threshold" {
            let (drag, from) = (a.clone(), signal(0.0));
            graph = graph.on_touch(move |e: &nsh_core::TouchEvent| {
                use nsh_core::TouchPhase;
                let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
                // The picture is the 256 px box inside its 1 px border, one column per bin.
                let bin = ((p.location.x.0 - 1.0) / 254.0 * 255.0).round().clamp(0.0, 255.0) as f64;
                match e.phase {
                    TouchPhase::Start => from.set(bin),
                    TouchPhase::Move | TouchPhase::End => {}
                    _ => return,
                }
                let start = from.get_untracked();
                let to = drag.clone();
                let apply = move || {
                    to.set("low", start.min(bin));
                    to.set("high", start.max(bin));
                };
                match e.phase {
                    TouchPhase::Move => latest_move(apply),
                    _ => {
                        flush_move();
                        apply();
                    }
                }
            });
        }
        // Levels: the handles under the histogram (low input, gamma, high input) are dragged on it.
        if a.levels_tools {
            let (drag, held) = (a.clone(), signal(0));
            graph = graph.on_touch(move |e: &nsh_core::TouchEvent| {
                use nsh_core::TouchPhase;
                let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
                let x = ((p.location.x.0 - 1.0) / 254.0 * 255.0).clamp(0.0, 255.0) as f64;
                let start = match e.phase {
                    TouchPhase::Start => true,
                    TouchPhase::Move => false,
                    _ => {
                        flush_move();
                        return;
                    }
                };
                let key = |name: &'static str| range_key(drag.range(), name);
                let value = |name: &'static str, default: f64| color_value(drag.filter, key(name), default);
                let (low, high, gamma) = (value("low-input", 0.0), value("high-input", 255.0), value("gamma", 1.0));
                if start {
                    let at = [low, app_core::levels_pick::gamma_position(low, high, gamma), high];
                    let nearest = (0..3).min_by(|&i, &j| (at[i] - x).abs().total_cmp(&(at[j] - x).abs()));
                    held.set(nearest.unwrap_or(1));
                }
                let (to, grabbed) = (drag.clone(), held.get_untracked());
                let apply = move || {
                    let key = |name: &'static str| range_key(to.range(), name);
                    match grabbed {
                        0 => to.set(key("low-input"), x.round().min(high)),
                        2 => to.set(key("high-input"), x.round().max(low)),
                        _ => {
                            if let Some(g) = app_core::levels_pick::gamma_at(low, high, x) {
                                to.set(key("gamma"), (g * 100.0).round() / 100.0);
                            }
                        }
                    }
                };
                if start {
                    apply();
                } else {
                    latest_move(apply);
                }
            });
        }
        body = body.child(graph.child(canvas(move || adjust_histogram(&s, markers)).w_full().h_full()));
        // `gimp_threshold_tool_auto_clicked`: Otsu's threshold up to the top.
        if a.filter == "threshold" {
            let auto = a.clone();
            body = body.child(view().flex_row().child(chip(|| "Auto".into(), || false, move || {
                let Some(low) = session().auto_threshold(color_value("threshold", "channel", 0.0) as usize) else { return };
                auto.set("low", low as f64);
                auto.set("high", 255.0);
            })));
        }
    }
    // Pickers for a centre (`center-x`/`center-y` and the like) and for Color to Alpha.
    let has = |k: &str| a.params.iter().any(|p| p.0 == k);
    let pick_chip = |label: &'static str, target: PickTarget| chip(move || label.into(), || false, move || global::<AdjustPick>().set(AdjustPick(Some(target))));
    for (x, y, relative) in [("center-x", "center-y", true), ("pos-x", "pos-y", true), ("pole-x", "pole-y", false)] {
        if has(x) && has(y) {
            body = body.child(view().flex_row().child(pick_chip("Pick center", PickTarget::Point(x, y, relative))));
        }
    }
    if a.proc == "gimp:color-to-alpha" {
        body = body.child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(GAP))
                .child(pick_chip("Pick color", PickTarget::Color("")))
                .child(pick_chip("Pick transparent", PickTarget::Threshold("transparency-threshold")))
                .child(pick_chip("Pick opaque", PickTarget::Threshold("opacity-threshold"))),
        );
    }
    let sliders: Vec<(ColorParam, bool)> = a.params.iter().map(|&q| (q, false)).chain(a.ranged.iter().map(|&q| (q, true))).collect();
    for ((key, label, default, range), is_ranged) in sliders {
        let (s, filter) = (a.clone(), a.filter);
        let k = move || if is_ranged { range_key(s.range(), key) } else { key };
        let (get, set) = (k.clone(), k.clone());
        let s2 = a.clone();
        let mut field = view().flex_col().gap(px(GAP)).child(value_field_step(label, "", move || color_value(filter, get(), default), range, range.1, slider_step(range), move |v| s2.set(set(), v)));
        if key == "seed" {
            let s = a.clone();
            field = field.child(view().flex_row().child(chip(|| "New seed".into(), || false, move || s.set(key, new_seed(range)))));
        }
        fields.push((position(key), field));
    }
    fields.sort_by_key(|f| f.0);
    for (_, field) in fields {
        body = body.child(field);
    }
    // GIMP's Split view and Blending Options; a filter being edited in the stack has its own in the Layers panel.
    if global::<EffectEdit>().get_untracked().0.is_none() {
        body = body.child(split_view(a.clone()));
        if session().effect_capable(a.proc) {
            body = body.child(blending_options(a.clone()));
        }
    }
    let long = a.params.len() + a.extras.len() >= 10;
    p = if long { p.child(scroll().max_h(px(DIALOG_BODY_MAX)).child(body)) } else { p.child(body) };
    let merge = a.clone();
    p = p.child(merge_toggle(move || merge.preview()));
    let (reset, cancel, apply) = (a.clone(), a.clone(), a.clone());
    p.child(
        view()
            .flex_row()
            .justify_end()
            .gap(px(GAP))
            .child(chip(|| "Reset".into(), || false, move || reset.reset()))
            .child(chip(|| "Cancel".into(), || false, move || close(&cancel)))
            .child(primary_chip(|| "Apply".into(), move || {
                // Editing a filter already in the stack is not an application of its own.
                if global::<EffectEdit>().get().0.is_none() {
                    remember_filter(LastFilter { label: apply.label, proc: apply.proc, dialog: Some(apply.clone()), args: apply.blended_args() });
                }
                // Split view only belongs to the preview.
                preview_values(apply.label, apply.proc, apply.blended_args());
                session().commit_procedure_preview();
                global::<AdjustOpen>().set(AdjustOpen(None));
            })),
    )
}

pub(super) fn is_color_key(key: &str) -> bool {
    matches!(key, "color" | "color1" | "color2" | "fg-color" | "bg-color" | "joints-color" | "light-color" | "line-color" | "background-color" | "fade-color")
}

/// The filter dialog's default mode, "Replace": not one of `BlendMode::LIST`, and not sent to the engine.
pub(super) fn replace_mode() -> f64 {
    -1.0
}

/// GIMP's "New seed" button.
pub(super) fn new_seed(range: (f64, f64)) -> f64 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as u64 ^ d.as_secs());
    let span = (range.1 - range.0).max(0.0) as u64 + 1;
    // 乘上黃金比例常數打散低位。
    range.0 + (nanos.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32).rem_euclid(span) as f64
}

/// A click while a picker of the filter dialog waits; `at` is in image coordinates.
pub(super) fn adjust_picked(a: &DialogSpec, target: PickTarget, at: (f32, f32)) {
    let color = session().layer_color_at((at.0.floor() as i32, at.1.floor() as i32));
    let channels = |c: gimp_engine::Rgba| [c.r as f64 * 255.0, c.g as f64 * 255.0, c.b as f64 * 255.0].map(f64::round);
    match (target, color) {
        (PickTarget::Levels(kind), Some(c)) => levels_picked(a, kind, c),
        (PickTarget::Color(""), Some(c)) => {
            for (key, v) in ["red", "green", "blue"].into_iter().zip(channels(c)) {
                set_color_value(a.filter, key, v);
            }
            a.preview();
        }
        (PickTarget::Color(key), Some(c)) => a.set(key, app_core::picked_color(c)),
        (PickTarget::Threshold(key), Some(c)) => {
            let max = ["red", "green", "blue"]
                .into_iter()
                .zip(channels(c))
                .fold(0.0f64, |m, (k, v)| m.max((v - color_value(a.filter, k, 255.0)).abs() / 255.0));
            a.set(key, max);
        }
        (PickTarget::Point(x, y, relative), _) => {
            let Some(l) = active_layer() else { return };
            let (mut px, mut py) = ((at.0 - l.offset.x as f32) as f64, (at.1 - l.offset.y as f32) as f64);
            if relative {
                (px, py) = (px / l.size.w.max(1) as f64, py / l.size.h.max(1) as f64);
            } else {
                (px, py) = (px.floor(), py.floor());
            }
            set_color_value(a.filter, x, px);
            a.set(y, py);
        }
        _ => {}
    }
}

/// GIMP's Presets row: saved settings of this filter, save, delete, import and export.
pub(super) fn preset_row(a: Rc<DialogSpec>) -> impl IntoElement {
    let proc = a.proc;
    let names = move || {
        global::<PresetState>().get();
        app_core::filter_presets::list(proc).into_iter().map(|p| p.name).collect::<Vec<_>>()
    };
    let apply = a.clone();
    let list = each(names, |n: &String| n.clone(), move |item: ReadSignal<String>, _| {
        let (spec, name) = (apply.clone(), item);
        radio_chip(
            move || name.get(),
            move || global::<PresetState>().get().selected.as_deref() == Some(name.get().as_str()),
            move || {
                let chosen = name.get_untracked();
                let Some(preset) = app_core::filter_presets::list(spec.proc).into_iter().find(|p| p.name == chosen) else { return };
                let keys: Vec<_> = spec.keys().into_iter().map(|(k, _)| k).chain(["filter-opacity", "filter-mode"]).collect();
                for (k, v) in &preset.args {
                    if let Some(key) = keys.iter().find(|key| **key == k) {
                        set_color_value(spec.filter, key, *v);
                    }
                }
                global::<PresetState>().update(|s| s.selected = Some(chosen));
                spec.preview();
            },
        )
    });
    let buttons = view()
        .flex_row()
        .flex_wrap()
        .gap(px(GAP))
        .child(chip(|| "Save…".into(), || false, || open_name(Naming::FilterPreset)))
        .child(chip(|| "Delete".into(), || false, move || {
            if let Some(name) = global::<PresetState>().get_untracked().selected {
                app_core::filter_presets::remove(proc, &name);
                filter_presets_changed();
            }
        }))
        .child(chip(|| "Import…".into(), || false, move || preset_file(proc, false)))
        .child(chip(|| "Export…".into(), || false, move || preset_file(proc, true)));
    view().flex_col().gap(px(GAP)).child(text(|| "Presets").text_color(rgb(MUTED()))).child(radio_row().child(list)).child(buttons)
}

pub(super) fn filter_presets_changed() {
    global::<PresetState>().update(|s| {
        s.serial += 1;
        s.selected = None;
    });
}

pub(super) fn preset_file(proc: &'static str, export: bool) {
    spawn_detached(async move {
        let dialog = FileDialog::new().filter(FileFilter::new(tr("Filter settings"), ["settings"]));
        let picked = if export {
            dialog.title(tr("Export Settings")).button_label(tr("Export")).file_name("filter.settings").save_file().await
        } else {
            dialog.title(tr("Import Settings")).button_label(tr("Import")).open_file().await
        };
        let note = match picked {
            Ok(Some(path)) if export => app_core::filter_presets::export(proc, &path).map(|()| format!("Exported {}", path.display())),
            Ok(Some(path)) => app_core::filter_presets::import(proc, &path).map(|n| format!("Imported {n} settings")),
            Ok(None) => return,
            Err(e) => Err(format!("Choosing the file failed: {e}")),
        };
        global::<FileStatus>().set(FileStatus(note.unwrap_or_else(|e| e)));
        filter_presets_changed();
    });
}

/// GIMP's Split view: the result only on one side of the layer while previewing.
pub(super) fn split_view(a: Rc<DialogSpec>) -> impl IntoElement {
    let filter = a.filter;
    let on = move || color_value(filter, "split", 0.0) != 0.0;
    let toggle = a.clone();
    let inner = a.clone();
    view().flex_col().gap(px(GAP))
        .child(check_box(|| "Split view".into(), on, move || toggle.set("split", if color_value(filter, "split", 0.0) != 0.0 { 0.0 } else { 1.0 })))
        .child(when(on, move || {
            let mut row = radio_row();
            for (side, label) in [(1.0, "Left"), (2.0, "Right"), (3.0, "Top"), (4.0, "Bottom")] {
                let s = inner.clone();
                row = row.child(radio_chip(move || label.into(), move || color_value(filter, "split-side", 1.0) == side, move || s.set("split-side", side)));
            }
            let s = inner.clone();
            view().flex_col().gap(px(GAP)).child(row).child(value_field_step("Position", "%", move || color_value(filter, "split-at", 50.0), (0.0, 100.0), 100.0, 1.0, move |v| s.set("split-at", v)))
        }))
}

/// 「Clip to layer」的預設(引擎決定:取樣鄰近像素的濾鏡才裁切)。
pub(super) fn clip_default(proc: &str) -> f64 {
    session().engine().clips_by_default(proc) as i32 as f64
}

/// GIMP's Blending Options: opacity and mode of the filter's result.
pub(super) fn blending_options(a: Rc<DialogSpec>) -> impl IntoElement {
    let (filter, proc) = (a.filter, a.proc);
    let (opacity, modes, clip) = (a.clone(), a.clone(), a.clone());
    let mut entries = vec![entry("Replace", { let s = modes.clone(); move || s.set("filter-mode", replace_mode()) })];
    entries.extend(gimp_engine::BlendMode::LIST.into_iter().enumerate().map(|(i, (_, name))| {
        let s = modes.clone();
        entry(name, move || s.set("filter-mode", i as f64))
    }));
    let mode_name = move || {
        let i = color_value(filter, "filter-mode", replace_mode());
        if i < 0.0 { "Replace".to_owned() } else { gimp_engine::BlendMode::LIST.get(i as usize).map_or(String::new(), |&(_, n)| n.to_owned()) }
    };
    view()
        .flex_col()
        .gap(px(GAP))
        .child(text(|| "Blending options").text_color(rgb(MUTED())))
        .child(native_select("Filter mode", select_trigger(FILL_W, mode_name), entries))
        .child(value_field_step("Filter opacity", "%", move || color_value(filter, "filter-opacity", 100.0), (0.0, 100.0), 100.0, 1.0, move |v| opacity.set("filter-opacity", v)))
        .child(check_box(|| "Clip filter to layer".into(), move || color_value(filter, "filter-clip", clip_default(proc)) != 0.0, move || {
            clip.set("filter-clip", if color_value(filter, "filter-clip", clip_default(proc)) != 0.0 { 0.0 } else { 1.0 });
        }))
}

/// The dialog of the filters with options: sliders, choices and switches, and every change shows on the canvas at once (inside a
/// transaction that Cancel rolls back and Apply commits as one undo step), as the Curves dialog does.
pub(super) fn adjust_dialog() -> impl IntoElement {
    let close = || {
        if let Some(a) = global::<AdjustOpen>().get_untracked().0 {
            session().preview_procedure(a.label, a.proc, None);
        }
        global::<AdjustOpen>().set(AdjustOpen(None));
    };
    let shown = || global::<AdjustOpen>().get().0.is_some() && global::<AdjustPick>().get().0.is_none() && !global::<AdjustDrag>().get().0;
    let content = view().child(when(shown, || adjust_panel(global::<AdjustOpen>().get_untracked().0.expect("open"))));
    preview_overlay(shown, "Adjust colors", close, content)
}

/// A menu entry that opens `spec`'s dialog with its preview showing.
pub(super) fn adjust_entry(spec: DialogSpec) -> Entry {
    let spec = Rc::new(spec);
    DIALOGS.with(|d| {
        d.borrow_mut().entry(spec.proc).or_insert_with(|| spec.clone());
    });
    entry(&format!("{}…", spec.label), move || {
        global::<EffectEdit>().set(EffectEdit(None));
        // GIMP 的 `seed` 屬性預設是亂數;還沒有值時抽一個,之後沿用。
        for &(key, _, _, range) in spec.params.iter().filter(|p| p.0 == "seed") {
            if color_value(spec.filter, key, -1.0) < 0.0 {
                set_color_value(spec.filter, key, new_seed(range));
            }
        }
        spec.preview();
        global::<AdjustOpen>().set(AdjustOpen(Some(spec.clone())));
    })
}

/// Colors > Curves…: one graph per channel (press adds or grabs a point, drag moves it, dragging it past a neighbour
/// removes it; Ctrl keeps it on the curve; arrow keys and Delete act on the selected point).
pub(super) fn curves_dialog() -> impl IntoElement {
    // 面板要有焦點才收得到方向鍵與 Delete;在圖上按下時把焦點拿過來。
    let keys = nsh_core::element::element_ref();
    use app_core::curve_editor::{CurveKey, CHANNELS};
    let edit = |f: &dyn Fn(&mut app_core::curve_editor::CurveEditor)| {
        let mut d = global::<CurvesDraft>().get();
        let before = d.0.serial;
        f(&mut d.0);
        // A changed curve shows on the canvas at once (inside a transaction; Cancel rolls it back).
        if d.0.serial != before {
            preview_values("Curves", "gimp:curves", d.0.args());
        }
        global::<CurvesDraft>().set(d);
    };
    let close = || {
        session().preview_procedure("Curves", "gimp:curves", None);
        global::<CurvesOpen>().set(CurvesOpen(false));
    };
    let to_unit = |e: &nsh_core::TouchEvent| {
        let p = e.points.iter().find(|p| p.changed).or(e.points.first())?;
        let s = CURVE_SIZE as f64;
        Some((p.location.x.0 as f64 / s, 1.0 - p.location.y.0 as f64 / s))
    };
    let readout = || {
        let (x, y) = global::<CurvesCursor>().get().0.or_else(|| {
            let e = global::<CurvesDraft>().get().0;
            e.selected().and_then(|i| e.points().get(i).copied())
        })?;
        Some(format!("x: {}  y: {}", (x.clamp(0.0, 1.0) * 255.0).round(), (y.clamp(0.0, 1.0) * 255.0).round()))
    };
    let mut channels = radio_row();
    for (i, (_, label)) in CHANNELS.iter().enumerate() {
        channels = channels.child(radio_chip(move || (*label).into(), move || global::<CurvesDraft>().get().0.channel() == i, move || edit(&|e| e.set_channel(i))));
    }
    let handles = each(
        || {
            let e = global::<CurvesDraft>().get().0;
            // 自由繪製的取樣不畫控制點。
            if e.is_freehand() { Vec::new() } else { e.points().iter().enumerate().map(|(i, p)| (i, *p)).collect::<Vec<_>>() }
        },
        |h: &(usize, (f64, f64))| h.0,
        |item: ReadSignal<(usize, (f64, f64))>, _| {
            let selected = move || global::<CurvesDraft>().get().0.selected() == Some(item.get().0);
            view()
                .absolute()
                .w(px(CURVE_HANDLE * 2.0))
                .h(px(CURVE_HANDLE * 2.0))
                .left(move || px(item.get().1.0 as f32 * CURVE_SIZE as f32 - CURVE_HANDLE))
                .top(move || px((1.0 - item.get().1.1) as f32 * CURVE_SIZE as f32 - CURVE_HANDLE))
                .border_1()
                .border_color(rgb(TEXT()))
                .bg(move || rgb(if selected() { TEXT() } else { BG() }))
                .pointer_events(nsh_core::PointerEvents::None)
        },
    );
    let graph = view()
        .relative()
        .w(px(CURVE_SIZE as f32))
        .h(px(CURVE_SIZE as f32))
        .test_id("curve-graph")
        .child(canvas(curve_picture).w_full().h_full())
        // Where the colour picked from the image falls (`gimp_curve_view_set_xpos`).
        .child(when(
            || global::<CurvesDraft>().get().0.picked().is_some(),
            || view()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(1.0))
                .left(move || px(global::<CurvesDraft>().get().0.picked().unwrap_or(0.0) as f32 * (CURVE_SIZE - 1) as f32))
                .bg(rgb(TEXT())),
        ))
        .child(handles)
        .on_touch(move |e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            let Some((x, y)) = to_unit(e) else { return };
            let pressed = matches!(e.phase, TouchPhase::Start | TouchPhase::Move);
            global::<CurvesCursor>().set(CurvesCursor(pressed.then_some((x, y))));
            match e.phase {
                TouchPhase::Start => {
                    keys.focus();
                    edit(&|d| d.press(x, y, CURVE_SIZE as f64, e.modifiers.ctrl));
                }
                TouchPhase::Move => {
                    let ctrl = e.modifiers.ctrl;
                    latest_move(move || edit(&|d| d.drag(x, y, ctrl)));
                }
                _ => {
                    flush_move();
                    edit(&|d| d.release());
                }
            }
        });
    let content = panel()
        .min_w(px(DIALOG_WIDE))
        .focusable(true)
        .element_ref(&keys)
        .on_key_down(move |e: &nsh_core::KeyEvent| {
            let key = match key_code(e).as_str() {
                "ArrowLeft" => CurveKey::Left,
                "ArrowRight" => CurveKey::Right,
                "ArrowUp" => CurveKey::Up,
                "ArrowDown" => CurveKey::Down,
                "Delete" => CurveKey::Delete,
                _ => return,
            };
            edit(&|d| {
                d.key(key, e.modifiers.shift);
            });
        })
        .child(closable_heading(|| "Curves".into(), close))
        .child(channels)
        .child(graph)
        .child(text(move || readout().unwrap_or_default()).text_color(rgb(MUTED())))
        .child({
            let mut row = view().flex_row().items_center().gap(px(GAP));
            for (label, output) in [("Input", false), ("Output", true)] {
                let point = || {
                    let e = global::<CurvesDraft>().get().0;
                    e.selected().filter(|_| !e.is_freehand()).and_then(|i| e.points().get(i).copied())
                };
                row = row.child(named_number_field(Some(label.into()), FIELD_S, move || point().map(|p| ((if output { p.1 } else { p.0 }) * 255.0).round()), Some(0.0), Some(255.0), move |v| {
                    let Some(p) = point() else { return };
                    let mut d = global::<CurvesDraft>().get();
                    let v = v / 255.0;
                    d.0.set_selected(if output { p.0 } else { v }, if output { v } else { p.1 });
                    preview_values("Curves", "gimp:curves", d.0.args());
                    global::<CurvesDraft>().set(d);
                }));
            }
            row.child(chip(|| "Freehand".into(), || global::<CurvesDraft>().get().0.is_freehand(), move || edit(&|d| d.set_freehand(!d.is_freehand()))))
        })
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(GAP))
                .child(chip(|| "Pick".into(), || false, || global::<CurvesPick>().set(CurvesPick(true))))
                .child(chip(|| "Corner".into(), move || global::<CurvesDraft>().get().0.selected_is_corner(), move || edit(&|d| d.toggle_corner())))
                .child(chip(|| "Log".into(), move || global::<CurvesDraft>().get().0.log_scale, move || edit(&|d| d.toggle_log_scale())))
                .child(chip(|| "Reset Channel".into(), || false, move || edit(&|d| d.reset_channel())))
                .child(merge_toggle(|| preview_values("Curves", "gimp:curves", global::<CurvesDraft>().get().0.args())))
                .child(chip(|| "Cancel".into(), || false, close))
                .child(primary_chip(
                    || "Apply".into(),
                    || {
                        preview_values("Curves", "gimp:curves", global::<CurvesDraft>().get().0.args());
                        session().commit_procedure_preview();
                        global::<CurvesOpen>().set(CurvesOpen(false));
                    },
                )),
        );
    preview_overlay(|| global::<CurvesOpen>().get().0 && !global::<CurvesPick>().get().0, "Curves", close, content)
}


pub(super) fn display_dialog() -> impl IntoElement {
    use gimp_engine::RenderingIntent as I;
    const INTENTS: [(&str, I); 4] = [("Perceptual", I::Perceptual), ("Relative colorimetric", I::RelativeColorimetric), ("Saturation", I::Saturation), ("Absolute colorimetric", I::AbsoluteColorimetric)];
    // One row of the four intents; `get` reads the current one, `set` changes it.
    let intents = |get: fn() -> I, set: fn(I)| {
        let mut row = radio_row();
        for (label, value) in INTENTS {
            row = row.child(radio_chip(move || label.into(), move || get() == value, move || set(value)));
        }
        row
    };
    // The soft-proofing settings are the active image's own.
    let simulate = |change: fn(&mut gimp_engine::Simulation)| {
        let mut sim = model().simulation;
        change(&mut sim);
        dispatch(Intent::SetSimulation { profile: sim.profile.map(|p| (*p).clone()), intent: sim.intent, black_point_compensation: sim.black_point_compensation });
    };
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "Display Intents".into(), || global::<DisplayOpen>().set(DisplayOpen(false))))
        .child(intents(|| display_pref(|d| d.intent), |v| set_display(|d| d.intent = v)))
        .child(check_box(|| "Black point compensation".into(), || display_pref(|d| d.bpc), || set_display(|d| d.bpc = !d.bpc)))
        .child(text(|| "Out of gamut color (R, G, B)").text_color(rgb(MUTED())))
        .child({
            let mut row = view().flex_row().gap(px(GAP));
            for i in 0..3 {
                row = row.child(number_field(FIELD_S, move || Some(display_pref(|d| d.alarm[i]) as f64), Some(0.0), Some(255.0), move |v| set_display(|d| d.alarm[i] = v.round() as u8)));
            }
            row
        })
        .child(text(|| "Soft-proofing (this image)").text_color(rgb(MUTED())))
        .child(intents(|| model().simulation.intent, move |v| {
            let mut sim = model().simulation;
            sim.intent = v;
            dispatch(Intent::SetSimulation { profile: sim.profile.map(|p| (*p).clone()), intent: sim.intent, black_point_compensation: sim.black_point_compensation });
        }))
        .child(check_box(|| "Black point compensation".into(), || model().simulation.black_point_compensation, move || simulate(|s| s.black_point_compensation = !s.black_point_compensation)));
    overlay(|| global::<DisplayOpen>().get().0, "Display Intents", || global::<DisplayOpen>().set(DisplayOpen(false)), content)
}

pub(super) fn intent_name(i: gimp_engine::RenderingIntent) -> &'static str {
    match i {
        gimp_engine::RenderingIntent::Perceptual => "Perceptual",
        gimp_engine::RenderingIntent::RelativeColorimetric => "Relative colorimetric",
        gimp_engine::RenderingIntent::Saturation => "Saturation",
        gimp_engine::RenderingIntent::AbsoluteColorimetric => "Absolute colorimetric",
    }
}

/// File > New: the rendering intent of the soft-proofing profile.
pub(super) fn sim_intent_dropdown() -> impl IntoElement {
    use gimp_engine::RenderingIntent as I;
    let entries = [I::Perceptual, I::RelativeColorimetric, I::Saturation, I::AbsoluteColorimetric]
        .into_iter()
        .map(|intent| entry(intent_name(intent), move || edit_new(|d| d.sim_intent = intent)))
        .collect();
    native_select("Rendering intent", select_trigger(FILL_W, || intent_name(draft().sim_intent).to_owned()), entries)
}

pub(super) fn convert_dialog() -> impl IntoElement {
    let edit = |f: fn(&mut ConvertDraft)| {
        let mut d = global::<ConvertDraft>().get();
        f(&mut d);
        global::<ConvertDraft>().set(d);
    };
    let target = chip(
        || global::<ConvertDraft>().get().profile.map_or("Built-in sRGB".to_owned(), |(name, _)| name),
        || true,
        || {
            pick_profile("Convert to color profile", |name, bytes| {
                let mut d = global::<ConvertDraft>().get();
                d.profile = Some((name, bytes));
                global::<ConvertDraft>().set(d);
            })
        },
    );
    let intent = |label: &'static str, value: gimp_engine::RenderingIntent| {
        radio_chip(move || label.into(), move || global::<ConvertDraft>().get().intent == value, move || {
            let mut d = global::<ConvertDraft>().get();
            d.intent = value;
            global::<ConvertDraft>().set(d);
        })
    };
    use gimp_engine::RenderingIntent as I;
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "Convert Color Profile".into(), || global::<ConvertOpen>().set(ConvertOpen(false))))
        .child(target)
        .child(
            view()
                .flex_row()
                .gap(px(GAP))
                .child(radio_row()
                    .child(intent("Perceptual", I::Perceptual))
                    .child(intent("Relative colorimetric", I::RelativeColorimetric))
                    .child(intent("Saturation", I::Saturation))
                    .child(intent("Absolute colorimetric", I::AbsoluteColorimetric))),
        )
        .child(check_box(|| "Black point compensation".into(), || global::<ConvertDraft>().get().bpc, move || edit(|d| d.bpc = !d.bpc)))
        .child(
            dialog_buttons(|| global::<ConvertOpen>().set(ConvertOpen(false)), || "Convert".into(), || {
                let d = global::<ConvertDraft>().get();
                global::<ConvertOpen>().set(ConvertOpen(false));
                dispatch(Intent::ConvertProfile { profile: d.profile.map(|(_, b)| b), intent: d.intent, black_point_compensation: d.bpc });
            }),
        );
    overlay(|| global::<ConvertOpen>().get().0, "Convert Color Profile", || global::<ConvertOpen>().set(ConvertOpen(false)), content)
}
