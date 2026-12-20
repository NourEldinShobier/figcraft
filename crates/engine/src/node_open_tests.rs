//! `node.open`: a layer's link selects it, moves to its page and brings it into view.

use serde_json::{Value, json};

use crate::Session;
use crate::params::id_of;
use figcraft_doc::NodeId;

fn id(v: Value) -> NodeId {
    id_of(&v["id"]).unwrap()
}

#[test]
fn a_layer_link_selects_it_on_its_page_and_moves_the_view() {
    let mut s = Session::new();
    let r = id(s.execute("shape.rectangle", &json!({"x": 5000, "y": 4000, "width": 100, "height": 100})).unwrap());
    let other = id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    s.execute("node.open", &json!({"link": r.link_in_file("C:/not-open.figcraft").split('?').next().unwrap()})).unwrap();
    assert_eq!(s.selection(), vec![r]);
    let v = &s.ds().unwrap().view;
    assert!((v.cx - 5050.0).abs() < 1.0 && (v.cy - 4050.0).abs() < 1.0, "view centred on the layer: {} {}", v.cx, v.cy);
    // Old and bare forms, and a layer that is gone.
    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    s.execute("node.open", &json!({"id": r.0})).unwrap();
    assert_eq!(s.selection(), vec![r]);
    assert!(s.execute("node.open", &json!({"link": "figcraft://node/987654"})).is_err());
    assert!(s.execute("node.open", &json!({"link": "hello"})).is_err());
}

#[test]
fn a_page_link_goes_to_that_page() {
    let mut s = Session::new();
    let first = s.page().unwrap();
    let second = id(s.execute("page.add", &json!({"name": "Two"})).unwrap());
    s.execute("node.open", &json!({"link": first.link()})).unwrap();
    assert_eq!(s.page().unwrap(), first);
    s.execute("node.open", &json!({"link": second.link()})).unwrap();
    assert_eq!(s.page().unwrap(), second);
}

#[test]
fn find_step_walks_matches_across_pages_and_wraps() {
    let mut s = Session::new();
    let a = id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10, "name": "Card A"})).unwrap());
    let first = s.page().unwrap();
    let second = id(s.execute("page.add", &json!({"name": "Two"})).unwrap());
    s.execute("page.select", &json!({"id": second})).unwrap();
    let b = id(s.execute("shape.rectangle", &json!({"x": 3000, "y": 0, "width": 10, "height": 10, "name": "card B"})).unwrap());
    s.execute("page.select", &json!({"id": first})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let step = |s: &mut Session, dir: &str| s.execute("edit.findStep", &json!({"find": "CARD", "dir": dir})).unwrap();
    assert_eq!(step(&mut s, "next")["matches"], 2);
    assert_eq!(s.selection(), vec![a]);
    step(&mut s, "next");
    assert_eq!((s.selection(), s.page().unwrap()), (vec![b], second));
    let v = s.ds().unwrap().view.cx;
    assert!(v > 2000.0, "view moved to the match: {v}");
    step(&mut s, "next");
    assert_eq!((s.selection(), s.page().unwrap()), (vec![a], first));
    step(&mut s, "prev");
    assert_eq!(s.selection(), vec![b]);
    assert_eq!(s.execute("edit.findStep", &json!({"find": "zzz"})).unwrap()["matches"], 0);
    assert!(s.execute("edit.findStep", &json!({"find": ""})).is_err());
}

#[test]
fn a_link_file_must_be_local_and_an_external_link_never_opens_one() {
    let mut s = Session::new();
    let r = id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
    for f in ["\\\\host\\share\\x.figcraft", "//host/share/x.figcraft", "C:/secrets.txt"] {
        assert!(s.execute("node.open", &json!({"id": r.0, "file": f})).is_err(), "{f}");
    }
    let before = s.docs.len();
    assert!(s.execute("node.open", &json!({"link": r.link_in_file("C:/not-open.figcraft"), "external": true})).is_err());
    assert_eq!(s.docs.len(), before);
    // A prefix in any letter case is a layer link.
    assert_eq!(NodeId::parse_link(&format!("FigCraft://Node/{}", r.0)).map(|x| x.0), Some(r));
}
