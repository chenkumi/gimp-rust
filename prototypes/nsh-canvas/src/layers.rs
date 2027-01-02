//! 圖層面板。

use super::*;

/// Preferences > Display 的圖層預覽大小。
pub(super) fn thumb_size() -> f32 {
    [24.0, THUMB, 52.0][pref_index("layer-preview-size", 1).min(2)]
}

/// Composites straight-alpha RGBA8 `pixels` (`w` wide) over the transparency checkerboard (`checks`: two greys), in 4-pixel cells.
pub(super) fn over_checks(pixels: &mut [u8], w: u32, checks: &[f32; 7]) {
    for (i, p) in pixels.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let at = ((x / 4 + y / 4) & 1) as usize * 3;
        let a = p[3] as f32 / 255.0;
        for (k, c) in p[..3].iter_mut().enumerate() {
            *c = (*c as f32 * a + checks[at + k] * 255.0 * (1.0 - a)).round() as u8;
        }
        p[3] = 255;
    }
}

/// The layer's thumbnail (the whole layer scaled to fit a square), cached until the document changes.
pub(super) fn thumbnail(layer: &LayerRow) -> (ImageSrc, f32, f32) {
    let scale = thumb_size() / layer.size.w.max(layer.size.h).max(1) as f32;
    let (w, h) = (((layer.size.w as f32 * scale).round() as u32).max(1), ((layer.size.h as f32 * scale).round() as u32).max(1));
    // The thumbnail shows transparency as the canvas does, so a change of the checkerboard redraws it too.
    let checks = global::<Checks>().get();
    let custom = global::<CheckColors>().get().0;
    let revision = model().revision.wrapping_mul(64).wrapping_add((checks.0 * 4 + checks.1 + pref_index("layer-preview-size", 1) * 64) as u64).wrapping_add(((custom[0] ^ custom[1].rotate_left(8)) as u64) << 32);
    let revision = (session().id(), revision);
    let src = THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        if t.0 != revision {
            *t = (revision, HashMap::new());
        }
        t.1.entry(layer.id.0)
            .or_insert_with(|| {
                let mut pixels = session().layer_preview(layer.id, w, h).unwrap_or_else(|_| vec![0; (w * h * 4) as usize]);
                over_checks(&mut pixels, w, &renderer::checks_of(checks.0, 0, check_rgb(custom)));
                ImageSrc::rgba(w, h, pixels)
            })
            .clone()
    });
    (src, w as f32, h as f32)
}

/// The mask chip of a layer row: the mask itself, in grey.
pub(super) fn mask_thumbnail(layer: &LayerRow) -> (ImageSrc, f32, f32) {
    let scale = thumb_size() / layer.size.w.max(layer.size.h).max(1) as f32;
    let (w, h) = (((layer.size.w as f32 * scale).round() as u32).max(1), ((layer.size.h as f32 * scale).round() as u32).max(1));
    let revision = (session().id(), model().revision);
    let src = MASK_THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        if t.0 != revision {
            *t = (revision, HashMap::new());
        }
        t.1.entry(layer.id.0).or_insert_with(|| ImageSrc::rgba(w, h, session().mask_preview(layer.id, w, h).unwrap_or_else(|_| vec![0; (w * h * 4) as usize]))).clone()
    });
    (src, w as f32, h as f32)
}

/// The three fixed rotations of the Transform submenus.
pub(super) fn rotations(make: fn(gimp_engine::Rotation) -> Intent) -> Vec<Entry> {
    vec![
        intent_entry("Rotate 90° clockwise", make(gimp_engine::Rotation::Cw90)),
        intent_entry("Rotate 90° counter-clockwise", make(gimp_engine::Rotation::Ccw90)),
        intent_entry("Rotate 180°", make(gimp_engine::Rotation::Half)),
    ]
}

/// The Layer menu, also the menu of a secondary click on a row of the Layers panel.
/// Layer > Mask > Add layer mask: GIMP's "Initialize layer mask to" choices and "Invert mask".
pub(super) fn add_mask_entries() -> Vec<Entry> {
    use gimp_engine::command::MaskInit;
    fn add(label: &str, init: MaskInit) -> Entry {
        entry(label, move || dispatch(Intent::AddLayerMask(init, global::<InvertMask>().get_untracked().0)))
    }
    let mut entries = vec![
        add("White (full opacity)", MaskInit::White),
        add("Black (full transparency)", MaskInit::Black),
        add("Selection", MaskInit::FromSelection),
        add("Alpha channel", MaskInit::FromLayerAlpha),
        add("Transfer alpha channel", MaskInit::AlphaTransfer),
        add("Grayscale copy of layer", MaskInit::GrayCopy),
    ];
    // Menus are built once, so the channel is the one selected in the Channels dock (GIMP's default in its dialog),
    // else the first one.
    entries.push(entry("Selected channel", || {
        let channels = model().channels;
        if let Some(c) = channels.iter().find(|c| c.active).or(channels.first()) {
            dispatch(Intent::AddLayerMask(MaskInit::Channel(c.id), global::<InvertMask>().get_untracked().0));
        }
    }));
    entries.push(Entry::Sep);
    entries.push(check_entry("Invert mask", || global::<InvertMask>().get().0, || global::<InvertMask>().set(InvertMask(!global::<InvertMask>().get_untracked().0))));
    entries
}

/// The "Invert mask" check of the add-mask menu, kept as last used.
#[derive(Clone, Default, PartialEq)]
pub(super) struct InvertMask(pub(super) bool);

