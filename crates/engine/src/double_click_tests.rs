//! Double-clicks as a mouse sends them (press, release, press, double-click, with a pixel or two
//! of hand movement between) into a group's text, and the drag threshold that keeps such clicks
//! from moving or resizing what they land on.

use serde_json::{Value, json};

use crate::Session;
use crate::params::id_of;
use crate::tools::{PointerEvent, PointerKind};
use figcraft_doc::NodeId;

fn ex(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

/// A frame holding a group of a rectangle and a text layer at (60, 60); returns (group, text).
fn scene(s: &mut Session) -> (NodeId, NodeId) {
    // The text is measured with a font: without craft-fonts that is a system one, scanned here
    // rather than by whichever test happens to run first (#333).
    figcraft_text::scan_system_fonts();
    let f = id_of(&ex(s, "frame.create", json!({"x": 0, "y": 0, "width": 400, "height": 300}))["id"]).unwrap();
    let r = id_of(&ex(s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 200, "height": 60, "parent": f}))["id"]).unwrap();
    let t = id_of(&ex(s, "text.create", json!({"text": "Hi there", "x": 60, "y": 60, "parent": f, "props": {"fontSize": 16}}))["id"]).unwrap();
    let g = id_of(&ex(s, "object.group", json!({"ids": [r, t]}))["id"]).unwrap();
    ex(s, "select.none", json!({}));
    (g, t)
}

fn send(s: &mut Session, kind: PointerKind, x: f64, y: f64, zoom: f64) {
    s.pointer(&PointerEvent::at(kind, x, y, zoom)).unwrap();
}

/// A click at (x, y) whose release is `jitter` away.
fn click(s: &mut Session, x: f64, y: f64, jitter: f64, zoom: f64) {
    send(s, PointerKind::Down, x, y, zoom);
    send(s, PointerKind::Move, x + jitter, y, zoom);
    send(s, PointerKind::Up, x + jitter, y, zoom);
}

/// What the canvas sends for a double-click: a click, a second press, the double-click (no
/// release), then the pointer hovering on.
fn double_click(s: &mut Session, x: f64, y: f64, jitter: f64, zoom: f64) {
    click(s, x, y, jitter, zoom);
    send(s, PointerKind::Down, x, y, zoom);
    send(s, PointerKind::Move, x + jitter, y, zoom);
    send(s, PointerKind::DoubleClick, x + jitter, y, zoom);
    send(s, PointerKind::Move, x + jitter + 1.0, y, zoom);
}

fn editing(s: &Session) -> Option<NodeId> {
    s.ds().unwrap().text_edit.as_ref().map(|t| t.id)
}

fn origin(s: &Session, id: NodeId) -> (f64, f64, f64, f64) {
    let b = s.doc().unwrap().world_bounds(id).unwrap();
    (b.x0, b.y0, b.width(), b.height())
}

#[test]
fn double_clicks_reach_and_edit_text_in_a_group_wherever_they_land() {
    // The middle of the text (a move would start there), near its edges (a resize would) and
    // with the hand moving a pixel or two between press and release.
    for (x, y) in [(100.0, 70.0), (100.0, 61.0), (100.0, 78.0), (61.0, 70.0), (80.0, 70.0)] {
        for jitter in [0.0, 1.0, 2.0] {
            let mut s = Session::new();
            let (g, t) = scene(&mut s);
            let before = origin(&s, t);
            click(&mut s, x, y, jitter, 1.0);
            assert_eq!(s.selection(), vec![g], "a click picks the group ({x}, {y}, {jitter})");
            double_click(&mut s, x, y, jitter, 1.0);
            assert_eq!(s.selection(), vec![t], "a double-click picks the text ({x}, {y}, {jitter})");
            assert_eq!(editing(&s), None);
            double_click(&mut s, x, y, jitter, 1.0);
            assert_eq!(editing(&s), Some(t), "the next one edits it ({x}, {y}, {jitter})");
            assert_eq!(origin(&s, t), before, "and nothing was dragged ({x}, {y}, {jitter})");
        }
    }
}

