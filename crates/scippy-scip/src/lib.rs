//! The SCIP edge: the text of symbols, and the encoder of the protobuf index.
//!
//! The crate depends on `scippy-model` only. The encoder reads the [`Snapshot`] of a run, so the
//! index and every other output of the run say the same.
//!
//! [`Snapshot`]: scippy_model::Snapshot

mod atomic;
mod emit;
mod error;
mod identity;

pub use atomic::write_atomic;
pub use emit::{Texts, encode};
pub use error::ScipError;
pub use identity::{Descriptor, SCHEME, global_symbol};