/// The filters an adjustment layer can carry: the point operations with a dialog of their own, and Invert.
fn adjustment_entries() -> Vec<Entry> {
    [
        ("Brightness-Contrast", "gimp:brightness-contrast"),
        ("Brightness-Contrast (Photoshop)", "gimp:psd-brightness-contrast"),
        ("Levels", "gimp:levels"),
        ("Curves", "gimp:curves"),
        ("Exposure", "gimp:exposure"),
        ("Exposure (Photoshop)", "gimp:psd-exposure"),
        ("Hue-Saturation", "gimp:hue-saturation"),
        ("Color Balance", "gimp:color-balance"),
        ("Colorize", "gimp:colorize"),
        ("Posterize", "gimp:posterize"),
        ("Threshold", "gimp:threshold"),
        ("Invert", "gimp:invert"),
        ("Black and White (Photoshop)", "gimp:psd-black-white"),
    ]
    .into_iter()
    .map(|(label, proc)| {
        entry(label, move || {
            if let Some((layer, effect)) = session().new_adjustment_layer(proc)
                && editable_effect(proc)
            {
                edit_effect(layer, effect, proc);
            }
        })
    })
    .collect()
}

pub(super) fn layer_menu_entries() -> Vec<Entry> {
    let layer_field = |get: fn(&LayerBoundsDraft) -> f64, set: fn(&mut LayerBoundsDraft, f64)| -> (Rc<dyn Fn() -> f64>, Rc<dyn Fn(f64)>) {
        (
            Rc::new(move || get(&global::<LayerBoundsDraft>().get())),
            Rc::new(move |v| {
                let mut d = global::<LayerBoundsDraft>().get();
                set(&mut d, v);
                global::<LayerBoundsDraft>().set(d);
            }),
        )
    };
    let (get_lw, set_lw) = layer_field(|d| layer_bounds_size(d).0 as f64, |d, v| d.w = Some(v));
    let (get_lh, set_lh) = layer_field(|d| layer_bounds_size(d).1 as f64, |d, v| d.h = Some(v));
    let (get_lox, set_lox) = layer_field(|d| d.ox, |d, v| d.ox = v.round());
    let (get_loy, set_loy) = layer_field(|d| d.oy, |d, v| d.oy = v.round());
    needs_doc(vec![
        intent_entry("New layer", Intent::AddLayer),
        entry("New layer…", || {
            global::<NewLayerDraft>().set(NewLayerDraft::reopened());
            global::<NewLayerOpen>().set(NewLayerOpen(true));
        }),
        intent_entry("New from visible", Intent::NewFromVisible),
        intent_entry("New layer group", Intent::AddLayerGroup),
        Entry::Sub("New adjustment layer".into(), adjustment_entries()),
        entry("Duplicate layer", || {
            if let Some(l) = active_layer() {
                dispatch(Intent::DuplicateLayer(l.id));
            }
        }),
        entry("Delete layer", || {
            if let Some(l) = active_layer() {
                dispatch(Intent::RemoveLayer(l.id));
            }
        }),
        ask_name(Naming::Layer),
        Entry::Sep,
        intent_entry("Merge down", Intent::MergeDown),
        intent_entry("Merge layer group", Intent::MergeGroup),
        intent_entry("Rasterize", Intent::Rasterize),
        intent_entry("Revert Rasterize", Intent::RevertRasterize),
        intent_entry("Reload linked layer", Intent::ReloadLinkLayer),
        Entry::Sep,
        Entry::Sub(
            "Stack".into(),
            vec![
                intent_entry("Raise layer", Intent::RaiseLayer),
                intent_entry("Lower layer", Intent::LowerLayer),
                intent_entry("Layer to top", Intent::LayerToTop),
                intent_entry("Layer to bottom", Intent::LayerToBottom),
                entry("Reverse layer order", || run_script(Script::ReverseLayerOrder)),
                Entry::Sep,
                intent_entry("Select previous layer", Intent::SelectAdjacentLayer(app_core::LayerStep::Previous)),
                intent_entry("Select next layer", Intent::SelectAdjacentLayer(app_core::LayerStep::Next)),
                intent_entry("Select top layer", Intent::SelectAdjacentLayer(app_core::LayerStep::Top)),
                intent_entry("Select bottom layer", Intent::SelectAdjacentLayer(app_core::LayerStep::Bottom)),
            ],
        ),
        Entry::Sub(
            "Mask".into(),
            {
                use app_core::MaskFlag;
                
                let flag = |label: &str, f: fn(&app_core::LayerRow) -> bool, flag: MaskFlag| check_entry(label, move || active_layer().is_some_and(|l| f(&l)), move || dispatch(Intent::ToggleMask(flag)));
                vec![
                    Entry::Sub("Add layer mask".into(), add_mask_entries()),
                    intent_entry("Apply layer mask", Intent::ApplyLayerMask),
                    intent_entry("Delete layer mask", Intent::DeleteLayerMask),
                    entry("Mask from path…", || {
                        // 已經跟著路徑的遮罩帶出目前的羽化值;一般遮罩要先刪除。
                        if let Some(l) = active_layer().filter(|l| !l.has_mask || l.vector_mask.is_some()) {
                            global::<PathMaskDraft>().set(PathMaskDraft(Some(l.vector_mask.map_or(5.0, |v| v.1 as f64))));
                        }
                    }),
                    Entry::Sep,
                    flag("Show layer mask", |l| l.mask_show, MaskFlag::Show),
                    flag("Edit layer mask", |l| l.mask_edit, MaskFlag::Edit),
                    flag("Disable layer mask", |l| !l.mask_apply, MaskFlag::Disable),
                    flag("Mask shapes layer effects", |l| l.flags.mask_before_effects, MaskFlag::ShapesEffects),
                    Entry::Sep,
                    intent_entry("Mask to selection", Intent::MaskToSelection(app_core::SelectionOp::Replace)),
                    intent_entry("Add mask to selection", Intent::MaskToSelection(app_core::SelectionOp::Add)),
                    intent_entry("Subtract mask from selection", Intent::MaskToSelection(app_core::SelectionOp::Subtract)),
                    intent_entry("Intersect mask with selection", Intent::MaskToSelection(app_core::SelectionOp::Intersect)),
                ]
            },
        ),
        Entry::Sub(
            "Transparency".into(),
            vec![
                intent_entry("Add alpha channel", Intent::AddAlphaChannel),
                intent_entry("Remove alpha channel", Intent::RemoveAlphaChannel),
                Entry::Sep,
                intent_entry("Alpha to selection", Intent::AlphaToSelection(app_core::SelectionOp::Replace)),
                intent_entry("Add alpha to selection", Intent::AlphaToSelection(app_core::SelectionOp::Add)),
                intent_entry("Subtract alpha from selection", Intent::AlphaToSelection(app_core::SelectionOp::Subtract)),
                intent_entry("Intersect alpha with selection", Intent::AlphaToSelection(app_core::SelectionOp::Intersect)),
                Entry::Sep,
                color_filter("Threshold alpha", "talpha", "gimp:threshold-alpha", &[("value", "Value", 0.5, (0.0, 1.0))], vec![]),
            ],
        ),
        Entry::Sub(
            "Transform".into(),
            [
                vec![
                    intent_entry("Flip horizontally", Intent::FlipLayer { horizontal: true }),
                    intent_entry("Flip vertically", Intent::FlipLayer { horizontal: false }),
                    Entry::Sep,
                ],
                rotations(Intent::RotateLayer),
                // GIMP `tools-rotate-arbitrary`: the Rotate tool on the layer.
                vec![
                    entry("Arbitrary rotation…", || set_tool(&ToolId::new(app_core::tool::builtin::transform_tool::ROTATE))),
                    entry("Offset…", || global::<OffsetOpen>().set(OffsetOpen(Some(0)))),
                ],
            ]
            .concat(),
        ),
        Entry::Sub("Attributes".into(), vec![
        options("Layer Position", {
            let axis = |label: &'static str, y: bool| {
                Entry::Field(
                    label,
                    Rc::new(move || active_layer().map_or(0.0, |l| f64::from(if y { l.offset.y } else { l.offset.x }))),
                    Rc::new(move |v| {
                        if let Some(l) = active_layer() {
                            let mut at = l.offset;
                            if y { at.y = v.round() as i32 } else { at.x = v.round() as i32 }
                            dispatch(Intent::SetLayerPosition(l.id, at));
                        }
                    }),
                    (-262_144.0, 262_144.0),
                )
            };
            vec![axis("X", false), axis("Y", true)]
        }),
            Entry::Sub("Lock and color tag".into(), lock_entries()),
            Entry::Sub("Composite mode".into(), composite_entries()),
            Entry::Sub("Blend space".into(), space_entries(false)),
            Entry::Sub("Composite space".into(), space_entries(true)),
        ]),
        Entry::Sub("Layer Sets".into(), vec![
            ask_name(Naming::SelectLayers),
            ask_name(Naming::LayerSet),
            entry("Layer sets…", || global::<LayerSets>().set(LayerSets(Some(session().layer_set_names())))),
        ]),
        Entry::Sub("Text".into(), vec![
        entry("Text to Path", || {
            if let Some(l) = active_layer().filter(|l| l.text.is_some()) {
                dispatch(Intent::TextToPath(l.id));
            }
        }),
        entry("Text along Path", || {
            let path = model().paths.iter().find(|p| p.active).map(|p| p.id);
            if let (Some(l), Some(path)) = (active_layer().filter(|l| l.text.is_some()), path) {
                dispatch(Intent::TextAlongPath(l.id, path));
            }
        }),
        ]),
        Entry::Sep,
        options(
            "Layer Boundary Size",
            vec![
                Entry::Field("Layer width", get_lw, set_lw, (1.0, 262_144.0)),
                Entry::Field("Layer height", get_lh, set_lh, (1.0, 262_144.0)),
                Entry::Field("Offset X", get_lox, set_lox, (-262_144.0, 262_144.0)),
                Entry::Field("Offset Y", get_loy, set_loy, (-262_144.0, 262_144.0)),
                entry("Center offset", || {
                    let mut d = global::<LayerBoundsDraft>().get();
                    let (w, h) = layer_bounds_size(&d);
                    let (lw, lh) = active_layer().map_or((w, h), |l| (l.size.w as i64, l.size.h as i64));
                    (d.ox, d.oy) = (((w - lw) / 2) as f64, ((h - lh) / 2) as f64);
                    global::<LayerBoundsDraft>().set(d);
                }),
                entry("Resize layer", || {
                    let d = global::<LayerBoundsDraft>().get();
                    let (w, h) = layer_bounds_size(&d);
                    dispatch(Intent::ResizeLayer { width: w.max(1) as u32, height: h.max(1) as u32, offset_x: d.ox as i32, offset_y: d.oy as i32 });
                    global::<LayerBoundsDraft>().set(LayerBoundsDraft::default());
                }),
            ],
        ),
        intent_entry("Layer to image size", Intent::LayersToImageSize),
        intent_entry("Resize layers to selection", Intent::LayersToSelection),
        intent_entry("Crop to content", Intent::CropLayerToContent),
        options("Scale Layer", layer_scale_entries()),
    ])
}

