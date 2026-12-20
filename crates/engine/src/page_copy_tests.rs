//! `page.copy` / `page.paste`: a page's layers and settings, into the same file or another.

use serde_json::{Value, json};

use crate::Session;
use crate::params::id_of;
use figcraft_doc::{NodeId, NodeKind};

fn id(v: Value) -> NodeId {
    id_of(&v["id"]).unwrap()
}

fn page_with_flow(s: &mut Session) -> (NodeId, NodeId) {
    let page = s.page().unwrap();
    let f = id(s.execute("frame.create", &json!({"x": 0, "y": 0, "width": 100, "height": 100, "name": "Start"})).unwrap());
    s.execute("guide.add", &json!({"vertical": true, "offset": 40, "page": page})).unwrap();
    let doc = s.doc_mut().unwrap();
    if let NodeKind::Page { flows, .. } = &mut doc.get_mut(page).unwrap().kind {
        flows.push(figcraft_doc::proto::Flow { name: "F".into(), start: f, description: String::new() });
    }
    (page, f)
}

#[test]
fn a_copied_page_pastes_with_layers_guides_and_flows_following_the_copies() {
    let mut s = Session::new();
    let (page, f) = page_with_flow(&mut s);
    s.execute("page.copy", &json!({})).unwrap();
    let np = id(s.execute("page.paste", &json!({"name": "Dup"})).unwrap());
    assert_ne!(np, page);
    assert_eq!(s.page().unwrap(), np);
    let doc = s.doc().unwrap();
    let copy = doc.get(np).unwrap();
    assert_eq!(copy.children.len(), 1);
    assert_ne!(copy.children[0], f, "a new layer, not the original");
    assert_eq!(copy.guides.len(), 1);
    let NodeKind::Page { flows, .. } = &copy.kind else { panic!("page") };
    assert_eq!(flows.iter().map(|fl| fl.start).collect::<Vec<_>>(), copy.children);
    assert_eq!(doc.pages.iter().position(|p| *p == np), doc.pages.iter().position(|p| *p == page).map(|i| i + 1));
}

#[test]
fn a_copied_page_pastes_into_another_file_and_pasting_nothing_fails() {
    let mut a = Session::new();
    page_with_flow(&mut a);
    a.execute("page.copy", &json!({})).unwrap();
    let mut b = Session::new();
    assert!(b.execute("page.paste", &json!({})).is_err(), "nothing copied");
    b.clipboard = a.clipboard.clone();
    let before = b.doc().unwrap().pages.len();
    let np = id(b.execute("page.paste", &json!({})).unwrap());
    assert_eq!(b.doc().unwrap().pages.len(), before + 1);
    assert_eq!(b.doc().unwrap().get(np).unwrap().children.len(), 1);
    // A layer copy replaces the copied page.
    let r = id(b.execute("shape.rectangle", &json!({"width": 5, "height": 5})).unwrap());
    b.execute("edit.copy", &json!({"ids": [r]})).unwrap();
    assert!(b.execute("page.paste", &json!({})).is_err());
}

#[test]
fn a_pasted_page_keeps_its_background_variable_only_where_the_file_has_it() {
    let mut a = Session::new();
    a.execute("variable.createCollection", &json!({"name": "T"})).unwrap();
    a.execute("variable.create", &json!({"collection": "T", "name": "bg", "type": "color", "value": "#112233"})).unwrap();
    a.execute("page.setBackground", &json!({"color": {"$var": "bg"}})).unwrap();
    a.execute("page.copy", &json!({})).unwrap();
    let np = id(a.execute("page.paste", &json!({})).unwrap());
    assert!(a.doc().unwrap().get(np).unwrap().bound.contains_key("background"), "same file: still bound");
    let mut b = Session::new();
    b.clipboard = a.clipboard.clone();
    let np = id(b.execute("page.paste", &json!({})).unwrap());
    assert!(!b.doc().unwrap().get(np).unwrap().bound.contains_key("background"), "no such variable here: unbound");
}

#[test]
fn a_copied_page_of_components_pastes_new_mains_and_keeps_their_flows() {
    let mut s = Session::new();
    let (page, f) = page_with_flow(&mut s);
    s.execute("component.create", &json!({"ids": [f]})).unwrap();
    s.execute("page.copy", &json!({"id": page})).unwrap();
    let np = id(s.execute("page.paste", &json!({})).unwrap());
    let doc = s.doc().unwrap();
    let copy = doc.get(np).unwrap();
    assert_eq!(copy.children.len(), 1);
    assert!(matches!(doc.node(copy.children[0]).unwrap().kind, NodeKind::Component { .. }), "a new main, not an instance");
    let NodeKind::Page { flows, .. } = &copy.kind else { panic!("page") };
    assert_eq!(flows.len(), 1);
}
