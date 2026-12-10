use super::NodeId;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("unknown command `{0}`{hint} (list_commands with a filter finds ids; they look like shape.rectangle)", hint = crate::cmd::command_hint(.0))]
    UnknownCommand(String),
    #[error("command `{0}` is not available right now: {1}")]
    Disabled(String, String),
    #[error("invalid parameters for `{cmd}`: {msg}")]
    BadParams { cmd: String, msg: String },
    #[error("no open document")]
    NoDocument,
    #[error("no such node {0}")]
    NoNode(NodeId),
    #[error("{0}")]
    Other(String),
    /// The default decoder budget was reached and the larger per-file budget is available.
    #[error("{0}")]
    FigImportBudget(String),
    /// A preview was asked for with no gesture open (something committed it under a held button).
    /// Not for the user: the canvas drops it, as the drag it belonged to is over.
    #[error("no gesture in progress")]
    NoGesture,
    /// A command run in the background sent a request to a server and runs again with the answer
    /// ([`background`]); never returned to other callers.
    #[error("waiting for the server")]
    Waiting,
    /// A bug: the command panicked. The document was rolled back.
    #[error("internal error in `{cmd}`: {msg} (the document was left as it was before; please report this bug)")]
    Internal { cmd: String, msg: String },
}

impl From<figcraft_doc::DocError> for EngineError {
    fn from(e: figcraft_doc::DocError) -> Self {
        match e {
            figcraft_doc::DocError::NoNode(id) => EngineError::NoNode(id),
            other => EngineError::Other(other.to_string()),
        }
    }
}

impl EngineError {
    /// This error from step `step` of a batch, saying so in its message; the kind stays (errors
    /// without a message stay as they are).
    pub(crate) fn at_step(self, step: usize, command: &str) -> Self {
        match self {
            EngineError::BadParams { cmd, msg } => EngineError::BadParams { cmd, msg: format!("step {step} ({command}): {msg}") },
            EngineError::FigImportBudget(msg) => EngineError::FigImportBudget(format!("step {step} ({command}): {msg}")),
            EngineError::Disabled(cmd, msg) => EngineError::Disabled(cmd, format!("step {step} ({command}): {msg}")),
            EngineError::Internal { cmd, msg } => EngineError::Internal { cmd, msg: format!("step {step} ({command}): {msg}") },
            EngineError::Waiting | EngineError::UnknownCommand(_) => self,
            e => EngineError::Other(format!("step {step} ({command}): {e}")),
        }
    }

    /// This error of an aborted batch, saying that its steps were rolled back.
    pub(crate) fn batch_rolled_back(self) -> Self {
        const NOTE: &str = " (the whole batch was rolled back: nothing changed)";
        match self {
            EngineError::BadParams { cmd, msg } if !msg.contains("rolled back") => EngineError::BadParams { cmd, msg: msg + NOTE },
            EngineError::Other(msg) if !msg.contains("rolled back") => EngineError::Other(msg + NOTE),
            e => e,
        }
    }
}

pub type Result<T> = std::result::Result<T, EngineError>;

pub fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.to_string(), msg: msg.into() }
}
