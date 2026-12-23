//! A layer link (`figcraft://node/<id>?file=<path>`) clicked in a browser or Explorer, naming a file
//! that is not open: the app asks first ("Open <file>?" with the full path), and only on Open reads
//! the file on a worker (the same path as any other open) and jumps to the layer.

use figcraft_engine::Session;
use figcraft_engine::cmd::file::{link_file, same_open_file};
use serde_json::json;

use crate::i18n::{tr, trf};
use crate::theme::{Tokens, semibold};
use crate::{FigApp, widgets};

/// A link waiting for its answer, or for its file to finish opening.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub link: String,
    /// The file's canonical path.
    pub path: String,
}

#[derive(Default)]
pub struct State {
    /// The question on screen.
    pub confirm: Option<Request>,
    /// Confirmed: the files are opening, and each link goes to its layer once its file is open. A
    /// second confirmed link, of this file or another, waits behind the first.
    pub jump: Vec<Request>,
}

/// What to do with a layer link from outside.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Not a layer link.
    NotALink,
    /// Names no file, or one that is open: `node.open` goes to the layer now.
    Go,
    /// Names a file that is not open: ask first.
    Ask(Request),
    /// Names a file that must not be opened, and why.
    Refuse(String),
}

pub fn classify(session: &Session, text: &str) -> Verdict {
    let t = text.trim();
    if figcraft_doc::NodeId::strip_link_prefix(t).is_none() {
        return Verdict::NotALink;
    }
    let Some((_, file)) = figcraft_doc::NodeId::parse_link(t) else { return Verdict::Go };
    let Some(file) = file else { return Verdict::Go };
    if session.docs.iter().any(|d| d.path.as_deref().is_some_and(|p| same_open_file(p, &file))) {
        return Verdict::Go;
    }
    match link_file(&file) {
        Ok(path) => Verdict::Ask(Request { link: t.to_owned(), path }),
        Err(why) => Verdict::Refuse(why),
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// The jump of a confirmed link, once its file has finished opening (or failed to, which was
/// reported already: the link is dropped).
pub fn settle(app: &mut FigApp) {
    #[cfg(not(target_arch = "wasm32"))]
    let busy = !app.opening.is_empty();
    #[cfg(target_arch = "wasm32")]
    let busy = false;
    if app.ui.node_link.jump.is_empty() || busy || !app.ui.pending_opens.is_empty() {
        return;
    }
    for req in std::mem::take(&mut app.ui.node_link.jump) {
        if app.session.docs.iter().any(|d| d.path.as_deref().is_some_and(|p| same_open_file(p, &req.path)))
            && let Some(v) = app.run("node.open", json!({"link": req.link, "file": req.path}))
            && let Some(name) = v["name"].as_str()
        {
            app.toast(name.to_owned());
        }
    }
}

/// The confirmation, then the jump.
pub fn show(app: &mut FigApp, ctx: &egui::Context) {
    settle(app);
    let Some(req) = app.ui.node_link.confirm.take() else { return };
    let t = Tokens::get(ctx);
    let (mut open, mut ok, mut cancel) = (true, false, false);
    let title = trf("Open {name}?", &[("name", &file_name(&req.path))]);
    let escape = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    crate::dialogs::window(&title, ctx).id(egui::Id::unique("node_link_confirm")).open(&mut open).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(egui::RichText::new(tr("A link wants to open this file and go to a layer in it.")).font(semibold(13.0)));
        ui.add_space(8.0);
        widgets::label(ui, &req.path, t.text_secondary);
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ok = widgets::button(ui, tr("Open"), true, true).clicked();
            cancel = widgets::button(ui, tr("Cancel"), false, true).clicked();
        });
    });
    if ok {
        crate::pending_open::open_in_background(app, &req.path);
        app.ui.node_link.jump.push(req);
    } else if open && !cancel && !escape {
        app.ui.node_link.confirm = Some(req);
    }
}
