use std::sync::Weak;

use super::view_state::ViewState;
use super::{
    Arc, BTreeMap, BTreeSet, Deserialize, Document, NodeId, Serialize, cmd, components, file_access, guides, library, rotation_origin, vectoredit,
};

#[cfg(test)]
thread_local! {
    /// How many deep document comparisons this thread made (tests count the cost).
    pub(crate) static DEEP_COMPARES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One undo step.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub label: String,
    pub doc: Arc<Document>,
    pub selection: Vec<NodeId>,
    pub page: NodeId,
    /// When the step was recorded (unix seconds).
    pub time: u64,
    /// `edit` (one command or gesture) or `batch` (a group of commands).
    pub kind: &'static str,
    /// Who made the step: the label of the AI agent connection ([`Session::caller_label`]); empty
    /// for the user. An agent's undo refuses a step another agent made.
    pub by: String,
}

#[derive(Clone, Debug, Default)]
pub struct History {
    pub undo: Vec<HistoryEntry>,
    pub redo: Vec<HistoryEntry>,
    pub limit: usize,
    /// Inside a group, the undo depth just after the step the group pushed: the group's later
    /// edits add to that step instead of keeping a snapshot each (#1099).
    pub(crate) group_step: Option<usize>,
    /// Changed layers of each undo step, keyed by the address of the document the step restores
    /// (see [`DocState::trim_undo_budget`]); a step without an entry weighs nothing.
    weights: BTreeMap<usize, usize>,
    /// Inside a group, what was done to the two stacks, so a failed group puts them back without
    /// having copied them ([`History::rewind`]).
    log: Vec<StackOp>,
    /// How many groups are logging.
    logging: usize,
}

/// One change of the undo or redo stack made inside a group.
#[derive(Clone, Debug)]
pub(crate) enum StackOp {
    UndoPush,
    UndoPop(HistoryEntry),
    UndoCut(Vec<HistoryEntry>),
    RedoPush,
    RedoPop(HistoryEntry),
    RedoClear(Vec<HistoryEntry>),
}

/// Changed layers the undo steps may hold in all; older steps go first.
const UNDO_BUDGET: usize = 1_000_000;
/// Newest undo steps kept whatever they weigh.
const UNDO_KEEP: usize = 50;

impl History {
    fn note(&mut self, op: impl FnOnce() -> StackOp) {
        if self.logging > 0 {
            self.log.push(op());
        }
    }

    pub(crate) fn push_undo_entry(&mut self, e: HistoryEntry) {
        self.undo.push(e);
        self.note(|| StackOp::UndoPush);
    }

    pub(crate) fn pop_undo(&mut self) -> Option<HistoryEntry> {
        let e = self.undo.pop()?;
        self.note(|| StackOp::UndoPop(e.clone()));
        Some(e)
    }

    pub(crate) fn push_redo(&mut self, e: HistoryEntry) {
        self.redo.push(e);
        self.note(|| StackOp::RedoPush);
    }

    pub(crate) fn pop_redo(&mut self) -> Option<HistoryEntry> {
        let e = self.redo.pop()?;
        self.note(|| StackOp::RedoPop(e.clone()));
        Some(e)
    }

    pub(crate) fn clear_redo(&mut self) {
        if !self.redo.is_empty() {
            let old = std::mem::take(&mut self.redo);
            self.note(|| StackOp::RedoClear(old));
        }
    }

    /// Drop the undo steps past the first `len`.
    pub(crate) fn cut_undo(&mut self, len: usize) {
        if self.undo.len() > len {
            let tail = self.undo.split_off(len);
            self.note(|| StackOp::UndoCut(tail));
        }
    }

    /// A group starts: its changes to the stacks are logged from here.
    pub(crate) fn begin_log(&mut self) -> usize {
        self.logging += 1;
        self.log.len()
    }

    /// A group ended (the outermost one drops the log).
    pub(crate) fn end_log(&mut self) {
        self.logging = self.logging.saturating_sub(1);
        if self.logging == 0 {
            self.log.clear();
        }
    }

