//! The per-document ordered command queue (docs/tool-trait-draft.md, "Execution model").
//!
//! Every command that edits the document is submitted here and runs on the document's executor thread, in submission
//! order. The UI thread never waits for the engine. There is one delivery path for results: [`Executor::poll`]
//! returns [`Completion`]s, and the host turns them into tool notifications.
//!
//! Semantics that do not depend on timing (the same tests run on the inline and the threaded executor):
//! - Commands run in submission order; nothing is refused because another command is running.
//! - A transaction belongs to one interaction. Commands of *other* interactions that arrive while it is open wait
//!   (they are deferred, in order) and run after it closes.
//! - When a command fails, the transaction of that interaction (if any) is rolled back and the interaction's
//!   remaining queued commands are dropped. Other interactions are not affected.
//! - Adjacent `StrokeSegment`s of one interaction in the queue are merged into one (flow control, not a speed-up).
//!   Adjacent layer offsets (a move drag) are replaced by the latest one: each costs a recomposite of the preview.
//!   So are adjacent transform / warp previews.
//! - An `Abort` makes the interaction's earlier `TxTask` (a long computation) pointless: a running one is cancelled,
//!   a waiting one is skipped, and neither counts as a failure.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use gimp_engine::command::LayerPatch;
use gimp_engine::{Projective, Interpolation, LayerId, Command, DocId, Engine, Transaction};

/// One gesture of a tool, from the press to the last command it caused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InteractionId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommandId(pub u64);

fn only_offset(p: &LayerPatch) -> bool {
    p.offset.is_some() && *p == LayerPatch { offset: p.offset, ..Default::default() }
}

/// Queue depth above which the front end should show a busy state.
pub const BACKLOG_LIMIT: usize = 256;

#[derive(Clone, Debug)]
enum Kind {
    Execute(Command),
    Begin(String),
    TxExecute(Command),
    /// 交易退回起點,畫面保留上一次的預覽(見 `Transaction::restart`)。
    Restart,
    /// A long `TxExecute` that a later `Abort` may cancel.
    TxTask(Command),
    Commit,
    Abort,
    Undo,
    Redo,
    Goto(gimp_engine::HistoryId),
    Preview(Option<(LayerId, Projective, Interpolation)>, (bool, f32)),
    PreviewWarp(Option<(LayerId, std::sync::Arc<gimp_engine::warp::WarpMap>, Interpolation)>, bool),
    /// The interaction is over: roll back a transaction it left open, forget its failure mark, run what it blocked.
    End,
}

#[derive(Debug)]
enum Msg {
    Cmd { interaction: InteractionId, id: CommandId, label: String, kind: Kind },
    /// Replies when every message before it has been handled.
    Barrier(Sender<()>),
    Stop,
}

/// The outcome of one submitted command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub interaction: InteractionId,
    pub command: CommandId,
    /// `Err` carries the engine's message.
    pub result: Result<(), String>,
}

/// What the executor is working on, for the property-bar label.
#[derive(Clone, Debug)]
pub struct Running {
    pub label: String,
    pub since: Instant,
}

/// What lets `abort_transaction` stop the computation in front of it.
#[derive(Default)]
struct Cancel {
    abort: Option<(InteractionId, CommandId)>,
    running: Option<(InteractionId, CommandId, Arc<AtomicBool>)>,
}

struct Shared {
    cancel: Mutex<Cancel>,
    done: Mutex<Vec<Completion>>,
    in_flight: AtomicUsize,
    running: Mutex<Option<Running>>,
    waker: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

/// The state machine. The threaded executor runs it on its thread, the inline one under a lock.
struct Worker {
    engine: Arc<dyn Engine>,
    doc: DocId,
    shared: Arc<Shared>,
    tx: Option<(InteractionId, Box<dyn Transaction>)>,
    failed: HashSet<InteractionId>,
    deferred: VecDeque<Msg>,
    /// A `TxTask` of the open transaction was cancelled: it only waits for its `Abort`.
    abandoned: bool,
}

impl Worker {
    fn new(engine: Arc<dyn Engine>, doc: DocId, shared: Arc<Shared>) -> Self {
        Self { engine, doc, shared, tx: None, failed: HashSet::new(), deferred: VecDeque::new(), abandoned: false }
    }

