//! Edits that reach pages other than the shown one: deferred page loading must keep these.

use crate::Session;
use crate::assets::components::tests::{card, chars, copy_of, ex, fill, healthy, idv};
use serde_json::json;

#[test]
fn an_instance_on_another_page_follows_its_main() {
    let mut s = Session::new();
    let (c, _, title, _) = card(&mut s);
    let other = idv(&ex(&mut s, "page.add", json!({"name": "Other"})));
    ex(&mut s, "page.select", json!({"id": other}));
    let i = idv(&ex(&mut s, "instance.create", json!({"component": c, "x": 0, "y": 0})));
    let ititle = copy_of(&s, i, title);
    assert_eq!(s.doc().unwrap().page_of(ititle), Some(other));
    ex(&mut s, "page.select", json!({"index": 0}));
    ex(&mut s, "text.set", json!({"id": title, "characters": "Main text"}));
    assert_eq!(chars(&s, ititle), "Main text");
    healthy(&s);
}

#[test]
fn undo_reverts_an_edit_made_on_another_page() {
    let mut s = Session::new();
    let (_, bg, _, _) = card(&mut s);
    ex(&mut s, "node.set", json!({"id": bg, "props": {"fill": "#112233"}}));
    assert_eq!(fill(&s, bg), "112233");
    let other = idv(&ex(&mut s, "page.add", json!({"name": "Other"})));
    ex(&mut s, "page.select", json!({"id": other}));
    ex(&mut s, "edit.undo", json!({}));
    ex(&mut s, "edit.undo", json!({}));
    assert_eq!(fill(&s, bg), "EEEEEE");
    healthy(&s);
}

#[test]
fn a_style_update_reaches_layers_on_another_page() {
    let mut s = Session::new();
    let (_, bg, _, _) = card(&mut s);
    let style = ex(&mut s, "style.create", json!({"type": "paint", "name": "Surface", "from": bg}))["id"].clone();
    ex(&mut s, "style.apply", json!({"ids": [bg], "style": style}));
    assert_eq!(fill(&s, bg), "EEEEEE");
    let other = idv(&ex(&mut s, "page.add", json!({"name": "Other"})));
    ex(&mut s, "page.select", json!({"id": other}));
    ex(&mut s, "style.update", json!({"style": style, "value": []}));
    assert_eq!(fill(&s, bg), "");
    healthy(&s);
}