thread_local! {
    /// Ctrl / Shift held when a layer's name was last touched: `button()` presses carry no modifiers.
    pub(super) static ROW_MODS: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
}

pub(super) fn layer_row(now: LayerRow) -> impl IntoElement {
    let (id, first) = (now.id, now.clone());
    let item = nsh_core::element::reactive::computed(move || model().layers.into_iter().find(|l| l.id == id).unwrap_or_else(|| first.clone()));
    let (_, tw, th) = if now.group { (ImageSrc::rgba(1, 1, vec![0; 4]), 0.0, 0.0) } else { thumbnail(&now) };
    // Inside the frame there is a 1 px edge: the picture is that much smaller.
    let (tw, th) = (tw.min(thumb_size() - 2.0), th.min(thumb_size() - 2.0));
    let (_, mw, mh) = if now.has_mask { mask_thumbnail(&now) } else { (ImageSrc::rgba(1, 1, vec![0; 4]), 0.0, 0.0) };
    let (mw, mh) = (mw.min(thumb_size() - 2.0), mh.min(thumb_size() - 2.0));
    let height = layer_row_h();
    // The insertion line above or below the row, or the frame around a group, while a layer is dragged over it.
    let hinted = move |place: DropPlace| global::<DropHint>().get().0 == Some((id.0, place));
    view()
        .drag_value(nsh_core::DragValue::new(id))
        .can_drop(|v: &nsh_core::DragValue| v.downcast_ref::<gimp_engine::LayerId>().is_some())
        .on_drag_over(move |e: &nsh_core::DragEvent| {
            let hint = Some((id.0, drop_place(e, item.get_untracked().group)));
            if global::<DropHint>().get_untracked().0 != hint {
                global::<DropHint>().set(DropHint(hint));
            }
        })
        .on_drag_leave(move |_: &nsh_core::DragEvent| {
            if global::<DropHint>().get_untracked().0.is_some_and(|h| h.0 == id.0) {
                global::<DropHint>().set(DropHint(None));
            }
        })
        .on_drop(move |e: &nsh_core::DragEvent| {
            global::<DropHint>().set(DropHint(None));
            if let Some(&layer) = e.value.downcast_ref::<gimp_engine::LayerId>() {
                dispatch(Intent::DropLayer { layer, target: id, place: drop_place(e, item.get_untracked().group) });
            }
        })
        // 按在內容上不交給 `Tree` 的列(那會收合群組);選圖層由下面的名稱按鈕處理。
        .on_press(|_: &nsh_core::PressEvent| {})
        .relative()
        .flex_row()
        .items_center()
        .w_full()
        .h(px(height))
        // 作用中那一列的底色由 `Tree` 畫;多選的其他列在這裡畫。
        .bg(move || if item.get().selected && !item.get().active { rgb(SELECTED()) } else { rgba(0) })
        .text_color(rgb(TEXT()))
        .child(view().w(px(4.0)).h(px(height - 8.0)).flex_none().bg(move || if item.get().flags.color_tag != 0 { rgb(color_tag(item.get().flags.color_tag)) } else { rgba(0) }))
        .child(if now.group {
            view().flex_none().text_color(rgb(MUTED())).child(icon(if now.adjustment { "adjustment" } else { "folder" }, 20.0)).into_element()
        } else {
            // The frame marks the edit target: the layer's thumbnail, or (with a mask) the mask's beside it.
            thumb_box(
                "Edit the layer",
                move || item.get().has_mask && !item.get().mask_edit && item.get().active,
                move || dispatch(Intent::SelectEditTarget { layer: item.get().id, mask: false }),
                image(move || thumbnail(&item.get()).0).w(px(tw)).h(px(th)),
            )
            .into_element()
        })
        .child(when(move || item.get().has_mask, move || {
            view()
                .flex_row()
                .flex_none()
                .items_center()
                // The mask always moves with its layer.
                .child(view().px(px(1.0)).text_color(rgb(MUTED())).child(icon("link", 14.0)))
                .child(thumb_box(
                    "Edit the layer mask",
                    move || item.get().mask_edit && item.get().active,
                    move || dispatch(Intent::SelectEditTarget { layer: item.get().id, mask: true }),
                    image(move || mask_thumbnail(&item.get()).0).w(px(mw)).h(px(mh)).opacity(if item.get_untracked().mask_apply { 1.0 } else { 0.4 }),
                ))
        }))
        .child(view().flex_1().min_w(px(0.0)).flex_row().pl(px(PANEL_GAP))
                .on_touch(|e: &nsh_core::TouchEvent| {
                    if e.phase == nsh_core::TouchPhase::Start {
                        ROW_MODS.set((e.modifiers.ctrl, e.modifiers.shift));
                    }
                })
                .child(
            button()
                .flex_1()
                .flex_row()
                .items_center()
                .gap(px(GAP))
                .min_w(px(0.0))
                .h(px(height - 2.0))
                .on_press(move || {
                    let id = item.get().id;
                    dispatch(match ROW_MODS.take() {
                        (true, _) => Intent::ToggleLayerSelected(id),
                        (_, true) => Intent::ExtendLayerSelection(id),
                        _ => Intent::SelectLayer(id),
                    })
                })
                .child(view().flex_1().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().child(raw_text(move || item.get().name).text_color(rgb(TEXT()))))
                .child(when(move || item.get().floating, || text(|| "Floating").text_color(rgb(MUTED())))),)
        )
        .child(when(move || is_locked(&item.get()), || view().px(px(PANEL_TIGHT)).text_color(rgb(MUTED())).child(icon("lock", 16.0))))
        // Folded filters still show how many there are.
        .child(when(move || !item.get().effects.is_empty() && global::<Collapsed>().get().0.contains(&id.0), move || view().px(px(PANEL_TIGHT)).child(raw_text(move || format!("fx {}", item.get().effects.len())).italic().text_color(rgb(MUTED())))))
        // 眼睛欄在列尾:`Tree` 的縮排與收合箭頭固定在最前面,放前面會隨深度錯開。
        .child(eye_cell(move || item.get().visible, height, move |shift| {
            let id = item.get_untracked().id;
            dispatch(if shift { Intent::ShowOnlyLayer(id) } else { Intent::ToggleVisible(id) })
        }))
        // 拖曳中的插入線:落在這一列的上方或下方。
        .child(when(move || hinted(DropPlace::Above), || view().absolute().left(px(0.0)).right(px(0.0)).top(px(0.0)).h(px(2.0)).bg(rgb(BTN_ON()))))
        .child(when(move || hinted(DropPlace::Below), || view().absolute().left(px(0.0)).right(px(0.0)).bottom(px(0.0)).h(px(2.0)).bg(rgb(BTN_ON()))))
        .child(when(move || hinted(DropPlace::Into), || view().absolute().top_0().left_0().right_0().bottom_0().border_2().border_color(rgb(TEXT())).pointer_events(nsh_core::PointerEvents::None)))
}

