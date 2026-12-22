//! Icon libraries (#1300): openly licensed icon sets downloaded on request, searched by name and
//! placed as vector layers at any size, in any colour and in any of the set's variants. Desktop
//! only.
//!
//! Each library is one pinned npm package archive. Its size and sha256 are checked before its SVGs
//! are unpacked into `<icons folder>/<library>/<variant>/<name>.svg`, with the library's licence
//! beside them. As with fonts, nothing is downloaded until the user allows it in the app's own
//! window ([`allow_downloads`], which is not a command). After that, agents can download too.
// shortcut: FigCraft's own folder and list. A suite-wide icon store belongs in craft-libs once a
// second app (deckcraft#1484) wants one.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use figcraft_color::Color;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::automation::file_access as fa;
use crate::cmd::CommandSpec;
use crate::fonts::Download;
use crate::params::{num, req_string, string};
use crate::{EngineError, Result, Session, bad, spec};

/// An icon set: where its archive comes from and how its files map to variants and names.
pub struct Library {
    /// The id commands name it by.
    pub id: &'static str,
    pub name: &'static str,
    pub licence: &'static str,
    /// The first is the default.
    pub variants: &'static [&'static str],
    url: &'static str,
    size: u64,
    sha256: &'static str,
    /// An archive path → `<variant>/<name>.svg`, or None for a file that isn't an icon.
    place: fn(&str) -> Option<String>,
}

const PHOSPHOR_WEIGHTS: [&str; 6] = ["regular", "thin", "light", "bold", "fill", "duotone"];

/// The libraries the Icons tab offers.
pub const LIBRARIES: [Library; 2] = [
    Library {
        id: "phosphor",
        name: "Phosphor Icons",
        licence: "MIT",
        variants: &PHOSPHOR_WEIGHTS,
        url: "https://registry.npmjs.org/@phosphor-icons/core/-/core-2.1.1.tgz",
        size: 1_443_064,
        sha256: "313332be6190b724da24107addd781799b48bf76b13963f24501112ffe1baadd",
        place: place_phosphor,
    },
    Library {
        id: "bootstrap",
        name: "Bootstrap Icons",
        licence: "MIT",
        variants: &["regular", "fill"],
        url: "https://registry.npmjs.org/bootstrap-icons/-/bootstrap-icons-1.13.2.tgz",
        size: 883_452,
        sha256: "7b5960145e1ab14a49a117f96a9e5a54a94fdf07f21e302d9e4f88d73dd19f9c",
        place: place_bootstrap,
    },
];

/// `package/assets/<weight>/<name>-<weight>.svg` (`<name>.svg` for regular).
fn place_phosphor(path: &str) -> Option<String> {
    let (weight, file) = path.strip_prefix("package/assets/")?.split_once('/')?;
    let stem = file.strip_suffix(".svg")?;
    let name = if weight == "regular" { stem } else { stem.strip_suffix(weight)?.strip_suffix('-')? };
    (PHOSPHOR_WEIGHTS.contains(&weight) && is_name(name)).then(|| format!("{weight}/{name}.svg"))
}

/// `package/icons/<name>.svg`; `<name>-fill.svg` is `<name>`'s fill variant.
fn place_bootstrap(path: &str) -> Option<String> {
    let stem = path.strip_prefix("package/icons/")?.strip_suffix(".svg")?;
    let (variant, name) = stem.strip_suffix("-fill").map_or(("regular", stem), |base| ("fill", base));
    is_name(name).then(|| format!("{variant}/{name}.svg"))
}

