use super::import_ids::Renames;
use super::load::{
    ext, file_stem, import_summary, load_path, load_path_with_budget, load_with, read, rest_images, sibling_variables, variables_param,
};
use super::*;

/// How many files File ▸ Open recent keeps.
pub const MAX_RECENT: usize = 20;

/// Put `path` at the top of the recent files.
pub(super) fn remember(s: &mut Session, path: &str) {
    let r = &mut s.prefs.recent_files;
    r.retain(|p| p != path);
    r.insert(0, path.to_string());
    r.truncate(MAX_RECENT);
}

/// Take the recent files `drop` picks off the list, noting them as forgotten.
fn forget(s: &mut Session, drop: impl Fn(&String) -> bool) {
    let (gone, kept): (Vec<_>, _) = std::mem::take(&mut s.prefs.recent_files).into_iter().partition(|r| drop(r));
    s.prefs.recent_files = kept;
    s.prefs.forgotten_recents.extend(gone);
}

pub(super) fn open_recent(s: &mut Session, p: &Value) -> Result<Value> {
    use crate::file_access::{Access, allow, allowed};
    const CMD: &str = "file.openRecent";
    // Confined to automation roots, the recent files outside them are never listed, opened, removed
    // or named: `index` counts the files listed.
    let listed = |r: &String| allowed(r, Access::Read);
    if p.get("clear").and_then(Value::as_bool) == Some(true) {
        forget(s, listed);
    }
    if let Some(gone) = string(p, "remove") {
        forget(s, |r| *r == gone && listed(r));
    }
    let path = match (string(p, "path"), num(p, "index")) {
        (Some(path), _) => {
            allow(&path, Access::Read)?;
            Some(path)
        }
        (None, Some(_)) => {
            let i = req_index(CMD, p, "index")?;
            Some(s.prefs.recent_files.iter().filter(|r| listed(r)).nth(i).cloned().ok_or_else(|| bad(CMD, "no such recent file"))?)
        }
        _ => None,
    };
    if let Some(path) = path {
        if !crate::file_access::exists(&path) {
            forget(s, |r| *r == path);
            return Err(bad(CMD, format!("{path} no longer exists")));
        }
        return open(s, &json!({"path": path, "higherFigLimits": boolean(p, "higherFigLimits").unwrap_or(false)}));
    }
    let files: Vec<Value> = s
        .prefs
        .recent_files
        .iter()
        .filter(|r| listed(r))
        .map(|r| {
            let name = std::path::Path::new(r).file_name().map_or_else(|| r.clone(), |f| f.to_string_lossy().into_owned());
            json!({"path": r, "name": name, "exists": crate::file_access::exists(r)})
        })
        .collect();
    Ok(json!({"files": files}))
}

/// Whether the open tab's file `tab` is `path`. A file keeps its name through a `..` or a short-name
/// alias of its folder, so a tab with another name is looked up on disk only when its name can differ
/// for the same file ([`may_be_renamed`]): two opens per tab otherwise, slow on a network drive.
fn is_that_file(tab: &str, path: &str) -> bool {
    let name = |p: &str| std::path::Path::new(p).file_name().map(|n| n.to_ascii_lowercase());
    (name(tab) == name(path) || may_be_renamed(tab) || may_be_renamed(path)) && crate::file_access::same_file(tab, path)
}

/// Whether the file at `path` can be reached by a name that shares nothing with this one: it is a
/// link, or has a short name (`DESIGN~1.FIG`) or letters ASCII doesn't fold (`É` and `é`).
/// shortcut: a hard link with an unrelated name isn't recognised; that needs a file id per tab.
fn may_be_renamed(path: &str) -> bool {
    let p = std::path::Path::new(path);
    let name = p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    !name.is_ascii() || name.contains('~') || crate::file_access::link_metadata(p).is_ok_and(|m| m.is_symlink())
}

/// The tab that has `path` open (also through a path alias).
fn tab_for(s: &Session, path: &str) -> Option<usize> {
    s.docs.iter().position(|d| d.path.as_deref().is_some_and(|tab| is_that_file(tab, path)))
}

/// A link may come from a web page: only a local `.figcraft` path is read, never a UNC share.
pub fn local_figcraft(f: &str) -> bool {
    !f.starts_with("\\\\") && !f.starts_with("//") && f.to_ascii_lowercase().ends_with(".figcraft")
}

