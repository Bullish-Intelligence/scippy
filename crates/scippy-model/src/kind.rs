//! The kinds that every language shares: declarations, references, and occurrences.

use serde::{Deserialize, Serialize};

/// What a declaration is, in terms that every language shares. The text form is [`DeclKind::code`].
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    bincode::Encode,
    bincode::Decode,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DeclKind {
    Class,
    Function,
    Variable,
    Parameter,
    Field,
    /// An interface: a type that classes implement. It holds members like a class.
    Interface,
    /// An enumeration. It holds its members.
    Enum,
    /// A name for a type: `type A = B`.
    TypeAlias,
    /// A namespace that holds declarations. It is not the module of a document.
    Namespace,
    /// A type parameter. Only the document that declares it can address it.
    TypeParameter,
    /// The module of a document. The core gives it an empty anchor at the start of the module node.
    Module,
    /// A titled part of a document, such as a heading.
    Section,
    /// A named point inside a document, such as a block marker.
    Anchor,
    /// A second name of a document or an entity.
    Alias,
}

impl DeclKind {
    /// The stable name of the kind in lower snake case, for the snapshot and the database.
    pub fn code(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Function => "function",
            Self::Variable => "variable",
            Self::Parameter => "parameter",
            Self::Field => "field",
            Self::Interface => "interface",
            Self::Enum => "enum",
            Self::TypeAlias => "type_alias",
            Self::Namespace => "namespace",
            Self::TypeParameter => "type_parameter",
            Self::Module => "module",
            Self::Section => "section",
            Self::Anchor => "anchor",
            Self::Alias => "alias",
        }
    }

    /// A container can hold other declarations.
    pub fn is_container(self) -> bool {
        matches!(
            self,
            Self::Class
                | Self::Function
                | Self::Interface
                | Self::Enum
                | Self::Namespace
                | Self::TypeAlias
        )
    }

    /// A class-like declaration holds methods that other class-likes override or implement.
    pub fn is_class_like(self) -> bool {
        matches!(self, Self::Class | Self::Interface)
    }
}

/// How a reference names its target, in terms that every language shares.
///
/// The pack marks a reference as a member with the `@member` capture, and a reference as a
/// keyword with the `@keyword` capture. Every other reference is plain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReferenceKind {
    /// A name that stands alone, such as the `x` in `f(x)`.
    Plain,
    /// A name that selects a member of a value, such as the `x` in `a.x`.
    Member,
    /// A name that selects a parameter of a callee, such as the `x` in `f(x=1)`.
    Keyword,
}

impl ReferenceKind {
    /// The stable name of the kind, for the snapshot and the database.
    pub fn code(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Member => "member",
            Self::Keyword => "keyword",
        }
    }

    /// The kind with this stable name, or `None` for an unknown name.
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "plain" => Some(Self::Plain),
            "member" => Some(Self::Member),
            "keyword" => Some(Self::Keyword),
            _ => None,
        }
    }
}

/// One step of the declaration chain: the kind and the name of a declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub kind: DeclKind,
    pub name: String,
}

/// Why an occurrence exists. The text form is [`Role::code`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Reference,
    Definition,
    Import,
    /// The occurrence reads the content of the symbol, as an embed does.
    #[serde(rename = "read")]
    ReadAccess,
}

impl Role {
    /// The stable text of the role, as the analysis result keeps it.
    pub fn code(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::Definition => "definition",
            Self::Import => "import",
            Self::ReadAccess => "read",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_forms_agree_with_serde() {
        for role in [
            Role::Reference,
            Role::Definition,
            Role::Import,
            Role::ReadAccess,
        ] {
            let json = serde_json::to_string(&role).unwrap();
            assert_eq!(json, format!("\"{}\"", role.code()));
            assert_eq!(serde_json::from_str::<Role>(&json).unwrap(), role);
        }
        for kind in [
            DeclKind::Class,
            DeclKind::Function,
            DeclKind::Variable,
            DeclKind::Parameter,
            DeclKind::Field,
            DeclKind::Interface,
            DeclKind::Enum,
            DeclKind::TypeAlias,
            DeclKind::Namespace,
            DeclKind::TypeParameter,
            DeclKind::Module,
            DeclKind::Section,
            DeclKind::Anchor,
            DeclKind::Alias,
        ] {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.code()));
        }
    }
}