    /// Undo what the log holds past `mark`, newest first: the stacks are as they were then.
    pub(crate) fn rewind(&mut self, mark: usize) {
        while self.log.len() > mark {
            match self.log.pop() {
                Some(StackOp::UndoPush) => {
                    self.undo.pop();
                }
                Some(StackOp::UndoPop(e)) => self.undo.push(e),
                Some(StackOp::UndoCut(tail)) => self.undo.extend(tail),
                Some(StackOp::RedoPush) => {
                    self.redo.pop();
                }
                Some(StackOp::RedoPop(e)) => self.redo.push(e),
                Some(StackOp::RedoClear(old)) => self.redo = old,
                None => break,
            }
        }
    }
}

/// An in-progress gesture: the document before it started, so previews re-apply from scratch.
#[derive(Clone, Debug)]
pub struct Interaction {
    pub label: String,
    pub doc: Arc<Document>,
    pub selection: Vec<NodeId>,
    /// The gesture so far only moved the selected layers by this much (page units) from `doc`:
    /// their outlines, box and everything else that doesn't depend on where they are can follow
    /// by shifting what was worked out from `doc` (#1571). `None` for any other change.
    pub moved_by: Option<(f64, f64)>,
}

/// The text being edited on the canvas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextEdit {
    pub id: NodeId,
    /// Caret position and selection anchor (char indices).
    pub caret: usize,
    pub anchor: usize,
    /// The node was created by this edit (deleted if left empty).
    pub created: bool,
    /// Identity of this editing session (`textedit::begin` assigns a fresh one).
    ///
    /// The IME owner is `(document uid, node)`, which stays the same through ordinary edits
    /// and caret moves; this token changes only when editing is started again, so an IME
    /// context is never silently inherited by a replaced target that reuses the same node.
    ///
    /// It is deliberately not serialized: current consumers only inspect a live session. A
    /// serialized `TextEdit` restored from data would get zero here, so it must not be restored
    /// into a live editor without minting (or otherwise invalidating) a new session.
    #[serde(default, skip_serializing)]
    pub editing_session: u64,
    /// An IME composition in progress, shown inline at the caret; the document gets it on commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preedit: Option<Preedit>,
}

/// IME composition text (not yet in the document) and the IME's cursor inside it (chars).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preedit {
    pub text: String,
    pub cursor: usize,
}

