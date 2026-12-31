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
    let offset_field = |label: &'static str, y: bool| {
        Entry::Field(
            label,
            Rc::new(move || {
                let d = global::<OffsetDraft>().get();
                if y { d.y } else { d.x }
            }),
            Rc::new(move |v| {
                let mut d = global::<OffsetDraft>().get();
                if y { d.y = v.round() } else { d.x = v.round() }
                global::<OffsetDraft>().set(d);
            }),
            (-262_144.0, 262_144.0),
        )
    };
    let offset_entry = |label: &str, edge: app_core::OffsetEdge| {
        entry(label, move || {
            let d = global::<OffsetDraft>().get();
            dispatch(Intent::OffsetLayer { x: d.x as i32, y: d.y as i32, edge });
        })
    };
    // `gimpoffsettool.c`: half of the drawable's width and / or height.
    let offset_half = |label: &str, x: bool, y: bool| {
        entry(label, move || {
            if let Some(l) = active_layer() {
                let mut d = global::<OffsetDraft>().get();
                if x { d.x = f64::from(l.size.w / 2) }
                if y { d.y = f64::from(l.size.h / 2) }
                global::<OffsetDraft>().set(d);
            }
        })
    };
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
        ask_name(Naming::Layer),
        Entry::Sub("Layer position".into(), {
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
        ask_name(Naming::SelectLayers),
        // 面板的列本來就是攤平的(群組內的圖層也各佔一列);到頂 / 到底就停住。
        entry("Select previous layer", || select_layer_at(|i, _| i.saturating_sub(1))),
        entry("Select next layer", || select_layer_at(|i, n| (i + 1).min(n - 1))),
        ask_name(Naming::LayerSet),
        entry("Layer sets…", || global::<LayerSets>().set(LayerSets(Some(session().layer_set_names())))),
        Entry::Sub("Lock and color tag".into(), lock_entries()),
        Entry::Sub("Composite mode".into(), composite_entries()),
        Entry::Sub("Blend space".into(), space_entries(false)),
        Entry::Sub("Composite space".into(), space_entries(true)),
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
        intent_entry("Merge down", Intent::MergeDown),
        intent_entry("Merge layer group", Intent::MergeGroup),
        Entry::Sep,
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
                vec![entry("Arbitrary rotation…", || set_tool(&ToolId::new(app_core::tool::builtin::transform_tool::ROTATE)))],
            ]
            .concat(),
        ),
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
        intent_entry("Layer to image size", Intent::LayersToImageSize),
        intent_entry("Rasterize", Intent::Rasterize),
        intent_entry("Revert Rasterize", Intent::RevertRasterize),
        intent_entry("Reload linked layer", Intent::ReloadLinkLayer),
        intent_entry("Resize layers to selection", Intent::LayersToSelection),
        intent_entry("Crop to content", Intent::CropLayerToContent),
        Entry::Sub("Scale layer".into(), layer_scale_entries()),
        Entry::Sub(
            "Layer boundary size".into(),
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
        Entry::Sep,
        entry("Offset…", || global::<OffsetOpen>().set(OffsetOpen(Some(0)))),
        offset_field("Offset X", false),
        offset_field("Offset Y", true),
        offset_half("By width/2, height/2", true, true),
        offset_half("By width/2", true, false),
        offset_half("By height/2", false, true),
        offset_entry("Offset, wrap around", app_core::OffsetEdge::Wrap),
        offset_entry("Offset, fill with background", app_core::OffsetEdge::Background),
        offset_entry("Offset, make transparent", app_core::OffsetEdge::Transparent),
    ])
}

thread_local! {
    /// Ctrl / Shift held when a layer's name was last touched: `button()` presses carry no modifiers.
    pub(super) static ROW_MODS: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
}

