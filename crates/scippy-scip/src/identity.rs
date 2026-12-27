//! Build SCIP symbols.
//!
//! [`global_symbol`] formats a symbol with `scip::symbol`, then parses it back. It rejects the
//! symbol unless the parsed parts equal the input parts. A symbol holds only names, never arena
//! indexes, traversal order, or hash seeds.

use scip::symbol::{format_symbol, parse_symbol};
use scip::types::{
    Descriptor as ScipDescriptor, Package as ScipPackage, Symbol, descriptor::Suffix,
};

use scippy_model::{Package, SymbolId};

use crate::error::ScipError;

/// The SCIP scheme of every symbol that Scippy writes. It is Scippy-owned. Scippy does not claim
/// the identifiers of another indexer.
pub const SCHEME: &str = "scippy";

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
    fn to_scip(&self) -> ScipDescriptor {
        let (name, suffix, disambiguator) = match self {
            Self::Namespace(n) => (n, Suffix::Namespace, ""),
            Self::Type(n) => (n, Suffix::Type, ""),
            Self::Term(n) => (n, Suffix::Term, ""),
            Self::Parameter(n) => (n, Suffix::Parameter, ""),
            Self::Method {
                name,
                disambiguator,
            } => (name, Suffix::Method, disambiguator.as_str()),
        };
        ScipDescriptor {
            name: name.clone(),
            disambiguator: disambiguator.to_string(),
            suffix: suffix.into(),
            ..Default::default()
        }
    }
}

/// The symbol of an entity of `package` that any document can name. An empty field of the package
/// means "not set".
pub fn global_symbol(package: &Package, descriptors: &[Descriptor]) -> Result<SymbolId, ScipError> {
    let fail = |symbol: &str, reason: &str| ScipError::InvalidSymbol {
        symbol: symbol.to_string(),
        reason: reason.to_string(),
    };
    if descriptors.is_empty() {
        return Err(fail("", "a global symbol needs at least one descriptor"));
    }

    // `format_symbol` escapes descriptor names but not the package fields.
    // SCIP escapes a space in those fields as two spaces.
    let escape = |s: &str| s.replace(' ', "  ");
    let formatted = format_symbol(Symbol {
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

    let parsed = parse_symbol(&formatted).map_err(|e| fail(&formatted, &format!("{e:?}")))?;
    let same_package = parsed.package.as_ref().is_some_and(|p| {
        (&p.manager, &p.name, &p.version) == (&package.manager, &package.name, &package.version)
    });
    let same_descriptors = parsed.descriptors.len() == descriptors.len()
        && parsed
            .descriptors
            .iter()
            .zip(descriptors)
            .all(|(parsed, wanted)| {
                let wanted = wanted.to_scip();
                // SCIP parses `name/` as a package descriptor, whatever the writer meant.
                let wanted_suffix = match wanted.suffix.enum_value() {
                    Ok(Suffix::Namespace) => Ok(Suffix::Package),
                    other => other,
                };
                parsed.name == wanted.name
                    && parsed.disambiguator == wanted.disambiguator
                    && parsed.suffix.enum_value() == wanted_suffix
            });
    if parsed.scheme != SCHEME || !same_package || !same_descriptors {
        return Err(fail(
            &formatted,
            "the symbol does not parse back to its parts",
        ));
    }
    SymbolId::parse(&formatted).map_err(|e| fail(&formatted, &e.reason))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn symbol(descriptors: &[Descriptor]) -> Result<SymbolId, ScipError> {
        global_symbol(&package("pip", "proj", "0.1"), descriptors)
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
        let s = global_symbol(&package("pip", "my proj", "1 0"), &method("f")).unwrap();
        assert_eq!(s.as_str(), "scippy pip my  proj 1  0 services/f().");
        let parsed = parse_symbol(s.as_str()).unwrap();
        assert_eq!(parsed.package.name, "my proj");
    }

    #[test]
    fn empty_package_fields_are_dots() {
        let s = global_symbol(&package("", "p", ""), &method("f")).unwrap();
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
            global_symbol(&package("a", ".", "c"), &method("f")).is_err(),
            "a lone dot reads as an empty field"
        );
    }
}
