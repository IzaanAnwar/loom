use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Exit codes are the CLI contract: 0 ok, 1 internal, 2 usage, 3 refused by a check, 4 capacity, 5 gate open,
/// 6 the machine can't take a heavy run now (push and let CI test it), 75 the database stayed busy (EX_TEMPFAIL:
/// retry).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Internal,
    Usage,
    NotFound,
    Refused,
    Timeout,
    Capacity,
    GateOpen,
    /// A heavy run the machine can't start now: CI tests it instead.
    UseCi,
    Unimplemented,
    Busy,
}

impl ErrorCode {
    pub fn exit(self) -> i32 {
        match self {
            ErrorCode::Internal | ErrorCode::Unimplemented => 1,
            ErrorCode::Usage | ErrorCode::NotFound => 2,
            ErrorCode::Refused | ErrorCode::Timeout => 3,
            ErrorCode::Capacity => 4,
            ErrorCode::GateOpen => 5,
            ErrorCode::UseCi => 6,
            ErrorCode::Busy => 75,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Error {
    pub code: ErrorCode,
    pub exit: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub details: Value,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Error {
        Error { code, exit: code.exit(), message: message.into(), details: Value::Null }
    }

    pub fn with_details(mut self, details: Value) -> Error {
        self.details = details;
        self
    }

    pub fn internal(m: impl Into<String>) -> Error {
        Error::new(ErrorCode::Internal, m)
    }

    pub fn usage(m: impl Into<String>) -> Error {
        Error::new(ErrorCode::Usage, m)
    }

    pub fn not_found(what: &str, id: &str) -> Error {
        Error::new(ErrorCode::NotFound, format!("no {what} {id}"))
    }

    pub fn refused(m: impl Into<String>) -> Error {
        Error::new(ErrorCode::Refused, m)
    }

    pub fn capacity(m: impl Into<String>) -> Error {
        Error::new(ErrorCode::Capacity, m)
    }

    pub fn gate_open(m: impl Into<String>) -> Error {
        Error::new(ErrorCode::GateOpen, m)
    }

    pub fn unimplemented(what: &str) -> Error {
        Error::new(ErrorCode::Unimplemented, format!("`loom {what}` is not built yet"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Error {
        Error::internal(format!("json: {e}"))
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::internal(format!("io: {e}"))
    }
}

/// The `--json` error body.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct ErrorBody {
    pub error: Error,
}