/// A square thumbnail; the accent frame around it says it is what gets edited.
pub(super) fn thumb_box(name: &'static str, editing: impl Fn() -> bool + 'static, press: impl Fn() + 'static, picture: impl IntoElement + 'static) -> impl IntoElement {
    let side = thumb_size();
    button()
        .accessibility_label(tr(name))
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(side + 4.0))
        .h(px(side + 4.0))
        .border_2()
        .border_color(move || if editing() { rgb(BTN_ON()) } else { rgba(0) })
        .on_press(press)
        .child(view().flex_row().items_center().justify_center().w(px(side)).h(px(side)).bg(rgb(BG())).border_1().border_color(rgb(BORDER())).child(picture))
}

/// The row the dragged layer is over and where it would land.
#[derive(Clone, Default, PartialEq)]
pub(super) struct DropHint(pub(super) Option<(u64, DropPlace)>);

/// The upper and lower halves drop above and below; on a group the middle third drops into it.
pub(super) fn drop_place(e: &nsh_core::DragEvent, group: bool) -> DropPlace {
    let at = e.position.y.0 / e.size.height.0.max(1.0);
    match group {
        true if (1.0 / 3.0..2.0 / 3.0).contains(&at) => DropPlace::Into,
        _ if at < 0.5 => DropPlace::Above,
        _ => DropPlace::Below,
    }
}

