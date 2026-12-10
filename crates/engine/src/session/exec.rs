use super::{
    Arc, CommandSpec, Document, ENDS_PREVIEW, EngineError, Node, NodeId, PREVIEW_READ_ONLY, Result, Session, Value, bad, board, branches, cmd,
    components, events, find_command, guard, library, normalize, params, textpreview,
};

/// Whether a command, or a batch wrapping one, passes a file as Base64 `data`: an import, or a
/// capture to compare with the design.
fn command_carries_import_bytes(id: &str, params: &Value) -> bool {
    match id {
        "file.import" | "image.replace" | "inspect.compare" => params::get(params, "data").is_some(),
        "command.batch" => params.get("commands").and_then(Value::as_array).is_some_and(|commands| {
            commands.iter().any(|c| {
                c.get("command").and_then(Value::as_str).zip(c.get("params")).is_some_and(|(id, params)| command_carries_import_bytes(id, params))
            })
        }),
        _ => false,
    }
}

/// Parameters over this many bytes (a pasted page, a long script) are logged as null: the log keeps
/// up to 5000 entries and nothing reads their parameters but tests.
const JOURNAL_PARAMS_BYTES: usize = 16 * 1024;

fn journal_params(params: &Value) -> Value {
    // Strings count their length, everything else a few bytes; stops as soon as the budget is gone.
    fn within(v: &Value, left: &mut usize) -> bool {
        let cost = match v {
            Value::String(s) => s.len(),
            _ => 8,
        };
        *left = left.saturating_sub(cost);
        *left > 0
            && match v {
                Value::Array(a) => a.iter().all(|x| within(x, left)),
                Value::Object(o) => o.iter().all(|(k, x)| {
                    *left = left.saturating_sub(k.len());
                    within(x, left)
                }),
                _ => true,
            }
    }
    if within(params, &mut { JOURNAL_PARAMS_BYTES }) { params.clone() } else { Value::Null }
}

/// The layers `check_finite_geometry` looks at: only those the command added or changed. The diff
/// skips what the two versions share, so the check costs about the size of the edit, not of the
/// document (#1672).
pub(crate) fn finite_check_candidates(doc: &Document, before: &Document) -> Vec<NodeId> {
    doc.changed_ids(before, usize::MAX).unwrap_or_default()
}

impl Session {
    /// Append a live event with the active document's identity (nothing without one). Inside a
    /// [`Session::grouped`] call the event is buffered and committed only when the group succeeds.
    fn record_event(&mut self, kind: &str, data: Value) {
        let (document, path) = match self.ds() {
            Ok(d) => (d.doc.name.clone(), d.path.clone()),
            Err(_) => (String::new(), None),
        };
        if self.group_depth > 0 {
            self.pending_events.push((kind.to_string(), document, path, data));
        } else {
            self.events.push(kind, &document, path.as_deref(), data);
        }
    }

    /// Restore the batch context an inner command had at entry when it panicked.
    pub(crate) fn restore_after_internal_error(&mut self, group_depth: usize, pending_events: usize) {
        self.group_depth = group_depth;
        self.pending_events.truncate(pending_events);
        // A panic inside a dry run does not come back to clear this.
        if group_depth == 0 {
            self.rolling_back = false;
        }
    }

    /// Commit events buffered by a successful group.
    pub(super) fn flush_pending_events(&mut self) {
        let pending = std::mem::take(&mut self.pending_events);
        for (kind, document, path, data) in pending {
            self.events.push(&kind, &document, path.as_deref(), data);
        }
    }

    /// [`Session::execute`] for an AI agent named `agent` (the client's name; empty when it gave
    /// none), or for the user (`None`): the comments it makes are signed with the agent's name and
    /// marked as an agent's, and the app shows where it works ([`Session::agent_presence_at`]).
    pub fn execute_as(&mut self, agent: Option<&str>, id: &str, params: &Value) -> Result<Value> {
        self.execute_as_in(agent, None, id, params)
    }

