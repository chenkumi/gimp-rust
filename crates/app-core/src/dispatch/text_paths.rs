//! `Session::dispatch` 的一部分:文字與路徑。

use crate::*;

impl Session {
    pub(crate) fn dispatch_text_paths(&self, intent: Intent, name: &'static str, t0: Instant, m: &Model) {
        let doc = self.0.doc;
        let active = m.layers.iter().find(|l| l.active).map(|l| l.id);
        let sync = |cmd: Command| match self.0.engine.execute(cmd) {
            Ok(_) => self.sync_done(name, t0),
            Err(e) => self.fail(e),
        };
        match intent {
            Intent::TextToPath(layer) => self.host().edit("Text to Path", Command::TextToPath { doc, layer, along: None }),
            Intent::TextAlongPath(layer, path) => self.host().edit("Text along Path", Command::TextToPath { doc, layer, along: Some(path) }),
            Intent::SelectFont(name) => {
                self.host().set_font(&name);
                self.edit_model(|m| m.font = name);
                self.restyle_text();
            }
            Intent::SetLayerText(text) => {
                let Some(base) = m.layers.iter().find(|l| l.active).and_then(|l| l.text.clone()) else { return };
                if base.text != text {
                    // The characters typed or kept take their styles along (see `text_markup`).
                    let mut markup = text_markup::after_edit(&base.text, base.markup.as_deref(), &text);
                    let pending = std::mem::take(&mut *self.0.pending_text_style.lock().unwrap());
                    let (lo, inserted) = text_markup::inserted_range(&base.text, &text);
                    if inserted > 0 {
                        for change in pending {
                            if let Some(m) = text_markup::apply(&text, markup.as_deref(), lo, lo + inserted, change) {
                                markup = m;
                            }
                        }
                    }
                    self.set_text(TextParams { text, markup, ..(*base).clone() });
                }
            }
            Intent::StyleLayerText(from, to, change) => {
                let Some(base) = m.layers.iter().find(|l| l.active).and_then(|l| l.text.clone()) else { return };
                if let Some(markup) = text_markup::apply(&base.text, base.markup.as_deref(), from, to, change) {
                    self.set_text(TextParams { markup, ..(*base).clone() });
                }
            }
            Intent::PendingTextStyle(change) => {
                use text_markup::StyleChange as C;
                let mut p = self.0.pending_text_style.lock().unwrap();
                // A toggle pressed twice is off again; a colour replaces the colour.
                let same = |a: &C, b: &C| a == b || matches!((a, b), (C::Color(_), C::Color(_)));
                match p.iter().position(|c| same(c, &change)) {
                    Some(i) if !matches!(change, C::Color(_) | C::Bigger | C::Smaller) => {
                        p.remove(i);
                    }
                    Some(i) if matches!(change, C::Color(_)) => p[i] = change,
                    _ => p.push(change),
                }
            }
            Intent::PathToSelection(path, op) => self.host().edit("Path to Selection", Command::Select { doc, op, shape: SelectionShape::FromPath(path) }),
            Intent::SelectPath(path) => sync(Command::SetActivePath { doc, path }),
            Intent::SetPathVisible(path, visible) => self.host().edit("Path Visibility", Command::SetPathVisible { doc, path, visible }),
            Intent::SetItemColorTag(item, tag) => self.host().edit("Set Item Color Tag", Command::SetItemColorTag { doc, item, tag }),
            Intent::RenamePath(path, name) => self.host().edit("Rename Path", Command::RenamePath { doc, path, name }),
            Intent::DuplicatePath(path) => self.host().edit("Duplicate Path", Command::DuplicatePath { doc, path }),
            Intent::DeletePath(path) => self.host().edit("Delete Path", Command::DeletePath { doc, path }),
            Intent::NewPath => self.host().edit("New Path", Command::AddPath { doc, name: "Path".into(), strokes: Vec::new() }),
            Intent::MovePath(path, by) => self.host().edit("Move Path", Command::MovePath { doc, path, by }),
            Intent::MergeVisiblePaths => self.host().edit("Merge Visible Paths", Command::MergeVisiblePaths { doc }),
            // GIMP's import dialog starts with both "merge" and "scale to fit" off.
            Intent::ImportPaths(ref svg) => {
                // GIMP 的匯入路徑對話框選項 `path-import-merge` / `path-import-scale`(預設都關),放在偏好設定。
                let on = |key: &str| prefs::get(key).is_some_and(|v| v == "true");
                self.host().edit("Import Paths", Command::ImportPaths { doc, svg: svg.clone(), merge: on("path-import-merge"), scale: on("path-import-scale") })
            }
            Intent::FillPath(path) => {
                let Some(layer) = active else { return };
                let color = self.host().foreground();
                self.host().edit("Fill Path", Command::FillPath { doc, layer, path, color });
            }
            Intent::StrokePath(path, width, style) => {
                let Some(layer) = active else { return };
                let color = self.host().foreground();
                self.host().edit("Stroke Path", Command::StrokePath { doc, layer, path, width, color, style });
            }
            Intent::SetPathLock { path, strokes, position, visibility } => self.host().edit("Lock/Unlock Path", Command::SetPathLock { doc, path, strokes, position, visibility }),
            _ => unreachable!("not a text_paths intent: {}", intent.name()),
        }
        self.refresh();
    }
}
