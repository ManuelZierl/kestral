use serde::Serialize;

/// The stable reasons the frontend may branch on. Messages are for people and
/// can change; give a new case a code here instead of matching its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandErrorCode {
    CommandFailed,
    /// An export would replace a file, which needs the person's consent.
    ExportFileExists,
    KernelBusy,
    McpAuthenticationFailed,
    /// The command could not start, or stopped, inside OS isolation.
    McpIsolatedStartFailed,
    /// The server wants the owner to sign in, or to sign in again.
    McpSignInRequired,
    /// This computer offers no OS isolation.
    McpSandboxUnavailable,
    /// The page's address is not the one the host was set up for.
    OriginNotAllowed,
    PairingCodeRejected,
}

/// Only admission failures can be retried automatically. Never infer this
/// from the text returned by a provider or a post-commit refresh.
#[derive(Debug, Serialize)]
pub struct CommandError {
    code: CommandErrorCode,
    pub message: String,
    retryable: bool,
}

impl CommandError {
    /// A failure the frontend can recognize but must not retry by itself.
    pub fn new(code: CommandErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retryable: false,
        }
    }

    pub(crate) fn is_retryable(&self) -> bool {
        self.retryable
    }

    /// A busy lock. Only for a command that has not changed anything yet: the
    /// frontend silently repeats the whole command. After an action, pass on
    /// the message alone, which makes it a plain failure.
    pub fn lock<T>(error: std::sync::TryLockError<T>) -> Self {
        match error {
            std::sync::TryLockError::WouldBlock => Self {
                code: CommandErrorCode::KernelBusy,
                message: "Kestral is busy with another change. Try again in a moment.".into(),
                retryable: true,
            },
            std::sync::TryLockError::Poisoned(_) => "kernel lock poisoned".to_owned().into(),
        }
    }
}

impl From<String> for CommandError {
    fn from(message: String) -> Self {
        Self::new(CommandErrorCode::CommandFailed, message)
    }
}
