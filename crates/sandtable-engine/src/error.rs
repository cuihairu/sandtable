//! Adapter error types: config-side errors forward core verbatim; contract-
//! side errors get their own variants.

use sandtable_core;

/// Adapter error.
///
/// `Config` is a sandtable-side error (load / validation failure, carrying
/// the `core::Error` verbatim); `Contract` is a structural or domain-value
/// problem of the contract / backflow file itself.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Config(#[from] sandtable_core::Error),
    #[error("契约无效: {0}")]
    Contract(String),
}

/// Adapter result alias.
pub type Result<T> = std::result::Result<T, Error>;