/// An icon name as the libraries spell them; nothing else reaches a path.
fn is_name(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Largest icon file read, and all of a library's files together.
const MAX_SVG: u64 = 256 * 1024;
const MAX_UNPACKED: u64 = 64 * 1024 * 1024;
const ALLOWED: &str = "downloads-allowed";
/// The folder of added libraries, and the most icons one holds.
const USER: &str = "user";
const MAX_ICONS: usize = 10_000;

/// Library id → its download in this process.
static JOBS: Mutex<BTreeMap<&'static str, Download>> = Mutex::new(BTreeMap::new());
/// (library, variant) → its icon names, sorted; dropped when the library is installed again.
type Names = HashMap<(&'static str, String), Arc<[String]>>;
static NAMES: Mutex<Option<Names>> = Mutex::new(None);
/// Set by [`use_dir`].
static DIR: OnceLock<PathBuf> = OnceLock::new();

fn set(id: &'static str, state: Download) {
    JOBS.lock().unwrap_or_else(PoisonError::into_inner).insert(id, state);
}

/// Keep the icons in `dir` instead of the user's folder, for this process (a Nightly's profile,
/// tests). The first call wins.
pub fn use_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// The icons folder: `FigCraft/Icons` in the platform's folder for app data (beside the suite's
/// font store). FigCraft's own folder: it is read and written outside any automation roots
/// ([`fa::app_owned`]), with names no command chooses.
pub fn dir() -> Option<PathBuf> {
    if let Some(dir) = DIR.get() {
        return Some(dir.clone());
    }
    // This crate's tests never touch the user's icons.
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("figcraft-icons-tests-{}", std::process::id())));
    }
    let store = craft_font_catalog::font_store_dir(&craft_font_catalog::FontEnv::from_process())?;
    Some(store.with_file_name("FigCraft").join("Icons"))
}

pub fn library(id: &str) -> Option<&'static Library> {
    libraries().into_iter().find(|l| l.id == id)
}

/// What [`libraries`] last listed: the Icons tab asks every frame. `icons.addLibrary` and
/// `icons.removeLibrary` empty it, and hold it while they change the folder.
static LISTED: Mutex<Option<Vec<&'static Library>>> = Mutex::new(None);

/// The built-in libraries, then the ones added with `icons.addLibrary`.
pub fn libraries() -> Vec<&'static Library> {
    LISTED.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(scan_libraries).clone()
}

/// Put back a library that a replacement cut short left as `<id>.old`.
fn restore_cut_short(user: &Path) {
    for old in fa::read_dir(user).into_iter().flatten() {
        let Some(id) = old.file_name().and_then(|f| f.to_str()).and_then(|f| f.strip_suffix(".old")) else { continue };
        let dest = user.join(id);
        if is_name(id) && !fa::exists(&dest) {
            // Left for the next listing if it can't be renamed now.
            let _ = fa::rename(&old, &dest);
        }
    }
}

fn scan_libraries() -> Vec<&'static Library> {
    if let Some(d) = dir() {
        fa::app_owned(|| restore_cut_short(&d.join(USER)));
    }
    let mut list: Vec<&'static Library> = LIBRARIES.iter().collect();
    let mut ids: Vec<String> = dir()
        .and_then(|d| fa::app_owned(|| fa::read_dir(d.join(USER))).ok())
        .into_iter()
        .flatten()
        .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
        .filter(|id| is_name(id) && !LIBRARIES.iter().any(|l| l.id == id))
        .collect();
    ids.sort();
    list.extend(ids.iter().map(|id| user_library(id)));
    list
}

/// Added libraries as [`Library`] values: one per id for the life of the process.
fn user_library(id: &str) -> &'static Library {
    static KNOWN: Mutex<BTreeMap<String, &'static Library>> = Mutex::new(BTreeMap::new());
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner).entry(id.to_string()).or_insert_with(|| {
        let id: &'static str = Box::leak(id.to_string().into_boxed_str());
        Box::leak(Box::new(Library { id, name: id, licence: "", variants: &["regular"], url: "", size: 0, sha256: "", place: |_| None }))
    })
}

/// Where `lib`'s variants are, under the icons folder `d`.
fn lib_dir(d: &Path, lib: &Library) -> PathBuf {
    if lib.url.is_empty() { d.join(USER).join(lib.id) } else { d.join(lib.id) }
}

fn forget_names(id: &str) {
    if let Some(cache) = NAMES.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        cache.retain(|(cached, _), _| *cached != id);
    }
}

