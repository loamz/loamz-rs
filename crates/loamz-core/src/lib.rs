//! What every Loamz client shares: where the bearer token comes from, which requests are
//! retried, and the error type. The calls themselves are generated, in each client crate.

mod credentials;
mod error;
mod session;

pub use credentials::{Credential, EnvCredential, FileCredential, StaticCredential};
pub use error::Error;
pub use session::Session;
