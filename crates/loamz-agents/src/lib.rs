//! The Loamz Agents API.
//!
//! [`Client`] and [`types`] are generated from `contracts/agents/v1/openapi.yaml`: one
//! builder method per operation, for example
//! `client.sessions_create().ws("w").body_map(|b| b.agent_id("a")).send().await`.
//! What is written by hand is the connection (`Client::connect`, which sets where the
//! token comes from and which calls are retried), a conversation's live stream and paging.

// progenitor's `Error` is large and is the error of every generated call.
#![allow(clippy::result_large_err)]

mod events;
#[rustfmt::skip]
#[allow(clippy::all, clippy::pedantic, unused_imports, unused_mut)]
mod generated;
mod paging;

use loamz_core::{Credential, EnvCredential, Session};
use progenitor_client::{ClientHooks, ClientInfo, OperationInfo};

pub use events::{LiveEvent, LiveStream};
pub use generated::{ByteStream, Client, Error, ResponseValue, builder, prelude, types};
pub use loamz_core::Error as ConnectError;

impl Client {
    /// Connects to an Agents server, for example `https://agents.example.com`. The
    /// credential is asked for a token before every request.
    pub fn connect(url: &str, credential: impl Credential + 'static) -> Result<Self, ConnectError> {
        let session = Session::new(url, credential)?;
        let base = session.base_url().to_owned();
        Ok(Self::new_with_client(
            &base,
            Session::http_client()?,
            session,
        ))
    }

    /// Reads `LOAMZ_URL`, and takes the token from `LOAMZ_TOKEN` or the file named by
    /// `LOAMZ_TOKEN_FILE` on every request.
    pub fn from_env() -> Result<Self, ConnectError> {
        let url = std::env::var("LOAMZ_URL").map_err(|_| ConnectError::Config("set LOAMZ_URL"))?;
        Self::connect(&url, EnvCredential)
    }
}

impl ClientHooks<Session> for Client {
    async fn pre<E>(
        &self,
        request: &mut reqwest::Request,
        _info: &OperationInfo,
    ) -> Result<(), Error<E>> {
        self.inner()
            .authorize(request)
            .await
            .map_err(|error| Error::Custom(error.to_string()))
    }

    async fn exec(
        &self,
        request: reqwest::Request,
        _info: &OperationInfo,
    ) -> reqwest::Result<reqwest::Response> {
        self.inner().send(self.client(), request).await
    }
}