/// Whether `lib`'s icons are on this computer.
pub fn installed(lib: &Library) -> bool {
    dir().is_some_and(|d| fa::app_owned(|| fa::is_dir(lib_dir(&d, lib).join(lib.variants[0]))))
}

/// Whether the user allowed downloading icon libraries.
pub fn downloads_allowed() -> bool {
    dir().is_some_and(|d| fa::app_owned(|| fa::exists(d.join(ALLOWED))))
}

/// Allow downloading icon libraries. Only from the user's own action in the app's interface (a
/// Download button in the Icons tab), never from a command: agents can't.
pub fn allow_downloads() -> std::result::Result<(), String> {
    let dir = dir().ok_or("this system has no folder for app data")?;
    fa::app_owned(|| fa::create_dir_all(&dir).and_then(|()| fa::write(dir.join(ALLOWED), b""))).map_err(|e| e.to_string())
}

/// `lib`'s download in this process, if one ran.
pub fn download_state(lib: &Library) -> Option<Download> {
    JOBS.lock().unwrap_or_else(PoisonError::into_inner).get(lib.id).cloned()
}

/// The names of `lib`'s icons in `variant`, sorted (empty when it isn't installed).
pub fn names(lib: &'static Library, variant: &str) -> Arc<[String]> {
    let mut cache = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(found) = cache.get(&(lib.id, variant.to_string())) {
        return found.clone();
    }
    let mut list: Vec<String> = dir()
        .and_then(|d| fa::app_owned(|| fa::read_dir(lib_dir(&d, lib).join(variant))).ok())
        .into_iter()
        .flatten()
        .filter_map(|p| p.file_name()?.to_str()?.strip_suffix(".svg").filter(|n| is_name(n)).map(str::to_string))
        .collect();
    list.sort();
    let list: Arc<[String]> = list.into();
    // An empty list isn't kept: the library may be installing.
    if !list.is_empty() {
        cache.insert((lib.id, variant.to_string()), list.clone());
    }
    list
}

/// The names in `names` holding every word of `query` (any case).
pub fn search<'a>(names: &'a [String], query: &str) -> Vec<&'a str> {
    let q = query.to_lowercase();
    let words: Vec<&str> = q.split(|c: char| c.is_whitespace() || c == '-').filter(|w| !w.is_empty()).collect();
    names.iter().filter(|n| words.iter().all(|w| n.contains(w))).map(String::as_str).collect()
}

/// Icon `name` of `lib` in `variant` as SVG drawn in `color`.
pub fn svg(lib: &Library, variant: &str, name: &str, color: Color) -> std::result::Result<String, String> {
    if !lib.variants.contains(&variant) {
        return Err(format!("{} has no variant `{variant}`; it has {}", lib.name, lib.variants.join(", ")));
    }
    if !is_name(name) {
        return Err(format!("`{name}` is not an icon name"));
    }
    if !installed(lib) {
        return Err(format!("{} isn't downloaded; download it in the Icons tab or with icons.download", lib.name));
    }
    let path = lib_dir(&dir().ok_or("this system has no folder for app data")?, lib).join(variant).join(format!("{name}.svg"));
    let bytes = fa::app_owned(|| fa::read_capped(&path, MAX_SVG)).map_err(|_| format!("{} has no icon `{name}` in {variant}", lib.name))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{}'s icon `{name}` isn't text", lib.name))?;
    Ok(text.replace("currentColor", &color.to_css_hex()))
}

/// Icon `name` drawn in `color`, alone in a document of its own (the Icons tab's tiles).
pub fn preview(lib: &Library, variant: &str, name: &str, color: Color) -> Option<(figcraft_doc::Document, figcraft_doc::NodeId)> {
    let text = svg(lib, variant, name, color).ok()?;
    let mut doc = figcraft_doc::Document::new(name);
    let page = doc.current_page?;
    let id = figcraft_svg::import_svg(&mut doc, text.as_bytes(), page, 0.0, 0.0, name).ok()?;
    Some((doc, id))
}

