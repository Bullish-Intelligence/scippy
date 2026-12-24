//! The resolver: lookup by scope, and the follow of imports.
//!
//! One resolver reads the parsed files of an inventory. It never changes them. The other modules
//! add methods to it: the members of classes, the type layer, and the references.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::facts::{Binding, FileFacts, LocalDef, Reach, ScopeId};
use crate::inventory::FileId;
use crate::outcome::{DefId, Entity, Outcome, Reason, Route, Target};
use crate::pack::Pack;
use crate::parsed::{ParsedFile, ParsedFiles};
use crate::paths::{Located, Paths};
use crate::span::Span;
use crate::typing::Ty;

/// How many imports one name follows before the engine calls it a loop.
const MAX_IMPORT_DEPTH: u32 = 6;

/// An outcome and the mechanism that decided it.
#[derive(Clone, Debug)]
pub(crate) struct Answer {
    pub outcome: Outcome,
    pub route: Option<Route>,
}

impl Answer {
    pub fn new(outcome: Outcome, route: Route) -> Self {
        Self {
            outcome,
            route: Some(route),
        }
    }

    pub fn unresolved(reason: Reason) -> Self {
        Self {
            outcome: Outcome::no(reason),
            route: None,
        }
    }

    pub fn target(target: Target, route: Route) -> Self {
        Self::new(Outcome::Resolved(target), route)
    }

    /// An answer that names the entity with these sites. No site is no binding.
    pub fn sites(sites: Vec<DefId>, route: Route) -> Self {
        Outcome::sites(sites).map_or_else(
            || Self::unresolved(Reason::NoBinding),
            |o| Self::new(o, route),
        )
    }
}

pub(crate) struct Resolver<'a> {
    pub(crate) pack: &'a Pack,
    files: &'a [ParsedFile],
    paths: Option<Paths<'a>>,
    pub(crate) memo: RefCell<HashMap<DefId, Option<Ty>>>,
}

impl<'a> Resolver<'a> {
    pub fn new(parsed: &'a ParsedFiles<'a>) -> Self {
        Self {
            pack: parsed.inventory().pack(),
            files: &parsed.files,
            paths: Paths::new(parsed.inventory()),
            memo: RefCell::new(HashMap::new()),
        }
    }

