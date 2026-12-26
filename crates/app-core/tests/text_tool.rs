//! The Text tool through `Session`: a click leaves an empty frame and the first typed character makes the text layer, the panel's text and the options restyle it.

use app_core::tool::builtin::text_tool::TEXT;
use app_core::tool::{Button, RawPointer, ToolId};
use app_core::Intent;
use gimp_engine::{ColorSpace, PixelFormat, Resolution, Rgba, Unit, Value};

fn blank() -> app_core::Session {
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    app_core::Session::new_blank((400, 300), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA8, ColorSpace::SRGB, None)
}

fn settle(s: &app_core::Session) {
    let t = std::time::Instant::now();
    loop {
        s.host().executor().flush();
        s.pump();
        if s.model().task.is_none() && s.host().executor().in_flight() == 0 {
            return;
        }
        assert!(t.elapsed().as_secs() < 10, "the task did not finish");
    }
}

fn click(s: &app_core::Session, p: (f32, f32), n: u64) {
    s.pointer_down(&RawPointer::mouse(p.0, p.1, n * 2_000_000), Button::Primary);
    s.pointer_up(&RawPointer::mouse(p.0, p.1, n * 2_000_000 + 30_000), Button::Primary);
    settle(s);
}

/// A click on empty canvas leaves an empty frame; the first typed character makes the layer (then the text is "Text").
fn place(s: &app_core::Session, p: (f32, f32), n: u64) {
    click(s, p, n);
    assert!(s.text_pending(), "a click on empty canvas waits for the first character");
    type_first(s, 'T');
    s.dispatch(Intent::SetLayerText("Text".into()));
    settle(s);
}

fn type_first(s: &app_core::Session, c: char) {
    use app_core::tool::{Key, KeyEvent, Mods};
    s.tool_key(&KeyEvent { key: Key::Char(c), mods: Mods { shift: false, ctrl: false, alt: false }, pressed: true });
    settle(s);
}

fn active_text(s: &app_core::Session) -> Option<String> {
    s.model().layers.iter().find(|l| l.active).and_then(|l| l.text.as_ref().map(|t| t.text.clone()))
}

#[test]
fn a_click_starts_a_text_layer_and_a_click_inside_it_does_not_start_another() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    place(&s, (50.0, 60.0), 1);
    let m = s.model();
    assert_eq!(m.layers.len(), 2);
    let layer = m.layers.iter().find(|l| l.active).unwrap();
    assert_eq!((layer.offset.x, layer.offset.y), (50, 60));
    assert_eq!(active_text(&s).as_deref(), Some("Text"));
    // Foreground colour (black by default) and the default size.
    let t = layer.text.as_ref().unwrap();
    assert_eq!((t.size, t.color.r), (24.0, 0.0));
    click(&s, (55.0, 70.0), 2);
    assert_eq!(s.model().layers.len(), 2, "inside the active text layer: keeps editing it");
    place(&s, (250.0, 200.0), 3);
    assert_eq!(s.model().layers.len(), 3);
}

#[test]
fn the_panel_text_and_the_options_restyle_the_active_text_layer() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    place(&s, (10.0, 10.0), 1);
    let before = s.model().layers.iter().find(|l| l.active).unwrap().size;
    s.dispatch(Intent::SetLayerText("A much longer line of text".into()));
    settle(&s);
    assert_eq!(active_text(&s).as_deref(), Some("A much longer line of text"));
    assert_eq!(s.model().undo_label.as_deref(), Some("Edit Text"));
    let wide = s.model().layers.iter().find(|l| l.active).unwrap().size;
    assert!(wide.w > before.w * 3, "{wide:?} {before:?}");
    // A bigger size from the options redraws the layer; the text stays.
    s.set_tool_option("font-size", Value::Float(48.0));
    settle(&s);
    let m = s.model();
    let big = m.layers.iter().find(|l| l.active).unwrap();
    assert_eq!(big.text.as_ref().unwrap().size, 48.0);
    assert!(big.size.w > wide.w + wide.w / 2, "{:?} {wide:?}", big.size);
    // Another font name restyles it too; an unknown family falls back to the system's sans-serif.
    s.dispatch(Intent::SelectFont("Serif".into()));
    settle(&s);
    assert_eq!(s.model().layers.iter().find(|l| l.active).unwrap().text.as_ref().unwrap().font, "Serif");
}

