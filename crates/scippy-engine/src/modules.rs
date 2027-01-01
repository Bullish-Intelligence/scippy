//! Lookup in a language whose modules form a tree that the code declares.
//!
//! A pack with a `[modules]` table uses these rules in place of the plain scope lookup:
//!
//! - A module is a file, or a scope inside a file. The code declares each module, also one that has
//!   its own file. A file that no code declares holds the first module of a package.
//! - A name in code means the declaration in the nearest scope that binds it. In one scope, a
//!   written name wins over a name that a star import brings. The search stops at the module.
//! - Each name of a path is looked up in what the name before it stands for: a module, a type, or a
//!   package. The parts of a type are the names in its body, and the names in the extensions of the
//!   type anywhere in the project.
//!
//! The lookup never guesses. A name that it does not find in the scope that the rules give has no
//! target, also when another scope has a declaration of that name.

use std::cell::OnceCell;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};

use scippy_model::DeclKind;

use crate::facts::{
    ANY, Binding, Expr, LocalDef, Reach, RefIndex, RefKind, ScopeId, TYPES, VALUES, joins,
};
use crate::inventory::FileId;
use crate::outcome::{DefId, Entity, Listing, Outcome, Outside, Reason, Route, Target};
use crate::packages::{Package, module_candidates};
use crate::resolver::{Answer, QueryKey, QueryValue, Reached, Resolver, Settled};
use crate::roots::{dir_of, join};
use crate::span::Span;
use crate::tables::ModuleTable;
use crate::typing::Atom;

/// A module: a file and the scope of the module in it.
pub(crate) type Module = (FileId, ScopeId);

/// A place in the code: a file and a byte of it.
pub(crate) type Spot = (FileId, u32);

/// What a name of a path stands for, as the place to look the next name up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Module(Module),
    /// A type, an interface, or a variant of a type.
    Type(Entity),
    /// The block of an extension of a type that the project does not declare.
    Block(FileId, ScopeId),
    /// A module or a type outside the project.
    Outside(Vec<String>, Listing),
    No(Reason),
}

/// An extension of a type: the scope of its names, and the interface that it implements.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Block {
    pub file: FileId,
    pub body: ScopeId,
    /// The type that the head of the block names.
    pub ty: Span,
    pub interface: Option<Span>,
}

/// The implementations that are not for one type of the project.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Wide {
    /// For every type with the bounds.
    Any,
    /// For a reference to every such type.
    ByRef,
    /// For a pointer of the pack, by its path.
    Outside(String),
}

/// The module tree of a project.
#[derive(Default)]
pub(crate) struct Tree {
    /// The file of each module that the code declares with its own file.
    files: HashMap<DefId, FileId>,
    /// The module that declares the module of a file.
    parents: HashMap<FileId, Module>,
    /// The extensions of each type.
    blocks: OnceCell<HashMap<DefId, Vec<Block>>>,
    /// The extensions that are not for one type.
    wide: OnceCell<Vec<(Wide, Block)>>,
    /// The words of the code that a macro can change.
    reached: OnceCell<HashSet<String>>,
    /// The names that the project declares, and those of its methods.
    declared: OnceCell<(HashSet<String>, HashSet<String>)>,
    /// Whether a file writes the name of an interface, as far as the run asked.
    named: RefCell<HashMap<(FileId, DefId), bool>>,
}

/// Whether a name can come through a star import.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Globs {
    Follow,
    /// The name is the first name of the path of a star import. It can come through a star import
    /// whose own first name needs none.
    Once,
    Skip,
}

/// What the bindings of one name in one place give.
enum Here {
    Found(Outcome),
    /// The place binds no such name in the namespace.
    Nothing,
}

impl Tree {
    pub fn build(resolver: &Resolver<'_>, table: &ModuleTable) -> Self {
        let mut tree = Self::default();
        let mut open: Vec<(DefId, Option<String>)> = Vec::new();
        for file in resolver.inventory().ids() {
            let facts = resolver.facts(file);
            open.extend(
                facts
                    .def_ids()
                    .filter_map(|local| match &facts.def(local).binding {
                        Binding::ModuleFile { path } => Some((DefId { file, local }, path.clone())),
                        _ => None,
                    }),
            );
        }
        // A file has the files of its modules in a folder with its own name, unless it holds the
        // first module of a package. Nothing declares such a file, so it comes second.
        for beside in [false, true] {
            open.retain(|(id, path)| {
                let file = resolver.path_of(id.file);
                let name = file.rsplit('/').next().unwrap_or("");
                let is_beside = table.beside.iter().any(|b| b == name);
                if beside && (is_beside || tree.parents.contains_key(&id.file)) {
                    return false;
                }
                let found = resolver.module_file(*id, path.as_deref(), beside || is_beside);
                let Some(child) = found.filter(|child| *child != id.file) else {
                    return true;
                };
                let scope = resolver.def(*id).scope;
                let module = resolver.module_of_scope(id.file, scope);
                tree.files.insert(*id, child);
                tree.parents.entry(child).or_insert(module);
                false
            });
        }
        tree
    }
}

