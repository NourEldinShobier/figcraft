//! The canvas highlight of a search: every visible layer on the page whose name or text holds the
//! query (the layers search box or the Find window), the selected one stronger. The hit set is kept
//! and rebuilt only when the query, the page or the document version changes, so a frame costs
//! the hits in view, never a walk over every layer.

use std::sync::Arc;

use egui::{Rect, Stroke, StrokeKind, pos2};
use figcraft_doc::{Document, Node, NodeId, NodeKind};

use super::FigApp;

/// The most hits kept: a common term in a huge file stays cheap to draw.
const HIT_CAP: usize = 5000;

/// The most changed layers a version step may hold and still be patched; more is a rebuild.
const PATCH_LIMIT: usize = 512;

/// The matches of one query on one page of one document version, with their page bounds.
pub(crate) struct HitSet {
    /// Weak: the set lives on in the window's data and must not keep a closed file alive. A version
    /// that is gone is rebuilt, not patched.
    doc: std::sync::Weak<Document>,
    uid: u64,
    page: NodeId,
    needle: String,
    pub(crate) hits: Vec<(NodeId, [f64; 4])>,
}

/// Whether `hay` holds `needle` (lowercase) in any letter case; ASCII is compared in place.
pub(crate) fn has_ci(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if hay.is_ascii() && needle.is_ascii() {
        let n = needle.as_bytes();
        return hay.as_bytes().windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    hay.to_lowercase().contains(needle)
}

/// Whether a layer's name or text holds `needle` (lowercase).
fn matches(n: &Node, needle: &str) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if has_ci(&t.characters, needle)) || has_ci(&n.name, needle)
}

impl HitSet {
    fn build(doc: &Arc<Document>, uid: u64, page: NodeId, needle: &str) -> Self {
        let mut hits = Vec::new();
        // Hidden layers and everything inside them are not on the canvas.
        let mut stack: Vec<NodeId> = doc.node(page).map(|p| p.children.clone()).unwrap_or_default();
        while let Some(id) = stack.pop() {
            let Some(n) = doc.node(id).filter(|n| n.visible) else { continue };
            stack.extend(n.children.iter().copied());
            if matches(n, needle)
                && hits.len() < HIT_CAP
                && let Some(b) = doc.world_bounds(id)
            {
                hits.push((id, [b.x0, b.y0, b.x1, b.y1]));
            }
        }
        hits.sort_by_key(|h| h.0);
        Self { doc: Arc::downgrade(doc), uid, page, needle: needle.to_string(), hits }
    }

    /// This set moved to the next version `doc` of the same document, from the layers that differ,
    /// or `None` when the patch could not be exact: a layer added, removed, moved, shown or hidden,
    /// its children reordered, a parent resized or moved, or too many changes. Then the caller rebuilds.
    fn patched(&self, doc: &Arc<Document>) -> Option<Self> {
        if self.hits.len() >= HIT_CAP {
            return None;
        }
        let old = self.doc.upgrade()?;
        let changed = doc.changed_ids(&old, PATCH_LIMIT)?;
        for &id in &changed {
            let (new, old) = (doc.node(id)?, old.node(id)?);
            if new.parent != old.parent || new.visible != old.visible || new.children != old.children {
                return None;
            }
            if !new.children.is_empty() && (new.transform != old.transform || new.width != old.width || new.height != old.height) {
                return None;
            }
        }
        let mut hits: Vec<(NodeId, [f64; 4])> = self.hits.iter().filter(|h| changed.binary_search(&h.0).is_err()).copied().collect();
        for &id in &changed {
            if !doc.node(id).is_some_and(|n| n.visible && id != self.page && matches(n, &self.needle)) {
                continue;
            }
            let on_page = doc.page_of(id) == Some(self.page);
            let shown = doc.ancestors(id).iter().all(|a| doc.node(*a).is_some_and(|a| a.is_page() || a.visible));
            if on_page
                && shown
                && let Some(b) = doc.world_bounds(id)
            {
                if hits.len() >= HIT_CAP {
                    return None;
                }
                hits.push((id, [b.x0, b.y0, b.x1, b.y1]));
            }
        }
        hits.sort_by_key(|h| h.0);
        Some(Self { doc: Arc::downgrade(doc), uid: self.uid, page: self.page, needle: self.needle.clone(), hits })
    }

    fn is_for(&self, doc: &Arc<Document>, uid: u64, page: NodeId, needle: &str) -> bool {
        std::ptr::eq(self.doc.as_ptr(), Arc::as_ptr(doc)) && self.uid == uid && self.page == page && self.needle == needle
    }
}

/// The hit set for these inputs: `slot`'s when it is still for them, else built and kept.
pub(crate) fn cached(slot: &mut Option<Arc<HitSet>>, doc: &Arc<Document>, uid: u64, page: NodeId, needle: &str) -> Arc<HitSet> {
    if let Some(s) = slot.as_ref().filter(|s| s.is_for(doc, uid, page, needle)) {
        return s.clone();
    }
    let patched = slot.as_ref().filter(|s| s.uid == uid && s.page == page && s.needle == needle).and_then(|s| s.patched(doc));
    let fresh = Arc::new(patched.unwrap_or_else(|| HitSet::build(doc, uid, page, needle)));
    *slot = Some(fresh.clone());
    fresh
}

/// What is being searched: the layers search box, else the Find window; lowercase, none when empty.
fn query(app: &FigApp) -> Option<String> {
    let layers = app.ui.layer_search.then(|| app.ui.layer_filter.trim()).filter(|q| !q.is_empty());
    let q = layers.or_else(|| app.ui.find.as_ref().map(|f| f.find.trim()).filter(|q| !q.is_empty()))?;
    Some(q.to_lowercase())
}

