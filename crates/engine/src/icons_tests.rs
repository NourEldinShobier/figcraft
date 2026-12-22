//! Icon libraries without the network: an archive shaped like the real one is unpacked into this
//! crate's own icons folder, where downloading was never turned on.

use figcraft_color::PaintKind;
use serde_json::json;

use super::{LIBRARIES, dir, downloads_allowed, unpack};
use crate::automation::file_access as fa;
use crate::{EngineError, Session};

const SQUARE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M0,0H256V256H0Z"/></svg>"#;

/// A gzipped tar of `files` (path, contents), as npm packs one.
fn tgz(files: &[(&str, &str)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (path, text) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_cksum();
        tar.append_data(&mut header, path, text.as_bytes()).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

#[test]
fn archive_paths_map_to_variants_and_names_and_nothing_else_gets_out() {
    let [phosphor, bootstrap] = &LIBRARIES;
    assert_eq!((phosphor.place)("package/assets/regular/star.svg").as_deref(), Some("regular/star.svg"));
    assert_eq!((phosphor.place)("package/assets/bold/star-four-bold.svg").as_deref(), Some("bold/star-four.svg"));
    assert_eq!((bootstrap.place)("package/icons/heart.svg").as_deref(), Some("regular/heart.svg"));
    assert_eq!((bootstrap.place)("package/icons/heart-fill.svg").as_deref(), Some("fill/heart.svg"));
    for outside in [
        "package/assets/bold/../../evil-bold.svg",
        "package/assets/heavy/star-heavy.svg",
        "package/assets/bold/star.svg",
        "package/dist/index.mjs",
        "package/icons/sub/x.svg",
        "package/icons/Upper.svg",
    ] {
        assert_eq!((phosphor.place)(outside).or((bootstrap.place)(outside)), None, "{outside}");
    }
}

#[test]
fn a_downloaded_library_is_searched_and_its_icons_placed_at_any_size_colour_and_variant() {
    let lib = &LIBRARIES[0];
    let archive = tgz(&[
        ("package/LICENSE", "MIT"),
        ("package/assets/regular/star.svg", SQUARE),
        ("package/assets/regular/star-four.svg", SQUARE),
        ("package/assets/regular/house.svg", SQUARE),
        ("package/assets/bold/star-bold.svg", SQUARE),
        ("package/dist/index.mjs", "export {}"),
    ]);
    assert_eq!(unpack(lib, &archive, &dir().unwrap()), Ok(4));
    assert!(fa::exists(dir().unwrap().join("phosphor/LICENSE")), "the licence travels with the icons");

    let mut s = Session::new();
    let found = s.execute("icons.search", &json!({"library": "phosphor", "query": "Star"})).unwrap();
    assert_eq!(found["total"], 2, "{found}");
    let bold = s.execute("icons.search", &json!({"library": "phosphor", "variant": "bold", "query": "star"})).unwrap();
    assert_eq!(bold["icons"], json!([{"library": "phosphor", "variant": "bold", "name": "star"}]));
    let one = s.execute("icons.search", &json!({"library": "phosphor", "limit": 1})).unwrap();
    assert!(one["icons"].as_array().unwrap().len() < one["total"].as_u64().unwrap() as usize, "a limit shortens the list, not the total");

    let r = s
        .execute("icons.insert", &json!({"library": "phosphor", "name": "star", "variant": "bold", "size": 48, "color": "red", "x": 100, "y": 100}))
        .unwrap();
    let id = serde_json::from_value(r["id"].clone()).unwrap();
    assert_eq!(s.selection(), [id]);
    let doc = s.doc().unwrap();
    let icon = doc.node(id).unwrap();
    assert_eq!((icon.width, icon.height), (48.0, 48.0));
    assert_eq!(icon.name, "star");
    let red = doc
        .subtree(id)
        .iter()
        .filter_map(|i| doc.node(*i)?.fills.first().cloned())
        .any(|p| matches!(p.kind, PaintKind::Solid { color } if color.r > 0.99 && color.g < 0.01 && color.b < 0.01));
    assert!(red, "drawn in the colour asked for");

    for bad in [
        json!({"library": "phosphor", "name": "../../secret"}),
        json!({"library": "phosphor", "name": "missing"}),
        json!({"library": "phosphor", "name": "star", "variant": "heavy"}),
        json!({"library": "phosphor", "name": "star", "size": 0}),
        json!({"library": "phosphor", "name": "star", "color": "not a colour"}),
        json!({"library": "nope", "name": "star"}),
        json!({"name": "star"}),
    ] {
        assert!(matches!(s.execute("icons.insert", &bad), Err(EngineError::BadParams { .. })), "{bad}");
    }
}

#[test]
fn nothing_downloads_until_the_user_turns_downloading_on() {
    let mut s = Session::new();
    assert!(!downloads_allowed(), "off by default");
    let refused = s.execute("icons.download", &json!({"library": "bootstrap"})).unwrap_err();
    assert!(matches!(&refused, EngineError::Disabled(cmd, _) if cmd == "icons.download"), "{refused}");
    let listed = s.execute("icons.libraries", &json!({})).unwrap();
    assert_eq!(listed["allowed"], false);
    assert!(listed["libraries"].as_array().unwrap().iter().all(|l| l.get("state").is_none()), "no download started: {listed}");
}

#[test]
fn an_archive_without_icons_installs_nothing() {
    let into = dir().unwrap().join("empty-archive");
    let refused = unpack(&LIBRARIES[1], &tgz(&[("package/README.md", "hi")]), &into);
    assert!(refused.is_err());
    assert!(!fa::exists(into.join("bootstrap")));
}

#[test]
fn an_added_library_is_listed_and_its_icon_sits_in_its_box_at_every_size() {
    const DOT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor"><path d="M6,3H18V21H6Z"/></svg>"#;
    let from = dir().unwrap().join("source-mine");
    fa::create_dir_all(&from).unwrap();
    fa::write(from.join("mic.svg"), DOT.as_bytes()).unwrap();
    fa::write(from.join("Bad Name.svg"), DOT.as_bytes()).unwrap();
    let mut s = Session::new();
    let added = s.execute("icons.addLibrary", &json!({"folder": from, "id": "mine"})).unwrap();
    assert_eq!((added["icons"].as_u64(), added["skipped"].clone()), (Some(1), json!(["Bad Name.svg"])));
    assert!(s.execute("icons.addLibrary", &json!({"folder": from, "id": "phosphor"})).is_err());
    let listed = s.execute("icons.libraries", &json!({})).unwrap();
    assert!(listed["libraries"].as_array().unwrap().iter().any(|l| l["id"] == "mine" && l["installed"] == true), "{listed}");
    assert_eq!(s.execute("icons.search", &json!({"library": "mine"})).unwrap()["total"], 1);

    for size in [12.0, 18.0, 24.0, 96.0] {
        let r = s.execute("icons.insert", &json!({"library": "mine", "name": "mic", "size": size, "strokeWeight": 1.5, "x": 0, "y": 0})).unwrap();
        let id = serde_json::from_value(r["id"].clone()).unwrap();
        let doc = s.doc().unwrap();
        let icon = doc.node(id).unwrap();
        assert_eq!((icon.width, icon.height), (size, size));
        assert_eq!(icon.transform, figcraft_geom::Affine::IDENTITY);
        let k = size / 24.0;
        let path = doc.node(*icon.children.first().unwrap()).unwrap();
        let at = path.transform.translation();
        for (have, want) in [(at.x, 6.0 * k), (at.y, 3.0 * k), (path.width, 12.0 * k), (path.height, 18.0 * k)] {
            assert!((have - want).abs() < 1e-6, "size {size}: {have} {want}");
        }
        assert_eq!(path.stroke.weight, 1.5);
    }

    let r = s
        .execute("node.create", &json!({"type": "vector", "path": "M6,3H18V21H6Z", "viewBox": [0, 0, 24, 24], "width": 48, "x": 10, "y": 20}))
        .unwrap();
    let id = serde_json::from_value(r["id"].clone()).unwrap();
    let n = s.doc().unwrap().node(id).unwrap();
    let at = n.transform.translation();
    assert_eq!((at.x, at.y, n.width, n.height), (22.0, 26.0, 24.0, 36.0));

    // A replacement cut short between its two renames: the old library comes back.
    s.execute("icons.addLibrary", &json!({"folder": from, "id": "cut"})).unwrap();
    let user = crate::icons::dir().unwrap().join(crate::icons::USER);
    std::fs::rename(user.join("cut"), user.join("cut.old")).unwrap();
    *crate::icons::LISTED.lock().unwrap() = None;
    assert!(crate::icons::library("cut").is_some() && user.join("cut").is_dir() && !user.join("cut.old").exists());
    s.execute("icons.removeLibrary", &json!({"id": "cut"})).unwrap();
    assert!(crate::icons::library("cut").is_none());

    s.execute("icons.removeLibrary", &json!({"id": "mine"})).unwrap();
    assert!(s.execute("icons.search", &json!({"library": "mine"})).is_err());
}
