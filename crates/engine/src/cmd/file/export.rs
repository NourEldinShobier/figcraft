use super::load::{ext, write};
use super::save::thumbnail;
use super::*;
use crate::params::{f64_of, req_targets};

/// Encode `ids` (or the page) in `format` at `scale`.
pub fn export_bytes(doc: &Document, ids: &[NodeId], format: ExportFormat, scale: f64) -> Result<Vec<u8>> {
    export_bytes_with(doc, ids, &ExportSetting { format, ..Default::default() }, scale)
}

/// The page area exporting `ids` with `setting` covers: what they paint (a clipping frame's own
/// area), or their boxes with "include bounding box" and for slices. Hidden layers paint nothing,
/// so they take no room next to visible ones (a hidden-only export keeps its own area).
pub fn export_area(doc: &Document, ids: &[NodeId], setting: &ExportSetting) -> Option<figcraft_geom::Rect> {
    let any_visible = ids.iter().any(|i| doc.node(*i).is_some_and(|n| n.visible));
    ids.iter()
        .filter_map(|i| {
            let node = doc.node(*i);
            let slice = node.is_some_and(|n| matches!(n.kind, NodeKind::Slice));
            if setting.include_bounding_box || slice {
                doc.world_bounds(*i)
            } else if any_visible && node.is_some_and(|n| !n.visible) {
                None
            } else {
                figcraft_render::export_bounds(doc, *i)
            }
        })
        .reduce(|a, b| a.union(b))
}

/// What an export of `ids` draws, bottom to top: the layers themselves, or (contents only off)
/// every top-level layer of their page, so whatever shows in the area is in. A slice paints nothing
/// itself: with contents only on, a slice inside a frame or group draws that frame or group, and a
/// slice anywhere else draws every top-level layer of its page.
pub fn drawn_layers(doc: &Document, ids: &[NodeId], setting: &ExportSetting) -> Vec<NodeId> {
    let Some(page) = ids.first().and_then(|i| doc.page_of(*i)).and_then(|p| doc.node(p)) else {
        return crate::cmd::edit::z_sorted(doc, ids);
    };
    if !setting.contents_only {
        return page.children.clone();
    }
    let mut own = Vec::with_capacity(ids.len());
    for &i in ids {
        if !doc.node(i).is_some_and(|n| matches!(n.kind, NodeKind::Slice)) {
            own.push(i);
            continue;
        }
        match slice_container(doc, i) {
            Some(c) => own.push(c),
            None => return page.children.clone(),
        }
    }
    own.sort_unstable();
    own.dedup();
    crate::cmd::edit::z_sorted(doc, &crate::cmd::edit::roots(doc, &own))
}

/// The top-level layers of the page of `ids`, bottom to top: what a background blur or glass in an
/// export of `ids` reads from (empty when `ids` are on no page).
pub fn backdrop_layers(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    ids.first().and_then(|i| doc.page_of(*i)).and_then(|p| doc.node(p)).map(|p| p.children.clone()).unwrap_or_default()
}

/// The frame or group a slice sits in: None on the page or in a section.
fn slice_container(doc: &Document, slice: NodeId) -> Option<NodeId> {
    let parent = doc.node(slice)?.parent?;
    doc.node(parent).is_some_and(|p| p.kind.is_frame_like() || matches!(p.kind, NodeKind::Group)).then_some(parent)
}

/// [`export_bytes`] with an export setting's format and options (its size is `scale`: see
/// [`export_scale`]): contents only, include bounding box, the SVG, PDF and Vector Drawable options.
pub fn export_bytes_with(doc: &Document, ids: &[NodeId], setting: &ExportSetting, scale: f64) -> Result<Vec<u8>> {
    export_file(doc, ids, setting, scale).map(|(bytes, _)| bytes)
}

/// What Copy as PNG puts on the clipboard: the layers together, at 2x (in the document's colour
/// profile; the clipboard wants sRGB).
pub fn copy_png(doc: &Document, ids: &[NodeId]) -> Option<figcraft_render::Pixmap> {
    let area = export_area(doc, ids, &ExportSetting::default())?;
    figcraft_render::render_area(doc, &crate::cmd::edit::z_sorted(doc, ids), area, 2.0)
}

