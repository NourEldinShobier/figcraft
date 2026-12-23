//! Files opened on worker threads: the window shows a card and keeps drawing while a large file is
//! read and decoded, and the tab is made on the UI thread when the document is ready.
//!
//! The UI thread does the cheap checks ([`figcraft_engine::Session::open_job`]: the path is
//! allowed, no tab has it yet). The reading and decoding runs on a worker, at most [`MAX_LOADS`]
//! at once. Finished files become tabs in the order they were asked for, one per frame: `file.open`
//! itself runs then, and takes the decoded document ([`figcraft_engine::Session::preload`]) in place
//! of reading the file, so what it answers and how it fails are what a plain open does. An open that
//! came over the control channel is answered then, as a save is.

#![cfg(not(target_arch = "wasm32"))]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use egui::Context;
use figcraft_engine::cmd::file::{LoadJob, Preloaded, same_open_file};
use figcraft_engine::file_access::Roots;
use serde_json::{Value, json};

use crate::control::{ControlReply, ControlRequest};
use crate::i18n::{tr, trf, trn};
use crate::pending_open::PendingOpen;
use crate::theme::{Tokens, semibold};
use crate::{FigApp, control};

/// Most files read and decoded at once; the rest wait their turn.
pub(crate) const MAX_LOADS: usize = 3;

/// Who is waiting for a file to open.
enum Waiter {
    /// The person (a dialog, a recent file, a drop): `command` runs as the user's, with its report.
    User { command: &'static str, params: Value },
    /// A control-channel or MCP call: answered once the file is open.
    Control(ControlRequest),
    /// A `window.new` the person asked for with a file: the window opens once the file is decoded.
    NewWindow(String),
    /// One of the files of a session being restored ([`Group`]): it is only decoded here.
    Restore(u64),
}

/// The files a `session.restore` reads, decoded on workers first so the command itself finds them
/// ready and makes the tabs and windows without reading anything.
struct Group {
    id: u64,
    /// Files still being decoded.
    remaining: usize,
    /// A file's open was cancelled or its worker never started: the session is not restored.
    aborted: bool,
    paths: Vec<String>,
    /// The call to run when every file is ready.
    then: Option<Waiter>,
}

enum State {
    Waiting(LoadJob),
    Loading,
    Ready(Box<Preloaded>),
}

struct Entry {
    seq: u64,
    path: String,
    /// What the card shows for it (the file name).
    label: String,
    state: State,
    /// The window the open was asked in: the tab is made there, and only that window shows the card.
    window: u64,
    /// The contents came with the call: `path` is the name, and nothing else opens the same file.
    data: bool,
    /// The calls that asked for this file, in order: the first makes the tab, a later one finds it.
    waiters: Vec<Waiter>,
}

/// What a test runs in a worker before it reads its file.
#[cfg(test)]
pub(crate) type BeforeLoad = Arc<dyn Fn(&str) + Send + Sync>;

/// The files being opened, in the order they were asked for.
pub(crate) struct Opening {
    entries: Vec<Entry>,
    groups: Vec<Group>,
    tx: Sender<(u64, Preloaded)>,
    rx: Receiver<(u64, Preloaded)>,
    next: u64,
    next_group: u64,
    /// Workers still running, closed entries' too: they hold a decoded file's memory and a thread
    /// until they end, so they count against [`MAX_LOADS`].
    live: Arc<AtomicUsize>,
    /// Open tabs whose file another program saved, being decoded on workers (one per tab).
    refreshing: Vec<Refreshing>,
    refresh_tx: Sender<(u64, Preloaded)>,
    refresh_rx: Receiver<(u64, Preloaded)>,
    /// Tests hold a worker here (it is called with the path before the file is read).
    #[cfg(test)]
    pub(crate) before_load: Option<BeforeLoad>,
}

/// A tab's replaced file on a worker: the tab, its path and the stamp of the file when it started.
struct Refreshing {
    uid: u64,
    path: String,
    stamp: figcraft_engine::file_access::Stamp,
}

impl Default for Opening {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let (refresh_tx, refresh_rx) = std::sync::mpsc::channel();
        Self {
            entries: Vec::new(),
            groups: Vec::new(),
            tx,
            rx,
            next: 0,
            next_group: 0,
            live: Arc::default(),
            refreshing: Vec::new(),
            refresh_tx,
            refresh_rx,
            #[cfg(test)]
            before_load: None,
        }
    }
}