#[test]
fn a_click_on_another_text_layer_activates_it_and_the_foreground_colour_recolours_the_active_one() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    place(&s, (10.0, 10.0), 1);
    let first = s.model().layers.iter().find(|l| l.active).unwrap().id;
    place(&s, (250.0, 200.0), 2);
    assert_ne!(s.model().layers.iter().find(|l| l.active).unwrap().id, first);
    // Back on the first one: it becomes the active layer instead of starting a third.
    click(&s, (12.0, 12.0), 3);
    let m = s.model();
    assert_eq!((m.layers.len(), m.layers.iter().find(|l| l.active).unwrap().id), (3, first));
    // Setting the foreground colour recolours it.
    s.set_color(false, Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
    settle(&s);
    let c = s.model().layers.iter().find(|l| l.active).unwrap().text.as_ref().unwrap().color;
    assert_eq!((c.r, c.g, c.b), (1.0, 0.0, 0.0));
}

#[test]
fn picking_a_text_layer_loads_its_size_into_the_options() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    place(&s, (10.0, 10.0), 1);
    s.set_tool_option("font-size", Value::Float(48.0));
    settle(&s);
    place(&s, (250.0, 200.0), 2);
    s.set_tool_option("font-size", Value::Float(12.0));
    settle(&s);
    // Back to the first layer: the options show its 48 px again.
    click(&s, (12.0, 12.0), 3);
    s.pump();
    assert_eq!(s.host().options(&ToolId::new(TEXT)).and_then(|o| o.float("font-size")), Some(48.0));
}

#[test]
fn a_point_on_the_text_gives_the_nearest_insertion_point_and_up_down_keep_the_column() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    place(&s, (50.0, 60.0), 1);
    s.dispatch(Intent::SetLayerText("Hello\nWorld".into()));
    settle(&s);
    let (_, _, h) = s.text_caret_rect(0).unwrap();
    let (x3, y1, _) = s.text_caret_rect(3).unwrap();
    // The insertion point is where `text_caret_rect` puts it: a point on it maps back to the same index, on either line.
    assert_eq!(s.text_index_at(x3 + 0.4, y1 + h / 2.0), Some(3));
    let (x9, y2, _) = s.text_caret_rect(9).unwrap();
    assert_eq!(s.text_index_at(x9 - 0.4, y2 + h / 2.0), Some(9));
    // Left of the text snaps to the line start, beyond the line's end to its end (index 5 is the newline's position).
    assert_eq!(s.text_index_at(50.0, y1 + 1.0), Some(0));
    assert_eq!(s.text_index_at(50.0 + 1000.0 - 1.0, y2 + 1.0).is_some(), false, "outside the layer is not a hit");
    // Up and Down move one line at the same horizontal position; the first line's Up goes to the start, the last line's Down to the end.
    // (The font is proportional, so "same horizontal position" is the nearest boundary, not always the same column.)
    let down = s.text_index_vertical(3, true).unwrap();
    assert!((6..=11).contains(&down) && Some(down) == s.text_index_at(x3, y2 + h / 2.0), "{down}");
    let up = s.text_index_vertical(9, false).unwrap();
    assert!(up <= 5 && Some(up) == s.text_index_at(x9, y1 + h / 2.0), "{up}");
    assert_eq!(s.text_index_vertical(3, false), Some(0));
    assert_eq!(s.text_index_vertical(9, true), Some(11));
}