pub(super) fn export(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "file.export";
    let whole_file = match string(p, "format") {
        Some(f) => f.to_ascii_lowercase(),
        None => string(p, "path").map(|pp| ext(&pp)).unwrap_or_default(),
    };
    match whole_file.as_str() {
        "fig" => return export_fig(s, p),
        "penpot" => return export_penpot(s, p),
        _ => {}
    }
    let doc = s.doc()?;
    let ids = export_ids(s, p)?;
    let mut setting = export_setting(cmd, ExportSetting::default(), p)?;
    if string(p, "format").is_none()
        && let Some(f) = string(p, "path").and_then(|pp| ExportFormat::from_ext(&ext(&pp)))
    {
        setting.format = f;
    }
    let scale = match size_param(cmd, p)? {
        Some(_) => export_scale(doc, &ids, &setting),
        None => num_or(p, "scale", 1.0).clamp(0.01, ExportSize::MAX_SCALE),
    };
    let format = setting.format;
    let icon = icon_preset_param(cmd, p)?;
    let cvd = crate::cmd::a11y::cvd_param(cmd, p)?;
    if cvd.is_some() && format != ExportFormat::Png {
        return Err(bad(cmd, "cvd: PNG exports only"));
    }
    let (mut bytes, warnings) = export_one(doc, &ids, &setting, scale, icon.as_ref())?;
    if let Some(c) = cvd {
        bytes = crate::cmd::a11y::simulate_png(cmd, &bytes, c)?;
    }
    let mut out = match string(p, "path") {
        Some(path) => {
            if let Some(parent) = std::path::Path::new(&path).parent().filter(|d| !d.as_os_str().is_empty()) {
                crate::file_access::create_dir_all(parent)?;
            }
            write(&path, &bytes)?;
            json!({"path": path, "bytes": bytes.len(), "format": format.ext()})
        }
        None => json!({"format": format.ext(), "data": base64::engine::general_purpose::STANDARD.encode(&bytes)}),
    };
    // Android Vector Drawables say what they changed or left out (an empty list when nothing).
    if format == ExportFormat::VectorDrawable {
        out["warnings"] = json!(warnings);
    }
    Ok(out)
}

/// The whole document as a `.fig` file (experimental: only round trips through our own importer
/// are verified), with the warnings about what was left out.
pub(super) fn export_fig(s: &mut Session, p: &Value) -> Result<Value> {
    let doc = s.doc()?;
    let (bytes, warnings) = fig_bytes(doc)?;
    match string(p, "path") {
        Some(path) => {
            write(&path, &bytes)?;
            Ok(json!({"path": path, "bytes": bytes.len(), "format": "fig", "warnings": warnings}))
        }
        None => Ok(json!({"format": "fig", "data": base64::engine::general_purpose::STANDARD.encode(&bytes), "warnings": warnings})),
    }
}

fn export_penpot(s: &mut Session, p: &Value) -> Result<Value> {
    let (bytes, warnings) = penpot_bytes(s.doc()?)?;
    match string(p, "path") {
        Some(path) => {
            write(&path, &bytes)?;
            Ok(json!({"path": path, "bytes": bytes.len(), "format": "penpot", "warnings": warnings}))
        }
        None => Ok(json!({"format": "penpot", "data": base64::engine::general_purpose::STANDARD.encode(&bytes), "warnings": warnings})),
    }
}

pub fn penpot_bytes(doc: &Document) -> Result<(Vec<u8>, Vec<String>)> {
    figcraft_format::penpot::export(doc).map_err(|e| EngineError::Other(e.to_string()))
}

/// `doc` as a `.fig` file (with a thumbnail) and the warnings about what was left out.
pub fn fig_bytes(doc: &Document) -> Result<(Vec<u8>, Vec<String>)> {
    figcraft_format::fig::export(doc, thumbnail(doc).as_deref()).map_err(|e| EngineError::Other(e.to_string()))
}

/// The scale that gives `ids` (their export area together) `setting`'s export size.
pub fn export_scale(doc: &Document, ids: &[NodeId], setting: &ExportSetting) -> f64 {
    // Size-based exports ask for bounds before encoding. Let encoding report the depth error
    // without entering a recursive bounds walk here; SVG/PDF do not use this raster scale.
    if setting.format.is_vector() && figcraft_render::check_export_depth(doc, ids).is_err() {
        return 1.0;
    }
    export_area(doc, ids, setting).map_or(1.0, |b| setting.size.scale_for(b.width(), b.height()))
}

/// `e` with the `size` ("2x", "512w", "512h" or `{by, value}`), `suffix`, `format` and the
/// format options (`quality`, `vdCompat`, PDF print options, the SVG flags) that `p` sets.
pub(in crate::cmd) fn export_setting(cmd: &str, mut e: ExportSetting, p: &Value) -> Result<ExportSetting> {
    if let Some(size) = size_param(cmd, p)? {
        e.size = size;
    }
    if let Some(s) = string(p, "suffix") {
        e.suffix = s.chars().filter(|c| !c.is_control()).take(200).collect();
    }
    if let Some(f) = string(p, "format") {
        e.format = ExportFormat::from_ext(&f).ok_or_else(|| bad(cmd, "format: png|jpg|svg|pdf|webp|xml"))?;
    }
    if let Some(c) = vd_compat_param(cmd, p)? {
        e.vd_compat = c;
    }
    if let Some(c) = color_profile_param(cmd, p)? {
        e.color_profile = c;
    }
    if let Some(q) = quality_param(cmd, p)? {
        e.quality = q;
    }
    e.print = print_param(cmd, p, e.print)?;
    for (key, slot) in [
        ("contentsOnly", &mut e.contents_only),
        ("includeBoundingBox", &mut e.include_bounding_box),
        ("svgOutlineText", &mut e.svg_outline_text),
        ("svgIdAttribute", &mut e.svg_id_attribute),
        ("svgSimplifyStroke", &mut e.svg_simplify_stroke),
    ] {
        match get(p, key) {
            None | Some(Value::Null) => {}
            Some(v) => *slot = bool_of(v).ok_or_else(|| bad(cmd, format!("{key}: true or false")))?,
        }
    }
    Ok(e)
}