impl Opening {
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn seqs(&self) -> Vec<u64> {
        self.entries.iter().map(|e| e.seq).collect()
    }

    /// The names of the files being opened, for `ui.inspect`.
    pub(crate) fn labels(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.label.as_str()).collect()
    }

    #[cfg(test)]
    pub(crate) fn loading(&self) -> usize {
        self.entries.iter().filter(|e| matches!(e.state, State::Loading)).count()
    }

    /// Workers that have not ended yet.
    pub(crate) fn live(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }

    /// What workers sent that nobody took yet (tests look for a result left behind).
    #[cfg(test)]
    pub(crate) fn drain_results(&self) -> usize {
        self.rx.try_iter().count()
    }

    /// The window that finishes `entry`: the one it was asked in, the main window once that is gone.
    fn owner(windows: &crate::windows::Windows, entry: &Entry) -> u64 {
        if windows.exists(entry.window) { entry.window } else { 0 }
    }
}

impl FigApp {
    /// Replacements of open tabs' files are being decoded on workers: the next check should come
    /// when one finishes (it asks for a frame), not before.
    pub fn refresh_pending(&self) -> bool {
        !self.opening.refreshing.is_empty()
    }

    /// The automatic `file.refresh` after another program saved an open file. The decoding of a
    /// replaced file runs on a worker ([`figcraft_engine::Session::refresh_jobs`]); the command
    /// itself runs here and takes the decoded file, so a large file costs the UI no long frame.
    /// A decode is used only while its tab still exists, is clean, and the file still has the
    /// stamp it was decoded at; otherwise it is dropped and the check starts again.
    pub fn refresh_files(&mut self, ctx: &Context) -> Option<Value> {
        let done: Vec<(u64, Preloaded)> = self.opening.refresh_rx.try_iter().collect();
        // Tabs whose decode is taken by `file.refresh` below: not decoded again before it has.
        let mut taken = Vec::new();
        for (uid, loaded) in done {
            let Some(i) = self.opening.refreshing.iter().position(|r| r.uid == uid) else { continue };
            let job = self.opening.refreshing.remove(i);
            let now = figcraft_engine::file_access::stamp(&job.path).ok();
            // A decode that failed has no stamp of its own: the file's when the worker started.
            let read = loaded.stamp().unwrap_or_else(|| job.stamp.clone());
            let same_file = now.as_ref() == Some(&read);
            let clean = self.session.docs.iter().any(|d| d.uid == uid && d.path.as_deref() == Some(job.path.as_str()) && !d.is_dirty());
            if same_file && clean {
                self.session.preload(loaded);
                taken.push(uid);
            }
        }
        for (uid, job) in self.session.refresh_jobs() {
            let path = job.path().to_owned();
            let Ok(stamp) = figcraft_engine::file_access::stamp(&path) else { continue };
            // A tab being auto-saved moved its file's stamp itself: that is not another program's save.
            if taken.contains(&uid) || self.opening.refreshing.iter().any(|r| r.uid == uid) || self.ui.auto_saving.iter().any(|(u, _)| *u == uid) {
                continue;
            }
            let (tx, repaint) = (self.opening.refresh_tx.clone(), ctx.clone());
            let spawned = std::thread::Builder::new().name("figcraft-refresh".into()).stack_size(figcraft_render::RENDER_STACK).spawn(move || {
                let _ = tx.send((uid, job.run()));
                repaint.request_repaint();
            });
            match spawned {
                Ok(_) => self.opening.refreshing.push(Refreshing { uid, path, stamp }),
                Err(e) => log::warn!("file refresh: couldn't start the worker that reads {path}: {e}"),
            }
        }
        let skip: Vec<u64> = self.opening.refreshing.iter().map(|r| r.uid).collect();
        let result = self.run("file.refresh", json!({"automatic": true, "skip": skip}));
        // A decode the command didn't take (it failed before reading them) must not stay pinned.
        let open: Vec<String> = self.session.docs.iter().filter_map(|d| d.path.clone()).collect();
        for path in open {
            self.session.drop_preloaded(&path);
        }
        result
    }
}