#[test]
fn editing_text_keeps_other_document_changes_since_open() {
    let mut s = Session::new();
    let first = id_of(&ex(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 40}))["id"]).unwrap();
    let deleted = id_of(&ex(&mut s, "shape.rectangle", json!({"x": 120, "y": 20, "width": 80, "height": 40}))["id"]).unwrap();
    let text = id_of(&ex(&mut s, "text.create", json!({"text": "A", "x": 20, "y": 100}))["id"]).unwrap();
    ex(&mut s, "node.set", json!({"ids": [first], "props": {"x": 650}}));
    ex(&mut s, "edit.delete", json!({"ids": [deleted]}));

    let bounds = s.doc().unwrap().world_bounds(text).unwrap();
    double_click(&mut s, bounds.center().x, bounds.center().y, 0.0, 1.0);
    assert_eq!(editing(&s), Some(text));
    crate::textedit::insert(&mut s, "B").unwrap();
    crate::textedit::end(&mut s).unwrap();

    assert_eq!(s.doc().unwrap().world_bounds(first).unwrap().x0, 650.0);
    assert!(!s.doc().unwrap().contains(deleted));
    assert_eq!(s.doc().unwrap().node(text).unwrap().kind.text().unwrap().characters, "B");
}

#[test]
fn a_press_drags_only_past_the_threshold_in_screen_pixels() {
    for (zoom, by, moves) in [(1.0, 2.0, false), (1.0, 4.0, true), (4.0, 0.5, false), (4.0, 1.0, true), (0.25, 8.0, false), (0.25, 16.0, true)] {
        let mut s = Session::new();
        let r = id_of(&ex(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200}))["id"]).unwrap();
        ex(&mut s, "view.snapPixel", json!({"on": false}));
        // A move from the middle.
        send(&mut s, PointerKind::Down, 100.0, 100.0, zoom);
        send(&mut s, PointerKind::Move, 100.0 + by, 100.0, zoom);
        send(&mut s, PointerKind::Up, 100.0 + by, 100.0, zoom);
        assert_eq!(origin(&s, r).0 != 0.0, moves, "move by {by} at {zoom}");
        // Past the threshold the layer follows the pointer from where it was pressed, and coming
        // back near the start keeps following.
        send(&mut s, PointerKind::Down, 100.0, 100.0, zoom);
        send(&mut s, PointerKind::Move, 100.0 + 40.0 / zoom, 100.0, zoom);
        send(&mut s, PointerKind::Move, 100.0 + 1.0 / zoom, 100.0, zoom);
        let x = origin(&s, r).0;
        send(&mut s, PointerKind::Up, 100.0 + 1.0 / zoom, 100.0, zoom);
        s.undo().unwrap();
        assert!(x != 0.0 || !moves, "back near the start still follows at {zoom}");
    }
    // A resize from the right edge.
    for (by, resizes) in [(2.0, false), (4.0, true)] {
        let mut s = Session::new();
        let r = id_of(&ex(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200}))["id"]).unwrap();
        send(&mut s, PointerKind::Down, 200.0, 100.0, 1.0);
        send(&mut s, PointerKind::Move, 200.0 + by, 100.0, 1.0);
        send(&mut s, PointerKind::Up, 200.0 + by, 100.0, 1.0);
        assert_eq!(origin(&s, r).2 != 200.0, resizes, "resize by {by}");
    }
}

/// A double-click with Alt held throughout, as the canvas sends it.
fn alt_double_click(s: &mut Session, x: f64, y: f64, zoom: f64) {
    for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::DoubleClick] {
        let mut ev = PointerEvent::at(kind, x, y, zoom);
        ev.alt = true;
        s.pointer(&ev).unwrap();
    }
}