/// The canonical path of the file a link from outside names, once it is a local `.figcraft` file
/// that exists (no UNC share, also not through a link); the error says what is wrong.
pub fn link_file(f: &str) -> std::result::Result<String, String> {
    if !local_figcraft(f) {
        return Err("`file` must be a local .figcraft path".into());
    }
    let canon = crate::file_access::canonical(f).map_err(|_| format!("{f} doesn't exist"))?.to_string_lossy().into_owned();
    // Windows spells a canonical path `\\?\C:\…`; a share is `\\?\UNC\…`.
    let plain = canon.strip_prefix(r"\\?\").unwrap_or(&canon).to_owned();
    if !local_figcraft(&plain) || !crate::file_access::metadata(&plain).is_ok_and(|m| m.is_file()) {
        return Err("`file` must be a local .figcraft file".into());
    }
    Ok(plain)
}

/// Whether `a` and `b` name the same file (the check `file.open` makes against its tabs).
pub fn same_open_file(a: &str, b: &str) -> bool {
    a == b || is_that_file(a, b)
}

/// A file to read from disk and decode: everything `file.open` does to a new path before a tab
/// exists. It owns what it needs, so it runs on any thread ([`LoadJob::run`]) while the window keeps
/// drawing; the tab is made afterwards by `file.open` itself, from [`Session::preload`].
pub struct LoadJob {
    path: String,
    variables: Option<Value>,
    higher: bool,
    /// The file access roots of the call that asked: the worker reads under them.
    roots: Option<Arc<crate::file_access::Roots>>,
    /// The contents (base64) of a file that comes as `data`: `path` is then its name.
    data: Option<String>,
}

/// A decoded file, ready to become a tab: the document, and what `file.open` says about it.
pub struct Opened {
    path: String,
    ds: DocState,
    summary: Value,
    issues: Vec<String>,
    /// What the app tells the user about a file that lost something while opening.
    message: Option<String>,
    warnings: bool,
    retryable: bool,
    /// Made from `data`: there is no file to remember.
    from_data: bool,
    /// The file's stamp before it was read: a different one later means the decode is stale.
    read_at: Option<crate::library::Stamp>,
}

/// What a [`LoadJob`] made, errors included: `file.open` for the same path returns exactly it.
pub struct Preloaded {
    path: String,
    from_data: bool,
    result: Result<Opened>,
}

impl Preloaded {
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The file's stamp as the decode saw it (taken before reading); none when it failed.
    pub fn stamp(&self) -> Option<crate::file_access::Stamp> {
        self.result.as_ref().ok().and_then(|o| o.ds.on_disk.clone())
    }
}

impl LoadJob {
    /// The file's path, or its name when it comes as `data`.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Whether the contents come with the call (`data`) rather than from a file on disk.
    pub fn is_data(&self) -> bool {
        self.data.is_some()
    }

    /// Read and decode the file on this thread, under the roots of the call that asked. A panic is
    /// an error, so a load handed to a worker always ends in a result.
    pub fn run(self) -> Preloaded {
        let path = self.path.clone();
        let roots = self.roots.clone();
        let from_data = self.data.is_some();
        let result = crate::file_access::confined(roots.as_ref(), || crate::guard::run("file.open", || self.decode()));
        Preloaded { path, from_data, result }
    }

    fn decode_data(self, data: &str) -> Result<Opened> {
        let name = self.path;
        let data = data.split_once(',').map_or(data, |(_, b)| b);
        let bytes = base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|e| bad("file.open", e.to_string()))?;
        let (loaded, rest, retryable) = load_with(&bytes, &name, self.variables.as_ref(), &figcraft_format::rest::no_images, self.higher)?;
        let warnings = rest || matches!(ext(&name).as_str(), "svg" | "penpot");
        let summary = import_summary(&loaded.doc);
        let ds = DocState::new(loaded.doc, None).with_versions(loaded.versions).with_branches(loaded.branches);
        Ok(Opened { path: name, ds, summary, issues: loaded.issues, message: None, warnings, retryable, from_data: true, read_at: None })
    }

    fn decode(mut self) -> Result<Opened> {
        if let Some(data) = self.data.take() {
            return self.decode_data(&data);
        }
        let path = self.path;
        // Stamped before reading: a change made during the read makes the next save refuse.
        let on_disk = crate::library::stat(&path).ok();
        let (loaded, rest, retryable) = load_path_with_budget(&path, self.variables.as_ref(), self.higher)?;
        let native = !rest && matches!(ext(&path).as_str(), "figcraft" | "json");
        let warnings = rest || matches!(ext(&path).as_str(), "svg" | "penpot");
        // A native file that lost something (a damaged image, say): the app says so, not only the result.
        let message = ((native || warnings) && !loaded.issues.is_empty()).then(|| match loaded.issues.as_slice() {
            [one] => format!("{}: {one}", file_stem(&path)),
            more => format!("{}: {} problems were repaired or left out while opening it, e.g. {}", file_stem(&path), more.len(), more[0]),
        });
        let summary = import_summary(&loaded.doc);
        let images_left_out = if native { loaded.images_past_budget } else { 0 };
        let versions_left_out = if native { loaded.versions_past_budget } else { 0 };
        let mut ds = DocState::new(loaded.doc, native.then(|| path.clone()))
            .with_versions(loaded.versions)
            .with_branches(loaded.branches)
            .with_images_left_in_file(&path, images_left_out)
            .with_versions_left_in_file(&path, versions_left_out);
        let read_at = on_disk.clone();
        ds.on_disk = on_disk.filter(|_| native);
        Ok(Opened { path, ds, summary, issues: loaded.issues, message, warnings, retryable, from_data: false, read_at })
    }
}

