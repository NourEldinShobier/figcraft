use super::derived::normalize;
use super::doc_state::{DocState, ENDS_PREVIEW, HistoryEntry, Interaction, PREVIEW_READ_ONLY};
use super::error::{EngineError, Result, bad};
use super::prefs::{Clipboard, Prefs, UiRequest};
use super::{
    Arc, BatchScope, BatchStep, CommandSpec, Document, Node, NodeId, Session, Value, background, board, branches, cmd, components, events,
    figcraft_collab, find_command, guard, json, library, live, params, plugins, textpreview, tools,
};

/// Who the closing of a file is recorded for when the user closed it.
pub(crate) const USER: &str = "the user";

mod access;
pub use access::Forward;
mod exec;
pub(crate) mod generic;
#[cfg(test)]
pub(crate) use exec::finite_check_candidates;
mod new;
mod undo;