pub(super) fn layer_row(node: ReadSignal<TreeNode>) -> impl IntoElement {
    let item = nsh_core::element::reactive::computed(move || node.get().layer);
    let TreeNode { guides, expandable, .. } = node.get_untracked();
    let now = item.get_untracked();
    let (_, tw, th) = if now.group { (ImageSrc::rgba(1, 1, vec![0; 4]), 0.0, 0.0) } else { thumbnail(&now) };
    // Inside the frame there is a 1 px edge: the picture is that much smaller.
    let (tw, th) = (tw.min(thumb_size() - 2.0), th.min(thumb_size() - 2.0));
    let (_, mw, mh) = if now.has_mask { mask_thumbnail(&now) } else { (ImageSrc::rgba(1, 1, vec![0; 4]), 0.0, 0.0) };
    let (mw, mh) = (mw.min(thumb_size() - 2.0), mh.min(thumb_size() - 2.0));
    let height = layer_row_h();
    let id = now.id;
    // The insertion line above or below the row, or the frame around a group, while a layer is dragged over it.
    let hinted = move |place: DropPlace| global::<DropHint>().get().0 == Some((id.0, place));
    let row = view()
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
        .relative()
        .flex_row()
        .items_center()
        .h(px(height))
        .border_t_1()
        .border_color(rgb(BORDER()))
        .bg(move || rgb(if item.get().selected { SELECTED() } else { PANEL() }))
        .text_color(rgb(TEXT()))
        .child(eye_cell(move || item.get().visible, height, move |shift| {
            let id = item.get_untracked().id;
            dispatch(if shift { Intent::ShowOnlyLayer(id) } else { Intent::ToggleVisible(id) })
        }))
        // The colour tag sits between the eye column and the tree.
        .child(view().w(px(4.0)).h(px(height - 8.0)).flex_none().bg(move || rgb(if item.get().flags.color_tag != 0 { color_tag(item.get().flags.color_tag) } else if item.get().selected { SELECTED() } else { PANEL() })))
        .child(tree_guides(&guides, height))
        .child(if expandable {
            fold_button(id.0, now.group).into_element()
        } else {
            view().w(px(TREE_INDENT)).flex_none().into_element()
        })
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
        .child(view().w(px(PANEL_TIGHT)).flex_none())
        // 拖曳中的插入線:落在這一列的上方或下方。
        .child(when(move || hinted(DropPlace::Above), || view().absolute().left(px(0.0)).right(px(0.0)).top(px(0.0)).h(px(2.0)).bg(rgb(BTN_ON()))))
        .child(when(move || hinted(DropPlace::Below), || view().absolute().left(px(0.0)).right(px(0.0)).bottom(px(0.0)).h(px(2.0)).bg(rgb(BTN_ON()))))
        .child(when(move || hinted(DropPlace::Into), || view().absolute().top_0().left_0().right_0().bottom_0().border_2().border_color(rgb(TEXT())).pointer_events(nsh_core::PointerEvents::None)));
    // A secondary click: the row's layer becomes the active one and the Layer menu opens there (GIMP's layers popup).
    nsh_base::context_menu()
        .popup_style(|s| s.bg(rgb(PANEL())).p(px(MENU_PAD)).border_1().border_color(rgb(BORDER())).min_w(px(200.0)))
        .on_open_change(move |e: &nsh_base::ContextMenuEvents| {
            if let nsh_base::ContextMenuEvents::OpenChange(true, _) = e
                && !item.get_untracked().active
            {
                dispatch(Intent::SelectLayer(id));
            }
        })
        .trigger(row)
        .children(menu_rows(layer_menu_entries()))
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

/// One row of the layers tree: a layer, one of its filters, or the controls of the picked filter.
#[derive(Clone, PartialEq)]
pub(super) struct TreeNode {
    pub(super) layer: LayerRow,
    /// The tree lines in front of the row, outermost first.
    pub(super) guides: Vec<Guide>,
    /// The layer has child layers or filters to fold.
    pub(super) expandable: bool,
    pub(super) kind: NodeKind,
}

#[derive(Clone, PartialEq)]
pub(super) enum NodeKind {
    Layer,
    Effect(gimp_engine::EffectInfo),
    Controls(gimp_engine::EffectId),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Guide {
    Blank,
    /// An ancestor has more siblings below: the line passes through.
    Pipe,
    /// This row, with more siblings below.
    Tee,
    /// This row, the last of its siblings.
    Last,
}

impl Guide {
    /// What the rows below it (its own children) show in this column.
    pub(super) fn below(self) -> Guide {
        match self {
            Guide::Pipe | Guide::Tee => Guide::Pipe,
            Guide::Blank | Guide::Last => Guide::Blank,
        }
    }
}

/// The filter whose mode, opacity and order are shown under it (layer id, filter id).
#[derive(Clone, Default, PartialEq)]
pub(super) struct PickedEffect(pub(super) Option<(u64, gimp_engine::EffectId)>);

/// The rows the layers panel shows: a layer, then its filters (the one applied last on top), then its child layers.
pub(super) fn tree_nodes() -> Vec<TreeNode> {
    let collapsed = global::<Collapsed>().get().0;
    let picked = global::<PickedEffect>().get().0;
    let rows = visible_layer_rows();
    // Whether a later row is a sibling: same depth, before the tree goes back up.
    let has_next = |i: usize| rows[i + 1..].iter().find(|r| r.depth <= rows[i].depth).is_some_and(|r| r.depth == rows[i].depth);
    let mut open: Vec<bool> = Vec::new();
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let depth = row.depth as usize;
        open.truncate(depth);
        open.resize(depth, false);
        open.push(has_next(i));
        let guides: Vec<Guide> = (1..=depth)
            .map(|k| match (k == depth, open[k]) {
                (true, true) => Guide::Tee,
                (true, false) => Guide::Last,
                (false, true) => Guide::Pipe,
                (false, false) => Guide::Blank,
            })
            .collect();
        let folded = collapsed.contains(&row.id.0);
        let children = row.group && (rows.get(i + 1).is_some_and(|r| r.depth > row.depth) || folded);
        out.push(TreeNode { layer: row.clone(), guides: guides.clone(), expandable: children || !row.effects.is_empty(), kind: NodeKind::Layer });
        if folded {
            continue;
        }
        for (n, effect) in row.effects.iter().rev().enumerate() {
            let last = n + 1 == row.effects.len();
            let mut lines: Vec<Guide> = guides.iter().map(|g| g.below()).collect();
            // The column under the fold button carries the line to the child layers past the filters.
            lines.push(if children { Guide::Pipe } else { Guide::Blank });
            lines.push(if last { Guide::Last } else { Guide::Tee });
            out.push(TreeNode { layer: row.clone(), guides: lines.clone(), expandable: false, kind: NodeKind::Effect(effect.clone()) });
            if picked == Some((row.id.0, effect.id)) {
                let lines = lines.iter().map(|g| g.below()).collect();
                out.push(TreeNode { layer: row.clone(), guides: lines, expandable: false, kind: NodeKind::Controls(effect.id) });
            }
        }
    }
    out
}

/// A row is rebuilt when what it was built from changes; names, states and pictures update in place.
pub(super) fn tree_key(n: &TreeNode) -> (u64, u64, Vec<Guide>, bool, bool, bool) {
    let part = match &n.kind {
        NodeKind::Layer => 0,
        NodeKind::Effect(e) => e.id.0 * 2 + 1,
        NodeKind::Controls(e) => e.0 * 2 + 2,
    };
    (n.layer.id.0, part, n.guides.clone(), n.expandable, n.layer.has_mask, n.layer.group)
}

pub(super) fn tree_row(node: ReadSignal<TreeNode>, _index: ReadSignal<usize>) -> AnyElement {
    match node.get_untracked().kind {
        NodeKind::Layer => layer_row(node).into_element(),
        NodeKind::Effect(_) => effect_row(node).into_element(),
        NodeKind::Controls(effect) => effect_controls(node, effect).into_element(),
    }
}

pub(super) fn layer_row_h() -> f32 {
    (thumb_size() + 12.0).max(LAYER_ROW_H)
}

pub(super) fn tree_guides(guides: &[Guide], height: f32) -> impl IntoElement {
    let mut out = view().flex_row().flex_none();
    for &g in guides {
        let mut column = view().relative().w(px(TREE_INDENT)).h(px(height)).flex_none();
        let line = |h: f32| view().absolute().left(px(TREE_INDENT / 2.0)).top(px(0.0)).w(px(1.0)).h(px(h)).bg(rgb(HOVER_EDGE()));
        if g != Guide::Blank {
            column = column.child(line(if g == Guide::Last { height / 2.0 } else { height }));
        }
        if matches!(g, Guide::Tee | Guide::Last) {
            column = column.child(view().absolute().left(px(TREE_INDENT / 2.0)).top(px(height / 2.0)).w(px(TREE_INDENT / 2.0)).h(px(1.0)).bg(rgb(HOVER_EDGE())));
        }
        out = out.child(column);
    }
    out
}

/// The eye column, fixed at the left edge whatever the depth.
pub(super) fn eye_cell(shown: impl Fn() -> bool + Clone + 'static, height: f32, press: impl Fn(bool) + 'static) -> impl IntoElement {
    let off = shown.clone();
    view()
        .flex_row()
        .flex_none()
        .h(px(height))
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
        .child(view().w(px(1.0)).h(px(height)).bg(rgb(BORDER())))
}

pub(super) fn fold_button(id: u64, group: bool) -> impl IntoElement {
    let label = if group { "Expand or collapse the layer group" } else { "Expand or collapse the filters" };
    let folded = move || global::<Collapsed>().get().0.contains(&id);
    button()
        .accessibility_label(tr(label))
        .tooltip(hint(move || label.into()))
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(TREE_INDENT))
        .h(px(PANEL_H))
        .text_color(rgb(TEXT()))
        .on_press(move || {
            let mut c = global::<Collapsed>().get().0;
            match c.iter().position(|&x| x == id) {
                Some(i) => {
                    c.remove(i);
                }
                None => c.push(id),
            }
            global::<Collapsed>().set(Collapsed(c));
        })
        .child(when(folded, || icon("chevron-right", 14.0)))
        .child(when(move || !folded(), || icon("chevron", 14.0)))
}

