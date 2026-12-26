//! The SCIP edge: the text of symbols, and the encoder of the protobuf index.
//!
//! The crate depends on `scippy-model` only. The command line and the library facade give it the
//! same input, so they write the same file.

mod emit;
mod error;
pub mod identity;

pub use emit::{Document, Occurrence, ScipInput, SymbolInfo, encode, write_atomic, write_scip};
pub use error::ScipError;
pub use identity::{Descriptor, IdentityBuilder, Package};