#[test]
fn dragging_a_rectangle_makes_a_fixed_box_and_the_outline_options_reach_the_layer() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    s.set_tool_option("outline", Value::String("stroke-fill".into()));
    s.set_tool_option("outline-direction", Value::String("inner".into()));
    s.set_tool_option("outline-cap-style", Value::String("round".into()));
    s.set_tool_option("outline-dash-preset", Value::String("custom".into()));
    s.set_tool_option("outline-dash-pattern", Value::String("5 2.5 junk -1 1".into()));
    let red = gimp_engine::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    s.set_tool_option("outline-color", Value::Color(red));
    // Press at (200, 150), drag to (120, 90): the box is the rectangle between them, whichever corner the drag starts from.
    let at = |p: (f32, f32), t: u64| RawPointer::mouse(p.0, p.1, t);
    s.pointer_down(&at((200.0, 150.0), 2_000_000), Button::Primary);
    s.pointer_moved(&at((160.0, 120.0), 2_020_000));
    // The box is shown while it is dragged out, not only after the release.
    assert!(
        s.host().overlay().shapes.iter().any(|(_, shape)| matches!(shape, app_core::tool::OverlayShape::Rect { from, to } if *from == (160.0, 120.0) && *to == (200.0, 150.0))),
        "a rubber band while dragging"
    );
    s.pointer_moved(&at((120.0, 90.0), 2_040_000));
    s.pointer_up(&at((120.0, 90.0), 2_060_000), Button::Primary);
    settle(&s);
    assert_eq!(s.model().layers.len(), 1, "the dragged box is only a frame until a character is typed");
    type_first(&s, 'T');
    let m = s.model();
    let layer = m.layers.iter().find(|l| l.active).unwrap();
    let t = layer.text.as_ref().unwrap();
    assert_eq!(t.box_size, Some((80.0, 60.0)));
    assert_eq!((layer.offset.x, layer.offset.y, layer.size.w, layer.size.h), (120, 90, 80, 60));
    assert_eq!(t.outline.color, red);
    assert_eq!((t.outline.cap, t.outline.dash), (gimp_engine::TextCap::Round, gimp_engine::TextDash::Custom));
    // Only the numbers that are lengths count (no text, no negative ones).
    assert_eq!(t.outline.dash_pattern(), vec![5.0, 2.5, 1.0]);
    assert_eq!((t.outline.mode, t.outline.direction), (gimp_engine::TextOutlineMode::StrokeFill, gimp_engine::TextOutlineDirection::Inner));
    // Dragging the bottom-right corner of the active box resizes it; the outline options are the layer's own.
    s.set_tool_option("outline-antialias", Value::Bool(false));
    s.pointer_down(&at((205.0, 155.0), 2_500_000), Button::Primary);
    s.pointer_moved(&at((230.0, 170.0), 2_520_000));
    s.pointer_up(&at((240.0, 180.0), 2_540_000), Button::Primary);
    settle(&s);
    let m = s.model();
    let layer = m.layers.iter().find(|l| l.active).unwrap();
    assert_eq!(layer.text.as_ref().unwrap().box_size, Some((115.0, 85.0)));
    assert_eq!((layer.offset.x, layer.offset.y, layer.size.w, layer.size.h), (120, 90, 115, 85));
    // A plain click makes a dynamic box.
    place(&s, (300.0, 250.0), 3);
    assert_eq!(s.model().layers.iter().find(|l| l.active).unwrap().text.as_ref().unwrap().box_size, None);
}

#[test]
fn styling_a_selection_writes_markup_and_typing_keeps_the_styles() {
    use app_core::text_markup::StyleChange;
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    place(&s, (10.0, 10.0), 1);
    s.dispatch(Intent::SetLayerText("abcd".into()));
    settle(&s);
    let markup = |s: &app_core::Session| s.model().layers.iter().find(|l| l.active).unwrap().text.as_ref().unwrap().markup.clone();
    s.dispatch(Intent::StyleLayerText(1, 3, StyleChange::Bold));
    settle(&s);
    assert_eq!(markup(&s).as_deref(), Some("<markup>a<b>bc</b>d</markup>"));
    // Typing inside the bold part is bold; the text and the markup stay in step.
    s.dispatch(Intent::SetLayerText("abXcd".into()));
    settle(&s);
    assert_eq!(markup(&s).as_deref(), Some("<markup>a<b>bXc</b>d</markup>"));
    assert_eq!(active_text(&s).as_deref(), Some("abXcd"));
}

#[test]
fn a_style_pressed_without_a_selection_applies_to_the_next_typed_characters_only() {
    use app_core::text_markup::StyleChange;
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    place(&s, (10.0, 10.0), 1);
    s.dispatch(Intent::SetLayerText("ab".into()));
    settle(&s);
    s.dispatch(Intent::PendingTextStyle(StyleChange::Bold));
    assert!(s.text_style_active(1, 1, StyleChange::Bold));
    s.dispatch(Intent::SetLayerText("aXb".into()));
    settle(&s);
    let markup = |s: &app_core::Session| s.model().layers.iter().find(|l| l.active).unwrap().text.as_ref().unwrap().markup.clone();
    assert_eq!(markup(&s).as_deref(), Some("<markup>a<b>X</b>b</markup>"));
    assert!(!s.text_style_active(1, 1, StyleChange::Bold), "the pending style is used up");
    // The next one is plain again, and a selection shows what it has.
    s.dispatch(Intent::SetLayerText("aXYb".into()));
    settle(&s);
    assert_eq!(markup(&s).as_deref(), Some("<markup>a<b>XY</b>b</markup>"), "typing after bold text continues it, like GtkTextBuffer");
    assert!(s.text_style_active(1, 3, StyleChange::Bold) && !s.text_style_active(0, 3, StyleChange::Bold));
}

