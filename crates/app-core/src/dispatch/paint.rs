//! `Session::dispatch` 的一部分:填色、描繪、濾鏡與復原。

use crate::*;

impl Session {
    pub(crate) fn dispatch_paint(&self, intent: Intent, name: &'static str, t0: Instant, m: &Model) {
        let s = &self.0;
        let doc = self.0.doc;
        let active = m.layers.iter().find(|l| l.active).map(|l| l.id);
        let sync = |cmd: Command| match self.0.engine.execute(cmd) {
            Ok(_) => self.sync_done(name, t0),
            Err(e) => self.fail(e),
        };
        match intent {
            Intent::ClearUndoHistory => match self.0.engine.clear_history(doc) {
                Ok(()) => self.sync_done(intent.name(), t0),
                Err(e) => self.fail(e),
            },
            // Queued behind whatever is still running, so they apply to what the user saw them follow.
            Intent::Undo => self.measure_commit(name, || self.host().undo()),
            Intent::Redo => self.measure_commit(name, || self.host().redo()),
            Intent::GotoHistory(id) => self.measure_commit(name, || self.host().goto_history(id)),
            Intent::Blur | Intent::Invert => {
                let Some(layer) = active else { return };
                if s.task.lock().unwrap().is_some() {
                    self.fail("a task is already running");
                    return;
                }
                let filter = if matches!(intent, Intent::Blur) {
                    let mut c = ProcedureCall::new("gimp:gaussian-blur");
                    c.args.push(("radius".into(), Value::Float(m.blur_radius)));
                    c
                } else {
                    ProcedureCall::new("gimp:invert")
                };
                let label = if matches!(intent, Intent::Blur) { "Blur" } else { "Invert" };
                self.start_task(label, Command::ApplyFilter { doc, layer, filter, region: None }, name, t0);
            }
            // Colors > Hot with "Create a new layer" adds a layer instead of changing the active one.
            Intent::ApplyProcedure { name: "gimp:hot", ref args, .. } if args.iter().any(|&(k, v)| k == "mask-only" && v != 0.0) => {
                let value = |key| args.iter().find(|a| a.0 == key).map_or(0.0, |a| a.1);
                self.hot_on_new_layer(value("mode"), value("action"));
            }
            Intent::ApplyProcedure { label, name: proc, args } => {
                let Some(command) = self.procedure_command(proc, args) else { return };
                self.start_task(label, command, name, t0);
            }
            Intent::GeglGraph(pipeline) => {
                let Some(layer) = self.model().layers.iter().find(|l| l.active).map(|l| l.id) else { return };
                let filter = ProcedureCall { name: "gimp:gegl-graph".into(), args: vec![("string".into(), Value::String(pipeline))] };
                self.start_task("GEGL Graph", Command::ApplyFilter { doc: self.0.doc, layer, filter, region: None }, name, t0);
            }
            Intent::BorderAverage { thickness, exponent } => {
                self.border_average(thickness, exponent);
            }
            Intent::DifferenceClouds { seed, detail, tileable, turbulent, x_size, y_size } => {
                self.difference_clouds(seed, detail, tileable, turbulent, x_size, y_size);
            }
            Intent::FillWithPattern => {
                let Some(layer) = active else { return };
                let Some(pattern) = resources::pattern(&m.pattern) else { return };
                let fill = Command::PatternFill { doc, layer, at: None, also: Vec::new(), pattern, opacity: 1.0, options: Default::default(), mode: Default::default(), border: None };
                self.host().edit("Fill with Pattern", fill);
            }
            Intent::DropColor(color) => {
                let before = self.host().foreground();
                self.host().set_foreground(color);
                self.dispatch(Intent::FillWithColor { foreground: true });
                self.host().set_foreground(before);
            }
            Intent::DropPattern(name) => {
                let before = std::mem::replace(&mut self.0.model.lock().unwrap().pattern, name);
                self.dispatch(Intent::FillWithPattern);
                self.0.model.lock().unwrap().pattern = before;
            }
            Intent::StrokeWithPaint(source, emulate_dynamics) => {
                let Some(layer) = active else { return };
                let (fg, o) = {
                    let h = self.host();
                    (h.foreground(), h.options(&tool::ToolId::new(tool::builtin::paint::PAINTBRUSH)).cloned().unwrap_or_default())
                };
                let brush = tool::builtin::paint::stroke_brush(&o, fg);
                self.host().edit("Stroke", Command::StrokeWithBrush { doc, layer, source, brush, emulate_dynamics });
            }
            // With a channel as the edit target, filling and clearing paint the channel like they paint a mask.
            Intent::FillWithColor { foreground } if m.channels.iter().any(|c| c.active) => {
                let Some(channel) = m.channels.iter().find(|c| c.active).map(|c| c.id) else { return };
                let c = if foreground { self.host().foreground() } else { self.host().background() };
                let value = ((0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b).clamp(0.0, 1.0) * c.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                sync(Command::FillChannel { doc, channel, value })
            }
            Intent::Clear if m.channels.iter().any(|c| c.active) => {
                let Some(channel) = m.channels.iter().find(|c| c.active).map(|c| c.id) else { return };
                sync(Command::FillChannel { doc, channel, value: 0 })
            }
            // With the mask as the edit target, filling and clearing paint the mask: the colour's luminance, 0 for Clear.
            Intent::FillWithColor { foreground } if m.layers.iter().any(|l| l.active && l.has_mask && l.mask_edit) => {
                let Some(layer) = active else { return };
                let c = if foreground { self.host().foreground() } else { self.host().background() };
                // `gimp_drawable_edit_fill` on a mask: the colour converted to grey (Rec. 709 luminance of the stored values).
                let value = ((0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b).clamp(0.0, 1.0) * c.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                sync(Command::FillMask { doc, layer, value })
            }
            Intent::Clear if m.layers.iter().any(|l| l.active && l.has_mask && l.mask_edit) => {
                let Some(layer) = active else { return };
                sync(Command::FillMask { doc, layer, value: 0 })
            }
            Intent::FillWithColor { foreground } => {
                let Some(layer) = active else { return };
                let color = if foreground { self.host().foreground() } else { self.host().background() };
                let label = if foreground { "Fill with Foreground Color" } else { "Fill with Background Color" };
                // GIMP fills with Normal mode, so a colour with alpha composites like a brush stroke does.
                let fill = Command::BucketFill { doc, layer, at: None, also: Vec::new(), color, opacity: 1.0, options: Default::default(), mode: Default::default(), border: None };
                self.host().edit(label, fill);
            }
            Intent::FillSelectionOutline => {
                let Some(layer) = active else { return };
                let color = self.host().foreground();
                self.host().edit("Fill Selection Outline", Command::FillSelectionOutline { doc, layer, color });
            }
            Intent::StrongUndo | Intent::StrongRedo => {
                let redo = matches!(intent, Intent::StrongRedo);
                if let Some(state) = strong_target(&m.history, m.history_initial, m.history_current, redo) {
                    self.host().goto_history(state);
                }
            }
            Intent::FillSelectionOutlineBackground => {
                let Some(layer) = active else { return };
                let color = self.host().background();
                self.host().edit("Fill Selection Outline", Command::FillSelectionOutline { doc, layer, color });
            }
            Intent::Clear => {
                let Some(layer) = active else { return };
                // `gimp_drawable_edit_clear`: transparent with an alpha channel, the background colour without one.
                if m.layers.iter().any(|l| l.id == layer && !l.has_alpha) {
                    let color = self.host().background();
                    let fill = Command::BucketFill { doc, layer, at: None, also: Vec::new(), color, opacity: 1.0, options: Default::default(), mode: Default::default(), border: None };
                    return self.host().edit("Clear", fill);
                }
                let color = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
                self.host().edit("Clear", Command::Fill { doc, layer, color });
            }
            Intent::StrokeSelection { width, style } => {
                let Some(layer) = active else { return };
                let color = self.host().foreground();
                self.host().edit("Stroke Selection", Command::StrokeSelection { doc, layer, width, color, style });
            }
            Intent::CancelTask => {
                if let Some(id) = *s.task.lock().unwrap() {
                    s.engine.cancel(id);
                } else {
                    self.host().cancel_running();
                }
            }
            Intent::PickBrush(name) => self.pick_brush(&name),
            Intent::SetMirror(m) => self.set_mirror(m),
            Intent::SetBlurRadius(v) => self.edit_model(|m| m.blur_radius = v.clamp(1.0, 100.0)),
            _ => unreachable!("not a paint intent: {}", intent.name()),
        }
        self.refresh();
    }
}