/// Per-document editing state.
#[derive(Clone, Debug)]
pub struct DocState {
    pub doc: Arc<Document>,
    pub selection: Vec<NodeId>,
    pub page: NodeId,
    pub history: History,
    pub(crate) saved_doc: Arc<Document>,
    pub path: Option<String>,
    pub revision: u64,
    pub view: ViewState,
    pub interaction: Option<Interaction>,
    pub text_edit: Option<TextEdit>,
    /// Hovered node (canvas hover outline).
    pub hover: Option<NodeId>,
    /// Vector edit mode: the vector being edited, its selected points and the edit tool.
    pub vector_edit: Option<vectoredit::VectorEdit>,
    pub uid: u64,
    /// The file's version history, oldest first (saved in the `.figcraft` file; not undoable).
    pub versions: Vec<figcraft_format::Version>,
    /// The file's branches (saved in the `.figcraft` file; not undoable).
    pub branches: Vec<figcraft_format::Branch>,
    /// This tab shows a branch: the `uid` of its main file's tab and the branch id. Its edits go
    /// into the main file's branch (and are saved with the main file).
    pub branch_of: Option<(u64, String)>,
    /// The version history or the branches changed since the last save.
    pub(crate) versions_changed: bool,
    /// A version shown in place of the document (read-only).
    pub preview: Option<VersionPreview>,
    /// The document under a live text preview (a hovered font family or style, text style or
    /// font instance, a dragged axis slider): `doc` shows the preview until [`textpreview::end`] puts this back.
    pub text_preview: Option<Arc<Document>>,
    /// The document as of the last version saved or restored (none yet): autosaves, restores and
    /// merges only add a checkpoint for changes since.
    checkpoint: Option<Arc<Document>>,
    /// Dev Mode focus view: the frame or section shown alone on the canvas (see [`Self::focused`]).
    pub focus: Option<NodeId>,
    /// The ruler guide clicked last: its page or frame and index (see [`Self::selected_guide`]).
    pub guide: Option<(NodeId, usize)>,
    /// The selection's rotation origin, when moved or shown (see [`rotation_origin`]; not saved).
    pub(crate) rotation_origin: Option<rotation_origin::RotationOrigin>,
    /// The View toggles the preferences keep were applied ([`Session::apply_view_prefs`]).
    pub(crate) view_from_prefs: bool,
    /// The last duplicate while its copies are the selection: Duplicate repeats its offset (see
    /// [`cmd::edit::Duplicated`]; not saved).
    pub(crate) last_duplicate: Option<cmd::edit::Duplicated>,
    images_left_in_file: Option<(String, usize)>,
    /// The file this tab was read from and how many of its versions weren't loaded.
    versions_left_in_file: Option<(String, usize)>,
    /// The file on disk as this tab last read or wrote it: a save refuses to replace what another
    /// app (figcraft-cli, say) wrote to it since (#1330).
    pub(crate) on_disk: Option<library::Stamp>,
    /// The named layer lists of this tab ([`cmd::idlists`]): session state, not saved in the file.
    pub(crate) id_lists: std::collections::BTreeMap<String, Vec<NodeId>>,
    /// The agent scope fence ([`cmd::safety`]): session state, not saved in the file.
    pub(crate) fence: Option<cmd::safety::Fence>,
    /// The change journal ([`cmd::changeset`]): session state, not saved in the file.
    pub(crate) changesets: cmd::changeset::Journal,
    /// The layers the last guarded edit (`maxAffected` or `withChanged`) changed, with the document
    /// it left: valid only while that is still the document ([`cmd::verify`] reads it).
    pub(crate) last_touched: Option<(std::sync::Weak<Document>, Vec<NodeId>)>,
    /// A failed external refresh and its next automatic retry (transient, never saved).
    pub refresh_failure: Option<cmd::file::RefreshFailure>,
    /// Another app's save of the file that this tab's unsaved edits kept from loading, once the
    /// user was told (transient, never saved).
    pub(crate) disk_conflict: Option<library::Stamp>,
    /// The last deep comparison of the document with its saved copy: the file's stamp, the two
    /// documents compared (by pointer: pan and zoom bump the revision, not the document) and
    /// whether they differed (transient, never saved).
    pub(crate) compared: Option<Compared>,
    /// The last answer of [`Self::changed_since_checkpoint`] (transient, never saved).
    checkpoint_memo: CheckpointMemo,
    /// The document, page and selection [`Self::clean_selection`] last found clean.
    cleaned: Option<(Weak<Document>, NodeId, Vec<NodeId>)>,
    /// Image fills being edited in another app (`image.editInPhotoCraft`; not saved).
    pub(crate) image_edits: Vec<cmd::image::ImageEdit>,
    /// The stamp each edited image file had when FigCraft last wrote it (not saved).
    pub(crate) image_writes: BTreeMap<String, file_access::Stamp>,
    /// Where each page's view was left in this session (its centre and zoom; see
    /// [`Self::open_page`]; not saved).
    pub(crate) page_views: BTreeMap<NodeId, (f64, f64, f64)>,
    /// The canvas fits the page's content when it first gets its size. Off when the view was
    /// restored from where the file was left ([`Session::restore_view`]).
    pub fit_when_sized: bool,
    /// The label of the AI agent connection that opened this file ([`Session::caller_label`]);
    /// `None` for a file the user opened or took over. Only its owner closes it for an agent.
    pub owner: Option<String>,
    /// The user edited this file or opened it again themselves: it is not closed with the
    /// agent session that opened it.
    pub user_touched: bool,
}

/// A deep comparison of the document with the saved one: the file's stamp, both documents and
/// whether they differed. The `Weak`s keep the addresses from being reused while remembered.
pub(crate) type Compared = (library::Stamp, Weak<Document>, Weak<Document>, bool);

/// The last answer of [`DocState::changed_since_checkpoint`]: the document, the checkpoint it was
/// compared with, and whether they differed.
#[derive(Debug, Default)]
pub(crate) struct CheckpointMemo(std::sync::Mutex<Option<CheckpointAnswer>>);

type CheckpointAnswer = (Weak<Document>, Weak<Document>, bool);

impl Clone for CheckpointMemo {
    fn clone(&self) -> Self {
        Self(std::sync::Mutex::new(self.0.lock().ok().and_then(|m| m.clone())))
    }
}

/// A version shown on the canvas in place of the document: read-only until it's restored or the
/// preview ends, which puts the document back as it was.
#[derive(Clone, Debug)]
pub struct VersionPreview {
    pub id: String,
    pub name: String,
    /// When the version was saved (Unix seconds).
    pub time: u64,
    pub(crate) doc: Arc<Document>,
    pub(crate) selection: Vec<NodeId>,
    pub(crate) page: NodeId,
}