/// "Tip: Double-click the vertical or horizontal edge of an auto layout object's bounding box to
/// set it to Hug contents." and "Hold ⌥ Option or Alt and double-click the vertical or horizontal
/// edge of an auto layout object's bounding box to set it to Fill container." (Guide to auto
/// layout): a vertical edge sizes the width, a horizontal one the height; a layer auto layout
/// doesn't size keeps the double-click's old meaning.
#[test]
fn a_double_click_on_an_auto_layout_edge_hugs_and_with_alt_fills() {
    use figcraft_doc::Sizing;
    let mut s = Session::new();
    let f = id_of(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 400, "height": 100}))["id"]).unwrap();
    ex(&mut s, "node.set", json!({"id": f, "props": {"layout": "horizontal", "padding": 0, "gap": 0}}));
    let c =
        id_of(&ex(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 40, "parent": f, "props": {"fill": "#FF0000"}}))["id"])
            .unwrap();
    let sizing = |s: &Session, id: NodeId| {
        let cl = &s.doc().unwrap().node(id).unwrap().child_layout;
        (cl.sizing_h, cl.sizing_v)
    };
    let size = |s: &Session, id: NodeId| {
        let n = s.doc().unwrap().node(id).unwrap();
        (n.width, n.height)
    };
    ex(&mut s, "select.set", json!({"ids": [f]}));
    assert_eq!((sizing(&s, f), size(&s, f)), ((Sizing::Fixed, Sizing::Fixed), (400.0, 100.0)));
    // The frame's right edge: Hug contents horizontally, and the frame shrinks onto its child.
    double_click(&mut s, 400.0, 50.0, 0.0, 1.0);
    assert_eq!(sizing(&s, f), (Sizing::Hug, Sizing::Fixed));
    assert_eq!(size(&s, f), (100.0, 100.0));
    assert_eq!(s.selection(), [f], "still selected, not entered");
    s.undo().unwrap();
    assert_eq!((sizing(&s, f), size(&s, f)), ((Sizing::Fixed, Sizing::Fixed), (400.0, 100.0)), "one undo step");
    // Its bottom edge: Hug contents vertically.
    double_click(&mut s, 200.0, 100.0, 0.0, 1.0);
    assert_eq!(sizing(&s, f), (Sizing::Fixed, Sizing::Hug));
    assert_eq!(size(&s, f), (400.0, 40.0));
    // Alt on the child's right edge: Fill container horizontally, and the child takes the width.
    ex(&mut s, "select.set", json!({"ids": [c]}));
    alt_double_click(&mut s, 100.0, 20.0, 1.0);
    assert_eq!(sizing(&s, c), (Sizing::Fill, Sizing::Fixed));
    assert_eq!(size(&s, c), (400.0, 40.0));
    // Without Alt the child, no auto layout frame itself, keeps the old meaning (a frame's
    // double-click: nothing to enter here), and a plain rectangle's edge still edits its points.
    double_click(&mut s, 400.0, 20.0, 0.0, 1.0);
    assert_eq!(sizing(&s, c), (Sizing::Fill, Sizing::Fixed));
    // A text child of the frame: Alt+double-click on its edge sets Fill like any child's, and a
    // plain double-click on its edge still enters the text.
    let x = id_of(&ex(&mut s, "text.create", json!({"text": "Hi", "x": 0, "y": 0, "parent": f, "props": {"fontSize": 16}}))["id"]).unwrap();
    ex(&mut s, "node.set", json!({"id": x, "props": {"textAutoResize": "none", "width": 60, "height": 20}}));
    ex(&mut s, "select.set", json!({"ids": [x]}));
    let b = s.doc().unwrap().world_bounds(x).unwrap();
    alt_double_click(&mut s, b.x1, (b.y0 + b.y1) / 2.0, 1.0);
    assert_eq!(sizing(&s, x), (Sizing::Fill, Sizing::Fixed), "a text child fills too");
    let b = s.doc().unwrap().world_bounds(x).unwrap();
    // On the edge handle, a pixel in (the hit test's reach): the text, not the frame edge it shares.
    double_click(&mut s, b.x1 - 1.0, (b.y0 + b.y1) / 2.0, 0.0, 1.0);
    assert!(s.ds().unwrap().text_edit.as_ref().is_some_and(|te| te.id == x), "a text's edge still enters it without Alt");
    assert_eq!(sizing(&s, x), (Sizing::Fill, Sizing::Fixed));
    crate::textedit::end(&mut s).unwrap();
    let r = id_of(&ex(&mut s, "shape.rectangle", json!({"x": 0, "y": 300, "width": 100, "height": 100}))["id"]).unwrap();
    ex(&mut s, "select.set", json!({"ids": [r]}));
    double_click(&mut s, 99.0, 350.0, 0.0, 1.0);
    assert_eq!(sizing(&s, r), (Sizing::Fixed, Sizing::Fixed));
    assert!(s.ds().unwrap().vector_edit.is_some(), "a shape's double-click still edits its points");
}

