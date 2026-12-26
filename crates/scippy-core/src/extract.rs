//! Shared source facts. The native adapter builds them from the engine's declarations.
//!
//! The facts are ephemeral. They are not a syntax tree model, and steps 3 and 4 replace this
//! shape with the canonical file facts.

use scippy_model::{DeclKind, SourceAnchor};

/// A declaration that the pack found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeclarationFact {
    /// The span of the declared identifier.
    pub anchor: SourceAnchor,
    pub name: String,
    pub kind: DeclKind,
    /// The span of the whole declaration. A container holds the declarations inside it.
    pub extent: (u32, u32),
    /// The span that a summary of the declaration covers.
    pub summary: (u32, u32),
    pub body: Option<(u32, u32)>,
    /// Other spans that the binding rules use as the definition site of this declaration.
    pub extra_anchors: Vec<(u32, u32)>,
    pub digests: Option<BodyDigests>,
    /// See [`crate::NativeDeclaration::local`].
    pub local: Option<u32>,
}

/// The digests of one declaration with a body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyDigests {
    /// The first 128 bits of the SHA-256 of the signature tokens, as lowercase hex.
    pub sig: String,
    /// The first 128 bits of the SHA-256 of the body tokens, as lowercase hex.
    pub body: String,
    /// The number of named nodes in the body, comments excluded.
    pub body_tokens: u32,
}

/// The facts of one document.
#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub(crate) struct Facts {
    pub declarations: Vec<DeclarationFact>,
    pub module: Option<DeclarationFact>,
    pub imports: Vec<(u32, u32)>,
    pub members: Vec<(u32, u32)>,
    pub keywords: Vec<(u32, u32)>,
    pub supertypes: Vec<(u32, u32)>,
    pub supertype_arguments: Vec<(u32, u32)>,
    pub annotated: Vec<(u32, u32)>,
    pub own_members: Vec<(u32, u32)>,
    pub scopes: Vec<(u32, u32)>,
    pub named_scopes: Vec<((u32, u32), String)>,
    pub aliases: Vec<((u32, u32), (u32, u32))>,
    pub hidden: Vec<(u32, u32)>,
    pub module_aliases: Vec<(u32, u32)>,
    pub reads: Vec<(u32, u32)>,
    pub conflicts: Vec<(u32, u32)>,
}