/// The JPG `quality` `p` passes: a whole number from 1 to 100 (anything else is an error).
fn quality_param(cmd: &str, p: &Value) -> Result<Option<u8>> {
    let Some(v) = get(p, "quality") else { return Ok(None) };
    let q = if v.is_boolean() { None } else { f64_of(v) };
    match q.filter(|q| q.fract() == 0.0 && (1.0..=100.0).contains(q)) {
        Some(q) => Ok(Some(q as u8)),
        None => Err(bad(cmd, "quality: a whole number from 1 to 100 (JPG)")),
    }
}

/// Whether `p` sets any PDF print option.
fn has_print_param(p: &Value) -> bool {
    ["bleed", "cropMarks", "bleedMarks", "cmyk"].iter().any(|k| get(p, k).is_some_and(|v| !v.is_null()))
}

/// `base` with the PDF print options `p` sets: `bleed` (points, or a length like "3mm" or
/// "0.125in"), `cropMarks`, `bleedMarks`, `cmyk`.
pub(in crate::cmd) fn print_param(cmd: &str, p: &Value, mut base: PrintSettings) -> Result<PrintSettings> {
    match get(p, "bleed") {
        None | Some(Value::Null) => {}
        Some(v) => {
            let pt = match v {
                Value::String(s) => PrintSettings::parse_length(s),
                v => v.as_f64().filter(|n| n.is_finite() && *n >= 0.0),
            };
            base.bleed = pt
                .filter(|b| *b <= PrintSettings::MAX_BLEED)
                .ok_or_else(|| bad(cmd, "bleed: points, or a length like \"3mm\" or \"0.125in\" (up to 144 pt, 2 in)"))?;
        }
    }
    for (key, slot) in [("cropMarks", &mut base.crop_marks), ("bleedMarks", &mut base.bleed_marks), ("cmyk", &mut base.cmyk)] {
        match get(p, key) {
            None | Some(Value::Null) => {}
            Some(v) => *slot = bool_of(v).ok_or_else(|| bad(cmd, format!("{key}: true or false")))?,
        }
    }
    Ok(base)
}

/// An export size passed as `size`: "2x", "512w", "512h", a number (scale) or `{by, value}`.
fn size_param(cmd: &str, p: &Value) -> Result<Option<ExportSize>> {
    let size = match get(p, "size") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) => ExportSize::parse(s),
        Some(Value::Number(n)) => n.as_f64().and_then(|value| ExportSize::Scale { value }.checked()),
        Some(v) => serde_json::from_value::<ExportSize>(v.clone()).ok().and_then(ExportSize::checked),
    };
    size.map(Some).ok_or_else(|| bad(cmd, "size: 2x, 512w or 512h (or {by: scale|width|height, value})"))
}

/// Most files one `file.exportLayers` writes.
const MAX_EXPORT_FILES: usize = 1000;

/// Most bytes the files of one zip export add up to: the files, the archive and its base64 copy
/// are all in memory at once (in the browser too).
const MAX_ZIP_BYTES: usize = 256 << 20;

/// Keep `bytes` as zip member `name`, unless the members would pass `limit` bytes together.
pub(super) fn add_member<'a>(members: &mut Vec<(&'a str, Vec<u8>)>, name: &'a str, bytes: Vec<u8>, limit: usize) -> Result<()> {
    let total = members.iter().map(|(_, b)| b.len()).sum::<usize>().saturating_add(bytes.len());
    if total > limit {
        let mb = limit >> 20;
        return Err(bad("file.exportLayers", format!("the files would pass {mb} MB as one zip: export fewer layers at a time, or to a folder")));
    }
    members.push((name, bytes));
    Ok(())
}

/// One file of a layer export: the layer, its setting and the file name.
pub struct ExportJob {
    pub id: NodeId,
    pub setting: ExportSetting,
    pub file: String,
}

