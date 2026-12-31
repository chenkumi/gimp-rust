//! 分頁:關閉、還原、覆寫、另存副本。

use super::*;

/// The UI gallery (a development page, see `ui::gallery`) is showing.
#[derive(Clone, Default, PartialEq)]
pub(super) struct GalleryOpen(pub(super) bool);

/// The "discard changes?" question is showing.
#[derive(Clone, Default, PartialEq)]
pub(super) struct CloseOpen(pub(super) bool);

/// What the close question is about.
#[derive(Clone, Default, PartialEq)]
pub(super) enum CloseTarget {
    /// One tab.
    Tab(usize),
    /// File > Revert of one tab.
    Revert(usize),
    /// Every tab (the program stays open).
    AllTabs,
    /// The whole window.
    #[default]
    Window,
}

/// The revision and overview serial of every document that is not the active one (the Images panel's thumbnails).
#[derive(Clone, Default, PartialEq)]
pub(super) struct BackgroundDocs(pub(super) Vec<(u64, u64)>);

/// The tab strip: every document and the index of the active one.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Tabs(pub(super) Vec<Tab>, pub(super) usize);

/// 「Save and close」:存完(不再有未存的修改)才關掉那個分頁。
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct CloseAfterSave(pub(super) Option<usize>);

pub(super) fn save_and_close() {
    global::<CloseOpen>().set(CloseOpen(false));
    let CloseTarget::Tab(i) = global::<CloseTarget>().get() else { return };
    let Some(session) = workspace().sessions().get(i).cloned() else { return };
    workspace().activate(i);
    global::<CloseAfterSave>().set(CloseAfterSave(Some(session.key())));
    refresh_model();
    save_xcf();
}

pub(super) fn close_saved_tab() {
    let Some(key) = global::<CloseAfterSave>().get_untracked().0 else { return };
    let ws = workspace();
    let at = ws.sessions().iter().position(|s| s.key() == key);
    if at.is_none_or(|i| ws.tabs().get(i).is_some_and(|t| !t.dirty)) {
        global::<CloseAfterSave>().set(CloseAfterSave(None));
        if let Some(i) = at {
            ws.close(i);
        }
    }
}

pub(super) fn ask_close(target: CloseTarget) {
    global::<CloseTarget>().set(target);
    global::<CloseOpen>().set(CloseOpen(true));
}

/// Closes the window, asking first when any document has unsaved changes.
pub(super) fn request_close() {
    if workspace().tabs().iter().any(|t| t.dirty) {
        ask_close(CloseTarget::Window);
    } else {
        quit_program();
    }
}

/// Closes one tab (asking first when it has unsaved changes); closing the last one leaves the program open without a document, as GIMP does.
pub(super) fn close_tab(index: usize) {
    let ws = workspace();
    if ws.tabs().get(index).is_some_and(|t| t.dirty) {
        ask_close(CloseTarget::Tab(index));
    } else {
        ws.close(index);
    }
}

/// File > Revert (GIMP's `file_revert_cmd_callback`): loads the file again in the same tab, asking first when there is
/// something to lose.
pub(super) fn ask_revert() {
    let index = global::<Tabs>().get().1;
    if workspace().tabs().get(index).is_some_and(|t| t.dirty) {
        ask_close(CloseTarget::Revert(index));
    } else {
        revert(index);
    }
}

/// Loads in the background; the tab is found again when the file is ready (tabs may have moved meanwhile).
pub(super) fn revert(index: usize) {
    let Some(old) = workspace().sessions().get(index).cloned() else { return };
    let Some(path) = old.revert_path() else {
        global::<FileStatus>().set(FileStatus("There is no file to revert to".into()));
        return;
    };
    global::<FileStatus>().set(FileStatus(format!("Reverting to {}", path.display())));
    spawn_detached(async move {
        let Some(loaded) = load_cancellable(path.clone(), Vec::new()).await else {
            global::<FileStatus>().set(FileStatus("Revert cancelled".into()));
            return;
        };
        let note = match loaded {
            Ok(s) => match workspace().sessions().iter().position(|d| d.is_same(&old)) {
                Some(index) => {
                    workspace().replace(index, s);
                    refresh_model();
                    format!("Reverted to {}", path.display())
                }
                None => "Revert cancelled: the image was closed".to_owned(),
            },
            Err(e) => format!("Revert failed: {e}"),
        };
        global::<FileStatus>().set(FileStatus(note));
    });
}

