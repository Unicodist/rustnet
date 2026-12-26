//! Error type for the CLI. Every command returns either the exit code to
//! finish with (usually cargo's) or a [`CliError`] that is printed as
//! `error: ...`.

use std::fmt;

/// A failure the CLI reports to the user before exiting with [`code`](Self::code).
#[derive(Debug)]
pub struct CliError {
    message: String,
    code: i32,
}

impl CliError {
    /// An error that exits with code 1.
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), code: 1 }
    }

    /// An error for an I/O failure while doing `action` (for example
    /// `"write src/main.rs"`).
    pub fn io(action: impl fmt::Display, err: &std::io::Error) -> Self {
        Self::new(format!("could not {action}: {err}"))
    }

    /// Exits with `code` instead.
    pub fn with_code(self, code: i32) -> Self {
        Self { code, ..self }
    }

    /// The process exit code for this error.
    pub fn code(&self) -> i32 {
        self.code
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

/// The result of a command: the exit code to finish with.
pub type CliResult<T = i32> = Result<T, CliError>;
