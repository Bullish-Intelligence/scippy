//! The Python project model: the module of a file, and the symbol of a declaration.

use std::collections::BTreeSet;

use scippy_core::{
    DeclKind, Descriptor, Identity, InputProblem, LossReason, Manifest, Package, ProjectModel,
    ProjectRelativePath, Reach, Scope, Severity, Stage, SymbolKind,
};

use crate::manifest::{MANIFEST, Project};

/// The version of the package that holds the builtins, from the header of its source.
pub(crate) fn stub_version(stub: &str) -> String {
    stub.lines()
        .take_while(|line| line.starts_with('#'))
        .filter_map(|line| line.split_once("commit "))
        .filter_map(|(_, rest)| {
            let hash: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
            (hash.len() == 40).then_some(hash)
        })
        .next()
        .map_or_else(String::new, |hash| format!("typeshed-{}", &hash[..12]))
}

/// The set of package directories decides the import root of each file.
pub(crate) struct PythonModel {
    /// Directories that hold an `__init__.py`, as project-relative paths. The root is `""`.
    packages: BTreeSet<String>,
    /// The manifest of the project root.
    project: Project,
}

impl PythonModel {
    /// The model of a project with these files. A manifest of the project root that is not TOML
    /// is lost.
    pub(crate) fn new(
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
        lose: &mut dyn FnMut(InputProblem),
    ) -> Self {
        let paths: Vec<&str> = files.iter().map(ProjectRelativePath::as_str).collect();
        let root = manifests.iter().find(|m| m.path == *MANIFEST);
        let project = root.and_then(|manifest| {
            let project = Project::read(&manifest.text, &paths);
            if project.is_none() {
                lose(InputProblem::at(
                    Severity::Warning,
                    Stage::Discover,
                    LossReason::ManifestError,
                    MANIFEST,
                    "ignored: the manifest is not valid TOML".to_string(),
                ));
            }
            project
        });
        let packages = paths
            .iter()
            .filter_map(|path| match path.rsplit_once('/') {
                Some((dir, "__init__.py")) => Some(dir.to_string()),
                None if *path == "__init__.py" => Some(String::new()),
                _ => None,
            })
            .collect();
        Self {
            packages,
            project: project.unwrap_or_default(),
        }
    }

    /// The import root of a file: the directory above its topmost package directory,
    /// or the directory of the file when that directory is not a package.
    /// The result is a project-relative directory. The project root is `""`.
    fn import_root<'a>(&self, path: &'a str) -> &'a str {
        // A package folder of the manifest decides for the files below it.
        if let Some(package) = self.project.package_of(path) {
            return &path[..package.rfind('/').unwrap_or(0)];
        }
        let mut dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        while self.packages.contains(dir) && !dir.is_empty() {
            dir = dir.rsplit_once('/').map_or("", |(parent, _)| parent);
        }
        dir
    }

    /// The path components of the import root, and the module path below it.
    fn module_parts(&self, path: &str) -> (Vec<String>, Vec<String>) {
        let root = self.import_root(path);
        let below = if root.is_empty() {
            path
        } else {
            &path[root.len() + 1..]
        };
        let split = |s: &str| -> Vec<String> {
            s.split('/')
                .filter(|p| !p.is_empty())
                .map(String::from)
                .collect()
        };
        let mut module = split(below);
        if let Some(last) = module.last_mut() {
            if last == "__init__.py" {
                module.pop();
            } else if let Some(stem) = last.strip_suffix(".py") {
                *last = stem.to_string();
            }
        }
        (split(root), module)
    }

    fn module_descriptors(&self, path: &ProjectRelativePath) -> Vec<Descriptor> {
        let (root, module) = self.module_parts(path.as_str());
        root.into_iter()
            .chain(module)
            .map(Descriptor::Namespace)
            .collect()
    }
}

impl ProjectModel for PythonModel {
    /// The project name and the version from the manifest of the project root.
    fn package(&self) -> Package {
        let named = |name| Package {
            manager: "python".into(),
            name,
            version: self.project.version.clone().unwrap_or_default(),
        };
        match &self.project.name {
            Some(name) => named(name.clone()),
            None => Package {
                version: String::new(),
                ..named("workspace".into())
            },
        }
    }

