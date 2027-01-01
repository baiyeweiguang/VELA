//! The shared diagnostic retains the source location across host calls.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Error {
    pub at: usize,
    pub code: String,
    pub message: String,
    pub file: Option<usize>,
    pub frame: Option<usize>,
    pub call_files: Vec<usize>,
    pub stack: Vec<(String, usize)>,
    pub details: Map<String, Json>,
}
impl Error {
    pub fn new(at: usize, code: &str, message: impl Into<String>) -> Self {
        Self {
            at,
            code: code.to_owned(),
            message: message.into(),
            ..Self::default()
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at {}: {}", self.code, self.at, self.message)
    }
}
impl std::error::Error for Error {}
