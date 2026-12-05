//! Generated Loamz REST operations and their shared client.

pub use loamz_core::{Credential, Error, Transport};

#[allow(clippy::all, unused_imports, unused_mut)]
#[path = "generated/apis/mod.rs"]
pub mod apis;
#[allow(clippy::all, unused_imports)]
#[path = "generated/models/mod.rs"]
pub mod models;

/// A client scoped to a service URL and a default workspace.
#[derive(Clone)]
pub struct Client {
    transport: Transport,
}

impl Client {
    pub fn new(
        url: &str,
        workspace: &str,
        credential: impl Credential + 'static,
    ) -> Result<Self, Error> {
        Ok(Self::from_transport(Transport::new(
            url, workspace, credential,
        )?))
    }

    pub fn from_env() -> Result<Self, Error> {
        Ok(Self::from_transport(Transport::from_env()?))
    }

    pub fn from_transport(transport: Transport) -> Self {
        Self { transport }
    }

    pub fn transport(&self) -> &Transport {
        &self.transport
    }

    pub fn workspace(&self) -> &str {
        self.transport.workspace()
    }
}

mod events;

use apis::{files_api, threads_api};
use bytes::Bytes;
use futures_util::{Stream, TryStreamExt};
use models::{NewMessage, NewThread, ThreadView};

pub use events::{Event, EventKind, EventStream};

impl Client {
    pub async fn threads_create(&self, thread: NewThread) -> Result<ThreadView, Error> {
        threads_api::threads_create(self.transport(), self.workspace(), thread).await
    }

    /// Start a run. A disconnected stream is resumed with [Self::threads_run_events].
    pub async fn threads_send_message(
        &self,
        thread: &str,
        text: impl Into<String>,
    ) -> Result<EventStream, Error> {
        let response = threads_api::threads_send_message(
            self.transport(),
            self.workspace(),
            thread,
            NewMessage::new(text.into()),
        )
        .await?;
        events::events(response, None)
    }

    /// Read or resume the durable event stream without starting a new run.
    pub async fn threads_run_events(
        &self,
        thread: &str,
        run: &str,
        after: Option<i64>,
    ) -> Result<EventStream, Error> {
        let response =
            threads_api::threads_run_events(self.transport(), self.workspace(), thread, run, after)
                .await?;
        events::events(response, after)
    }

    /// Upload bytes to a file path relative to a volume.
    pub async fn upload_file(
        &self,
        volume: &str,
        path: &str,
        body: impl Into<reqwest::Body>,
    ) -> Result<(), Error> {
        files_api::files_write(
            self.transport(),
            self.workspace(),
            volume,
            path,
            body.into(),
        )
        .await
    }

    /// Stream the file's contents without interpreting or buffering the file.
    pub async fn download_file(
        &self,
        volume: &str,
        path: &str,
    ) -> Result<impl Stream<Item = Result<Bytes, Error>> + use<>, Error> {
        let response =
            files_api::files_read(self.transport(), self.workspace(), volume, path).await?;
        if !response.status().is_success() {
            return Err(Error::Protocol("unexpected redirect for file download"));
        }
        Ok(response.bytes_stream().map_err(Error::from))
    }
}
