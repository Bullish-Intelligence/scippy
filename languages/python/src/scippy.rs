//! The Python pack: the engine reads the files and resolves the references.
//!
//! The table and the queries of the pack are in the folder `pack`. This crate embeds them, so a
//! binary needs no file beside it. The project model, the manifest, and the repair of the syntax
//! are in the other modules.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use scippy_core::{
    DeclKind, Descriptor, EngineLanguage, InputProblem, LanguagePack, Manifest, OutsideIdentity,
    PackInput, PackOutput, Package, PrepareError, PreparedPack, ProjectFile, ProjectModel,
    ProjectRelativePath, Scope, SymbolKind, analyze_with_engine,
};
use scippy_engine::{Claim, Grammar, Grammars, Listing, Outside, Pack, PackSource};

use crate::data::BUILTINS_SOURCE;
use crate::manifest::MANIFEST;
use crate::model::{PythonModel, describe, stub_version};
use crate::repair;

/// The package of the standard library, and the module of the builtins in it.
const MANAGER: &str = "python";
const STDLIB_PACKAGE: &str = "python-stdlib";
const BUILTINS_MODULE: &str = "builtins";

/// The Python pack.
pub struct PythonScippyPack;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/pack_embedded.rs"));
}

/// The files of the pack, as the folder `pack` holds them. The build script reads the whole
/// folder, so the list of query files exists once.
fn pack_source() -> PackSource {
    embedded::pack_source()
}

/// The pack, loaded once. The message holds the reason when the embedded files do not load.
fn pack() -> Result<&'static Arc<Pack>, &'static str> {
    static PACK: OnceLock<Result<Arc<Pack>, String>> = OnceLock::new();
    PACK.get_or_init(|| {
        let grammars = Grammars::new().with("python", Grammar::new(tree_sitter_python::LANGUAGE));
        Pack::load(&pack_source(), &grammars)
            .map(Arc::new)
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(String::as_str)
}

impl LanguagePack for PythonScippyPack {
    fn id(&self) -> &'static str {
        "python"
    }

    fn scip_language(&self) -> &'static str {
        "Python"
    }

    fn accepts(&self, path: &Path) -> bool {
        path.extension().is_some_and(|e| e == "py")
    }

    fn prepare(&self, _: &Path) -> Result<Box<dyn PreparedPack>, PrepareError> {
        let pack = pack().map_err(|message| PrepareError {
            pack: self.id(),
            message: format!("the embedded pack does not load: {message}"),
        })?;
        Ok(Box::new(Prepared {
            pack: Arc::clone(pack),
            stdlib: Package {
                manager: MANAGER.to_owned(),
                name: STDLIB_PACKAGE.to_owned(),
                version: stub_version(BUILTINS_SOURCE),
            },
        }))
    }
}

/// The pack of one run.
struct Prepared {
    pack: Arc<Pack>,
    /// The package of the builtins.
    stdlib: Package,
}

impl PreparedPack for Prepared {
    fn root_manifest(&self) -> Option<&'static str> {
        Some(MANIFEST)
    }

    fn project_model(
        &self,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
        lose: &mut dyn FnMut(InputProblem),
    ) -> Box<dyn ProjectModel> {
        Box::new(PythonModel::new(files, manifests, lose))
    }

    fn analyze(&self, input: &PackInput) -> PackOutput {
        analyze_with_engine(&self.pack, self, input)
    }

    /// Every `pyproject.toml` that the engine claims: its search roots come from all of them.
    fn manifest_files(&self, files: &[ProjectFile]) -> Vec<ProjectRelativePath> {
        files
            .iter()
            .filter(|f| self.pack.claims(&f.path) == Some(Claim::Manifest))
            .map(|f| f.path.clone())
            .collect()
    }
}

impl EngineLanguage for Prepared {
    fn repair_syntax(&self, source: &str) -> Option<String> {
        repair::repair(source)
    }

    fn builtin_identity(&self, class: Option<&str>, name: &str, kind: DeclKind) -> OutsideIdentity {
        let module = vec![Descriptor::Namespace(BUILTINS_MODULE.to_owned())];
        let declaration = Scope {
            kind,
            name: name.to_owned(),
        };
        let owner = class.map(|class| Scope {
            kind: DeclKind::Class,
            name: class.to_owned(),
        });
        let identity = describe(module, owner.as_slice(), &declaration, &[]);
        OutsideIdentity {
            package: self.stdlib.clone(),
            descriptors: identity.descriptors,
            kind: identity.kind,
            display_name: identity.display_name,
        }
    }

    /// A module is a namespace of its path, and a name in it is a term below the namespaces. The
    /// engine does not know what the name is, and the stubs write an alias such as `List = list`
    /// as a name of its own, so the symbol of a name is not the symbol of what it aliases.
    fn outside_identity(&self, outside: &Outside) -> OutsideIdentity {
        let mut descriptors: Vec<Descriptor> = outside
            .path()
            .iter()
            .map(|segment| Descriptor::Namespace(segment.clone()))
            .collect();
        let (kind, display_name) = match outside.name() {
            Some(name) => {
                descriptors.push(Descriptor::Term(name.to_owned()));
                (SymbolKind::Unspecified, name.to_owned())
            }
            None => (
                SymbolKind::Module,
                outside.path().last().cloned().unwrap_or_default(),
            ),
        };
        OutsideIdentity {
            package: self.outside_package(outside),
            descriptors,
            kind,
            display_name,
        }
    }
}

impl Prepared {
    /// The package of an outside module. The standard library has its own package, at the version
    /// of the builtins. Any other module is in the package that its first name gives, and the
    /// engine does not know its version.
    fn outside_package(&self, outside: &Outside) -> Package {
        match (outside.listing(), outside.path().first()) {
            (Listing::Unlisted, Some(first)) => Package {
                manager: MANAGER.to_owned(),
                name: first.clone(),
                version: String::new(),
            },
            _ => self.stdlib.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A broken embedded pack must fail here, not in the hands of a user.
    #[test]
    fn the_embedded_pack_loads() {
        if let Err(message) = pack() {
            panic!("the embedded pack does not load: {message}");
        }
        assert!(PythonScippyPack.prepare(Path::new(".")).is_ok());
    }

    /// The embedded files are the files of the folder, so a new query file cannot be missed.
    #[test]
    fn the_embedded_pack_is_the_folder() {
        let folder =
            PackSource::read_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/python"))
                .expect("the pack folder reads");
        let embedded = pack_source();
        assert_eq!(embedded.table, folder.table);
        let mut queries = embedded.queries;
        queries.sort();
        assert_eq!(queries, folder.queries);
    }

    /// The core reads the manifest by the name that the pack gives, and the engine must claim it.
    #[test]
    fn the_engine_claims_the_manifest_that_the_core_reads() {
        let path = ProjectRelativePath::new(MANIFEST).unwrap();
        let claim = pack().unwrap().claims(&path);
        assert_eq!(claim, Some(scippy_engine::Claim::Manifest));
    }
}
