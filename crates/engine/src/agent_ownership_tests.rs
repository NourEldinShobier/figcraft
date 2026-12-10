//! Several AI agents on one session: whose step an undo takes, who may close a file, and what a
//! call on a file another client closed says.

use serde_json::{Value, json};

use crate::Session;

const A: &str = "Claude #aaaa";
const B: &str = "Claude #bbbb";

/// A rectangle drawn by connection `who` (all of them are the client "Claude").
fn draw(s: &mut Session, who: Option<&str>) -> crate::Result<Value> {
    s.execute_as_in(who.map(|_| "Claude"), who, "shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10}))
}

fn saved_file(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("figcraft-ownership-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.figcraft")).to_string_lossy().to_string();
    let mut s = Session::new();
    s.execute("file.rename", &json!({"name": name})).unwrap();
    s.execute("file.save", &json!({"path": path})).unwrap();
    path
}

#[test]
fn an_agent_cannot_undo_a_step_another_connection_made() {
    let mut s = Session::new();
    draw(&mut s, Some(A)).unwrap();
    draw(&mut s, Some(B)).unwrap();
    let e = s.execute_as_in(Some("Claude"), Some(A), "edit.undo", &json!({})).unwrap_err().to_string();
    assert!(e.contains("another client") && e.contains(B), "{e}");
    let kept = s.undo_depth().0;
    // The user's own undo works, and then the agent reaches its own step.
    assert_eq!(s.execute("edit.undo", &json!({})).unwrap()["undone"], true);
    assert_eq!(s.undo_depth().0, kept - 1);
    assert_eq!(s.execute_as_in(Some("Claude"), Some(A), "edit.undo", &json!({})).unwrap()["undone"], true);
}

#[test]
fn an_agent_cannot_redo_a_step_another_connection_made() {
    let mut s = Session::new();
    draw(&mut s, Some(B)).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let e = s.execute_as_in(Some("Claude"), Some(A), "edit.redo", &json!({})).unwrap_err().to_string();
    assert!(e.contains(B), "{e}");
    assert_eq!(s.execute_as_in(Some("Claude"), Some(B), "edit.redo", &json!({})).unwrap()["redone"], true);
}

#[test]
fn a_revert_over_another_connections_step_moves_nothing() {
    let mut s = Session::new();
    draw(&mut s, Some(B)).unwrap();
    draw(&mut s, Some(A)).unwrap();
    let depth = s.undo_depth();
    let e = s.execute_as_in(Some("Claude"), Some(A), "history.revertTo", &json!({"index": 0})).unwrap_err().to_string();
    assert!(e.contains(B), "{e}");
    assert_eq!(s.undo_depth(), depth);
}

#[test]
fn an_agent_closes_the_files_it_opened_and_not_another_agents() {
    let path = saved_file("close-rules");
    let mut s = Session::new();
    let opened = s.execute_as_in(Some("Claude"), Some(A), "file.open", &json!({"path": path})).unwrap();
    let id = opened["id"].clone();
    // Another connection opening the same path gets the same tab, and cannot close it.
    assert_eq!(s.execute_as_in(Some("Claude"), Some(B), "file.open", &json!({"path": path})).unwrap()["id"], id);
    s.active = s.docs.iter().position(|d| d.uid == id.as_u64().unwrap()).unwrap();
    let e = s.execute_as_in(Some("Claude"), Some(B), "file.close", &json!({})).unwrap_err().to_string();
    assert!(e.contains(A), "the error names the owner: {e}");
    assert_eq!(s.docs.len(), 2);
    // The user's tab (never opened by an agent) is closed by an agent only while clean.
    s.active = 0;
    draw(&mut s, None).unwrap();
    let e = s.execute_as_in(Some("Claude"), Some(B), "file.close", &json!({"force": true})).unwrap_err().to_string();
    assert!(e.contains("unsaved"), "{e}");
    // The owner closes its own file.
    s.active = 1;
    s.execute_as_in(Some("Claude"), Some(A), "file.close", &json!({})).unwrap();
    assert_eq!(s.docs.len(), 1);
    let _ = std::fs::remove_dir_all(std::path::Path::new(&path).parent().unwrap());
}