/// Unpack `lib`'s archive `tgz` into `into/<lib id>`, replacing what was there: the number of icons.
fn unpack(lib: &Library, tgz: &[u8], into: &Path) -> std::result::Result<usize, String> {
    fa::app_owned(|| unpack_into(lib, tgz, into))
}

fn unpack_into(lib: &Library, tgz: &[u8], into: &Path) -> std::result::Result<usize, String> {
    let fail = |e: &dyn std::fmt::Display| format!("couldn't unpack {}: {e}", lib.name);
    let part = into.join(format!("{}.part", lib.id));
    let _ = fa::remove_dir_all(&part);
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(tgz));
    let (mut icons, mut total) = (0, 0u64);
    for entry in archive.entries().map_err(|e| fail(&e))? {
        let mut entry = entry.map_err(|e| fail(&e))?;
        let path = entry.path().map_err(|e| fail(&e))?.to_string_lossy().into_owned();
        let to = if path == "package/LICENSE" { Some("LICENSE".to_string()) } else { (lib.place)(&path) };
        let Some(to) = to.filter(|_| entry.size() <= MAX_SVG) else { continue };
        total += entry.size();
        if total > MAX_UNPACKED {
            return Err(format!("{} unpacks to more than {} MB", lib.name, MAX_UNPACKED / 1024 / 1024));
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| fail(&e))?;
        let file = part.join(&to);
        file.parent().map_or(Ok(()), fa::create_dir_all).and_then(|()| fa::write(&file, &bytes)).map_err(|e| fail(&e))?;
        icons += usize::from(to != "LICENSE");
    }
    if icons == 0 {
        let _ = fa::remove_dir_all(&part);
        return Err(format!("{}'s archive has no icons", lib.name));
    }
    let dest = into.join(lib.id);
    if fa::exists(&dest) {
        fa::remove_dir_all(&dest).map_err(|e| fail(&e))?;
    }
    fa::rename(&part, &dest).map_err(|e| fail(&e))?;
    forget_names(lib.id);
    Ok(icons)
}

/// Download `lib`'s archive, reporting bytes read, and check it against its pinned size and sha256.
fn fetch(lib: &'static Library) -> std::result::Result<Vec<u8>, String> {
    let fail = |e: &dyn std::fmt::Display| format!("couldn't download {}: {e}", lib.name);
    let response = ureq::get(lib.url).call().map_err(|e| fail(&e))?;
    let mut reader = response.into_body().into_with_config().limit(lib.size + 1).reader();
    let mut bytes = Vec::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let n = reader.read(&mut chunk).map_err(|e| fail(&e))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        set(lib.id, Download::Running { done: bytes.len() as u64, total: lib.size });
    }
    let sum = format!("{:x}", Sha256::digest(&bytes));
    if bytes.len() as u64 != lib.size || sum != lib.sha256 {
        return Err(format!("{}'s download isn't the expected file (size or checksum differs); nothing was installed", lib.name));
    }
    Ok(bytes)
}

fn lib_param(cmd: &str, p: &Value) -> Result<&'static Library> {
    let id = req_string(cmd, p, "library")?;
    library(&id)
        .ok_or_else(|| bad(cmd, format!("no icon library `{id}`; there are {}", libraries().iter().map(|l| l.id).collect::<Vec<_>>().join(", "))))
}

fn state_json(lib: &Library) -> Value {
    let mut out = json!({"id": lib.id, "name": lib.name, "licence": lib.licence, "variants": lib.variants, "installed": installed(lib)});
    match download_state(lib) {
        Some(Download::Running { done, total }) => {
            out["state"] = json!("downloading");
            out["done"] = json!(done);
            out["total"] = json!(total);
        }
        Some(Download::Failed(error)) => {
            out["state"] = json!("failed");
            out["error"] = json!(error);
        }
        Some(Download::Installed) | None => {}
    }
    out
}