/// Opens a file as a ready-to-show document without blocking the UI thread.
pub(super) async fn load_session_with(path: std::path::PathBuf, options: Vec<(String, gimp_engine::Value)>) -> Result<Session, String> {
    let loaded = blocking(move || {
        let s = Session::open_with(path, options).map_err(|e| e.to_string())?;
        prepare_session(&s);
        Ok(s)
    })
    .await;
    loaded.unwrap_or_else(|_| Err("the loader stopped unexpectedly".to_owned()))
}

/// File > Overwrite: exports over the imported file.
pub(super) fn overwrite_source() {
    let note = match session().overwrite_path() {
        None => "There is no imported file to overwrite".to_owned(),
        // The same metadata choice as in Export As, so overwriting does not bring back what was left out.
        Some(path) => match session().export_with(path.clone(), global::<ExportChoices>().get_untracked().metadata()) {
            Ok(()) => format!("Exported {}", path.display()),
            Err(e) => format!("Export failed: {e}"),
        },
    };
    global::<FileStatus>().set(FileStatus(note));
}

/// A file name the dialog cannot use; true when it was chosen for saving (GIMP "Extension Mismatch").
#[derive(Clone, Default, PartialEq)]
pub(super) struct Mismatch(pub(super) Option<bool>);

pub(super) fn is_xcf(path: &std::path::Path) -> bool {
    app_core::is_xcf_path(path)
}

pub(super) fn mismatch_dialog() -> impl IntoElement {
    let saving = || global::<Mismatch>().get().0 == Some(true);
    let close = || global::<Mismatch>().set(Mismatch(None));
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "File Extension Mismatch".into(), close))
        .child(text(move || if saving() { "The given filename cannot be used for saving" } else { "The given filename cannot be used for exporting" }.to_owned()).text_color(rgb(TEXT())))
        .child(text(move || if saving() {
            "You can use this dialog to save to the GIMP XCF format. Use File > Export to export to other file formats."
        } else {
            "You can use this dialog to export to various file formats. If you want to save the image to the GIMP XCF format, use File > Save instead."
        }.to_owned()).text_color(rgb(MUTED())))
        .child(button_row()
            .child(chip(|| "Other dialog".into(), || false, move || {
                let was_saving = saving();
                close();
                if was_saving { export_image() } else { save_xcf_as() }
            }))
            .child(primary_chip(|| "OK".into(), close)));
    overlay(|| global::<Mismatch>().get().0.is_some(), "Extension mismatch", close, content)
}

/// File > Save a Copy.
pub(super) fn save_copy() {
    if workspace().is_empty() {
        return;
    }
    spawn_detached(async move {
        let picked = FileDialog::new()
            .title(tr("Save a Copy"))
            .button_label(tr("Save"))
            .file_name(format!("{} copy.xcf", model().doc_name))
            .filter(FileFilter::new(tr("GIMP image"), ["xcf", "gz", "bz2", "xz", "xcfgz", "xcfbz2", "xcfxz"]))
            .save_file()
            .await;
        match picked {
            Ok(Some(mut path)) => {
                if path.extension().is_none() {
                    path.set_extension("xcf");
                }
                if !is_xcf(&path) {
                    return global::<Mismatch>().set(Mismatch(Some(true)));
                }
                global::<FileStatus>().set(FileStatus(String::new()));
                session().save_copy(path);
            }
            Ok(None) => {}
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Save failed: {e}"))),
        }
    });
}

/// File > Close All: every tab, asking first when any has unsaved changes.
pub(super) fn close_all_tabs() {
    if workspace().tabs().iter().any(|t| t.dirty) {
        ask_close(CloseTarget::AllTabs);
    } else {
        close_every_tab();
    }
}

pub(super) fn close_every_tab() {
    let ws = workspace();
    for i in (0..ws.tabs().len()).rev() {
        ws.close(i);
    }
}

pub(super) fn confirm_close() {
    global::<CloseOpen>().set(CloseOpen(false));
    match global::<CloseTarget>().get() {
        CloseTarget::Tab(i) => {
            workspace().close(i);
        }
        CloseTarget::AllTabs => close_every_tab(),
        CloseTarget::Revert(i) => revert(i),
        CloseTarget::Window => quit_program(),
    }
}
