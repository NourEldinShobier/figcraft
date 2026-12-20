//! A control-channel `file.open` reads and decodes its file on a worker: the window keeps running,
//! several opens load together up to a cap and land in the order they were asked for, and each is
//! answered once its file is open.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::RawInput;
use figcraft_engine::Session;
use serde_json::{Value, json};

use crate::control::{ControlReply, ControlRequest};
use crate::{FigApp, NoServices};

/// File names whose worker waits, and how many workers started reading.
#[derive(Clone, Default)]
struct Held {
    names: Arc<Mutex<Vec<String>>>,
    started: Arc<AtomicUsize>,
}

impl Held {
    fn hold(&self, paths: &[String]) {
        *self.names.lock().unwrap() = paths.iter().map(|p| name(p)).collect();
    }

    fn release(&self, paths: &[String]) {
        self.names.lock().unwrap().retain(|n| !paths.iter().any(|p| name(p) == *n));
    }

    fn release_all(&self) {
        self.names.lock().unwrap().clear();
    }
}

fn name(path: &str) -> String {
    std::path::Path::new(path).file_name().unwrap().to_string_lossy().into_owned()
}

struct Rig {
    app: FigApp,
    ctx: egui::Context,
    held: Held,
    replies: Receiver<ControlReply>,
    reply: std::sync::mpsc::Sender<ControlReply>,
    dir: std::path::PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.held.release_all();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rig(tag: &str) -> Rig {
    let mut app = FigApp::new(Session::new(), Box::new(NoServices));
    // A frozen clock: no request spends any of the frame's budget.
    app.clock.set_test_now(Some(1.0));
    let held = Held::default();
    let hook = held.clone();
    app.opening.before_load = Some(Arc::new(move |path: &str| {
        hook.started.fetch_add(1, Ordering::SeqCst);
        while hook.names.lock().unwrap().contains(&name(path)) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }));
    let (reply, replies) = channel();
    let dir = std::env::temp_dir().join(format!("figcraft-open-async-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Rig { app, ctx: egui::Context::default(), held, replies, reply, dir }
}

impl Rig {
    fn files(&self, names: &[&str]) -> Vec<String> {
        names
            .iter()
            .map(|n| {
                let path = self.dir.join(n).to_string_lossy().into_owned();
                Session::new().execute("file.save", &json!({"path": path})).unwrap();
                path
            })
            .collect()
    }

    fn ask(&mut self, id: u64, method: &str, params: Value) {
        self.app.control_queue.push(ControlRequest {
            roots: None,
            id: json!(id),
            method: method.into(),
            params,
            reply: self.reply.clone(),
            state: Default::default(),
        });
    }

    fn open(&mut self, id: u64, path: &str, agent: Option<&str>) {
        let mut p = json!({"command": "file.open", "params": {"path": path}});
        if let Some(agent) = agent {
            p["agent"] = json!(agent);
        }
        self.ask(id, "engine.execute", p);
    }

    fn frame(&mut self) {
        self.app.before_input(&self.ctx);
        let mut out = self.ctx.run_ui(RawInput::default(), |ui| self.app.ui(ui));
        out.textures_delta.clear();
    }

    /// Frames until `done` holds.
    fn until(&mut self, what: &str, done: impl Fn(&Rig) -> bool) {
        for _ in 0..3000 {
            self.frame();
            if done(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("never: {what}");
    }

    fn answers(&self) -> Vec<(u64, Result<Value, String>)> {
        self.replies.try_iter().map(|r| (r.id.as_u64().unwrap(), r.result)).collect()
    }

    fn open_paths(&self) -> Vec<Option<String>> {
        self.app.session.docs.iter().map(|d| d.path.clone()).collect()
    }
}

#[test]
fn several_opens_load_together_up_to_the_cap_and_land_in_request_order() {
    let mut t = rig("order");
    let paths = t.files(&["A.figcraft", "B.figcraft", "C.figcraft", "D.figcraft", "E.figcraft"]);
    t.held.hold(&paths);
    for (i, p) in paths.iter().enumerate() {
        t.open(i as u64, p, None);
    }
    t.until("the workers started", |t| t.held.started.load(Ordering::SeqCst) == crate::opening::MAX_LOADS);
    for _ in 0..5 {
        t.frame();
    }
    assert_eq!(t.held.started.load(Ordering::SeqCst), crate::opening::MAX_LOADS, "no more than the cap read at once");
    assert_eq!(t.app.opening.loading(), crate::opening::MAX_LOADS);
    assert_eq!(t.app.session.docs.len(), 1, "no tab until a file is decoded");
    assert!(t.answers().is_empty(), "nothing is answered before its file is open");
    // The later files are read first, and wait for the first one: tabs come in the order asked.
    t.held.release(&paths[1..3]);
    for _ in 0..30 {
        t.frame();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(t.app.session.docs.len(), 1, "a file read early does not jump the queue");
    t.held.release_all();
    t.until("all five are open", |t| t.app.session.docs.len() == 6);
    let answered = t.answers();
    assert_eq!(answered.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![0, 1, 2, 3, 4], "answered in request order");
    assert!(answered.iter().all(|(_, r)| r.is_ok()), "{answered:?}");
    let opened: Vec<_> = t.open_paths().into_iter().skip(1).collect();
    assert_eq!(opened, paths.iter().cloned().map(Some).collect::<Vec<_>>());
    assert_eq!(t.app.session.active, 5, "the last file asked for is in front");
}

#[test]
fn an_agents_open_leaves_the_tab_in_front_alone() {
    let mut t = rig("agent");
    let paths = t.files(&["A.figcraft", "B.figcraft"]);
    t.open(0, &paths[0], Some("Claude"));
    t.open(1, &paths[1], Some("Claude"));
    t.until("both are open", |t| t.app.session.docs.len() == 3);
    assert_eq!(t.app.session.active, 0, "the person's tab stays in front");
    assert!(t.answers().iter().all(|(_, r)| r.is_ok()));
}

#[test]
fn the_window_keeps_answering_while_a_file_loads() {
    let mut t = rig("window");
    let paths = t.files(&["A.figcraft"]);
    t.held.hold(&paths);
    t.open(0, &paths[0], None);
    t.ask(1, "ui.focus", json!({}));
    t.until("the later request is answered", |t| t.app.control_queue.is_empty() && t.app.opening.loading() == 1);
    let early = t.answers();
    assert_eq!(early.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![1], "only the open waits: {early:?}");
    assert_eq!(t.app.inspect()["opening"], json!(["A.figcraft"]));
    t.held.release_all();
    t.until("the file is open", |t| t.app.session.docs.len() == 2);
    let late = t.answers();
    assert_eq!(late.len(), 1);
    assert_eq!(late[0].0, 0);
    assert_eq!(late[0].1.as_ref().unwrap()["id"], json!(t.app.session.docs[1].uid));
}

#[test]
fn a_second_open_of_a_path_that_is_loading_does_not_load_it_twice() {
    let mut t = rig("twice");
    let paths = t.files(&["A.figcraft"]);
    t.held.hold(&paths);
    t.open(0, &paths[0], None);
    t.open(1, &paths[0], None);
    t.until("the worker started", |t| t.held.started.load(Ordering::SeqCst) >= 1 && t.app.control_queue.is_empty());
    assert_eq!(t.app.opening.seqs().len(), 1, "one entry for the file");
    t.held.release_all();
    t.until("the file is open", |t| t.app.session.docs.len() == 2);
    t.frame();
    assert_eq!(t.held.started.load(Ordering::SeqCst), 1, "read once");
    assert_eq!(t.app.session.docs.len(), 2, "one tab");
    let answered = t.answers();
    assert_eq!(answered.len(), 2);
    assert_eq!(answered[0].1.as_ref().unwrap()["id"], answered[1].1.as_ref().unwrap()["id"], "both get the tab's id");
}

#[test]
fn closing_a_loading_file_drops_its_result() {
    let mut t = rig("close");
    let paths = t.files(&["A.figcraft", "B.figcraft"]);
    t.held.hold(&paths[..1]);
    t.open(0, &paths[0], None);
    t.open(1, &paths[1], None);
    t.until("the first worker started", |t| t.held.started.load(Ordering::SeqCst) >= 1 && t.app.control_queue.is_empty());
    let seq = t.app.opening.seqs()[0];
    crate::opening::cancel(&mut t.app, &t.ctx, seq);
    let cancelled = t.answers();
    assert_eq!(cancelled.len(), 1, "the waiter is told at once");
    assert_eq!((cancelled[0].0, cancelled[0].1.is_err()), (0, true));
    t.held.release_all();
    t.until("the other file is open", |t| t.app.session.docs.len() == 2);
    for _ in 0..20 {
        t.frame();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(t.open_paths().into_iter().skip(1).collect::<Vec<_>>(), vec![Some(paths[1].clone())], "the closed one never appears");
    assert!(t.app.opening.is_empty());
}

#[test]
fn a_file_that_cannot_be_opened_fails_as_a_plain_open_does() {
    let mut t = rig("bad");
    let broken = t.dir.join("Broken.figcraft").to_string_lossy().into_owned();
    std::fs::write(&broken, b"not a document").unwrap();
    let plain = Session::empty().execute("file.open", &json!({"path": broken})).unwrap_err().to_string();
    // From the control channel: the error is the answer, and the app stays as it was.
    t.open(0, &broken, None);
    t.until("the failure arrives", |t| t.app.opening.is_empty());
    assert_eq!(t.answers(), vec![(0, Err(plain.clone()))]);
    assert_eq!(t.app.session.docs.len(), 1);
    // From a dialog: the error shows as the usual toast.
    crate::pending_open::queue_open(&mut t.app, "file.open", json!({"path": broken}));
    t.until("the failure shows", |t| t.app.opening.is_empty() && t.app.ui.pending_opens.is_empty() && t.app.ui.last_error.is_some());
    assert_eq!(t.app.ui.last_error.as_deref(), Some(plain.as_str()));
    assert_eq!(t.app.session.docs.len(), 1);
}

/// Frames, and pauses, until every worker has ended.
fn workers_end(t: &mut Rig) {
    for _ in 0..3000 {
        if t.app.opening.live() == 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("a worker never ended");
}

fn broken(t: &Rig) -> (String, String) {
    let path = t.dir.join("Broken.figcraft").to_string_lossy().into_owned();
    std::fs::write(&path, b"not a document").unwrap();
    let why = Session::empty().execute("file.open", &json!({"path": path})).unwrap_err().to_string();
    (path, why)
}

#[test]
fn a_failed_open_of_a_person_tells_the_agent_that_joined_it_why() {
    let mut t = rig("why-user");
    let (path, why) = broken(&t);
    t.held.hold(std::slice::from_ref(&path));
    crate::pending_open::queue_open(&mut t.app, "file.open", json!({"path": path}));
    t.until("the person's open is on its way", |t| t.held.started.load(Ordering::SeqCst) == 1);
    t.open(0, &path, None);
    t.until("the agent's open joined", |t| t.app.control_queue.is_empty());
    assert_eq!(t.app.opening.seqs().len(), 1, "one entry for both");
    t.held.release_all();
    t.until("the failure is shown", |t| t.app.opening.is_empty());
    assert_eq!(t.answers(), vec![(0, Err(why.clone()))], "the agent gets the error, not an empty text");
    assert_eq!(t.app.ui.last_error.as_deref(), Some(why.as_str()));
}

#[test]
fn a_failed_open_of_an_agent_shows_the_person_that_joined_it_why() {
    let mut t = rig("why-agent");
    let (path, why) = broken(&t);
    t.held.hold(std::slice::from_ref(&path));
    t.open(0, &path, None);
    t.until("the agent's open is on its way", |t| t.held.started.load(Ordering::SeqCst) == 1 && t.app.control_queue.is_empty());
    crate::pending_open::queue_open(&mut t.app, "file.open", json!({"path": path}));
    t.until("the person's open joined", |t| t.app.ui.pending_opens.is_empty());
    assert!(t.app.ui.last_error.is_none(), "nothing failed yet");
    t.held.release_all();
    t.until("the failure is shown", |t| t.app.opening.is_empty());
    assert_eq!(t.answers(), vec![(0, Err(why.clone()))]);
    assert_eq!(t.app.ui.last_error.as_deref(), Some(why.as_str()), "the person is told too");
}

#[test]
fn a_closed_loading_file_leaves_nothing_behind_and_still_counts_against_the_cap() {
    let mut t = rig("cancelled");
    let paths = t.files(&["A.figcraft", "B.figcraft", "C.figcraft", "D.figcraft", "E.figcraft", "F.figcraft"]);
    t.held.hold(&paths[..3]);
    for (i, p) in paths[..3].iter().enumerate() {
        t.open(i as u64, p, None);
    }
    t.until("the workers started", |t| t.held.started.load(Ordering::SeqCst) == crate::opening::MAX_LOADS);
    for seq in t.app.opening.seqs() {
        crate::opening::cancel(&mut t.app, &t.ctx, seq);
    }
    for (i, p) in paths[3..].iter().enumerate() {
        t.open(10 + i as u64, p, None);
    }
    for _ in 0..30 {
        t.frame();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(t.held.started.load(Ordering::SeqCst), crate::opening::MAX_LOADS, "the closed files' workers still fill the cap");
    t.held.release_all();
    t.until("the new files are open", |t| t.app.session.docs.len() == 4);
    workers_end(&mut t);
    t.frame();
    assert_eq!(t.app.opening.drain_results(), 0, "no decoded file is left in the channel");
}

#[test]
fn the_result_of_the_only_open_that_was_closed_is_dropped() {
    let mut t = rig("only");
    let paths = t.files(&["A.figcraft"]);
    t.held.hold(&paths);
    t.open(0, &paths[0], None);
    t.until("the worker started", |t| t.held.started.load(Ordering::SeqCst) == 1 && t.app.control_queue.is_empty());
    let seq = t.app.opening.seqs()[0];
    crate::opening::cancel(&mut t.app, &t.ctx, seq);
    t.held.release_all();
    workers_end(&mut t);
    t.frame();
    assert_eq!(t.app.opening.drain_results(), 0, "nobody waits for it, so it is not kept");
}

#[test]
fn an_open_waiting_for_a_retry_answer_does_not_hold_up_an_agents_open() {
    let mut t = rig("retry");
    let paths = t.files(&["Person.figcraft", "Agent.figcraft", "Other.figcraft"]);
    assert!(crate::dialogs::import_report::offer_retry(&mut t.app, "file.open", json!({"path": paths[2]}), false));
    let person = crate::pending_open::PendingOpen {
        label: "Person.figcraft".into(),
        params: json!({"path": paths[0]}),
        command: "file.open",
        target: None,
        read: None,
    };
    assert!(crate::opening::start_user(&mut t.app, &t.ctx, person).is_none());
    t.open(7, &paths[1], None);
    t.until("the agent's open is answered", |t| t.app.opening.seqs().len() <= 1 && t.app.control_queue.is_empty());
    for _ in 0..1000 {
        if t.app.session.docs.len() == 2 {
            break;
        }
        t.frame();
        std::thread::sleep(Duration::from_millis(2));
    }
    let answered = t.answers();
    assert_eq!(answered.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![7], "the agent is answered while the offer is up");
    assert_eq!(t.open_paths().last(), Some(&Some(paths[1].clone())));
    assert_eq!(t.app.opening.labels(), vec!["Person.figcraft"], "the person's open waits for the answer");
}

fn control_open(t: &Rig, id: u64, path: &str) -> ControlRequest {
    ControlRequest {
        roots: None,
        id: json!(id),
        method: "engine.execute".into(),
        params: json!({"command": "file.open", "params": {"path": path}}),
        reply: t.reply.clone(),
        state: Default::default(),
    }
}

#[test]
fn a_file_opens_in_the_window_that_asked_for_it() {
    let mut t = rig("windows");
    let paths = t.files(&["A.figcraft"]);
    let other = crate::windows::push(&mut t.app, crate::UiState::default(), crate::restore::Geometry::default());
    // Asked in the second window's frame.
    t.app.windows.current = other;
    let r = control_open(&t, 0, &paths[0]);
    assert!(crate::opening::dispatch(&mut t.app, &t.ctx, r).is_none());
    t.app.windows.current = 0;
    crate::opening::poll(&mut t.app, &t.ctx);
    workers_end(&mut t);
    for _ in 0..5 {
        crate::opening::poll(&mut t.app, &t.ctx);
    }
    assert_eq!(t.app.session.docs.len(), 1, "the main window's frame does not make the tab");
    assert!(t.answers().is_empty());
    t.app.windows.current = other;
    crate::opening::poll(&mut t.app, &t.ctx);
    let answers = t.answers();
    assert_eq!(t.app.session.docs.len(), 2, "the window that asked makes it: {answers:?}");
    assert_eq!(answers.len(), 1);
}

#[test]
fn an_open_is_answered_while_no_frame_draws() {
    let mut t = rig("hidden");
    let paths = t.files(&["A.figcraft"]);
    t.held.hold(&paths);
    t.open(0, &paths[0], None);
    t.until("the worker started", |t| t.held.started.load(Ordering::SeqCst) == 1 && t.app.control_queue.is_empty());
    t.held.release_all();
    workers_end(&mut t);
    // The window is minimised: only the logic pass runs.
    for _ in 0..5 {
        let _ = t.ctx.run_logic(&RawInput::default(), |ctx| crate::control::background(&mut t.app, ctx));
    }
    assert_eq!(t.app.session.docs.len(), 2);
    assert_eq!(t.answers().len(), 1);
}

#[test]
fn ui_open_is_answered_when_its_file_is_open_not_before() {
    let mut t = rig("ui-open");
    let base = t.app.session.docs.len();
    let paths = t.files(&["A.figcraft"]);
    t.held.hold(&paths);
    t.ask(0, "ui.open", json!({"path": paths[0]}));
    t.until("the worker started", |t| t.held.started.load(Ordering::SeqCst) == 1 && t.app.control_queue.is_empty());
    assert_eq!(t.app.session.docs.len(), base, "the window did not read it");
    assert!(t.answers().is_empty());
    t.held.release_all();
    t.until("answered", |t| t.app.opening.is_empty() && t.app.session.docs.len() > base);
    assert_eq!(t.answers(), vec![(0, Ok(json!({"opened": true})))]);
    assert!(!t.app.ui.home);
}

#[test]
fn a_file_given_as_data_loads_on_a_worker_and_is_answered_after() {
    let mut t = rig("data");
    let base = t.app.session.docs.len();
    t.held.hold(&["x.svg".to_owned()]);
    let svg = "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxMCIgaGVpZ2h0PSIxMCI+PHJlY3Qgd2lkdGg9IjEwIiBoZWlnaHQ9IjEwIi8+PC9zdmc+";
    t.ask(0, "engine.execute", json!({"command": "file.open", "params": {"name": "x.svg", "data": svg}}));
    t.until("the worker started", |t| t.held.started.load(Ordering::SeqCst) == 1 && t.app.control_queue.is_empty());
    assert_eq!(t.app.session.docs.len(), base);
    assert!(t.answers().is_empty());
    t.held.release_all();
    t.until("answered", |t| t.app.opening.is_empty() && t.app.session.docs.len() > base);
    let answers = t.answers();
    assert_eq!(answers.len(), 1);
    assert!(answers[0].1.is_ok(), "{answers:?}");
}

#[test]
fn a_session_restore_reads_its_files_on_workers_then_brings_them_back() {
    let mut t = rig("restore");
    let base = t.app.session.docs.len();
    let paths = t.files(&["A.figcraft", "B.figcraft"]);
    t.held.hold(&paths);
    let tabs: Vec<Value> = paths.iter().map(|p| json!({"path": p})).collect();
    t.ask(0, "engine.execute", json!({"command": "session.restore", "params": {"session": {"windows": [{"tabs": tabs}]}}}));
    t.until("both workers started", |t| t.held.started.load(Ordering::SeqCst) == 2 && t.app.control_queue.is_empty());
    assert_eq!(t.app.session.docs.len(), base, "nothing was read on the window's thread");
    t.held.release(&paths[..1]);
    t.until("one is decoded", |t| t.app.opening.seqs().len() == 1);
    assert!(t.answers().is_empty(), "the restore waits for the other file");
    t.held.release_all();
    t.until("answered", |t| t.app.opening.is_empty() && t.app.session.docs.len() == base + 2);
    let answers = t.answers();
    assert_eq!(answers.len(), 1);
    assert!(answers[0].1.is_ok(), "{answers:?}");
    assert_eq!(t.open_paths().into_iter().flatten().collect::<Vec<_>>(), paths, "in the saved order");
}

#[test]
fn cancelling_one_file_of_a_restore_leaves_the_session_as_it_was() {
    let mut t = rig("restore-cancel");
    let base = t.app.session.docs.len();
    let paths = t.files(&["A.figcraft", "B.figcraft"]);
    t.held.hold(&paths);
    let tabs: Vec<Value> = paths.iter().map(|p| json!({"path": p})).collect();
    t.ask(0, "engine.execute", json!({"command": "session.restore", "params": {"session": {"windows": [{"tabs": tabs}]}}}));
    t.until("both workers started", |t| t.held.started.load(Ordering::SeqCst) == 2 && t.app.control_queue.is_empty());
    let seqs = t.app.opening.seqs();
    crate::opening::cancel(&mut t.app, &t.ctx, seqs[0]);
    t.held.release_all();
    t.until("the rest ended", |t| t.app.opening.is_empty());
    let answers = t.answers();
    assert_eq!(answers.len(), 1);
    assert!(answers[0].1.is_err(), "{answers:?}");
    assert_eq!(t.app.session.docs.len(), base);
}