impl Session {
    /// The decoding `file.open` with `p` would do for a file that is not open yet, to run on a
    /// worker ([`LoadJob::run`]) and hand back through [`Session::preload`]. `None` when the call
    /// has nothing to decode (the file is open already, comes as `data`, or is a dry run): run it as it is. Does
    /// the cheap checks `file.open` makes first, so a path that isn't allowed fails here.
    pub fn open_job(&self, p: &Value) -> Result<Option<LoadJob>> {
        let variables = variables_param("file.open", p, false)?;
        // A dry run, a `where` and the like are the command's to handle: it runs as it is.
        if crate::session::generic::has_generic("file.open", p) {
            return Ok(None);
        }
        let Some(path) = string(p, "path") else {
            let (Some(data), Some(name)) = (string(p, "data"), string(p, "name")) else { return Ok(None) };
            let higher = boolean(p, "higherFigLimits").unwrap_or(false);
            return Ok(Some(LoadJob { path: name, variables, higher, roots: None, data: Some(data) }));
        };
        if let Err(refused) = crate::file_access::allow(&path, crate::file_access::Access::Read) {
            // `file.open` itself decides whether an open file outside the folders may be reloaded.
            return if boolean(p, "reload") == Some(true) { Ok(None) } else { Err(refused) };
        }
        if tab_for(self, &path).is_some() {
            return Ok(None);
        }
        let higher = boolean(p, "higherFigLimits").unwrap_or(false);
        Ok(Some(LoadJob { path, variables, higher, roots: crate::file_access::current(), data: None }))
    }

    /// Keep a decoded file for the next `file.open` of its path, which uses it instead of reading
    /// the file again (once).
    pub fn preload(&mut self, done: Preloaded) {
        self.preloaded.retain(|p| !(p.path == done.path && p.from_data == done.from_data));
        self.preloaded.push(done);
    }

    /// The tabs whose file another program replaced and that `file.refresh` would decode on the
    /// calling thread: clean, not held by an edit in progress, not waiting out a failed attempt.
    /// Run each ([`LoadJob::run`]) on a worker and hand it back through [`Session::preload`]; the
    /// next `file.refresh` takes it instead of reading the file.
    pub fn refresh_jobs(&self) -> Vec<(u64, LoadJob)> {
        let now = web_time::Instant::now();
        self.docs
            .iter()
            .filter_map(|ds| {
                let (path, was) = (ds.path.as_ref()?, ds.on_disk.as_ref()?);
                let stamp = crate::library::stat(path).ok().filter(|s| s != was)?;
                let waiting = ds.refresh_failure.as_ref().is_some_and(|f| f.path == *path && f.stamp.as_ref() == Some(&stamp) && f.retry_at > now);
                let held = ds.is_dirty()
                    || ds.branch_of.is_some()
                    || ds.interaction.is_some()
                    || ds.text_edit.is_some()
                    || ds.text_preview.is_some()
                    || ds.preview.is_some()
                    || self.live_of(ds.uid).doc_uid.is_some()
                    || self.docs.iter().any(|b| b.branch_of.as_ref().is_some_and(|(uid, _)| *uid == ds.uid));
                let job = LoadJob { path: path.clone(), variables: None, higher: false, roots: crate::file_access::current(), data: None };
                (!waiting && !held).then_some((ds.uid, job))
            })
            .collect()
    }

    /// Forget what [`Session::preload`] kept for `path` and `file.open` didn't take.
    pub fn drop_preloaded(&mut self, path: &str) {
        self.preloaded.retain(|p| p.from_data || !same_open_file(&p.path, path));
    }

    pub(crate) fn take_preloaded(&mut self, path: &str, from_data: bool) -> Option<Result<Opened>> {
        let i = self
            .preloaded
            .iter()
            .position(|p| p.from_data == from_data && (if from_data { p.path == path } else { same_open_file(&p.path, path) }))?;
        let result = self.preloaded.remove(i).result;
        // A file that changed on disk since it was decoded is read again, never shown from the old decode.
        if let Ok(o) = &result
            && let Some(read) = &o.read_at
            && crate::library::stat(&o.path).ok().as_ref() != Some(read)
        {
            return None;
        }
        Some(result)
    }
}

