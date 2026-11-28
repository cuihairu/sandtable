//! Parameter registry (doc ch. 07): path → type / default / description.
//!
//! Load-time validation: unknown paths error (with near-path suggestions)
//! and mismatched section shapes error; types and value ranges are gated by
//! serde deserialization and [`crate::config::validate`]. The registry is a
//! static table with zero-string runtime addressing (the addressing basis
//! of sweep / override).

mod access;
mod spec;
mod suggest;
mod tree;

pub use access::{apply_numeric, read_numeric, read_u64_raw};
pub use spec::{all, lookup, ParamKind, ParamSpec};
pub use suggest::suggestions;
pub use tree::check_tree;

#[cfg(test)]
mod tests;
