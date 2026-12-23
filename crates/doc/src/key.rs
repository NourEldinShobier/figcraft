//! Layer keys: an optional, user-assigned stable string ("icon/folder") that names a layer across
//! save, open, undo and `.fig` round trips (ids are renumbered by imports). It lives in the layer's
//! `plugin_data` under [`KEY_FIELD`], so `Node` does not grow and older builds read the file (they
//! see an ordinary plugin-data entry). Keys are unique per document; the commands enforce that.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::{Document, Node, NodeArc, NodeId};

/// The plugin-data entry that holds a layer's key.
pub const KEY_FIELD: &str = "figcraft.key";

/// Longest key, in bytes.
pub const MAX_KEY: usize = 256;

impl Node {
    /// This layer's key, if it has one.
    pub fn key(&self) -> Option<&str> {
        self.plugin_data.get(KEY_FIELD).map(String::as_str).filter(|k| !k.is_empty())
    }

    /// Set (or with `None` clear) the key. Uniqueness is the caller's check.
    pub fn set_key(&mut self, key: Option<&str>) {
        match key.filter(|k| !k.is_empty()) {
            Some(k) => {
                self.plugin_data.insert(KEY_FIELD.into(), k.to_string());
            }
            None => {
                self.plugin_data.remove(KEY_FIELD);
            }
        }
    }
}

/// Why `key` can't be a key, or `None` when it can.
pub fn key_problem(key: &str) -> Option<String> {
    if key.is_empty() || key.len() > MAX_KEY || key.chars().any(char::is_control) || key != key.trim() {
        return Some(format!("a key is 1 to {MAX_KEY} characters without control characters or surrounding spaces, e.g. \"icon/folder\""));
    }
    None
}

/// Most differing layers a cached index is brought up to date by; more rebuilds it from scratch.
const SYNC_LIMIT: usize = 4096;

type KeyIndex = HashMap<String, Vec<NodeId>>;

/// The keys of one version of a document's layers: the layer map it was made from (a cheap shared
/// copy) and key to layer ids, ascending.
struct Entry {
    nodes: imbl::OrdMap<NodeId, NodeArc>,
    index: KeyIndex,
}

fn key_of(n: &NodeArc) -> Option<&str> {
    n.as_arc().key()
}

fn add(index: &mut KeyIndex, key: &str, id: NodeId) {
    let ids = index.entry(key.to_string()).or_default();
    if let Err(at) = ids.binary_search(&id) {
        ids.insert(at, id);
    }
}

fn remove(index: &mut KeyIndex, key: &str, id: NodeId) {
    if let Some(ids) = index.get_mut(key) {
        ids.retain(|i| *i != id);
        if ids.is_empty() {
            index.remove(key);
        }
    }
}

impl Entry {
    fn build(nodes: &imbl::OrdMap<NodeId, NodeArc>) -> Self {
        REBUILDS.with(|c| c.set(c.get() + 1));
        let mut index = KeyIndex::new();
        for (id, n) in nodes.iter() {
            if let Some(k) = key_of(n) {
                add(&mut index, k, *id);
            }
        }
        Self { nodes: nodes.clone(), index }
    }

    /// Bring the index to `now` by the layers that differ from the version it holds (structure the
    /// two share is skipped); `false` (and unchanged) when more than [`SYNC_LIMIT`] differ.
    fn sync(&mut self, now: &imbl::OrdMap<NodeId, NodeArc>) -> bool {
        let mut changes: Vec<(NodeId, Option<String>, Option<String>)> = Vec::new();
        for d in self.nodes.diff(now) {
            if changes.len() >= SYNC_LIMIT {
                return false;
            }
            let (id, old, new) = match d {
                imbl::ordmap::DiffItem::Add(k, v) => (*k, None, key_of(v)),
                imbl::ordmap::DiffItem::Remove(k, v) => (*k, key_of(v), None),
                imbl::ordmap::DiffItem::Update { old: (k, o), new: (_, n) } => (*k, key_of(o), key_of(n)),
            };
            if old != new {
                changes.push((id, old.map(str::to_string), new.map(str::to_string)));
            }
        }
        for (id, old, new) in changes {
            if let Some(k) = old {
                remove(&mut self.index, &k, id);
            }
            if let Some(k) = new {
                add(&mut self.index, &k, id);
            }
        }
        self.nodes = now.clone();
        true
    }
}