pub(crate) fn open(s: &mut Session, p: &Value) -> Result<Value> {
    let variables = variables_param("file.open", p, false)?;
    // false: the tab the person is looking at stays the active one. Without `activate`, a person's
    // call switches to the file and an AI agent's call leaves the tab in front alone.
    let activate = boolean(p, "activate").unwrap_or(!s.is_agent_call());
    if string(p, "path").is_none()
        && let Some(d) = string(p, "data")
    {
        return open_data(s, d, p, variables, activate);
    }
    let path = req_string("file.open", p, "path")?;
    if let Err(refused) = crate::file_access::allow(&path, crate::file_access::Access::Read) {
        // Outside the folders, only a file already open in a clean tab may be read again.
        let tab = tab_for(s, &path).and_then(|i| s.docs.get(i)).filter(|d| !d.is_dirty()).and_then(|d| d.path.clone());
        let Some(tab) = tab.filter(|_| boolean(p, "reload") == Some(true)) else { return Err(refused) };
        let mut again = p.clone();
        again["path"] = json!(tab);
        return crate::file_access::rereading(&path, &tab, || open(s, &again)).unwrap_or(Err(refused));
    }
    // Already open (also through a path alias): switch to it, and say when the file changed on
    // disk since this tab read or saved it (`stale`), or read it again (`reload`).
    if let Some(i) = tab_for(s, &path) {
        let previous = s.ds().ok().map(|d| d.uid);
        // The checks and `revert` work on the active tab: it is this one while they run.
        s.active = i;
        // The person opening a file an agent has open takes it over: it stays when the agent leaves.
        if !s.is_agent_call()
            && let Some(ds) = s.docs.get_mut(i)
        {
            (ds.owner, ds.user_touched) = (None, true);
        }
        let result = reopen(s, p, &path, i);
        // Every way out, errors included, leaves the person's tab in front when `activate` is false.
        if !activate && let Some(b) = previous.and_then(|u| s.docs.iter().position(|d| d.uid == u)) {
            s.active = b;
        }
        return result;
    }
    // Decoded already (on a worker) when the app asked for it ahead; else here.
    let opened = match s.take_preloaded(&path, false) {
        Some(done) => done?,
        None => LoadJob { path, variables, higher: boolean(p, "higherFigLimits").unwrap_or(false), roots: None, data: None }.decode()?,
    };
    Ok(finish_open(s, opened, activate))
}

/// `file.open` of a file tab `i` has open, while that tab is the active one: report it (`stale`)
/// or read it again (`reload`). The file only goes to the recent list once the checks pass.
fn reopen(s: &mut Session, p: &Value, path: &str, i: usize) -> Result<Value> {
    let id = s.ds()?.uid;
    let stale = s.ds()?.on_disk.as_ref().is_some_and(|read| crate::library::stat(path).ok().as_ref() != Some(read));
    if !boolean(p, "reload").unwrap_or(false) {
        remember(s, path);
        return Ok(if stale { json!({"index": i, "id": id, "stale": true}) } else { json!({"index": i, "id": id}) });
    }
    if s.ds()?.is_dirty() {
        return Err(EngineError::Disabled(
            "file.open".into(),
            "the open copy has unsaved changes: save them, or Revert to saved to drop them".into(),
        ));
    }
    if s.live().doc_uid.is_some() {
        return Err(EngineError::Disabled("file.open".into(), "leave the live session before reading the file again".into()));
    }
    revert(s)?;
    remember(s, path);
    // Reading it again makes a new document: the id is the one it has now.
    let id = s.ds()?.uid;
    Ok(json!({"index": i, "id": id, "reloaded": true}))
}

/// Carry what survives a replaced document into `new`, the tab's document read again from its file
/// (`refresh`, `revert`). Per field:
/// - `owner`, `user_touched`, `fence`: about who works in the tab and what an agent may touch, not
///   about content: kept, so a reload never lets an agent out of its scope or out of ownership.
/// - `id_lists`: kept for layers the new document still has (an id may now be another layer: lists
///   are session shortcuts the agent re-checks, and empty ones are dropped).
/// - `image_writes`: stamps of files FigCraft wrote; they only guard against overwriting another
///   app's changes, so they stay valid.
/// - `changesets` (a journal of the old content's edits) and `image_edits` (pending write-backs of
///   images from the old document) are not carried: applying them would put stale changes or images
///   onto the new content.
fn carry_over(old: &DocState, new: &mut DocState) {
    new.owner = old.owner.clone();
    new.user_touched = old.user_touched;
    new.fence = old.fence.clone();
    new.image_writes = old.image_writes.clone();
    let lists = old
        .id_lists
        .iter()
        .filter_map(|(name, ids)| {
            let kept: Vec<_> = ids.iter().copied().filter(|id| new.doc.node(*id).is_some()).collect();
            (!kept.is_empty()).then(|| (name.clone(), kept))
        })
        .collect();
    new.id_lists = lists;
}