fn rect_in(s: &mut Session, x: f64, parent: Option<NodeId>) -> NodeId {
    let mut p = json!({"x": x, "y": 10, "width": 30, "height": 30});
    if let Some(f) = parent {
        p["parent"] = json!(f);
    }
    id_of(&ex(s, "shape.rectangle", p)["id"]).unwrap()
}

fn group_of(s: &mut Session, ids: &[NodeId]) -> NodeId {
    id_of(&ex(s, "object.group", json!({"ids": ids}))["id"]).unwrap()
}

fn depth(s: &Session, id: NodeId) -> usize {
    s.doc().unwrap().ancestors(id).len()
}

/// Click at (x, y), then double-click there until the selection stops changing: each step must
/// select a layer deeper than the last, ending on the layer of depth `leaf_depth`; Ctrl/Cmd+click
/// lands there directly.
fn drills_to_the_leaf(s: &mut Session, what: &str, (x, y): (f64, f64), leaf_depth: usize) {
    ex(s, "select.none", json!({}));
    click(s, x, y, 0.0, 1.0);
    let mut sel = s.selection();
    assert_eq!(sel.len(), 1, "a click selects one layer");
    let mut d = depth(s, sel[0]);
    assert!(d < leaf_depth, "a click does not pick the leaf");
    for _ in 0..6 {
        double_click(s, x, y, 0.0, 1.0);
        let now = s.selection();
        if now == sel {
            break;
        }
        assert_eq!(now.len(), 1);
        assert!(depth(s, now[0]) > d, "each double-click goes deeper");
        sel = now;
        d = depth(s, sel[0]);
    }
    assert_eq!(d, leaf_depth, "double-clicks reach the leaf ({what})");
    ex(s, "select.none", json!({}));
    let mut ev = PointerEvent::at(PointerKind::Down, x, y, 1.0);
    ev.cmd = true;
    s.pointer(&ev).unwrap();
    ev.kind = PointerKind::Up;
    s.pointer(&ev).unwrap();
    let picked = s.selection();
    assert_eq!(picked.len(), 1);
    assert_eq!(depth(s, picked[0]), leaf_depth, "Ctrl/Cmd+click picks the leaf");
}

