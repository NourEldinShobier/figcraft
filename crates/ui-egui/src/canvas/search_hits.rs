//! The canvas highlight of a search: every visible layer on the page whose name or text holds the
//! query (the layers search box or the Find window), the selected one stronger. The hit set is kept
//! and rebuilt only when the query, the page or the document version changes, so a frame costs
//! the hits in view, never a walk over every layer.

use std::sync::Arc;

use egui::{Rect, Stroke, StrokeKind, pos2};
use figcraft_doc::{Document, NodeId, NodeKind};

use super::FigApp;

/// The most hits kept: a common term in a huge file stays cheap to draw.
const HIT_CAP: usize = 5000;

/// The matches of one query on one page of one document version, with their page bounds.
pub(crate) struct HitSet {
    doc: Arc<Document>,
    uid: u64,
    page: NodeId,
    needle: String,
    pub(crate) hits: Vec<(NodeId, [f64; 4])>,
}

/// Whether `hay` holds `needle` (lowercase) in any letter case; ASCII is compared in place.
fn has_ci(hay: &str, needle: &str) -> bool {
    if hay.is_ascii() && needle.is_ascii() {
        let n = needle.as_bytes();
        return hay.as_bytes().windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    hay.to_lowercase().contains(needle)
}

impl HitSet {
    fn build(doc: &Arc<Document>, uid: u64, page: NodeId, needle: &str) -> Self {
        let mut hits = Vec::new();
        // Hidden layers and everything inside them are not on the canvas.
        let mut stack: Vec<NodeId> = doc.node(page).map(|p| p.children.clone()).unwrap_or_default();
        while let Some(id) = stack.pop() {
            let Some(n) = doc.node(id).filter(|n| n.visible) else { continue };
            stack.extend(n.children.iter().copied());
            let text = matches!(&n.kind, NodeKind::Text(t) if has_ci(&t.characters, needle));
            if (text || has_ci(&n.name, needle))
                && hits.len() < HIT_CAP
                && let Some(b) = doc.world_bounds(id)
            {
                hits.push((id, [b.x0, b.y0, b.x1, b.y1]));
            }
        }
        Self { doc: doc.clone(), uid, page, needle: needle.to_string(), hits }
    }

    fn is_for(&self, doc: &Arc<Document>, uid: u64, page: NodeId, needle: &str) -> bool {
        Arc::ptr_eq(&self.doc, doc) && self.uid == uid && self.page == page && self.needle == needle
    }
}

/// The hit set for these inputs: `slot`'s when it is still for them, else built and kept.
pub(crate) fn cached(slot: &mut Option<Arc<HitSet>>, doc: &Arc<Document>, uid: u64, page: NodeId, needle: &str) -> Arc<HitSet> {
    if let Some(s) = slot.as_ref().filter(|s| s.is_for(doc, uid, page, needle)) {
        return s.clone();
    }
    let fresh = Arc::new(HitSet::build(doc, uid, page, needle));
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
    let Some(needle) = query(app) else { return };
    let Ok(ds) = app.session.ds() else { return };
    let slot_id = egui::Id::unique("search_hits");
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
}
