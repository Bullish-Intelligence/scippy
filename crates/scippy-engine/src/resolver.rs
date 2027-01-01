//! The resolver: lookup by scope, and the follow of imports.
//!
//! One resolver reads the parsed files of an inventory. It never changes them. The other modules
//! add methods to it: the members of classes, the type layer, and the references.

use std::cell::RefCell;

use crate::facts::{Binding, FileFacts, LocalDef, Reach, ScopeId};
use scippy_model::Candidates;

use crate::inventory::{FileId, Inventory};
use crate::members::Outer;
use crate::modules::Tree;
use crate::names::Names;
use crate::order::{Ancestor, Failure};
use crate::outcome::{DefId, Entity, Outcome, Outside, Reason, Route, Site, Target};
use crate::pack::Pack;
use crate::parsed::{ParsedFile, ParsedFiles};
use crate::paths::{Located, Paths};
use crate::span::{Span, containing};
use crate::store::{Evaluator, QueryStore};
use crate::typing::Ty;
use crate::units::Units;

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

/// A question that the resolver keeps the answer of. Its order is the order in which the store
/// computes the members of a cycle.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum QueryKey {
    /// The type of a declaration.
    Type(DefId),
    /// The order of the base classes of a class.
    Order(DefId),
    /// What an import brings, in a namespace.
    Item(DefId, u8),
    /// The name that the star imports of a scope bring. The last value limits the star imports.
    Star(FileId, ScopeId, String, u8, bool),
    /// What the star import at a place of the list of a file names.
    StarTarget(FileId, usize, bool),
}

#[derive(Clone, PartialEq)]
pub(crate) enum QueryValue {
    Outcome(Outcome),
    Type(Ty),
    Order(Result<std::rc::Rc<[Ancestor]>, Failure>),
}

pub(crate) struct Resolver<'a> {
    pub(crate) pack: &'a Pack,
    files: &'a [ParsedFile],
    inventory: &'a Inventory,
    /// The module tree, for a pack with one.
    tree: Tree,
    paths: Option<Paths<'a>>,
    pub(crate) units: Option<&'a Units>,
    /// The declarations that name the type whose members they are.
    pub(crate) outer: Outer,
    pub(crate) names: Names,
    pub(crate) queries: QueryStore<QueryKey, QueryValue>,
}

impl<'a> Resolver<'a> {
    pub fn new(parsed: &'a ParsedFiles<'a>) -> Self {
        let mut resolver = Self {
            pack: parsed.inventory().pack(),
            files: &parsed.files,
            inventory: parsed.inventory(),
            tree: Tree::default(),
            paths: Paths::new(parsed.inventory()),
            units: parsed.units.as_ref(),
            outer: Outer::default(),
            names: RefCell::default(),
            queries: QueryStore::new(),
        };
        if let Some(table) = &resolver.pack.modules {
            resolver.tree = Tree::build(&resolver, table);
            resolver.collect_blocks();
            // These answers did not know the extensions.
            resolver.queries = QueryStore::new();
        }
        resolver.outer = resolver.collect_outer_members();
        if !resolver.outer.is_empty() {
            // These answers did not know the members.
            resolver.queries = QueryStore::new();
        }
        resolver
    }

