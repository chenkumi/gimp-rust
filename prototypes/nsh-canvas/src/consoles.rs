//! 錯誤主控台、裝置狀態與儀表板。

use super::*;

/// What the status bar has said this run, oldest first (GIMP's Error Console).
#[derive(Clone, Default, PartialEq)]
pub(super) struct MessageLog(pub(super) Vec<(bool, String)>);

/// Error Console > Errors only.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct ErrorsOnly(pub(super) bool);

pub(super) fn message_text() -> String {
    let errors_only = global::<ErrorsOnly>().get().0;
    global::<MessageLog>().get().0.iter().filter(|m| m.0 || !errors_only).map(|m| app_core::i18n::tr(&m.1)).collect::<Vec<_>>().join("\n")
}

pub(super) fn save_messages() {
    let text = message_text();
    spawn_detached(async move {
        let picked = FileDialog::new().title(tr("Save Error Log")).button_label(tr("Save")).file_name("gimp-rust-messages.txt").filter(FileFilter::new(tr("Text"), ["txt", "log"])).save_file().await;
        let result = match picked {
            Ok(Some(path)) => std::fs::write(path, text).map_err(|e| e.to_string()),
            Ok(None) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = result {
            global::<FileStatus>().set(FileStatus(format!("Save failed: {e}")));
        }
    });
}

pub(super) const MESSAGE_LOG_MAX: usize = 200;

/// Records every new status message. The progress notes ("Opening …") are messages too, as in GIMP's console.
pub(super) fn collect_messages() {
    let record = |error: bool, message: String| {
        let mut log = global::<MessageLog>().get_untracked().0;
        if !message.is_empty() && log.last().map(|m| &m.1) != Some(&message) {
            log.push((error, message));
            log.drain(..log.len().saturating_sub(MESSAGE_LOG_MAX));
            global::<MessageLog>().set(MessageLog(log));
        }
    };
    // 應用層的訊息都是失敗原因;狀態列文字只有寫著失敗的算錯誤。
    effect(move || {
        let status = global::<FileStatus>().get().0;
        record(status.contains("failed") || status.contains("Cannot"), status)
    });
    effect(move || record(true, model().message.unwrap_or_default()));
}

pub(super) fn error_console_section() -> impl IntoElement {
    view().flex_col().child(hairline()).child(section_header("Error Console", 8388608)).child(when(
        || !folded(8388608),
        || {
            view()
                .flex_col()
                .child(panel::dock_body().child(text(message_text).text_color(rgb(TEXT()))))
                .child(
                    panel::dock_bar()
                        .child(panel::panel_chip(|| "Errors only".into(), || global::<ErrorsOnly>().get().0, || global::<ErrorsOnly>().set(ErrorsOnly(!global::<ErrorsOnly>().get_untracked().0))))
                        .child(panel::panel_chip(|| "Save…".into(), || false, save_messages))
                        .child(panel::panel_chip(|| "Clear".into(), || false, || global::<MessageLog>().set(MessageLog::default()))),
                )
        },
    ))
}

/// The device of the last pointer input on the canvas.
#[derive(Clone, PartialEq)]
pub(super) struct LastDevice(pub(super) &'static str);

impl Default for LastDevice {
    fn default() -> Self {
        LastDevice("Mouse")
    }
}

/// A label and its value, one row of the diagnostic panels.
pub(super) fn stat_row(label: &'static str, value: impl Fn() -> String + 'static) -> impl IntoElement {
    view()
        .flex_row()
        .justify_between()
        .gap(px(GAP))
        .child(text(move || label.to_owned()).text_color(rgb(MUTED())))
        .child(text(value).text_color(rgb(TEXT())))
}

/// GIMP's Device Status: the tool and what it paints with. There is one shared context, so only the last device used
/// is listed.
pub(super) fn device_status_section() -> impl IntoElement {
    let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    view().flex_col().child(hairline()).child(section_header("Device Status", 16777216)).child(when(
        || !folded(16777216),
        move || {
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(stat_row("Device", || global::<LastDevice>().get().0.to_owned()))
                .child(stat_row("Tool", || {
                    let id = model().tool_id;
                    session().tools().into_iter().find(|t| Some(&t.id) == id.as_ref()).map(|t| t.label.to_string()).unwrap_or_default()
                }))
                .child(stat_row("Foreground", move || hex(model().foreground)))
                .child(stat_row("Background", move || hex(model().background)))
                .child(stat_row("Brush", || model().brush_name))
                .child(stat_row("Pattern", || model().pattern))
                .child(stat_row("Gradient", || model().gradient))
        },
    ))
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Usage {
    pub(super) stats: sysstat::Stats,
    /// Share of all processors since the previous reading, in percent.
    pub(super) cpu: f32,
}

/// Reads the process and system numbers; the CPU share is over the time since its previous reading.
#[derive(Default)]
pub(super) struct Sampler(std::cell::Cell<Option<(Instant, u64)>>);

impl Sampler {
    pub(super) fn read(&self) -> Option<Usage> {
        let stats = sysstat::read()?;
        let processors = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
        let now = Instant::now();
        let cpu = self.0.replace(Some((now, stats.cpu_time))).map_or(0.0, |(t, busy)| {
            let elapsed = now.duration_since(t).as_secs_f32().max(1e-3);
            (stats.cpu_time.saturating_sub(busy) as f32 / 1e7 / elapsed / processors * 100.0).min(100.0)
        });
        Some(Usage { stats, cpu })
    }
}

/// Whether the Dashboard is writing its numbers to a file.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Recording(pub(super) bool);

struct Log {
    file: std::fs::File,
    started: Instant,
    sampler: Sampler,
}

thread_local!(static LOG: RefCell<Option<Log>> = const { RefCell::new(None) });

/// GIMP 的儀表板記錄(`gimp_dashboard_log_*`)寫的是綁定它內部變數的 XML;這裡是簡化版:面板上的數值每秒一列 CSV。
fn start_recording() {
    let started = Instant::now();
    spawn_detached(async move {
        let picked = FileDialog::new().title(tr("Record Dashboard")).button_label(tr("Save")).file_name("dashboard.csv").filter(FileFilter::new(tr("CSV"), ["csv"])).save_file().await;
        let opened = match picked {
            Ok(Some(path)) => std::fs::File::create(path).and_then(|mut file| {
                use std::io::Write;
                writeln!(file, "seconds,memory_used,memory_available,memory_size,cpu_percent,display_cache,compositing_cache,storage_tiles,undo_steps").map(|_| Some(file))
            }).map_err(|e| e.to_string()),
            Ok(None) => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        match opened {
            Ok(Some(file)) => {
                LOG.with_borrow_mut(|log| *log = Some(Log { file, started, sampler: Sampler::default() }));
                global::<Recording>().set(Recording(true));
                record_sample();
            }
            Ok(None) => {}
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Recording failed: {e}"))),
        }
    });
}

fn stop_recording() {
    LOG.with_borrow_mut(|log| *log = None);
    global::<Recording>().set(Recording(false));
}

/// Appends one row while recording; called every second by the app, whether or not the Dashboard is shown.
pub(super) fn record_sample() {
    let failed = LOG.with_borrow_mut(|log| {
        use std::io::Write;
        let log = log.as_mut()?;
        let Usage { stats, cpu } = log.sampler.read()?;
        let (display, prefix, tiles) = (!no_document()).then(|| session().cache_usage()).flatten().unwrap_or_default();
        let undo = model().history.len();
        writeln!(log.file, "{:.1},{},{},{},{cpu:.1},{display},{prefix},{tiles},{undo}", log.started.elapsed().as_secs_f32(), stats.used, stats.available, stats.total).err()
    });
    if let Some(e) = failed {
        stop_recording();
        global::<FileStatus>().set(FileStatus(format!("Recording failed: {e}")));
    }
}

/// GIMP's Dashboard, the groups this program has: memory, CPU, the tile caches and the undo history. No swap.
pub(super) fn dashboard_section() -> impl IntoElement {
    let size = |b: u64| format!("{:.0} MB", b as f64 / 1_048_576.0);
    view().flex_col().child(hairline()).child(section_header("Dashboard", 33554432)).child(when(
        || !folded(33554432),
        move || {
            let sampler = Sampler::default();
            let sample = move || {
                if let Some(usage) = sampler.read() {
                    global::<Usage>().set(usage);
                }
            };
            sample();
            set_interval(Duration::from_secs(1), sample);
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(stat_row("Memory used", move || size(global::<Usage>().get().stats.used)))
                .child(stat_row("Memory available", move || size(global::<Usage>().get().stats.available)))
                .child(stat_row("Memory size", move || size(global::<Usage>().get().stats.total)))
                .child(stat_row("CPU usage", || format!("{:.0} %", global::<Usage>().get().cpu)))
                .child(stat_row("Display cache", move || cache_row(0, size)))
                .child(stat_row("Compositing cache", move || cache_row(1, size)))
                .child(stat_row("Storage tiles", move || cache_row(2, size)))
                .child(stat_row("Undo steps", || model().history.len().to_string()))
                .child(panel::dock_bar().child(panel::panel_chip(
                    || if global::<Recording>().get().0 { "Stop recording".into() } else { "Record…".into() },
                    || global::<Recording>().get().0,
                    || if global::<Recording>().get_untracked().0 { stop_recording() } else { start_recording() },
                )))
        },
    ))
}

/// Dashboard 的一列快取數字;跟著每秒的取樣更新。
pub(super) fn cache_row(which: usize, size: impl Fn(u64) -> String) -> String {
    let _ = global::<Usage>().get();
    let Some((display, prefix, tiles)) = (!no_document()).then(|| session().cache_usage()).flatten() else { return "0".into() };
    match which {
        0 => size(display as u64),
        1 => size(prefix as u64),
        _ => tiles.to_string(),
    }
}

pub(super) fn templates_changed() {
    let n = global::<TemplatesSerial>().get_untracked().0;
    global::<TemplatesSerial>().set(TemplatesSerial(n + 1));
}

/// One Colors filter: parameter key, label, default and range (the same defaults and ranges as the engine procedure).
pub(super) type ColorParam = (&'static str, &'static str, f64, (f64, f64));