/// Counts a worker as live from its start to its end, whatever ends it.
struct Live(Arc<AtomicUsize>);

impl Live {
    fn start(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(count))
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Queue the file `waiter` asked for behind the others, or join the entry that already loads it.
/// Gives the waiter back when there is nothing to decode on a worker (the file is open already, it
/// comes as `data`, or the call is refused): the caller runs it as it is, which says why.
fn start(app: &mut FigApp, ctx: &Context, params: &Value, roots: Option<Arc<Roots>>, waiter: Waiter) -> Option<Waiter> {
    let job = figcraft_engine::file_access::confined(roots.as_ref(), || app.session.open_job(params));
    let Ok(Some(job)) = job else { return Some(waiter) };
    let opening = &mut app.opening;
    let data = job.is_data();
    if !data && let Some(entry) = opening.entries.iter_mut().find(|e| !e.data && same_open_file(&e.path, job.path())) {
        entry.waiters.push(waiter);
        return None;
    }
    let path = job.path().to_owned();
    let label = std::path::Path::new(&path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
    opening.next += 1;
    let window = app.windows.current;
    opening.entries.push(Entry { seq: opening.next, path, label, state: State::Waiting(job), window, data, waiters: vec![waiter] });
    ctx.request_repaint();
    None
}

/// Open a file the person asked for in the background. Gives the file back when it must open
/// right away instead ([`start`]); `None` once it is on its way.
pub(crate) fn start_user(app: &mut FigApp, ctx: &Context, pending: PendingOpen) -> Option<PendingOpen> {
    let params = &pending.params;
    let plain = match pending.command {
        "file.open" => pending.target.is_none() && (params.get("path").is_some() || params.get("data").is_some()),
        // `index`, `clear` and `remove` act on the recent list: they run as they are.
        "file.openRecent" => {
            pending.target.is_none() && params.as_object().is_some_and(|o| o.keys().all(|k| matches!(k.as_str(), "path" | "higherFigLimits")))
        }
        // The whole saved session, as the start restores it.
        "session.restore" => pending.target.is_none() && params.as_object().is_some_and(|o| o.is_empty()),
        _ => false,
    };
    if !plain {
        return Some(pending);
    }
    let roots = figcraft_engine::file_access::current().or_else(|| app.automation_roots.clone());
    let job_params = json!({"path": params.get("path"), "higherFigLimits": params.get("higherFigLimits")});
    let job_params = if pending.command == "file.open" { params.clone() } else { job_params };
    let waiter = Waiter::User { command: pending.command, params: pending.params.clone() };
    let given_back = if pending.command == "session.restore" {
        start_restore(app, ctx, params, roots, waiter)
    } else {
        start(app, ctx, &job_params, roots, waiter)
    };
    given_back.map(|_| pending)
}

/// A control-channel `file.open`, `ui.open`, `window.new` with a file or `session.restore` reads its
/// files off the UI thread; the request is answered once they are open. Returns the request when it
/// must run as it is.
pub(crate) fn dispatch(app: &mut FigApp, ctx: &Context, r: ControlRequest) -> Option<ControlRequest> {
    let roots = r.roots.clone().or_else(|| app.automation_roots.clone());
    let back = |waiter: Option<Waiter>| match waiter {
        Some(Waiter::Control(r)) => Some(r),
        _ => None,
    };
    if r.method != "engine.execute" {
        // `ui.open` and `window.new` name the file themselves.
        let params = json!({"path": r.params.get("path")});
        return back(start(app, ctx, &params, roots, Waiter::Control(r)));
    }
    // A `document` names another file for the call to act on: not an open of a new file.
    if r.params.get("document").is_some_and(|d| !d.is_null()) {
        return Some(r);
    }
    let params = r.params.get("params").cloned().unwrap_or_else(|| json!({}));
    if r.params.get("command").and_then(Value::as_str) == Some("session.restore") {
        return back(start_restore(app, ctx, &params, roots, Waiter::Control(r)));
    }
    back(start(app, ctx, &params, roots, Waiter::Control(r)))
}

/// Whether `r` is an open [`dispatch`] reads on a worker: `file.open` or `session.restore` through
/// `engine.execute`, `ui.open` (not queued, which has a card of its own) and `window.new` with a file.
pub(crate) fn is_open(r: &ControlRequest) -> bool {
    let named = r.params.get("path").is_some_and(Value::is_string);
    match r.method.as_str() {
        "engine.execute" => matches!(r.params.get("command").and_then(Value::as_str), Some("file.open" | "session.restore")),
        "ui.open" => named && r.params.get("queued").and_then(Value::as_bool) != Some(true),
        "window.new" => named && r.params.get("index").is_none(),
        _ => false,
    }
}

/// A `window.new` the person asked for with a file: the window opens when the file is decoded.
/// Gives the path back when it must open right away.
pub(crate) fn start_new_window<'a>(app: &mut FigApp, ctx: &Context, path: &'a str) -> Option<&'a str> {
    let roots = figcraft_engine::file_access::current().or_else(|| app.automation_roots.clone());
    start(app, ctx, &json!({"path": path}), roots, Waiter::NewWindow(path.to_owned())).map(|_| path)
}

