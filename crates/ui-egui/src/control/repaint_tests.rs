//! A burst of agent commands asks for one repaint, not one per command, and a read or an edit of a
//! tab that is not in front does not make the front tab repaint at once.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};

use figcraft_engine::Session;
use serde_json::{Value, json};

use crate::control::{ControlReply, ControlRequest};
use crate::{FigApp, NoServices};

/// Two files open: "Back" behind "Front", which is in front; the app, a context that counts the
/// repaints asked for at once, and Back's id.
fn setup() -> (FigApp, egui::Context, Arc<AtomicUsize>, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"name": "Front"})).unwrap();
    s.docs[0].doc_mut().name = "Back".into();
    let back = s.docs[0].uid;
    let ctx = egui::Context::default();
    let now = Arc::new(AtomicUsize::new(0));
    let n = now.clone();
    ctx.set_request_repaint_callback(move |info| {
        if info.delay.is_zero() {
            n.fetch_add(1, Ordering::SeqCst);
        }
    });
    (FigApp::new(s, Box::new(NoServices)), ctx, now, back)
}

/// Queue `n` copies of `command` (on document `document` when given) and route them in one frame.
fn run(app: &mut FigApp, ctx: &egui::Context, n: usize, command: &str, params: Value, document: Option<u64>) -> Receiver<ControlReply> {
    app.clock.set_test_now(Some(1.0));
    let (reply, rx) = channel();
    for id in 0..n {
        let mut p = json!({"command": command, "params": params});
        if let Some(d) = document {
            p["document"] = json!(d);
        }
        app.control_queue.push(ControlRequest {
            roots: None,
            id: json!(id),
            method: "engine.execute".into(),
            params: p,
            reply: reply.clone(),
            state: Default::default(),
        });
    }
    super::admit_queued(app, ctx, egui::ViewportId::ROOT, 1.0);
    rx
}

#[test]
fn a_burst_of_edits_asks_for_one_repaint() {
    let (mut app, ctx, now, _) = setup();
    let rx = run(&mut app, &ctx, 10, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 10}), None);
    assert_eq!(rx.try_iter().filter(|r| r.result.is_ok()).count(), 10, "every edit answered");
    assert_eq!(now.load(Ordering::SeqCst), 1);
}

#[test]
fn reads_and_edits_of_a_back_tab_leave_the_front_tab_unpainted() {
    let (mut app, ctx, now, back) = setup();
    let rx = run(&mut app, &ctx, 10, "node.find", json!({"name": "x"}), None);
    assert_eq!(rx.try_iter().filter(|r| r.result.is_ok()).count(), 10);
    assert_eq!(now.load(Ordering::SeqCst), 0, "reads change nothing on screen");
    let rx = run(&mut app, &ctx, 10, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 10}), Some(back));
    assert_eq!(rx.try_iter().filter(|r| r.result.is_ok()).count(), 10);
    assert_eq!(now.load(Ordering::SeqCst), 0, "a back tab's edit waits for the next scheduled paint");
}
