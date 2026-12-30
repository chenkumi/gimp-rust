//! `Session::dispatch` 的一部分:剪貼簿與具名緩衝區。

use crate::*;

impl Session {
    pub(crate) fn dispatch_clipboard(&self, intent: Intent, name: &'static str, t0: Instant, m: &Model) {
        let s = &self.0;
        let doc = self.0.doc;
        let active = m.layers.iter().find(|l| l.active).map(|l| l.id);
        let sync = |cmd: Command| match self.0.engine.execute(cmd) {
            Ok(_) => self.sync_done(name, t0),
            Err(e) => self.fail(e),
        };
        match intent {
            Intent::Copy => {
                let Some(layer) = active else { return };
                sync(Command::Copy { doc, layer })
            }
            Intent::CopyVisible => sync(Command::CopyVisible { doc }),
            Intent::CopyNamed { name, cut, visible } => {
                let layer = if visible { None } else { active };
                if !visible && layer.is_none() {
                    return;
                }
                match s.engine.execute(Command::CopyNamed { doc, layer, name }) {
                    Ok(_) if cut => self.dispatch(Intent::Clear),
                    Ok(_) => {}
                    Err(e) => self.fail(e.to_string()),
                }
            }
            Intent::PasteNamed { name, floating } => sync(Command::PasteNamed { doc, name, floating, in_place: false }),
            Intent::PasteNamedInPlace(name) => sync(Command::PasteNamed { doc, name, floating: false, in_place: true }),
            Intent::PasteNamedInto(name) => sync(Command::PasteNamedInto { doc, name, in_place: false }),
            Intent::Cut => {
                let Some(layer) = active else { return };
                match s.engine.execute(Command::Copy { doc, layer }) {
                    Ok(_) => self.dispatch(Intent::Clear),
                    Err(e) => self.fail(e),
                }
            }
            Intent::Paste { floating, in_place } => sync(Command::Paste { doc, floating, in_place }),
            Intent::PasteInto => sync(Command::PasteInto { doc, in_place: false }),
            Intent::PasteIntoInPlace => sync(Command::PasteInto { doc, in_place: true }),
            Intent::PasteInView { floating, view } => sync(Command::PasteInView { doc, floating, view }),
            _ => unreachable!("not a clipboard intent: {}", intent.name()),
        }
        self.refresh();
    }
}