/// `icons.download`: download and unpack a library on a thread of its own.
fn download(_: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "icons.download";
    let lib = lib_param(CMD, p)?;
    if matches!(download_state(lib), Some(Download::Running { .. })) || installed(lib) {
        return Ok(state_json(lib));
    }
    if let Some(why) = fa::network_refused() {
        return Err(EngineError::Disabled(CMD.into(), why));
    }
    if !downloads_allowed() {
        return Err(EngineError::Disabled(
            CMD.into(),
            "downloading icon libraries is turned off; the user turns it on with Download in the Icons tab".into(),
        ));
    }
    let dir = dir().ok_or_else(|| EngineError::Other("this system has no folder for app data".into()))?;
    set(lib.id, Download::Running { done: 0, total: lib.size });
    let spawned = std::thread::Builder::new().name("figcraft-icon-download".into()).spawn(move || {
        let done = fetch(lib).and_then(|tgz| unpack(lib, &tgz, &dir));
        set(lib.id, done.map_or_else(Download::Failed, |_| Download::Installed));
    });
    if let Err(e) = spawned {
        set(lib.id, Download::Failed(e.to_string()));
        return Err(EngineError::Other(format!("couldn't start the download: {e}")));
    }
    Ok(state_json(lib))
}

/// `icons.search`: icon names matching a query, in the installed libraries.
fn search_cmd(_: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "icons.search";
    // Without a library, a variant only some libraries have searches just those.
    let libs: Vec<&'static Library> = match (p.get("library"), string(p, "variant")) {
        (Some(_), _) => vec![lib_param(CMD, p)?],
        (None, Some(v)) => libraries().into_iter().filter(|l| installed(l) && l.variants.contains(&v.as_str())).collect(),
        (None, None) => libraries().into_iter().filter(|l| installed(l)).collect(),
    };
    let query = string(p, "query").unwrap_or_default();
    let limit = num(p, "limit").map_or(200, |n| n.clamp(1.0, 2000.0) as usize);
    let mut icons = Vec::new();
    let mut total = 0;
    for lib in libs {
        let variant = string(p, "variant").unwrap_or_else(|| lib.variants[0].to_string());
        if !lib.variants.contains(&variant.as_str()) {
            return Err(bad(CMD, format!("{} has no variant `{variant}`; it has {}", lib.name, lib.variants.join(", "))));
        }
        let names = names(lib, &variant);
        let found = search(&names, &query);
        total += found.len();
        icons.extend(found.into_iter().take(limit.saturating_sub(icons.len())).map(|n| json!({"library": lib.id, "variant": variant, "name": n})));
    }
    Ok(json!({"icons": icons, "total": total}))
}

/// `icons.addLibrary`: the `.svg` files of a folder, copied into the icons folder as a library.
/// Agents may add and remove these without consent, unlike `icons.download`: nothing is fetched,
/// reads stay in the agent's folders, and removing deletes only FigCraft's copy.
fn add_library(_: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "icons.addLibrary";
    let id = user_id(CMD, p)?;
    let folder = PathBuf::from(req_string(CMD, p, "folder")?);
    if fa::link_metadata(&folder)?.is_symlink() {
        return Err(bad(CMD, "`folder` is a link; give the folder itself"));
    }
    let mut paths = fa::read_dir(&folder)?;
    paths.sort();
    let (mut files, mut skipped, mut total) = (Vec::new(), Vec::new(), 0u64);
    for path in paths {
        let Some(file) = path.file_name().map(|f| f.to_string_lossy().into_owned()) else { continue };
        let Some(stem) = file.strip_suffix(".svg") else { continue };
        if fa::link_metadata(&path)?.is_symlink() {
            return Err(bad(CMD, format!("`{file}` is a link; links are not copied")));
        }
        if !is_name(stem) {
            skipped.push(file);
            continue;
        }
        let bytes = fa::read_capped(&path, MAX_SVG)?;
        total += bytes.len() as u64;
        if total > MAX_UNPACKED || files.len() >= MAX_ICONS {
            return Err(bad(CMD, format!("`folder` holds more than {MAX_ICONS} icons or {} MB of them", MAX_UNPACKED / 1024 / 1024)));
        }
        files.push((file, bytes));
    }
    if files.is_empty() {
        return Err(bad(CMD, "`folder` has no .svg files named with lowercase letters, digits and -"));
    }
    let into = dir().ok_or_else(|| EngineError::Other("this system has no folder for app data".into()))?.join(USER);
    fa::app_owned(|| {
        // A name no library id can have, so a half-copied folder is never listed.
        let part = into.join(format!("{id}.part"));
        let _ = fa::remove_dir_all(&part);
        let variant = part.join("regular");
        fa::create_dir_all(&variant)?;
        for (file, bytes) in &files {
            fa::write(variant.join(file), bytes)?;
        }
        let dest = into.join(&id);
        // The old library is moved aside, not deleted, until the new one is in its place.
        let old = into.join(format!("{id}.old"));
        let mut listed = LISTED.lock().unwrap_or_else(PoisonError::into_inner);
        *listed = None;
        if fa::exists(&dest) {
            if fa::exists(&old) {
                fa::remove_dir_all(&old)?;
            }
            fa::rename(&dest, &old)?;
        }
        if let Err(e) = fa::rename(&part, &dest) {
            // If this fails too, the next listing puts it back.
            let _ = fa::rename(&old, &dest);
            return Err(e);
        }
        // A leftover is never listed, and the next replacement removes it.
        let _ = fa::remove_dir_all(&old);
        Ok(())
    })?;
    forget_names(&id);
    Ok(json!({"id": id, "icons": files.len(), "skipped": skipped}))
}