    pub fn file(&self, id: FileId) -> &'a ParsedFile {
        &self.files[id.index()]
    }

    pub fn facts(&self, id: FileId) -> &'a FileFacts {
        self.file(id).facts()
    }

    pub fn def(&self, id: DefId) -> &'a crate::facts::Def {
        self.facts(id.file).def(id.local)
    }

    pub fn text(&self, file: FileId, span: Span) -> &'a str {
        self.file(file).slice(span)
    }

    pub fn id(file: FileId, local: LocalDef) -> DefId {
        DefId { file, local }
    }

    pub fn locate(&self, from: FileId, module: &str) -> Located {
        self.paths
            .as_ref()
            .map_or(Located::Missing, |p| p.locate(from, module))
    }

    pub fn child_module(&self, module: FileId, name: &str) -> Option<FileId> {
        self.paths.as_ref().and_then(|p| p.child(module, name))
    }

    /// The declarations that a plain name can mean at `pos`: the innermost visible range wins.
    fn lexical_candidates(&self, file: FileId, name: &str, pos: u32) -> Vec<LocalDef> {
        let facts = self.facts(file);
        let here = facts.scope_at(pos);
        let key = |id: &LocalDef| match facts.def(*id).reach {
            Reach::Lexical { visible, .. } => (visible.start, std::cmp::Reverse(visible.end)),
            Reach::Member => (0, std::cmp::Reverse(0)),
        };
        let mut seen: Vec<LocalDef> = facts
            .defs_named(name)
            .iter()
            .copied()
            .filter(|id| {
                let def = facts.def(*id);
                let Reach::Lexical { visible, explicit } = def.reach else {
                    return false;
                };
                let hidden =
                    !explicit && facts.scope(def.scope).hide_from_children && def.scope != here;
                visible.holds(pos) && !hidden && !in_own_head(def, pos)
            })
            .collect();
        if let Some(best) = seen.iter().map(key).max() {
            seen.retain(|id| key(id) == best);
        }
        seen
    }

    /// What a plain name means at `pos` of `file`.
    pub fn plain(&self, file: FileId, name: &str, pos: u32, depth: u32) -> Answer {
        let candidates = self.lexical_candidates(file, name, pos);
        if !candidates.is_empty() {
            return self.through_bindings(file, &candidates, depth);
        }
        if let Some(answer) = self.through_globs(file, name, depth) {
            return answer;
        }
        if self.pack.builtins.contains(name) {
            return Answer::target(Target::Builtin, Route::Builtin);
        }
        if !self.facts(file).globs.is_empty() {
            return Answer::unresolved(Reason::GlobImportInFile);
        }
        Answer::unresolved(Reason::NoBinding)
    }

    fn through_bindings(&self, file: FileId, candidates: &[LocalDef], depth: u32) -> Answer {
        let mut sites = Vec::new();
        let mut route = Route::Scope;
        for &local in candidates {
            if matches!(self.facts(file).def(local).binding, Binding::Imported(_)) {
                route = Route::Import;
            }
            match self.follow(Self::id(file, local), depth) {
                Outcome::Resolved(Target::Entity(entity)) => {
                    sites.extend_from_slice(entity.sites())
                }
                Outcome::Resolved(Target::Module(unit)) => {
                    return Answer::target(Target::Module(unit), Route::Module);
                }
                other => return Answer::new(other, route),
            }
        }
        Answer::sites(sites, route)
    }

    /// Star imports: the last one that has the name wins. An import from outside stops the search.
    fn through_globs(&self, file: FileId, name: &str, depth: u32) -> Option<Answer> {
        if self.is_private(name) {
            return None;
        }
        for glob in self.facts(file).globs.iter().rev() {
            let Located::File(unit) = self.locate(file, &glob.module) else {
                return None;
            };
            match self.top_member(unit, name, depth + 1) {
                Outcome::Unresolved(_) => {}
                found => return Some(Answer::new(found, Route::Glob)),
            }
        }
        None
    }

    fn is_private(&self, name: &str) -> bool {
        self.pack
            .types
            .glob_private
            .as_ref()
            .is_some_and(|prefix| name.starts_with(prefix.as_str()))
    }

    /// The declaration itself, or what an import brings.
    pub fn follow(&self, id: DefId, depth: u32) -> Outcome {
        let import = match &self.def(id).binding {
            Binding::Declared(_) => return Outcome::Resolved(Target::Entity(Entity::of(id))),
            Binding::Imported(import) => import,
        };
        if depth > MAX_IMPORT_DEPTH {
            return Outcome::no(Reason::ImportCycle);
        }
        let unit = match self.locate(id.file, &import.module) {
            Located::File(unit) => unit,
            Located::External => return Outcome::no(Reason::ExternalModule),
            Located::Missing => return Outcome::no(Reason::ModuleNotFound),
        };
        let Some(item) = &import.item else {
            return Outcome::module(unit);
        };
        match self.top_member(unit, item, depth + 1) {
            Outcome::Unresolved(_) => self
                .child_module(unit, item)
                .map_or_else(|| Outcome::no(Reason::NameNotInModule), Outcome::module),
            found => found,
        }
    }

    /// A name that the top level of a module binds.
    pub fn top_member(&self, unit: FileId, name: &str, depth: u32) -> Outcome {
        let facts = self.facts(unit);
        let mut sites = Vec::new();
        let mut module = None;
        for &local in facts.defs_named(name) {
            let def = facts.def(local);
            if def.scope != ScopeId::ROOT || matches!(def.reach, Reach::Member) {
                continue;
            }
            match self.follow(Self::id(unit, local), depth) {
                Outcome::Resolved(Target::Entity(entity)) => {
                    sites.extend_from_slice(entity.sites())
                }
                Outcome::Resolved(Target::Module(file)) => module = Some(file),
                _ => {}
            }
        }
        if let Some(found) = Outcome::sites(sites) {
            return found;
        }
        if let Some(file) = module {
            return Outcome::module(file);
        }
        self.glob_member(unit, name, depth)
            .unwrap_or_else(|| Outcome::no(Reason::NameNotInModule))
    }

    /// A name that a module gets from its star imports.
    fn glob_member(&self, unit: FileId, name: &str, depth: u32) -> Option<Outcome> {
        if depth > MAX_IMPORT_DEPTH || self.is_private(name) {
            return None;
        }
        for glob in self.facts(unit).globs.iter().rev() {
            let Located::File(next) = self.locate(unit, &glob.module) else {
                return None;
            };
            match self.top_member(next, name, depth + 1) {
                Outcome::Unresolved(_) => {}
                found => return Some(found),
            }
        }
        None
    }
}

/// The code at `pos` lies in the head of the declaration that binds the name, so the name is not
/// bound yet.
fn in_own_head(def: &crate::facts::Def, pos: u32) -> bool {
    match def.decl() {
        Some(decl) if decl.hidden_in_head => {
            def.extent.holds(pos) && !decl.body.is_some_and(|body| body.holds(pos))
        }
        _ => false,
    }
}