#[test]
fn a_click_only_leaves_a_frame_until_a_character_is_typed_and_the_next_click_moves_it() {
    use app_core::tool::{Key, KeyEvent, Mods};
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    click(&s, (50.0, 60.0), 1);
    assert_eq!(s.model().layers.len(), 1, "no layer yet");
    // Another click on empty canvas moves the frame; Escape drops it.
    click(&s, (200.0, 100.0), 2);
    assert_eq!(s.model().layers.len(), 1);
    s.tool_key(&KeyEvent { key: Key::Escape, mods: Mods { shift: false, ctrl: false, alt: false }, pressed: true });
    assert!(!s.text_pending());
    click(&s, (200.0, 100.0), 3);
    type_first(&s, 'a');
    let m = s.model();
    let layer = m.layers.iter().find(|l| l.active).unwrap();
    assert_eq!((m.layers.len(), layer.offset.x, layer.offset.y), (2, 200, 100), "the layer is where the last click put the frame");
    assert_eq!(active_text(&s).as_deref(), Some("a"));
    assert!(!s.text_pending());
    // A click on the layer just made keeps editing it and leaves no frame.
    click(&s, (205.0, 105.0), 4);
    assert!(!s.text_pending());
    assert_eq!(s.model().layers.len(), 2);
}

#[test]
fn a_click_inside_a_dragged_out_frame_keeps_it_and_a_click_outside_moves_it() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    let at = |p: (f32, f32), t: u64| RawPointer::mouse(p.0, p.1, t);
    s.pointer_down(&at((100.0, 100.0), 2_000_000), Button::Primary);
    s.pointer_moved(&at((200.0, 150.0), 2_020_000));
    s.pointer_up(&at((300.0, 200.0), 2_040_000), Button::Primary);
    settle(&s);
    let frame = |s: &app_core::Session| {
        s.host().overlay().shapes.iter().find_map(|(_, shape)| match shape {
            app_core::tool::OverlayShape::Polyline { points, .. } => points.first().copied(),
            _ => None,
        })
    };
    let before = frame(&s);
    assert!(s.text_pending() && before.is_some());
    click(&s, (150.0, 130.0), 3);
    assert!(s.text_pending(), "a click inside the frame keeps it");
    assert_eq!(frame(&s), before, "and does not move it");
    click(&s, (400.0, 300.0), 4);
    assert_ne!(frame(&s), before, "a click outside moves it");
}

#[test]
fn the_handles_reach_as_far_as_they_are_drawn_when_zoomed_out() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    // Zoom 50%: a handle is 10 screen pixels = 20 image pixels. A fixed box (100, 100)-(300, 200).
    let at = |p: (f32, f32), t: u64| {
        let mut r = RawPointer::mouse(p.0, p.1, t);
        r.image_per_screen = 2.0;
        r
    };
    s.pointer_down(&at((100.0, 100.0), 2_000_000), Button::Primary);
    s.pointer_moved(&at((200.0, 150.0), 2_020_000));
    s.pointer_up(&at((300.0, 200.0), 2_040_000), Button::Primary);
    type_first(&s, 'a');
    s.dispatch(Intent::SetLayerText("a".into()));
    settle(&s);
    // The east handle spans x 300..320: 315 is on it only if the pointer's own scale is used.
    s.pointer_down(&at((315.0, 150.0), 3_000_000), Button::Primary);
    s.pointer_moved(&at((365.0, 150.0), 3_020_000));
    settle(&s);
    // The new box is shown while the pointer is still down, not only after the release.
    assert!(s.host().overlay().shapes.iter().any(|(_, sh)| matches!(sh, app_core::tool::OverlayShape::Rect { from, to } if *from == (100.0, 100.0) && *to == (350.0, 200.0))));
    s.pointer_up(&at((415.0, 150.0), 3_040_000), Button::Primary);
    settle(&s);
    let m = s.model();
    let l = m.layers.iter().find(|l| l.active).unwrap();
    assert_eq!(l.size.w, 300, "the box grew by the drag");
}