pub(super) fn is_locked(l: &LayerRow) -> bool {
    [LayerLock::Pixels, LayerLock::Position, LayerLock::Alpha, LayerLock::Visibility].into_iter().any(|k| k.is_set(l))
}

/// GIMP's colour tag names; the index is the `GimpColorTag` value.
pub(super) const COLOR_TAGS: [&str; 9] = ["None", "Blue", "Green", "Yellow", "Orange", "Brown", "Red", "Violet", "Gray"];

/// The Color Tag submenu of a channel or a path.
pub(super) fn tag_entries(item: gimp_engine::command::TaggedItem, current: impl Fn() -> u8 + Clone + 'static) -> Entry {
    let entries = COLOR_TAGS.iter().enumerate().map(|(i, label)| {
        let current = current.clone();
        check_entry(label, move || current() == i as u8, move || dispatch(Intent::SetItemColorTag(item, i as u8)))
    });
    Entry::Sub("Color Tag".into(), entries.collect())
}

/// The active layer's locks and colour tag (the layers panel's lock button and Layer > Lock / Color Tag).
/// The layer's composite mode (`GimpLayerCompositeMode`).
pub(super) fn composite_entries() -> Vec<Entry> {
    // "Auto" is the mode's default: Union for Normal, Clip to backdrop for the others.
    [("Auto", false, false, false), ("Union", false, false, true), ("Clip to backdrop", true, false, false), ("Clip to layer", false, true, false), ("Intersection", true, true, false)]
        .into_iter()
        .map(|(name, backdrop, own, union)| {
            check_entry(name, move || active_layer().is_some_and(|l| (l.flags.clip_to_backdrop, l.flags.clip_to_layer) == (backdrop, own) && (backdrop || own || l.flags.union == union)), move || {
                if let Some(l) = active_layer() {
                    dispatch(Intent::SetCompositeMode(l.id, backdrop, own, union));
                }
            })
        })
        .collect()
}

/// The layer's blend or composite space (`GimpLayerColorSpace`; "Auto" is the mode's default).
pub(super) fn space_entries(composite: bool) -> Vec<Entry> {
    use gimp_engine::BlendSpace;
    [("Auto", None), ("RGB (linear)", Some(BlendSpace::Linear)), ("RGB (perceptual)", Some(BlendSpace::Perceptual))]
        .into_iter()
        .map(|(name, space)| {
            check_entry(name, move || active_layer().is_some_and(|l| if composite { l.flags.composite_space == space } else { l.flags.blend_space == space }), move || {
                if let Some(l) = active_layer() {
                    dispatch(Intent::SetLayerSpace(l.id, composite, space));
                }
            })
        })
        .collect()
}

pub(super) fn lock_entries() -> Vec<Entry> {
    let lock = |label: &str, kind: LayerLock| {
        check_entry(label, move || active_layer().is_some_and(|l| kind.is_set(&l)), move || {
            if let Some(l) = active_layer() {
                dispatch(Intent::ToggleLock(l.id, kind));
            }
        })
    };
    let tags = COLOR_TAGS.iter().enumerate().map(|(i, label)| {
        check_entry(label, move || active_layer().is_some_and(|l| l.flags.color_tag == i as u8), move || {
            if let Some(l) = active_layer() {
                dispatch(Intent::SetColorTag(l.id, i as u8));
            }
        })
    });
    vec![
        lock("Lock pixels", LayerLock::Pixels),
        lock("Lock position and size", LayerLock::Position),
        lock("Lock alpha channel", LayerLock::Alpha),
        lock("Lock visibility", LayerLock::Visibility),
        Entry::Sep,
        Entry::Sub("Color tag".into(), tags.collect()),
    ]
}

/// One step up (`1`, applied later) or down the stack.
pub(super) fn move_effect(layer: gimp_engine::LayerId, effect: gimp_engine::EffectId, by: isize) {
    let Some(l) = model().layers.into_iter().find(|l| l.id == layer) else { return };
    let Some(at) = l.effects.iter().position(|e| e.id == effect) else { return };
    let to = at.saturating_add_signed(by).min(l.effects.len() - 1);
    if to != at {
        dispatch(Intent::MoveEffect(layer, effect, to));
    }
}

