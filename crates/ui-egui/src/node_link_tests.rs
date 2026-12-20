//! A layer link from outside that names a file that is not open: classified, asked about, and only
//! after the answer opened (on a worker) and followed to the layer.

use figcraft_doc::NodeId;
use figcraft_engine::Session;
use serde_json::json;

use crate::layers_drag_tests::Ui;
use crate::node_link::{Request, Verdict, classify};

struct Dir(std::path::PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("figcraft-node-link-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A saved file with one rectangle; its path and the rectangle's id.
fn saved(dir: &Dir) -> (String, NodeId) {
    let mut s = Session::new();
    let r = s.execute("shape.rectangle", &json!({"x": 5000, "y": 4000, "width": 100, "height": 100, "name": "Target"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let path = dir.0.join("linked.figcraft").to_string_lossy().into_owned();
    s.execute("file.save", &json!({"path": path})).unwrap();
    (path, id)
}

#[test]
fn classify_asks_only_for_a_local_existing_figcraft_file_that_is_not_open() {
    let dir = Dir::new();
    let (path, id) = saved(&dir);
    let s = Session::new();
    assert_eq!(classify(&s, "hello"), Verdict::NotALink);
    assert_eq!(classify(&s, &id.link()), Verdict::Go, "no file named");
    match classify(&s, &id.link_in_file(&path)) {
        Verdict::Ask(Request { path: p, .. }) => assert!(p.ends_with("linked.figcraft") && !p.starts_with(r"\\")),
        other => panic!("{other:?}"),
    }
    let missing = dir.0.join("gone.figcraft").to_string_lossy().into_owned();
    for f in [missing.as_str(), "\\\\host\\share\\x.figcraft", "//host/share/x.figcraft", &path.replace(".figcraft", ".txt")] {
        assert!(matches!(classify(&s, &id.link_in_file(f)), Verdict::Refuse(_)), "{f}");
    }
}

#[test]
fn an_external_link_asks_and_cancel_opens_nothing() {
    let dir = Dir::new();
    let (path, id) = saved(&dir);
    let mut u = Ui::new(Session::new());
    let before = u.app.session.docs.len();
    crate::live::open_invite(&mut u.app, &id.link_in_file(&path));
    assert!(u.app.ui.node_link.confirm.is_some());
    for _ in 0..3 {
        u.frame(vec![]);
    }
    assert_eq!(u.app.session.docs.len(), before, "nothing opens before the answer");
    u.frame(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
    u.settle_opens();
    assert!(u.app.ui.node_link.confirm.is_none());
    assert_eq!(u.app.session.docs.len(), before, "Cancel opens nothing");
}

#[test]
fn a_confirmed_link_opens_the_file_and_goes_to_the_layer() {
    let dir = Dir::new();
    let (path, id) = saved(&dir);
    let mut u = Ui::new(Session::new());
    let before = u.app.session.docs.len();
    let req = Request { link: id.link_in_file(&path), path: path.clone() };
    crate::pending_open::open_in_background(&mut u.app, &req.path);
    u.app.ui.node_link.jump = Some(req);
    u.settle_opens();
    u.frame(vec![]);
    assert_eq!(u.app.session.docs.len(), before + 1);
    assert_eq!(u.app.session.selection(), vec![id]);
    assert!(u.app.ui.node_link.jump.is_none());
}