#[test]
fn a_clean_unowned_file_may_be_closed_by_an_agent() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"name": "Mine"})).unwrap();
    assert!(s.docs[1].owner.is_none());
    s.execute_as_in(Some("Claude"), Some(A), "file.close", &json!({})).unwrap();
    assert_eq!(s.docs.len(), 1);
}

#[test]
fn if_idle_leaves_a_file_the_user_worked_on_open() {
    let mut s = Session::new();
    s.execute_as_in(Some("Claude"), Some(A), "file.new", &json!({"name": "Mine"})).unwrap();
    let id = json!(s.docs[1].uid);
    assert_eq!(s.docs[1].owner.as_deref(), Some("Claude #aaaa (agent)"));
    s.active = 1;
    // The person draws in it (unsaved changes): it stays.
    draw(&mut s, None).unwrap();
    let r = s.execute_as_in(Some("Claude"), Some(A), "file.close", &json!({"ifIdle": true})).unwrap();
    assert_eq!(r["closed"], false, "{r}");
    assert_eq!(s.docs.len(), 2);
    // An untouched one goes.
    s.execute_as_in(Some("Claude"), Some(A), "file.new", &json!({"name": "Scratch"})).unwrap();
    s.active = 2;
    let r = s.execute_as_in(Some("Claude"), Some(A), "file.close", &json!({"ifIdle": true})).unwrap();
    assert_eq!(r["closed"], true, "{r}");
    assert_eq!(s.docs.len(), 2);
    assert!(s.docs.iter().any(|d| d.uid == id.as_u64().unwrap()));
}

#[test]
fn a_call_on_a_file_another_client_closed_says_who() {
    let mut s = Session::new();
    s.execute_as_in(Some("Claude"), Some(A), "file.new", &json!({})).unwrap();
    let id = json!(s.docs[1].uid);
    s.active = 1;
    s.execute_as_in(Some("Claude"), Some(A), "file.close", &json!({})).unwrap();
    let e = s.document_uid(&id).unwrap_err().to_string();
    assert!(e.contains("closed by") && e.contains("Claude #aaaa"), "{e}");
    assert!(e.contains("another client"), "{e}");
    s.execute("file.new", &json!({})).unwrap();
    let mine = json!(s.docs.last().unwrap().uid);
    s.execute("file.close", &json!({})).unwrap();
    let e = s.document_uid(&mine).unwrap_err().to_string();
    assert!(e.contains("closed by the user"), "{e}");
}

#[test]
fn a_document_id_given_as_text_names_the_file_and_a_shared_name_is_ambiguous() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"name": "Twin"})).unwrap();
    s.execute("file.new", &json!({"name": "Twin"})).unwrap();
    let uid = s.docs[1].uid;
    assert_eq!(s.document_uid(&json!(uid.to_string())).unwrap(), uid);
    let e = s.document_uid(&json!("Twin")).unwrap_err().to_string();
    assert!(e.contains(&s.docs[1].uid.to_string()) && e.contains(&s.docs[2].uid.to_string()), "{e}");
    s.docs[2].doc_mut().name = "Solo".into();
    assert_eq!(s.document_uid(&json!("Solo")).unwrap(), s.docs[2].uid);
}

#[test]
fn doc_status_tells_untitled_from_saved_and_owned() {
    let path = saved_file("status-state");
    let mut s = Session::new();
    s.execute_as_in(Some("Claude"), Some(A), "file.open", &json!({"path": path})).unwrap();
    let rows = s.execute_as_in(Some("Claude"), Some(A), "doc.status", &json!({})).unwrap();
    let rows = rows.as_array().unwrap();
    assert_eq!((rows[0]["hasFile"].clone(), rows[0]["autoSave"].clone()), (json!(false), json!("untitled")));
    assert_eq!((rows[1]["hasFile"].clone(), rows[1]["saved"].clone(), rows[1]["autoSave"].clone()), (json!(true), json!(true), json!("ok")));
    assert_eq!(rows[1]["owner"], json!("Claude #aaaa (agent)"));
    assert!(rows[0].get("owner").is_none());
    let _ = std::fs::remove_dir_all(std::path::Path::new(&path).parent().unwrap());
}