    /// A package wins over a module of the same name, as in the Python import system.
    /// `a/__init__.py` shadows `a.py` in the same directory.
    fn shadowed_by(&self, path: &ProjectRelativePath) -> Option<ProjectRelativePath> {
        let (dir, name) = path
            .as_str()
            .rsplit_once('/')
            .unwrap_or(("", path.as_str()));
        let stem = name.strip_suffix(".py").filter(|s| *s != "__init__")?;
        let package = if dir.is_empty() {
            stem.to_string()
        } else {
            format!("{dir}/{stem}")
        };
        self.packages
            .contains(&package)
            .then(|| ProjectRelativePath::new(&format!("{package}/__init__.py")).ok())?
    }

    fn module_identity(&self, path: &ProjectRelativePath) -> Option<Identity> {
        let descriptors = self.module_descriptors(path);
        let Some(Descriptor::Namespace(name)) = descriptors.last() else {
            return None;
        };
        Some(Identity {
            reach: Reach::Global,
            display_name: name.clone(),
            descriptors,
            kind: SymbolKind::Module,
        })
    }

    fn identity(
        &self,
        path: &ProjectRelativePath,
        scopes: &[Scope],
        declaration: &Scope,
        siblings: &[Scope],
    ) -> Identity {
        describe(self.module_descriptors(path), scopes, declaration, siblings)
    }
}

/// An anonymous scope has a name that starts with `@`, followed by a byte offset.
fn is_anonymous(scope: &Scope) -> bool {
    scope.name.starts_with('@')
}

