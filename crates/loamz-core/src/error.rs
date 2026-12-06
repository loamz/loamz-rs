#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid Loamz configuration: {0}")]
    Config(&'static str),
    #[error("Loamz token is unavailable: {0}")]
    Credential(&'static str),
    #[error("Loamz HTTP request failed: {0}")]
    Transport(#[source] reqwest::Error),
    #[error("Loamz protocol error: {0}")]
    Protocol(&'static str),
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Transport(error.without_url())
    }
}