/// The files exporting `ids` with their export settings makes, with unique names (repeats get
/// " 2", " 3"…). Layers without settings make none.
pub fn export_jobs(doc: &Document, ids: &[NodeId]) -> Vec<ExportJob> {
    jobs_for(ids.iter().filter_map(|i| Some((*i, doc.node(*i)?.exports.clone()))), doc)
}

/// The files exporting each layer with the settings beside it makes (see [`export_jobs`]).
pub fn jobs_for(items: impl IntoIterator<Item = (NodeId, Vec<ExportSetting>)>, doc: &Document) -> Vec<ExportJob> {
    let mut used = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for (id, settings) in items {
        let Some(n) = doc.node(id) else { continue };
        let base = export_path(&n.name);
        for e in settings {
            if out.len() >= MAX_EXPORT_FILES {
                return out;
            }
            let stem = crate::file_access::escape_device_names(&format!("{base}{}", safe_file_name(&e.file_suffix())));
            let ext = e.format.ext();
            let file =
                (1..).map(|k| if k == 1 { format!("{stem}.{ext}") } else { format!("{stem} {k}.{ext}") }).find(|f| used.insert(f.to_lowercase()));
            if let Some(file) = file {
                out.push(ExportJob { id, setting: e, file });
            }
        }
    }
    out
}

/// The file path a layer name exports to, without extension: each `/` makes a folder; `.` and
/// `..` segments are dropped, so it stays inside the export folder.
fn export_path(name: &str) -> String {
    let parts: Vec<String> = name
        .split('/')
        .map(|seg| safe_file_name(seg).trim().trim_end_matches(['.', ' ']).to_string())
        .filter(|seg| !seg.is_empty())
        .take(32)
        .collect();
    if parts.is_empty() { "Untitled".into() } else { parts.join("/") }
}

/// Characters no file name may contain (path separators and ones file systems reject).
pub(crate) const FORBIDDEN_FILE_NAME_CHARS: &str = "/\\:*?\"<>|";

/// `name` without path separators and characters file systems reject (`/ \ : * ? " < > |` and
/// control characters become `_`); everything else is kept, up to the first 200 characters.
/// `figcraft-cli export` names its files by this rule too (and keeps at most 100 characters before
/// the number and extension it adds).
pub fn safe_file_name(name: &str) -> String {
    name.chars().take(200).map(|c| if c.is_control() || FORBIDDEN_FILE_NAME_CHARS.contains(c) { '_' } else { c }).collect()
}

/// Layers on `page` that have export settings (document order).
pub fn exportable_layers(doc: &Document, page: NodeId) -> Vec<NodeId> {
    doc.subtree(page).into_iter().skip(1).filter(|i| doc.node(*i).is_some_and(|n| !n.exports.is_empty())).collect()
}

/// Named layers (`ids` / `id`), checked like other commands; empty when none are named, so the
/// caller can fall back to its default instead of silently dropping a bad id.
/// The layers an export of `p` draws: its `ids`, else the selection, else the page's top-level
/// layers (`file.export`, and the window's `ui.render`).
pub fn export_ids(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    let ids = export_targets("file.export", s, p)?;
    if !ids.is_empty() {
        return Ok(ids);
    }
    Ok(s.doc()?.get(s.page()?)?.children.clone())
}

fn export_targets(cmd: &str, s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    let named = match get(p, "ids") {
        Some(Value::Array(a)) if !a.is_empty() => true,
        Some(Value::Array(_) | Value::Null) | None => get(p, "id").is_some_and(|v| !v.is_null()),
        Some(_) => true,
    };
    if named { req_targets(cmd, s, p) } else { Ok(targets(s, p)) }
}

/// Write `bytes` as `name` into `dir`, keep it for the zip, or put it in `f` as base64 `data`.
fn deliver<'a>(dir: Option<&str>, zip: bool, members: &mut Vec<(&'a str, Vec<u8>)>, name: &'a str, bytes: Vec<u8>, f: &mut Value) -> Result<()> {
    match dir {
        Some(d) => {
            let path = std::path::Path::new(d).join(name);
            // A layer name with slashes (or a layout) exports into folders.
            if let Some(parent) = path.parent() {
                let _ = crate::file_access::create_dir_all(parent);
            }
            let path = path.to_string_lossy().to_string();
            write(&path, &bytes)?;
            f["path"] = json!(path);
        }
        None if zip => add_member(members, name, bytes, MAX_ZIP_BYTES)?,
        None => f["data"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes)),
    }
    Ok(())
}