/// The filter whose mode, opacity and order are shown under it (layer id, filter id).
#[derive(Clone, Default, PartialEq)]
pub(super) struct PickedEffect(pub(super) Option<(u64, gimp_engine::EffectId)>);

/// 圖層面板的樹(`nsh-ui` 的 `Tree`):圖層之下先放它的濾鏡(最後套用的在上),再放子圖層。
/// 列的鍵是 `L{圖層}` 與 `E{圖層}:{濾鏡}`。
fn layer_items(rows: &[LayerRow], labels: &impl Fn(&str) -> String) -> Vec<nsh_ui::TreeItem> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let row = &rows[i];
        let end = i + 1 + rows[i + 1..].iter().take_while(|r| r.depth > row.depth).count();
        let mut item = nsh_ui::TreeItem::new(format!("L{}", row.id.0), row.name.clone());
        for effect in row.effects.iter().rev() {
            item = item.child(nsh_ui::TreeItem::new(format!("E{}:{}", row.id.0, effect.id.0), labels(&effect.procedure.to_string())));
        }
        for child in layer_items(&rows[i + 1..end], labels) {
            item = item.child(child);
        }
        out.push(item);
        i = end;
    }
    out
}

/// 一列的內容。建立時不追蹤任何 signal:列會沿用,裡面各自跟著狀態更新。
fn tree_content(key: &str) -> AnyElement {
    let rows = model().layers;
    let find = |id: &str| id.parse::<u64>().ok().and_then(|id| rows.iter().find(|l| l.id.0 == id));
    if let Some(row) = key.strip_prefix('L').and_then(find) {
        let row = row.clone();
        // 右鍵:該列的圖層成為作用中,再開 Layer 選單(GIMP 的圖層彈出選單)。
        let id = row.id;
        let menu = nsh_ui::context_menu()
            .content_style(|s| s.min_w(px(MENU_MIN_W)))
            .on_open_change(move |e: &nsh_ui::ContextMenuEvents| {
                if let nsh_ui::ContextMenuEvents::OpenChange(true, _) = e
                    && !model().layers.iter().any(|l| l.id == id && l.active)
                {
                    dispatch(Intent::SelectLayer(id));
                }
            })
            .trigger(layer_row(row))
            .children(menu_rows(layer_menu_entries()));
        return view().flex_1().min_w(px(0.0)).flex_col().child(menu).into_element();
    }
    if let Some((layer, effect)) = key.strip_prefix('E').and_then(|k| k.split_once(':'))
        && let Some(row) = find(layer)
        && let Some(info) = row.effects.iter().find(|e| e.id.0.to_string() == effect)
    {
        return view().flex_1().min_w(px(0.0)).flex_col().child(effect_row(row.id, info.clone(), row.group)).into_element();
    }
    view().into_element()
}

thread_local! {
    /// 剛被 `Tree` 選到的列。按收合箭頭時 `Tree` 先報選取、再報展開,後者把它清掉:箭頭不改作用中圖層。
    static ROW_PICKED: std::cell::RefCell<Option<SharedString>> = const { std::cell::RefCell::new(None) };
}

/// 輔助工具啟動一列(指標按下由列內容處理):圖層列成為作用中。
fn pick_row() {
    let Some(key) = ROW_PICKED.take() else { return };
    if let Some(l) = key.strip_prefix('L').and_then(|id| model().layers.into_iter().find(|l| l.id.0.to_string() == id && !l.active)) {
        dispatch(Intent::SelectLayer(l.id));
    }
}

pub(super) fn layer_tree() -> impl IntoElement {
    use gimp_engine::Engine;
    let items = move || {
        if no_document() {
            return Vec::new();
        }
        let procedures = session().engine().procedures();
        layer_items(&model().layers, &|name| procedures.iter().find(|p| p.name == name).map_or_else(|| name.to_owned(), |p| p.label.clone()))
    };
    let folds = |l: &LayerRow| l.group || !l.effects.is_empty();
    nsh_ui::tree()
        .size(nsh_ui::Size::Sm)
        .app_class(Some("flex-1 min-h-11".into()))
        // 列高跟著內容(圖層列高、展開的濾鏡設定)。
        // 列貼齊面板兩側、彼此相接,底色不用圓角。
        .item_class(Some("h-auto rounded-none".into()))
        .accessibility_label(tr("Layers"))
        .items(items)
        .expanded(move || {
            let collapsed = global::<Collapsed>().get().0;
            Some(model().layers.iter().filter(|l| folds(l) && !collapsed.contains(&l.id.0)).map(|l| SharedString::from(format!("L{}", l.id.0))).collect())
        })
        .on_expanded_change(move |open: &Vec<SharedString>| {
            ROW_PICKED.take();
            let closed = model().layers.iter().filter(|l| folds(l) && !open.iter().any(|k| **k == *format!("L{}", l.id.0))).map(|l| l.id.0).collect();
            global::<Collapsed>().set(Collapsed(closed));
        })
        // 底色跟著作用中圖層。
        .selected(|| active_layer().map(|l| SharedString::from(format!("L{}", l.id.0))))
        .on_selected_change(|key: &SharedString| {
            ROW_PICKED.set(Some(key.clone()));
            spawn_detached(async { pick_row() });
        })
        .render_item(|entry: &nsh_ui::TreeEntry| nsh_core::element::reactive::untracked(|| tree_content(&entry.id)))
}

pub(super) fn layer_row_h() -> f32 {
    (thumb_size() + 12.0).max(LAYER_ROW_H)
}