/// What the extensions that implement an interface say.
#[derive(Default)]
pub(crate) struct Implementations {
    /// The type of the project that implements the interface, by the place of the name of the
    /// interface in the head of the extension.
    pub types: HashMap<(FileId, Span), DefId>,
    /// The method of an interface of the project that each method of such a block implements.
    pub methods: HashMap<DefId, DefId>,
}

impl Resolver<'_> {
    /// The file that a module declaration names.
    fn module_file(&self, id: DefId, written: Option<&str>, beside: bool) -> Option<FileId> {
        let path = self.path_of(id.file);
        let own_folder = dir_of(path);
        if let Some(written) = written {
            let target = crate::roots::place(own_folder, written)?;
            return self.inventory().id_of(&target);
        }
        let mut dir = if beside {
            own_folder.to_owned()
        } else {
            let name = path.rsplit('/').next().unwrap_or("");
            let stem = name.split_once('.').map_or(name, |(stem, _)| stem);
            join(own_folder, stem)
        };
        let facts = self.facts(id.file);
        let mut around: Vec<&str> = facts
            .scope_chain(facts.def(id.local).scope)
            .filter(|s| facts.scope(*s).isolated)
            .filter_map(|s| facts.index.owner_of.get(&s))
            .map(|owner| facts.def(*owner).name.as_str())
            .collect();
        around.reverse();
        for name in around {
            dir = join(&dir, name);
        }
        let table = self.pack.paths.as_ref()?;
        module_candidates(table, &dir, &self.def(id).name)
            .iter()
            .find_map(|candidate| self.inventory().id_of(candidate))
    }

    /// The module that holds the scope.
    pub(crate) fn module_of_scope(&self, file: FileId, scope: ScopeId) -> Module {
        let facts = self.facts(file);
        let found = facts.scope_chain(scope).find(|s| facts.scope(*s).isolated);
        (file, found.unwrap_or(ScopeId::ROOT))
    }

    fn module_at(&self, file: FileId, at: u32) -> Module {
        self.module_of_scope(file, self.facts(file).scopes.span_at(at))
    }

    fn parent_of(&self, (file, scope): Module) -> Option<Module> {
        if scope == ScopeId::ROOT {
            return self.tree().parents.get(&file).copied();
        }
        let above = self.facts(file).scope(scope).parent?;
        Some(self.module_of_scope(file, above))
    }

    /// The module and the modules above it. A file that declares itself ends the walk.
    fn modules_above(&self, from: Module) -> Vec<Module> {
        let mut found = vec![from];
        while let Some(next) = self.parent_of(found[found.len() - 1]) {
            if found.contains(&next) {
                break;
            }
            found.push(next);
        }
        found
    }

    /// The answer for a reference of a pack with a module tree.
    pub(crate) fn in_modules(&self, file: FileId, index: RefIndex) -> Answer {
        let r = self.facts(file).reference(index);
        let (at, name) = (r.span.start, r.name.as_str());
        let route = match &r.kind {
            RefKind::Scoped { .. } => Route::Module,
            RefKind::PathSegment { .. } => Route::Segment,
            RefKind::ImportName { .. } => Route::Import,
            _ => Route::Scope,
        };
        let outcome = match &r.kind {
            RefKind::Plain => self.name_at(file, name, at, r.namespace),
            RefKind::Scoped { scope } => self.scoped(file, name, at, *scope, r.namespace),
            RefKind::Qualified { object, .. } => {
                // Without a declaration of the name in the project, the type of the value costs
                // time and says nothing. Only a method can be called.
                if !self.can_be_part(name, r.namespace) {
                    return Answer::unresolved(Reason::MemberNotFound);
                }
                let object = self.ty_of_expr(file, *object);
                return self.member_of(file, &object, r.span);
            }
            RefKind::PathSegment { prefix, tree } => {
                let names = self.split_keeping_root(prefix);
                self.path(file, at, &names, TYPES, *tree)
            }
            RefKind::ImportName { binding } => self.follow_item(
                DefId {
                    file,
                    local: *binding,
                },
                ANY,
            ),
            RefKind::Member | RefKind::Named { .. } | RefKind::Field { .. } => {
                Outcome::no(Reason::NoObject)
            }
        };
        match outcome {
            Outcome::Unresolved(reason) => Answer::unresolved(reason),
            found => Answer::new(found, route),
        }
    }

    fn scoped(
        &self,
        file: FileId,
        name: &str,
        at: u32,
        scope: Option<Span>,
        namespace: u8,
    ) -> Outcome {
        let place = match scope {
            Some(scope) => self.place_at(file, scope),
            None => {
                return self
                    .package(file, name, true)
                    .unwrap_or(Outcome::no(Reason::ModuleNotFound));
            }
        };
        self.part_of(&place, name, namespace, (file, at))
    }

    /// The names of a path. The first one is empty for a path that starts at the packages.
    fn split_keeping_root<'p>(&self, path: &'p str) -> Vec<&'p str> {
        match &self.pack.paths {
            Some(table) if !path.is_empty() => path.split(table.separator.as_str()).collect(),
            _ => Vec::new(),
        }
    }

    /// The meaning of a path in the code at `at`. The names before the last one are types or
    /// modules. `skip` is the import that holds the path: a path never starts at a name of its own import.
    pub(crate) fn path(
        &self,
        file: FileId,
        at: u32,
        names: &[&str],
        namespace: u8,
        skip: Option<Span>,
    ) -> Outcome {
        self.path_with(file, at, names, namespace, skip, Globs::Follow)
    }

    fn path_with(
        &self,
        file: FileId,
        at: u32,
        names: &[&str],
        namespace: u8,
        skip: Option<Span>,
        globs: Globs,
    ) -> Outcome {
        let last = names.len().saturating_sub(1);
        let space = |i: usize| if i == last { namespace } else { TYPES };
        let mut found = Outcome::no(Reason::ModuleNotFound);
        for (i, name) in names.iter().enumerate() {
            found = match i {
                0 if name.is_empty() => continue,
                0 => match self.word(file, at, name) {
                    Some(place) => self.outcome_of(&place),
                    None => self.lexical(file, name, at, space(0), skip, globs),
                },
                1 if names[0].is_empty() => self
                    .package(file, name, true)
                    .unwrap_or(Outcome::no(Reason::ModuleNotFound)),
                _ => self.part_of(&self.place_of(&found), name, space(i), (file, at)),
            };
        }
        found
    }

    /// The module that a word of the language names, as the first name of a path.
    fn word(&self, file: FileId, at: u32, name: &str) -> Option<Place> {
        let words = self.pack.modules.as_ref()?;
        let here = self.module_at(file, at);
        let found = if name == words.current {
            Some(here)
        } else if name == words.parent {
            self.parent_of(here)
        } else if name == words.root {
            self.modules_above(here).last().copied()
        } else if name == words.own_type {
            return Some(self.own_type(file, at));
        } else {
            return None;
        };
        Some(found.map_or(Place::No(Reason::ModuleNotFound), Place::Module))
    }

    /// What a name that stands alone means at `at`.
    fn name_at(&self, file: FileId, name: &str, at: u32, namespace: u8) -> Outcome {
        match &self.pack.modules {
            Some(words) if name == words.own_type => self.outcome_of(&self.own_type(file, at)),
            _ => self.lexical(file, name, at, namespace, None, Globs::Follow),
        }
    }

    /// The nearest binding of a name that the code at `at` sees.
    pub(crate) fn lexical(
        &self,
        file: FileId,
        name: &str,
        at: u32,
        namespace: u8,
        skip: Option<Span>,
        globs: Globs,
    ) -> Outcome {
        let facts = self.facts(file);
        let mut locals_hidden = false;
        let mut open_glob = false;
        let visible_here = facts.defs_visible(name, at);
        for scope in facts.scope_chain(facts.scopes.span_at(at)) {
            let mut seen: Vec<(u32, LocalDef)> = visible_here
                .iter()
                .filter_map(|&id| {
                    let def = facts.def(id);
                    let Reach::Lexical { visible, .. } = def.reach else {
                        return None;
                    };
                    let here = def.scope == scope
                        && joins(namespace, def.namespace)
                        && !(def.decl().is_none() && skip == Some(def.extent))
                        && !(locals_hidden && def.is_local() && !def.is_type_parameter());
                    here.then_some((visible.start, id))
                })
                .collect();
            // A later binding hides an earlier one of the same scope.
            let latest = seen.iter().map(|(start, _)| *start).max();
            seen.retain(|(start, _)| Some(*start) == latest);
            let ids: Vec<LocalDef> = seen.into_iter().map(|(_, id)| id).collect();
            if let Here::Found(outcome) = self.bound(file, &ids, namespace) {
                return outcome;
            }
            if globs != Globs::Skip && facts.index.globs_in.contains_key(&scope) {
                match self.through_star(file, scope, name, namespace, globs) {
                    Outcome::Unresolved(Reason::NameNotInModule | Reason::Cyclic) => {}
                    Outcome::Unresolved(Reason::GlobImportInFile) => open_glob = true,
                    found => return found,
                }
            }
            locals_hidden |= facts.scope(scope).hides_locals;
            if facts.scope(scope).isolated {
                break;
            }
        }
        let package = (namespace != VALUES).then(|| self.package(file, name, skip.is_some()));
        if let Some(found) = package.flatten() {
            return found;
        }
        if let Some(kind) = self.pack.builtins.get(name) {
            return Outcome::Resolved(Target::Builtin(*kind));
        }
        Outcome::no(if open_glob {
            Reason::GlobImportInFile
        } else {
            Reason::NoBinding
        })
    }

    /// The first module of a package that the code of the file can name, or a package outside the
    /// project. `written_as_package`: only a package can have the name here, so a file with no
    /// manifest gives an outside package.
    fn package(&self, file: FileId, name: &str, written_as_package: bool) -> Option<Outcome> {
        let paths = self.pack.paths.as_ref()?;
        let outside = |listing| {
            let target = Outside::new(vec![name.to_owned()], None, listing);
            Some(Outcome::Resolved(Target::Outside(target)))
        };
        let (package, has_manifest) = self.inventory().packages().named(self.path_of(file), name);
        match package {
            Some(Package::Entry(entry)) => Some(
                self.inventory()
                    .id_of(entry)
                    .map_or(Outcome::no(Reason::ModuleNotFound), Outcome::module),
            ),
            Some(Package::Outside) => outside(Listing::Unlisted),
            None if paths.external.contains(name) => outside(Listing::Listed),
            None if !has_manifest && written_as_package => outside(Listing::Unlisted),
            None => None,
        }
    }

    /// What these bindings of one name give together. A binding that brings the name in the other
    /// namespace only is no binding of it here.
    fn bound(&self, file: FileId, ids: &[LocalDef], namespace: u8) -> Here {
        let mut reached = Reached::default();
        let mut any = false;
        let mut outside = Vec::new();
        let mut declared = false;
        for local in ids {
            let id = DefId {
                file,
                local: *local,
            };
            // A declaration leads to itself. A name with many bindings has one list of sites, not
            // an entity for each.
            if matches!(self.def(id).binding, Binding::Declared(_)) {
                (any, declared) = (true, true);
                reached.sites.push(id);
                continue;
            }
            let outcome = self.follow_item(id, namespace);
            if let Outcome::Unresolved(Reason::NameNotInModule | Reason::Cyclic) = outcome {
                let elsewhere = namespace != ANY
                    && matches!(
                        self.follow_item(id, ANY),
                        Outcome::Resolved(_) | Outcome::Unresolved(Reason::Cyclic)
                    );
                if elsewhere || outcome == Outcome::no(Reason::Cyclic) {
                    continue;
                }
            }
            any = true;
            match outcome {
                Outcome::Resolved(Target::Outside(_)) => outside.push(outcome),
                found => reached.add(found),
            }
        }
        if !any {
            return Here::Nothing;
        }
        // One scope declares a name once in a namespace. An import of the same name from outside
        // the project then brings something else, such as a macro.
        if !declared {
            for outcome in outside {
                reached.add(outcome);
            }
        }
        Here::Found(match reached.settle(self) {
            Settled::Answer(outcome) => outcome,
            Settled::Failed(reason) => Outcome::no(reason),
        })
    }

    /// The declaration itself, or what an import brings.
    pub(crate) fn follow_item(&self, id: DefId, namespace: u8) -> Outcome {
        match &self.def(id).binding {
            Binding::Declared(_) => Outcome::Resolved(Target::Entity(self.entity_of(id))),
            Binding::ModuleFile { .. } => self
                .tree()
                .files
                .get(&id)
                .map_or(Outcome::no(Reason::ModuleNotFound), |f| Outcome::module(*f)),
            Binding::Imported(_) => self.query(QueryKey::Item(id, namespace)),
        }
    }

    /// What an import brings.
    pub(crate) fn find_item(&self, id: DefId, namespace: u8) -> Outcome {
        let Binding::Imported(import) = &self.def(id).binding else {
            return Outcome::no(Reason::NoBinding);
        };
        let mut names = self.split_keeping_root(&import.module);
        names.extend(import.item.as_deref());
        let extent = self.def(id).extent;
        self.path(id.file, extent.start, &names, namespace, Some(extent))
    }

    fn query(&self, key: QueryKey) -> Outcome {
        let value = self.queries.get(key, self);
        match value {
            _ if self.limit_hit() => Outcome::no(Reason::TooDeep),
            QueryValue::Outcome(outcome) => outcome,
            QueryValue::Order(_) | QueryValue::Type(_) => Outcome::no(Reason::NoBinding),
        }
    }

    /// The name that the star imports of a scope bring. [`Reason::NameNotInModule`] says that they
    /// do not bring it, and [`Reason::GlobImportInFile`] that one from outside the project can.
    fn through_star(
        &self,
        file: FileId,
        scope: ScopeId,
        name: &str,
        namespace: u8,
        globs: Globs,
    ) -> Outcome {
        let once = globs == Globs::Once;
        let key = QueryKey::Star(file, scope, name.to_owned(), namespace, once);
        self.query(key)
    }

    /// The search goes through the star imports level by level, and through each module once.
    pub(crate) fn search_stars(
        &self,
        file: FileId,
        scope: ScopeId,
        name: &str,
        namespace: u8,
        once: bool,
    ) -> Outcome {
        let sees = self.modules_above(self.module_of_scope(file, scope));
        let mut visited: HashSet<Module> = HashSet::from([(file, scope)]);
        let mut open: VecDeque<Module> = VecDeque::from([(file, scope)]);
        let mut reached = Reached::default();
        let (mut any, mut outside) = (false, false);
        while let Some(from) = open.pop_front() {
            let facts = self.facts(from.0);
            for place in facts.index.globs_in.get(&from.1).into_iter().flatten() {
                let glob = &facts.globs[*place];
                if from != (file, scope) && !glob.public && !sees.contains(&from) {
                    continue;
                }
                match self.place_of(&self.star_target(from.0, *place, once)) {
                    Place::Module(module) => {
                        if !visited.insert(module) {
                            continue;
                        }
                        let ids: Vec<LocalDef> = self
                            .names_in(module, name, namespace)
                            .into_iter()
                            .filter(|id| {
                                self.facts(module.0).def(*id).public || sees.contains(&module)
                            })
                            .collect();
                        match self.bound(module.0, &ids, namespace) {
                            Here::Found(outcome) => {
                                any = true;
                                reached.add(outcome);
                            }
                            Here::Nothing => open.push_back(module),
                        }
                    }
                    Place::Type(entity) => {
                        let found = self.own_parts(&entity, name, namespace);
                        if !found.is_empty() {
                            any = true;
                            for one in self.entities(&found) {
                                reached.add(Outcome::Resolved(Target::Entity(one)));
                            }
                        }
                    }
                    Place::Outside(..) | Place::No(_) => outside = true,
                    Place::Block(..) => {}
                }
            }
        }
        if any {
            return match reached.settle(self) {
                Settled::Answer(outcome) => outcome,
                Settled::Failed(reason) => Outcome::no(reason),
            };
        }
        Outcome::no(if outside {
            Reason::GlobImportInFile
        } else {
            Reason::NameNotInModule
        })
    }

    /// The module or the type whose names a star import brings.
    fn star_target(&self, file: FileId, place: usize, once: bool) -> Outcome {
        self.query(QueryKey::StarTarget(file, place, once))
    }

    pub(crate) fn find_star_target(&self, file: FileId, place: usize, once: bool) -> Outcome {
        let glob = &self.facts(file).globs[place];
        let names = self.split_keeping_root(&glob.module);
        let globs = if once { Globs::Skip } else { Globs::Once };
        let at = glob.whole.start;
        self.path_with(file, at, &names, TYPES, Some(glob.whole), globs)
    }

    /// The bindings that a module writes for a name.
    pub(crate) fn names_in(
        &self,
        (file, scope): Module,
        name: &str,
        namespace: u8,
    ) -> Vec<LocalDef> {
        let facts = self.facts(file);
        facts
            .defs_named(name)
            .iter()
            .copied()
            .filter(|id| {
                let def = facts.def(*id);
                def.scope == scope
                    && matches!(def.reach, Reach::Lexical { .. })
                    && !def.is_local()
                    && joins(namespace, def.namespace)
            })
            .collect()
    }

    /// The code at `from` can use the private names of the scope.
    pub(crate) fn sees_private(&self, from: Spot, scope: Module) -> bool {
        let module = self.module_of_scope(scope.0, scope.1);
        self.modules_above(self.module_at(from.0, from.1))
            .contains(&module)
    }

    /// The name `name` in what a path in the code at `from` stands for.
    fn part_of(&self, place: &Place, name: &str, namespace: u8, from: Spot) -> Outcome {
        match place {
            Place::Module(module) => self.in_module(*module, name, namespace, from),
            Place::Type(entity) => {
                if !self.eval_begin() {
                    return Outcome::no(Reason::TooDeep);
                }
                let found = self.part_of_type(entity, name, namespace, from);
                if self.eval_end() {
                    return Outcome::no(Reason::TooDeep);
                }
                found
            }
            Place::Block(file, body) => {
                let found = self.parts_of_scope(*file, *body, name, namespace);
                self.answer_of(self.entities(&found), Reason::MemberNotFound, Route::Typed)
                    .outcome
            }
            Place::Outside(path, listing) => Outcome::Resolved(Target::Outside(Outside::new(
                path.clone(),
                Some(name.to_owned()),
                *listing,
            ))),
            Place::No(reason) => Outcome::no(match reason {
                Reason::TooDeep => Reason::TooDeep,
                _ => Reason::ReceiverUnknown,
            }),
        }
    }

    fn in_module(&self, module: Module, name: &str, namespace: u8, from: Spot) -> Outcome {
        let words = self.pack.modules.as_ref();
        if words.is_some_and(|w| w.parent == name) {
            let above = self.parent_of(module);
            return above.map_or(Outcome::no(Reason::ModuleNotFound), |m| {
                self.outcome_of(&Place::Module(m))
            });
        }
        let mut ids = self.names_in(module, name, namespace);
        let facts = self.facts(module.0);
        if ids.iter().any(|id| !facts.def(*id).public) && !self.sees_private(from, module) {
            ids.retain(|id| facts.def(*id).public);
        }
        if let Here::Found(outcome) = self.bound(module.0, &ids, namespace) {
            return outcome;
        }
        self.through_star(module.0, module.1, name, namespace, Globs::Follow)
    }

    /// The names of a scope that code reaches through a path only.
    pub(crate) fn parts_of_scope(
        &self,
        file: FileId,
        scope: ScopeId,
        name: &str,
        namespace: u8,
    ) -> Vec<DefId> {
        let facts = self.facts(file);
        facts
            .declared_in(scope, name)
            .iter()
            .filter(|id| {
                let def = facts.def(**id);
                matches!(def.reach, Reach::Member) && joins(namespace, def.namespace)
            })
            .map(|local| DefId {
                file,
                local: *local,
            })
            .collect()
    }

    /// The names in the body of a type.
    pub(crate) fn own_parts(&self, entity: &Entity, name: &str, namespace: u8) -> Vec<DefId> {
        let mut found = Vec::new();
        for id in entity.sites() {
            let body = self.def(*id).decl().and_then(|d| d.body);
            if let Some(scope) = body.and_then(|b| self.facts(id.file).scope_of_extent(b)) {
                found.extend(self.parts_of_scope(id.file, scope, name, namespace));
            }
        }
        found
    }

    /// A part of a type, also of a type that another name stands for.
    fn part_of_type(&self, entity: &Entity, name: &str, namespace: u8, from: Spot) -> Outcome {
        let answer = |found: Vec<DefId>| {
            self.answer_of(self.entities(&found), Reason::MemberNotFound, Route::Typed)
                .outcome
        };
        let own = self.own_parts(entity, name, namespace);
        if !own.is_empty() {
            return answer(own);
        }
        let first = entity.sites()[0];
        if self.def(first).kind() == Some(DeclKind::TypeAlias) {
            return match self.behind_alias(Place::Type(entity.clone())) {
                Place::Type(same) if same.sites()[0] == first => {
                    Outcome::no(Reason::MemberNotFound)
                }
                place => self.part_of(&place, name, namespace, from),
            };
        }
        answer(self.parts_of_type(entity, name, namespace, from))
    }

    /// The declarations of a part of a type: in its body or in an extension of it. A name that no
    /// interface gives wins over one of an interface. Several interfaces can give one name.
    pub(crate) fn parts_of_type(
        &self,
        entity: &Entity,
        name: &str,
        namespace: u8,
        from: Spot,
    ) -> Vec<DefId> {
        let own = self.own_parts(entity, name, namespace);
        if !own.is_empty() {
            return own;
        }
        let mut interfaces: Vec<(FileId, Span)> = Vec::new();
        for id in entity.sites() {
            let bounds = self.def(*id).written().map(|w| w.bounds.as_slice());
            interfaces.extend(bounds.unwrap_or(&[]).iter().map(|b| (id.file, *b)));
        }
        let mut through_interface = Vec::new();
        // Blocks for some arguments of the type can each give the name. A path does not say
        // which arguments it means, so all of them are candidates.
        let mut for_arguments = Vec::new();
        for block in entity.sites().iter().flat_map(|id| self.blocks_of(*id)) {
            let mut found = self.parts_of_scope(block.file, block.body, name, namespace);
            if block.interface.is_none()
                && found.iter().any(|id| !self.def(*id).public)
                && !self.sees_private(from, (block.file, block.body))
            {
                found.retain(|id| self.def(*id).public);
            }
            let exprs = &self.facts(block.file).exprs;
            let generic = matches!(exprs.get(&block.ty), Some(Expr::Index { .. }));
            match block.interface {
                None if generic => for_arguments.extend(found),
                None if !found.is_empty() => return found,
                None => {}
                Some(interface) => {
                    through_interface.extend(found);
                    interfaces.push((block.file, interface));
                }
            }
        }
        if !for_arguments.is_empty() {
            return for_arguments;
        }
        if !through_interface.is_empty() {
            return through_interface;
        }
        // An interface can give the part itself, for every type that implements it.
        let mut given = Vec::new();
        let mut visited: HashSet<DefId> = entity.sites().iter().copied().collect();
        while let Some((file, span)) = interfaces.pop() {
            let Place::Type(interface) = self.place_at(file, span) else {
                continue;
            };
            for id in interface.sites() {
                if visited.insert(*id) {
                    let bounds = self.def(*id).written().map(|w| w.bounds.as_slice());
                    interfaces.extend(bounds.unwrap_or(&[]).iter().map(|b| (id.file, *b)));
                }
            }
            given.extend(self.own_parts(&interface, name, namespace));
        }
        given
    }

    /// The extensions of each type of the project. While the resolver collects them, there are none:
    /// the head of an extension cannot name its type through an extension.
    pub(crate) fn blocks_of(&self, id: DefId) -> &[Block] {
        let blocks = self.tree().blocks.get();
        blocks.and_then(|b| b.get(&id)).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn collect_blocks(&self) {
        let mut found: HashMap<DefId, Vec<Block>> = HashMap::new();
        let mut wide = Vec::new();
        for file in self.inventory().ids() {
            let facts = self.facts(file);
            for extension in &facts.extensions {
                let Some(body) = facts.scope_of_extent(extension.body) else {
                    continue;
                };
                let block = Block {
                    file,
                    body,
                    ty: extension.ty,
                    interface: extension.interface,
                };
                self.queries.reset();
                let place = self.behind_alias(self.place_at(file, extension.ty));
                if self.limit_hit() {
                    continue;
                }
                match place {
                    Place::Type(entity)
                        if self.def(entity.sites()[0]).kind() != Some(DeclKind::TypeParameter) =>
                    {
                        for id in entity.sites() {
                            found.entry(*id).or_default().push(block);
                        }
                    }
                    Place::Type(_) => {
                        let wrapped = matches!(facts.exprs.get(&block.ty), Some(Expr::Wrap { .. }));
                        let kind = if wrapped { Wide::ByRef } else { Wide::Any };
                        wide.push((kind, block));
                    }
                    _ => {
                        let head = self.ty_of_annotation(file, extension.ty, None);
                        if let [Atom::Ext(path, _)] = head.as_slice() {
                            wide.push((Wide::Outside(path.clone()), block));
                        }
                    }
                }
            }
        }
        let _ = self.tree().blocks.set(found);
        let _ = self.tree().wide.set(wide);
    }

    /// The text of the file holds the name of the declaration.
    pub(crate) fn writes_name_of(&self, file: FileId, id: DefId) -> bool {
        let mut named = self.tree().named.borrow_mut();
        *named
            .entry((file, id))
            .or_insert_with(|| self.file(file).text().contains(&self.def(id).name))
    }

    /// The project declares something that `value.name` can stand for in the namespace.
    fn can_be_part(&self, name: &str, namespace: u8) -> bool {
        let (all, methods) = self.tree().declared.get_or_init(|| {
            let (mut all, mut methods) = (HashSet::new(), HashSet::new());
            for file in self.inventory().ids() {
                let facts = self.facts(file);
                for def in facts.def_ids().map(|local| facts.def(local)) {
                    all.insert(def.name.clone());
                    if def.written().is_some_and(|w| w.takes.is_some()) {
                        methods.insert(def.name.clone());
                    }
                }
            }
            (all, methods)
        });
        let names = if namespace == VALUES { methods } else { all };
        names.contains(name)
    }

    pub(crate) fn wide_blocks(&self, kind: &Wide) -> impl Iterator<Item = &Block> {
        let all = self.tree().wide.get().map_or(&[][..], Vec::as_slice);
        let wanted = kind.clone();
        all.iter()
            .filter(move |(k, _)| *k == wanted)
            .map(|(_, b)| b)
    }

    pub(crate) fn reached_by_macros(&self) -> &HashSet<String> {
        self.tree().reached.get_or_init(|| {
            let mut words = HashSet::new();
            for file in self.inventory().ids() {
                for span in &self.facts(file).macro_reach {
                    words.extend(self.words_in(file, *span).map(str::to_owned));
                }
            }
            words
        })
    }

    /// The declaration that declares the module. A file that none declares has none.
    pub(crate) fn declaration_of_module(&self, (file, scope): Module) -> Option<DefId> {
        if scope != ScopeId::ROOT {
            let owner = self.facts(file).index.owner_of.get(&scope);
            return owner.map(|local| DefId {
                file,
                local: *local,
            });
        }
        let files = self.tree().files.iter();
        let declaring = files.filter(|(_, child)| **child == file);
        declaring.map(|(id, _)| *id).min()
    }

    /// The module that the declaration of a module declares.
    pub(crate) fn module_declared_by(&self, id: DefId) -> Option<Module> {
        if let Some(file) = self.tree().files.get(&id) {
            return Some((*file, ScopeId::ROOT));
        }
        let body = self.def(id).decl().and_then(|d| d.body)?;
        let scope = self.facts(id.file).scope_of_extent(body)?;
        Some((id.file, scope))
    }

    /// What the extensions that implement an interface say: see [`Implementations`].
    pub(crate) fn implementations(&self) -> Implementations {
        let mut found = Implementations::default();
        for file in self.inventory().ids() {
            let facts = self.facts(file);
            // An interface with a bound implements the interface of the bound.
            for local in facts.def_ids() {
                let def = facts.def(local);
                if def.kind() != Some(DeclKind::Interface) {
                    continue;
                }
                let bounds = def.written().map_or(&[][..], |w| w.bounds.as_slice());
                for &bound in bounds {
                    let name = self.name_of_written(file, bound);
                    found.types.insert((file, name), DefId { file, local });
                }
            }
            for extension in &facts.extensions {
                let Some(written) = extension.interface else {
                    continue;
                };
                self.begin_reference();
                let interface = self.place_at(file, written);
                let ty = self.behind_alias(self.place_at(file, extension.ty));
                if self.limit_hit() {
                    continue;
                }
                if let Place::Type(entity) = ty {
                    let id = entity.sites()[0];
                    // An implementation for every type that satisfies a bound is of no one type.
                    if self.def(id).kind() != Some(DeclKind::TypeParameter) {
                        let name = self.name_of_written(file, written);
                        found.types.insert((file, name), id);
                    }
                }
                let body = facts.scope_of_extent(extension.body);
                if let (Place::Type(interface), Some(body)) = (interface, body) {
                    self.implemented_methods(&interface, file, body, &mut found);
                }
            }
        }
        found
    }

    /// Each method in the body of an extension implements the one of its name in the interface.
    fn implemented_methods(
        &self,
        interface: &Entity,
        file: FileId,
        body: ScopeId,
        found: &mut Implementations,
    ) {
        let facts = self.facts(file);
        for local in facts.def_ids() {
            let def = facts.def(local);
            if def.scope != body || def.kind() != Some(DeclKind::Function) {
                continue;
            }
            let declared = self.own_parts(interface, &def.name, def.namespace);
            if let [one] = self.entities(&declared).as_slice() {
                let id = DefId { file, local };
                found.methods.insert(id, one.sites()[0]);
            }
        }
    }

    /// The last name of a written type or path: the reference that names it.
    pub(crate) fn name_of_written(&self, file: FileId, span: Span) -> Span {
        let facts = self.facts(file);
        match facts.exprs.get(&span) {
            Some(Expr::Wrap { head } | Expr::Index { head, .. }) => {
                self.name_of_written(file, *head)
            }
            Some(Expr::Attr { member, .. }) => *member,
            _ => span,
        }
    }

    /// The type that an alias stands for. An alias that leads to itself stands for none.
    fn behind_alias(&self, mut place: Place) -> Place {
        let mut seen = HashSet::new();
        while let Place::Type(entity) = &place {
            let id = entity.sites()[0];
            let def = self.def(id);
            if def.kind() != Some(DeclKind::TypeAlias) {
                break;
            }
            if !seen.insert(id) || self.limit_hit() {
                return Place::No(Reason::TooDeep);
            }
            match def.written().and_then(|w| w.ty) {
                Some(ty) => place = self.place_at(id.file, ty),
                None => break,
            }
        }
        place
    }

    /// The type whose declaration or extension holds the code at `at`.
    fn own_type(&self, file: FileId, at: u32) -> Place {
        let facts = self.facts(file);
        for scope in facts.scope_chain(facts.scopes.span_at(at)) {
            if let Some(i) = facts.index.extension_of.get(&scope) {
                let extension = &facts.extensions[*i];
                // The head of an extension names the type: it cannot stand for it.
                if extension.ty.holds(at) {
                    continue;
                }
                return match self.behind_alias(self.place_at(file, extension.ty)) {
                    found @ Place::Type(_) => found,
                    _ => facts
                        .scope_of_extent(extension.body)
                        .map_or(Place::No(Reason::ReceiverUnknown), |s| {
                            Place::Block(file, s)
                        }),
                };
            }
            let whole = facts.scope(scope).span;
            if let Some(local) = facts.index.by_extent.get(&whole)
                && let Some(DeclKind::Class | DeclKind::Enum | DeclKind::Interface) =
                    facts.def(*local).kind()
            {
                let id = DefId {
                    file,
                    local: *local,
                };
                return Place::Type(self.entity_of(id));
            }
        }
        Place::No(Reason::ReceiverUnknown)
    }

    /// The type of the project whose declaration or extension holds the code at `at`.
    pub(crate) fn type_around(&self, file: FileId, at: u32) -> Option<DefId> {
        match self.own_type(file, at) {
            Place::Type(entity) => Some(entity.sites()[0]),
            _ => None,
        }
    }

    /// What the written type or path at `span` stands for.
    pub(crate) fn place_at(&self, file: FileId, span: Span) -> Place {
        let facts = self.facts(file);
        let mut span = span;
        for _ in 0..64 {
            match facts.exprs.get(&span) {
                Some(Expr::Wrap { head } | Expr::Index { head, .. }) => span = *head,
                Some(Expr::Attr { head, member }) => {
                    if facts.ref_at(*member).is_some() {
                        span = *member;
                        break;
                    }
                    // A word inside a path, such as the second one of `super::super`.
                    let name = self.file(file).slice(*member);
                    let above = self.place_at(file, *head);
                    return self.place_of(&self.part_of(&above, name, TYPES, (file, span.start)));
                }
                _ => break,
            }
        }
        let Some(index) = facts.ref_at(span) else {
            let text = self.file(file).slice(span);
            return self
                .word(file, span.start, text)
                .unwrap_or(Place::No(Reason::ReceiverUnknown));
        };
        let r = facts.reference(index);
        let outcome = match &r.kind {
            RefKind::Scoped { scope } => self.scoped(file, &r.name, span.start, *scope, TYPES),
            _ => match self.word(file, span.start, &r.name) {
                Some(place) => return place,
                None => self.lexical(file, &r.name, span.start, TYPES, None, Globs::Follow),
            },
        };
        self.place_of(&outcome)
    }

    pub(crate) fn place_of(&self, outcome: &Outcome) -> Place {
        match outcome {
            Outcome::Resolved(Target::Module(file)) => Place::Module((*file, ScopeId::ROOT)),
            Outcome::Resolved(Target::Entity(entity)) => {
                let id = entity.sites()[0];
                let def = self.def(id);
                if def.kind() != Some(DeclKind::Namespace) {
                    return Place::Type(entity.clone());
                }
                let body = def.decl().and_then(|d| d.body);
                body.and_then(|b| self.facts(id.file).scope_of_extent(b))
                    .map_or(Place::No(Reason::ModuleNotFound), |scope| {
                        Place::Module((id.file, scope))
                    })
            }
            Outcome::Resolved(Target::Outside(outside)) => {
                let mut path = outside.path().to_vec();
                path.extend(outside.name().map(str::to_owned));
                Place::Outside(path, outside.listing())
            }
            Outcome::Resolved(Target::Builtin(_) | Target::BuiltinMember { .. })
            | Outcome::Ambiguous(_) => Place::No(Reason::ReceiverUnknown),
            Outcome::Unresolved(reason) => Place::No(*reason),
        }
    }

    fn outcome_of(&self, place: &Place) -> Outcome {
        match place {
            Place::Module((file, ScopeId::ROOT)) => Outcome::module(*file),
            Place::Module((file, scope)) => self.facts(*file).index.owner_of.get(scope).map_or(
                Outcome::no(Reason::ModuleNotFound),
                |local| {
                    let id = DefId {
                        file: *file,
                        local: *local,
                    };
                    Outcome::Resolved(Target::Entity(self.entity_of(id)))
                },
            ),
            Place::Type(entity) => Outcome::Resolved(Target::Entity(entity.clone())),
            Place::Block(..) => Outcome::no(Reason::ReceiverUnknown),
            Place::Outside(path, listing) => {
                let target = Outside::new(path.clone(), None, *listing);
                Outcome::Resolved(Target::Outside(target))
            }
            Place::No(reason) => Outcome::no(*reason),
        }
    }
}