    /// [`Session::execute_as`] for one connection of an agent: `session` is the label its server
    /// gave it (client name plus a short per-connection suffix), so two agents of one client are
    /// two callers for undo and for who owns an open file.
    pub fn execute_as_in(&mut self, agent: Option<&str>, session: Option<&str>, id: &str, params: &Value) -> Result<Value> {
        let was = std::mem::replace(&mut self.agent, agent.map(cmd::comment::agent_author));
        let was_session = std::mem::replace(&mut self.agent_session, agent.and(session).map(cmd::comment::agent_author));
        let before = agent.and_then(|_| self.agent_before());
        let known: Vec<_> =
            if agent.is_some() { self.docs.iter().map(|d| (d.uid, d.owner.clone(), d.user_touched, d.path.clone())).collect() } else { Vec::new() };
        let r = self.execute(id, params);
        if agent.is_some() {
            self.note_agent(before);
            self.claim_new_docs(&known);
        }
        self.agent = was;
        self.agent_session = was_session;
        r
    }

    /// Run `f` as the caller a request names, for what is looked up before its command runs (the
    /// error for a closed `document` says whether this caller closed it).
    pub fn as_caller<T>(&mut self, agent: Option<&str>, session: Option<&str>, f: impl FnOnce(&mut Self) -> T) -> T {
        let was = std::mem::replace(&mut self.agent, agent.map(cmd::comment::agent_author));
        let was_session = std::mem::replace(&mut self.agent_session, agent.and(session).map(cmd::comment::agent_author));
        let r = f(self);
        (self.agent, self.agent_session) = (was, was_session);
        r
    }

    /// Who the running command is for: the label of the AI agent connection, `None` for the user.
    pub fn caller_label(&self) -> Option<&str> {
        self.agent.as_deref().map(|a| self.agent_session.as_deref().unwrap_or(a))
    }

    /// The files an agent command opened are the agent's. A file read again in place (`reload`) is a
    /// new document with the path of one that went: it keeps that one's owner.
    fn claim_new_docs(&mut self, known: &[(u64, Option<String>, bool, Option<String>)]) {
        let Some(me) = self.caller_label().map(str::to_string) else { return };
        let gone: Vec<_> = known.iter().filter(|k| !self.docs.iter().any(|d| d.uid == k.0)).collect();
        for d in self.docs.iter_mut().filter(|d| !known.iter().any(|k| k.0 == d.uid)) {
            match gone.iter().find(|g| g.3.is_some() && g.3 == d.path) {
                Some(g) => (d.owner, d.user_touched) = (g.1.clone(), g.2),
                None => d.owner = Some(me.clone()),
            }
        }
    }

    /// Whether the running command was started by an AI agent ([`Session::execute_as`] with a name,
    /// which the MCP server and `engine.execute {agent}` give). An agent's command must not take
    /// the person's tab or window focus (`file.open` leaves the tab in front alone).
    pub fn is_agent_call(&self) -> bool {
        self.agent.is_some()
    }