/// Put a decoded file in a tab of its own.
fn finish_open(s: &mut Session, o: Opened, activate: bool) -> Value {
    if !o.from_data {
        remember(s, &o.path);
    }
    if o.message.is_some() {
        s.message = o.message;
    }
    let mut out = push_tab(s, o.ds, activate);
    out["summary"] = o.summary;
    out[if o.warnings { "warnings" } else { "repairs" }] = json!(o.issues);
    if o.retryable {
        out["retryWithHigherFigLimits"] = json!(true);
    }
    out
}

/// Add `ds` as the last tab; it becomes the active one unless `activate` is false and another tab
/// is open. Returns {index, id}.
fn push_tab(s: &mut Session, ds: DocState, activate: bool) -> Value {
    let id = ds.uid;
    let first = s.docs.is_empty();
    s.docs.push(ds);
    let index = s.docs.len() - 1;
    if activate || first {
        s.active = index;
        s.restore_view();
    }
    json!({"index": index, "id": id})
}

/// An external replacement that could not be loaded. A new stamp or a successful refresh clears
/// it; the desktop schedules `retry_at` even when the file's stamp stays unchanged.
#[derive(Clone, Debug)]
pub struct RefreshFailure {
    /// The failed destination; a changed Save as path starts a separate failure.
    pub path: String,
    /// The replacement that failed, distinct from the document's saved baseline; none when the
    /// file itself couldn't be read (missing, moved or access denied).
    pub stamp: Option<crate::file_access::Stamp>,
    /// What to report once for this file and replacement, while logging each failed attempt.
    pub message: String,
    /// Monotonic deadline for the next automatic attempt; explicit refresh bypasses it.
    pub retry_at: web_time::Instant,
}

/// Whether every stored version of a replacement can be read, branch versions included. Those the
/// tab already holds byte for byte aren't inflated, so an unchanged history costs nothing.
fn versions_intact(ds: &DocState, fresh: &DocState) -> bool {
    let held: Vec<_> = ds.versions.iter().chain(ds.branches.iter().flat_map(|b| &b.versions)).collect();
    let mut read = fresh.versions.iter().chain(fresh.branches.iter().flat_map(|b| &b.versions));
    read.all(|v| held.iter().any(|h| h.same_stored(v)) || v.verify().is_ok())
}