pub(super) fn export_layers(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "file.exportLayers";
    let doc = s.doc()?;
    let assets = boolean(p, "assets").unwrap_or(false);
    let mut ids = export_targets(cmd, s, p)?;
    if ids.is_empty() {
        ids = if assets { vec![s.page()?] } else { exportable_layers(doc, s.page()?) };
    }
    let layout = super::app_layout::layout_param(cmd, p)?;
    if assets && layout.is_some() {
        return Err(bad(cmd, "assets and layout don't go together: pick the layers to export with ids"));
    }
    let (jobs, extra) = match layout {
        Some(l) => super::app_layout::layout_jobs(doc, &ids, l, MAX_EXPORT_FILES),
        None if assets => (crate::devinspect::asset_jobs(doc, &ids), Vec::new()),
        None => (export_jobs(doc, &ids), Vec::new()),
    };
    if jobs.is_empty() {
        return Err(EngineError::Disabled(cmd.into(), "no export settings (add one with export.add)".into()));
    }
    let dir = string(p, "dir");
    // The browser saves one download at a time: several files go as one zip (#969).
    let zip = dir.is_none() && boolean(p, "zip").unwrap_or(false);
    let mut members = Vec::new();
    // Print options passed here stand in for every PDF setting's own.
    let print = has_print_param(p).then(|| print_param(cmd, p, PrintSettings::default())).transpose()?;
    // And a compatibility mode for every Android Vector Drawable.
    let compat = vd_compat_param(cmd, p)?;
    // And a color profile for every PNG, JPG and WebP.
    let profile = color_profile_param(cmd, p)?;
    let mut files = Vec::with_capacity(jobs.len());
    for job in &jobs {
        let setting = ExportSetting {
            print: print.unwrap_or(job.setting.print),
            vd_compat: compat.unwrap_or(job.setting.vd_compat),
            color_profile: profile.unwrap_or(job.setting.color_profile),
            ..job.setting.clone()
        };
        let scale = export_scale(doc, &[job.id], &setting);
        let (bytes, warnings) = export_file(doc, &[job.id], &setting, scale)?;
        let mut f = json!({"name": job.file, "id": job.id, "bytes": bytes.len()});
        if setting.format == ExportFormat::VectorDrawable {
            f["warnings"] = json!(warnings);
        }
        deliver(dir.as_deref(), zip, &mut members, &job.file, bytes, &mut f)?;
        files.push(f);
    }
    // Files a layout adds beside the images (an iOS image set's Contents.json).
    for (name, bytes) in &extra {
        let mut f = json!({"name": name, "bytes": bytes.len()});
        deliver(dir.as_deref(), zip, &mut members, name, bytes.clone(), &mut f)?;
        files.push(f);
    }
    let with_settings: std::collections::BTreeSet<NodeId> = jobs.iter().map(|j| j.id).collect();
    let mut r = json!({"files": files, "skipped": ids.len().saturating_sub(with_settings.len())});
    if zip {
        let archive = figcraft_format::zip_files(members.iter().map(|(n, b)| (*n, b.as_slice()))).map_err(|e| EngineError::Other(e.to_string()))?;
        r["data"] = json!(base64::engine::general_purpose::STANDARD.encode(&archive));
    }
    Ok(r)
}

const MAX_ASSET_FILES: usize = 200;