/// Restore the session as the person asked: its files are read on workers first, and the restore
/// itself runs once they are ready. Returns `false` when it must run as it is.
pub(crate) fn start_restore_user(app: &mut FigApp, ctx: &Context) -> bool {
    let roots = figcraft_engine::file_access::current().or_else(|| app.automation_roots.clone());
    let then = Waiter::User { command: "session.restore", params: json!({}) };
    start_restore(app, ctx, &json!({}), roots, then).is_none()
}

/// Queue the files `session.restore` with `params` reads; `then` runs when all are decoded. Gives
/// `then` back when there is nothing to read ahead (the files are open, or none has a path).
fn start_restore(app: &mut FigApp, ctx: &Context, params: &Value, roots: Option<Arc<Roots>>, then: Waiter) -> Option<Waiter> {
    let Ok(paths) = figcraft_engine::file_access::confined(roots.as_ref(), || app.session.restore_paths(params)) else { return Some(then) };
    app.opening.next_group += 1;
    let id = app.opening.next_group;
    let mut queued = Vec::new();
    for path in paths {
        if start(app, ctx, &json!({"path": path}), roots.clone(), Waiter::Restore(id)).is_none() {
            queued.push(path);
        }
    }
    if queued.is_empty() {
        return Some(then);
    }
    app.opening.groups.push(Group { id, remaining: queued.len(), aborted: false, paths: queued, then: Some(then) });
    None
}

/// A file of group `id` is decoded (or its open ended): run the restore after the last one.
fn member_done(app: &mut FigApp, ctx: &Context, id: u64, aborted: bool) {
    let Some(i) = app.opening.groups.iter().position(|g| g.id == id) else { return };
    let group = &mut app.opening.groups[i];
    group.aborted |= aborted;
    group.remaining = group.remaining.saturating_sub(1);
    if group.remaining > 0 {
        return;
    }
    let group = app.opening.groups.remove(i);
    for path in &group.paths {
        app.session.drop_preloaded(path);
    }
    // An aborted restore leaves the saved session on offer, so keep() doesn't overwrite it with
    // this window's empty tabs once nothing is opening.
    if group.aborted && app.session.restore.last.is_none() && app.session.prefs.session.tabs() > 0 {
        app.session.restore.last = Some(app.session.prefs.session.clone());
    }
    if group.aborted {
        // Nothing restores any more, so the crash guard the person's restore raised comes down.
        app.services.restoring(false);
    }
    match group.then {
        Some(Waiter::Control(r)) if group.aborted => {
            let _ = r.reply.send(ControlReply { id: r.id, result: Err("the session was not restored: opening a file was cancelled".into()) });
        }
        Some(waiter) if !group.aborted => {
            let _ = run(app, ctx, waiter);
        }
        _ => {}
    }
}