    /// Run a command by id. Mutations become one undo step; a failure or panic leaves the document
    /// as it was.
    pub fn execute(&mut self, id: &str, params: &Value) -> Result<Value> {
        let id = crate::cmd::canonical_id(id);
        let spec = find_command(id).ok_or_else(|| EngineError::UnknownCommand(id.to_string()))?;
        // `where`, `list`, `dryRun` and `keepSelection` work on every command: they are handled
        // first and the command runs (through here again) without them.
        if super::generic::has_generic(id, params) {
            return self.execute_generic(id, params);
        }
        crate::cmd::refuse_unknown_params(id, params)?;
        // A disk refresh manages its own saved baselines and skips busy/live documents. Running
        // edit bookkeeping here would end previews, normalise replacements and mark them dirty.
        if id == "file.refresh" {
            return guard::run(id, || (spec.run)(self, params));
        }
        board::refuse_on_board(self, id)?;
        // Revert replaces the document's uid: refuse before ending previews or syncing branches.
        if id == "file.revert" && self.live().doc_uid.is_some() {
            return Err(EngineError::Disabled(id.into(), "leave the live session before reverting to the saved file".into()));
        }
        branches::sync(self);
        self.apply_view_prefs();
        if textpreview::COMMANDS.contains(&id) {
            // A live preview is no edit: no undo step, normalisation or rollback here.
            let r = guard::run(id, || (spec.run)(self, params));
            if r.is_err() {
                textpreview::end(self);
            }
            return r;
        }
        // Every other command acts on the document itself, not on a live text preview.
        textpreview::end(self);
        if ENDS_PREVIEW.contains(&id)
            && (!matches!(id, "file.save" | "file.saveAs") || cmd::file::save_ends_preview(self, id, params))
            && let Ok(ds) = self.ds_mut()
        {
            ds.end_preview();
        }
        // `{"key": ".."}` in id parameters becomes the layer id (a batch resolves per step).
        let keyed = match self.doc() {
            Ok(doc) if id != "command.batch" => cmd::keys::resolve_params(id, doc, params)?,
            _ => None,
        };
        let run_params = keyed.as_ref().unwrap_or(params);
        let before = self.ds().ok().map(|d| (d.doc.clone(), d.selection.clone(), d.page, d.uid));
        // Cut and copy write the clipboard before a later check can refuse the command.
        let clipboard_before = self.clipboard.clone();
        // A failed command must not count a document selection made by a nested batch.
        let selection_revision_before = self.document_selection_revision;
        // An inner command of a batch can panic while the outer group is still open; remember the
        // context so the panic does not clear the group's buffered events.
        let group_depth_before = self.group_depth;
        let pending_events_before = self.pending_events.len();
        let result = guard::run(id, || (spec.run)(self, run_params))
            .and_then(|v| self.check_unique_keys(id, &before).map(|()| v))
            .and_then(|v| self.check_instance_structure(id, &before).map(|()| v))
            .and_then(|v| self.check_preview(id, &before).map(|()| v))
            .and_then(|v| self.check_live_access(id, &before).map(|()| v))
            .and_then(|v| self.check_finite_geometry(id, &before).map(|()| v))
            .and_then(|v| self.check_safety(id, &before).map(|()| v))
            // Normalising is part of the command: a panic in it rolls the edit back too (#1085).
            .and_then(|mut v| {
                guard::run(id, || {
                    self.normalize_edit(spec, &before, &mut v);
                    Ok(v)
                })
            });
        match &result {
            Ok(_) => {
                self.after_command(spec, before);
                self.apply_view_prefs();
                // A save brought in from another app (`image.syncEdits`) is no command of the user's to repeat.
                if spec.history && id != "edit.repeat" && id != "image.syncEdits" {
                    self.last_command = Some((id.to_string(), params.clone()));
                }
                // Imported bytes already live in the document, and a capture is only read: a
                // Base64 copy in the log would stay for the whole session.
                if !command_carries_import_bytes(id, params) {
                    self.journal.push((id.to_string(), journal_params(params)));
                    if self.journal.len() > 5000 {
                        self.journal.drain(..1000);
                    }
                }
            }
            Err(_) => {
                // Roll back any partial edit — also during an interaction, where `before` is the
                // interaction's last valid preview: restore it and leave the gesture itself (its
                // own snapshot) alone.
                if let Some((doc, sel, page, uid)) = before
                    && let Some(ds) = self.docs.iter_mut().find(|d| d.uid == uid)
                {
                    ds.doc = doc;
                    ds.selection = sel;
                    ds.page = page;
                }
                self.clipboard = clipboard_before;
                self.document_selection_revision = selection_revision_before;
            }
        }
        self.after_comment_command(id, params, &result, group_depth_before, pending_events_before);
        result
    }

    /// Layer keys stay unique: copies lose a taken key, other layers given one fail (rolled back).
    fn check_unique_keys(&mut self, id: &str, before: &Option<(Arc<Document>, Vec<NodeId>, NodeId, u64)>) -> Result<()> {
        let Some((bdoc, _, _, uid)) = before else { return Ok(()) };
        let Some(ds) = self.docs.iter_mut().find(|d| d.uid == *uid) else { return Ok(()) };
        if Arc::ptr_eq(&ds.doc, bdoc) {
            return Ok(());
        }
        cmd::keys::enforce_unique(id, &mut ds.doc, bdoc)
    }

