//! Turns raw front-end pointer input into the complete, well-ordered [`PointerEvent`] stream a tool expects, and
//! classifies releases the way GIMP does.
//!
//! Source for the classification: `app/tools/gimptool.c`, `gimp_tool_button_press` / `gimp_tool_button_release` /
//! `gimp_tool_check_click_distance` (GPL-3.0-or-later). What is aligned:
//! - `Click` / `NoMotion` are only produced for tools that `wants_click`; every other tool gets `Normal`.
//! - The click test happens **at release only**: the release is a click when `release_time - press_time <= time` and
//!   the screen distance between press and release is `<= distance` (GIMP leaves on `>` for both, so equality is still
//!   a click). Leaving the circle during the drag and coming back still counts as a click.
//! - On a click the release position is the press position, and if any motion happened a `Move` back to the press
//!   position is emitted first.
//! - `NoMotion` = wants_click, not a click (held too long), and no motion event at all.
//!
//! Not aligned yet: GIMP cancels the release when another mouse button is held (`GDK_BUTTON3_MASK`); NSH's touch
//! events carry no such information. The click time / distance are GTK's defaults (400 ms, 5 px) rather than the
//! platform settings, and those defaults come from GTK's documentation, not from GIMP's source.

use super::event::{Button, Mods, PointerEvent, PointerPhase, PointerSample, PointerSource, ReleaseKind};

/// What the front end knows about one pointer sample.
#[derive(Clone, Debug)]
pub struct RawPointer {
    /// Image coordinates.
    pub pos: (f32, f32),
    /// Physical screen pixels.
    pub screen_pos: (f32, f32),
    pub mods: Mods,
    pub time_us: u64,
    pub source: PointerSource,
    pub pressure: f32,
    pub tilt: (f32, f32),
    pub image_per_screen: f32,
    pub coalesced: Vec<PointerSample>,
}

impl RawPointer {
    /// A mouse sample at 1:1 zoom (image position = screen position).
    pub fn mouse(x: f32, y: f32, time_us: u64) -> Self {
        Self {
            pos: (x, y),
            screen_pos: (x, y),
            mods: Mods::default(),
            time_us,
            source: PointerSource::Mouse,
            pressure: 1.0,
            tilt: (0.0, 0.0),
            image_per_screen: 1.0,
            coalesced: Vec::new(),
        }
    }
}

/// Click time and distance (GTK's `gtk-double-click-time` / `gtk-double-click-distance`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClickRule {
    pub time_us: u64,
    pub distance_px: f32,
}

impl Default for ClickRule {
    fn default() -> Self {
        Self { time_us: 400_000, distance_px: 5.0 }
    }
}

#[derive(Clone, Copy, Debug)]
struct Press {
    pos: (f32, f32),
    screen_pos: (f32, f32),
    time_us: u64,
    moved: bool,
}

#[derive(Clone, Copy, Debug)]
enum State {
    Idle,
    Pressed(Press),
    /// The interaction ended without an `Up` (cancel, tool change); the stale release that follows is ignored.
    Swallow,
}

#[derive(Default)]
pub struct PointerSynth {
    rule: ClickRule,
    wants_click: bool,
    state: Option<State>,
    /// Last press, for `click_count`: time, screen position, count.
    last_down: Option<(u64, (f32, f32), u8)>,
}

impl PointerSynth {
    pub fn new(rule: ClickRule) -> Self {
        Self { rule, ..Self::default() }
    }

    /// From the active tool's [`ToolTraits::wants_click`](super::ToolTraits).
    pub fn set_wants_click(&mut self, wants: bool) {
        self.wants_click = wants;
    }

    pub fn is_pressed(&self) -> bool {
        matches!(self.state, Some(State::Pressed(_)))
    }

    fn state(&self) -> State {
        self.state.unwrap_or(State::Idle)
    }

    fn event(
        phase: PointerPhase,
        raw: &RawPointer,
        pos: (f32, f32),
        screen_pos: (f32, f32),
        button: Option<Button>,
        click_count: u8,
        release: Option<ReleaseKind>,
    ) -> PointerEvent {
        PointerEvent {
            phase,
            pos,
            screen_pos,
            button,
            click_count,
            release,
            mods: raw.mods,
            source: raw.source,
            pressure: raw.pressure,
            tilt: raw.tilt,
            time_us: raw.time_us,
            image_per_screen: raw.image_per_screen,
            coalesced: raw.coalesced.clone(),
        }
    }