/// Outline every match in view; the selected match (the one `edit.findStep` landed on) is stronger.
pub(super) fn draw(app: &FigApp, painter: &egui::Painter, accent: egui::Color32) {
    let slot_id = egui::Id::unique("search_hits");
    let Some(needle) = query(app) else {
        // No search: the kept set goes.
        painter.ctx().data_mut(|d| d.remove::<Option<Arc<HitSet>>>(slot_id));
        return;
    };
    let Ok(ds) = app.session.ds() else { return };
    let mut slot: Option<Arc<HitSet>> = painter.ctx().data(|d| d.get_temp(slot_id));
    // While a button is held (a drag, a nudge by mouse) the document is a new version every
    // frame: keep the previous hit set and rebuild once on release.
    let live = painter.ctx().input(|i| i.pointer.any_down());
    let stale = slot.as_ref().filter(|s| live && s.uid == ds.uid && s.page == ds.page && s.needle == needle).cloned();
    let set = stale.unwrap_or_else(|| cached(&mut slot, &ds.doc, ds.uid, ds.page, &needle));
    painter.ctx().data_mut(|d| d.insert_temp(slot_id, slot));
    let view = app.canvas.rect.expand(4.0);
    for (id, [x0, y0, x1, y1]) in &set.hits {
        let (a, b) = (app.to_screen(*x0, *y0), app.to_screen(*x1, *y1));
        let r = Rect::from_two_pos(pos2(a.x, a.y), pos2(b.x, b.y));
        if !r.intersects(view) {
            continue;
        }
        let current = ds.selection.contains(id);
        let stroke = if current { Stroke::new(2.5, accent) } else { Stroke::new(1.0, accent.gamma_multiply(0.7)) };
        painter.rect_stroke(r.expand(1.0), 0.0, stroke, StrokeKind::Outside);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use figcraft_engine::Session;
    use serde_json::json;

    #[test]
    fn the_hit_set_is_kept_until_the_query_page_or_document_changes() {
        let mut s = Session::new();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10, "name": "Alpha"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10, "name": "alpine"})).unwrap();
        let hidden = s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 10, "height": 10, "name": "Alp hidden"})).unwrap();
        s.execute("object.toggleVisible", &json!({"ids": [hidden["id"]], "visible": false})).unwrap();
        let ds = s.ds().unwrap();
        let (doc, uid, page) = (ds.doc.clone(), ds.uid, ds.page);
        let mut slot = None;
        let first = cached(&mut slot, &doc, uid, page, "alp");
        assert_eq!(first.hits.len(), 2, "both visible layers match in any case, the hidden one does not");
        assert!(Arc::ptr_eq(&first, &cached(&mut slot, &doc, uid, page, "alp")), "same inputs reuse the set");
        assert!(!Arc::ptr_eq(&first, &cached(&mut slot, &doc, uid, page, "alph")), "another query rebuilds");
        let edited = {
            s.execute("shape.rectangle", &json!({"x": 60, "y": 0, "width": 10, "height": 10, "name": "Alp new"})).unwrap();
            s.ds().unwrap().doc.clone()
        };
        let before = cached(&mut slot, &doc, uid, page, "alp");
        let after = cached(&mut slot, &edited, uid, page, "alp");
        assert!(!Arc::ptr_eq(&before, &after), "a new document version rebuilds");
        assert!(after.hits.len() > before.hits.len(), "the new layer is a hit");
    }

    /// Run `edit` on a session holding a few layers; the patched set must equal a fresh build.
    fn patched_equals_fresh(edit: impl FnOnce(&mut Session, &[serde_json::Value])) {
        let mut s = Session::new();
        let mut ids = Vec::new();
        for (i, name) in ["Alpha", "Beta", "alpine"].iter().enumerate() {
            let r = s.execute("shape.rectangle", &json!({"x": i * 20, "y": 0, "width": 10, "height": 10, "name": name})).unwrap();
            ids.push(r["id"].clone());
        }
        let (doc0, uid, page) = {
            let ds = s.ds().unwrap();
            (ds.doc.clone(), ds.uid, ds.page)
        };
        let mut slot = None;
        cached(&mut slot, &doc0, uid, page, "alp");
        edit(&mut s, &ids);
        let doc1 = s.ds().unwrap().doc.clone();
        let got = cached(&mut slot, &doc1, uid, page, "alp");
        let fresh = HitSet::build(&doc1, uid, page, "alp");
        assert_eq!(got.hits, fresh.hits);
    }

    #[test]
    fn patched_hits_equal_a_fresh_build_after_rename_add_delete_hide_and_reparent() {
        patched_equals_fresh(|s, ids| {
            s.execute("object.rename", &json!({"ids": [ids[1]], "name": "Alp renamed"})).unwrap();
        });
        patched_equals_fresh(|s, _| {
            s.execute("shape.rectangle", &json!({"x": 90, "y": 0, "width": 10, "height": 10, "name": "ALP added"})).unwrap();
        });
        patched_equals_fresh(|s, ids| {
            s.execute("edit.delete", &json!({"ids": [ids[0]]})).unwrap();
        });
        patched_equals_fresh(|s, ids| {
            s.execute("object.toggleVisible", &json!({"ids": [ids[2]], "visible": false})).unwrap();
        });
        patched_equals_fresh(|s, ids| {
            s.execute("object.group", &json!({"ids": [ids[0], ids[2]]})).unwrap();
        });
    }
}