/// Every layer under a root with saved export settings, written to `dir` in one call, with a `manifest.json`.
pub(super) fn export_assets(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "export.assets";
    const KEYS: &[&str] = &["root", "dir", "overwrite", "limit"];
    if let Some(o) = p.as_object()
        && let Some(k) = o.keys().find(|k| !KEYS.contains(&k.as_str()))
    {
        return Err(bad(cmd, format!("unknown key `{k}` (known: {})", KEYS.join(", "))));
    }
    let dir = match get(p, "dir") {
        Some(Value::String(d)) if !d.trim().is_empty() => d.clone(),
        _ => return Err(bad(cmd, "`dir` (the folder to write into, a string) is required")),
    };
    let overwrite = match get(p, "overwrite") {
        None | Some(Value::Null) => false,
        Some(v) => bool_of(v).ok_or_else(|| bad(cmd, "`overwrite` must be true or false"))?,
    };
    let limit = match get(p, "limit") {
        None | Some(Value::Null) => MAX_ASSET_FILES,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=MAX_ASSET_FILES as u64).contains(n))
            .ok_or_else(|| bad(cmd, format!("`limit` must be an integer from 1 to {MAX_ASSET_FILES}")))? as usize,
    };
    let doc = s.doc()?;
    let root = match crate::params::opt_id(cmd, p, "root")? {
        Some(r) if doc.node(r).is_some() => r,
        Some(_) => return Err(bad(cmd, "`root` is not a layer of the document")),
        None => s.page()?,
    };
    let ids: Vec<NodeId> = doc.subtree(root).into_iter().filter(|i| doc.node(*i).is_some_and(|n| !n.is_page() && !n.exports.is_empty())).collect();
    let jobs = export_jobs(doc, &ids);
    if jobs.is_empty() {
        return Err(EngineError::Disabled(cmd.into(), "no layer under the root has export settings (add one with export.add)".into()));
    }
    if jobs.len() > limit {
        return Err(bad(cmd, format!("{} files would be written, over the limit of {limit}: pass a smaller `root`", jobs.len())));
    }
    let base = std::path::Path::new(&dir);
    let target = |name: &str| base.join(name).to_string_lossy().to_string();
    if !overwrite {
        let clash: Vec<String> = jobs
            .iter()
            .map(|j| j.file.as_str())
            .chain(["manifest.json"])
            .filter(|n| crate::file_access::exists(target(n)))
            .map(str::to_string)
            .take(5)
            .collect();
        if !clash.is_empty() {
            return Err(bad(cmd, format!("already in `dir`: {} (pass overwrite: true)", clash.join(", "))));
        }
    }
    let mut files = Vec::with_capacity(jobs.len());
    let mut outputs = Vec::with_capacity(jobs.len());
    for job in &jobs {
        let scale = export_scale(doc, &[job.id], &job.setting);
        let (bytes, _) = export_file(doc, &[job.id], &job.setting, scale)?;
        files.push(json!({"name": job.file, "id": job.id, "format": job.setting.format.ext(), "scale": scale, "bytes": bytes.len()}));
        outputs.push(bytes);
    }
    crate::file_access::create_dir_all(base)?;
    for (job, bytes) in jobs.iter().zip(&outputs) {
        let path = target(&job.file);
        // A layer name with slashes exports into folders.
        if let Some(parent) = std::path::Path::new(&path).parent() {
            crate::file_access::create_dir_all(parent)?;
        }
        write(&path, bytes)?;
    }
    let manifest = serde_json::to_vec_pretty(&json!({"files": files})).map_err(|e| EngineError::Other(e.to_string()))?;
    let manifest_path = target("manifest.json");
    write(&manifest_path, &manifest)?;
    for (f, job) in files.iter_mut().zip(&jobs) {
        f["path"] = json!(target(&job.file));
    }
    Ok(json!({"dir": dir, "written": files.len(), "files": files, "manifest": manifest_path}))
}

/// The SVG icon preset (`iconPreset: true`): baked transforms, no needless groups or view clips,
/// numbers to 3 decimals, the frame's box as the view box, and `currentColor` for the colour
/// `currentColor` names (`true`: the icon's only colour; or a hex colour).
pub(in crate::cmd) struct IconPreset {
    current_color: Option<String>,
}

pub(in crate::cmd) fn icon_preset_param(cmd: &str, p: &Value) -> Result<Option<IconPreset>> {
    let on = match get(p, "iconPreset") {
        None | Some(Value::Null) => false,
        Some(v) => bool_of(v).ok_or_else(|| bad(cmd, "iconPreset: true or false"))?,
    };
    let current_color = match get(p, "currentColor") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => None,
        Some(Value::Bool(true)) => Some("auto".to_string()),
        Some(v) => Some(color_of(v).ok_or_else(|| bad(cmd, "currentColor: true, or a colour like \"#111111\""))?.to_css_hex()),
    };
    if current_color.is_some() && !on {
        return Err(bad(cmd, "`currentColor` needs `iconPreset: true`"));
    }
    Ok(on.then_some(IconPreset { current_color }))
}

/// [`export_file`], with the icon preset applied to an SVG.
pub(in crate::cmd) fn export_one(
    doc: &Document,
    ids: &[NodeId],
    setting: &ExportSetting,
    scale: f64,
    icon: Option<&IconPreset>,
) -> Result<(Vec<u8>, Vec<String>)> {
    match icon {
        Some(icon) if setting.format == ExportFormat::Svg => {
            let setting = ExportSetting { include_bounding_box: true, ..setting.clone() };
            let (bytes, warnings) = export_file(doc, ids, &setting, scale)?;
            let svg = figcraft_svg::icon_preset(&String::from_utf8_lossy(&bytes), icon.current_color.as_deref());
            Ok((svg.into_bytes(), warnings))
        }
        _ => export_file(doc, ids, setting, scale),
    }
}

const MAX_MANY_FILES: usize = 1000;

/// A scale as it reads in a file name: `2`, `1.5`.
fn scale_label(scale: f64) -> String {
    if scale.fract() == 0.0 { format!("{}", scale as i64) } else { format!("{scale}") }
}

/// `name` made unique among `taken` by numbering it before the extension (`icon 2.png`).
/// Names compare in lowercase (`Icon.png` and `icon.png` are one file on Windows and macOS);
/// `taken` holds the lowercase form and the returned name keeps its case.
fn unique_name(name: String, taken: &mut std::collections::HashSet<String>) -> String {
    if taken.insert(name.to_lowercase()) {
        return name;
    }
    let (stem, dot_ext) = match name.rfind('.') {
        Some(i) => name.split_at(i),
        None => (name.as_str(), ""),
    };
    (2..).map(|n| format!("{stem} {n}{dot_ext}")).find(|candidate| taken.insert(candidate.to_lowercase())).unwrap_or(name)
}