    /// Record the live event a successful mutating `comment.*` command makes. A panic caught by the
    /// guard can leave a group's event buffer open: restore the depth and buffer it had when the
    /// command started (`group_depth`, `pending_events`), not the whole session's.
    fn after_comment_command(&mut self, id: &str, params: &Value, result: &Result<Value>, group_depth: usize, pending_events: usize) {
        match result {
            Ok(v) => {
                if let Some(kind) = events::comment_event_kind(id) {
                    let comment_id = v.get("id").and_then(Value::as_u64).or_else(|| params.get("id").and_then(params::id_of).map(|n| n.0));
                    self.record_event(
                        kind,
                        serde_json::json!({"command": id, "commentId": comment_id, "reply": v.get("reply").cloned().unwrap_or(Value::Null)}),
                    );
                }
            }
            Err(EngineError::Internal { .. }) => self.restore_after_internal_error(group_depth, pending_events),
            Err(_) => {}
        }
    }

    /// A version shown in place of the document is read-only: refuse an edit (it is rolled back).
    fn check_preview(&self, id: &str, before: &Option<(Arc<Document>, Vec<NodeId>, NodeId, u64)>) -> Result<()> {
        let Some((bdoc, _, _, uid)) = before else { return Ok(()) };
        let Some(ds) = self.docs.iter().find(|d| d.uid == *uid) else { return Ok(()) };
        if ds.preview.is_none() || Arc::ptr_eq(&ds.doc, bdoc) || id == "version.preview" {
            return Ok(());
        }
        Err(EngineError::Disabled(id.to_string(), PREVIEW_READ_ONLY.into()))
    }

    /// A layer's position and size stay finite: infinity and NaN are written as `null`, so a file
    /// holding them saves but can't be reopened. Refuse such an edit (it is rolled back).
    fn check_finite_geometry(&self, id: &str, before: &Option<(Arc<Document>, Vec<NodeId>, NodeId, u64)>) -> Result<()> {
        let Some((bdoc, _, _, uid)) = before else { return Ok(()) };
        let Some(ds) = self.docs.iter().find(|d| d.uid == *uid) else { return Ok(()) };
        if Arc::ptr_eq(&ds.doc, bdoc) {
            return Ok(());
        }
        let broken = |n: &Node| !(n.transform.as_coeffs().iter().all(|c| c.is_finite()) && n.width.is_finite() && n.height.is_finite());
        let untouched = |n: &Node| bdoc.node_arc(n.id).zip(ds.doc.node_arc(n.id)).is_some_and(|(a, b)| Arc::ptr_eq(a, b));
        match finite_check_candidates(&ds.doc, bdoc).iter().filter_map(|i| ds.doc.node(*i)).find(|n| broken(n) && !untouched(n)) {
            Some(n) => Err(bad(id, format!("\"{}\" would get a position or size beyond the number range", n.name))),
            None => Ok(()),
        }
    }

    /// A live session's document you may only view (or that is on its way to a server) is
    /// read-only: refuse an edit (it is rolled back). With a comment link, one that changes only
    /// comment threads goes through.
    fn check_live_access(&self, id: &str, before: &Option<(Arc<Document>, Vec<NodeId>, NodeId, u64)>) -> Result<()> {
        let Some((bdoc, _, _, uid)) = before else { return Ok(()) };
        let Some(ds) = self.docs.iter().find(|d| d.uid == *uid) else { return Ok(()) };
        match self.live_read_only(*uid) {
            Some(why) if !Arc::ptr_eq(&ds.doc, bdoc) && !self.live_comment_edit(*uid, &ds.doc) => {
                Err(EngineError::Disabled(id.to_string(), why.into()))
            }
            _ => Ok(()),
        }
    }

    /// Instances can't gain, lose or reorder layers, nor move, resize or re-constrain the layers in
    /// them, library copies are read-only and components can't contain their own instances: refuse
    /// such an edit (it is rolled back).
    pub(crate) fn check_instance_structure(&self, id: &str, before: &Option<(Arc<Document>, Vec<NodeId>, NodeId, u64)>) -> Result<()> {
        let Some((bdoc, _, _, uid)) = before else { return Ok(()) };
        let Some(ds) = self.docs.iter().find(|d| d.uid == *uid) else { return Ok(()) };
        if Arc::ptr_eq(&ds.doc, bdoc) {
            return Ok(());
        }
        // "Repeat" runs the repeated command.
        let effective = match (&self.last_command, id) {
            (Some((last, _)), "edit.repeat") => last.as_str(),
            _ => id,
        };
        library::check_read_only(effective, bdoc, &ds.doc)
            .and_then(|()| components::check_structure_edit(bdoc, &ds.doc))
            .and_then(|()| components::check_override_edit(bdoc, &ds.doc))
            .and_then(|()| components::check_component_cycles(bdoc, &ds.doc))
            .map_err(|m| EngineError::Disabled(id.to_string(), m))
    }

