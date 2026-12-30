//! `Session::dispatch` 的一部分:參考線、格線、貼齊與顯示開關。

use crate::*;

impl Session {
    pub(crate) fn dispatch_view(&self, intent: Intent, name: &'static str, t0: Instant) {
        let doc = self.0.doc;
        let sync = |cmd: Command| match self.0.engine.execute(cmd) {
            Ok(_) => self.sync_done(name, t0),
            Err(e) => self.fail(e),
        };
        match intent {
            Intent::AddGuide { orientation, position } => self.add_guide(orientation, position),
            Intent::AddGuidePercent { orientation, percent } => {
                let (w, h) = self.image_size();
                let size = if orientation == gimp_engine::Orientation::Horizontal { h } else { w };
                self.add_guide(orientation, (size as f64 * percent / 100.0) as i32)
            }
            Intent::GuidesFromSelection => self.guides_from_selection(),
            Intent::RemoveAllGuides => {
                let doc = self.0.doc;
                let cmds: Vec<Command> = self.model().guides.iter().map(|g| Command::RemoveGuide { doc, guide: g.id }).collect();
                self.run_guides("Remove Guides", cmds);
            }
            Intent::SnapToGuides(on) => self.set_snap(|m| m.snap_to_guides = on),
            Intent::SnapToGrid(on) => self.set_snap(|m| m.snap_to_grid = on),
            Intent::SnapToCanvas(on) => self.set_snap(|m| m.snap_to_canvas = on),
            Intent::SnapToPath(on) => self.set_snap(|m| m.snap_to_path = on),
            Intent::SnapToBbox(on) => self.set_snap(|m| m.snap_to_bbox = on),
            Intent::SnapToEquidistance(on) => self.set_snap(|m| m.snap_to_equidistance = on),
            Intent::ShowGrid(on) => self.edit_model(|m| m.show_grid = on),
            Intent::ShowAll(on) => self.edit_model(|m| m.show_all = on),
            Intent::SetGrid(grid) => sync(Command::SetGrid { doc, grid }),
            Intent::ShowGuides(show) => {
                self.host().set_hide_guides(!show);
                self.edit_model(|m| m.hide_guides = !show);
            }
            _ => unreachable!("not a view intent: {}", intent.name()),
        }
        self.refresh();
    }
}