/// Each layer of `ids` on its own in every format and scale, no per-layer export settings needed.
pub(super) fn export_many(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "file.exportMany";
    const KEYS: &[&str] = &[
        "ids",
        "id",
        "formats",
        "scales",
        "naming",
        "flatten",
        "dir",
        "skipUnchanged",
        "iconPreset",
        "currentColor",
        "svgOutlineText",
        "svgIdAttribute",
        "svgSimplifyStroke",
        "contentsOnly",
        "includeBoundingBox",
        "bleed",
        "cropMarks",
        "bleedMarks",
        "cmyk",
        "vdCompat",
        "format",
        "suffix",
    ];
    if let Some(o) = p.as_object()
        && let Some(k) = o.keys().find(|k| !KEYS.contains(&k.as_str()))
    {
        return Err(bad(cmd, format!("unknown key `{k}` (known: {})", KEYS.join(", "))));
    }
    let flatten = boolean(p, "flatten").unwrap_or(false);
    let doc = s.doc()?;
    let mut ids = targets(s, p);
    if ids.is_empty() {
        ids = doc.get(s.page()?)?.children.clone();
    }
    let formats: Vec<ExportFormat> = match get(p, "formats") {
        None | Some(Value::Null) => vec![ExportFormat::Png],
        Some(Value::Array(a)) if !a.is_empty() && a.len() <= 8 => a
            .iter()
            .map(|f| f.as_str().and_then(ExportFormat::from_ext).ok_or_else(|| bad(cmd, "`formats` entries: png|jpg|svg|pdf|webp|xml")))
            .collect::<Result<_>>()?,
        Some(_) => return Err(bad(cmd, "`formats` must be a list of 1 to 8 of png|jpg|svg|pdf|webp|xml")),
    };
    let scales: Vec<f64> = match get(p, "scales") {
        None | Some(Value::Null) => vec![1.0],
        Some(Value::Array(a)) if !a.is_empty() && a.len() <= 16 => a
            .iter()
            .map(|v| f64_of(v).filter(|n| n.is_finite() && *n > 0.0 && *n <= ExportSize::MAX_SCALE))
            .collect::<Option<_>>()
            .ok_or_else(|| bad(cmd, format!("`scales` entries must be numbers above 0 and up to {}", ExportSize::MAX_SCALE)))?,
        Some(_) => return Err(bad(cmd, "`scales` must be a list of 1 to 16 numbers")),
    };
    let naming = match get(p, "naming") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_str().ok_or_else(|| bad(cmd, "`naming` must be a string like \"{name}@{scale}x.{ext}\""))?.to_string()),
    };
    let base = export_setting(cmd, ExportSetting::default(), p)?;
    let icon = icon_preset_param(cmd, p)?;
    let jobs_per_layer: usize = formats.iter().map(|f| if f.is_vector() { 1 } else { scales.len() }).sum();
    if ids.len().saturating_mul(jobs_per_layer) > MAX_MANY_FILES {
        return Err(bad(cmd, format!("more than {MAX_MANY_FILES} files; export fewer layers, formats or scales")));
    }
    let dir = string(p, "dir");
    let skip_unchanged = boolean(p, "skipUnchanged").unwrap_or(false);
    let mut taken = std::collections::HashSet::new();
    let (mut files, mut data) = (Vec::new(), serde_json::Map::new());
    for &layer in &ids {
        let node = doc.get(layer)?;
        for &format in &formats {
            // SVG and PDF don't scale: one file.
            let own_scales = if format.is_vector() { &scales[..1] } else { &scales[..] };
            for &scale in own_scales {
                let template = naming
                    .clone()
                    .unwrap_or_else(|| if !format.is_vector() && scales.len() > 1 { "{name}@{scale}x.{ext}" } else { "{name}.{ext}" }.to_string());
                let shown = if format.is_vector() { 1.0 } else { scale };
                let layer_name = if flatten { node.name.replace('/', "_") } else { node.name.clone() };
                let layer_key = node.key().map_or_else(|| layer_name.clone(), |k| if flatten { k.replace('/', "_") } else { k.to_string() });
                let name = template
                    .replace("{name}", &layer_name)
                    .replace("{key}", &layer_key)
                    .replace("{id}", &layer.to_string())
                    .replace("{scale}", &scale_label(shown))
                    .replace("{format}", format.ext())
                    .replace("{ext}", format.ext());
                let name = unique_name(export_path(&name), &mut taken);
                let setting = ExportSetting { format, ..base.clone() };
                let (bytes, warnings) = export_one(doc, &[layer], &setting, scale, icon.as_ref())?;
                let mut f = json!({"name": name, "id": layer, "format": format.ext(), "scale": shown, "bytes": bytes.len()});
                if format == ExportFormat::VectorDrawable {
                    f["warnings"] = json!(warnings);
                }
                match &dir {
                    Some(d) => {
                        let path = std::path::Path::new(d).join(&name);
                        if let Some(parent) = path.parent() {
                            let _ = crate::file_access::create_dir_all(parent);
                        }
                        let path = path.to_string_lossy().to_string();
                        if skip_unchanged && crate::file_access::read_capped(&path, bytes.len() as u64).is_ok_and(|old| old == bytes) {
                            f["unchanged"] = json!(true);
                        } else {
                            write(&path, &bytes)?;
                        }
                        f["path"] = json!(path);
                    }
                    None => {
                        data.insert(name, json!(base64::engine::general_purpose::STANDARD.encode(&bytes)));
                    }
                }
                files.push(f);
            }
        }
    }
    let mut r = json!({"files": files});
    if dir.is_none() {
        r["data"] = Value::Object(data);
    }
    Ok(r)
}