#[test]
fn double_clicks_go_one_level_deeper_each_time_in_nested_groups() {
    // (a) page > group > group > rect
    let mut s = Session::new();
    let (r1, r2, r3) = (rect_in(&mut s, 10.0, None), rect_in(&mut s, 50.0, None), rect_in(&mut s, 90.0, None));
    let g1 = group_of(&mut s, &[r1, r2]);
    group_of(&mut s, &[g1, r3]);
    let d = depth(&s, r1);
    drills_to_the_leaf(&mut s, "a", (20.0, 20.0), d);

    // (b) page > frame > group > group > rect
    let mut s = Session::new();
    let f = id_of(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 400, "height": 300}))["id"]).unwrap();
    let (r1, r2, r3) = (rect_in(&mut s, 10.0, Some(f)), rect_in(&mut s, 50.0, Some(f)), rect_in(&mut s, 90.0, Some(f)));
    let g1 = group_of(&mut s, &[r1, r2]);
    group_of(&mut s, &[g1, r3]);
    let d = depth(&s, r1);
    drills_to_the_leaf(&mut s, "b", (20.0, 20.0), d);

    // (c) page > frame > frame > group > rect
    let mut s = Session::new();
    let f = id_of(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 400, "height": 300}))["id"]).unwrap();
    let n = id_of(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 200, "height": 200, "parent": f}))["id"]).unwrap();
    let (r1, r2) = (rect_in(&mut s, 10.0, Some(n)), rect_in(&mut s, 50.0, Some(n)));
    group_of(&mut s, &[r1, r2]);
    let d = depth(&s, r1);
    drills_to_the_leaf(&mut s, "c", (20.0, 20.0), d);

    // (d) an instance of a component whose main has nested groups
    let mut s = Session::new();
    let (r1, r2, r3) = (rect_in(&mut s, 10.0, None), rect_in(&mut s, 50.0, None), rect_in(&mut s, 90.0, None));
    let g1 = group_of(&mut s, &[r1, r2]);
    let g2 = group_of(&mut s, &[g1, r3]);
    let main = id_of(&ex(&mut s, "component.create", json!({"ids": [g2]}))["id"]).unwrap();
    let inst = id_of(&ex(&mut s, "instance.create", json!({"component": main, "x": 300, "y": 0}))["id"]).unwrap();
    // The instance's copy of the first rectangle: three levels under the instance.
    // The instance's copy of the first rectangle: the bottom of its first-child chain.
    let mut leaf = inst;
    while let Some(c) = s.doc().unwrap().node(leaf).unwrap().children.first().copied() {
        leaf = c;
    }
    let leaf_depth = depth(&s, leaf);
    assert!(leaf_depth >= depth(&s, inst) + 2, "the instance keeps the main's nested groups");
    drills_to_the_leaf(&mut s, "d", (310.0, 20.0), leaf_depth);
}

/// As an HTML import lays a page out: a board holding a window frame whose parts (title bar,
/// sidebar, footer) are each an unfilled frame the window's full size, stacked at its origin, with
/// small visible layers inside. A double-click on a part's visible layer enters that part, then
/// the layer; the parts stacked above it draw nothing there and don't take the click.
#[test]
fn double_clicks_enter_the_overlay_frame_that_draws_under_the_pointer() {
    let mut s = Session::new();
    let board = id_of(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 400, "height": 300}))["id"]).unwrap();
    let window = id_of(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 400, "height": 300, "parent": board}))["id"]).unwrap();
    let mut parts = Vec::new();
    for x in [10.0, 150.0, 290.0] {
        let part = id_of(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 400, "height": 300, "parent": window}))["id"]).unwrap();
        ex(&mut s, "node.set", json!({"id": part, "props": {"fills": [], "clip": false}}));
        parts.push((part, rect_in(&mut s, x, Some(part))));
    }
    // Each part (bottom, middle, top of the stack): its rectangle's middle.
    for (i, (part, rect)) in parts.iter().copied().enumerate() {
        let b = s.doc().unwrap().world_bounds(rect).unwrap();
        let (x, y) = (b.center().x, b.center().y);
        ex(&mut s, "select.none", json!({}));
        click(&mut s, x, y, 0.0, 1.0);
        assert_eq!(s.selection(), vec![window], "a click picks the board's child (part {i})");
        double_click(&mut s, x, y, 0.0, 1.0);
        assert_eq!(s.selection(), vec![part], "a double-click enters the part that draws here (part {i})");
        double_click(&mut s, x, y, 0.0, 1.0);
        assert_eq!(s.selection(), vec![rect], "the next one reaches its rectangle (part {i})");
    }
}

/// An unfilled frame `w` by `h` at (`x`, 0) in `parent`, which doesn't clip.
fn unfilled(s: &mut Session, parent: NodeId, x: f64, w: f64, h: f64) -> NodeId {
    let f = id_of(&ex(s, "frame.create", json!({"x": x, "y": 0, "width": w, "height": h, "parent": parent}))["id"]).unwrap();
    ex(s, "node.set", json!({"id": f, "props": {"fills": [], "clip": false}}));
    f
}