    /// Handles a message; `next` yields further queued messages (used to merge stroke segments).
    fn handle(&mut self, msg: Msg, next: &mut dyn FnMut() -> Option<Msg>) -> Option<Msg> {
        match msg {
            Msg::Stop => None,
            Msg::Barrier(reply) => {
                let _ = reply.send(());
                None
            }
            Msg::Cmd { interaction, id, label, kind } => {
                // Merge adjacent stroke segments of the same interaction already waiting in the queue.
                let mut kind = kind;
                let mut carry = None;
                let mut merged = 0usize;
                if let Kind::TxExecute(Command::StrokeSegment { samples, .. }) = &mut kind {
                    while let Some(m) = next() {
                        match m {
                            Msg::Cmd { interaction: i2, kind: Kind::TxExecute(Command::StrokeSegment { samples: more, .. }), .. }
                                if i2 == interaction =>
                            {
                                samples.extend(more);
                                merged += 1;
                            }
                            other => {
                                carry = Some(other);
                                break;
                            }
                        }
                    }
                }
                if let Kind::TxExecute(Command::SetLayer { layer, patch, .. }) = &mut kind {
                    while patch.offset.is_some() && carry.is_none() {
                        let Some(m) = next() else { break };
                        match m {
                            Msg::Cmd { interaction: i2, kind: Kind::TxExecute(Command::SetLayer { layer: l2, patch: newer, .. }), .. }
                                if i2 == interaction && l2 == *layer && only_offset(&newer) && only_offset(patch) =>
                            {
                                *patch = newer;
                                merged += 1;
                            }
                            other => carry = Some(other),
                        }
                    }
                }
                // A preview replaces the one before it: only the newest of those waiting is worth running (running each
                // one makes it wait for a display frame, so the queue would grow as long as the drag lasts).
                if matches!(kind, Kind::Preview(..) | Kind::PreviewWarp(_, false)) {
                    while carry.is_none() {
                        let Some(m) = next() else { break };
                        match m {
                            Msg::Cmd { interaction: i2, kind: newer, .. }
                                if i2 == interaction && std::mem::discriminant(&newer) == std::mem::discriminant(&kind) =>
                            {
                                kind = newer;
                                merged += 1;
                            }
                            other => carry = Some(other),
                        }
                    }
                }
                self.run(interaction, id, label, kind);
                self.shared.in_flight.fetch_sub(merged, Ordering::SeqCst);
                carry
            }
        }
    }

    fn task(&mut self, interaction: InteractionId, id: CommandId, command: Command) -> Result<(), String> {
        let Some((_, tx)) = self.tx.as_mut().filter(|(o, _)| *o == interaction) else { return Err("no transaction open".to_string()) };
        let flag = tx.cancel_flag().unwrap_or_default();
        {
            let mut cancel = self.shared.cancel.lock().unwrap();
            if self.abandoned || cancel.abort.is_some_and(|(i, abort)| i == interaction && abort > id) {
                self.abandoned = true;
                return Ok(());
            }
            cancel.running = Some((interaction, id, flag.clone()));
        }
        let result = tx.execute(command).map(|_| ()).map_err(|e| e.to_string());
        self.shared.cancel.lock().unwrap().running = None;
        if flag.load(Ordering::SeqCst) {
            self.abandoned = true;
            return Ok(());
        }
        result
    }

    fn finish(&self, interaction: InteractionId, command: CommandId, result: Result<(), String>) {
        self.shared.done.lock().unwrap().push(Completion { interaction, command, result });
        if let Some(w) = self.shared.waker.lock().unwrap().as_ref() {
            w();
        }
    }

    /// Whether the message has to wait for the open transaction (it belongs to another interaction).
    fn must_wait(&self, interaction: InteractionId, kind: &Kind) -> bool {
        match (&self.tx, kind) {
            (Some((owner, _)), Kind::Execute(_) | Kind::Begin(_) | Kind::Undo | Kind::Redo | Kind::Goto(_)) => *owner != interaction,
            _ => false,
        }
    }