/// A PDF with one page per group of layers (an sRGB document), titled after the file; `area`
/// sizes a single page to that page area instead of the layers' bounds.
pub(super) fn pdf_bytes(doc: &Document, groups: &[Vec<NodeId>], print: &PrintSettings, area: Option<figcraft_geom::Rect>) -> Result<Vec<u8>> {
    let opts = figcraft_pdf::PdfOptions { title: Some(doc.name.clone()), print: *print, area, ..Default::default() };
    figcraft_pdf::export_groups(doc, groups, &opts).map_err(|e| EngineError::Other(e.to_string()))
}

/// Every top-level frame of `page` (reading order) as one PDF page each, and the page count.
pub fn frames_pdf(doc: &Document, page: NodeId, print: &PrintSettings) -> Result<(Vec<u8>, usize)> {
    let mut frames = doc.top_frames(page);
    frames.retain(|f| doc.node(*f).is_some_and(|n| n.visible));
    if frames.is_empty() {
        return Err(EngineError::Disabled("file.exportFramesPdf".into(), "the page has no visible frames".into()));
    }
    let groups: Vec<Vec<NodeId>> = frames.iter().map(|f| vec![*f]).collect();
    Ok((pdf_bytes(&doc.in_srgb(), &groups, print, None)?, frames.len()))
}

/// Every top-level frame of a page (reading order), one PDF page each.
pub(super) fn export_frames_pdf(s: &mut Session, p: &Value) -> Result<Value> {
    let doc = s.doc()?;
    let page = match id(p, "page") {
        Some(pg) if doc.node(pg).is_some_and(Node::is_page) => pg,
        Some(_) => return Err(bad("file.exportFramesPdf", "`page` is not a page")),
        None => s.page()?,
    };
    let print = print_param("file.exportFramesPdf", p, PrintSettings::default())?;
    let (bytes, pages) = frames_pdf(doc, page, &print)?;
    match string(p, "path") {
        Some(path) => {
            write(&path, &bytes)?;
            Ok(json!({"path": path, "bytes": bytes.len(), "pages": pages}))
        }
        None => Ok(json!({"format": "pdf", "pages": pages, "data": base64::engine::general_purpose::STANDARD.encode(&bytes)})),
    }
}

#[cfg(test)]
mod filename_tests {
    use super::*;

    #[test]
    fn export_jobs_escape_device_names_after_suffixes_and_before_numbering() {
        let mut doc = Document::new("Export names");
        let page = doc.first_page().unwrap();
        let cases = [
            ("C", "ON", "_CON.png"),
            ("_con", "", "_con 2.png"),
            ("CON/icon", "", "_CON/icon.png"),
            ("Home", "CON", "HomeCON.png"),
            ("COM", "1", "_COM1.png"),
            ("COM1", "@2x", "COM1@2x.png"),
        ];
        let items: Vec<_> = cases
            .iter()
            .map(|(name, suffix, _)| {
                let id = doc.create(page, NodeKind::Frame, name, 0.0, 0.0, 10.0, 10.0).unwrap();
                (id, vec![ExportSetting { suffix: (*suffix).into(), ..Default::default() }])
            })
            .collect();
        let files: Vec<_> = jobs_for(items, &doc).into_iter().map(|job| job.file).collect();
        assert_eq!(files, cases.map(|(_, _, expected)| expected));
    }

    #[test]
    fn many_file_names_that_differ_only_in_case_do_not_collide() {
        let mut taken = std::collections::HashSet::new();
        let first = unique_name("Icon.png".into(), &mut taken);
        let second = unique_name("icon.png".into(), &mut taken);
        assert_eq!(first, "Icon.png");
        assert_ne!(second.to_lowercase(), first.to_lowercase());
        assert!(second.starts_with("icon"), "keeps the written case: {second}");
    }
}