/// The key index of a document and its clones (undo states, snapshots): shared by every clone,
/// dropped with the last one, so a closed document is never pinned. Never part of equality,
/// serialisation or `Debug`; a new or loaded document starts empty.
#[derive(Clone, Default)]
pub(crate) struct KeyCache(Arc<Mutex<Option<Entry>>>);

impl std::fmt::Debug for KeyCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyCache")
    }
}

impl PartialEq for KeyCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

thread_local! {
    /// How many times this thread built a key index by scanning a whole document.
    static REBUILDS: Cell<usize> = const { Cell::new(0) };
}

/// How many times this thread scanned a whole document to build its key index (tests count it).
pub fn key_index_rebuilds() -> usize {
    REBUILDS.with(Cell::get)
}

impl Document {
    /// Run `f` on the key index of this very version of the document. The index of an earlier
    /// version is brought up to date by what changed since, so it stays exact across edits in
    /// place, undo, redo, replacement and rollback.
    fn with_key_index<R>(&self, f: impl FnOnce(&KeyIndex) -> R) -> R {
        // Only this crate's index code runs under the lock (never `f` of a caller that can come back).
        let mut slot = match self.key_cache.0.lock() {
            Ok(slot) => slot,
            // A panic left the index half updated: start it again.
            Err(poisoned) => {
                let mut slot = poisoned.into_inner();
                *slot = None;
                slot
            }
        };
        let fresh = match slot.as_mut() {
            Some(e) => !e.sync(&self.nodes),
            None => true,
        };
        if fresh {
            *slot = Some(Entry::build(&self.nodes));
        }
        match slot.as_ref() {
            Some(e) => f(&e.index),
            None => f(&KeyIndex::new()),
        }
    }

    /// Every layer with this key, ascending (more than one only while a command is still
    /// checking uniqueness).
    pub fn key_holders(&self, key: &str) -> Vec<NodeId> {
        let ids = self.with_key_index(|ix| ix.get(key).cloned().unwrap_or_default());
        ids.into_iter().filter(|id| self.node(*id).and_then(Node::key) == Some(key)).collect()
    }

    /// The layer with this key.
    pub fn node_by_key(&self, key: &str) -> Option<NodeId> {
        self.key_holders(key).first().copied()
    }

    /// Every key in the document, sorted.
    pub fn keys(&self) -> Vec<(String, NodeId)> {
        let mut v: Vec<_> = self.nodes().filter_map(|n| n.key().map(|k| (k.to_string(), n.id))).collect();
        v.sort();
        v
    }

    /// A free key near `key`: `key-2`, `key-3`, …
    pub fn free_key(&self, key: &str) -> String {
        (2..).map(|i| format!("{key}-{i}")).find(|k| self.node_by_key(k).is_none()).unwrap_or_else(|| key.to_string())
    }
}

#[cfg(test)]
mod tests {
    use crate::{Document, NodeKind};

    #[test]
    fn keys_are_found_listed_and_cleared() {
        let mut d = Document::new("k");
        let p = d.first_page().unwrap();
        let a = d.create(p, NodeKind::Rectangle, "A", 0.0, 0.0, 10.0, 10.0).unwrap();
        let b = d.create(p, NodeKind::Rectangle, "B", 0.0, 0.0, 10.0, 10.0).unwrap();
        d.get_mut(a).unwrap().set_key(Some("icon/folder"));
        d.get_mut(b).unwrap().set_key(Some("icon/file"));
        assert_eq!(d.node_by_key("icon/folder"), Some(a));
        assert_eq!(d.keys(), vec![("icon/file".to_string(), b), ("icon/folder".to_string(), a)]);
        assert_eq!(d.free_key("icon/file"), "icon/file-2");
        d.get_mut(a).unwrap().set_key(None);
        assert_eq!(d.node_by_key("icon/folder"), None);
        assert!(super::key_problem("").is_some() && super::key_problem(" x").is_some() && super::key_problem("a/b").is_none());
    }
}