/// `icons.removeLibrary`: delete an added library's copy of its icons.
fn remove_library(_: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "icons.removeLibrary";
    let id = user_id(CMD, p)?;
    let path = dir().ok_or_else(|| EngineError::Other("this system has no folder for app data".into()))?.join(USER).join(&id);
    fa::app_owned(|| {
        if !fa::is_dir(&path) {
            return Err(bad(CMD, format!("no added icon library `{id}`")));
        }
        let mut listed = LISTED.lock().unwrap_or_else(PoisonError::into_inner);
        *listed = None;
        // A copy set aside by a replacement cut short would bring the library back.
        let old = path.with_extension("old");
        if fa::exists(&old) {
            fa::remove_dir_all(&old)?;
        }
        fa::remove_dir_all(&path)
    })?;
    forget_names(&id);
    Ok(json!({"id": id}))
}

/// The `id` of a library that can be added or removed.
fn user_id(cmd: &str, p: &Value) -> Result<String> {
    let id = req_string(cmd, p, "id")?;
    if !is_name(&id) {
        return Err(bad(cmd, "`id` is 1 to 64 lowercase letters, digits and -"));
    }
    if LIBRARIES.iter().any(|l| l.id == id) {
        return Err(bad(cmd, format!("`{id}` is a built-in library")));
    }
    Ok(id)
}

