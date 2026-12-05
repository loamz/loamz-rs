//! The shared transport for Loamz REST clients.

mod credentials;
mod error;
mod transport;

pub use credentials::{Credential, EnvCredential, FileCredential, StaticCredential};
pub use error::{Error, Problem};
pub use transport::Transport;

#[doc(hidden)]
pub use transport::encode_path;

/// Keep an omitted field distinct from an explicit null in generated models.
#[doc(hidden)]
pub fn deserialize_optional_nullable<'de, D, T>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    serde::Deserialize::deserialize(deserializer).map(Some)
}