    pub(crate) fn inventory(&self) -> &'a Inventory {
        self.inventory
    }

    pub(crate) fn tree(&self) -> &Tree {
        &self.tree
    }

    pub(crate) fn path_of(&self, file: FileId) -> &'a str {
        self.inventory.file(file).path().as_str()
    }

    pub(crate) fn limit_hit(&self) -> bool {
        self.queries.limit_hit()
    }

    pub(crate) fn eval_begin(&self) -> bool {
        self.queries.begin_eval()
    }

    /// Finish one helper evaluation and charge it outward. Return whether a limit was hit.
    pub(crate) fn eval_end(&self) -> bool {
        self.queries.end_eval()
    }

    /// Start one top-level reference. The budget is fresh, completed answers stay.
    pub(crate) fn begin_reference(&self) {
        self.queries.reset();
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

    pub fn id(file: FileId, local: LocalDef) -> DefId {
        DefId { file, local }
    }

    /// The file that stands for the unit of `file`: without units, the file itself.
    pub(crate) fn unit_of(&self, file: FileId) -> FileId {
        self.units.map_or(file, |units| units.id(file))
    }

    pub fn locate(&self, from: FileId, module: &str) -> Located {
        let found = self
            .paths
            .as_ref()
            .map_or(Located::Missing, |p| p.locate(from, module));
        match self.units {
            Some(units) => units.enter(found),
            None => found,
        }
    }

    pub fn child_of_folder(&self, dir: &str, name: &str) -> Located {
        self.paths
            .as_ref()
            .map_or(Located::Missing, |p| p.child_of_folder(dir, name))
    }

    /// The module `name` below a module. A unit has no modules below it.
    pub fn child_module(&self, module: FileId, name: &str) -> Option<FileId> {
        if self.units.is_some() {
            return None;
        }
        self.paths.as_ref().and_then(|p| p.child(module, name))
    }

    /// The declarations that a plain name can mean at `pos`: the innermost scope and visible
    /// range wins, within the reference's namespace.
    fn lexical_candidates(&self, file: FileId, name: &str, pos: u32, namespace: u8) -> Vec<DefId> {
        let facts = self.facts(file);
        let here = facts.scope_at(pos);
        let depth = |scope: ScopeId| facts.scope_chain(scope).count() as u32;
        let key = |id: &LocalDef| match facts.def(*id).reach {
            Reach::Lexical { visible, .. } => (
                visible.start,
                std::cmp::Reverse(visible.end),
                depth(facts.def(*id).scope),
            ),
            Reach::Member => (0, std::cmp::Reverse(0), 0),
        };
        let mut seen: Vec<LocalDef> = facts
            .defs_visible(name, pos)
            .into_iter()
            .filter(|id| {
                let def = facts.def(*id);
                def.meets(namespace) && self.sees(facts, def, here, pos)
            })
            .collect();
        if let Some(best) = seen.iter().map(key).max() {
            seen.retain(|id| key(id) == best);
        }
        seen.into_iter().map(|l| Self::id(file, l)).collect()
    }

    /// The declarations and imports of `name` in the root scope of a file.
    pub(crate) fn top_defs<'s>(
        &'s self,
        file: FileId,
        name: &str,
        namespace: u8,
    ) -> impl Iterator<Item = DefId> + use<'s, 'a> {
        let facts = self.facts(file);
        let named = facts.defs_named(name).iter().copied();
        named
            .filter(move |l| {
                let def = facts.def(*l);
                def.scope == ScopeId::ROOT
                    && !matches!(def.reach, Reach::Member)
                    && !def.replaced
                    && def.meets(namespace)
            })
            .map(move |l| Self::id(file, l))
    }

    /// The root-scope declarations of `name` in all files of a unit, in file order.
    pub(crate) fn unit_defs(
        &self,
        units: &'a Units,
        file: FileId,
        name: &str,
        namespace: u8,
    ) -> impl Iterator<Item = DefId> {
        let named = units.declared(file, name).iter().copied();
        named.filter(move |id| self.def(*id).meets(namespace))
    }

    /// A declaration in the root scope of its file: every file of its unit shares the name.
    pub(crate) fn is_top_declaration(&self, id: DefId) -> bool {
        let def = self.def(id);
        def.scope == ScopeId::ROOT && !matches!(def.binding, Binding::Imported(_))
    }

    /// The code at `pos`, in the scope `here`, sees the binding `def`. The caller gives only a
    /// lexical binding whose visible range holds `pos`, as `defs_visible` does.
    fn sees(&self, facts: &FileFacts, def: &crate::facts::Def, here: ScopeId, pos: u32) -> bool {
        let Reach::Lexical {
            explicit,
            from,
            repeat,
            ..
        } = def.reach
        else {
            return false;
        };
        let hidden = !explicit && facts.scope(def.scope).hide_from_children && def.scope != here;
        let replaced = def.hidden.iter().any(|h| h.holds(pos));
        if hidden || replaced || in_own_head(def, pos) {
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

    /// What a plain name means at `pos` of `file` in the default value namespace.
    pub fn plain(&self, file: FileId, name: &str, pos: u32) -> Answer {
        self.plain_ns(file, name, pos, 0)
    }

    /// What a plain name means at `pos` of `file` in `namespace`.
    pub fn plain_ns(&self, file: FileId, name: &str, pos: u32, namespace: u8) -> Answer {
        let mut candidates = self.lexical_candidates(file, name, pos, namespace);
        // The other files of the unit add to a name of the unit, and give the ones that the file
        // does not have. An import or a local name of the file wins over them.
        if let Some(units) = self.units
            && candidates.iter().all(|id| self.is_top_declaration(*id))
        {
            let named = self.unit_defs(units, file, name, namespace);
            candidates.extend(named.filter(|id| id.file != file));
        }
        if !candidates.is_empty() {
            if self.replaced_perhaps(file, &candidates, name) {
                return Answer::unresolved(Reason::GlobImportInFile);
            }
            return self.bindings_ns(&candidates, namespace);
        }
        if let Some(answer) = self.through_globs(file, name, namespace) {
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

    /// The entities of these declarations: one for each scope and name.
    pub fn entities(&self, ids: &[DefId]) -> Vec<Entity> {
        let sites: Vec<Site<'_>> = ids.iter().map(|id| self.site(*id)).collect();
        Entity::group(&sites)
    }

    fn site(&self, id: DefId) -> Site<'a> {
        let def = self.def(id);
        let home = if def.scope == ScopeId::ROOT {
            self.unit_of(id.file)
        } else {
            id.file
        };
        Site {
            id,
            home,
            scope: def.scope,
            name: &def.name,
            namespace: def.namespace,
            of: def.member_of.map(|at| self.file(id.file).slice(at)),
        }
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
    pub fn bindings_ns(&self, bindings: &[DefId], namespace: u8) -> Answer {
        let mut reached = Reached::default();
        let mut route = Route::Scope;
        for &id in bindings {
            if matches!(self.def(id).binding, Binding::Imported(_)) {
                route = Route::Import;
            } else if !self.limit_hit() {
                // It leads to itself. A name with many bindings has one list of sites, not an
                // entity for each.
                reached.sites.push(id);
                continue;
            }
            reached.add(self.follow_ns(id, namespace));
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
    fn through_globs(&self, file: FileId, name: &str, namespace: u8) -> Option<Answer> {
        for (place, glob) in self.facts(file).globs.iter().enumerate().rev() {
            let Located::File(unit) = self.locate(file, &glob.module) else {
                return None;
            };
            if !self.brings(unit, name) {
                continue;
            }
            // Without the name of this module, the code reaches the built-in one.
            let builtin = self.pack.builtins.contains_key(name);
            if self.unsure(file, place, unit, name, builtin) {
                return Some(Answer::unresolved(Reason::GlobImportInFile));
            }
            match self.top_member_ns(unit, name, namespace) {
                Outcome::Unresolved(Reason::NameNotInModule) => {}
                found => return Some(Answer::new(found, Route::Glob)),
            }
        }
        None
    }

    /// A star import of the module brings the name. A module that lists its exports in full
    /// brings those names. Another module brings the names that are not private.
    pub(crate) fn brings(&self, unit: FileId, name: &str) -> bool {
        match &self.facts(unit).exports {
            Some(listed) => listed.iter().any(|n| n == name),
            None => !self.is_private(name),
        }
    }

    pub(crate) fn is_private(&self, name: &str) -> bool {
        let types = &self.pack.types;
        let prefixed = types
            .glob_private
            .as_ref()
            .is_some_and(|prefix| name.starts_with(prefix.as_str()));
        prefixed || types.capitalized_exports && !name.starts_with(char::is_uppercase)
    }

    /// An import of a folder, or of a name from a folder: a file below it is a module, and a folder
    /// is a folder. The folder has no target of its own.
    pub(crate) fn in_folder(&self, dir: &str, item: Option<&str>) -> Outcome {
        let Some(item) = item else {
            return Outcome::no(Reason::NamespaceFolder);
        };
        match self.child_of_folder(dir, item) {
            Located::File(file) => Outcome::module(file),
            Located::Folder(_) => Outcome::no(Reason::NamespaceFolder),
            Located::Outside(_) | Located::Missing => Outcome::no(Reason::NameNotInModule),
        }
    }

    pub(crate) fn entity_of(&self, id: DefId) -> Entity {
        Entity::group(&[self.site(id)]).remove(0)
    }
}

impl Evaluator<QueryKey, QueryValue> for Resolver<'_> {
    fn compute(&self, key: &QueryKey) -> QueryValue {
        match key {
            QueryKey::Type(id) => QueryValue::Type(self.compute_def_ty(*id)),
            QueryKey::Order(class) => QueryValue::Order(self.compute_order(*class)),
            QueryKey::Item(id, namespace) => QueryValue::Outcome(self.find_item(*id, *namespace)),
            QueryKey::Star(file, scope, name, namespace, once) => {
                QueryValue::Outcome(self.search_stars(*file, *scope, name, *namespace, *once))
            }
            QueryKey::StarTarget(file, place, once) => {
                QueryValue::Outcome(self.find_star_target(*file, *place, *once))
            }
        }
    }

    /// A cycle starts with nothing: no type, no order, and no target.
    fn bottom(&self, key: &QueryKey) -> QueryValue {
        match key {
            QueryKey::Type(_) => QueryValue::Type(Ty::new()),
            QueryKey::Order(_) => QueryValue::Order(Err(Failure::NoOrder)),
            QueryKey::Item(..) | QueryKey::Star(..) | QueryKey::StarTarget(..) => {
                QueryValue::Outcome(Outcome::no(Reason::Cyclic))
            }
        }
    }

    /// A search that found nothing adds nothing to the others of its cycle.
    fn shown(&self, key: &QueryKey, held: QueryValue) -> QueryValue {
        match held {
            QueryValue::Outcome(Outcome::Unresolved(_)) => self.bottom(key),
            held => held,
        }
    }

    /// The type of a member of a cycle only grows. Other answers follow what they read.
    fn join(&self, _: &QueryKey, held: &QueryValue, new: QueryValue) -> Option<QueryValue> {
        match (held, new) {
            (QueryValue::Type(held), QueryValue::Type(new)) => {
                crate::typing::grown(held, new).map(QueryValue::Type)
            }
            (_, new) => Some(new),
        }
    }

    /// A type with no source outside its cycle is unknown.
    fn settled(&self, _: &QueryKey, held: QueryValue) -> QueryValue {
        match held {
            QueryValue::Type(ty) if ty.is_empty() => QueryValue::Type(crate::typing::unknown()),
            held => held,
        }
    }

    /// A type only grows, up to a limit. The other answers can go back and forth for ever.
    fn unstable(&self, key: &QueryKey) -> Option<(usize, QueryValue)> {
        (!matches!(key, QueryKey::Type(_))).then(|| (32, self.bottom(key)))
    }
}

/// What the bindings of a name reached.
#[derive(Default)]
pub(crate) struct Reached {
    pub(crate) sites: Vec<DefId>,
    modules: Vec<FileId>,
    /// Every outside target is also a failure, as the reason that it counts as.
    outside: Vec<Outside>,
    failures: Vec<Reason>,
}

pub(crate) enum Settled {
    Answer(Outcome),
    Failed(Reason),
}

impl Reached {
    pub(crate) fn add(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Resolved(Target::Entity(entity)) => {
                self.sites.extend_from_slice(entity.sites())
            }
            Outcome::Resolved(Target::Module(unit)) => self.modules.push(unit),
            Outcome::Ambiguous(candidates) => {
                self.sites
                    .extend(candidates.iter().flat_map(|e| e.sites().iter().copied()));
            }
            Outcome::Resolved(Target::Builtin(_) | Target::BuiltinMember { .. }) => {
                self.failures.push(Reason::NoBinding);
            }
            Outcome::Resolved(Target::Outside(outside)) => {
                self.failures.push(outside.reason());
                self.outside.push(outside);
            }
            Outcome::Unresolved(reason) => self.failures.push(reason),
        }
    }

    pub(crate) fn settle(mut self, resolver: &Resolver<'_>) -> Settled {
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