/// Close the entry `seq`: nothing is opened for it, and whoever waits on it is told.
pub(crate) fn cancel(app: &mut FigApp, ctx: &Context, seq: u64) {
    let Some(i) = app.opening.entries.iter().position(|e| e.seq == seq) else { return };
    let entry = app.opening.entries.remove(i);
    for waiter in entry.waiters {
        match waiter {
            Waiter::Control(r) => {
                let _ = r.reply.send(ControlReply { id: r.id, result: Err(format!("{} was not opened: the open was cancelled", entry.label)) });
            }
            Waiter::Restore(id) => member_done(app, ctx, id, true),
            Waiter::User { .. } | Waiter::NewWindow(_) => {}
        }
    }
}

/// One frame's work: take what the workers finished, start the files that wait, and open the first
/// of the finished ones that is next in line.
pub(crate) fn poll(app: &mut FigApp, ctx: &Context) {
    // A result nobody waits for any more (its entry was closed) is dropped here, also when nothing
    // else is being opened: it holds a whole decoded file.
    let done: Vec<_> = app.opening.rx.try_iter().collect();
    for (seq, loaded) in done {
        if let Some(entry) = app.opening.entries.iter_mut().find(|e| e.seq == seq) {
            entry.state = State::Ready(Box::new(loaded));
        }
    }
    if app.opening.is_empty() {
        return;
    }
    spawn_waiting(app, ctx);
    finish_front(app, ctx);
}

fn spawn_waiting(app: &mut FigApp, ctx: &Context) {
    let mut free = MAX_LOADS.saturating_sub(app.opening.live());
    let mut failed = Vec::new();
    for i in 0..app.opening.entries.len() {
        if free == 0 {
            break;
        }
        let entry = &mut app.opening.entries[i];
        if !matches!(entry.state, State::Waiting(_)) {
            continue;
        }
        let State::Waiting(job) = std::mem::replace(&mut entry.state, State::Loading) else { continue };
        let seq = entry.seq;
        let tx = app.opening.tx.clone();
        let repaint = ctx.clone();
        let window = crate::windows::viewport(entry.window);
        let live = Live::start(&app.opening.live);
        #[cfg(test)]
        let before_load = app.opening.before_load.clone();
        let spawned = std::thread::Builder::new().name("figcraft-open".into()).stack_size(figcraft_render::RENDER_STACK).spawn(move || {
            #[cfg(test)]
            if let Some(hold) = &before_load {
                hold(job.path());
            }
            let _live = live;
            let _ = tx.send((seq, job.run()));
            repaint.request_repaint_of(window);
        });
        match spawned {
            Ok(_) => free -= 1,
            Err(e) => failed.push((seq, e.to_string())),
        }
    }
    for (seq, why) in failed {
        let ctx = ctx.clone();
        let Some(i) = app.opening.entries.iter().position(|e| e.seq == seq) else { continue };
        let entry = app.opening.entries.remove(i);
        let why = format!("couldn't start the worker that opens {}: {why}", entry.label);
        for waiter in entry.waiters {
            match waiter {
                Waiter::Control(r) => {
                    let _ = r.reply.send(ControlReply { id: r.id, result: Err(why.clone()) });
                }
                Waiter::User { .. } => app.show_error(why.clone()),
                Waiter::NewWindow(_) => app.toast(why.clone()),
                Waiter::Restore(id) => member_done(app, &ctx, id, true),
            }
        }
    }
}

