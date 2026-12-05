use std::{collections::BTreeMap, fmt, time::Duration};

use reqwest::StatusCode;
use serde::Deserialize;

/// RFC 9457 problem details. The actual transport status is on [`Error::Http`].
#[derive(Clone, Deserialize)]
pub struct Problem {
    #[serde(rename = "type", default = "about_blank")]
    pub kind: String,
    pub title: Option<String>,
    pub status: Option<u16>,
    pub detail: Option<String>,
    pub instance: Option<String>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}

fn about_blank() -> String {
    "about:blank".into()
}

impl fmt::Debug for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Problem text and extensions can echo caller input.
        f.debug_struct("Problem")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid Loamz configuration: {0}")]
    Config(&'static str),
    #[error("Loamz token is unavailable: {0}")]
    Credential(&'static str),
    #[error("Loamz HTTP request failed: {0}")]
    Transport(#[source] reqwest::Error),
    #[error("Loamz returned HTTP {status}")]
    Http {
        status: StatusCode,
        problem: Option<Box<Problem>>,
        retry_after: Option<Duration>,
    },
    #[error("Loamz returned invalid JSON at line {line}, column {column}")]
    Json { line: usize, column: usize },
    #[error("Loamz protocol error: {0}")]
    Protocol(&'static str),
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Transport(error.without_url())
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json {
            line: error.line(),
            column: error.column(),
        }
    }
}