/// Why edits are refused while a version is shown.
pub const PREVIEW_READ_ONLY: &str = "you're viewing an earlier version: restore it or go back to the current version to edit";

/// Commands that first end a version preview: they act on the document itself. Saving does so
/// only with a native destination; export copies and pending format choices keep the preview.
pub(crate) const ENDS_PREVIEW: &[&str] =
    &["file.save", "file.saveAs", "file.markSaved", "file.close", "file.revert", "file.saveVersion", "file.duplicate", "version.restore"];

static NEXT_UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl DocState {
    pub fn new(mut doc: Document, path: Option<String>) -> Self {
        if doc.pages.is_empty() {
            doc.repair();
        }
        doc.link_layer_text_styles();
        cmd::styles::apply_paint_bindings_on_load(&mut doc);
        components::mark_layer_modes(&mut doc);
        // Initial import settlement belongs to the saved baseline, not the user's first edit.
        let page = doc.current_page.filter(|p| doc.pages.contains(p)).or_else(|| doc.first_page()).unwrap_or(NodeId(0));
        let doc = Arc::new(doc);
        let mut st = Self {
            checkpoint: None,
            saved_doc: doc.clone(),
            doc,
            selection: Vec::new(),
            page,
            history: History { limit: 1000, ..Default::default() },
            path,
            revision: 1,
            view: ViewState::default(),
            interaction: None,
            text_edit: None,
            hover: None,
            vector_edit: None,
            uid: NEXT_UID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            versions: Vec::new(),
            branches: Vec::new(),
            branch_of: None,
            versions_changed: false,
            preview: None,
            text_preview: None,
            focus: None,
            guide: None,
            rotation_origin: None,
            view_from_prefs: false,
            last_duplicate: None,
            images_left_in_file: None,
            versions_left_in_file: None,
            on_disk: None,
            id_lists: Default::default(),
            fence: None,
            changesets: Default::default(),
            last_touched: None,
            refresh_failure: None,
            disk_conflict: None,
            compared: None,
            checkpoint_memo: CheckpointMemo::default(),
            cleaned: None,
            image_edits: Vec::new(),
            image_writes: BTreeMap::new(),
            page_views: BTreeMap::new(),
            fit_when_sized: true,
            owner: None,
            user_touched: false,
        };
        st.zoom_to_fit();
        st
    }

    pub fn with_images_left_in_file(mut self, path: &str, count: usize) -> Self {
        self.images_left_in_file = (count > 0).then(|| (path.to_string(), count));
        self
    }

    pub fn with_versions_left_in_file(mut self, path: &str, count: usize) -> Self {
        self.versions_left_in_file = (count > 0).then(|| (path.to_string(), count));
        self
    }

    /// The file changed on disk since this tab read or wrote it (another app, figcraft-cli or an agent saved it).
    pub fn changed_on_disk(&self) -> bool {
        match (&self.on_disk, self.path.as_deref()) {
            (Some(read), Some(p)) => library::stat(p).ok().as_ref().is_some_and(|now| now != read),
            _ => false,
        }
    }

    /// The tab's file now holds what this tab read or wrote; any failed refresh or conflict with
    /// another app's save is obsolete.
    pub(crate) fn note_on_disk(&mut self) {
        self.on_disk = self.path.as_deref().and_then(|p| library::stat(p).ok());
        self.refresh_failure = None;
        self.disk_conflict = None;
    }

    /// The file changed on disk under unsaved changes: auto-save leaves it alone until the person
    /// reloads it or keeps theirs elsewhere.
    pub fn has_disk_conflict(&self) -> bool {
        self.disk_conflict.is_some()
    }

    /// Record the conflict a refused save found; true when there is one.
    pub fn note_disk_conflict(&mut self) -> bool {
        if self.changed_on_disk() {
            self.disk_conflict = self.path.as_deref().and_then(|p| library::stat(p).ok());
        }
        self.has_disk_conflict()
    }

    pub fn versions_lost_saving_to(&self, path: &str) -> Option<usize> {
        self.versions_left_in_file.as_ref().filter(|(file, _)| file_access::same_file(file, path)).map(|(_, count)| *count)
    }

    pub fn images_lost_saving_to(&self, path: &str) -> Option<usize> {
        self.images_left_in_file.as_ref().filter(|(file, _)| file_access::same_file(file, path)).map(|(_, count)| *count)
    }

    /// Before replacing `path` on disk with a newly streamed archive holding `live`, pin
    /// (materialize into memory) any lazy image held in undo/redo/saved/preview snapshots whose
    /// backing store points to `path` and that the new file won't hold the same bytes for under
    /// its key (absent from `live`, or replaced there), and return all matching
    /// backing stores so their open file handles can be released across the atomic rename (#1313).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn pin_lazy_images_before_replace(
        &mut self,
        path: &str,
        live: &BTreeMap<String, figcraft_doc::ImageData>,
    ) -> crate::Result<Vec<Arc<dyn figcraft_doc::ImageLoader>>> {
        let mut seen = BTreeSet::new();
        let mut stores = Vec::new();
        let mut pinned_cache: BTreeMap<(u64, String), figcraft_doc::ImageData> = BTreeMap::new();
        let mut pin_doc = |doc_arc: &mut Arc<Document>| -> crate::Result<()> {
            let mut to_pin: Vec<(String, figcraft_doc::ImageData)> = Vec::new();
            for (k, img) in &doc_arc.images {
                if let Some(loader) = img.loader()
                    && let Some(src) = loader.source_path()
                    && file_access::same_file(src, path)
                {
                    if seen.insert(loader.store_id()) {
                        stores.push(Arc::clone(loader));
                    }
                    if live.get(k) != Some(img) {
                        let pinned = if let Some(cached) = pinned_cache.get(&(loader.store_id(), k.clone())) {
                            cached.clone()
                        } else {
                            let materialized = img.materialize().ok_or_else(|| {
                                crate::EngineError::Other(format!("failed to read image '{k}' from '{path}' to preserve undo history before saving"))
                            })?;
                            pinned_cache.insert((loader.store_id(), k.clone()), materialized.clone());
                            materialized
                        };
                        to_pin.push((k.clone(), pinned));
                    }
                }
            }
            if !to_pin.is_empty() {
                let doc_mut = Arc::make_mut(doc_arc);
                for (k, pinned) in to_pin {
                    doc_mut.images.insert(k, pinned);
                }
            }
            Ok(())
        };
        pin_doc(&mut self.saved_doc)?;
        if let Some(c) = self.checkpoint.as_mut() {
            pin_doc(c)?;
        }
        for e in &mut self.history.undo {
            pin_doc(&mut e.doc)?;
        }
        for e in &mut self.history.redo {
            pin_doc(&mut e.doc)?;
        }
        if let Some(i) = self.interaction.as_mut() {
            pin_doc(&mut i.doc)?;
        }
        if let Some(p) = self.preview.as_mut() {
            pin_doc(&mut p.doc)?;
        }
        if let Some(t) = self.text_preview.as_mut() {
            pin_doc(t)?;
        }
        Ok(stores)
    }

    /// The selected ruler guide (its owner and index): it counts while no layer is selected and it
    /// is still there on this page.
    pub fn selected_guide(&self) -> Option<(NodeId, usize)> {
        let (owner, i) = self.guide.filter(|_| self.selection.is_empty())?;
        let on_page = owner == self.page || self.doc.top_level_frame(owner).is_some_and(|f| self.doc.ancestors(f).contains(&self.page));
        (on_page && guides::keeps_guides(&self.doc, owner) && self.doc.node(owner).is_some_and(|n| i < n.guides().len())).then_some((owner, i))
    }

    /// With the version history read from its file.
    pub fn with_versions(mut self, versions: Vec<figcraft_format::Version>) -> Self {
        self.versions = versions;
        self
    }

    /// With the branches read from its file.
    pub fn with_branches(mut self, branches: Vec<figcraft_format::Branch>) -> Self {
        self.branches = branches;
        self
    }

    /// The branches, for editing (the file then has unsaved changes).
    pub fn branches_mut(&mut self) -> &mut Vec<figcraft_format::Branch> {
        self.versions_changed = true;
        &mut self.branches
    }

    /// The document itself, not a version or live text preview shown in its place.
    pub fn document_itself(&self) -> &Arc<Document> {
        self.preview.as_ref().map(|p| &p.doc).or(self.text_preview.as_ref()).unwrap_or(&self.doc)
    }

    /// The version history, for editing (the file then has unsaved changes).
    pub fn versions_mut(&mut self) -> &mut Vec<figcraft_format::Version> {
        self.versions_changed = true;
        &mut self.versions
    }

    /// The document changed since the last version was saved or restored (always, before one).
    pub fn changed_since_checkpoint(&self) -> bool {
        let doc = self.preview.as_ref().map_or(&self.doc, |p| &p.doc);
        let Some(c) = self.checkpoint.as_ref() else { return true };
        if Arc::ptr_eq(doc, c) {
            return false;
        }
        // Normalising after a command can copy a document without changing it: compare contents
        // then, once per pair of documents.
        let (wd, wc) = (Arc::downgrade(doc), Arc::downgrade(c));
        if let Ok(m) = self.checkpoint_memo.0.lock()
            && let Some((d, k, answer)) = m.as_ref()
            && Weak::ptr_eq(d, &wd)
            && Weak::ptr_eq(k, &wc)
        {
            return *answer;
        }
        let answer = **doc != **c;
        if let Ok(mut m) = self.checkpoint_memo.0.lock() {
            *m = Some((wd, wc, answer));
        }
        answer
    }

    /// Note that a version of the current document was just saved (or restored).
    pub(crate) fn mark_checkpoint(&mut self) {
        self.checkpoint = Some(self.doc.clone());
    }

    /// Push a snapshot undo step: the document was `before` (shown with `selection` on `page`).
    pub(crate) fn push_undo(&mut self, label: &str, before: Arc<Document>, selection: Vec<NodeId>, page: NodeId, by: &str) {
        // How many layers the step changed: the comparison only visits what the two documents
        // don't share.
        self.weigh_step(&before);
        self.history.push_undo_entry(HistoryEntry {
            label: label.to_string(),
            doc: before,
            selection,
            page,
            time: cmd::comment::now_secs(),
            kind: "edit",
            by: by.to_string(),
        });
        if self.history.undo.len() > self.history.limit.max(1) {
            self.history.undo.remove(0);
        }
        self.history.clear_redo();
        self.trim_undo_budget(UNDO_BUDGET, UNDO_KEEP);
    }

    /// Record how many layers the step that turned `before` into the current document changed.
    pub(crate) fn weigh_step(&mut self, before: &Arc<Document>) {
        let weight = self.doc.changed_ids(before, UNDO_BUDGET + 1).map_or(UNDO_BUDGET + 1, |v| v.len());
        self.history.weights.insert(Arc::as_ptr(before).addr(), weight);
    }

    /// Drop the oldest undo steps while the layers they changed add up to more than `budget`,
    /// keeping the newest `keep` steps. Off inside a group (its limit is lifted).
    pub(crate) fn trim_undo_budget(&mut self, budget: usize, keep: usize) {
        if self.history.limit == usize::MAX {
            return;
        }
        let weight = |h: &History, e: &HistoryEntry| h.weights.get(&Arc::as_ptr(&e.doc).addr()).copied().unwrap_or(0);
        let mut total: usize = self.history.undo.iter().map(|e| weight(&self.history, e)).sum();
        let mut drop = 0;
        while total > budget && self.history.undo.len() - drop > keep {
            let Some(e) = self.history.undo.get(drop) else { break };
            total = total.saturating_sub(weight(&self.history, e));
            drop += 1;
        }
        if drop > 0 {
            self.history.undo.drain(..drop);
        }
        // Weights of steps that are gone (the current document's stays: a redo puts it back).
        if self.history.weights.len() > self.history.undo.len() + self.history.redo.len() + 16 {
            // Steps a running group popped or cut come back if it fails: they count as live.
            let logged = self.history.log.iter().flat_map(|op| match op {
                StackOp::UndoPop(e) | StackOp::RedoPop(e) => std::slice::from_ref(e),
                StackOp::UndoCut(v) | StackOp::RedoClear(v) => v.as_slice(),
                StackOp::UndoPush | StackOp::RedoPush => &[],
            });
            let live: BTreeSet<usize> = self
                .history
                .undo
                .iter()
                .chain(&self.history.redo)
                .chain(logged)
                .map(|e| Arc::as_ptr(&e.doc).addr())
                .chain([Arc::as_ptr(&self.doc).addr()])
                .collect();
            self.history.weights.retain(|k, _| live.contains(k));
        }
    }

    /// Whether the document's contents differ from the saved ones. The deep comparison runs once per
    /// disk `stamp` and pair of documents (by pointer: a pan or zoom doesn't change them); the
    /// result to remember (when it ran) comes back with the answer.
    pub(crate) fn differs_from_saved(&self, stamp: &library::Stamp) -> (bool, Option<Compared>) {
        let (doc, saved) = (Arc::downgrade(&self.doc), Arc::downgrade(&self.saved_doc));
        if let Some((at, d, s, differs)) = &self.compared
            && at == stamp
            && Weak::ptr_eq(d, &doc)
            && Weak::ptr_eq(s, &saved)
        {
            return (*differs, None);
        }
        #[cfg(test)]
        DEEP_COMPARES.with(|c| c.set(c.get() + 1));
        let differs = self.doc != self.saved_doc;
        (differs, Some((stamp.clone(), doc, saved, differs)))
    }

    pub fn is_dirty(&self) -> bool {
        !Arc::ptr_eq(self.document_itself(), &self.saved_doc) || self.versions_changed
    }

    /// Show `version` in place of the document (or switch to it from another preview).
    pub fn start_preview(&mut self, id: &str, name: &str, time: u64, doc: Arc<Document>) {
        self.end_preview();
        self.preview = Some(VersionPreview {
            id: id.to_string(),
            name: name.to_string(),
            time,
            doc: std::mem::replace(&mut self.doc, doc),
            selection: std::mem::take(&mut self.selection),
            page: self.page,
        });
        self.page = Some(self.page)
            .filter(|pg| self.doc.pages.contains(pg))
            .or_else(|| self.doc.current_page.filter(|pg| self.doc.pages.contains(pg)))
            .or_else(|| self.doc.first_page())
            .unwrap_or(self.page);
        self.text_edit = None;
        self.vector_edit = None;
        self.interaction = None;
        self.revision += 1;
    }

    /// End a version preview, putting the document, selection and page back. False when none.
    pub fn end_preview(&mut self) -> bool {
        let Some(p) = self.preview.take() else { return false };
        self.doc = p.doc;
        self.selection = p.selection;
        self.page = p.page;
        self.text_edit = None;
        self.vector_edit = None;
        self.interaction = None;
        self.clean_selection();
        self.revision += 1;
        true
    }

    /// Shown as having unsaved changes until it is saved (a document recovered after a crash).
    pub fn unsaved(mut self) -> Self {
        self.saved_doc = Arc::new(Document::new(self.doc.name.clone()));
        self
    }

    pub fn mark_saved(&mut self) {
        self.saved_doc = self.doc.clone();
        self.versions_changed = false;
    }

    pub fn doc_mut(&mut self) -> &mut Document {
        Arc::make_mut(&mut self.doc)
    }

    /// Fit the current page's content (or centre on the origin when empty).
    /// Show `page` at the view it was left at in this session, or one that fits its content the
    /// first time; the page shown till now keeps its view for when it comes back. The page shown
    /// already keeps its view.
    pub fn open_page(&mut self, page: NodeId) {
        if page == self.page {
            return;
        }
        self.page_views.insert(self.page, (self.view.cx, self.view.cy, self.view.zoom));
        self.page = page;
        match self.page_views.get(&page) {
            Some(&(cx, cy, zoom)) => (self.view.cx, self.view.cy, self.view.zoom) = (cx, cy, zoom),
            None => self.zoom_to_fit(),
        }
    }

    /// Each page's view as left: the one shown now at its current view, the others shown in this
    /// session at theirs.
    pub(crate) fn page_views(&self) -> impl Iterator<Item = (NodeId, (f64, f64, f64))> + '_ {
        let shown = (self.page, (self.view.cx, self.view.cy, self.view.zoom));
        self.page_views.iter().filter(|(p, _)| **p != self.page).map(|(p, v)| (*p, *v)).chain(std::iter::once(shown))
    }

    /// Take `views` as where their pages were left, and show `page` (or the page shown now) at
    /// its view. With one, the canvas keeps it instead of fitting the page when it gets its size.
    pub(crate) fn show_views(&mut self, page: Option<NodeId>, views: impl IntoIterator<Item = (NodeId, (f64, f64, f64))>) {
        self.page_views.extend(views);
        if let Some(page) = page {
            self.page = page;
        }
        match self.page_views.get(&self.page) {
            Some(&(cx, cy, zoom)) => {
                (self.view.cx, self.view.cy, self.view.zoom) = (cx, cy, zoom);
                self.fit_when_sized = false;
            }
            None => self.zoom_to_fit(),
        }
    }

    pub fn zoom_to_fit(&mut self) {
        match self.doc.page_content_bounds(self.page) {
            Some(b) => self.view.fit(b, 1.0),
            None => {
                self.view.zoom = 1.0;
                self.view.cx = self.view.vw / 2.0 - 100.0;
                self.view.cy = self.view.vh / 2.0 - 100.0;
            }
        }
    }

    /// The layer the focus view shows, while it exists on the current page.
    pub fn focused(&self) -> Option<NodeId> {
        self.focus.filter(|f| self.doc.page_of(*f) == Some(self.page))
    }

    /// Drop selected ids that no longer exist or aren't on the current page.
    pub fn clean_selection(&mut self) {
        let doc = self.doc.clone();
        let page = self.page;
        // The walk over the selection is skipped while the document, page and selection are what
        // it last left clean; the checks below are cheap and depend on other state too.
        let clean = self.cleaned.as_ref().is_some_and(|(d, p, sel)| Weak::ptr_eq(d, &Arc::downgrade(&doc)) && *p == page && *sel == self.selection);
        if !clean {
            self.selection.retain(|id| doc.contains(*id) && doc.page_of(*id) == Some(page) && *id != page);
            let mut seen = BTreeSet::new();
            self.selection.retain(|id| seen.insert(*id));
            self.cleaned = Some((Arc::downgrade(&doc), page, self.selection.clone()));
        }
        if let Some(te) = &self.text_edit
            && !doc.contains(te.id)
        {
            self.text_edit = None;
        }
        // Vector edit mode ends when its layer is gone (or no longer a vector, e.g. undone).
        if self.vector_edit.as_mut().is_some_and(|ve| doc.page_of(ve.id) != Some(page) || !ve.clamp_doc(&doc)) {
            self.vector_edit = None;
        }
        // A moved rotation origin lasts as long as its selection.
        if self.rotation_origin.as_ref().is_some_and(|o| o.ids != self.selection) {
            self.rotation_origin = None;
        }
        // So does the last duplicate (undo reuses ids: a new layer could take a copy's).
        if self.last_duplicate.as_ref().is_some_and(|d| !d.is_selection(&self.selection)) {
            self.last_duplicate = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each step adds a page, so it changes at least one layer.
    fn with_steps(n: usize) -> DocState {
        let mut ds = DocState::new(Document::new("t"), None);
        for i in 0..n {
            let before = ds.doc.clone();
            ds.doc_mut().add_page(&format!("p{i}"));
            let page = ds.page;
            ds.push_undo("step", before, Vec::new(), page, "");
        }
        ds
    }

    #[test]
    fn the_undo_budget_drops_the_oldest_steps_but_keeps_the_newest() {
        let mut ds = with_steps(6);
        assert_eq!(ds.history.undo.len(), 6);
        ds.trim_undo_budget(3, 2);
        assert!(ds.history.undo.len() < 6 && ds.history.undo.len() >= 2, "older steps went: {}", ds.history.undo.len());
        ds.trim_undo_budget(0, 2);
        assert_eq!(ds.history.undo.len(), 2, "the newest steps stay whatever they weigh");
    }

    #[test]
    fn a_log_rewinds_the_stacks_exactly() {
        let mut ds = with_steps(3);
        let first = ds.history.undo.first().map(|e| e.label.clone());
        let top = ds.history.pop_undo().unwrap();
        ds.history.push_redo(top);
        let (undo, redo) = (ds.history.undo.len(), ds.history.redo.len());
        let mark = ds.history.begin_log();
        ds.history.pop_undo();
        ds.history.clear_redo();
        let before = ds.doc.clone();
        let page = ds.page;
        ds.push_undo("new", before, Vec::new(), page, "");
        ds.history.cut_undo(1);
        ds.history.rewind(mark);
        ds.history.end_log();
        assert_eq!((ds.history.undo.len(), ds.history.redo.len()), (undo, redo));
        assert_eq!(ds.history.undo.first().map(|e| e.label.clone()), first);
    }
}
