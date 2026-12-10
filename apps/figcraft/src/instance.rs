//! One window owns a profile: later launches hand their files to it and end before they show one.
//!
//! The first launch takes `<config>/instance.lock` (an OS file lock the system frees if it crashes)
//! and serves a small channel on a loopback port of its own: a fresh token, and only the methods in
//! [`ALLOWED`] (`ui.open`, `ui.invite`, `ui.focus`), refused before anything is queued, so the
//! channel can open files and bring the window forward and nothing else. Port, token and process id
//! go to `<config>/instance.json`, written for the owner only (an access list of the user alone on
//! Windows, mode `0600` in a `0700` folder on Unix; a record that can't be written so is not
//! published). Every other launch of the same
//! profile (Explorer starts one process per selected file) finds the lock busy, reads that record,
//! sends its files in order (`ui.open` queued, so they share the progress card and become tabs),
//! its invite link (`ui.invite`), then `ui.focus`, and ends. A launch that has no file only focuses.
//!
//! Nothing is lost when that fails: a launch that can't reach the owner within [`HAND_OFF`], or that
//! the owner refuses, opens a window of its own with what the owner did not take, and starts fresh
//! (no last session, nothing saved over the owner's). Each request carries the time left, so the
//! owner drops one it has not started when the launch gives up: no file opens in two windows. That
//! window takes the profile over ([`take_over`]) once the owner has ended.
//! `--control`, `FIGCRAFT_CONTROL_PORT` and the automation roots keep a process of their own ([`exempt`]),
//! as does a run with no settings folder. A start again after a graphics failure waits for the
//! lock ([`RESTART_WAIT`]): the process that ends still holds it.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use figcraft_engine::events::EventLog;
use figcraft_ui_egui::ControlRequest;
use serde_json::{Value, json};

use crate::args::Args;
use crate::control_server::{self, Running};

/// The lock file's name in the settings folder.
const LOCK: &str = "instance.lock";
/// The owner's record: `{port, token, pid}`.
const RECORD: &str = "instance.json";
/// The methods the hand-off channel queues.
pub const ALLOWED: &[&str] = &["ui.open", "ui.invite", "ui.focus"];
/// How long a launch tries to reach the owner before it opens a window of its own.
pub const HAND_OFF: Duration = Duration::from_secs(10);
/// How long a start again waits for the lock of the process it replaces.
pub const RESTART_WAIT: Duration = Duration::from_secs(5);
/// The longest one connection attempt takes.
const CONNECT: Duration = Duration::from_secs(3);
/// Between two tries.
const RETRY: Duration = Duration::from_millis(100);
/// More than a reply to our few small requests can hold.
const MAX_REPLY: u64 = 64 * 1024;

type Queue = Arc<Mutex<Vec<ControlRequest>>>;

/// What a launch carries to the window that owns the profile.
#[derive(Debug, Default)]
pub struct Launch {
    pub files: Vec<String>,
    pub join: Option<String>,
}

/// How long [`claim`] waits.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// For the lock, before handing over (a start again).
    pub restart_wait: Duration,
    /// For the owner to take everything.
    pub hand_off: Duration,
}

impl Timing {
    /// A start again after a graphics failure (`restart`) waits for the lock first.
    pub fn launch(restart: bool) -> Self {
        Self { restart_wait: if restart { RESTART_WAIT } else { Duration::ZERO }, hand_off: HAND_OFF }
    }
}

/// How [`claim`] ended.
pub enum Claim {
    /// This process owns the profile: it serves the channel ([`Primary::publish`]) and keeps the lock.
    Primary(Primary),
    /// The owner took the files: this launch ends without a window.
    Handed,
    /// The owner is there but did not take everything in time (or refused): open a window of your
    /// own, fresh, with what is left of the launch.
    Fallback(Launch),
    /// The lock can't be used (no writable settings folder): start as always.
    Unmanaged,
}

/// Whether this launch keeps a process of its own: scripts and tests that name a port or confine the
/// app (`--control`, `FIGCRAFT_CONTROL_PORT`, `--automation-*`) rely on it. `control` is the port
/// the launch opens, from the flag or the environment.
pub fn exempt(args: &Args, control: Option<u16>) -> bool {
    control.is_some() || args.control.is_some() || !args.read_roots.is_empty() || !args.write_roots.is_empty() || !args.allow_servers.is_empty()
}

/// [`claim`] for this launch: the profile in the settings folder, unless the launch is [`exempt`] or
/// has no settings folder. A start again ([`graphics::ATTEMPT_ENV`](crate::graphics::ATTEMPT_ENV))
/// waits for the lock first.
pub fn enter(args: &Args, control: Option<u16>) -> Claim {
    let Some(dir) = crate::services::config_dir().filter(|_| !exempt(args, control)) else { return Claim::Unmanaged };
    let launch = Launch { files: args.files.clone(), join: args.join.clone() };
    claim(&dir, &launch, Timing::launch(std::env::var_os(crate::graphics::ATTEMPT_ENV).is_some()))
}

