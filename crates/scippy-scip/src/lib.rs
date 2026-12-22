//! The SCIP edge: one projection of the canonical fact set.
//!
//! The crate depends on `scippy-model` only. It derives symbol strings from entity keys and the
//! pack `[symbols]` table (with the optional `name` hook), and it formats the protobuf index.

pub mod canonical;
mod emit;
mod error;
pub mod identity;

pub use canonical::{NameHook, SymbolTable, encode_snapshot, symbol_of};
pub use emit::{Document, Occurrence, ScipInput, SymbolInfo, encode, write_atomic, write_scip};
pub use error::ScipError;
pub use identity::{Descriptor, IdentityBuilder, Package};