/// Open the first entry of this window once its file is decoded: files land in the order they were
/// asked for, whichever is read first. One per frame, so a batch doesn't hold the window for all of
/// them. A person's open that waits for the answer to a retry offer is passed over, so the calls
/// behind it that need no answer from the person are not held up with it. An entry of another
/// window waits for that window's frame, which is asked to draw.
fn finish_front(app: &mut FigApp, ctx: &Context) {
    let here = app.windows.current;
    let retry_offered = !app.ui.fig_import_retries.is_empty();
    let mut pick = None;
    for (i, entry) in app.opening.entries.iter().enumerate() {
        let ready = matches!(entry.state, State::Ready(_));
        let owner = Opening::owner(&app.windows, entry);
        if owner != here {
            if ready {
                ctx.request_repaint_of(crate::windows::viewport(owner));
            }
            continue;
        }
        if !ready {
            break;
        }
        if retry_offered && entry.waiters.iter().any(|w| matches!(w, Waiter::User { .. })) {
            continue;
        }
        pick = Some(i);
        break;
    }
    let Some(i) = pick else { return };
    let entry = app.opening.entries.remove(i);
    let State::Ready(loaded) = entry.state else { return };
    app.session.preload(*loaded);
    // What the first call that failed said, and whether it was a person's (already shown to them).
    let mut failure: Option<(String, bool)> = None;
    let restoring = entry.waiters.iter().any(|w| matches!(w, Waiter::Restore(_)));
    for waiter in entry.waiters {
        // Its restore reads the decoded file: it stays until the whole session is there.
        if let Waiter::Restore(id) = waiter {
            member_done(app, ctx, id, false);
            continue;
        }
        // The first call that failed said why; the others have nothing more to open.
        if let Some((why, shown)) = &failure {
            match waiter {
                Waiter::Control(r) => {
                    let _ = r.reply.send(ControlReply { id: r.id, result: Err(why.clone()) });
                }
                Waiter::User { .. } if !shown => app.show_error(why.clone()),
                Waiter::NewWindow(_) => app.toast(why.clone()),
                Waiter::User { .. } | Waiter::Restore(_) => {}
            }
            continue;
        }
        let by_person = matches!(waiter, Waiter::User { .. });
        if let Err(why) = run(app, ctx, waiter) {
            failure = Some((why, by_person));
        }
    }
    if !restoring {
        app.session.drop_preloaded(&entry.path);
    }
    ctx.request_repaint();
}

/// Run the open one caller asked for, now that its file is decoded.
fn run(app: &mut FigApp, ctx: &Context, waiter: Waiter) -> Result<Value, String> {
    match waiter {
        Waiter::User { command, params } => {
            let before: Vec<u64> = app.session.docs.iter().map(|d| d.uid).collect();
            let result = app.run_user_reporting(command, params);
            if command == "session.restore" {
                // The files it brought back are the person's: their missing fonts are listed.
                let new = app.session.docs.iter().map(|d| d.uid).filter(|u| !before.contains(u)).collect::<Vec<_>>();
                app.ui.font_checks.extend(new);
                app.after_restore();
            } else if result.is_ok() {
                app.ui.home = false;
            }
            result
        }
        Waiter::NewWindow(path) => {
            let result = crate::windows::open(app, ctx, None, Some(&path), None).map(|id| json!({"window": id}));
            if let Err(why) = &result {
                app.toast(why.clone());
            }
            result
        }
        Waiter::Restore(_) => Ok(Value::Null),
        Waiter::Control(r) => {
            let before = app.control_synthetic;
            app.control_synthetic = true;
            let result = figcraft_engine::file_access::confined(r.roots.as_ref(), || control::handle(app, ctx, &r.method, &r.params));
            app.control_synthetic = before;
            let _ = r.reply.send(ControlReply { id: r.id, result: result.clone() });
            result
        }
    }
}

/// The card for the files being read: a row each, with a button that closes it.
pub(crate) fn card(app: &mut FigApp, ctx: &Context) {
    // Each window shows the files it asked for.
    let here = app.windows.current;
    let rows: Vec<(u64, String)> =
        app.opening.entries.iter().filter(|e| Opening::owner(&app.windows, e) == here).map(|e| (e.seq, e.label.clone())).collect();
    if rows.is_empty() {
        return;
    }
    let t = Tokens::get(ctx);
    let title = trn("Opening {n} files as new files", rows.len(), &[]);
    let mut closed = None;
    crate::dialogs::window("", ctx).id(egui::Id::unique("opening_card")).title_bar(false).movable(false).fade_in(false).show(ctx, |ui| {
        ui.set_width(480.0);
        ui.label(egui::RichText::new(title).font(semibold(13.0)));
        ui.add_space(12.0);
        for (seq, label) in &rows {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0));
                ui.label(label.as_str());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let cancel = ui.button(tr("Cancel")).on_hover_text(trf("Stop opening {name}", &[("name", label)]));
                    if cancel.clicked() {
                        closed = Some(*seq);
                    }
                });
            });
        }
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(12.0));
            ui.label(egui::RichText::new(tr("Opening the file…")).color(t.text_secondary));
        });
    });
    if let Some(seq) = closed {
        cancel(app, ctx, seq);
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(100));
}
