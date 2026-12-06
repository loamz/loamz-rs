//! Rust clients for Loamz.
//!
//! ```no_run
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let agents = loamz::agents::Client::from_env()?;
//! let me = agents.me_get().send().await?;
//! println!("{}", me.name);
//! # Ok(()) }
//! ```

pub use loamz_agents as agents;
pub use loamz_core::{
    Credential, EnvCredential, Error as ConnectError, FileCredential, StaticCredential,
};
