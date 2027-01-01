//! 選單列與狀態列。

use super::*;

fn stroke_active_path() {
    if let Some(p) = model().paths.iter().find(|p| p.active) {
        if color_value("stroke", "paint", 0.0) == 1.0 {
            dispatch(stroke_with_paint(gimp_engine::StrokeSource::Path(p.id)));
        } else {
            dispatch(Intent::StrokePath(p.id, color_value("stroke", "width", 6.0) as u32, stroke_style()));
        }
    }
}

/// The menu bar. Entries call the same intents the rest of the UI does.
/// The menu bar's menus. The bindable actions are read from the same list (`default_bindings`).
pub(super) fn menus() -> Vec<(&'static str, Vec<Entry>)> {
    let radius = Entry::Field(
        "Radius",
        Rc::new(|| model().select_radius as f64),
        Rc::new(|v| dispatch(Intent::SetSelectRadius(v as u32))),
        (1.0, 500.0),
    );
    let view_action = |label: &str, action: ViewAction| entry(label, move || apply_view_action(action));
    let canvas = |get: fn(&CanvasDraft) -> f64, set: fn(&mut CanvasDraft, f64)| -> (Rc<dyn Fn() -> f64>, Rc<dyn Fn(f64)>) {
        (
            Rc::new(move || get(&global::<CanvasDraft>().get())),
            Rc::new(move |v| {
                let mut d = global::<CanvasDraft>().get();
                set(&mut d, v);
                global::<CanvasDraft>().set(d);
            }),
        )
    };
    let size_of = canvas_size;
    let (get_w, set_w) = canvas(|d| {
        d.unit.show(canvas_size(d).0 as f64, session().image_size().0)
    }, |d, v| {
        let v = d.unit.pixels(v, session().image_size().0);
        d.w = Some(v);
        if d.keep {
            let (w, h) = session().image_size();
            d.h = Some((v * h as f64 / w.max(1) as f64).round().max(1.0));
        }
    });
    let (get_h, set_h) = canvas(|d| {
        d.unit.show(canvas_size(d).1 as f64, session().image_size().1)
    }, |d, v| {
        let v = d.unit.pixels(v, session().image_size().1);
        d.h = Some(v);
        if d.keep {
            let (w, h) = session().image_size();
            d.w = Some((v * w as f64 / h.max(1) as f64).round().max(1.0));
        }
    });
    let (get_ox, set_ox) = canvas(|d| d.ox, |d, v| d.ox = v.round());
    let (get_oy, set_oy) = canvas(|d| d.oy, |d, v| d.oy = v.round());
    let guide_field = |label: &'static str, percent: bool| {
        Entry::Field(
            label,
            Rc::new(move || {
                let d = global::<GuideDraft>().get();
                if percent { d.percent } else { d.position }
            }),
            Rc::new(move |v| {
                let mut d = global::<GuideDraft>().get();
                if percent { d.percent = v } else { d.position = v.round() }
                global::<GuideDraft>().set(d);
            }),
            if percent { (0.0, 100.0) } else { (0.0, 262_144.0) },
        )
    };
    let guide_dialog = |title: &str, label: &'static str, percent: bool| {
        let add = entry("Add guide", move || {
            let d = global::<GuideDraft>().get();
            let orientation = if color_value("guide", "vertical", 0.0) > 0.0 { gimp_engine::Orientation::Vertical } else { gimp_engine::Orientation::Horizontal };
            dispatch(if percent {
                Intent::AddGuidePercent { orientation, percent: d.percent }
            } else {
                Intent::AddGuide { orientation, position: d.position as i32 }
            });
        });
        options(title, vec![Entry::Sub("Orientation".into(), stroke_choices_for("guide", "vertical", &["Horizontal", "Vertical"])), guide_field(label, percent), add])
    };
    let grid_field = |label: &'static str, set: fn(&mut gimp_engine::Grid, f64), get: fn(&gimp_engine::Grid) -> f64, range: (f64, f64)| {
        // The fields are in the image's unit; the grid itself is in pixels. X follows the horizontal resolution.
        let ppi = move || {
            let m = model();
            if label.ends_with('X') { m.resolution.x } else { m.resolution.y }
        };
        Entry::Field(
            label,
            Rc::new(move || model().unit.from_pixels(get(&grid_draft()), ppi())),
            Rc::new(move |v| {
                let mut g = grid_draft();
                set(&mut g, model().unit.to_pixels(v, ppi()));
                global::<GridDraft>().set(GridDraft(Some(g)));
            }),
            range,
        )
    };
    let grid_colors = |background: bool| -> Vec<Entry> {
        let value = |which: u8| {
            let m = model();
            match which {
                1 => [255; 3],
                2 => m.foreground,
                3 => m.background,
                _ => [0; 3],
            }
        };
        let current = move || if background { grid_draft().bgcolor } else { grid_draft().color };
        [("Black", 0), ("White", 1), ("Foreground color", 2), ("Background color", 3)]
            .map(|(label, which)| {
                check_entry(label, move || current() == value(which), move || {
                    let mut g = grid_draft();
                    *(if background { &mut g.bgcolor } else { &mut g.color }) = value(which);
                    global::<GridDraft>().set(GridDraft(Some(g)));
                })
            })
            .into()
    };
    let custom_grid_color = |label: &str, background: bool| entry(label, move || global::<ColorAsk>().set(ColorAsk(if background { 2 } else { 1 })));
    let grid_style = |label: &str, style: gimp_engine::GridStyle| {
        check_entry(label, move || grid_draft().style == style, move || {
            let mut g = grid_draft();
            g.style = style;
            global::<GridDraft>().set(GridDraft(Some(g)));
        })
    };
    let canvas_size_entries = vec![
        Entry::Field("Canvas width", get_w, set_w, (0.001, 262_144.0)),
        Entry::Field("Canvas height", get_h, set_h, (0.001, 262_144.0)),
        Entry::Sub("Canvas unit".into(), size_unit_entries(|| global::<CanvasDraft>().get().unit, |unit| {
            let mut d = global::<CanvasDraft>().get();
            d.unit = unit;
            global::<CanvasDraft>().set(d);
        })),
        check_entry("Keep canvas aspect ratio", || global::<CanvasDraft>().get().keep, || {
            let mut d = global::<CanvasDraft>().get();
            d.keep = !d.keep;
            global::<CanvasDraft>().set(d);
        }),
        Entry::Field("Offset X", get_ox, set_ox, (-262_144.0, 262_144.0)),
        Entry::Field("Offset Y", get_oy, set_oy, (-262_144.0, 262_144.0)),
        entry("Center offset", move || {
            let (iw, ih) = session().image_size();
            let mut d = global::<CanvasDraft>().get();
            let (w, h) = size_of(&d);
            (d.ox, d.oy) = (((w - iw as i64) / 2) as f64, ((h - ih as i64) / 2) as f64);
            global::<CanvasDraft>().set(d);
        }),
        Entry::Sub("Resize layers".into(), stroke_choices_for("canvas", "layers", &["None", "All layers", "Image-sized layers", "All visible layers"])),
        Entry::Sub("Fill resized layers with".into(), stroke_choices_for("canvas", "fill", &["Transparency", "Foreground color", "Background color", "White"])),
        check_entry("Resize text layers", || color_value("canvas", "text", 0.0) > 0.0, || set_color_value("canvas", "text", if color_value("canvas", "text", 0.0) > 0.0 { 0.0 } else { 1.0 })),
        entry("Resize canvas", move || {
            let d = global::<CanvasDraft>().get();
            let (w, h) = size_of(&d);
            let (width, height, offset_x, offset_y) = (w.max(1) as u32, h.max(1) as u32, d.ox as i32, d.oy as i32);
            let layers = match color_value("canvas", "layers", 0.0) as i64 {
                1 => Some(app_core::CanvasLayers::All),
                2 => Some(app_core::CanvasLayers::ImageSized),
                3 => Some(app_core::CanvasLayers::Visible),
                _ => None,
            };
            let m = model();
            let rgb = |c: [u8; 3]| gimp_engine::Rgba { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a: 1.0 };
            let fill = match color_value("canvas", "fill", 0.0) as i64 {
                1 => Some(rgb(m.foreground)),
                2 => Some(rgb(m.background)),
                3 => Some(rgb([255; 3])),
                _ => None,
            };
            dispatch(match layers {
                Some(layers) => Intent::ResizeCanvasAndLayers { width, height, offset_x, offset_y, layers, fill, resize_text: color_value("canvas", "text", 0.0) > 0.0 },
                None => Intent::ResizeCanvas { width, height, offset_x, offset_y },
            });
            global::<CanvasDraft>().set(CanvasDraft::reopened());
        }),
    ];
    let guides = vec![
        guide_dialog("New Guide", "Guide position", false),
        guide_dialog("New Guide by Percent", "Guide position (%)", true),
        Entry::Sub("New guides from rule".into(), ["Center lines", "Rule of thirds", "Rule of fifths", "Golden sections"].into_iter().enumerate().map(|(i, name)| entry(name, move || run_script(Script::GuidesFromRule(i as u32)))).collect()),
        intent_entry("Guides from selection", Intent::GuidesFromSelection),
        entry("Slice using guides", || run_script(Script::SliceUsingGuides)),
        Entry::Sep,
        intent_entry("Remove all guides", Intent::RemoveAllGuides),
    ];
    let grid_entries = vec![
        grid_field("Grid spacing X", |g, v| g.xspacing = v, |g| g.xspacing, (0.0, gimp_engine::model::MAX_GRID)),
        grid_field("Grid spacing Y", |g, v| g.yspacing = v, |g| g.yspacing, (0.0, gimp_engine::model::MAX_GRID)),
        grid_field("Grid offset X", |g, v| g.xoffset = v.round(), |g| g.xoffset, (-gimp_engine::model::MAX_GRID, gimp_engine::model::MAX_GRID)),
        grid_field("Grid offset Y", |g, v| g.yoffset = v.round(), |g| g.yoffset, (-gimp_engine::model::MAX_GRID, gimp_engine::model::MAX_GRID)),
        Entry::Sub("Grid style".into(), vec![
            grid_style("Intersections", gimp_engine::GridStyle::Intersections),
            grid_style("Dots", gimp_engine::GridStyle::Dots),
            grid_style("Dashes", gimp_engine::GridStyle::OnOffDash),
            grid_style("Double dashes", gimp_engine::GridStyle::DoubleDash),
            grid_style("Solid", gimp_engine::GridStyle::Solid),
        ]),
        Entry::Sub("Grid color".into(), grid_colors(false)),
        custom_grid_color("Custom grid color…", false),
        Entry::Sub("Grid background color".into(), grid_colors(true)),
        custom_grid_color("Custom grid background color…", true),
        entry("Apply grid", || {
            dispatch(Intent::SetGrid(grid_draft()));
            global::<GridDraft>().set(GridDraft(None));
        }),
    ];
    let color_management = vec![
        entry("Assign color profile…", || pick_profile("Assign color profile", |_, p| dispatch(Intent::AssignProfile(Some(p))))),
        entry("Convert color profile…", || {
            global::<ConvertDraft>().set(ConvertDraft::reopened());
            global::<ConvertOpen>().set(ConvertOpen(true));
        }),
        entry("Discard color profile", || dispatch(Intent::AssignProfile(None))),
        check_entry("Use sRGB Profile", || model().profile_name.is_empty(), || dispatch(Intent::UseSrgbProfile(!model().profile_name.is_empty()))),
        entry("Save color profile to file…", save_color_profile),
    ];
    let image_menu = vec![
        entry("Duplicate", duplicate_image),
        Entry::Sep,
        Entry::Sub("Mode".into(), mode_entries()),
        Entry::Sub("Precision".into(), precision_entries()),
        Entry::Sub("Encoding".into(), encoding_entries()),
        Entry::Sub("Color Management".into(), color_management),
        Entry::Sep,
        Entry::Sub(
            "Transform".into(),
            [
                vec![
                    intent_entry("Flip horizontally", Intent::FlipImage { horizontal: true }),
                    intent_entry("Flip vertically", Intent::FlipImage { horizontal: false }),
                    Entry::Sep,
                ],
                rotations(Intent::RotateImage),
                vec![entry("Arbitrary rotation…", || global::<TurnAsk>().set(TurnAsk(Some(0.0))))],
            ]
            .concat(),
        ),
        options("Canvas Size", canvas_size_entries),
        intent_entry("Fit canvas to layers", Intent::FitCanvasToLayers),
        intent_entry("Fit canvas to selection", Intent::FitCanvasToSelection),
        entry("Print Size…", || {
            global::<LayoutDraft>().set(LayoutDraft::default());
            global::<PrintSizeOpen>().set(PrintSizeOpen(true));
        }),
        options("Scale Image", image_scale_entries()),
        Entry::Sep,
        intent_entry("Crop to selection", Intent::CropToSelection),
        intent_entry("Crop to content", Intent::CropImageToContent),
        entry("Zealous crop", || run_script(Script::ZealousCrop)),
        Entry::Sep,
        entry("Merge visible layers…", || global::<MergeDraft>().set(MergeDraft { open: true, ..global::<MergeDraft>().get_untracked() })),
        intent_entry("Flatten image", Intent::FlattenImage),
        align_visible_entry(),
        Entry::Sep,
        Entry::Sub("Guides".into(), guides),
        options("Configure Grid", grid_entries),
        Entry::Sep,
        entry("Image Properties…", || global::<PropertiesOpen>().set(PropertiesOpen(true))),
        Entry::Sub("Metadata".into(), vec![entry("View Metadata…", view_metadata), entry("Edit Metadata…", edit_metadata)]),
    ];
    let active_path = || model().paths.iter().find(|p| p.active).map(|p| p.id);
    let file_head = vec![
        entry("New…", open_new_image),
        Entry::Sub("Create".into(), vec![
            entry("Screenshot…", screenshot_form),
            Entry::Sub("Contact Sheet".into(), app_core::contact_sheet::SHEETS.iter().enumerate().map(|(i, &label)| entry(label, move || contact_sheet(i))).collect()),
        ]),
        entry("Open…", open_files),
        ask_name(Naming::Location),
        entry("Open Recent…", || global::<RecentOpen>().set(RecentOpen(Some(app_core::recent::files())))),
    ];
    let radius_dialog = |title: &str, run: &str, intent: Intent| options(title, vec![radius.clone(), intent_entry(run, intent)]);
    let border = {
        use gimp_engine::command::BorderStyle;
        let style = |label: &str, v: BorderStyle| check_entry(label, move || model().border_style == v, move || dispatch(Intent::SetBorderStyle(v)));
        options("Border", vec![
            radius.clone(),
            Entry::Sub("Style".into(), vec![style("Hard", BorderStyle::Hard), style("Smooth", BorderStyle::Smooth), style("Feathered", BorderStyle::Feathered)]),
            check_entry("Edge lock", || model().border_edge_lock, || dispatch(Intent::SetBorderEdgeLock(!model().border_edge_lock))),
            intent_entry("Border selection", Intent::BorderSelection),
        ])
    };
    vec![
        ("File", file_head
            .into_iter()
            .chain(needs_doc(vec![entry("Open as layers…", open_as_layers), entry("Open as link layer…", open_as_link_layer), Entry::Sep, entry("Save", save_xcf), entry("Save As…", save_xcf_as), entry("Save a Copy…", save_copy), entry("Export As…", export_image), entry("Overwrite", overwrite_source), entry("Revert", ask_revert), Entry::Sep, entry("Page Setup…", page_setup), entry("Print…", print_image), Entry::Sep, ask_name(Naming::Template), entry("Copy Image Location", copy_image_location), entry("Show in File Manager", show_in_file_manager), Entry::Sep, entry("Close view", || close_tab(global::<Tabs>().get().1)), entry("Close all", close_all_tabs)]))
            .chain([Entry::Sep, entry("Quit", request_close)])
            .collect()),
        ("Edit", needs_doc(vec![
                intent_entry("Undo", Intent::Undo),
                intent_entry("Redo", Intent::Redo),
                intent_entry("Strong Undo", Intent::StrongUndo),
                intent_entry("Strong Redo", Intent::StrongRedo),
                entry("Clear Undo History…", || {
                    if !no_document() {
                        global::<ClearAsk>().set(ClearAsk(true));
                    }
                }),
                Entry::Sep,
                intent_entry("Cut", Intent::Cut),
                intent_entry("Copy", Intent::Copy),
                intent_entry("Copy Visible", Intent::CopyVisible),
                intent_entry("Paste", Intent::Paste { floating: true, in_place: false }),
                intent_entry("Paste In Place", Intent::Paste { floating: true, in_place: true }),
                Entry::Sub("Paste as".into(), vec![
                    intent_entry("Paste as New Layer", Intent::Paste { floating: false, in_place: false }),
                    entry("Paste as New Image", paste_as_new_image),
                    ask_name(Naming::Brush),
                    ask_name(Naming::Pattern),
                    Entry::Sep,
                    intent_entry("Paste Into Selection", Intent::PasteInto),
                    intent_entry("Paste Into Selection In Place", Intent::PasteIntoInPlace),
                ]),
                Entry::Sub(
                    "Buffer".into(),
                    vec![
                        ask_name(Naming::Cut),
                        ask_name(Naming::Copy),
                        ask_name(Naming::CopyVisible),
                        entry("Paste Named…", || global::<BuffersOpen>().set(BuffersOpen(Some(app_core::buffer_names())))),
                    ],
                ),
                Entry::Sep,
                intent_entry("Clear", Intent::Clear),
                Entry::Sub("Fill".into(), vec![
                    intent_entry("Fill with foreground color", Intent::FillWithColor { foreground: true }),
                    intent_entry("Fill with background color", Intent::FillWithColor { foreground: false }),
                    intent_entry("Fill with pattern", Intent::FillWithPattern),
                ]),
                options("Stroke Selection", stroke_entries(stroke_selection)),
                entry("Fill Path", move || {
                    if let Some(id) = active_path() {
                        dispatch(Intent::FillPath(id));
                    }
                }),
                options("Stroke Path", stroke_entries(stroke_active_path)),
                Entry::Sep,
            ])
            .into_iter()
            // 這三項和影像無關,沒開影像也能用。
            .chain([
                entry("Keyboard Shortcuts…", || global::<ShortcutsOpen>().set(ShortcutsOpen(true))),
                entry("Preferences…", || global::<PrefsOpen>().set(PrefsOpen(true))),
                entry("Customize Toolbox…", || global::<ToolboxOpen>().set(ToolboxOpen(true))),
            ])
            .chain(needs_doc(vec![
                entry("Settings…", || {
                    global::<LayoutDraft>().set(LayoutDraft::default());
                    global::<SettingsOpen>().set(SettingsOpen(true));
                }),
            ]))
            .collect()),
        ("Select", needs_doc(vec![
                intent_entry("All", Intent::SelectAll),
                intent_entry("None", Intent::SelectNone),
                intent_entry("Invert", Intent::SelectInvert),
                Entry::Sub("Float".into(), vec![
                    intent_entry("Float", Intent::FloatSelection),
                    intent_entry("Copy and Float", Intent::CopyFloatSelection),
                    intent_entry("Anchor floating selection", Intent::AnchorFloating),
                    intent_entry("Cancel floating selection", Intent::CancelFloating),
                    intent_entry("Floating selection to layer", Intent::FloatingToLayer),
                ]),
                Entry::Sep,
                radius_dialog("Feather", "Feather", Intent::FeatherSelection),
                intent_entry("Sharpen", Intent::SharpenSelection),
                radius_dialog("Shrink", "Shrink", Intent::ShrinkSelection),
                radius_dialog("Grow", "Grow", Intent::GrowSelection),
                border,
                intent_entry("Remove holes", Intent::RemoveHoles),
                options("Rounded Rectangle", vec![
                    menu_number("round", "radius", "Radius (%)", 50.0, (0.0, 100.0)),
                    menu_toggle("round", "concave", "Concave"),
                    entry("Round selection", || run_script(Script::RoundedSelection { radius: color_value("round", "radius", 50.0) as f32, concave: color_value("round", "concave", 0.0) > 0.0 })),
                ]),
                options("Distort", distort_entries()),
                Entry::Sep,
                Entry::Sub(
                    "Fill selection outline".into(),
                    vec![
                        entry("Foreground color", || fill_outline(0.0)),
                        entry("Background color", || fill_outline(1.0)),
                        entry("Pattern", || fill_outline(2.0)),
                    ],
                ),
                entry("Fill selection outline with last values", || fill_outline(color_value("fill-outline", "source", 0.0))),
                entry("Stroke selection with last values", stroke_selection),
                Entry::Sep,
                intent_entry("Save to Channel", Intent::SaveToChannel),
                entry("To Path", || dispatch(Intent::SelectionToPath(trace_options()))),
                options("To Path Options", trace_entries()),
                entry("From Path", || {
                    if let Some(p) = model().paths.iter().find(|p| p.active) {
                        dispatch(Intent::PathToSelection(p.id, app_core::SelectionOp::Replace));
                    }
                }),
                Entry::Sep,
                check_entry("Toggle Quick Mask", || model().quick_mask, || dispatch(Intent::ToggleQuickMask)),
                Entry::Sub(
                    "Quick Mask Marks".into(),
                    vec![
                        check_entry("Masked areas", || !model().quick_mask_inverted, || dispatch(Intent::SetQuickMaskInverted(false))),
                        check_entry("Selected areas", || model().quick_mask_inverted, || dispatch(Intent::SetQuickMaskInverted(true))),
                        Entry::Sep,
                        entry("Color from foreground", || {
                            let [r, g, b] = model().foreground.map(|v| v as f32 / 255.0);
                            dispatch(Intent::SetQuickMaskColor(gimp_engine::Rgba { r, g, b, a: quick_mask_color().a }));
                        }),
                        options("Quick Mask Opacity", vec![Entry::Field("Opacity %", Rc::new(|| (quick_mask_color().a * 100.0).round() as f64), Rc::new(|v| dispatch(Intent::SetQuickMaskColor(gimp_engine::Rgba { a: v as f32 / 100.0, ..quick_mask_color() }))), (0.0, 100.0))]),
                    ],
                ),
            ])),
        ("View", needs_doc(view_menu_entries(
            vec![
                view_action("Zoom in", ViewAction::Step { out: false }),
                view_action("Zoom out", ViewAction::Step { out: true }),
                view_action("Fit image", ViewAction::FitImage),
                view_action("Fill window", ViewAction::FillWindow),
                entry("Revert zoom", revert_zoom),
                view_action("Center image", ViewAction::Center),
                view_action("Zoom 100%", ViewAction::ActualSize),
                entry("Zoom to selection", || {
                    // `view_zoom_selection`: the selection's bounds (the whole image without one) fill the view.
                    let (iw, ih) = session().image_size();
                    let r = model().selection_bounds.unwrap_or(gimp_engine::Rect::new(0, 0, iw, ih));
                    apply_view_action(ViewAction::ZoomToRect { from: (r.x as f32, r.y as f32), to: ((r.x + r.w as i32) as f32, (r.y + r.h as i32) as f32), out: false });
                }),
                Entry::Sep,
            ]
            .into_iter()
            .chain(
                    [(16.0, "16:1 (1600%)"), (8.0, "8:1 (800%)"), (4.0, "4:1 (400%)"), (2.0, "2:1 (200%)"), (0.5, "1:2 (50%)"), (0.25, "1:4 (25%)"), (0.125, "1:8 (12.5%)"), (0.0625, "1:16 (6.25%)")]
                        .map(|(zoom, label)| view_action(label, ViewAction::ZoomTo(zoom)))
                        .into_iter()
                        // GIMP 的「Othe_r...」:直接輸入百分比(1:256 到 256:1)。
            )
            .chain([Entry::Sep, options("Custom Zoom", vec![Entry::Field("Zoom %", Rc::new(|| (effective_vp().zoom / view_unit() * 100.0) as f64), Rc::new(|v| apply_view_action(ViewAction::ZoomTo(v as f32 / 100.0))), (0.390625, 25600.0))])])
            .collect(),
            vec![
                check_entry("Show selection", || model().show_selection, || dispatch(Intent::ShowSelection(!model().show_selection))),
                check_entry("Show rulers", || global::<Chrome>().get().rulers, || global::<Chrome>().set(Chrome { rulers: !global::<Chrome>().get().rulers, ..global::<Chrome>().get() })),
                check_entry("Show menubar", || global::<Chrome>().get().menubar, || set_chrome(|c| c.menubar = !c.menubar)),
                check_entry("Show scrollbars", || global::<Chrome>().get().scrollbars, || set_chrome(|c| c.scrollbars = !c.scrollbars)),
                check_entry("Show statusbar", || global::<Chrome>().get().statusbar, || global::<Chrome>().set(Chrome { statusbar: !global::<Chrome>().get().statusbar, ..global::<Chrome>().get() })),
                check_entry("Show guides", || !model().hide_guides, || dispatch(Intent::ShowGuides(model().hide_guides))),
                check_entry("Show all", || model().show_all, || dispatch(Intent::ShowAll(!model().show_all))),
                check_entry("Show grid", || model().show_grid, || dispatch(Intent::ShowGrid(!model().show_grid))),
            ],
            vec![
                check_entry("Snap to grid", || model().snap_to_grid, || dispatch(Intent::SnapToGrid(!model().snap_to_grid))),
                check_entry("Snap to canvas edges", || model().snap_to_canvas, || dispatch(Intent::SnapToCanvas(!model().snap_to_canvas))),
                check_entry("Snap to active path", || model().snap_to_path, || dispatch(Intent::SnapToPath(!model().snap_to_path))),
                check_entry("Snap to bounding boxes", || model().snap_to_bbox, || dispatch(Intent::SnapToBbox(!model().snap_to_bbox))),
                check_entry("Snap to equidistance", || model().snap_to_equidistance, || dispatch(Intent::SnapToEquidistance(!model().snap_to_equidistance))),
                check_entry("Snap to guides", || model().snap_to_guides, || dispatch(Intent::SnapToGuides(!model().snap_to_guides))),
            ],
            vec![
                entry("Monitor profile…", || pick_profile("Monitor profile", |_, p| set_display(|d| (d.monitor, d.system_monitor) = (Some(p), false)))),
                check_entry("Use the system monitor profile", || display_pref(|d| d.system_monitor), || set_display(|d| d.system_monitor = !d.system_monitor)),
                check_entry("Monitor profile: built-in sRGB", || display_pref(|d| d.monitor.is_none() && !d.system_monitor), || set_display(|d| (d.monitor, d.system_monitor) = (None, false))),
                entry("Soft-proof profile…", || {
                    pick_profile("Soft-proof profile", |_, p| match Session::check_simulation_profile(&p) {
                        Ok(()) => {
                            let sim = model().simulation;
                            dispatch(Intent::SetSimulation { profile: Some(p), intent: sim.intent, black_point_compensation: sim.black_point_compensation });
                            set_display(|d| d.soft_proof = true);
                        }
                        Err(e) => global::<FileStatus>().set(FileStatus(format!("Soft-proof profile: {e}"))),
                    })
                }),
                check_entry("Color-manage this view", || !display_pref(|d| d.unmanaged), || set_display(|d| d.unmanaged = !d.unmanaged)),
                check_entry("Soft-proofing", || display_pref(|d| d.soft_proof), || set_display(|d| d.soft_proof = !d.soft_proof)),
                check_entry("Mark out of gamut colors", || display_pref(|d| d.gamut_check), || set_display(|d| d.gamut_check = !d.gamut_check)),
                check_entry("Clip warning", || display_pref(|d| d.clip_warning), || set_display(|d| d.clip_warning = !d.clip_warning)),
                entry("Display intents…", || global::<DisplayOpen>().set(DisplayOpen(true))),
            ],
            vec![
                Entry::Sub("Theme".into(), vec![
                    check_entry("Light", || theme::mode() == theme::ThemeMode::Light, || set_theme(theme::ThemeMode::Light)),
                    check_entry("Dark", || theme::mode() == theme::ThemeMode::Dark, || set_theme(theme::ThemeMode::Dark)),
                    check_entry("Follow system", || theme::mode() == theme::ThemeMode::System, || set_theme(theme::ThemeMode::System)),
                    check_entry("Gray", || theme::mode() == theme::ThemeMode::Gray, || set_theme(theme::ThemeMode::Gray)),
                ]),
                Entry::Sub("Transparency".into(), {
                    let kinds = ["Light checks", "Mid-tone checks", "Dark checks", "White only", "Gray only", "Black only", "Custom checks…"];
                    let sizes = ["Small", "Medium", "Large"];
                    kinds
                        .iter()
                        .enumerate()
                        .map(|(i, k)| check_entry(k, move || global::<Checks>().get().0 == i, move || {
                            global::<Checks>().set(Checks(i, global::<Checks>().get().1));
                            // The custom colours are edited in Settings.
                            if i == 6 {
                                global::<SettingsOpen>().set(SettingsOpen(true));
                            }
                        }))
                        .chain([Entry::Sep])
                        .chain(sizes.iter().enumerate().map(|(i, s)| check_entry(s, move || global::<Checks>().get().1 == i, move || global::<Checks>().set(Checks(global::<Checks>().get().0, i)))))
                        .collect()
                }),
            ],
        ))),
        ("Image", needs_doc(image_menu)),
        ("Layer", layer_menu_entries()),
        ("Colors", needs_doc(colors_entries())),
        ("Filters", needs_doc([entry("Repeat Last", repeat_last_filter), entry("Re-Show Last", reshow_last_filter), entry("Recently Used…", || global::<RecentFilters>().set(RecentFilters(FILTER_HISTORY.with_borrow(|h| h.iter().map(|f| f.label).collect())))), entry("Reset all Filters", reset_all_filters), Entry::Sep].into_iter().chain(filters_entries()).collect())),
        ("Window", window_entries().into_iter().chain([Entry::Sub("Tabs position".into(), ["Top", "Bottom"].into_iter().enumerate().map(|(i, name)| check_entry(name, move || tabs_at_bottom() == (i == 1), move || set_preference("tabs-position", &i.to_string()))).collect())]).collect()),
        ("Help", vec![
            entry("Search and run a command…", open_command_search),
            entry("About", || global::<AboutOpen>().set(AboutOpen(true))),
        ].into_iter().chain(help::entries()).collect()),
    ]
}

