//! Rust clients for Loamz Data and Loamz Agents.

pub use loamz_agents as agents;
pub use loamz_core::{Credential, EnvCredential, Error, FileCredential, Problem, StaticCredential};
pub use loamz_data as data;

use loamz_core::Transport;

#[derive(Clone)]
pub struct Client {
    pub agents: agents::Client,
    pub data: data::Client,
}

impl Client {
    /// Use one Loamz service base URL, workspace and credential for both APIs.
    pub fn new(
        url: &str,
        workspace: &str,
        credential: impl Credential + 'static,
    ) -> Result<Self, Error> {
        Ok(Self::from_transport(Transport::new(
            url, workspace, credential,
        )?))
    }

    /// Read LOAMZ_URL and LOAMZ_WORKSPACE. Each request reads LOAMZ_TOKEN or LOAMZ_TOKEN_FILE.
    pub fn from_env() -> Result<Self, Error> {
        Ok(Self::from_transport(Transport::from_env()?))
    }

    /// Configure different service URLs or token audiences with the individual clients.
    pub fn from_clients(agents: agents::Client, data: data::Client) -> Self {
        Self { agents, data }
    }

    fn from_transport(transport: Transport) -> Self {
        Self::from_clients(
            agents::Client::from_transport(transport.clone()),
            data::Client::from_transport(transport),
        )
    }
}