/// `icons.insert`: an icon as a frame of vector layers, its box at a point.
fn insert(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "icons.insert";
    let lib = lib_param(CMD, p)?;
    let variant = string(p, "variant").unwrap_or_else(|| lib.variants[0].to_string());
    let name = req_string(CMD, p, "name")?;
    let size = num(p, "size").unwrap_or(24.0);
    if !(1.0..=4096.0).contains(&size) {
        return Err(bad(CMD, "`size` is from 1 to 4096"));
    }
    let color = match string(p, "color") {
        Some(c) => Color::from_hex_or_name(&c).ok_or_else(|| bad(CMD, format!("`{c}` is not a colour")))?,
        None => Color::BLACK,
    };
    let weight = num(p, "strokeWeight");
    if weight.is_some_and(|w| !(0.0..=1000.0).contains(&w)) {
        return Err(bad(CMD, "`strokeWeight` is from 0 to 1000"));
    }
    let text = svg(lib, &variant, &name, color).map_err(|e| bad(CMD, e))?;
    let page = s.page()?;
    let parent = crate::params::opt_id(CMD, p, "parent")?;
    let into = parent.unwrap_or(page);
    let pn = s.doc()?.get(into)?;
    if !pn.kind.is_container() {
        return Err(bad(CMD, format!("{into} can't contain layers")));
    }
    let follows = pn.kind.bounds_follow_children();
    let center = s.ds().map(|d| (d.view.cx, d.view.cy)).unwrap_or((0.0, 0.0));
    // With nowhere asked for, the middle of the view; in a `parent`, its top left.
    let middle = (parent.is_none() && num(p, "x").is_none() && num(p, "y").is_none()).then_some(center);
    let doc = s.doc_mut()?;
    let space = if follows { doc.frame_relative(into) } else { figcraft_geom::Affine::IDENTITY };
    let id = figcraft_svg::import_svg(doc, text.as_bytes(), into, 0.0, 0.0, &name).map_err(|e| bad(CMD, e.to_string()))?;
    let side = doc.get(id).map(|n| n.width.max(n.height))?;
    if side > 0.0 {
        crate::cmd::arrange::scale_node(doc, id, size / side)?;
    }
    if let Some(w) = weight {
        for i in doc.subtree(id) {
            let n = doc.get_mut(i)?;
            if !n.strokes.is_empty() {
                n.stroke.weight = w;
            }
        }
    }
    let n = doc.get_mut(id)?;
    let at = match middle {
        Some((cx, cy)) => ((cx - n.width / 2.0).round(), (cy - n.height / 2.0).round()),
        None => (num(p, "x").unwrap_or(0.0), num(p, "y").unwrap_or(0.0)),
    };
    n.transform = space.inverse() * figcraft_geom::Affine::translate(at);
    s.set_selection(vec![id]);
    Ok(json!({"id": id}))
}

/// The icon library commands.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "icons.libraries",
            "Icon libraries",
            "{}  the icon libraries (Phosphor Icons, Bootstrap Icons and added ones), whether each is downloaded, and whether downloading them is turned on → {allowed, libraries: [{id, name, licence, variants, installed, state?: downloading|failed, done?, total?, error?}]}",
            false,
            |_, _| Ok(json!({"allowed": downloads_allowed(), "libraries": libraries().into_iter().map(state_json).collect::<Vec<_>>()}))
        ),
        spec!(
            "icons.download",
            "Download icon library",
            "{library}  downloads an icon library (a pinned, checksum-verified npm archive) on a thread of its own and unpacks its SVGs into FigCraft's icons folder; refused while the user has downloading icons turned off (only the user turns it on, with Download in the Icons tab). Call again or call icons.libraries to see its progress → {id, name, installed, state?: downloading|failed, done?, total?, error?}",
            false,
            download
        ),
        spec!(
            "icons.search",
            "Search icons",
            "{query? (words the name holds; empty: all), library? (default: every downloaded one), variant? (default: the library's first), limit? (default 200, at most 2000)}  icons of the downloaded libraries by name → {icons: [{library, variant, name}], total}",
            false,
            search_cmd
        ),
        spec!(
            "icons.insert",
            "Insert icon",
            "{library, name, variant? (Phosphor: regular|thin|light|bold|fill|duotone; Bootstrap: regular|fill), size? (px, 1–4096, default 24), color? (hex or CSS name, default black), strokeWeight? (px, not scaled with size; layers that have a stroke), parent? (id; default: the current page), x?, y? (the icon box's top left, relative to the parent; default: centred in the view, or 0,0 in a parent)}  places an icon as a frame of vector layers and selects it → {id}",
            true,
            insert
        ),
        spec!(
            "icons.addLibrary",
            "Add icon library",
            "{folder (its .svg files; no links; at most 256 KB each, 64 MB and 10000 files together), id (lowercase letters, digits, -; not a built-in's)}  copies them into FigCraft's icons folder as a library, replacing one of the same id → {id, icons, skipped: [files whose names aren't lowercase letters, digits, -]}",
            false,
            add_library
        ),
        spec!("icons.removeLibrary", "Remove icon library", "{id}  deletes a library added with icons.addLibrary → {id}", false, remove_library),
    ]
}

#[cfg(test)]
#[path = "icons_tests.rs"]
mod tests;