/// The identity of a declaration below the given module descriptors.
pub(crate) fn describe(
    module_descriptors: Vec<Descriptor>,
    scopes: &[Scope],
    declaration: &Scope,
    siblings: &[Scope],
) -> Identity {
    let mut descriptors = module_descriptors;

    // A function that no other function holds can be called from another document.
    // Its parameters get global symbols, so that a keyword argument can name one.
    // A lambda is a function without a name. No other document can call it.
    let function_is_global = scopes
        .last()
        .is_some_and(|s| s.kind == DeclKind::Function && !is_anonymous(s))
        && !scopes[..scopes.len() - 1]
            .iter()
            .any(|s| s.kind == DeclKind::Function);
    // A variable that rebinds a parameter of its own function is that parameter.
    let rebinds_parameter = declaration.kind == DeclKind::Variable
        && scopes.last().is_some_and(|s| s.kind == DeclKind::Function)
        && siblings
            .iter()
            .any(|s| s.kind == DeclKind::Parameter && s.name == declaration.name);
    let parameter = Scope {
        kind: DeclKind::Parameter,
        name: declaration.name.clone(),
    };
    let declaration = if rebinds_parameter {
        &parameter
    } else {
        declaration
    };
    // A variable or a field that rebinds a class or a function of its own container is that
    // class or function. `Future = _asyncio.Future` after `class Future`, and `self.plain = v`
    // next to a property `plain`, name one entity. The entity keeps the kind of the class or of
    // the function. For a field, `siblings` lists the members of the class.
    let was_field = declaration.kind == DeclKind::Field;
    let member = if matches!(declaration.kind, DeclKind::Variable | DeclKind::Field) {
        siblings.iter().find(|s| {
            matches!(s.kind, DeclKind::Class | DeclKind::Function) && s.name == declaration.name
        })
    } else {
        None
    };
    let declaration = member.unwrap_or(declaration);

    // The part of the chain that names the owner of the declaration.
    // A `self.x` attribute belongs to the nearest enclosing class.
    let owners: &[Scope] = if was_field {
        let class = scopes.iter().rposition(|s| s.kind == DeclKind::Class);
        &scopes[..class.map_or(0, |i| i + 1)]
    } else {
        scopes
    };
    let inside_function = owners.iter().any(|s| s.kind == DeclKind::Function)
        || (was_field && !scopes.iter().any(|s| s.kind == DeclKind::Class));

    for owner in owners {
        descriptors.push(match owner.kind {
            DeclKind::Class => Descriptor::Type(owner.name.clone()),
            _ => Descriptor::Method {
                name: owner.name.clone(),
                disambiguator: String::new(),
            },
        });
    }
    let in_class = owners.last().is_some_and(|s| s.kind == DeclKind::Class);
    let (last, kind) = match declaration.kind {
        DeclKind::Function => (
            Descriptor::Method {
                name: declaration.name.clone(),
                disambiguator: String::new(),
            },
            if in_class {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            },
        ),
        DeclKind::Class => (
            Descriptor::Type(declaration.name.clone()),
            SymbolKind::Class,
        ),
        DeclKind::Variable => (
            Descriptor::Term(declaration.name.clone()),
            SymbolKind::Variable,
        ),
        DeclKind::Parameter if function_is_global => (
            Descriptor::Parameter(declaration.name.clone()),
            SymbolKind::Parameter,
        ),
        DeclKind::Parameter => (
            Descriptor::Term(declaration.name.clone()),
            SymbolKind::Parameter,
        ),
        DeclKind::Field => (
            Descriptor::Term(declaration.name.clone()),
            SymbolKind::Field,
        ),
        DeclKind::Module => (
            Descriptor::Namespace(declaration.name.clone()),
            SymbolKind::Module,
        ),
        DeclKind::TypeAlias => (
            Descriptor::Type(declaration.name.clone()),
            SymbolKind::TypeAlias,
        ),
        DeclKind::TypeParameter => (
            Descriptor::Term(declaration.name.clone()),
            SymbolKind::TypeParameter,
        ),
        // The query of this pack never captures the other kinds.
        _ => (
            Descriptor::Term(declaration.name.clone()),
            SymbolKind::Variable,
        ),
    };
    descriptors.push(last);

    let local = if declaration.kind == DeclKind::Parameter {
        !function_is_global
    } else if declaration.kind == DeclKind::TypeParameter {
        // Only the document that declares a type parameter can address it.
        true
    } else {
        inside_function
    };
    Identity {
        reach: if local {
            Reach::Document
        } else {
            Reach::Global
        },
        descriptors,
        kind,
        display_name: declaration.name.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The model of a project with these files and no manifest.
    fn model(files: &[&str]) -> PythonModel {
        let path = |p: &&str| ProjectRelativePath::new(p).unwrap();
        let files: Vec<_> = files.iter().map(path).collect();
        PythonModel::new(&files, &[], &mut |problem| panic!("{problem:?}"))
    }

    #[test]
    fn the_import_root_is_the_directory_above_the_topmost_package() {
        let model = model(&[
            "app.py",
            "src/app.py",
            "src/services.py",
            "lib/pkg/__init__.py",
            "lib/pkg/mod.py",
            "lib/pkg/sub/__init__.py",
            "lib/pkg/sub/leaf.py",
            "__init__.py",
            "top/__init__.py",
        ]);
        assert_eq!(model.import_root("app.py"), "");
        assert_eq!(model.import_root("src/app.py"), "src");
        assert_eq!(model.import_root("lib/pkg/mod.py"), "lib");
        assert_eq!(model.import_root("lib/pkg/sub/leaf.py"), "lib");
        assert_eq!(model.import_root("lib/pkg/sub/__init__.py"), "lib");
        // A package at the project root has the project root as its import root.
        assert_eq!(model.import_root("top/__init__.py"), "");
    }

    #[test]
    fn module_paths_come_from_the_import_root() {
        let model = model(&["lib/pkg/__init__.py", "lib/pkg/sub/__init__.py"]);
        let parts = |p: &str| model.module_parts(p);
        assert_eq!(
            parts("lib/pkg/mod.py"),
            (vec!["lib".into()], vec!["pkg".into(), "mod".into()])
        );
        assert_eq!(
            parts("lib/pkg/sub/__init__.py"),
            (vec!["lib".into()], vec!["pkg".into(), "sub".into()])
        );
        assert_eq!(parts("x.py"), (vec![], vec!["x".into()]));
    }

    fn scope(kind: DeclKind, name: &str) -> Scope {
        Scope {
            kind,
            name: name.to_string(),
        }
    }

    #[test]
    fn a_package_shadows_a_module_of_the_same_name() {
        let model = model(&[
            "a.py",
            "a/__init__.py",
            "src/util.py",
            "src/util/__init__.py",
            "src/util/extra.py",
            "solo.py",
            "pkg/__init__.py",
            "pkg/mod.py",
            "pkg/sub.py",
            "pkg/sub/leaf.py",
        ]);
        let shadowed = |p: &str| {
            model
                .shadowed_by(&ProjectRelativePath::new(p).unwrap())
                .map(|w| w.as_str().to_string())
        };
        assert_eq!(shadowed("a.py").as_deref(), Some("a/__init__.py"));
        assert_eq!(
            shadowed("src/util.py").as_deref(),
            Some("src/util/__init__.py")
        );
        // Another module of the package stays. So does a module with no package of its name.
        assert_eq!(shadowed("src/util/extra.py"), None);
        assert_eq!(shadowed("solo.py"), None);
        assert_eq!(shadowed("pkg/mod.py"), None);
        // A directory without `__init__.py` is not a package. It does not shadow a module.
        assert_eq!(shadowed("pkg/sub.py"), None);
        // A package file never shadows itself.
        assert_eq!(shadowed("a/__init__.py"), None);
    }

    #[test]
    fn a_module_gets_a_namespace_symbol_from_its_import_root() {
        let model = model(&["lib/pkg/__init__.py", "lib/pkg/mod.py", "__init__.py"]);
        let identity = |p: &str| model.module_identity(&ProjectRelativePath::new(p).unwrap());
        let names = |p: &str| -> Option<(Vec<String>, String)> {
            identity(p).map(|i| {
                assert_eq!(i.reach, Reach::Global);
                assert_eq!(i.kind, SymbolKind::Module);
                let names = i
                    .descriptors
                    .iter()
                    .map(|d| match d {
                        Descriptor::Namespace(n) => n.clone(),
                        other => panic!("{other:?}"),
                    })
                    .collect();
                (names, i.display_name)
            })
        };
        assert_eq!(
            names("lib/pkg/mod.py"),
            Some((vec!["lib".into(), "pkg".into(), "mod".into()], "mod".into()))
        );
        // A package file names the package.
        assert_eq!(
            names("lib/pkg/__init__.py"),
            Some((vec!["lib".into(), "pkg".into()], "pkg".into()))
        );
        assert_eq!(names("x.py"), Some((vec!["x".into()], "x".into())));
        // A package file at the project root has no module name.
        assert!(identity("__init__.py").is_none());
    }

    fn names(identity: &Identity) -> Vec<String> {
        identity
            .descriptors
            .iter()
            .map(|d| match d {
                Descriptor::Namespace(n) => format!("{n}/"),
                Descriptor::Type(n) => format!("{n}#"),
                Descriptor::Term(n) => format!("{n}."),
                Descriptor::Method { name, .. } => format!("{name}()."),
                Descriptor::Parameter(n) => format!("({n})"),
            })
            .collect()
    }

    #[test]
    fn a_parameter_of_a_global_function_is_global() {
        let model = model(&[]);
        let path = ProjectRelativePath::new("m.py").unwrap();
        let param = scope(DeclKind::Parameter, "x");
        let id = |scopes: &[Scope], decl: &Scope, siblings: &[Scope]| {
            model.identity(&path, scopes, decl, siblings)
        };
        let function = [scope(DeclKind::Function, "f")];
        let found = id(&function, &param, &[]);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(found.kind, SymbolKind::Parameter);
        assert_eq!(names(&found), ["m/", "f().", "(x)"]);
        // A method gives its class to the path. `self` is a parameter like any other.
        let method = [scope(DeclKind::Class, "C"), scope(DeclKind::Function, "m")];
        let found = id(&method, &scope(DeclKind::Parameter, "self"), &[]);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(names(&found), ["m/", "C#", "m().", "(self)"]);
        // A function that another function holds is out of reach. So are its parameters.
        let inner = [
            scope(DeclKind::Function, "f"),
            scope(DeclKind::Function, "g"),
        ];
        assert_eq!(id(&inner, &param, &[]).reach, Reach::Document);
        // A lambda in a class body has no function. Its parameter stays local.
        let class = [scope(DeclKind::Class, "C")];
        assert_eq!(id(&class, &param, &[]).reach, Reach::Document);
        assert_eq!(id(&[], &param, &[]).reach, Reach::Document);
    }

    #[test]
    fn a_variable_that_rebinds_a_parameter_is_the_parameter() {
        let model = model(&[]);
        let path = ProjectRelativePath::new("m.py").unwrap();
        let function = [scope(DeclKind::Function, "f")];
        let variable = scope(DeclKind::Variable, "x");
        let siblings = [scope(DeclKind::Parameter, "x")];
        let found = model.identity(&path, &function, &variable, &siblings);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(found.kind, SymbolKind::Parameter);
        assert_eq!(names(&found), ["m/", "f().", "(x)"]);
        // Another name stays a local variable.
        let other = scope(DeclKind::Variable, "y");
        assert_eq!(
            model.identity(&path, &function, &other, &siblings).reach,
            Reach::Document
        );
        // A class body variable never takes the parameter of a lambda.
        let class = [scope(DeclKind::Class, "C")];
        let found = model.identity(&path, &class, &variable, &siblings);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(names(&found), ["m/", "C#", "x."]);
    }

    #[test]
    fn a_variable_or_a_field_that_rebinds_a_member_is_the_member() {
        let model = model(&[]);
        let path = ProjectRelativePath::new("m.py").unwrap();
        let id = |scopes: &[Scope], decl: &Scope, siblings: &[Scope]| {
            model.identity(&path, scopes, decl, siblings)
        };
        // A module variable that rebinds a class is the class, with the kind of the class.
        let variable = scope(DeclKind::Variable, "Future");
        let class_sibling = [scope(DeclKind::Class, "Future")];
        let found = id(&[], &variable, &class_sibling);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(found.kind, SymbolKind::Class);
        assert_eq!(names(&found), ["m/", "Future#"]);
        // A module variable that rebinds a function is the function.
        let function_sibling = [scope(DeclKind::Function, "Future")];
        let found = id(&[], &variable, &function_sibling);
        assert_eq!(found.kind, SymbolKind::Function);
        assert_eq!(names(&found), ["m/", "Future()."]);
        // In a class body, the function is a method.
        let class = [scope(DeclKind::Class, "C")];
        let found = id(&class, &variable, &function_sibling);
        assert_eq!(found.kind, SymbolKind::Method);
        assert_eq!(names(&found), ["m/", "C#", "Future()."]);
        // A field next to a property of its class is the method.
        let field = scope(DeclKind::Field, "Future");
        let method = [scope(DeclKind::Class, "C"), scope(DeclKind::Function, "m")];
        let found = id(&method, &field, &function_sibling);
        assert_eq!(found.reach, Reach::Global);
        assert_eq!(found.kind, SymbolKind::Method);
        assert_eq!(names(&found), ["m/", "C#", "Future()."]);
        // A name that no member has stays a variable or a field.
        let other = [
            scope(DeclKind::Class, "Other"),
            scope(DeclKind::Variable, "Future"),
        ];
        let found = id(&[], &variable, &other[1..]);
        assert_eq!(found.kind, SymbolKind::Variable);
        let found = id(&method, &field, &other);
        assert_eq!(found.kind, SymbolKind::Field);
        assert_eq!(names(&found), ["m/", "C#", "Future."]);
        // A member of another kind does not merge: a variable next to a variable.
        let found = id(&[], &variable, &[scope(DeclKind::Variable, "Future")]);
        assert_eq!(found.kind, SymbolKind::Variable);
        // In a function, the merge stays local to the document.
        let function = [scope(DeclKind::Function, "f")];
        let found = id(&function, &variable, &class_sibling);
        assert_eq!(found.reach, Reach::Document);
    }
}
