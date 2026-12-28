//! SCIP symbols: the symbol text and the kind of a symbol.

use std::fmt;
use std::ops::Deref;

use scip::symbol::{format_symbol, parse_symbol};
use scip::types::{
    Descriptor as ScipDescriptor, Package as ScipPackage, Symbol, descriptor::Suffix,
};
use serde::{Deserialize, Serialize};

use crate::canonical::Package;

/// The SCIP scheme of every symbol that Scippy writes. It is Scippy-owned. Scippy does not claim
/// the identifiers of another indexer.
const SCHEME: &str = "scippy";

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

/// One descriptor of a global symbol, from the outer scope to the inner scope.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Descriptor {
    Namespace(String),
    Type(String),
    Term(String),
    Method {
        name: String,
        disambiguator: String,
    },
    /// A parameter of the method or function before it, written `(name)`.
    Parameter(String),
}

impl Descriptor {
    /// The name, the suffix and the disambiguator.
    fn parts(&self) -> (&str, Suffix, &str) {
        match self {
            Self::Namespace(n) => (n, Suffix::Namespace, ""),
            Self::Type(n) => (n, Suffix::Type, ""),
            Self::Term(n) => (n, Suffix::Term, ""),
            Self::Parameter(n) => (n, Suffix::Parameter, ""),
            Self::Method {
                name,
                disambiguator,
            } => (name, Suffix::Method, disambiguator),
        }
    }

    fn to_scip(&self) -> ScipDescriptor {
        let (name, suffix, disambiguator) = self.parts();
        ScipDescriptor {
            name: name.to_owned(),
            disambiguator: disambiguator.to_owned(),
            suffix: suffix.into(),
            ..Default::default()
        }
    }
}

/// A character of a name that SCIP writes without backticks.
fn is_plain(c: char) -> bool {
    c.is_alphabetic() || c.is_ascii_digit() || matches!(c, '-' | '+' | '$' | '_')
}

/// Say why these parts make no symbol. SCIP quotes the name of a descriptor, so every name fits
/// that is not empty. It quotes no field of the package and no disambiguator.
fn unfit(package: &Package, descriptors: &[Descriptor]) -> Option<&'static str> {
    if descriptors.is_empty() {
        return Some("a global symbol needs at least one descriptor");
    }
    let fields = [&package.manager, &package.name, &package.version];
    if let Some(reason) = fields.into_iter().find_map(|f| unfit_field(f)) {
        return Some(reason);
    }
    for descriptor in descriptors {
        let (name, _, disambiguator) = descriptor.parts();
        if name.is_empty() {
            return Some("a descriptor has no name");
        }
        if !disambiguator.chars().all(is_plain) {
            return Some("a disambiguator holds a character that needs quotes");
        }
    }
    None
}

/// Why a text cannot be a field of the package of a symbol, or `None` when it can.
pub fn unfit_field(field: &str) -> Option<&'static str> {
    if field == "." {
        return Some("a lone dot in the package reads as an empty field");
    }
    // A space in a field is written twice, and one space ends the field before it.
    field
        .starts_with(' ')
        .then_some("a field of the package starts with a space")
}

