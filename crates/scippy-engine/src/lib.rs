//! The Scippy engine: facts from source files, with a language as data.
//!
//! The engine holds no language name and no language rule. A pack (`pack.toml` and query files)
//! gives the grammar name, the rules, and the tables. The stages are types, and each type proves
//! the work of its stage:
//!
//! ```text
//! PackSource -> Pack          the grammar, the queries, the captures, and the tables are valid
//! RawFile    -> Inventory     every file that the pack claims, read once; ids that never dangle
//! Inventory  -> ParsedFiles   text, hash, and facts of each file, bound together
//!            -> LinkedFacts   each reference has exactly one outcome
//! ```
//!
//! There are two ways to look a name up. The scope lookup serves names in code. The path lookup
//! serves module paths, with the ordered steps of the pack. The type layer follows written types
//! only: it never infers a type from the body of a function.

mod assemble;
mod binding_order;
mod builtins;
mod capture;
mod dispatch;
mod exports;
mod extract;
mod facts;
mod inventory;
mod link;
mod macros;
mod manifest;
mod members;
mod mirror;
mod modules;
mod names;
mod native;
mod order;
mod outcome;
mod pack;
mod packages;
mod parsed;
mod partial;
mod paths;
mod patterns;
mod references;
mod resolver;
mod roots;
mod span;
mod store;
mod symbols;
mod syntax;
mod tables;
mod typing;
mod units;
mod values;

pub use assemble::{DefDraft, Drafts, ExportDraft, ImportDraft, ScopeDraft, VisibleRange};
pub use facts::{
    Binding, Decl, Def, Expr, Extension, FileFacts, Glob, Import, Index, LocalDef, Narrow, Reach,
    Ref, RefIndex, RefKind, Scope, ScopeId, Scopes, TypeParam, Written,
};
pub use inventory::{DuplicatePath, FileId, Inventory, RawFile, SourceFile};
pub use link::{BaseOf, Declaration, LinkedFacts, ReferenceSite, UnitView};
pub use manifest::ManifestDoc;
pub use mirror::Mirror;
pub use native::{Class, Form, Item, Member, Members, Native, Shape, Site};
pub use outcome::{DefId, Entity, Linked, Listing, Outcome, Outside, Reason, Route, Target};
pub use pack::{Claim, Grammars, Pack, PackError, PackSource};
pub use parsed::{FactCount, NoTree, Origin, ParsedFile, ParsedFiles};
pub use roots::Prefixes;
pub use span::Span;
pub use symbols::{Library, ModuleNames, ProjectName, SymbolTable};
pub use syntax::{BodyDigests, Grammar, GrammarError};
pub use tables::TableError;