/// External saves are a new saved baseline, never an edit or the end of a preview. Prepare all
/// replacements before touching tabs, preserve local work, and bound automatic failure retries.
pub(super) fn refresh(s: &mut Session, p: &Value) -> Result<Value> {
    let automatic = p.get("automatic").and_then(Value::as_bool) == Some(true);
    let now = web_time::Instant::now();
    let retry_at = now.checked_add(std::time::Duration::from_secs(30)).unwrap_or(now);
    let mut refreshed = Vec::new();
    let mut errors = Vec::new();
    let mut replacements = Vec::new();
    let mut failures = Vec::new();
    let mut conflicts = Vec::new();
    let mut conflict_messages = Vec::new();
    let mut new_conflicts = Vec::new();
    let mut compared = Vec::new();
    // Tabs whose auto-save is being written: the file's stamp moves under them before the app has
    // recorded it, so it is not another app's save, and they are looked at on the next refresh.
    let skip: Vec<u64> = p.get("skip").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
    // Replacements the app decoded on a worker ahead of this call ([`Session::refresh_jobs`]).
    let mut decoded = Vec::new();
    for path in s.docs.iter().filter_map(|d| d.path.clone()).collect::<Vec<_>>() {
        if let Some(done) = s.take_preloaded(&path, false) {
            decoded.push((path, done));
        }
    }
    for i in 0..s.docs.len() {
        let Some(ds) = s.docs.get(i) else { continue };
        if skip.contains(&ds.uid) {
            continue;
        }
        let (Some(path), Some(was)) = (&ds.path, &ds.on_disk) else {
            failures.push((i, None));
            continue;
        };
        let stamp = match crate::library::stat(path) {
            Ok(stamp) => stamp,
            Err(e) => {
                // Keep a retryable failure: the user hears of it once, and recovery is noticed.
                let previous = ds.refresh_failure.as_ref().filter(|f| f.path == *path && f.stamp.is_none());
                if automatic && previous.is_some_and(|f| f.retry_at > now) {
                    continue;
                }
                let message = format!("{} couldn't be refreshed: {e}", file_stem(path));
                errors.push(message.clone());
                failures.push((i, Some(RefreshFailure { path: path.clone(), stamp: None, message, retry_at })));
                continue;
            }
        };
        if stamp == *was {
            failures.push((i, None));
            conflicts.push((i, None));
            continue;
        }
        let previous = ds.refresh_failure.as_ref().filter(|f| f.path == *path && f.stamp.as_ref() == Some(&stamp));
        // Undo/normalisation can copy the saved document without changing its contents.
        let edited = ds.is_dirty()
            && (ds.versions_changed || {
                let (differs, remember) = ds.differs_from_saved(&stamp);
                compared.extend(remember.map(|r| (i, r)));
                differs
            });
        if edited {
            // Both versions stand: say so, rather than letting a later save be the first notice.
            let message = format!(
                "{} changed on disk (another app or figcraft-cli saved it) while it has unsaved changes here, so it wasn't reloaded. Revert to saved to load that version, or Save as to keep this one as well.",
                file_stem(path)
            );
            // The app tells the user once per external save, not on every refresh.
            if ds.disk_conflict.as_ref() != Some(&stamp) {
                new_conflicts.push(message.clone());
            }
            conflict_messages.push(message);
            conflicts.push((i, Some(stamp.clone())));
        }
        if edited
            || ds.branch_of.is_some()
            || ds.interaction.is_some()
            || ds.text_edit.is_some()
            || ds.text_preview.is_some()
            || ds.preview.is_some()
            || s.live_of(ds.uid).doc_uid.is_some()
            || s.docs.iter().any(|b| b.branch_of.as_ref().is_some_and(|(uid, _)| *uid == ds.uid))
        {
            // Keep the warning's identity while busy, but never leave an expired deadline that
            // would make the desktop spin. Finishing the edit also triggers another check.
            let held = previous.cloned().map(|mut failure| {
                if failure.retry_at <= now {
                    failure.retry_at = retry_at;
                }
                failure
            });
            failures.push((i, held));
            continue;
        }
        if automatic && previous.is_some_and(|f| f.retry_at > now) {
            continue;
        }
        // An incomplete or damaged replacement must never become the saved baseline.
        let damaged = || EngineError::Other(format!("{} couldn't be refreshed: the replacement file is incomplete or damaged", file_stem(path)));
        // A worker's decode ([`Session::refresh_jobs`]) counts only when it read this very replacement.
        let ahead = decoded.iter().position(|(file, r)| {
            file == path
                && match r {
                    Ok(o) => o.ds.on_disk.as_ref() == Some(&stamp) && o.ds.path.as_ref() == Some(path),
                    Err(_) => true,
                }
        });
        let fresh = match ahead {
            Some(k) => decoded.swap_remove(k).1.and_then(|o| {
                if !o.warnings && o.issues.is_empty() && o.ds.images_lost_saving_to(path).is_none() { Ok(o.ds) } else { Err(damaged()) }
            }),
            None => load_path(path, None).and_then(|(loaded, rest)| {
                if !rest && loaded.issues.is_empty() && loaded.images_past_budget == 0 {
                    Ok(DocState::new(loaded.doc, Some(path.clone()))
                        .with_versions(loaded.versions)
                        .with_branches(loaded.branches)
                        .with_versions_left_in_file(path, loaded.versions_past_budget))
                } else {
                    Err(damaged())
                }
            }),
        };
        let fresh = match fresh.and_then(|f| if versions_intact(ds, &f) { Ok(f) } else { Err(damaged()) }) {
            Ok(fresh) => fresh,
            Err(e) => {
                let message = e.to_string();
                errors.push(message.clone());
                failures.push((i, Some(RefreshFailure { path: path.clone(), stamp: Some(stamp), message, retry_at })));
                continue;
            }
        };
        // A writer still replacing this file: retry on the next notification.
        if crate::library::stat(path).ok().as_ref() != Some(&stamp) {
            failures.push((i, None));
            continue;
        }
        let mut replacement = fresh;
        replacement.uid = ds.uid;
        replacement.revision = ds.revision.wrapping_add(1);
        replacement.view = ds.view.clone();
        replacement.view_from_prefs = ds.view_from_prefs;
        replacement.page_views = ds.page_views.clone();
        replacement.fit_when_sized = ds.fit_when_sized;
        if replacement.doc.pages.contains(&ds.page) {
            replacement.page = ds.page;
        }
        replacement.selection = ds.selection.clone();
        carry_over(ds, &mut replacement);
        replacement.clean_selection();
        replacement.on_disk = Some(stamp);
        refreshed.push(ds.uid);
        replacements.push((i, replacement));
    }
    // Parsing and settlement of every replacement happen before changing any tab, so the panic
    // guard can leave the session untouched even when a later file fails unexpectedly.
    for (i, failure) in failures {
        if let Some(slot) = s.docs.get_mut(i) {
            slot.refresh_failure = failure;
        }
    }
    for (i, remember) in compared {
        if let Some(slot) = s.docs.get_mut(i) {
            slot.compared = Some(remember);
        }
    }
    for (i, conflict) in conflicts {
        if let Some(slot) = s.docs.get_mut(i) {
            slot.disk_conflict = conflict;
        }
    }
    if !new_conflicts.is_empty() {
        s.message = Some(new_conflicts.join("\n"));
    }
    for (i, replacement) in replacements {
        if let Some(slot) = s.docs.get_mut(i) {
            *slot = replacement;
        }
    }
    Ok(json!({"refreshed": refreshed, "errors": errors, "conflicts": conflict_messages}))
}