pub(super) fn menu_bar() -> impl IntoElement {
    let title = |label: &'static str| {
        view().focusable(true).flex_row().items_center().px(px(MENU_ITEM_PX)).h(px(MENU_H)).hover(|s| s.bg(rgb(HOVER()))).child(text(move || label).text_color(rgb(TEXT())))
    };
    let mut bar = view()
        .flex_row()
        .items_center()
        .px(px(PAD))
        .h(px(MENU_H))
        .bg(rgb(PANEL()));
    for (name, entries) in menus() {
        bar = bar.child(native_dropdown(title(name), entries));
    }
    bar
}

/// The bar under the window: the running task or last message, the cursor position in the image, and the zoom.
pub(super) fn status_bar() -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .px(px(PAD))
        .h(px(STATUS_H))
        .bg(rgb(PANEL()))
        .text_color(rgb(TEXT()))
        .child(
            text(move || match model().task {
                Some(t) if t.fraction < 0.0 => t.label,
                Some(t) => format!("{} {:.0}%", t.label, t.fraction * 100.0),
                None => match global::<FileStatus>().get().0 {
                    note if !note.is_empty() => note,
                    _ => OPEN_ERROR.get().cloned().or_else(|| model().message).or_else(|| model().tool_status.map(str::to_owned)).unwrap_or_default(),
                },
            })
            .text_color(rgb(MUTED()))
            .flex_1(),
        )
        .child(when(
            || global::<Loading>().get().count > 0 && model().task.is_none(),
            || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(GAP))
                    .child(
                        nsh_base::progress()
                            .accessibility_label("Opening")
                            .indeterminate(|| true)
                            .w(px(120.0))
                            .track_style(|s| s.h(px(4.0)).bg(rgb(BTN())))
                            .indicator_style(|s| s.h(px(4.0)).bg(rgb(BTN_ON()))),
                    )
                    .child(chip(|| "Cancel".into(), || false, || {
                        let l = global::<Loading>().get_untracked();
                        global::<Loading>().set(Loading { cancelled: l.cancelled + 1, ..l });
                    }))
            },
        ))
        .child(when(
            move || model().task.is_some(),
            || {
                nsh_base::progress()
                    .accessibility_label("Background task")
                    .value(|| model().task.map_or(0.0, |t| t.fraction.max(0.0) * 100.0))
                    .indeterminate(|| model().task.is_some_and(|t| t.fraction < 0.0))
                    .w(px(120.0))
                    .track_style(|s| s.h(px(4.0)).bg(rgb(BTN())))
                    .indicator_style(|s| s.h(px(4.0)).bg(rgb(BTN_ON())))
            },
        ))
        .child(when(move || model().task.is_some(), || chip(|| "Cancel".into(), || false, || dispatch(Intent::CancelTask))))
        .child(view().w(px(120.0)).child(text(|| match global::<Hover>().get().0 {
            Some([x, y]) if !no_document() => {
                let (ix, iy) = effective_vp().screen_to_image(x, y);
                format!("{}, {} px", ix.floor() as i32, iy.floor() as i32)
            }
            _ => String::new(),
        })
        .text_color(rgb(TEXT()))))
        // GIMP 狀態列的軟打樣按鈕;打樣描述檔與色域警告仍在 View 選單。
        .child(when(|| !no_document(), || panel::panel_chip(|| "Soft-proof".into(), || display_pref(|d| d.soft_proof), || set_display(|d| d.soft_proof = !d.soft_proof))))
        .child(view().w(px(56.0)).child(text(|| if no_document() { String::new() } else { format!("{:.0}%", global::<ZoomPct>().get().0 / view_unit()) }).text_color(rgb(TEXT()))))
}
