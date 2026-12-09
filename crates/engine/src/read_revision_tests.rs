//! An agent's read commands change nothing a panel shows, so they leave the document's revision
//! alone: the revision keys the auto-save debounce, the disk refresh and the panel caches.

use serde_json::json;

use crate::Session;
use crate::params::id_of;

fn session_with_rect() -> (Session, figcraft_doc::NodeId) {
    let mut s = Session::new();
    let id = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 60, "name": "Box"})).unwrap()["id"]).unwrap();
    (s, id)
}

#[test]
fn read_commands_leave_the_revision_alone() {
    let (mut s, id) = session_with_rect();
    let before = s.ds().unwrap().revision;
    for _ in 0..20 {
        s.execute("node.find", &json!({"name": "Box"})).unwrap();
        s.execute("node.get", &json!({"id": id})).unwrap();
    }
    assert_eq!(s.ds().unwrap().revision, before);
    // An edit still counts.
    s.execute("node.set", &json!({"id": id, "name": "Other"})).unwrap();
    assert!(s.ds().unwrap().revision > before);
}

#[test]
fn a_listed_read_command_exists_and_is_no_edit() {
    for id in crate::cmd::READ_ONLY {
        let spec = crate::cmd::find_command(id).unwrap_or_else(|| panic!("{id} is not a command"));
        assert!(!spec.history, "{id} is an undoable edit");
    }
}

#[test]
fn the_clipboard_snapshot_each_command_takes_shares_the_copied_layers() {
    let (mut s, id) = session_with_rect();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let snapshot = s.clipboard.clone();
    assert!(std::sync::Arc::ptr_eq(&snapshot.nodes, &s.clipboard.nodes), "no deep copy of the copied layers");
    assert!(std::sync::Arc::ptr_eq(&snapshot.images, &s.clipboard.images));
}