/// Replace the active tab's document with its file as saved (`file.revert`, `file.open {reload}`).
pub(super) fn revert(s: &mut Session) -> Result<()> {
    let path = s.ds()?.path.clone().ok_or_else(|| EngineError::Disabled("file.revert".into(), "the file was never saved".into()))?;
    // An agent never discards the user's unsaved edits: not on a tab the user worked on, nor on a
    // dirty tab it didn't open itself.
    if let Some(me) = s.caller_label() {
        let ds = s.ds()?;
        if ds.is_dirty() && (ds.user_touched || ds.owner.as_deref() != Some(me)) {
            return Err(EngineError::Disabled(
                "file.revert".into(),
                "the tab has unsaved changes that are not the agent's: ask the user to revert, or run file.save first".into(),
            ));
        }
    }
    // A clean tab's own file may be read again although it is outside the agent's folders.
    if !s.ds()?.is_dirty()
        && !crate::file_access::allowed(&path, crate::file_access::Access::Read)
        && let Some(done) = crate::file_access::rereading(&path, &path, || revert(s))
    {
        return done;
    }
    super::cancel_saves(s, s.ds()?.uid);
    // Stamped before reading: a change made during the read makes the next save refuse.
    let on_disk = crate::library::stat(&path).ok();
    let (loaded, _) = load_path(&path, None)?;
    let i = s.active;
    let uid = s.ds()?.uid;
    if let Some(slot) = s.docs.get_mut(i) {
        // Reading the file again keeps the zoom and scroll position the person has.
        let view = slot.view.clone();
        let mut fresh = DocState::new(loaded.doc, Some(path.clone()))
            .with_versions(loaded.versions)
            .with_branches(loaded.branches)
            .with_images_left_in_file(&path, loaded.images_past_budget)
            .with_versions_left_in_file(&path, loaded.versions_past_budget);
        fresh.on_disk = on_disk;
        fresh.view = view;
        carry_over(slot, &mut fresh);
        *slot = fresh;
    }
    // Edits on its branch tabs are reverted too.
    crate::branches::close_tabs(s, uid, None);
    Ok(())
}

/// [`open`] for a file given as base64 `data` (a file dropped without a path on disk): `name` tells
/// the format. It opens as a new document with no path, so the first save asks where to put it.
fn open_data(s: &mut Session, data: String, p: &Value, variables: Option<Value>, activate: bool) -> Result<Value> {
    let name = req_string("file.open", p, "name")?;
    // Decoded already (on a worker) when the app asked for it ahead; else here.
    let opened = match s.take_preloaded(&name, true) {
        Some(done) => done?,
        None => LoadJob { path: name, variables, higher: boolean(p, "higherFigLimits").unwrap_or(false), roots: None, data: Some(data) }.decode()?,
    };
    Ok(finish_open(s, opened, activate))
}

pub(super) fn import(s: &mut Session, p: &Value) -> Result<Value> {
    let path = string(p, "path");
    let variables = variables_param("file.import", p, false)?;
    let (bytes, name) = if let Some(path) = &path {
        (read(path)?, path.clone())
    } else if let Some(d) = string(p, "data") {
        let d = d.split_once(',').map(|(_, b)| b.to_string()).unwrap_or(d);
        (
            base64::engine::general_purpose::STANDARD.decode(d.trim()).map_err(|e| bad("file.import", e.to_string()))?,
            string(p, "name").unwrap_or_else(|| "import.png".into()),
        )
    } else {
        return Err(bad("file.import", "pass `path` or `data`"));
    };
    let page = s.page()?;
    let (x, y) = (num(p, "x"), num(p, "y"));
    let center = s.ds().map(|d| (d.view.cx, d.view.cy)).unwrap_or((0.0, 0.0));
    match ext(&name).as_str() {
        "svg" => {
            let doc = s.doc_mut()?;
            let (x, y) = (x.unwrap_or(center.0), y.unwrap_or(center.1));
            let imported =
                figcraft_svg::import_svg_with_notes(doc, &bytes, page, x, y, &file_stem(&name)).map_err(|e| EngineError::Other(e.to_string()))?;
            let id = imported.frame;
            // Centred on the point (a paste lands in the middle of the view).
            if boolean(p, "center").unwrap_or(false)
                && let Some(n) = doc.node_mut(id)
            {
                n.transform = figcraft_geom::Affine::translate(((x - n.width / 2.0).round(), (y - n.height / 2.0).round()));
            }
            s.set_selection(vec![id]);
            let mut out = json!({"id": id});
            if !imported.notes.is_empty() {
                out["warnings"] = json!(imported.notes);
            }
            Ok(out)
        }
        "figcraft" | "json" | "fig" | "jam" | "sketch" | "penpot" | "xd" => {
            let resolver = path.as_deref().map(rest_images);
            let images: figcraft_format::rest::ImageResolver = match &resolver {
                Some(r) => r,
                None => &figcraft_format::rest::no_images,
            };
            let sibling = if variables.is_none() { path.as_deref().and_then(sibling_variables) } else { None };
            let higher = boolean(p, "higherFigLimits").unwrap_or(false);
            let (other, rest, retryable) = load_with(&bytes, &name, variables.as_ref().or(sibling.as_ref()), images, higher)?;
            let summary = import_summary(&other.doc);
            let pages = append_pages(s.doc_mut()?, &other.doc)?;
            if !other.issues.is_empty() {
                s.message = Some(match other.issues.as_slice() {
                    [one] => format!("{}: {one}", file_stem(&name)),
                    more => format!("{}: {} import warnings; first: {}", file_stem(&name), more.len(), more[0]),
                });
            }
            let mut out = json!({"pages": pages, "summary": summary});
            if rest || !other.issues.is_empty() {
                out["warnings"] = json!(other.issues);
            }
            if retryable {
                out["retryWithHigherFigLimits"] = json!(true);
            }
            Ok(out)
        }
        _ => {
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            crate::cmd::create::place_image(
                s,
                &json!({"data": b64, "x": x.unwrap_or(center.0), "y": y.unwrap_or(center.1), "name": file_stem(&name)}),
            )
        }
    }
}