    fn dist2(a: (f32, f32), b: (f32, f32)) -> f32 {
        let (dx, dy) = (a.0 - b.0, a.1 - b.1);
        dx * dx + dy * dy
    }

    /// Button went down. Only the primary button reaches tools (secondary / middle are view gestures).
    pub fn down(&mut self, raw: &RawPointer, button: Button) -> Vec<PointerEvent> {
        if button != Button::Primary || self.is_pressed() {
            return Vec::new();
        }
        // A new press while swallowing means the stale release never came: start over.
        let count = match self.last_down {
            Some((t, p, n))
                if raw.time_us.saturating_sub(t) <= self.rule.time_us
                    && Self::dist2(p, raw.screen_pos) <= self.rule.distance_px * self.rule.distance_px =>
            {
                n.saturating_add(1)
            }
            _ => 1,
        };
        self.last_down = Some((raw.time_us, raw.screen_pos, count));
        self.state = Some(State::Pressed(Press { pos: raw.pos, screen_pos: raw.screen_pos, time_us: raw.time_us, moved: false }));
        vec![Self::event(PointerPhase::Down, raw, raw.pos, raw.screen_pos, Some(Button::Primary), count, None)]
    }

    /// Movement while pressed.
    pub fn moved(&mut self, raw: &RawPointer) -> Vec<PointerEvent> {
        if let State::Pressed(mut p) = self.state() {
            p.moved = true;
            self.state = Some(State::Pressed(p));
            return vec![Self::event(PointerPhase::Move, raw, raw.pos, raw.screen_pos, Some(Button::Primary), 0, None)];
        }
        Vec::new()
    }

    /// Button went up.
    pub fn up(&mut self, raw: &RawPointer, button: Button) -> Vec<PointerEvent> {
        if button != Button::Primary {
            return Vec::new();
        }
        match self.state() {
            State::Idle => Vec::new(),
            State::Swallow => {
                self.state = Some(State::Idle);
                Vec::new()
            }
            State::Pressed(p) => {
                self.state = Some(State::Idle);
                let mut out = Vec::new();
                let (release, pos, screen) = if self.wants_click {
                    let in_time = raw.time_us.saturating_sub(p.time_us) <= self.rule.time_us;
                    let in_dist = Self::dist2(p.screen_pos, raw.screen_pos) <= self.rule.distance_px * self.rule.distance_px;
                    if in_time && in_dist {
                        if p.moved {
                            // GIMP: synthesize a motion back to the press position before the release.
                            out.push(Self::event(PointerPhase::Move, raw, p.pos, p.screen_pos, Some(Button::Primary), 0, None));
                        }
                        (ReleaseKind::Click, p.pos, p.screen_pos)
                    } else if !p.moved {
                        (ReleaseKind::NoMotion, raw.pos, raw.screen_pos)
                    } else {
                        (ReleaseKind::Normal, raw.pos, raw.screen_pos)
                    }
                } else {
                    (ReleaseKind::Normal, raw.pos, raw.screen_pos)
                };
                out.push(Self::event(PointerPhase::Up, raw, pos, screen, Some(Button::Primary), 0, Some(release)));
                out
            }
        }
    }

    /// The pointer was taken away (capture lost, window lost focus).
    pub fn lost(&mut self, raw: &RawPointer) -> Vec<PointerEvent> {
        if let State::Pressed(_) = self.state() {
            self.state = Some(State::Swallow);
            return vec![Self::event(PointerPhase::Cancel, raw, raw.pos, raw.screen_pos, None, 0, None)];
        }
        Vec::new()
    }

    /// The active tool changes. A tool in the middle of a drag gets `Cancel`; the new tool never sees the stale `Up`.
    pub fn tool_changed(&mut self, raw: &RawPointer) -> Vec<PointerEvent> {
        self.lost(raw)
    }

    /// The tool dropped the interaction itself (its command failed): the rest of the drag, including the release, is
    /// not for any tool. Unlike [`Self::lost`] nothing is sent.
    pub fn abandon(&mut self) {
        if self.is_pressed() {
            self.state = Some(State::Swallow);
        }
    }

    /// Movement with no button pressed.
    pub fn hover(&mut self, raw: &RawPointer) -> Vec<PointerEvent> {
        if let State::Idle = self.state() {
            return vec![Self::event(PointerPhase::Hover, raw, raw.pos, raw.screen_pos, None, 0, None)];
        }
        Vec::new()
    }