/// The eye column, fixed at the right edge whatever the depth.
pub(super) fn eye_cell(shown: impl Fn() -> bool + Clone + 'static, height: f32, press: impl Fn(bool) + 'static) -> impl IntoElement {
    let off = shown.clone();
    view()
        .flex_row()
        .flex_none()
        .h(px(height))
        .child(view().w(px(1.0)).h(px(height)).bg(rgb(BORDER())))
        .child(
            // A plain view: the base button does not pass the press's modifier keys on.
            view()
                .role(nsh_core::AccessibilityRole::Button)
                .label(tr("Show or hide"))
                .flex_row()
                .items_center()
                .justify_center()
                .w(px(PANEL_H))
                .h(px(height))
                .text_color(rgb(MUTED()))
                .hover(|s| s.bg(rgb(HOVER())))
                .on_press(move |e: &nsh_core::PressEvent| press(e.modifiers.shift))
                .child(when(move || shown(), || icon("eye", 18.0)))
                .child(when(move || !off(), || icon("eye-off", 18.0))),
        )
}

/// A non-destructive filter under its layer: eye, name (press for mode, opacity and order), edit, delete.
pub(super) fn effect_row(layer: gimp_engine::LayerId, effect: gimp_engine::EffectInfo, group: bool) -> impl IntoElement {
    use gimp_engine::Engine;
    let id = effect.id;
    let now = nsh_core::element::reactive::computed(move || model().layers.into_iter().find(|l| l.id == layer).and_then(|l| l.effects.into_iter().find(|e| e.id == id)));
    let enabled = move || now.get().is_some_and(|e| e.enabled);
    let procedure = effect.procedure.to_string();
    let (editable, proc): (bool, Rc<str>) = (editable_effect(&procedure), Rc::from(&*procedure));
    let label = session().engine().procedures().into_iter().find(|p| p.name == procedure).map_or(procedure, |p| p.label);
    let small = |name: &'static str, glyph: &'static str, press: Box<dyn Fn()>| {
        button()
            .accessibility_label(name)
            .tooltip(hint(move || name.into()))
            .flex_row()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(PANEL_H))
            .h(px(PANEL_H))
            .text_color(rgb(MUTED()))
            .hover(|s| s.bg(rgb(HOVER())))
            .on_press(move || press())
            .child(icon(glyph, 16.0))
    };
    let mut row = view()
        .flex_row()
        .items_center()
        .w_full()
        .h(px(PANEL_H))
        .child(view().flex_none().px(px(PANEL_TIGHT)).child(raw_text(|| "fx".to_owned()).italic().text_color(rgb(MUTED()))))
        .child(
            button()
                .flex_1()
                .min_w(px(0.0))
                .h(px(PANEL_H))
                .flex_row()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .on_press(move || {
                    if !active_layer().is_some_and(|l| l.id == layer) {
                        dispatch(Intent::SelectLayer(layer));
                    }
                    let now = Some((layer.0, id));
                    let picked = global::<PickedEffect>().get_untracked().0;
                    global::<PickedEffect>().set(PickedEffect(if picked == now { None } else { now }));
                })
                .child(text(move || label.clone()).text_color(move || rgb(if enabled() { TEXT() } else { MUTED() }))),
        );
    if editable {
        row = row.child(small("Edit filter", "pencil", Box::new(move || edit_effect(layer, id, &proc))));
    }
    let row = row.child(small("Delete filter", "trash", Box::new(move || dispatch(Intent::RemoveEffect(layer, id))))).child(eye_cell(enabled, PANEL_H, move |_| {
        dispatch(Intent::ShowEffect(layer, id, !enabled()));
    }));
    view()
        .on_press(|_: &nsh_core::PressEvent| {})
        .flex_col()
        .w_full()
        .child(row)
        .child(when(move || global::<PickedEffect>().get().0 == Some((layer.0, id)), move || effect_controls(layer, group, id)))
}

/// Order, mode, opacity and merging, under the picked filter.
pub(super) fn effect_controls(layer: gimp_engine::LayerId, group: bool, effect: gimp_engine::EffectId) -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(PANEL_TIGHT))
        .py(px(PANEL_TIGHT))
        .px(px(PANEL_PAD))
        .child(effect_blend(layer, effect))
        .child(view().flex_row().justify_end().child(if group {
            view().into_element()
        } else {
            chip(|| "Merge filters".into(), || false, move || dispatch(Intent::MergeEffects(layer))).into_element()
        }))
}

/// A filter's blend mode ("Replace" is GIMP's default for filters) and opacity in percent.
pub(super) fn effect_blend(layer: gimp_engine::LayerId, effect: gimp_engine::EffectId) -> impl IntoElement {
    let current = move || {
        model().layers.into_iter().find(|l| l.id == layer).and_then(|l| l.effects.iter().find(|e| e.id == effect).map(|e| (e.opacity, e.mode))).unwrap_or((1.0, None))
    };
    let modes = move || std::iter::once((None, "Replace")).chain(gimp_engine::BlendMode::LIST.into_iter().map(|(m, n)| (Some(m), n)));
    let entries = modes().map(|(mode, name)| entry(name, move || dispatch(Intent::SetEffectBlend(layer, effect, current().0, mode)))).collect();
    let mode_name = move || modes().find(|(m, _)| *m == current().1).map_or("Replace", |(_, n)| n).to_owned();
    let select = native_select("Filter mode", SelectWidth::Fill, mode_name, entries);
    // 兩行:一行放不下(模式下拉會只剩一個字)。
    let order_and_mode = view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        // 堆疊由下往上套用,清單由上往下顯示:「上移」= 往後套用。
        .child(flat_button("chevron-up", "Move filter up", || true, move || move_effect(layer, effect, 1)))
        .child(flat_button("chevron", "Move filter down", || true, move || move_effect(layer, effect, -1)))
        .child(view().flex_1().min_w(px(0.0)).flex_col().child(select));
    let opacity = view()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(GAP))
        .child(text(|| "Opacity").text_color(rgb(MUTED())))
        .child(named_number_field_h(
            None,
            FIELD_S,
            PANEL_H,
            move || Some((current().0 as f64 * 100.0).round()),
            Some(0.0),
            Some(100.0),
            move |v| dispatch(Intent::SetEffectBlend(layer, effect, (v / 100.0) as f32, current().1)),
        ))
        .child(text(|| "%").text_color(rgb(MUTED())));
    view().flex_col().gap(px(GAP)).child(order_and_mode).child(opacity)
}