fn board(s: &mut Session) -> NodeId {
    id_of(&ex(s, "frame.create", json!({"x": 0, "y": 0, "width": 400, "height": 300}))["id"]).unwrap()
}

/// A click on a layer drawn in a stacked overlay picks that overlay, with the overlays stacked
/// above it giving way whatever wraps them, while a plain layer stays covered by an empty box
/// above it, and so does what it covers in turn.
#[test]
fn a_click_through_stacked_overlays_picks_what_is_drawn_on_top() {
    let center = |s: &Session, id: NodeId| s.doc().unwrap().world_bounds(id).unwrap().center();
    let pick = |s: &mut Session, id: NodeId| {
        let c = center(s, id);
        ex(s, "select.none", json!({}));
        click(s, c.x, c.y, 0.0, 1.0);
        s.selection()
    };
    // A plain rectangle in the top overlay, under that overlay's own empty full-size frame, hides
    // the lower overlay's rectangle at the same spot.
    let mut s = Session::new();
    let b = board(&mut s);
    let lower = unfilled(&mut s, b, 0.0, 400.0, 300.0);
    let hidden = rect_in(&mut s, 60.0, Some(lower));
    let top = unfilled(&mut s, b, 0.0, 400.0, 300.0);
    rect_in(&mut s, 60.0, Some(top));
    unfilled(&mut s, top, 0.0, 400.0, 300.0);
    assert_eq!(pick(&mut s, hidden), vec![top], "the layer drawn over the lower overlay's covers it");
    // An overlay in a group shows through an empty overlay above it.
    let mut s = Session::new();
    let b = board(&mut s);
    let wrapped = unfilled(&mut s, b, 0.0, 400.0, 300.0);
    let r = rect_in(&mut s, 60.0, Some(wrapped));
    let g = group_of(&mut s, &[wrapped]);
    unfilled(&mut s, b, 0.0, 400.0, 300.0);
    assert_eq!(pick(&mut s, r), vec![g], "the grouped overlay's layer is picked");
    // A smaller unfilled frame under a full-size unfilled one (device chrome over a body) is
    // covered by its box, as a plain layer is.
    let mut s = Session::new();
    let b = board(&mut s);
    let body = unfilled(&mut s, b, 20.0, 200.0, 100.0);
    let content = rect_in(&mut s, 60.0, Some(body));
    let chrome = unfilled(&mut s, b, 0.0, 400.0, 300.0);
    rect_in(&mut s, 300.0, Some(chrome));
    assert_eq!(pick(&mut s, content), vec![chrome], "the chrome's box covers the body");
}

/// With the top overlay selected, a click on a lower overlay's layer selects that overlay, as the
/// hover shows: the selected overlay's empty box doesn't keep the press.
#[test]
fn a_click_on_a_lower_overlay_leaves_the_selected_top_overlay() {
    let mut s = Session::new();
    let b = board(&mut s);
    let parts: Vec<(NodeId, NodeId)> = [10.0, 150.0]
        .into_iter()
        .map(|x| {
            let part = unfilled(&mut s, b, 0.0, 400.0, 300.0);
            (part, rect_in(&mut s, x, Some(part)))
        })
        .collect();
    let (lower, r) = parts[0];
    ex(&mut s, "select.set", json!({"ids": [parts[1].0]}));
    let c = s.doc().unwrap().world_bounds(r).unwrap().center();
    s.pointer(&PointerEvent::at(PointerKind::Hover, c.x, c.y, 1.0)).unwrap();
    assert_eq!(s.ds().unwrap().hover, Some(lower), "the hover shows the lower overlay");
    click(&mut s, c.x, c.y, 0.0, 1.0);
    assert_eq!(s.selection(), vec![lower], "and a click selects it");
}

