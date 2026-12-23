//! An agent never discards the user's unsaved edits, and a reload keeps who owns a tab.

use super::*;

fn dirty_tab(name: &str, user_touched: bool) -> (Session, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("figcraft-agent-guard-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("design.figcraft").to_string_lossy().into_owned();
    Session::new().execute("file.save", &json!({"path": path})).unwrap();
    let mut s = Session::empty();
    s.execute("file.open", &json!({"path": path})).unwrap();
    s.doc_mut().unwrap().add_page("Edited");
    s.docs[0].user_touched = user_touched;
    (s, dir)
}

#[test]
fn an_agent_cannot_revert_or_force_close_the_users_unsaved_edits() {
    let (mut s, dir) = dirty_tab("revert-refused", true);
    assert!(s.execute_as(Some("agent"), "file.revert", &json!({})).is_err());
    assert!(s.execute_as(Some("agent"), "file.close", &json!({"force": true})).is_err());
    assert!(s.docs[0].is_dirty(), "the edits are still there");
    // The user may.
    s.execute("file.revert", &json!({})).unwrap();
    assert!(!s.docs[0].is_dirty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_revert_keeps_the_owner_and_the_user_touched_mark() {
    let (mut s, dir) = dirty_tab("revert-keeps", true);
    s.docs[0].owner = Some("agent".into());
    s.execute("file.revert", &json!({})).unwrap();
    assert_eq!(s.docs[0].owner.as_deref(), Some("agent"));
    assert!(s.docs[0].user_touched);
    let _ = std::fs::remove_dir_all(&dir);
}