    fn run(&mut self, interaction: InteractionId, id: CommandId, label: String, kind: Kind) {
        if self.must_wait(interaction, &kind) {
            self.deferred.push_back(Msg::Cmd { interaction, id, label, kind });
            return; // still in flight
        }
        self.execute(interaction, id, label, kind);
        self.shared.in_flight.fetch_sub(1, Ordering::SeqCst);
        // A closed transaction releases what it blocked, in order.
        while self.tx.is_none() {
            let Some(Msg::Cmd { interaction, id, label, kind }) = self.deferred.pop_front() else { break };
            self.execute(interaction, id, label, kind);
            self.shared.in_flight.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn execute(&mut self, interaction: InteractionId, id: CommandId, label: String, kind: Kind) {
        if let Kind::End = kind {
            // Roll back a transaction the tool forgot to close; forget the failure mark.
            if self.tx.as_ref().is_some_and(|(o, _)| *o == interaction) {
                self.tx = None; // Drop = rollback
            }
            self.failed.remove(&interaction);
            let _ = id; // an End has no completion
            return;
        }
        if self.failed.contains(&interaction) {
            return; // dropped without a completion: the interaction already reported its failure
        }
        *self.shared.running.lock().unwrap() = Some(Running { label, since: Instant::now() });
        let doc = self.doc;
        let result: Result<(), String> = match kind {
            Kind::Execute(c) => self.engine.execute(c).map(|_| ()).map_err(|e| e.to_string()),
            Kind::Undo => self.engine.undo(doc).map_err(|e| e.to_string()),
            Kind::Redo => self.engine.redo(doc).map_err(|e| e.to_string()),
            Kind::Goto(id) => self.engine.goto_history(doc, id).map_err(|e| e.to_string()),
            Kind::Begin(label) => {
                if self.tx.is_some() {
                    Err("a transaction is already open".to_string())
                } else {
                    self.abandoned = false;
                    self.engine.transaction(doc, &label).map(|t| self.tx = Some((interaction, t))).map_err(|e| e.to_string())
                }
            }
            Kind::TxExecute(c) => match &mut self.tx {
                Some((owner, _)) if *owner == interaction && self.abandoned => Ok(()),
                Some((owner, t)) if *owner == interaction => t.execute(c).map(|_| ()).map_err(|e| e.to_string()),
                _ => Err("no transaction open".to_string()),
            },
            Kind::TxTask(c) => self.task(interaction, id, c),
            Kind::Restart => match &mut self.tx {
                Some((owner, t)) if *owner == interaction => t.restart().map_err(|e| e.to_string()),
                _ => Err("no transaction open".to_string()),
            },
            Kind::Commit => match self.tx.take() {
                Some((owner, t)) if owner == interaction => t.commit().map(|_| ()).map_err(|e| e.to_string()),
                other => {
                    self.tx = other;
                    Err("no transaction open".to_string())
                }
            },
            Kind::Abort => match self.tx.take() {
                Some((owner, t)) if owner == interaction => t.rollback().map_err(|e| e.to_string()),
                other => {
                    self.tx = other;
                    Err("no transaction open".to_string())
                }
            },
            Kind::Preview(t, (on_top, opacity)) => {
                self.engine.set_preview_style(doc, on_top, opacity).and_then(|()| self.engine.preview_transform(doc, t)).map_err(|e| e.to_string())
            }
            Kind::PreviewWarp(w, _) => self.engine.preview_warp(doc, w).map_err(|e| e.to_string()),
            Kind::End => unreachable!(),
        };
        *self.shared.running.lock().unwrap() = None;
        if result.is_err() {
            // Failure rule: roll back this interaction's transaction, drop its remaining commands.
            if self.tx.as_ref().is_some_and(|(o, _)| *o == interaction) {
                self.tx = None;
            }
            self.failed.insert(interaction);
        }
        self.finish(interaction, id, result);
    }
}

enum Mode {
    Threaded { tx: Sender<Msg>, thread: Option<JoinHandle<()>> },
    /// Runs each message on the caller's thread at submission. Same queue semantics, no timing; for tests.
    Inline(Mutex<Worker>),
}

pub struct Executor {
    mode: Mode,
    shared: Arc<Shared>,
    next_interaction: AtomicU64,
    next_command: AtomicU64,
}

impl Executor {
    /// One executor thread for `doc`.
    pub fn threaded(engine: Arc<dyn Engine>, doc: DocId) -> Self {
        let shared = Self::shared();
        let (tx, rx) = channel::<Msg>();
        let mut worker = Worker::new(engine, doc, shared.clone());
        let thread = std::thread::Builder::new()
            .name("document-executor".into())
            .spawn(move || {
                let mut carry: Option<Msg> = None;
                loop {
                    let msg = match carry.take() {
                        Some(m) => m,
                        None => match rx.recv() {
                            Ok(m) => m,
                            Err(_) => return,
                        },
                    };
                    if matches!(msg, Msg::Stop) {
                        return;
                    }
                    carry = worker.handle(msg, &mut || rx.try_recv().ok());
                }
            })
            .expect("spawn executor thread");
        Self { mode: Mode::Threaded { tx, thread: Some(thread) }, shared, next_interaction: AtomicU64::new(1), next_command: AtomicU64::new(1) }
    }

    /// Same semantics, executed on the caller's thread.
    pub fn inline(engine: Arc<dyn Engine>, doc: DocId) -> Self {
        let shared = Self::shared();
        let worker = Worker::new(engine, doc, shared.clone());
        Self { mode: Mode::Inline(Mutex::new(worker)), shared, next_interaction: AtomicU64::new(1), next_command: AtomicU64::new(1) }
    }

    fn shared() -> Arc<Shared> {
        Arc::new(Shared { cancel: Mutex::default(), done: Mutex::new(Vec::new()), in_flight: AtomicUsize::new(0), running: Mutex::new(None), waker: Mutex::new(None) })
    }

    /// Called from the executor thread after each completion, so the front end can wake up and `poll`.
    pub fn set_waker(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.shared.waker.lock().unwrap() = Some(Box::new(f));
    }

    pub fn new_interaction(&self) -> InteractionId {
        InteractionId(self.next_interaction.fetch_add(1, Ordering::SeqCst))
    }

    fn send(&self, msg: Msg) {
        match &self.mode {
            Mode::Threaded { tx, .. } => {
                let _ = tx.send(msg);
            }
            Mode::Inline(w) => {
                let mut w = w.lock().unwrap();
                let mut next = || None;
                let mut m = Some(msg);
                while let Some(cur) = m.take() {
                    m = w.handle(cur, &mut next);
                }
            }
        }
    }

    fn submit(&self, interaction: InteractionId, label: &str, kind: Kind) -> CommandId {
        let id = CommandId(self.next_command.fetch_add(1, Ordering::SeqCst));
        if let Kind::Execute(c) | Kind::TxExecute(c) | Kind::TxTask(c) = &kind {
            crate::color_history::note(label, c);
        }
        if matches!(kind, Kind::Abort) {
            let mut cancel = self.shared.cancel.lock().unwrap();
            cancel.abort = Some((interaction, id));
            if let Some((_, _, flag)) = cancel.running.as_ref().filter(|(i, task, _)| *i == interaction && *task < id) {
                flag.store(true, Ordering::SeqCst);
            }
        }
        self.shared.in_flight.fetch_add(1, Ordering::SeqCst);
        self.send(Msg::Cmd { interaction, id, label: label.to_string(), kind });
        id
    }

    /// One command, one undo step. `label` is what the property bar shows if it runs long.
    pub fn execute(&self, interaction: InteractionId, label: &str, command: Command) -> CommandId {
        self.submit(interaction, label, Kind::Execute(command))
    }

    pub fn begin_transaction(&self, interaction: InteractionId, label: &str) -> CommandId {
        self.submit(interaction, label, Kind::Begin(label.to_string()))
    }

    pub fn tx_execute(&self, interaction: InteractionId, command: Command) -> CommandId {
        self.tx_execute_labelled(interaction, "Edit", command)
    }

    /// 耗時的命令用這個:`label` 是進度列顯示的名稱。
    pub fn tx_execute_labelled(&self, interaction: InteractionId, label: &str, command: Command) -> CommandId {
        self.submit(interaction, label, Kind::TxExecute(command))
    }

    /// A `tx_execute_labelled` that a later `abort_transaction` of the same interaction cancels.
    pub fn tx_task(&self, interaction: InteractionId, label: &str, command: Command) -> CommandId {
        self.submit(interaction, label, Kind::TxTask(command))
    }

    pub fn tx_restart(&self, interaction: InteractionId) -> CommandId {
        self.submit(interaction, "Preview", Kind::Restart)
    }

    pub fn commit_transaction(&self, interaction: InteractionId) -> CommandId {
        self.submit(interaction, "Commit", Kind::Commit)
    }

    pub fn abort_transaction(&self, interaction: InteractionId) -> CommandId {
        self.submit(interaction, "Abort", Kind::Abort)
    }

    pub fn preview_transform(&self, interaction: InteractionId, transform: Option<(LayerId, Projective, Interpolation)>, style: (bool, f32)) -> CommandId {
        self.submit(interaction, "Preview", Kind::Preview(transform, style))
    }

    pub fn preview_warp(&self, interaction: InteractionId, warp: Option<(LayerId, std::sync::Arc<gimp_engine::warp::WarpMap>, Interpolation)>, every: bool) -> CommandId {
        self.submit(interaction, "Preview", Kind::PreviewWarp(warp, every))
    }

    pub fn undo(&self, interaction: InteractionId) -> CommandId {
        self.submit(interaction, "Undo", Kind::Undo)
    }

    pub fn goto_history(&self, interaction: InteractionId, state: gimp_engine::HistoryId) -> CommandId {
        self.submit(interaction, "Undo History", Kind::Goto(state))
    }

    pub fn redo(&self, interaction: InteractionId) -> CommandId {
        self.submit(interaction, "Redo", Kind::Redo)
    }

    /// Ends an interaction. Queued after its commands, so they run first.
    pub fn end_interaction(&self, interaction: InteractionId) {
        self.submit(interaction, "End", Kind::End);
    }

    /// Finished commands since the last call, in completion order.
    pub fn poll(&self) -> Vec<Completion> {
        std::mem::take(&mut *self.shared.done.lock().unwrap())
    }

    /// Commands submitted and not finished (queued, running or waiting for a transaction).
    pub fn in_flight(&self) -> usize {
        self.shared.in_flight.load(Ordering::SeqCst)
    }

    pub fn is_backlogged(&self) -> bool {
        self.in_flight() > BACKLOG_LIMIT
    }

    /// The command being executed right now, if any. The property bar shows its label once `since` is old enough.
    pub fn running(&self) -> Option<Running> {
        self.shared.running.lock().unwrap().clone()
    }

    /// Blocks until everything submitted before the call has been handled.
    pub fn flush(&self) {
        if let Mode::Threaded { tx, .. } = &self.mode {
            let (rtx, rrx) = channel();
            if tx.send(Msg::Barrier(rtx)).is_ok() {
                let _ = rrx.recv();
            }
        }
    }
}

impl Drop for Executor {
    fn drop(&mut self) {
        if let Mode::Threaded { tx, thread } = &mut self.mode {
            let _ = tx.send(Msg::Stop);
            if let Some(t) = thread.take() {
                let _ = t.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gimp_engine::command::{BrushSettings, StrokeSample};
    use gimp_engine::{BlendSpace, ColorSpace, LayerId, LayerKind, PixelFormat, Rgba, Size};
    use gimp_engine_mem::MemEngine;

    struct Fixture {
        engine: Arc<MemEngine>,
        doc: DocId,
        layer: LayerId,
    }

    fn fixture() -> Fixture {
        let engine = Arc::new(MemEngine::new());
        let doc = engine
            .execute(Command::NewDocument {
                size: Size { w: 64, h: 64 },
                format: PixelFormat::RGBA8,
                color_space: ColorSpace::SRGB,
                blend_space: BlendSpace::Perceptual,
                background: None,
                resolution: Default::default(),
                unit: Default::default(),
                icc_profile: None,
            })
            .unwrap()
            .created_docs[0];
        let layer = engine
            .execute(Command::AddLayer { doc, name: "L".into(), kind: LayerKind::Raster, at: gimp_engine::command::LayerPosition::Top })
            .unwrap()
            .created_layers[0];
        Fixture { engine, doc, layer }
    }

    impl Fixture {
        fn executors(&self) -> Vec<(&'static str, Executor)> {
            let e: Arc<dyn Engine> = self.engine.clone();
            vec![("inline", Executor::inline(e.clone(), self.doc)), ("threaded", Executor::threaded(e, self.doc))]
        }
        fn layers(&self) -> usize {
            self.engine.document(self.doc).unwrap().layers.len()
        }
        fn steps(&self) -> usize {
            self.engine.undo_state(self.doc).unwrap().current
        }
        fn add_layer(&self) -> Command {
            Command::AddLayer { doc: self.doc, name: "X".into(), kind: LayerKind::Raster, at: gimp_engine::command::LayerPosition::Top }
        }
        fn stroke_begin(&self, layer: LayerId) -> Command {
            let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 4.0, hardness: 0.8, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, erase: false };
            Command::StrokeBegin { doc: self.doc, layer, brush }
        }
        fn segment(&self, x: f32) -> Command {
            Command::StrokeSegment { doc: self.doc, samples: vec![StrokeSample { pos: (x, 10.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 }] }
        }
    }

    fn finish(ex: &Executor) -> Vec<Completion> {
        ex.flush();
        ex.poll()
    }

    #[test]
    fn commands_run_in_submission_order() {
        let f = fixture();
        for (name, ex) in f.executors() {
            let base = f.layers();
            let i = ex.new_interaction();
            ex.execute(i, "Add", f.add_layer());
            ex.execute(i, "Add", f.add_layer());
            ex.undo(i);
            let done = finish(&ex);
            assert!(done.iter().all(|c| c.result.is_ok()), "{name}: {done:?}");
            assert_eq!(f.layers(), base + 1, "{name}: add, add, undo leaves one new layer");
            assert_eq!(ex.in_flight(), 0, "{name}");
            // Reset for the next executor.
            f.engine.undo(f.doc).unwrap();
        }
    }

    #[test]
    fn a_stroke_transaction_is_one_undo_step() {
        let f = fixture();
        for (name, ex) in f.executors() {
            let before = f.steps();
            let i = ex.new_interaction();
            ex.begin_transaction(i, "Paint Stroke");
            ex.tx_execute(i, f.stroke_begin(f.layer));
            for x in [5.0, 15.0, 25.0] {
                ex.tx_execute(i, f.segment(x));
            }
            ex.tx_execute(i, Command::StrokeEnd { doc: f.doc });
            ex.commit_transaction(i);
            ex.end_interaction(i);
            let done = finish(&ex);
            assert!(done.iter().all(|c| c.result.is_ok()), "{name}: {done:?}");
            assert_eq!(f.steps(), before + 1, "{name}");
            f.engine.undo(f.doc).unwrap();
        }
    }

    #[test]
    fn a_failure_rolls_back_the_transaction_and_drops_the_rest_of_that_interaction() {
        let f = fixture();
        for (name, ex) in f.executors() {
            let before = f.steps();
            let i = ex.new_interaction();
            ex.begin_transaction(i, "Paint Stroke");
            ex.tx_execute(i, f.stroke_begin(LayerId(9_999))); // no such layer
            ex.tx_execute(i, f.segment(5.0));
            ex.tx_execute(i, Command::StrokeEnd { doc: f.doc });
            ex.commit_transaction(i);
            ex.end_interaction(i);
            let done = finish(&ex);
            // Begin ok, the failing command reports once, the rest produce no completion.
            assert_eq!(done.len(), 2, "{name}: {done:?}");
            assert!(done[0].result.is_ok() && done[1].result.is_err(), "{name}: {done:?}");
            assert_eq!(f.steps(), before, "{name}: nothing committed");
            // The document is usable again: no DocumentBusy.
            let j = ex.new_interaction();
            ex.execute(j, "Add", f.add_layer());
            let done = finish(&ex);
            assert!(done[0].result.is_ok(), "{name}: {done:?}");
            f.engine.undo(f.doc).unwrap();
        }
    }

    #[test]
    fn a_failure_does_not_touch_other_interactions() {
        let f = fixture();
        for (name, ex) in f.executors() {
            let (a, b) = (ex.new_interaction(), ex.new_interaction());
            ex.execute(a, "Bad", Command::RemoveLayer { doc: f.doc, layer: LayerId(9_999) });
            ex.execute(a, "Add", f.add_layer()); // dropped: same interaction
            ex.execute(b, "Add", f.add_layer()); // runs
            let done = finish(&ex);
            assert_eq!(done.len(), 2, "{name}: {done:?}");
            assert_eq!((done[0].interaction, done[0].result.is_err()), (a, true), "{name}");
            assert_eq!((done[1].interaction, done[1].result.is_ok()), (b, true), "{name}");
            f.engine.undo(f.doc).unwrap();
        }
    }

    #[test]
    fn other_interactions_wait_for_an_open_transaction_and_then_run_in_order() {
        let f = fixture();
        for (name, ex) in f.executors() {
            let base = f.layers();
            let (a, b) = (ex.new_interaction(), ex.new_interaction());
            ex.begin_transaction(a, "Paint Stroke");
            ex.tx_execute(a, f.stroke_begin(f.layer));
            ex.execute(b, "Add", f.add_layer()); // waits
            ex.flush();
            assert_eq!(f.layers(), base, "{name}: held back while the transaction is open");
            assert!(ex.in_flight() >= 1, "{name}: still counted");
            ex.tx_execute(a, f.segment(5.0));
            ex.tx_execute(a, Command::StrokeEnd { doc: f.doc });
            ex.commit_transaction(a);
            let done = finish(&ex);
            assert!(done.iter().all(|c| c.result.is_ok()), "{name}: {done:?}");
            assert_eq!(f.layers(), base + 1, "{name}: ran after the commit");
            assert_eq!(ex.in_flight(), 0, "{name}");
            // The stroke is the earlier undo step, the layer the later one.
            f.engine.undo(f.doc).unwrap();
            f.engine.undo(f.doc).unwrap();
        }
    }

    #[test]
    fn transaction_commands_without_a_transaction_fail() {
        let f = fixture();
        for (name, ex) in f.executors() {
            for step in 0..3 {
                let i = ex.new_interaction();
                match step {
                    0 => ex.tx_execute(i, f.segment(1.0)),
                    1 => ex.commit_transaction(i),
                    _ => ex.abort_transaction(i),
                };
                let done = finish(&ex);
                assert_eq!(done[0].result, Err("no transaction open".to_string()), "{name} step {step}");
            }
        }
    }

    #[test]
    fn a_second_begin_in_the_same_interaction_is_refused() {
        let f = fixture();
        for (name, ex) in f.executors() {
            let i = ex.new_interaction();
            ex.begin_transaction(i, "One");
            ex.begin_transaction(i, "Two");
            let done = finish(&ex);
            assert!(done[0].result.is_ok(), "{name}");
            assert_eq!(done[1].result, Err("a transaction is already open".to_string()), "{name}");
        }
    }

    #[test]
    fn ending_an_interaction_rolls_back_a_forgotten_transaction_and_releases_waiting_commands() {
        let f = fixture();
        for (name, ex) in f.executors() {
            let base = f.layers();
            let (a, b) = (ex.new_interaction(), ex.new_interaction());
            ex.begin_transaction(a, "Paint Stroke");
            ex.tx_execute(a, f.stroke_begin(f.layer));
            ex.execute(b, "Add", f.add_layer());
            ex.end_interaction(a); // the tool forgot to commit or abort
            let done = finish(&ex);
            assert!(done.iter().all(|c| c.result.is_ok()), "{name}: {done:?}");
            assert_eq!(f.layers(), base + 1, "{name}");
            f.engine.undo(f.doc).unwrap();
        }
    }

    #[test]
    fn dropping_the_executor_rolls_back_an_open_transaction() {
        let f = fixture();
        {
            let ex = Executor::threaded(f.engine.clone(), f.doc);
            let i = ex.new_interaction();
            ex.begin_transaction(i, "Paint Stroke");
            ex.flush();
            assert!(matches!(f.engine.transaction(f.doc, "x"), Err(gimp_engine::EngineError::DocumentBusy(_))));
        }
        assert!(f.engine.transaction(f.doc, "x").is_ok());
    }

    #[test]
    fn a_long_burst_of_segments_all_drain() {
        let f = fixture();
        let ex = Executor::threaded(f.engine.clone(), f.doc);
        let i = ex.new_interaction();
        ex.begin_transaction(i, "Paint Stroke");
        ex.tx_execute(i, f.stroke_begin(f.layer));
        for k in 0..300 {
            ex.tx_execute(i, f.segment((k % 60) as f32));
        }
        ex.tx_execute(i, Command::StrokeEnd { doc: f.doc });
        ex.commit_transaction(i);
        ex.end_interaction(i);
        let done = finish(&ex);
        assert!(done.iter().all(|c| c.result.is_ok()));
        assert_eq!(ex.in_flight(), 0, "merged segments are not left counted");
        assert_eq!(f.steps(), 2); // the AddLayer of the fixture + one stroke
    }
}
