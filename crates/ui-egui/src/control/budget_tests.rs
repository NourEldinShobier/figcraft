//! A burst of agent commands runs over several frames once a frame's budget is spent, so the
//! person's input and painting apply between them; order and one reply per request are kept.

use std::sync::mpsc::{Receiver, channel};

use egui::RawInput;
use figcraft_engine::Session;
use serde_json::json;

use crate::control::{ControlReply, ControlRequest};
use crate::{FigApp, NoServices};

/// `n` state-only requests on one connection (one reply channel), ids 0..n.
fn burst(app: &mut FigApp, n: u64) -> Receiver<ControlReply> {
    let (reply, rx) = channel();
    for id in 0..n {
        let r = ControlRequest {
            roots: None,
            id: json!(id),
            method: "ui.focus".into(),
            params: json!({}),
            reply: reply.clone(),
            state: Default::default(),
        };
        app.control_queue.push(r);
    }
    rx
}

/// Draw one frame and return the ids answered during it.
fn frame(ctx: &egui::Context, app: &mut FigApp, rx: &Receiver<ControlReply>) -> Vec<u64> {
    app.before_input(ctx);
    let mut out = ctx.run_ui(RawInput::default(), |ui| app.ui(ui));
    out.textures_delta.clear();
    rx.try_iter().map(|r| r.id.as_u64().unwrap_or(u64::MAX)).collect()
}

#[test]
fn a_burst_over_the_budget_spreads_over_frames_in_order() {
    let ctx = egui::Context::default();
    let mut app = FigApp::new(Session::new(), Box::new(NoServices));
    // Every request exceeds a zero budget.
    app.control_budget = 0.0;
    let n = 5;
    let rx = burst(&mut app, n);
    let mut answered = Vec::new();
    let mut frames = 0;
    while (answered.len() as u64) < n && frames < 50 {
        let this = frame(&ctx, &mut app, &rx);
        assert!(!this.is_empty(), "at least one request runs per frame");
        assert!((this.len() as u64) < n, "the burst is not run in one frame");
        answered.extend(this);
        frames += 1;
    }
    assert_eq!(answered, (0..n).collect::<Vec<_>>(), "every request answered once, in order");
    assert!(app.control_queue.is_empty());
}

#[test]
fn a_burst_within_the_budget_runs_in_one_frame() {
    let ctx = egui::Context::default();
    let mut app = FigApp::new(Session::new(), Box::new(NoServices));
    // A frozen clock: no request spends any of the budget.
    app.clock.set_test_now(Some(1.0));
    let rx = burst(&mut app, 5);
    assert_eq!(frame(&ctx, &mut app, &rx), (0..5).collect::<Vec<_>>());
}