/// Every layer mode. "Pass through" only works on a layer group (the engine refuses it for anything else).
pub(super) fn blends() -> impl Iterator<Item = (gimp_engine::BlendMode, &'static str)> {
    gimp_engine::BlendMode::LIST.into_iter().chain([(gimp_engine::BlendMode::PassThrough, "Pass through")])
}

pub(super) const LAYER_ROW_MIN: f32 = 44.0;
/// The Layers section: header, padding, blend row, three layer rows, buttons and the gaps between. The panels below
/// it scroll in what is left, so they cannot squeeze the list away.
pub(super) const LAYERS_MIN: f32 = 2.0 * PAD + 4.0 * FIELD_H + 3.0 * LAYER_ROW_MIN + 2.0 * GAP;
/// The floor of the tool panel above (tabs and a few options; it scrolls).
pub(super) const TOOL_PANEL_MIN: f32 = 6.0 * FIELD_H;

/// Blend mode and opacity of the active layer, the scrolling layer list, and the layer buttons that stay at the bottom.
pub(super) fn layers_panel() -> impl IntoElement {
    let has_layer = || active_layer().is_some();
    let blend_name = || {
        let mode = active_layer().map(|l| l.blend);
        blends().chain(gimp_engine::BlendMode::LEGACY).find(|(m, _)| Some(*m) == mode).map_or("Normal", |(_, n)| n).to_owned()
    };
    let entries = blends()
        .map(|(mode, name)| {
            entry(name, move || {
                if let Some(l) = active_layer() {
                    dispatch(Intent::SetBlend(l.id, mode));
                }
            })
        })
        .chain([Entry::Sub(
            "Legacy".into(),
            gimp_engine::BlendMode::LEGACY
                .into_iter()
                .map(|(mode, name)| {
                    entry(name, move || {
                        if let Some(l) = active_layer() {
                            dispatch(Intent::SetBlend(l.id, mode));
                        }
                    })
                })
                .collect(),
        )])
        .collect();
    // 有 Legacy 子選單,`select` 做不到,所以是按鈕開選單。
    let blend = native_dropdown(
        nsh_ui::button()
            .variant(nsh_ui::ButtonVariant::Outline)
            .size(nsh_ui::Size::Sm)
            .icon_end(nsh_ui::IconName::ChevronDown)
            .accessibility_label("Layer mode")
            .app_class(Some("w-full justify-between".into()))
            // "… (legacy)" names are longer than the box.
            .child(view().flex_1().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().child(text(move || blend_name()))),
        entries,
    );
    let opacity = view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .child(text(|| "Opacity").text_color(rgb(MUTED())))
        .child(
            named_number_field_h(Some("Opacity".into()), PANEL_NUM_W - PANEL_GROUP_GAP, PANEL_H, || Some(active_layer().map_or(100.0, |l| (l.opacity * 100.0).round() as f64)), Some(0.0), Some(100.0), |v| {
                if let Some(l) = active_layer() {
                    dispatch(Intent::SetOpacity(l.id, (v / 100.0) as f32));
                }
            }),
        )
        .child(text(|| "%").text_color(rgb(MUTED())));
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.0))
        .child(view().flex_row().flex_wrap().items_center().gap(px(PANEL_GAP)).px(px(PANEL_PAD)).py(px(PANEL_GAP)).border_b_1().border_color(rgb(BORDER())).child(view().flex_1().min_w(px(BLEND_MIN_W)).flex_col().child(blend)).child(opacity))
        // One layer row stays visible however little room the panel has.
        .child(layer_tree())
        .child(
            view()
                .flex_row()
                .flex_none()
                .justify_end()
                .gap(px(PANEL_TIGHT))
                .px(px(PANEL_PAD))
                .py(px(PANEL_TIGHT))
                .border_t_1()
                .border_color(rgb(BORDER()))
                .child(flat_button("plus", "Add a layer", || true, || dispatch(Intent::AddLayer)))
                .child(flat_button("folder", "Add a layer group", || true, || dispatch(Intent::AddLayerGroup)))
                .child(native_dropdown(
                    button().accessibility_label("Lock and color tag").tooltip(hint(|| "Lock and color tag".into())).w(px(PANEL_H)).h(px(PANEL_H)).flex_row().items_center().justify_center().text_color(rgb(TEXT())).hover(|s| s.bg(rgb(HOVER()))).child(icon("lock", 16.0)),
                    needs_doc(lock_entries()),
                ))
                .child(flat_button("pencil", "Rename the layer", has_layer, || open_name(Naming::Layer)))
                .child(flat_button("duplicate", "Duplicate the layer", has_layer, || {
                    if let Some(l) = active_layer() {
                        dispatch(Intent::DuplicateLayer(l.id));
                    }
                }))
                .child(flat_button("trash", "Delete the layer", has_layer, || {
                    if let Some(l) = active_layer() {
                        dispatch(Intent::RemoveLayer(l.id));
                    }
                })),
        )
}

/// A 28 px icon button without a frame, for the layers panel.
pub(super) fn flat_button(glyph: &'static str, name: &'static str, enabled: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    view().flex_none().tooltip(hint(move || name.into())).child(
        nsh_ui::button()
            .variant(nsh_ui::ButtonVariant::Ghost)
            .size(nsh_ui::Size::Sm)
            .icon_only(true)
            .accessibility_label(tr(name))
            .disabled(move || !enabled())
            .on_press(move |_: &_| press())
            .child(icon(glyph, 16.0)),
    )
}