/// A valid SCIP symbol string. Only [`SymbolId::local`], [`SymbolId::global`], [`SymbolId::parse`],
/// and the reading of a text form make one, so every value of this type has proved its grammar. Its text form is the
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

    /// The symbol of an entity of `package` that any document can name. An empty field of the
    /// package means "not set".
    ///
    /// The parts are checked, and not the text that they give: a run makes a symbol for each
    /// declaration, and the parser of `scip` takes quadratic time.
    pub fn global(package: &Package, descriptors: &[Descriptor]) -> Result<Self, SymbolError> {
        // `format_symbol` quotes the names of the descriptors but not the fields of the package.
        // SCIP writes a space in those fields as two spaces.
        let escape = |s: &str| s.replace(' ', "  ");
        let text = format_symbol(Symbol {
            scheme: SCHEME.to_owned(),
            package: Some(ScipPackage {
                manager: escape(&package.manager),
                name: escape(&package.name),
                version: escape(&package.version),
                ..Default::default()
            })
            .into(),
            descriptors: descriptors.iter().map(Descriptor::to_scip).collect(),
            ..Default::default()
        });
        match unfit(package, descriptors) {
            Some(reason) => Err(SymbolError {
                symbol: text,
                reason: reason.to_owned(),
            }),
            None => Ok(Self(text)),
        }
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

    fn package(manager: &str, name: &str, version: &str) -> Package {
        Package {
            manager: manager.into(),
            name: name.into(),
            version: version.into(),
        }
    }

    fn method(name: &str) -> Vec<Descriptor> {
        vec![
            Descriptor::Namespace("services".into()),
            Descriptor::Method {
                name: name.into(),
                disambiguator: String::new(),
            },
        ]
    }

    fn symbol(descriptors: &[Descriptor]) -> Result<SymbolId, SymbolError> {
        SymbolId::global(&package("pip", "proj", "0.1"), descriptors)
    }

    #[test]
    fn plain_symbol() {
        let s = symbol(&method("process")).unwrap();
        assert_eq!(s.as_str(), "scippy pip proj 0.1 services/process().");
        assert!(!s.is_local());
    }

    #[test]
    fn escapes_names_and_round_trips() {
        for name in ["café", "with space", "a`b", "日本", "x-y$z+1", "``"] {
            let s = symbol(&method(name)).unwrap();
            let parsed = parse_symbol(s.as_str()).unwrap();
            assert_eq!(parsed.descriptors[1].name, name, "{}", s.as_str());
        }
        let s = symbol(&method("a`b")).unwrap();
        assert_eq!(s.as_str(), "scippy pip proj 0.1 services/`a``b`().");
        let s = symbol(&method("café")).unwrap();
        assert_eq!(s.as_str(), "scippy pip proj 0.1 services/`café`().");
    }

    #[test]
    fn escapes_spaces_in_package_fields() {
        let s = SymbolId::global(&package("pip", "my proj", "1 0"), &method("f")).unwrap();
        assert_eq!(s.as_str(), "scippy pip my  proj 1  0 services/f().");
        let parsed = parse_symbol(s.as_str()).unwrap();
        assert_eq!(parsed.package.name, "my proj");
    }

    #[test]
    fn empty_package_fields_are_dots() {
        let s = SymbolId::global(&package("", "p", ""), &method("f")).unwrap();
        assert_eq!(s.as_str(), "scippy . p . services/f().");
    }

    #[test]
    fn all_descriptor_kinds() {
        let s = symbol(&[
            Descriptor::Namespace("m".into()),
            Descriptor::Type("C".into()),
            Descriptor::Term("attr".into()),
            Descriptor::Method {
                name: "run".into(),
                disambiguator: "2".into(),
            },
        ])
        .unwrap();
        assert_eq!(s.as_str(), "scippy pip proj 0.1 m/C#attr.run(2).");
    }

    #[test]
    fn rejects_invalid_input() {
        assert!(symbol(&[]).is_err(), "no descriptors");
        assert!(symbol(&method("")).is_err(), "empty name");
        let bad_disambiguator = [Descriptor::Method {
            name: "f".into(),
            disambiguator: "a b".into(),
        }];
        assert!(symbol(&bad_disambiguator).is_err());
        assert!(
            SymbolId::global(&package("a", ".", "c"), &method("f")).is_err(),
            "a lone dot reads as an empty field"
        );
    }

    /// Say whether the parser of `scip` reads the symbol back as these parts.
    fn reads_back(text: &str, package: &Package, descriptors: &[Descriptor]) -> bool {
        let Ok(parsed) = parse_symbol(text) else {
            return false;
        };
        let have = |p: &ScipPackage| {
            let fields = [&p.manager, &p.name, &p.version];
            fields == [&package.manager, &package.name, &package.version]
        };
        // An empty package reads as none.
        parsed.scheme == SCHEME
            && have(&parsed.package.clone().unwrap_or_default())
            && parsed.descriptors.len() == descriptors.len()
            && parsed.descriptors.iter().zip(descriptors).all(|(p, d)| {
                let (name, suffix, disambiguator) = d.parts();
                // SCIP parses `name/` as a package descriptor, whatever the writer meant.
                let suffix = match suffix {
                    Suffix::Namespace => Suffix::Package,
                    other => other,
                };
                (p.name.as_str(), p.disambiguator.as_str()) == (name, disambiguator)
                    && p.suffix.enum_value() == Ok(suffix)
            })
    }

    /// The check of the parts says the same as the parser of `scip`, for every mix of these texts.
    #[test]
    fn a_symbol_is_made_exactly_when_it_reads_back() {
        let texts = [
            "", ".", " ", " a", "a ", "a  b", "a", "`", "``", "a`", "/", "#", "a.b", "é", "7", "²",
            "(x)", "\n", "\\", "-+$_",
        ];
        let mut made = 0;
        let mut check = |package: &Package, descriptors: &[Descriptor]| {
            let symbol = SymbolId::global(package, descriptors);
            let text = match &symbol {
                Ok(symbol) => symbol.as_str(),
                Err(error) => error.symbol.as_str(),
            };
            let reads = reads_back(text, package, descriptors);
            assert_eq!(symbol.is_ok(), reads, "{package:?} {descriptors:?}");
            made += usize::from(reads);
        };
        for a in texts {
            for b in texts {
                for c in texts {
                    check(&package(a, b, c), &method("f"));
                }
                let run = Descriptor::Method {
                    name: a.into(),
                    disambiguator: b.into(),
                };
                let around = [Descriptor::Namespace, Descriptor::Type, Descriptor::Term];
                for outer in around {
                    check(&package("m", "p", ""), &[outer(b.into()), run.clone()]);
                    let inner = Descriptor::Parameter(b.into());
                    check(&package("m", "p", ""), &[outer(a.into()), inner]);
                }
            }
        }
        assert!(made > 1000, "{made}");
    }
}