/// Append `other`'s pages (with their settings and flows, its images, styles and variables) to
/// `doc`. Ids are remapped across all pages at once, so instances keep their main, instance layers
/// their source and interactions and flows their targets wherever those are. Styles, variables and
/// collections the document already has (the same under the same id, as when a file comes in
/// again) and library copies are shared; others whose id the document uses for something else get
/// new ids, and what comes in names them by those ([`Renames`]).
pub(super) fn append_pages(doc: &mut Document, other: &Document) -> Result<Vec<NodeId>> {
    let renames = Renames::new(doc, other);
    let renamed;
    let other = if renames.is_empty() {
        other
    } else {
        renamed = renames.applied(other);
        &renamed
    };
    for (k, v) in &other.images {
        doc.images.entry(k.clone()).or_insert_with(|| v.clone());
    }
    for st in &other.styles {
        if !doc.styles.iter().any(|s| s.id == st.id) {
            doc.styles.push(st.clone());
        }
    }
    let have: std::collections::BTreeSet<String> = doc.variables.collections.iter().map(|c| c.id.clone()).collect();
    doc.variables.collections.extend(other.variables.collections.iter().filter(|c| !have.contains(&c.id)).cloned());
    let have: std::collections::BTreeSet<String> = doc.variables.variables.iter().map(|v| v.id.clone()).collect();
    doc.variables.variables.extend(other.variables.variables.iter().filter(|v| !have.contains(&v.id)).cloned());
    let mut map = std::collections::BTreeMap::new();
    for pg in &other.pages {
        for id in other.subtree(*pg).into_iter().skip(1) {
            map.insert(id, doc.alloc_id());
        }
    }
    // Library copies a .fig import keeps (cached definitions) have no library record to follow:
    // the layers of its store come along into the store of `doc`. Recorded copies are left to
    // `merge_store`, which shares them with copies `doc` already has.
    let cached: Vec<NodeId> = other
        .library_store()
        .and_then(|s| other.node(s))
        .map(|s| s.children.iter().copied().filter(|root| other.libraries.import_of(*root).is_none()).collect())
        .unwrap_or_default();
    for root in &cached {
        for id in other.subtree(*root) {
            map.insert(id, doc.alloc_id());
        }
    }
    let mut new_pages = Vec::new();
    for pg in &other.pages {
        let Some(pn) = other.node(*pg) else { continue };
        let np = doc.add_page(&pn.name);
        let mut kind = pn.kind.clone();
        if let NodeKind::Page { flows, .. } = &mut kind {
            flows.retain_mut(|f| map.get(&f.start).map(|n| f.start = *n).is_some());
        }
        if let Some(n) = doc.node_mut(np) {
            n.kind = kind;
        }
        for c in &pn.children {
            let nodes: Vec<Node> = other.subtree(*c).into_iter().filter_map(|i| other.node(i).cloned()).collect();
            doc.paste_nodes(&nodes, &map, *c, np, None)?;
        }
        new_pages.push(np);
    }
    if !cached.is_empty() {
        let store = doc.ensure_library_store();
        for root in &cached {
            let nodes: Vec<Node> = other.subtree(*root).into_iter().filter_map(|i| other.node(i).cloned()).collect();
            doc.paste_nodes(&nodes, &map, *root, store, None)?;
        }
    }
    for new in map.values() {
        let src = doc.node(*new).and_then(|n| n.source).and_then(|s| map.get(&s).copied());
        if let (Some(src), Some(n)) = (src, doc.node_mut(*new)) {
            n.source = Some(src);
        }
    }
    crate::library::merge_store(doc, other, &map)?;
    Ok(new_pages)
}
