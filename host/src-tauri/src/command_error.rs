use serde::Serialize;

/// Only admission failures can be retried automatically. Never infer this
/// from the text returned by a provider or a post-commit refresh.
#[derive(Debug, Serialize)]
pub(crate) struct CommandError {
    code: &'static str,
    pub message: String,
    retryable: bool,
}

impl CommandError {
    pub fn lock<T>(error: std::sync::TryLockError<T>) -> Self {
        match error {
            std::sync::TryLockError::WouldBlock => Self {
                code: "kernel_busy",
                message: "Another host operation owns the kernel.".into(),
                retryable: true,
            },
            std::sync::TryLockError::Poisoned(_) => "kernel lock poisoned".to_owned().into(),
        }
    }
}

impl From<String> for CommandError {
    fn from(message: String) -> Self {
        Self {
            code: "command_failed",
            message,
            retryable: false,
        }
    }
}