/// Writes the record readable by its user alone ([`owner_only`]); a fake in tests.
type WriteRecord = fn(&Path, &str) -> std::io::Result<()>;

fn owner_only(path: &Path, record: &str) -> std::io::Result<()> {
    crate::agents::control_app().write_token_file(path, record)
}

/// The profile's owner: holds the lock until it is dropped, and the channel and record while published.
pub struct Primary {
    _lock: File,
    dir: PathBuf,
    serving: Option<Running>,
}

impl Primary {
    /// Serve the hand-off channel and write the record, from now on found by later launches. Its
    /// requests wait in `queue` for the window, which `ctx` wakes.
    pub fn publish(&mut self, queue: Queue, ctx: Arc<Mutex<Option<egui::Context>>>, events: Arc<EventLog>) -> std::io::Result<()> {
        self.publish_with(owner_only, queue, ctx, events)
    }

    /// [`Primary::publish`] with the record written by `write`. A record that can't be written for
    /// its user alone is not published: it holds the token.
    fn publish_with(
        &mut self,
        write: WriteRecord,
        queue: Queue,
        ctx: Arc<Mutex<Option<egui::Context>>>,
        events: Arc<EventLog>,
    ) -> std::io::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let token = craft_control::server::new_token().ok_or_else(|| std::io::Error::other("no random token could be made"))?;
        let port = listener.local_addr()?.port();
        let running = control_server::serve_only(listener, token.clone(), ALLOWED, queue, ctx, events)?;
        let record = json!({"port": port, "token": token, "pid": std::process::id()});
        if let Err(e) = write(&self.dir.join(RECORD), &record.to_string()) {
            running.stop();
            remove_record(&self.dir);
            return Err(e);
        }
        self.serving = Some(running);
        Ok(())
    }

    /// Stop serving and remove the record, keeping the lock: a window that is closing is out of
    /// reach, but the next launch must not own the profile before this one has saved it.
    pub fn unpublish(&mut self) {
        if let Some(running) = self.serving.take() {
            running.stop();
            remove_record(&self.dir);
        }
    }
}

/// The record and the process file the owner-only writer leaves beside it.
fn remove_record(dir: &Path) {
    let record = dir.join(RECORD);
    let _ = std::fs::remove_file(craft_control::auth::pid_path(&record));
    let _ = std::fs::remove_file(record);
}

impl Drop for Primary {
    fn drop(&mut self) {
        self.unpublish();
    }
}

/// Take the profile in `dir`, or hand `launch` to the window that has it.
pub fn claim(dir: &Path, launch: &Launch, timing: Timing) -> Claim {
    let lock = match std::fs::create_dir_all(dir).and_then(|()| File::options().write(true).create(true).truncate(false).open(dir.join(LOCK))) {
        Ok(lock) => lock,
        Err(e) => {
            log::warn!("instance lock: can't open it in {}: {e}", dir.display());
            return Claim::Unmanaged;
        }
    };
    let primary = |lock: File| Claim::Primary(owned(lock, dir));
    let waiting_since = Instant::now();
    loop {
        match try_lock(&lock) {
            Ok(()) => return primary(lock),
            Err(false) => return Claim::Unmanaged,
            Err(true) if waiting_since.elapsed() >= timing.restart_wait => break,
            Err(true) => std::thread::sleep(RETRY / 2),
        }
    }
    let deadline = Instant::now() + timing.hand_off;
    let mut sent = Sent::default();
    loop {
        let delivery = read_record(dir).map(|record| deliver(&record, launch, &mut sent, deadline));
        if matches!(delivery, Some(Delivery::Done)) {
            return Claim::Handed;
        }
        // A refusal is final (sending again gets the same answer), and so is the deadline.
        let over = matches!(delivery, Some(Delivery::Refused)) || Instant::now() >= deadline;
        // The owner may have ended since: then this launch is the owner.
        match try_lock(&lock) {
            Ok(()) => return primary(lock),
            Err(false) => return Claim::Unmanaged,
            Err(true) if over => return fallback(launch, &sent),
            Err(true) => {}
        }
        std::thread::sleep(RETRY);
    }
}

/// `Err(true)`: busy; `Err(false)`: the lock can't be used at all.
fn try_lock(lock: &File) -> Result<(), bool> {
    match lock.try_lock() {
        Ok(()) => Ok(()),
        Err(std::fs::TryLockError::WouldBlock) => Err(true),
        Err(std::fs::TryLockError::Error(e)) => {
            log::warn!("instance lock: {e}");
            Err(false)
        }
    }
}

fn owned(lock: File, dir: &Path) -> Primary {
    // A record left by a process that ended is no longer anyone's.
    remove_record(dir);
    Primary { _lock: lock, dir: dir.to_path_buf(), serving: None }
}