fn drag(s: &mut Session, (x, y): (f64, f64)) {
    send(s, PointerKind::Down, x, y, 1.0);
    send(s, PointerKind::Move, x + 20.0, y + 20.0, 1.0);
    send(s, PointerKind::Up, x + 20.0, y + 20.0, 1.0);
}

/// Unfilled cards that aren't stacked overlays keep the press for the selection: in the gap
/// between two selected ones, a drag moves them, not the frame under the pointer.
#[test]
fn a_press_between_selected_unfilled_cards_drags_them() {
    let left = |s: &Session, id: NodeId| origin(s, id).0;
    let mut s = Session::new();
    let b = board(&mut s);
    let p = id_of(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 400, "height": 300, "parent": b}))["id"]).unwrap();
    let cards: Vec<NodeId> = [20.0, 200.0]
        .into_iter()
        .map(|x| {
            let c = unfilled(&mut s, p, x, 100.0, 100.0);
            rect_in(&mut s, 10.0, Some(c));
            c
        })
        .collect();
    ex(&mut s, "select.set", json!({"ids": cards}));
    let (card0, p0) = (left(&s, cards[0]), left(&s, p));
    drag(&mut s, (160.0, 50.0));
    assert!(left(&s, cards[0]) > card0, "the selected cards move");
    assert_eq!(left(&s, p), p0, "the frame under the gap stays");
}

/// A selected unfilled card reaching past its clipping parent is dragged from its clipped-off part.
#[test]
fn a_press_on_a_selected_cards_clipped_off_part_drags_it() {
    let left = |s: &Session, id: NodeId| origin(s, id).0;
    let mut s = Session::new();
    let b = board(&mut s);
    let p = id_of(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 200, "height": 100, "parent": b}))["id"]).unwrap();
    ex(&mut s, "node.set", json!({"id": p, "props": {"clip": true}}));
    let card = unfilled(&mut s, p, 150.0, 100.0, 100.0);
    rect_in(&mut s, 10.0, Some(card));
    ex(&mut s, "select.set", json!({"ids": [card]}));
    let card0 = left(&s, card);
    drag(&mut s, (225.0, 50.0));
    assert!(left(&s, card) > card0, "the selected card moves from its clipped-off part");
}

/// A small unfilled frame above full-size stacked overlays covers what they draw under its box,
/// as a tooltip over a screen does.
#[test]
fn a_small_unfilled_frame_covers_a_lower_stacked_overlay() {
    let mut s = Session::new();
    let b = board(&mut s);
    let lower = unfilled(&mut s, b, 0.0, 400.0, 300.0);
    let r = rect_in(&mut s, 60.0, Some(lower));
    let tooltip = unfilled(&mut s, b, 0.0, 200.0, 100.0);
    rect_in(&mut s, 150.0, Some(tooltip));
    let c = s.doc().unwrap().world_bounds(r).unwrap().center();
    click(&mut s, c.x, c.y, 0.0, 1.0);
    assert_eq!(s.selection(), vec![tooltip], "the tooltip's box takes the click");
}

/// Frames in groups straight on the page aren't stacked overlays, however much of the page they
/// cover: the upper one's empty box takes the click, as a top-level frame's does.
#[test]
fn unfilled_frames_in_page_groups_cover_each_other() {
    let mut s = Session::new();
    let mut groups = Vec::new();
    let mut rects = Vec::new();
    for x in [60.0, 200.0] {
        let f = id_of(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 400, "height": 300}))["id"]).unwrap();
        ex(&mut s, "node.set", json!({"id": f, "props": {"fills": [], "clip": false}}));
        rects.push(rect_in(&mut s, x, Some(f)));
        groups.push(group_of(&mut s, &[f]));
    }
    ex(&mut s, "select.none", json!({}));
    let c = s.doc().unwrap().world_bounds(rects[0]).unwrap().center();
    click(&mut s, c.x, c.y, 0.0, 1.0);
    assert_eq!(s.selection(), vec![groups[1]], "the upper group's frame covers the lower one");
}
