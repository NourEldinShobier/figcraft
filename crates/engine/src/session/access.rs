use super::{DocState, Document, EngineError, NodeId, Result, Session, USER, Value, json};

/// The file [`Session::bring_forward`] put in front for one request, and the tab to bring back.
#[must_use = "pass it to `Session::put_back`"]
pub struct Forward {
    target: u64,
    shown: Option<u64>,
    selection_revision: u64,
}

impl Session {
    /// Explicit file or prototype selection keeps the selected tab in front after a targeted call.
    pub(super) fn command_shows_document(command: &str) -> bool {
        matches!(command, "file.new" | "file.open" | "doc.switch" | "doc.nextTab" | "doc.previousTab" | "proto.present" | "proto.preview")
    }

    /// Lets the UI distinguish explicit file selection from temporary request routing.
    pub fn document_selection_revision(&self) -> u64 {
        self.document_selection_revision
    }

    /// The uid of open file `target`: its `id` (from `doc.list` or `document.inspect`; a number or
    /// its text), else its path, else its name when only one open file has it.
    pub fn document_uid(&self, target: &Value) -> Result<u64> {
        let by_id = |id: u64| self.docs.iter().find(|d| d.uid == id).map(|d| d.uid);
        let id = match target {
            Value::Number(n) => n.as_u64(),
            Value::String(t) => t.trim().parse::<u64>().ok(),
            _ => None,
        };
        if let Some(uid) = id.and_then(by_id) {
            return Ok(uid);
        }
        if let Value::String(t) = target {
            if let Some(d) = self.docs.iter().find(|d| d.path.as_deref() == Some(t.as_str())) {
                return Ok(d.uid);
            }
            let named: Vec<u64> = self.docs.iter().filter(|d| d.doc.name == *t).map(|d| d.uid).collect();
            match named.as_slice() {
                [one] => return Ok(*one),
                [] => {}
                more => {
                    let ids: Vec<String> = more.iter().map(u64::to_string).collect();
                    return Err(EngineError::Other(format!(
                        "{} open documents are named {t}: pass one of their ids ({})",
                        more.len(),
                        ids.join(", ")
                    )));
                }
            }
        }
        let closed = id.and_then(|id| self.closed_docs.iter().rev().find(|(uid, ..)| *uid == id));
        Err(EngineError::Other(match closed {
            Some((_, who, path)) => {
                let by = if Some(who.as_str()) == self.caller_label() {
                    "this client closed it".to_string()
                } else if who == USER {
                    "it was closed by the user".to_string()
                } else {
                    format!("it was closed by another client ({who})")
                };
                // An agent hears of a path only inside the folders it was given.
                let told = path.as_deref().filter(|p| {
                    (!self.is_agent_call() || crate::file_access::current().is_some())
                        && crate::file_access::allowed(p, crate::file_access::Access::Read)
                });
                match told {
                    Some(p) => format!("no open document {target}: {by}; its file was {p}"),
                    None => format!("no open document {target}: {by}"),
                }
            }
            None => format!(
                "no open document {target} (`document` takes an `id` from doc.list, an open file's path, or the name of the only open file that has it)"
            ),
        }))
    }

    /// Put open file `target` in front for one request (a control call naming its `document`),
    /// without the user's tab changing on screen: run the request, then [`Session::put_back`].
    pub fn bring_forward(&mut self, target: &Value) -> Result<Forward> {
        let uid = self.document_uid(target)?;
        let shown = self.ds().ok().map(|d| d.uid);
        if let Some(i) = self.docs.iter().position(|d| d.uid == uid) {
            self.active = i;
        }
        Ok(Forward { target: uid, shown, selection_revision: self.document_selection_revision })
    }

    /// Bring back the tab that was in front before [`Session::bring_forward`], unless the request
    /// itself moved the front to another open file (`file.open`, `doc.switch`…), as it would have.
    pub fn put_back(&mut self, f: Forward) {
        let selected = self.document_selection_revision != f.selection_revision;
        let moved = selected || (self.docs.iter().any(|d| d.uid == f.target) && self.ds().ok().map(|d| d.uid) != Some(f.target));
        if let Some(i) = f.shown.and_then(|u| self.docs.iter().position(|d| d.uid == u)).filter(|_| !moved) {
            self.active = i;
        }
    }

    pub fn ds(&self) -> Result<&DocState> {
        self.docs.get(self.active).ok_or(EngineError::NoDocument)
    }

    pub fn ds_mut(&mut self) -> Result<&mut DocState> {
        self.docs.get_mut(self.active).ok_or(EngineError::NoDocument)
    }

    pub fn doc(&self) -> Result<&Document> {
        Ok(self.ds()?.doc.as_ref())
    }

    pub fn doc_mut(&mut self) -> Result<&mut Document> {
        Ok(self.ds_mut()?.doc_mut())
    }

    pub fn selection(&self) -> Vec<NodeId> {
        self.ds().map(|d| d.selection.clone()).unwrap_or_default()
    }

    pub fn set_selection(&mut self, ids: Vec<NodeId>) {
        let Ok(ds) = self.ds_mut() else { return };
        let moved = ds.selection != ids;
        ds.selection = ids;
        ds.clean_selection();
        ds.revision += 1;
        // A table cell picked with a click lasts only while the selection stays put.
        if moved {
            self.tool.table_cell = None;
        }
    }

    pub fn page(&self) -> Result<NodeId> {
        Ok(self.ds()?.page)
    }

    /// A summary for status displays.
    pub fn status(&self) -> Value {
        match self.ds() {
            Ok(ds) => json!({
                "document": ds.doc.name,
                "path": ds.path,
                "dirty": ds.is_dirty(),
                "page": ds.page,
                "selection": ds.selection,
                "tool": self.tool.tool.id(),
                "zoom": ds.view.zoom,
                "undo": self.undo_depth().0,
                "redo": self.undo_depth().1,
                "documents": self.docs.len(),
            }),
            Err(_) => json!({"documents": 0}),
        }
    }
}