    /// Mouse-event path (no press event): the first move with the button held starts the interaction.
    pub fn mouse_pressed_move(&mut self, raw: &RawPointer, button: Button) -> Vec<PointerEvent> {
        if button != Button::Primary {
            return Vec::new();
        }
        match self.state() {
            State::Pressed(_) => self.moved(raw),
            // Still the drag the tool no longer owns: wait for its release.
            State::Swallow => Vec::new(),
            State::Idle => self.down(raw, button),
        }
    }

    /// Mouse-event path: a release with no earlier press means a click that never moved.
    pub fn mouse_released(&mut self, raw: &RawPointer, button: Button) -> Vec<PointerEvent> {
        if button != Button::Primary {
            return Vec::new();
        }
        let mut out = Vec::new();
        if matches!(self.state(), State::Idle) {
            out.extend(self.down(raw, button));
        }
        out.extend(self.up(raw, button));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1000;

    fn at(x: f32, y: f32, t_ms: u64) -> RawPointer {
        RawPointer::mouse(x, y, t_ms * MS)
    }

    fn synth(wants_click: bool) -> PointerSynth {
        let mut s = PointerSynth::new(ClickRule::default());
        s.set_wants_click(wants_click);
        s
    }

    fn phases(v: &[PointerEvent]) -> Vec<PointerPhase> {
        v.iter().map(|e| e.phase).collect()
    }

    fn release(v: &[PointerEvent]) -> Option<ReleaseKind> {
        v.iter().find(|e| e.phase == PointerPhase::Up).and_then(|e| e.release)
    }

    #[test]
    fn an_up_with_no_earlier_press_is_a_down_and_an_up() {
        let mut s = synth(true);
        let ev = s.mouse_released(&at(10.0, 20.0, 0), Button::Primary);
        assert_eq!(phases(&ev), [PointerPhase::Down, PointerPhase::Up]);
        assert_eq!(release(&ev), Some(ReleaseKind::Click));
        assert_eq!(ev[1].pos, (10.0, 20.0));
    }

    #[test]
    fn a_tool_that_does_not_want_clicks_always_gets_a_normal_release() {
        // GIMP classifies only for wants_click tools; the wand (no wants_click) sees Normal even with no motion.
        let mut s = synth(false);
        let ev = s.mouse_released(&at(10.0, 20.0, 0), Button::Primary);
        assert_eq!(release(&ev), Some(ReleaseKind::Normal));
        let mut s = synth(false);
        s.down(&at(0.0, 0.0, 0), Button::Primary);
        assert_eq!(release(&s.up(&at(0.0, 0.0, 10), Button::Primary)), Some(ReleaseKind::Normal));
    }

    #[test]
    fn the_first_pressed_move_starts_the_interaction() {
        let mut s = synth(false);
        let ev = s.mouse_pressed_move(&at(5.0, 5.0, 0), Button::Primary);
        assert_eq!(phases(&ev), [PointerPhase::Down]);
        assert!(s.is_pressed());
    }

    #[test]
    fn later_pressed_moves_are_moves() {
        let mut s = synth(false);
        s.mouse_pressed_move(&at(5.0, 5.0, 0), Button::Primary);
        for i in 1..4 {
            let ev = s.mouse_pressed_move(&at(5.0 + i as f32 * 10.0, 5.0, i * 8), Button::Primary);
            assert_eq!(phases(&ev), [PointerPhase::Move]);
        }
    }

    #[test]
    fn a_release_beyond_the_distance_is_normal() {
        let mut s = synth(true);
        s.down(&at(0.0, 0.0, 0), Button::Primary);
        s.moved(&at(30.0, 0.0, 8));
        let ev = s.up(&at(30.0, 0.0, 16), Button::Primary);
        assert_eq!(phases(&ev), [PointerPhase::Up]);
        assert_eq!(release(&ev), Some(ReleaseKind::Normal));
        assert_eq!(ev[0].pos, (30.0, 0.0));
    }

    #[test]
    fn a_release_within_click_distance_is_a_click_at_the_press_position() {
        let mut s = synth(true);
        s.down(&at(100.0, 100.0, 0), Button::Primary);
        s.moved(&at(102.0, 101.0, 8));
        let ev = s.up(&at(102.0, 101.0, 16), Button::Primary);
        // A motion back to the press position, then the release there.
        assert_eq!(phases(&ev), [PointerPhase::Move, PointerPhase::Up]);
        assert_eq!(ev[0].pos, (100.0, 100.0));
        assert_eq!(ev[1].pos, (100.0, 100.0));
        assert_eq!(release(&ev), Some(ReleaseKind::Click));
    }

    #[test]
    fn a_click_without_motion_has_no_synthesized_move() {
        let mut s = synth(true);
        s.down(&at(7.0, 7.0, 0), Button::Primary);
        let ev = s.up(&at(7.0, 7.0, 50), Button::Primary);
        assert_eq!(phases(&ev), [PointerPhase::Up]);
        assert_eq!(release(&ev), Some(ReleaseKind::Click));
    }

    #[test]
    fn the_distance_threshold_is_inclusive_and_euclidean() {
        // Exactly 5 px (3-4-5 triangle) is still a click; 5.1 px is not. Manhattan distance would call (3,4) 7.
        let mut s = synth(true);
        s.down(&at(0.0, 0.0, 0), Button::Primary);
        s.moved(&at(3.0, 4.0, 8));
        assert_eq!(release(&s.up(&at(3.0, 4.0, 16), Button::Primary)), Some(ReleaseKind::Click));

        let mut s = synth(true);
        s.down(&at(0.0, 0.0, 0), Button::Primary);
        s.moved(&at(3.0, 4.1, 8));
        assert_eq!(release(&s.up(&at(3.0, 4.1, 16), Button::Primary)), Some(ReleaseKind::Normal));
    }

    #[test]
    fn the_time_threshold_is_inclusive() {
        let mut s = synth(true);
        s.down(&at(0.0, 0.0, 0), Button::Primary);
        s.moved(&at(1.0, 0.0, 100));
        assert_eq!(release(&s.up(&at(1.0, 0.0, 400), Button::Primary)), Some(ReleaseKind::Click));

        let mut s = synth(true);
        s.down(&at(0.0, 0.0, 0), Button::Primary);
        s.moved(&at(1.0, 0.0, 100));
        assert_eq!(release(&s.up(&at(1.0, 0.0, 401), Button::Primary)), Some(ReleaseKind::Normal));
    }

    #[test]
    fn holding_still_past_the_click_time_is_no_motion() {
        let mut s = synth(true);
        s.down(&at(0.0, 0.0, 0), Button::Primary);
        let ev = s.up(&at(0.0, 0.0, 900), Button::Primary);
        assert_eq!(release(&ev), Some(ReleaseKind::NoMotion));
    }

    #[test]
    fn leaving_the_click_circle_and_coming_back_is_still_a_click() {
        // GIMP checks the distance at release only.
        let mut s = synth(true);
        s.down(&at(0.0, 0.0, 0), Button::Primary);
        s.moved(&at(50.0, 0.0, 8));
        s.moved(&at(1.0, 0.0, 16));
        assert_eq!(release(&s.up(&at(1.0, 0.0, 24), Button::Primary)), Some(ReleaseKind::Click));
    }

    #[test]
    fn a_cancel_is_followed_by_nothing_and_the_stale_up_is_ignored() {
        let mut s = synth(true);
        s.down(&at(0.0, 0.0, 0), Button::Primary);
        s.moved(&at(40.0, 0.0, 8));
        let ev = s.lost(&at(40.0, 0.0, 16));
        assert_eq!(phases(&ev), [PointerPhase::Cancel]);
        assert!(!s.is_pressed());
        assert!(s.up(&at(40.0, 0.0, 24), Button::Primary).is_empty());
        // And the next interaction is normal.
        assert_eq!(phases(&s.down(&at(1.0, 1.0, 500), Button::Primary)), [PointerPhase::Down]);
    }

    #[test]
    fn losing_the_pointer_when_nothing_is_pressed_does_nothing() {
        let mut s = synth(false);
        assert!(s.lost(&at(0.0, 0.0, 0)).is_empty());
    }

    #[test]
    fn secondary_and_middle_buttons_never_reach_tools() {
        let mut s = synth(true);
        for b in [Button::Secondary, Button::Middle] {
            assert!(s.down(&at(0.0, 0.0, 0), b).is_empty());
            assert!(s.mouse_pressed_move(&at(5.0, 0.0, 8), b).is_empty());
            assert!(s.up(&at(5.0, 0.0, 16), b).is_empty());
            assert!(s.mouse_released(&at(5.0, 0.0, 16), b).is_empty());
        }
        assert!(!s.is_pressed());
    }

    #[test]
    fn switching_tools_mid_drag_cancels_the_old_tool_and_hides_the_up_from_the_new_one() {
        let mut s = synth(false);
        s.down(&at(0.0, 0.0, 0), Button::Primary);
        s.moved(&at(10.0, 0.0, 8));
        let ev = s.tool_changed(&at(10.0, 0.0, 16));
        assert_eq!(phases(&ev), [PointerPhase::Cancel]);
        s.set_wants_click(true); // the new tool
        assert!(s.up(&at(10.0, 0.0, 24), Button::Primary).is_empty());
    }

    #[test]
    fn switching_tools_with_nothing_pressed_sends_nothing() {
        let mut s = synth(false);
        assert!(s.tool_changed(&at(0.0, 0.0, 0)).is_empty());
    }

    #[test]
    fn a_pressed_move_after_a_cancel_waits_for_the_release() {
        // The mouse path keeps reporting "button held" moves for a drag the tool no longer owns.
        let mut s = synth(false);
        s.mouse_pressed_move(&at(0.0, 0.0, 0), Button::Primary);
        s.lost(&at(0.0, 0.0, 8));
        assert!(s.mouse_pressed_move(&at(9.0, 0.0, 16), Button::Primary).is_empty());
        assert!(s.up(&at(9.0, 0.0, 24), Button::Primary).is_empty());
        assert_eq!(phases(&s.mouse_pressed_move(&at(9.0, 0.0, 600), Button::Primary)), [PointerPhase::Down]);
    }

    #[test]
    fn hover_is_only_reported_while_idle() {
        let mut s = synth(false);
        assert_eq!(phases(&s.hover(&at(1.0, 1.0, 0))), [PointerPhase::Hover]);
        s.down(&at(1.0, 1.0, 8), Button::Primary);
        assert!(s.hover(&at(2.0, 2.0, 16)).is_empty());
        s.up(&at(2.0, 2.0, 24), Button::Primary);
        assert_eq!(phases(&s.hover(&at(3.0, 3.0, 32))), [PointerPhase::Hover]);
    }

    #[test]
    fn click_count_grows_for_presses_within_time_and_distance() {
        let mut s = synth(true);
        let n = |s: &mut PointerSynth, x: f32, t: u64| {
            let d = s.down(&at(x, 0.0, t), Button::Primary);
            s.up(&at(x, 0.0, t + 10), Button::Primary);
            d[0].click_count
        };
        assert_eq!(n(&mut s, 0.0, 0), 1);
        assert_eq!(n(&mut s, 2.0, 200), 2);
        assert_eq!(n(&mut s, 1.0, 300), 3);
        // Too far from the last press: restarts at 1.
        assert_eq!(n(&mut s, 50.0, 400), 1);
        // Too late: restarts at 1.
        assert_eq!(n(&mut s, 50.0, 1000), 1);
    }

    #[test]
    fn a_duplicate_down_while_pressed_is_ignored() {
        let mut s = synth(false);
        assert_eq!(s.down(&at(0.0, 0.0, 0), Button::Primary).len(), 1);
        assert!(s.down(&at(1.0, 1.0, 8), Button::Primary).is_empty());
    }

    #[test]
    fn samples_and_modifiers_pass_through() {
        let mut s = synth(false);
        let mut raw = at(0.0, 0.0, 0);
        raw.mods = Mods { shift: true, ctrl: false, alt: false };
        s.down(&raw, Button::Primary);
        let mut mv = at(4.0, 0.0, 8);
        mv.pressure = 0.7;
        mv.tilt = (10.0, -5.0);
        mv.source = PointerSource::Pen;
        mv.coalesced = vec![PointerSample { pos: (2.0, 0.0), pressure: 0.5, tilt: (0.0, 0.0), time_us: 4 * MS }];
        let ev = s.moved(&mv);
        assert_eq!(ev[0].pressure, 0.7);
        assert_eq!(ev[0].tilt, (10.0, -5.0));
        assert_eq!(ev[0].source, PointerSource::Pen);
        assert_eq!(ev[0].coalesced.len(), 1);
        assert_eq!(ev[0].coalesced[0].pos, (2.0, 0.0));
        let up = s.up(&raw, Button::Primary);
        assert!(up[0].mods.shift);
    }

    #[test]
    fn the_touch_path_gives_down_moves_and_up_in_order() {
        let mut s = synth(true);
        let mut all = Vec::new();
        all.extend(s.down(&at(0.0, 0.0, 0), Button::Primary));
        all.extend(s.moved(&at(20.0, 0.0, 8)));
        all.extend(s.moved(&at(40.0, 0.0, 16)));
        all.extend(s.up(&at(40.0, 0.0, 24), Button::Primary));
        assert_eq!(phases(&all), [PointerPhase::Down, PointerPhase::Move, PointerPhase::Move, PointerPhase::Up]);
        assert_eq!(release(&all), Some(ReleaseKind::Normal));
    }
}
