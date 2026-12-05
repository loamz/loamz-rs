use std::{env, future::Future, path::PathBuf, pin::Pin};

use crate::Error;

/// Supplies a fresh bearer token before every HTTP attempt.
pub trait Credential: Send + Sync {
    fn token(&self) -> Pin<Box<dyn Future<Output = Result<String, Error>> + Send + '_>>;
}

pub struct StaticCredential(String);

impl StaticCredential {
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }
}

impl Credential for StaticCredential {
    fn token(&self) -> Pin<Box<dyn Future<Output = Result<String, Error>> + Send + '_>> {
        Box::pin(async { Ok(self.0.clone()) })
    }
}

pub struct FileCredential(PathBuf);

impl FileCredential {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }
}

impl Credential for FileCredential {
    fn token(&self) -> Pin<Box<dyn Future<Output = Result<String, Error>> + Send + '_>> {
        Box::pin(async {
            tokio::fs::read_to_string(&self.0)
                .await
                .map_err(|_| Error::Credential("could not read token file"))
        })
    }
}

/// Uses LOAMZ_TOKEN when set, otherwise reads LOAMZ_TOKEN_FILE.
pub struct EnvCredential;

impl Credential for EnvCredential {
    fn token(&self) -> Pin<Box<dyn Future<Output = Result<String, Error>> + Send + '_>> {
        Box::pin(async {
            match env::var("LOAMZ_TOKEN") {
                Ok(token) => Ok(token),
                Err(env::VarError::NotPresent) => {
                    let path = env::var_os("LOAMZ_TOKEN_FILE")
                        .ok_or(Error::Credential("set LOAMZ_TOKEN or LOAMZ_TOKEN_FILE"))?;
                    FileCredential::new(path).token().await
                }
                Err(env::VarError::NotUnicode(_)) => {
                    Err(Error::Credential("LOAMZ_TOKEN is not valid UTF-8"))
                }
            }
        })
    }
}
