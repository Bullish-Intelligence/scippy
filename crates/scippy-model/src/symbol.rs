//! SCIP symbols: the symbol text and the kind of a symbol.

use std::fmt;
use std::ops::Deref;

use scip::symbol::{format_symbol, parse_symbol};
use scip::types::Symbol;
use serde::{Deserialize, Serialize};

/// A text that is not a SCIP symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolError {
    pub symbol: String,
    pub reason: String,
}

impl fmt::Display for SymbolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid symbol {:?}: {}", self.symbol, self.reason)
    }
}

impl std::error::Error for SymbolError {}

/// A valid SCIP symbol string. Only [`SymbolId::local`], [`SymbolId::parse`], and the reading of a
/// text form make one, so every value of this type has proved its grammar. Its text form is the
/// symbol string.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SymbolId(String);

impl TryFrom<String> for SymbolId {
    type Error = SymbolError;

    fn try_from(text: String) -> Result<Self, SymbolError> {
        Self::parse(&text)
    }
}

impl From<SymbolId> for String {
    fn from(symbol: SymbolId) -> Self {
        symbol.0
    }
}

impl Deref for SymbolId {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SymbolId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<str> for SymbolId {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for SymbolId {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl SymbolId {
    /// A symbol that is visible in one document only.
    pub fn local(id: u32) -> Self {
        Self(format_symbol(Symbol::new_local(id as usize)))
    }

    /// The symbol with this text, when the text follows the SCIP symbol grammar.
    pub fn parse(text: &str) -> Result<Self, SymbolError> {
        parse_symbol(text).map_err(|e| SymbolError {
            symbol: text.to_owned(),
            reason: format!("{e:?}"),
        })?;
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_local(&self) -> bool {
        scip::symbol::is_local_symbol(&self.0)
    }
}

/// The kind of a symbol. Use `Unspecified` when the language pack does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SymbolKind {
    Unspecified,
    Module,
    Class,
    Function,
    Method,
    Variable,
    Constant,
    Field,
    Parameter,
    Interface,
    Enum,
    EnumMember,
    TypeAlias,
    Namespace,
    TypeParameter,
    Property,
    File,
    Key,
}

impl SymbolKind {
    /// Every kind, in declaration order.
    pub const ALL: [SymbolKind; 18] = [
        Self::Unspecified,
        Self::Module,
        Self::Class,
        Self::Function,
        Self::Method,
        Self::Variable,
        Self::Constant,
        Self::Field,
        Self::Parameter,
        Self::Interface,
        Self::Enum,
        Self::EnumMember,
        Self::TypeAlias,
        Self::Namespace,
        Self::TypeParameter,
        Self::Property,
        Self::File,
        Self::Key,
    ];

    /// The kind with this stable name, or `None` for an unknown name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// The stable name of the kind. It is the name of the variant.
    pub fn name(self) -> &'static str {
        match self {
            Self::Unspecified => "Unspecified",
            Self::Module => "Module",
            Self::Class => "Class",
            Self::Function => "Function",
            Self::Method => "Method",
            Self::Variable => "Variable",
            Self::Constant => "Constant",
            Self::Field => "Field",
            Self::Parameter => "Parameter",
            Self::Interface => "Interface",
            Self::Enum => "Enum",
            Self::EnumMember => "EnumMember",
            Self::TypeAlias => "TypeAlias",
            Self::Namespace => "Namespace",
            Self::TypeParameter => "TypeParameter",
            Self::Property => "Property",
            Self::File => "File",
            Self::Key => "Key",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_names_are_the_variant_names() {
        for kind in SymbolKind::ALL {
            assert_eq!(kind.name(), format!("{kind:?}"));
            assert_eq!(
                serde_json::to_string(&kind).unwrap(),
                format!("\"{}\"", kind.name())
            );
        }
    }

    #[test]
    fn local_symbols() {
        assert_eq!(SymbolId::local(7).as_str(), "local 7");
        assert!(SymbolId::local(7).is_local());
        let global = SymbolId::parse("scippy pip proj 0.1 services/process().").unwrap();
        assert!(!global.is_local());
    }

    #[test]
    fn a_text_that_is_no_symbol_does_not_parse() {
        assert!(SymbolId::parse("").is_err());
        assert_eq!(SymbolId::parse("local 7").unwrap(), SymbolId::local(7));
    }
}
