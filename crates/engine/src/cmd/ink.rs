//! `measure.ink`: how far what is drawn inside a frame stays from each of its edges, read off the
//! rendered pixels (glyph shapes and strokes, not layer boxes).

use figcraft_doc::{Document, NodeId};
use serde_json::{Value, json};

use super::CommandSpec;
use crate::params::{get, num, req_targets};
use crate::{Result, Session, bad, spec};

const CMD: &str = "measure.ink";
/// Pixels per unit of the render the gaps are read from.
const SCALE: f64 = 2.0;
/// Longest side of that render; larger frames are measured at a smaller scale.
const MAX_SIDE: f64 = 4096.0;
/// Alpha (of 255) from which a pixel counts as ink.
const INK: u8 = 16;
/// Most layers one call measures (each is a render).
const MAX_IDS: usize = 500;

/// The frame's gaps `[left, right, top, bottom]` in page units, `None` when nothing is drawn in it.
fn gaps(doc: &Document, id: NodeId) -> Result<Option<[f64; 4]>> {
    let area = doc.world_bounds(id).ok_or_else(|| bad(CMD, format!("layer {id} has no box")))?;
    let scale = SCALE.min(MAX_SIDE / area.width().max(area.height()).max(1.0));
    // The frame's own paint is not ink.
    let mut bare = doc.clone();
    let n = bare.get_mut(id)?;
    n.fills = Default::default();
    n.strokes = Default::default();
    n.effects = Default::default();
    n.opacity = 1.0;
    let px = figcraft_render::render_area(&bare, &[id], area, scale).ok_or_else(|| bad(CMD, format!("layer {id} can't be rendered")))?;
    let width = px.width() as usize;
    let mut ink: Option<(usize, usize, usize, usize)> = None;
    for (i, rgba) in px.data().chunks_exact(4).enumerate() {
        if rgba.get(3).is_some_and(|a| *a >= INK) {
            let (x, y) = (i % width.max(1), i / width.max(1));
            let b = ink.get_or_insert((x, y, x, y));
            *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
        }
    }
    let round = |v: f64| (v.max(0.0) * 100.0).round() / 100.0;
    Ok(ink.map(|(x0, y0, x1, y1)| {
        [
            round(x0 as f64 / scale),
            round(area.width() - (x1 + 1) as f64 / scale),
            round(y0 as f64 / scale),
            round(area.height() - (y1 + 1) as f64 / scale),
        ]
    }))
}

fn measure_ink(s: &mut Session, p: &Value) -> Result<Value> {
    let tolerance = match get(p, "tolerance") {
        None => 1.0,
        Some(_) => num(p, "tolerance").filter(|t| *t >= 0.0).ok_or_else(|| bad(CMD, "`tolerance` must be a number, 0 or more"))?,
    };
    let ids = req_targets(CMD, s, p)?;
    if ids.len() > MAX_IDS {
        return Err(bad(CMD, format!("{} layers given, at most {MAX_IDS} per call: split `ids` into several calls", ids.len())));
    }
    let doc = s.doc()?;
    let mut first_error = None;
    let results = ids
        .into_iter()
        .map(|id| match gaps(doc, id) {
            Ok(Some([left, right, top, bottom])) => {
                let unequal = (left - right).abs() > tolerance || (top - bottom).abs() > tolerance;
                json!({"id": id, "left": left, "right": right, "top": top, "bottom": bottom, "unequal": unequal})
            }
            Ok(None) => json!({"id": id, "empty": true, "unequal": false}),
            // One layer that can't be measured doesn't fail the rest.
            Err(e) => {
                let error = e.to_string();
                first_error.get_or_insert(e);
                json!({"id": id, "error": error})
            }
        })
        .collect::<Vec<_>>();
    match first_error {
        Some(e) if results.iter().all(|r| r.get("error").is_some()) => Err(e),
        _ => Ok(json!({"results": results})),
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![spec!(
        "measure.ink",
        "Measure visible padding",
        "{ids?, tolerance? (default 1)} → {results: [{id, left, right, top, bottom, unequal}]}  the gap from each edge of the frame to what is visibly drawn inside it, from rendered pixels, without the frame's own fill, stroke and effects; unequal: left/right or top/bottom differ by more than tolerance; {id, empty: true} when nothing is drawn; {id, error} for a layer that can't be measured (the call fails only when no layer could be); at most 500 ids per call",
        false,
        measure_ink
    )]
}

#[cfg(test)]
mod tests {
    use crate::Session;
    use serde_json::{Value, json};

    fn ex(s: &mut Session, c: &str, p: Value) -> Value {
        s.execute(c, &p).unwrap()
    }

    #[test]
    fn ink_gaps_match_the_pixels_without_the_frames_own_paint() {
        let mut s = Session::new();
        let f = ex(
            &mut s,
            "node.create",
            json!({"type": "frame", "x": 40, "y": 30, "width": 200, "height": 100,
            "props": {"fill": "#FFFFFF", "stroke": "#000000"}}),
        )["id"]
            .clone();
        ex(&mut s, "node.create", json!({"type": "rectangle", "parent": f, "x": 17, "y": 12, "width": 160, "height": 75}));
        let r = ex(&mut s, "measure.ink", json!({"ids": [f]}))["results"][0].clone();
        for (edge, want) in [("left", 17.0), ("right", 23.0), ("top", 12.0), ("bottom", 13.0)] {
            assert!((r[edge].as_f64().unwrap() - want).abs() <= 1.0, "{edge}: {r}");
        }
        assert_eq!(r["unequal"], json!(true));
        let empty = ex(&mut s, "node.create", json!({"type": "frame", "width": 20, "height": 20, "props": {"fill": "#FF0000"}}))["id"].clone();
        assert_eq!(ex(&mut s, "measure.ink", json!({"ids": [empty]}))["results"][0]["empty"], json!(true));
    }

    #[test]
    fn upsert_keeps_the_layer_and_replaces_children_in_one_undo_step() {
        let mut s = Session::new();
        let mut p = json!({"key": "card", "type": "frame", "x": 5, "width": 100, "height": 50,
            "children": [{"type": "rectangle", "key": "card/a"}]});
        let made = ex(&mut s, "node.upsert", p.clone());
        assert_eq!(made["created"], json!(true));
        p.as_object_mut().unwrap().remove("x");
        p["width"] = json!(120);
        p["replaceChildren"] = json!(true);
        let again = ex(&mut s, "node.upsert", p);
        assert_eq!((again["id"].clone(), again["deletedCount"].clone()), (made["id"].clone(), json!(1)));
        let n = ex(&mut s, "node.get", json!({"id": made["id"]}));
        assert_eq!((n["x"].as_f64(), n["width"].as_f64()), (Some(5.0), Some(120.0)), "{n}");
        assert!(s.execute("node.upsert", &json!({"key": "card", "type": "text"})).is_err());
        ex(&mut s, "edit.undo", json!({}));
        assert_eq!(ex(&mut s, "node.get", json!({"id": {"key": "card"}}))["width"].as_f64(), Some(100.0));
        assert_eq!(ex(&mut s, "node.resolveKey", json!({"key": "card/a"}))["id"], made["children"][0]["id"]);
        let found = ex(&mut s, "node.find", json!({"keyGlob": "card*", "nameNot": "Rect*"}));
        assert_eq!(found["ids"], json!([made["id"]]));
        let found = ex(&mut s, "node.find", json!({"keyGlob": "card*", "nameNot": {"regex": "^rect"}}));
        assert_eq!(found["total"], json!(1));
    }
}