/// The profile of a fallback window ([`Claim::Fallback`]) once its owner has ended: the lock if it
/// is free now. The window then saves the session and serves later launches as an owner does.
pub fn take_over(dir: &Path) -> Option<Primary> {
    let lock = File::options().write(true).create(true).truncate(false).open(dir.join(LOCK)).ok()?;
    try_lock(&lock).ok().map(|()| owned(lock, dir))
}

/// What the owner did not take of `launch`: its files after the `sent` ones, and the invite unless sent.
fn fallback(launch: &Launch, sent: &Sent) -> Claim {
    log::warn!("the running FigCraft window did not take the files in time: opening the rest in a window of their own");
    Claim::Fallback(Launch { files: launch.files.iter().skip(sent.files).cloned().collect(), join: launch.join.clone().filter(|_| !sent.join) })
}

/// Where the owner listens and the token its channel wants.
struct Record {
    port: u16,
    token: String,
}

fn read_record(dir: &Path) -> Option<Record> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(RECORD)).ok()?).ok()?;
    Some(Record { port: u16::try_from(v.get("port")?.as_u64()?).ok()?, token: v.get("token")?.as_str()?.to_owned() })
}

/// What the owner took already, so that a retry sends the rest.
#[derive(Default)]
struct Sent {
    files: usize,
    join: bool,
}

/// One connection to the owner's channel.
struct Client {
    out: TcpStream,
    reader: BufReader<TcpStream>,
    token: String,
    next_id: u64,
    deadline: Instant,
}

impl Client {
    fn connect(record: &Record, deadline: Instant) -> std::io::Result<Self> {
        let left = deadline.saturating_duration_since(Instant::now());
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, record.port));
        let out = TcpStream::connect_timeout(&addr, left.min(CONNECT).max(Duration::from_millis(1)))?;
        let reader = BufReader::new(out.try_clone()?);
        Ok(Self { out, reader, token: record.token.clone(), next_id: 0, deadline })
    }

    /// Send one request, with the time left as its `timeoutMs`: the owner drops it unstarted when
    /// that runs out, as we stop waiting then. The token is never logged.
    fn ask(&mut self, method: &str, params: Value) -> Answer {
        self.next_id += 1;
        let left = self.deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
        // The reader reads, and a clone of a socket does not keep the other's timeout on Windows.
        if self.reader.get_ref().set_read_timeout(Some(left)).and_then(|()| self.out.set_write_timeout(Some(left))).is_err() {
            return Answer::Lost;
        }
        let wait = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
        let request = json!({"id": self.next_id, "method": method, "params": params, "token": self.token, "timeoutMs": wait});
        let mut reply = String::new();
        let answered = writeln!(self.out, "{request}").is_ok() && (&mut self.reader).take(MAX_REPLY).read_line(&mut reply).is_ok_and(|n| n > 0);
        let answer =
            match serde_json::from_str::<Value>(&reply).ok().filter(|v| answered && v.get("id").and_then(Value::as_u64) == Some(self.next_id)) {
                Some(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => Answer::Took,
                Some(_) => Answer::Refused,
                None => Answer::Lost,
            };
        if !matches!(answer, Answer::Took) {
            log::info!("the running window did not accept {method}");
        }
        answer
    }
}

/// How the owner answered one request.
enum Answer {
    Took,
    /// `ok: false`: it will not take it, however often it is sent.
    Refused,
    /// No reply (yet): the connection failed or the owner is busy.
    Lost,
}

/// How far [`deliver`] got.
enum Delivery {
    Done,
    Refused,
    Retry,
}

/// The path as the owner can use it: its working folder is not ours.
fn absolute(path: &str) -> String {
    std::path::absolute(path).map_or_else(|_| path.to_string(), |p| p.to_string_lossy().into_owned())
}

/// Send what `sent` shows is left of `launch`, in order, then ask the window to come forward.
/// [`Delivery::Done`] once the owner took all of it (the focus request may be refused: the files
/// are in either way).
fn deliver(record: &Record, launch: &Launch, sent: &mut Sent, deadline: Instant) -> Delivery {
    let Ok(mut owner) = Client::connect(record, deadline) else { return Delivery::Retry };
    let failed = |answer: Answer| if matches!(answer, Answer::Refused) { Delivery::Refused } else { Delivery::Retry };
    while let Some(file) = launch.files.get(sent.files) {
        match owner.ask("ui.open", json!({"path": absolute(file), "queued": true})) {
            Answer::Took => sent.files += 1,
            other => return failed(other),
        }
    }
    if let Some(link) = launch.join.as_deref().filter(|_| !sent.join) {
        match owner.ask("ui.invite", json!({"link": link})) {
            Answer::Took => sent.join = true,
            other => return failed(other),
        }
    }
    owner.ask("ui.focus", json!({}));
    Delivery::Done
}

#[cfg(test)]
#[path = "instance_tests.rs"]
mod tests;
