//! `ui.open {queued: true}`, File > Open and the recent files open behind the progress card, one
//! card for a batch; plain `ui.open` still answers once the file is open.

use figcraft_engine::Session;
use serde_json::{Value, json};

use crate::layers_drag_tests::Ui;

fn handle(u: &mut Ui, method: &str, p: Value) -> Result<Value, String> {
    super::handle(&mut u.app, &u.ctx, method, &p)
}

/// Three saved files in a folder of their own, and the folder.
fn saved_files(name: &str) -> (Vec<String>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("figcraft-queued-open-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let paths = ["One.figcraft", "Two.figcraft", "Three.figcraft"]
        .map(|file| {
            let path = dir.join(file).to_string_lossy().into_owned();
            Session::new().execute("file.save", &json!({"path": path})).unwrap();
            path
        })
        .to_vec();
    (paths, dir)
}

fn frames_until_opened(u: &mut Ui) {
    for _ in 0..3 {
        u.frame(vec![]);
    }
    u.settle_opens();
}

#[test]
fn queued_opens_wait_behind_one_card_then_open_in_order() {
    let (paths, dir) = saved_files("batch");
    let mut u = Ui::new(Session::new());
    u.app.ui.home = true;
    for path in &paths {
        assert_eq!(handle(&mut u, "ui.open", json!({"path": path, "queued": true})), Ok(json!({"queued": true})));
    }
    assert_eq!(u.app.session.docs.len(), 1, "nothing is opened inside the request");
    assert_eq!(u.app.ui.pending_opens.len(), 3, "one card lists all three");
    frames_until_opened(&mut u);
    assert!(u.app.ui.pending_opens.is_empty());
    assert_eq!(u.app.session.docs.len(), 4);
    let front = u.app.session.ds().unwrap().path.clone();
    assert_eq!(front.as_deref(), paths.last().map(String::as_str), "the last file is the one in front");
    assert!(!u.app.ui.home);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_plain_ui_open_still_answers_once_the_file_is_open() {
    let (paths, dir) = saved_files("plain");
    let mut u = Ui::new(Session::new());
    assert_eq!(handle(&mut u, "ui.open", json!({"path": paths[0]})), Ok(json!({"opened": true})));
    assert_eq!(u.app.session.docs.len(), 2);
    assert!(u.app.ui.pending_opens.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_recent_file_opens_behind_the_card_and_closes_the_home_screen() {
    let (paths, dir) = saved_files("recent");
    let mut u = Ui::new(Session::new());
    u.app.ui.home = true;
    crate::pending_open::queue_open(&mut u.app, "file.openRecent", json!({"path": paths[1]}));
    assert_eq!(u.app.session.docs.len(), 1);
    frames_until_opened(&mut u);
    assert_eq!(u.app.session.ds().unwrap().path.as_deref(), Some(paths[1].as_str()));
    assert!(!u.app.ui.home);
    let _ = std::fs::remove_dir_all(dir);
}