/// A non-destructive filter under its layer: eye, name (press for mode, opacity and order), edit, delete.
pub(super) fn effect_row(node: ReadSignal<TreeNode>) -> impl IntoElement {
    use gimp_engine::Engine;
    let TreeNode { layer, guides, kind, .. } = node.get_untracked();
    let NodeKind::Effect(effect) = kind else { unreachable!("an effect row") };
    let (layer, id) = (layer.id, effect.id);
    let enabled = move || matches!(node.get().kind, NodeKind::Effect(e) if e.enabled);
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
        .h(px(PANEL_H))
        .child(eye_cell(enabled, PANEL_H, move |_| {
            dispatch(Intent::ShowEffect(layer, id, !enabled()));
        }))
        .child(view().w(px(4.0)).flex_none())
        .child(tree_guides(&guides, PANEL_H))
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
    row.child(small("Delete filter", "trash", Box::new(move || dispatch(Intent::RemoveEffect(layer, id)))))
        .child(view().w(px(PANEL_TIGHT)).flex_none())
}

/// Order, mode, opacity and merging, under the picked filter.
pub(super) fn effect_controls(node: ReadSignal<TreeNode>, effect: gimp_engine::EffectId) -> impl IntoElement {
    let TreeNode { layer, .. } = node.get_untracked();
    let (layer, group) = (layer.id, layer.group);
    view()
        .flex_col()
        .gap(px(PANEL_TIGHT))
        .py(px(PANEL_TIGHT))
        .pl(px(PANEL_H + 4.0 + TREE_INDENT))
        .pr(px(PANEL_PAD))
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
    let select = native_select(
        "Filter mode",
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(GAP))
            .h(px(PANEL_H))
            .px_2()
            .bg(rgb(BTN()))
            .border_1()
            .border_color(rgb(BORDER()))
            .text_color(rgb(TEXT()))
            // Long mode names are cut off instead of pushing the chevron out of the box.
            .child(view().flex_1().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().child(text(move || modes().find(|(m, _)| *m == current().1).map_or("Replace", |(_, n)| n).to_owned()).text_color(rgb(TEXT()))))
            .child(icon("chevron", 16.0)),
        entries,
    );
    view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        // 堆疊由下往上套用,清單由上往下顯示:「上移」= 往後套用。
        .child(flat_button("chevron-up", "Move filter up", || true, move || move_effect(layer, effect, 1)))
        .child(flat_button("chevron", "Move filter down", || true, move || move_effect(layer, effect, -1)))
        .child(view().flex_1().min_w(px(0.0)).flex_col().child(select))
        .child(named_number_field_h(
        None,
        FIELD_S,
        PANEL_H,
        move || Some((current().0 as f64 * 100.0).round()),
        Some(0.0),
        Some(100.0),
        move |v| dispatch(Intent::SetEffectBlend(layer, effect, (v / 100.0) as f32, current().1)),
    ))
    .child(text(|| "%").text_color(rgb(MUTED())))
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
    let blend = native_dropdown(
        button()
            .accessibility_label("Layer mode")
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(GAP))
            .w_full()
            .h(px(PANEL_H))
            .px_2()
            .bg(rgb(BTN()))
            .border_1()
            .border_color(rgb(BORDER()))
            .text_color(rgb(TEXT()))
            // "… (legacy)" names are longer than the box.
            .child(view().flex_1().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().child(text(move || blend_name()).text_color(rgb(TEXT()))))
            .child(icon("chevron", 16.0)),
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
        .child(scroll().flex_1().min_h(px(LAYER_ROW_MIN)).child(each(move || if no_document() { Vec::new() } else { tree_nodes() }, tree_key, tree_row)))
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
    let on = enabled.clone();
    button()
        .accessibility_label(tr(name))
        .tooltip(hint(move || name.into()))
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(PANEL_H))
        .h(px(PANEL_H))
        .hover(|s| s.bg(rgb(HOVER())))
        .on_press(move || {
            if enabled() {
                press()
            }
        })
        .child(view().text_color(move || rgb(if on() { TEXT() } else { MUTED() })).child(icon(glyph, 16.0)))
}
