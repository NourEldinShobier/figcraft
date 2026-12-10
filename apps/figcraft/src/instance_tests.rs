#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

use figcraft_ui_egui::ControlReply;

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("figcraft-instance-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const SHORT: Timing = Timing { restart_wait: Duration::ZERO, hand_off: Duration::from_millis(300) };
const LONG: Timing = Timing { restart_wait: Duration::ZERO, hand_off: Duration::from_secs(20) };

fn launch(files: &[&str], join: Option<&str>) -> Launch {
    Launch { files: files.iter().map(|f| (*f).to_string()).collect(), join: join.map(str::to_string) }
}

fn primary(dir: &Path) -> Primary {
    match claim(dir, &launch(&[], None), SHORT) {
        Claim::Primary(primary) => primary,
        _ => panic!("the first launch must own the profile"),
    }
}

/// A window that answers every queued request and notes `(method, params)` in order, until dropped.
struct Window {
    queue: Queue,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
    stop: Arc<AtomicBool>,
}

/// The record written as a plain file: the owner-only writer starts a system tool on Windows, which
/// in a test binary disturbs the sockets of tests running beside it.
fn plain(path: &Path, record: &str) -> std::io::Result<()> {
    crate::services::write_private(path, record.as_bytes())
}

impl Window {
    fn start() -> Self {
        Self::answering(usize::MAX)
    }

    /// A window that answers `limit` requests and leaves the rest waiting in the queue.
    fn answering(limit: usize) -> Self {
        let window = Self { queue: Arc::default(), seen: Arc::default(), stop: Arc::default() };
        let (queue, seen, stop) = (window.queue.clone(), window.seen.clone(), window.stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let requests: Vec<ControlRequest> = std::mem::take(&mut *queue.lock().unwrap());
                for request in requests {
                    if seen.lock().unwrap().len() >= limit {
                        queue.lock().unwrap().push(request);
                        continue;
                    }
                    seen.lock().unwrap().push((request.method.clone(), request.params.clone()));
                    let _ = request.reply.send(ControlReply { id: request.id.clone(), result: Ok(json!({"queued": true})) });
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        window
    }

    fn publish(&self, owner: &mut Primary) {
        owner.publish_with(plain, self.queue.clone(), Arc::default(), Arc::new(EventLog::default())).unwrap();
    }

    fn methods(&self) -> Vec<String> {
        self.seen.lock().unwrap().iter().map(|(m, _)| m.clone()).collect()
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[test]
fn a_second_launch_hands_its_files_over_in_order_then_focuses() {
    let dir = folder("order");
    let (mut owner, window) = (primary(&dir), Window::start());
    window.publish(&mut owner);
    let files = ["one.figcraft", "two.figcraft", "three.figcraft"];
    assert!(matches!(claim(&dir, &launch(&files, None), LONG), Claim::Handed));
    assert_eq!(window.methods(), ["ui.open", "ui.open", "ui.open", "ui.focus"]);
    let seen = window.seen.lock().unwrap();
    for (i, file) in files.iter().enumerate() {
        assert_eq!(seen[i].1["queued"], json!(true), "queued behind the progress card");
        assert!(seen[i].1["path"].as_str().unwrap().ends_with(file), "{:?}", seen[i].1);
        assert!(Path::new(seen[i].1["path"].as_str().unwrap()).is_absolute(), "the owner's working folder is not ours");
    }
    drop(seen);
    drop(owner);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_launch_without_files_only_focuses_and_a_link_goes_as_an_invite() {
    let dir = folder("focus");
    let (mut owner, window) = (primary(&dir), Window::start());
    window.publish(&mut owner);
    assert!(matches!(claim(&dir, &launch(&[], None), LONG), Claim::Handed));
    assert_eq!(window.methods(), ["ui.focus"]);
    assert!(matches!(claim(&dir, &launch(&["a.figcraft"], Some("figcraft://join?host=h&file=f")), LONG), Claim::Handed));
    assert_eq!(window.methods(), ["ui.focus", "ui.open", "ui.invite", "ui.focus"]);
    drop(owner);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_launch_beside_an_owner_that_never_answers_falls_back_after_the_timeout() {
    let dir = folder("fallback");
    // The owner holds the lock but publishes nothing.
    let _owner = primary(&dir);
    assert!(matches!(claim(&dir, &launch(&["a.figcraft"], None), SHORT), Claim::Fallback(_)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_record_with_the_wrong_token_is_never_trusted_and_falls_back() {
    let dir = folder("token");
    let (mut owner, window) = (primary(&dir), Window::start());
    window.publish(&mut owner);
    let mut record: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(RECORD)).unwrap()).unwrap();
    record["token"] = json!("not-the-token");
    std::fs::write(dir.join(RECORD), record.to_string()).unwrap();
    assert!(matches!(claim(&dir, &launch(&["a.figcraft"], None), SHORT), Claim::Fallback(_)));
    assert!(window.methods().is_empty(), "nothing reached the window");
    drop(owner);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_record_that_appears_late_still_takes_the_files() {
    let dir = folder("late");
    let (mut owner, window) = (primary(&dir), Window::start());
    let publishing = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        window.publish(&mut owner);
        (owner, window)
    });
    assert!(matches!(claim(&dir, &launch(&["a.figcraft"], None), LONG), Claim::Handed));
    let (owner, window) = publishing.join().unwrap();
    assert_eq!(window.methods(), ["ui.open", "ui.focus"]);
    drop(owner);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_stale_record_with_a_free_lock_makes_this_launch_the_owner() {
    let dir = folder("stale");
    std::fs::write(dir.join(RECORD), json!({"port": 9, "token": "stale", "pid": 1}).to_string()).unwrap();
    let mut owner = primary(&dir);
    assert!(read_record(&dir).is_none(), "the old record is gone");
    Window::start().publish(&mut owner);
    let record = read_record(&dir).unwrap();
    assert_ne!((record.port, record.token.as_str()), (9, "stale"), "the record is this launch's");
    drop(owner);
    assert!(read_record(&dir).is_none(), "a closing owner takes its record away");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_start_again_waits_for_the_lock_of_the_process_it_replaces() {
    let dir = folder("restart");
    let owner = primary(&dir);
    let ends = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(owner);
    });
    let timing = Timing { restart_wait: Duration::from_secs(20), hand_off: SHORT.hand_off };
    assert!(matches!(claim(&dir, &launch(&["a.figcraft"], None), timing), Claim::Primary(_)), "it did not hand its file to the dying window");
    ends.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn launches_that_name_a_port_or_confine_the_app_keep_their_own_process() {
    let plain = Args::default();
    assert!(!exempt(&plain, None));
    assert!(exempt(&plain, Some(7979)), "FIGCRAFT_CONTROL_PORT");
    assert!(exempt(&Args { control: Some(1), ..Args::default() }, None));
    assert!(exempt(&Args { read_roots: vec!["r".into()], ..Args::default() }, None));
    assert!(exempt(&Args { write_roots: vec!["w".into()], ..Args::default() }, None));
    assert!(exempt(&Args { allow_servers: vec!["ws://h".into()], ..Args::default() }, None));
    assert!(!exempt(&Args { files: vec!["a.figcraft".into()], fresh: true, ..Args::default() }, None));
}

/// What a fallback window opens after `claim` gave up.
fn rest(claim: Claim) -> Launch {
    match claim {
        Claim::Fallback(rest) => rest,
        _ => panic!("the launch must fall back"),
    }
}

#[test]
fn a_fallback_opens_only_what_the_owner_did_not_take() {
    let dir = folder("rest");
    let (mut owner, window) = (primary(&dir), Window::answering(1));
    window.publish(&mut owner);
    let link = "figcraft://join?host=h&file=f";
    let left = rest(claim(&dir, &launch(&["a.figcraft", "b.figcraft", "c.figcraft"], Some(link)), SHORT));
    assert_eq!(left.files, ["b.figcraft", "c.figcraft"], "a is open in the owner already");
    assert_eq!(left.join.as_deref(), Some(link));
    let dir2 = folder("rest2");
    let (mut owner2, window2) = (primary(&dir2), Window::answering(1));
    window2.publish(&mut owner2);
    let left = rest(claim(&dir2, &launch(&["a.figcraft"], Some(link)), SHORT));
    assert!(left.files.is_empty(), "the file was taken");
    assert_eq!(left.join.as_deref(), Some(link), "the invite was not");
    drop((owner, owner2));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn a_request_the_launch_gave_up_on_is_dropped_by_the_owner() {
    let dir = folder("cancel");
    // An owner whose window never draws: the request waits in its queue.
    let (mut owner, window) = (primary(&dir), Window::answering(0));
    window.publish(&mut owner);
    assert_eq!(rest(claim(&dir, &launch(&["a.figcraft"], None), SHORT)).files, ["a.figcraft"]);
    // The window holds the request for a moment on each pass, so the queue is read until it shows it.
    let dropped = || {
        let queue = window.queue.lock().unwrap();
        !queue.is_empty() && queue.iter().all(ControlRequest::is_cancelled)
    };
    let started = Instant::now();
    while !dropped() && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(dropped(), "the window would open a.figcraft a second time");
    drop(owner);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refusal_ends_the_wait_at_once() {
    let dir = folder("refused");
    let (mut owner, window) = (primary(&dir), Window::start());
    window.publish(&mut owner);
    let mut record: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(RECORD)).unwrap()).unwrap();
    record["token"] = json!("not-the-token");
    std::fs::write(dir.join(RECORD), record.to_string()).unwrap();
    let started = Instant::now();
    assert_eq!(rest(claim(&dir, &launch(&["a.figcraft"], None), LONG)).files, ["a.figcraft"]);
    assert!(started.elapsed() < LONG.hand_off / 2, "it retried a refusal until the deadline");
    drop(owner);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_record_that_cant_be_written_for_its_user_alone_is_not_published() {
    let dir = folder("private");
    let mut owner = primary(&dir);
    let refuses: WriteRecord = |_, _| Err(std::io::Error::other("no owner-only access list"));
    assert!(owner.publish_with(refuses, Arc::default(), Arc::default(), Arc::new(EventLog::default())).is_err());
    assert!(owner.serving.is_none(), "the channel stopped");
    assert!(read_record(&dir).is_none(), "no token was left for others to read");
    drop(owner);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_fallback_window_takes_the_profile_once_its_owner_has_ended() {
    let dir = folder("takeover");
    let mut owner = primary(&dir);
    Window::start().publish(&mut owner);
    assert!(take_over(&dir).is_none(), "the owner still has it");
    drop(owner);
    let taken = take_over(&dir).expect("the lock is free");
    assert!(take_over(&dir).is_none(), "and now this window has it");
    assert!(read_record(&dir).is_none());
    drop(taken);
    let _ = std::fs::remove_dir_all(&dir);
}
