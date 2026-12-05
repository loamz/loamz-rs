//! Generated Loamz REST operations and their shared client.

pub use loamz_core::{Credential, Error, Transport};

#[allow(clippy::all, unused_imports, unused_mut)]
#[path = "generated/apis/mod.rs"]
pub mod apis;
#[allow(clippy::all, non_snake_case, unused_imports)]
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
