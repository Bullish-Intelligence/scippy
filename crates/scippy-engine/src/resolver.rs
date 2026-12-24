//! The resolver: lookup by scope, and the follow of imports.
//!
//! One resolver reads the parsed files of an inventory. It never changes them. The other modules
//! add methods to it: the members of classes, the type layer, and the references.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::facts::{Binding, FileFacts, LocalDef, Reach, ScopeId};
use scippy_model::Candidates;

use crate::inventory::FileId;
use crate::order::Linear;
use crate::outcome::{DefId, Entity, Outcome, Outside, Reason, Route, Site, Target};
use crate::pack::Pack;
use crate::parsed::{ParsedFile, ParsedFiles};
use crate::paths::{Located, Paths};
use crate::span::{Span, containing};
use crate::typing::Ty;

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
}

pub(crate) struct Resolver<'a> {
    pub(crate) pack: &'a Pack,
    files: &'a [ParsedFile],
    paths: Option<Paths<'a>>,
    pub(crate) memo: RefCell<HashMap<DefId, Option<Ty>>>,
    pub(crate) orders: RefCell<HashMap<DefId, Linear>>,
    /// The names that the search for a top-level name is in the middle of, from the first to the last.
    resolving: RefCell<Vec<(FileId, String)>>,
}

impl<'a> Resolver<'a> {
    pub fn new(parsed: &'a ParsedFiles<'a>) -> Self {
        Self {
            pack: parsed.inventory().pack(),
            files: &parsed.files,
            paths: Paths::new(parsed.inventory()),
            memo: RefCell::new(HashMap::new()),
            orders: RefCell::new(HashMap::new()),
            resolving: RefCell::new(Vec::new()),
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

    /// The names of a module path.
    pub fn split(&self, module: &str) -> Vec<String> {
        self.paths
            .as_ref()
            .map_or_else(Vec::new, |p| p.segments(module))
    }

    pub fn child_of_folder(&self, dir: &str, name: &str) -> Located {
        self.paths
            .as_ref()
            .map_or(Located::Missing, |p| p.child_of_folder(dir, name))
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
            .filter(|id| self.sees(facts, facts.def(*id), here, pos))
            .collect();
        if let Some(best) = seen.iter().map(key).max() {
            seen.retain(|id| key(id) == best);
        }
        seen
    }

    /// The code at `pos`, in the scope `here`, sees the binding `def`.
    fn sees(&self, facts: &FileFacts, def: &crate::facts::Def, here: ScopeId, pos: u32) -> bool {
        let Reach::Lexical {
            visible,
            explicit,
            from,
            repeat,
        } = def.reach
        else {
            return false;
        };
        let hidden = !explicit && facts.scope(def.scope).hide_from_children && def.scope != here;
        if !visible.holds(pos) || hidden || in_own_head(def, pos) {
            return false;
        }
        let owner = facts.scope(def.scope);
        if !owner.in_order {
            return true;
        }
        let later = facts
            .scope_chain(here)
            .take_while(|s| *s != def.scope)
            .any(|s| facts.scope(s).deferred)
            || containing(&facts.deferred, Span::new(pos as usize, pos as usize + 1)).is_some();
        later || (!in_own_value(def, pos) && (pos >= from || repeat.is_some_and(|l| l.holds(pos))))
    }

    /// What a plain name means at `pos` of `file`.
    pub fn plain(&self, file: FileId, name: &str, pos: u32) -> Answer {
        let candidates = self.lexical_candidates(file, name, pos);
        if !candidates.is_empty() {
            return self.bindings(file, &candidates);
        }
        if let Some(answer) = self.through_globs(file, name) {
            return answer;
        }
        if let Some(kind) = self.pack.builtins.get(name) {
            return Answer::target(Target::Builtin(*kind), Route::Builtin);
        }
        if !self.facts(file).globs.is_empty() {
            return Answer::unresolved(Reason::GlobImportInFile);
        }
        Answer::unresolved(Reason::NoBinding)
    }

    /// The entities of these declarations: one for each file, scope, and name.
    pub fn entities(&self, ids: &[DefId]) -> Vec<Entity> {
        let sites: Vec<Site<'_>> = ids
            .iter()
            .map(|id| Site {
                id: *id,
                scope: self.def(*id).scope,
                name: &self.def(*id).name,
            })
            .collect();
        Entity::group(&sites)
    }

    /// The answer for entities that a lookup found: none, one, or several that the code does not
    /// choose between.
    pub fn answer_of(&self, mut entities: Vec<Entity>, none: Reason, route: Route) -> Answer {
        entities.sort();
        entities.dedup();
        let outcome = match entities.len() {
            0 => return Answer::unresolved(none),
            1 => Outcome::Resolved(Target::Entity(entities.remove(0))),
            _ => match Candidates::new(entities) {
                Ok(candidates) => Outcome::Ambiguous(candidates),
                Err(_) => return Answer::unresolved(none),
            },
        };
        Answer::new(outcome, route)
    }

    /// What the bindings of one name mean. This is the one rule for a name in a file and for a
    /// name that another file imports. Each binding is followed. When they all reach the
    /// project, the answer is one entity or an ambiguous answer. When some fail, the answer is
    /// not certain: a binding that reaches the project does not win over one that does not.
    pub fn bindings(&self, file: FileId, bindings: &[LocalDef]) -> Answer {
        let mut reached = Reached::default();
        let mut route = Route::Scope;
        for &local in bindings {
            if matches!(self.facts(file).def(local).binding, Binding::Imported(_)) {
                route = Route::Import;
            }
            reached.add(self.follow(Self::id(file, local)));
        }
        match reached.settle(self) {
            Settled::Answer(Outcome::Resolved(Target::Module(unit))) => {
                Answer::target(Target::Module(unit), Route::Module)
            }
            Settled::Answer(outcome) => Answer::new(outcome, route),
            Settled::Failed(reason) => Answer::new(Outcome::no(reason), route),
        }
    }

    /// Star imports: the last one that has the name wins. An import from outside stops the search.
    fn through_globs(&self, file: FileId, name: &str) -> Option<Answer> {
        for glob in self.facts(file).globs.iter().rev() {
            let Located::File(unit) = self.locate(file, &glob.module) else {
                return None;
            };
            if !self.brings(unit, name) {
                continue;
            }
            match self.top_member(unit, name) {
                Outcome::Unresolved(Reason::NameNotInModule) => {}
                found => return Some(Answer::new(found, Route::Glob)),
            }
        }
        None
    }

    /// A star import of the module brings the name. A module that lists its exports in full
    /// brings those names. Another module brings the names that are not private.
    fn brings(&self, unit: FileId, name: &str) -> bool {
        match &self.facts(unit).exports {
            Some(listed) => listed.iter().any(|n| n == name),
            None => !self.is_private(name),
        }
    }

    fn is_private(&self, name: &str) -> bool {
        self.pack
            .types
            .glob_private
            .as_ref()
            .is_some_and(|prefix| name.starts_with(prefix.as_str()))
    }

    /// The declaration itself, or what an import brings.
    pub fn follow(&self, id: DefId) -> Outcome {
        let import = match &self.def(id).binding {
            Binding::Declared(_) => return Outcome::Resolved(Target::Entity(self.entity_of(id))),
            Binding::Imported(import) => import,
        };
        let unit = match self.locate(id.file, &import.module) {
            Located::File(unit) => unit,
            Located::Outside(listing) => {
                let path = self.split(&import.module);
                let outside = Outside::new(path, import.item.clone(), listing);
                return Outcome::Resolved(Target::Outside(outside));
            }
            Located::Missing => return Outcome::no(Reason::ModuleNotFound),
            Located::Folder(dir) => return self.in_folder(&dir, import.item.as_deref()),
        };
        let Some(item) = &import.item else {
            return Outcome::module(unit);
        };
        match self.top_member(unit, item) {
            Outcome::Unresolved(reason @ (Reason::NameNotInModule | Reason::ImportCycle)) => self
                .child_module(unit, item)
                .map_or_else(|| Outcome::no(reason), Outcome::module),
            found => found,
        }
    }

    /// An import of a folder, or of a name from a folder: a file below it is a module, and a folder
    /// is a folder. The folder has no target of its own.
    fn in_folder(&self, dir: &str, item: Option<&str>) -> Outcome {
        let Some(item) = item else {
            return Outcome::no(Reason::NamespaceFolder);
        };
        match self.child_of_folder(dir, item) {
            Located::File(file) => Outcome::module(file),
            Located::Folder(_) => Outcome::no(Reason::NamespaceFolder),
            Located::Outside(_) | Located::Missing => Outcome::no(Reason::NameNotInModule),
        }
    }

    fn entity_of(&self, id: DefId) -> Entity {
        let site = Site {
            id,
            scope: self.def(id).scope,
            name: &self.def(id).name,
        };
        Entity::group(&[site]).remove(0)
    }

    /// A name that the top level of a module binds. The rule is the one of [`Self::bindings`].
    /// A name that the search meets again on its own way is an import cycle.
    pub fn top_member(&self, unit: FileId, name: &str) -> Outcome {
        let key = (unit, name.to_owned());
        if self.resolving.borrow().contains(&key) {
            return Outcome::no(Reason::ImportCycle);
        }
        self.resolving.borrow_mut().push(key);
        let outcome = self.top_level_name(unit, name);
        self.resolving.borrow_mut().pop();
        outcome
    }

    fn top_level_name(&self, unit: FileId, name: &str) -> Outcome {
        let facts = self.facts(unit);
        let top: Vec<LocalDef> = facts
            .defs_named(name)
            .iter()
            .copied()
            .filter(|l| {
                let def = facts.def(*l);
                def.scope == ScopeId::ROOT && !matches!(def.reach, Reach::Member)
            })
            .collect();
        if !top.is_empty() {
            return self.bindings(unit, &top).outcome;
        }
        self.glob_member(unit, name)
            .unwrap_or_else(|| Outcome::no(Reason::NameNotInModule))
    }

    /// A name that a module gets from its star imports.
    fn glob_member(&self, unit: FileId, name: &str) -> Option<Outcome> {
        for glob in self.facts(unit).globs.iter().rev() {
            let Located::File(next) = self.locate(unit, &glob.module) else {
                return None;
            };
            if !self.brings(next, name) {
                continue;
            }
            match self.top_member(next, name) {
                Outcome::Unresolved(Reason::NameNotInModule) => {}
                found => return Some(found),
            }
        }
        None
    }
}

/// What the bindings of a name reached.
#[derive(Default)]
struct Reached {
    sites: Vec<DefId>,
    modules: Vec<FileId>,
    /// Every outside target is also a failure, as the reason that it counts as.
    outside: Vec<Outside>,
    failures: Vec<Reason>,
}

enum Settled {
    Answer(Outcome),
    Failed(Reason),
}

impl Reached {
    fn add(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Resolved(Target::Entity(entity)) => {
                self.sites.extend_from_slice(entity.sites())
            }
            Outcome::Resolved(Target::Module(unit)) => self.modules.push(unit),
            Outcome::Ambiguous(candidates) => {
                self.sites
                    .extend(candidates.iter().flat_map(|e| e.sites().iter().copied()));
            }
            Outcome::Resolved(Target::Builtin(_)) => self.failures.push(Reason::NoBinding),
            Outcome::Resolved(Target::Outside(outside)) => {
                self.failures.push(outside.reason());
                self.outside.push(outside);
            }
            Outcome::Unresolved(reason) => self.failures.push(reason),
        }
    }

    fn settle(mut self, resolver: &Resolver<'_>) -> Settled {
        self.modules.sort();
        self.modules.dedup();
        let entities = resolver.entities(&self.sites);
        let reached = entities.len() + self.modules.len();
        if let Some(limit) = self.failures.iter().find(|r| **r == Reason::TooDeep) {
            return Settled::Failed(*limit);
        }
        if reached == 0 && !self.outside.is_empty() && self.outside.len() == self.failures.len() {
            self.outside.sort();
            self.outside.dedup();
            if let [one] = self.outside.as_slice() {
                return Settled::Answer(Outcome::Resolved(Target::Outside(one.clone())));
            }
        }
        match (reached, self.failures.first()) {
            (0, Some(reason)) => Settled::Failed(*reason),
            (0, None) => Settled::Failed(Reason::NoBinding),
            (_, Some(_)) => Settled::Failed(Reason::PartlyOutside),
            (_, None) if !self.modules.is_empty() && !entities.is_empty() => {
                Settled::Failed(Reason::ConflictingBindings)
            }
            (_, None) if self.modules.len() > 1 => Settled::Failed(Reason::ConflictingBindings),
            (_, None) if self.modules.len() == 1 => {
                Settled::Answer(Outcome::module(self.modules[0]))
            }
            (_, None) => resolver_outcome(entities),
        }
    }
}

fn resolver_outcome(mut entities: Vec<Entity>) -> Settled {
    entities.sort();
    entities.dedup();
    match entities.len() {
        1 => Settled::Answer(Outcome::Resolved(Target::Entity(entities.remove(0)))),
        _ => match Candidates::new(entities) {
            Ok(candidates) => Settled::Answer(Outcome::Ambiguous(candidates)),
            Err(_) => Settled::Failed(Reason::NoBinding),
        },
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

/// The code at `pos` lies in the expression that produces the value of the binding, which the
/// code runs before it binds the name.
pub(crate) fn in_own_value(def: &crate::facts::Def, pos: u32) -> bool {
    def.written().is_some_and(|w| {
        w.values
            .iter()
            .chain(w.iter.iter())
            .chain(w.enter.iter())
            .any(|span| span.holds(pos))
    })
}
