//! The layer-key index: exact across edits in place, undo, delete and reuse, and no rescans.

use figcraft_doc::key::key_index_rebuilds;
use figcraft_doc::{Document, NodeKind};
use serde_json::json;

use crate::Session;

fn make(s: &mut Session, key: &str) -> u64 {
    s.execute("node.create", &json!({"type": "rectangle", "width": 10, "height": 10, "key": key})).unwrap()["id"].as_u64().unwrap()
}

#[test]
fn a_key_is_found_after_undo_redo_delete_and_reuse() {
    let mut s = Session::new();
    let a = make(&mut s, "k");
    s.execute("edit.delete", &json!({"ids": [a]})).unwrap();
    assert!(s.execute("node.resolveKey", &json!({"key": "k"})).is_err());
    s.undo().unwrap();
    assert_eq!(s.execute("node.resolveKey", &json!({"key": "k"})).unwrap(), json!({"id": a}));
    s.redo().unwrap();
    assert!(s.execute("node.resolveKey", &json!({"key": "k"})).is_err());
    // The key is free again once its layer is gone.
    let b = make(&mut s, "k");
    assert_ne!(a, b);
    assert_eq!(s.execute("node.resolveKey", &json!({"key": "k"})).unwrap(), json!({"id": b}));
    let e = s.execute("node.create", &json!({"type": "rectangle", "key": "k"})).unwrap_err().to_string();
    assert!(e.contains("already used by layer") && e.contains("try `k-2`"), "{e}");
}

#[test]
fn keys_set_in_place_and_in_copies_of_a_document_are_seen() {
    let mut d = Document::new("k");
    let p = d.first_page().unwrap();
    let a = d.create(p, NodeKind::Rectangle, "A", 0.0, 0.0, 10.0, 10.0).unwrap();
    let b = d.create(p, NodeKind::Rectangle, "B", 0.0, 0.0, 10.0, 10.0).unwrap();
    d.get_mut(a).unwrap().set_key(Some("x"));
    assert_eq!(d.node_by_key("x"), Some(a));
    let before = d.clone();
    // Edits in place after a lookup.
    d.get_mut(a).unwrap().set_key(None);
    d.get_mut(b).unwrap().set_key(Some("x"));
    assert_eq!(d.node_by_key("x"), Some(b));
    // The earlier version still answers for itself, and a duplicate is reported.
    assert_eq!(before.node_by_key("x"), Some(a));
    d.get_mut(a).unwrap().set_key(Some("x"));
    assert_eq!(d.key_holders("x"), vec![a, b]);
}

#[test]
fn two_thousand_keyed_creates_do_not_rescan_the_document() {
    let mut s = Session::new();
    make(&mut s, "first");
    let before = key_index_rebuilds();
    for i in 0..2000 {
        make(&mut s, &format!("layer/{i}"));
    }
    let r = s.execute("node.upsert", &json!({"type": "rectangle", "key": "layer/new"})).unwrap();
    assert_eq!(r["created"], json!(true));
    assert!(s.execute("node.resolveKey", &json!({"key": "layer/1000"})).unwrap()["id"].as_u64().is_some());
    // A rescan per create would be 2000 or more; stray cache evictions may add a few.
    assert!(key_index_rebuilds() - before < 100, "{} rebuilds", key_index_rebuilds() - before);
}