    /// Normalise what a command changed in the document it ran on (text boxes, groups, instances,
    /// auto layout…).
    fn normalize_edit(&mut self, spec: &CommandSpec, before: &Option<(Arc<Document>, Vec<NodeId>, NodeId, u64)>, result: &mut Value) {
        let Some((bdoc, _, _, uid)) = before else { return };
        let deletes = spec.id == "edit.delete" || (spec.id == "edit.repeat" && self.last_command.as_ref().is_some_and(|(id, _)| id == "edit.delete"));
        let Some(ds) = self.docs.iter_mut().find(|d| d.uid == *uid) else { return };
        // Saving may adopt the chosen filename as the document title, and exiting a version
        // preview only restores the already-normalised document; normalising either again would
        // detach it from the saved baseline.
        if !Arc::ptr_eq(&ds.doc, bdoc) && !matches!(spec.id, "file.save" | "file.saveAs" | "version.exitPreview") {
            normalize(ds.doc_mut(), bdoc);
            if deletes {
                cmd::edit::report_orphaned_instances(result, bdoc, &ds.doc);
            }
        }
    }

    /// Bookkeeping after a successful command (normalised already): push undo, bump revision.
    fn after_command(&mut self, spec: &CommandSpec, before: Option<(Arc<Document>, Vec<NodeId>, NodeId, u64)>) {
        // Count executed commands, including nested ones; scanning input JSON cannot account for failures.
        if Self::command_shows_document(spec.id) {
            self.document_selection_revision = self.document_selection_revision.wrapping_add(1);
        }
        let Some((bdoc, bsel, bpage, uid)) = before else {
            if let Ok(ds) = self.ds_mut() {
                ds.revision += 1;
            }
            return;
        };
        let Some(ds) = self.docs.iter_mut().find(|d| d.uid == uid) else { return };
        let edit = !Arc::ptr_eq(&ds.doc, &bdoc) && ds.interaction.is_none();
        ds.clean_selection();
        // A read that changed nothing leaves the revision alone (see `cmd::READ_ONLY`).
        let untouched = cmd::READ_ONLY.contains(&spec.id) && Arc::ptr_eq(&ds.doc, &bdoc) && ds.selection == bsel && ds.page == bpage;
        if !untouched {
            ds.revision += 1;
        }
        // A table cell picked with a click lasts only while the selection stays put.
        if ds.selection != bsel {
            self.tool.table_cell = None;
        }
        if edit {
            self.record(uid, spec.history.then_some(spec.label), bdoc, bsel, bpage);
        }
    }

    /// Record an edit of document `uid` (it was `before`, shown with `selection` on `page`) as one
    /// undo step called `label` (`None`: not undoable). On a live session's document the edit is
    /// synced and the step is the user's own ([`live`]); otherwise it is a snapshot of `before`.
    pub(crate) fn record(&mut self, uid: u64, label: Option<&str>, before: Arc<Document>, selection: Vec<NodeId>, page: NodeId) {
        if self.live_doc(uid) {
            return self.live_edit(uid, label);
        }
        let grouped = self.group_depth > 0;
        let by = self.caller_label().unwrap_or_default().to_string();
        if by.is_empty()
            && let Some(ds) = self.docs.iter_mut().find(|d| d.uid == uid)
        {
            ds.user_touched = true;
        }
        if let (Some(label), Some(ds)) = (label, self.docs.iter_mut().find(|d| d.uid == uid)) {
            // A group becomes one step at its end: its edits add to the step it already pushed,
            // so a long batch keeps one snapshot, not one per edit (#1099).
            if grouped && ds.history.group_step == Some(ds.history.undo.len()) {
                ds.history.redo.clear();
                return;
            }
            ds.push_undo(label, before, selection, page, &by);
            if grouped {
                ds.history.group_step = Some(ds.history.undo.len());
            }
        }
    }
}