#[test]
fn deleting_all_the_text_removes_the_layer_and_leaves_its_frame_for_the_next_character() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    place(&s, (40.0, 50.0), 1);
    assert_eq!(s.model().layers.len(), 2);
    s.text_emptied();
    settle(&s);
    assert_eq!(s.model().layers.len(), 1, "the empty text layer is gone");
    assert!(s.text_pending(), "its frame waits for the next character");
    type_first(&s, 'x');
    let m = s.model();
    let l = m.layers.iter().find(|l| l.active).unwrap();
    assert_eq!((m.layers.len(), l.offset.x, l.offset.y), (2, 40, 50), "typing makes a new layer at the same place");
}

#[test]
fn deleting_all_the_text_of_a_fixed_box_leaves_the_same_box() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    let at = |p: (f32, f32), t: u64| RawPointer::mouse(p.0, p.1, t);
    s.pointer_down(&at((100.0, 100.0), 2_000_000), Button::Primary);
    s.pointer_moved(&at((200.0, 150.0), 2_020_000));
    s.pointer_up(&at((300.0, 200.0), 2_040_000), Button::Primary);
    type_first(&s, 'a');
    s.text_emptied();
    settle(&s);
    assert!(s.text_pending());
    type_first(&s, 'b');
    let m = s.model();
    let l = m.layers.iter().find(|l| l.active).unwrap();
    assert_eq!((l.offset.x, l.offset.y, l.size.w, l.size.h), (100, 100, 200, 100));
}

#[test]
fn the_box_handles_resize_from_any_side_and_the_centre_moves_the_box() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    // A fixed box (120, 90)-(280, 210): 160 x 120.
    let at = |p: (f32, f32), t: u64| RawPointer::mouse(p.0, p.1, t);
    s.pointer_down(&at((120.0, 90.0), 2_000_000), Button::Primary);
    s.pointer_moved(&at((200.0, 150.0), 2_020_000));
    s.pointer_up(&at((280.0, 210.0), 2_040_000), Button::Primary);
    type_first(&s, 'T');
    let rect = |s: &app_core::Session| {
        let m = s.model();
        let l = m.layers.iter().find(|l| l.active).unwrap();
        (l.offset.x, l.offset.y, l.size.w, l.size.h)
    };
    assert_eq!(rect(&s), (120, 90, 160, 120));
    let mut t = 3_000_000;
    let mut drag = |from: (f32, f32), to: (f32, f32)| {
        t += 1_000_000;
        s.pointer_down(&at(from, t), Button::Primary);
        s.pointer_moved(&at(to, t + 10_000));
        s.pointer_up(&at(to, t + 20_000), Button::Primary);
        settle(&s);
    };
    // The west edge: the box's left side follows the pointer, the right side stays.
    drag((115.0, 150.0), (95.0, 150.0));
    assert_eq!(rect(&s), (100, 90, 180, 120));
    // The north-east corner: top and right move.
    drag((285.0, 85.0), (305.0, 105.0));
    assert_eq!(rect(&s), (100, 110, 200, 100));
    // The centre moves the whole box and keeps its size.
    drag((200.0, 160.0), (210.0, 140.0));
    assert_eq!(rect(&s), (110, 90, 200, 100));
    assert_eq!(s.model().undo_label.as_deref(), Some("Move Text Layer"));
    // Dragging a side past the opposite one flips the box instead of making it negative.
    drag((105.0, 140.0), (330.0, 140.0));
    assert_eq!(rect(&s), (310, 90, 25, 100));
}

/// 組字中的文字只進畫面的預覽:文件不變,收掉後照常提交。
#[test]
fn the_composed_text_is_previewed_and_leaves_the_document_alone() {
    let s = blank();
    s.set_tool(&ToolId::new(TEXT));
    place(&s, (10.0, 10.0), 1);
    s.preview_preedit(4, 4, "ㄓㄨ");
    settle(&s);
    assert_eq!(active_text(&s).as_deref(), Some("Text"), "the document keeps its text");
    s.preview_preedit(0, 0, "");
    s.dispatch(Intent::SetLayerText("Text中".into()));
    settle(&s);
    assert_eq!(active_text(&s).as_deref(), Some("Text中"), "the preview let go of the document");
}
