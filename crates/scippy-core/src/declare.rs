//! The declarations of one document: the symbol of each one, its entity, and its site.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use scippy_model::{
    BaseKind, Code, DeclKind, Declaration, Digests, Entity, EntityId, EntityKey, EntityOriginKey,
    FileIx, KeyPart, Kind, OutlineRecord, Package, ProjectRelativePath, Scope, Site, Span,
    SymbolId, SymbolKind, sha256_hex,
};
use scippy_scip::{Descriptor, global_symbol};

use crate::error::ScippyError;
use crate::language::{
    Identity, Owner, PackDeclaration, PackDocument, PackUnit, ProjectModel, Reach,
};

/// The entities and the sites of one document. An id counts from the first entity of the document.
pub(crate) struct Declared {
    pub entities: Vec<Entity>,
    /// The entity of the module of the document, when the pack gives it a symbol.
    pub module: Option<EntityId>,
    /// The entity of each declaration of the document, in the order of the pack.
    pub declarations: Vec<EntityId>,
    pub sites: Vec<Site>,
    /// Each global method with its class: the class as the position of its document and of its
    /// declaration, and the method as a position in the declarations of this document.
    pub methods: Vec<((usize, usize), usize)>,
}

/// What the declarations of one pack share.
pub(crate) struct Declarer<'a> {
    pub model: &'a dyn ProjectModel,
    pub package: &'a Package,
    pub pack: &'a str,
    /// The text of the identity family of the pack.
    pub family: Code,
}

fn span((start, end): (u32, u32)) -> Span {
    Span::new(start, end)
}

fn base_kind(kind: SymbolKind) -> BaseKind {
    match kind {
        SymbolKind::Module | SymbolKind::File => BaseKind::Module,
        SymbolKind::Class | SymbolKind::Interface | SymbolKind::Enum => BaseKind::Class,
        SymbolKind::Function => BaseKind::Function,
        SymbolKind::Method => BaseKind::Method,
        SymbolKind::Variable | SymbolKind::Constant | SymbolKind::EnumMember | SymbolKind::Key => {
            BaseKind::Variable
        }
        SymbolKind::Field | SymbolKind::Property => BaseKind::Field,
        SymbolKind::Parameter => BaseKind::Parameter,
        SymbolKind::TypeAlias | SymbolKind::Namespace | SymbolKind::TypeParameter => BaseKind::Type,
        SymbolKind::Unspecified => BaseKind::Other,
    }
}

/// The kind of an entity. Its label is the kind of its symbol.
pub(crate) fn entity_kind(kind: SymbolKind) -> Kind {
    Kind::new(base_kind(kind)).with_label(kind.name())
}

/// The part of a key that a descriptor gives.
fn key_part(descriptor: &Descriptor) -> KeyPart {
    match descriptor {
        Descriptor::Namespace(name) => KeyPart::new("namespace", name),
        Descriptor::Type(name) => KeyPart::new("type", name),
        Descriptor::Term(name) => KeyPart::new("term", name),
        Descriptor::Parameter(name) => KeyPart::new("parameter", name),
        Descriptor::Method {
            name,
            disambiguator,
        } => {
            let part = KeyPart::new("method", name);
            match disambiguator.as_str() {
                "" => part,
                text => part.with_discriminator(text),
            }
        }
    }
}

/// What tells the local symbols of a document apart: the binding, when the pack gives it, or the
/// descriptors.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum LocalKey {
    Binding(u32),
    Descriptors(Vec<Descriptor>),
}

/// A node that can hold declarations: a declaration, or a node that is no declaration, such as a
/// lambda or a block that adds methods to a type.
struct Holder {
    extent: (u32, u32),
    scope: Scope,
    /// The position of the declaration. `None` for a node that is no declaration.
    declaration: Option<usize>,
}

/// The holders of a document. The declarations come first.
fn holders_of(document: &PackDocument) -> Vec<Holder> {
    let declared = document.declarations.iter().enumerate();
    let declared = declared
        .filter(|(_, d)| d.kind.is_container())
        .map(|(i, d)| Holder {
            extent: d.whole,
            scope: scope_of(d),
            declaration: Some(i),
        });
    // The name is `@` and the byte offset of the start of the node. No identifier can have that
    // name, and two nodes never share it.
    let nameless = document.scopes.iter().map(|&extent| Holder {
        extent,
        scope: Scope {
            kind: DeclKind::Function,
            name: format!("@{}", extent.0),
        },
        declaration: None,
    });
    let named = document.named_scopes.iter().map(|(extent, name)| Holder {
        extent: *extent,
        scope: Scope {
            kind: DeclKind::Class,
            name: name.clone(),
        },
        declaration: None,
    });
    declared.chain(nameless).chain(named).collect()
}

fn scope_of(declaration: &PackDeclaration) -> Scope {
    Scope {
        kind: declaration.kind,
        name: declaration.name.clone(),
    }
}

/// The holders of each declaration, from the outermost to the innermost. Holders of one extent
/// keep their order in `all`.
///
/// One pass over the declarations and the holders, both sorted by start. `open` has the holders
/// that started and have not ended, so only they are looked at. It does not need the extents to
/// nest.
fn enclosing<'h>(all: &'h [Holder], declarations: &[PackDeclaration]) -> Vec<Vec<&'h Holder>> {
    let mut holders: Vec<&Holder> = all.iter().collect();
    holders.sort_by_key(|h| (h.extent.0, Reverse(h.extent.1)));
    let mut holders = holders.into_iter().peekable();
    let mut order: Vec<usize> = (0..declarations.len()).collect();
    order.sort_by_key(|&i| declarations[i].whole.0);
    let mut open: Vec<&Holder> = Vec::new();
    let mut out = vec![Vec::new(); declarations.len()];
    for at in order {
        let (start, end) = declarations[at].whole;
        while let Some(holder) = holders.next_if(|h| h.extent.0 <= start) {
            open.push(holder);
        }
        // A holder that ends before this start holds no later declaration.
        open.retain(|h| h.extent.1 >= start);
        let holds = |h: &&Holder| end <= h.extent.1 && h.declaration != Some(at);
        out[at] = open.iter().copied().filter(holds).collect();
    }
    out
}

fn scopes_of(holders: &[&Holder]) -> Vec<Scope> {
    holders.iter().map(|h| h.scope.clone()).collect()
}

/// The scopes of the types that declarations outside their type belong to.
struct Owners<'d> {
    documents: &'d [PackDocument],
    /// The scopes around each declaration of a document that has a type, made once.
    around: HashMap<usize, Vec<Vec<Scope>>>,
}

impl Owners<'_> {
    fn scopes(&mut self, owner: &Owner) -> Vec<Scope> {
        let (document, at) = match owner {
            Owner::Declared(document, at) => (*document, *at),
            Owner::Written(name) => {
                return vec![Scope {
                    kind: DeclKind::Class,
                    name: name.clone(),
                }];
            }
        };
        let declarations = &self.documents[document].declarations;
        let around = self.around.entry(document).or_insert_with(|| {
            let all = holders_of(&self.documents[document]);
            let around = enclosing(&all, declarations);
            around.iter().map(|holders| scopes_of(holders)).collect()
        });
        let mut scopes = around[at].clone();
        scopes.push(scope_of(&declarations[at]));
        scopes
    }

    /// The scopes of the declaration `at`, from the outermost to the innermost. `around` holds
    /// what holds its text. A declaration with an owner is inside its owner, and so is every
    /// declaration inside it.
    fn around(&mut self, document: &PackDocument, at: usize, around: &[&Holder]) -> Vec<Scope> {
        let owner = |i: usize| document.declarations[i].owner.as_ref();
        if let Some(own) = owner(at) {
            return self.scopes(own);
        }
        let moved = around.iter().enumerate().rev().find_map(|(n, h)| {
            let own = owner(h.declaration?)?;
            Some((n, own))
        });
        match moved {
            Some((n, own)) => {
                let mut scopes = self.scopes(own);
                scopes.extend(scopes_of(&around[n..]));
                scopes
            }
            None => scopes_of(around),
        }
    }
}

/// The innermost of these holders.
fn innermost<'h>(holders: impl Iterator<Item = &'h Holder>) -> Option<&'h Holder> {
    holders.min_by_key(|h| h.extent.1 - h.extent.0)
}

/// An entity while the declarations of its symbol come in.
struct Draft {
    symbol: SymbolId,
    descriptors: Vec<Descriptor>,
    kind: SymbolKind,
    name: String,
    record: Option<Declaration>,
    digests: Option<Digests>,
}

impl Declarer<'_> {
    /// Declare the module and the declarations of the document at `position`. `documents` are
    /// those of the pack, because the type of a declaration can stand in another one.
    pub fn declare(
        &self,
        file: FileIx,
        documents: &[PackDocument],
        position: usize,
        size: u32,
    ) -> Result<Declared, ScippyError> {
        let document = &documents[position];
        let path = &document.path;
        let count = document.declarations.len();
        let all = holders_of(document);
        let mut drafts: Vec<Draft> = Vec::new();
        let mut by_symbol: HashMap<SymbolId, usize> = HashMap::new();
        let mut sites: Vec<Site> = Vec::with_capacity(count + 1);

        let module = self.model.module_identity(document);
        let module = match module.filter(|m| m.reach == Reach::Global) {
            Some(identity) => {
                let symbol = global_symbol(self.package, &identity.descriptors)?;
                let record = record(Vec::new(), &document.outline);
                let digests = document.unit.as_ref().map(unit_digests);
                let draft = Draft::new(symbol, identity, Some(record), digests);
                sites.push(Site {
                    entity: EntityId(0),
                    kind: DeclKind::Module,
                    name: module_name(document),
                    extent: Span::new(0, size),
                    body: None,
                    container: None,
                });
                Some(add(&mut drafts, &mut by_symbol, draft))
            }
            None => None,
        };

        let around = enclosing(&all, &document.declarations);
        // The declarations that each container holds directly, by the extent of the container
        // and the name. Each kind of a name once: that is all that a model can tell apart.
        let mut held: Held = HashMap::new();
        if self.model.reads_siblings() {
            for (d, around) in document.declarations.iter().zip(&around) {
                let holder = innermost(around.iter().copied()).map(|h| h.extent);
                let named = held.entry((holder, &d.name)).or_default();
                let scope = scope_of(d);
                if !named.contains(&scope) {
                    named.push(scope);
                }
            }
        }

        let mut locals: BTreeMap<LocalKey, u32> = BTreeMap::new();
        let mut declarations: Vec<EntityId> = Vec::with_capacity(count);
        let mut methods = Vec::new();
        let mut owners = Owners {
            documents,
            around: HashMap::new(),
        };
        let identities =
            document
                .declarations
                .iter()
                .zip(&around)
                .enumerate()
                .map(|(i, (d, around))| {
                    let scopes = owners.around(document, i, around);
                    let declaration = scope_of(d);
                    let siblings = siblings(&held, d, &declaration, around);
                    let mut identity =
                        self.model
                            .identity(document, &scopes, &declaration, &siblings);
                    if d.local.is_some() {
                        identity.reach = Reach::Document;
                    }
                    (scopes, identity)
                });
        let identities: Vec<(Vec<Scope>, Identity)> = identities.collect();
        let global = |i: usize| identities[i].1.reach == Reach::Global;
        for (i, d) in document.declarations.iter().enumerate() {
            let (scopes, identity) = &identities[i];
            let symbol = match identity.reach {
                Reach::Global => global_symbol(self.package, &identity.descriptors)?,
                Reach::Document => {
                    let next = locals.len() as u32;
                    let key = d.local.map_or_else(
                        || LocalKey::Descriptors(identity.descriptors.clone()),
                        LocalKey::Binding,
                    );
                    SymbolId::local(*locals.entry(key).or_insert(next))
                }
            };
            let names = || scopes.iter().map(|s| s.name.clone()).collect();
            // A parameter of a global function carries a record, also when it is local itself.
            let holder = innermost(around[i].iter().copied()).and_then(|h| h.declaration);
            let recorded = match d.kind {
                DeclKind::Parameter => holder.is_some_and(|h| {
                    document.declarations[h].kind == DeclKind::Function && global(h)
                }),
                DeclKind::TypeParameter => false,
                _ => global(i),
            };
            let digests = d
                .digests
                .clone()
                .filter(|_| recorded && d.kind != DeclKind::Parameter);
            let record = recorded.then(|| record(names(), &d.outline));
            let draft = Draft::new(symbol, identity.clone(), record, digests);
            let entity = add(&mut drafts, &mut by_symbol, draft);
            declarations.push(entity);
            sites.push(Site {
                entity,
                kind: d.kind,
                name: span(d.span),
                extent: span(d.summary),
                body: d.body.map(span),
                container: None,
            });
            let in_class = scopes.last().is_some_and(|s| s.kind.is_class_like());
            if in_class && d.kind == DeclKind::Function && global(i) {
                let class = match &d.owner {
                    Some(Owner::Declared(document, at)) => Some((*document, *at)),
                    Some(Owner::Written(_)) => None,
                    None => {
                        let classes = around[i]
                            .iter()
                            .copied()
                            .filter(|h| h.declaration.is_some() && h.scope.kind.is_class_like());
                        let class = innermost(classes).and_then(|h| h.declaration);
                        class.filter(|c| global(*c)).map(|c| (position, c))
                    }
                };
                if let Some(class) = class {
                    methods.push((class, i));
                }
            }
        }
        // The function of each parameter. A function can come after its parameters.
        let mut functions: HashMap<EntityId, EntityId> = HashMap::new();
        for (i, d) in document.declarations.iter().enumerate() {
            let holder = innermost(around[i].iter().copied()).and_then(|h| h.declaration);
            if let (DeclKind::Parameter, Some(holder)) = (d.kind, holder)
                && document.declarations[holder].kind == DeclKind::Function
                && global(holder)
            {
                functions
                    .entry(declarations[i])
                    .or_insert(declarations[holder]);
            }
        }
        let names: Vec<String> = drafts
            .iter()
            .map(|d| d.symbol.as_str().to_owned())
            .collect();
        let entities = drafts
            .into_iter()
            .enumerate()
            .map(|(i, draft)| {
                let function = functions.get(&EntityId(i as u32)).copied();
                let mut entity = self.entity(draft, file, path);
                if let (Some(function), Some(record)) = (function, &mut entity.declaration) {
                    record.parent = Some(names[function.0 as usize].clone());
                    entity.container = Some(function);
                }
                entity
            })
            .collect();
        place(&mut sites, &names);
        Ok(Declared {
            entities,
            module,
            declarations,
            sites,
            methods,
        })
    }

    fn entity(&self, draft: Draft, file: FileIx, path: &ProjectRelativePath) -> Entity {
        Entity {
            key: self.key(&draft, path),
            kind: entity_kind(draft.kind),
            name: draft.name,
            symbol: draft.symbol.as_str().to_owned(),
            file,
            declaration: draft.record,
            container: None,
            digests: draft.digests,
            family: self.family.clone(),
        }
    }

    fn key(&self, draft: &Draft, path: &ProjectRelativePath) -> EntityKey {
        let origin = |package| EntityOriginKey {
            pack: self.pack.into(),
            package,
        };
        // A local symbol lives inside its container path. The document tells it from the others.
        if draft.symbol.is_local() {
            let container = draft.record.as_ref().map_or(&[][..], |r| &r.container);
            let name = if container.is_empty() {
                draft.symbol.as_str()
            } else {
                &draft.name
            };
            return EntityKey {
                origin: origin(None),
                parents: container.iter().map(|n| KeyPart::new("term", n)).collect(),
                own: KeyPart::new("local", name).with_discriminator(path.as_str()),
            };
        }
        let mut parents: Vec<KeyPart> = draft.descriptors.iter().map(key_part).collect();
        // `global_symbol` refuses a symbol without a descriptor.
        let mut own = parents.pop().unwrap_or_else(|| KeyPart::new("term", ""));
        let outline = draft.record.as_ref().and_then(|r| r.outline.as_ref());
        if let Some(id) = outline.and_then(|o| o.external_id.as_deref()) {
            own.discriminator = Some(match own.discriminator.take() {
                Some(old) if old != id => format!("{old}:{id}"),
                _ => id.to_owned(),
            });
        }
        EntityKey {
            origin: origin(Some(self.package.clone())),
            parents,
            own,
        }
    }
}

impl Draft {
    fn new(
        symbol: SymbolId,
        identity: Identity,
        record: Option<Declaration>,
        digests: Option<Digests>,
    ) -> Self {
        Self {
            symbol,
            descriptors: identity.descriptors,
            kind: identity.kind,
            name: identity.display_name,
            record,
            digests,
        }
    }
}

/// The digests of the module of a unit: its name is its content. So the store does not take the
/// module of another unit for it, when that one gets its symbol.
fn unit_digests(unit: &PackUnit) -> Digests {
    let name = unit.name.as_ref().map_or("", |(_, name)| name);
    Digests {
        signature: None,
        body: Some(sha256_hex(name.as_bytes())),
        body_tokens: Some(1),
    }
}

/// Where the module of a document has its name: where the document names its unit. A module
/// without such a place has an empty name at the start of the file.
fn module_name(document: &PackDocument) -> Span {
    let written = document.unit.as_ref().and_then(|u| u.name.as_ref());
    written.map_or(Span::new(0, 0), |(at, _)| span(*at))
}

fn record(container: Vec<String>, outline: &Option<OutlineRecord>) -> Declaration {
    Declaration {
        container,
        parent: None,
        outline: outline.clone(),
    }
}

/// Add a declaration to the entity of its symbol. The first one gives the name and the kind.
fn add(drafts: &mut Vec<Draft>, by_symbol: &mut HashMap<SymbolId, usize>, new: Draft) -> EntityId {
    let at = *by_symbol.entry(new.symbol.clone()).or_insert(drafts.len());
    match drafts.get_mut(at) {
        None => drafts.push(new),
        // A variable can share the symbol of a class or a function and come first. The record of
        // the class or the function replaces the one of the variable, which has no digests.
        Some(have) if have.digests.is_none() && new.digests.is_some() => {
            have.record = new.record;
            have.digests = new.digests;
        }
        Some(_) => {}
    }
    EntityId(at as u32)
}

/// The declarations of each container, by name.
type Held<'d> = HashMap<(Option<(u32, u32)>, &'d str), Vec<Scope>>;

/// The declarations next to `d` that have its name. A field belongs to its class, so its siblings
/// are the members of the class: a field can share the symbol of a method or a property of the same
/// name.
fn siblings(
    held: &Held<'_>,
    d: &PackDeclaration,
    declaration: &Scope,
    around: &[&Holder],
) -> Vec<Scope> {
    let classes = around
        .iter()
        .copied()
        .filter(|h| d.kind == DeclKind::Field && h.scope.kind == DeclKind::Class);
    let holder = innermost(classes)
        .or_else(|| innermost(around.iter().copied()))
        .map(|h| h.extent);
    let beside = held.get(&(holder, d.name.as_str())).into_iter().flatten();
    beside.filter(|s| *s != declaration).cloned().collect()
}

/// Sort the sites, and give each one its container.
///
/// The container is the innermost site that holds the extent of the site: a module, a section, or
/// a declaration that [`DeclKind::is_container`] names. Two extents can be equal: the section
/// that spans a whole note and the module of the note. The module then is the outer one.
fn place(sites: &mut [Site], symbols: &[String]) {
    sites.sort_by_key(|s| {
        (
            s.extent.start,
            Reverse(s.extent.end),
            s.kind != DeclKind::Module,
            s.name,
            s.kind,
            symbols[s.entity.0 as usize].as_str(),
        )
    });
    let containers = containers_by_sweep(sites).unwrap_or_else(|| containers_by_scan(sites));
    for (site, container) in sites.iter_mut().zip(containers) {
        site.container = container;
    }
}

/// Whether the site `outer` holds the site `inner`. Equal extents hold only when the outer site
/// is the module.
fn holds(outer: &Site, inner: &Site) -> bool {
    outer.extent.contains(inner.extent)
        && (outer.extent != inner.extent
            || (outer.kind == DeclKind::Module && inner.kind != DeclKind::Module))
}

/// Whether a site can hold other sites.
fn can_hold(site: &Site) -> bool {
    site.kind.is_container() || matches!(site.kind, DeclKind::Module | DeclKind::Section)
}

/// The container of each site, found by a scan of all sites for each site. This is quadratic. It
/// defines the rule: the holder with the shortest extent, a site that is not a module first, then
/// the first in the order of the sites.
fn containers_by_scan(sites: &[Site]) -> Vec<Option<u32>> {
    sites
        .iter()
        .enumerate()
        .map(|(i, site)| {
            sites
                .iter()
                .enumerate()
                .filter(|&(j, c)| j != i && can_hold(c) && holds(c, site))
                .min_by_key(|(_, c)| (c.extent.len(), c.kind == DeclKind::Module))
                .map(|(j, _)| j as u32)
        })
        .collect()
}

/// The result of [`containers_by_scan`], found in one pass over the sorted sites.
///
/// The pass keeps the stack of the open holders: each holds the one above it. It returns `None`
/// when the extents are not nested, because then the stack cannot give the rule: a site that
/// crosses an open holder, or a site with an empty extent, which a holder can hold at its end.
fn containers_by_sweep(sites: &[Site]) -> Option<Vec<Option<u32>>> {
    if sites.iter().any(|s| s.extent.start >= s.extent.end) {
        return None;
    }
    let mut stack: Vec<usize> = Vec::new();
    let mut containers = Vec::with_capacity(sites.len());
    for (i, site) in sites.iter().enumerate() {
        // The sites are sorted by start, so each open holder starts at or before this site. A
        // holder that ends at or before the start holds no later site, because no extent is empty.
        while let Some(&top) = stack.last() {
            let outer_end = sites[top].extent.end;
            if site.extent.end <= outer_end {
                break;
            }
            if outer_end > site.extent.start {
                return None;
            }
            stack.pop();
        }
        // Each open holder holds the extent of the site. The holders of one extent lie together
        // at the top, and the innermost extent has the shortest length. A group that has no
        // holder under the rule of equal extents gives way to the group below it.
        let mut group_end = stack.len();
        let mut container = None;
        while group_end > 0 && container.is_none() {
            let extent = sites[stack[group_end - 1]].extent;
            let mut group_start = group_end - 1;
            while group_start > 0 && sites[stack[group_start - 1]].extent == extent {
                group_start -= 1;
            }
            container = stack[group_start..group_end]
                .iter()
                .copied()
                .filter(|&j| holds(&sites[j], site))
                .min_by_key(|&j| sites[j].kind == DeclKind::Module);
            group_end = group_start;
        }
        containers.push(container.map(|j| j as u32));
        if can_hold(site) {
            stack.push(i);
        }
    }
    Some(containers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(n: u32, kind: DeclKind, (start, end): (u32, u32)) -> Site {
        Site {
            entity: EntityId(n),
            kind,
            name: Span::new(start, start + 1),
            extent: Span::new(start, end),
            body: None,
            container: None,
        }
    }

    /// The sites in the order of [`place`], with their containers. The entity of a site keeps its
    /// number.
    fn placed(mut sites: Vec<Site>) -> Vec<Site> {
        let symbols: Vec<String> = (0..sites.len()).map(|n| format!("d{n:04}")).collect();
        place(&mut sites, &symbols);
        sites
    }

    /// The sweep gives the containers of the scan, when it gives any.
    fn compare(sites: Vec<Site>, round: usize) {
        let sites = placed(sites);
        if let Some(swept) = containers_by_sweep(&sites) {
            assert_eq!(swept, containers_by_scan(&sites), "round {round}");
        }
    }

    /// The holders of one declaration by a scan of all holders. It defines the rule of
    /// [`enclosing`].
    fn enclosing_by_scan(all: &[Holder], at: usize, extent: (u32, u32)) -> Vec<&Holder> {
        let mut out: Vec<&Holder> = all
            .iter()
            .filter(|h| {
                h.declaration != Some(at) && h.extent.0 <= extent.0 && extent.1 <= h.extent.1
            })
            .collect();
        out.sort_by_key(|h| (h.extent.0, Reverse(h.extent.1)));
        out
    }

    #[test]
    fn the_holders_of_the_sweep_are_those_of_the_scan() {
        // Short extents over a few places, so that equal, empty, and crossing ones are common.
        let mut seed = 7_u64;
        let mut next = |limit: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            ((seed >> 33) % limit) as u32
        };
        let kinds = [DeclKind::Class, DeclKind::Function, DeclKind::Variable];
        for round in 0..2000 {
            let mut extent = || {
                let start = next(12);
                (start, start + next(8))
            };
            let mut document = document(
                (0..round % 13)
                    .map(|i| declaration(kinds[i % 3], &format!("d{i}"), extent()))
                    .collect(),
            );
            document.scopes = (0..round % 3).map(|_| extent()).collect();
            document.named_scopes = (0..round % 4)
                .map(|i| (extent(), format!("n{i}")))
                .collect();
            let all = holders_of(&document);
            let swept = enclosing(&all, &document.declarations);
            let names = |holders: &[&Holder]| -> Vec<String> {
                holders.iter().map(|h| h.scope.name.clone()).collect()
            };
            for (at, d) in document.declarations.iter().enumerate() {
                let scan = enclosing_by_scan(&all, at, d.whole);
                assert_eq!(names(&swept[at]), names(&scan), "round {round}, {at}");
            }
        }
    }

    /// A model that says what it sees: the scopes, the declaration, and the siblings.
    struct Talking {
        reads: bool,
        seen: std::sync::Mutex<Vec<(Vec<String>, Vec<String>)>>,
    }

    impl ProjectModel for Talking {
        fn package(&self) -> Package {
            package()
        }
        fn module_identity(&self, _: &PackDocument) -> Option<Identity> {
            None
        }
        fn reads_siblings(&self) -> bool {
            self.reads
        }
        fn identity(
            &self,
            _: &PackDocument,
            scopes: &[Scope],
            declaration: &Scope,
            siblings: &[Scope],
        ) -> Identity {
            let names = |s: &[Scope]| s.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
            let mut seen = self.seen.lock().unwrap();
            seen.push((names(scopes), names(siblings)));
            let path = names(scopes).into_iter().chain([declaration.name.clone()]);
            Identity {
                reach: if scopes.iter().any(|s| s.name.starts_with('@')) {
                    Reach::Document
                } else {
                    Reach::Global
                },
                descriptors: path.map(Descriptor::Term).collect(),
                kind: SymbolKind::Variable,
                display_name: declaration.name.clone(),
            }
        }
    }

    fn package() -> Package {
        Package {
            manager: "m".into(),
            name: "n".into(),
            version: "1".into(),
        }
    }

    fn declaration(kind: DeclKind, name: &str, whole: (u32, u32)) -> PackDeclaration {
        PackDeclaration {
            whole,
            summary: whole,
            ..PackDeclaration::new(kind, name, (whole.0, whole.0 + 1))
        }
    }

    type Seen = Vec<(Vec<String>, Vec<String>)>;

    fn declare(document: &PackDocument, reads: bool) -> (Declared, Seen) {
        let model = Talking {
            reads,
            seen: Default::default(),
        };
        let declarer = Declarer {
            model: &model,
            package: &package(),
            pack: "test",
            family: "code".into(),
        };
        let documents = std::slice::from_ref(document);
        let declared = declarer.declare(FileIx(0), documents, 0, 1000).unwrap();
        (declared, model.seen.into_inner().unwrap())
    }

    fn document(declarations: Vec<PackDeclaration>) -> PackDocument {
        PackDocument {
            declarations,
            ..PackDocument::new(ProjectRelativePath::new("a.x").unwrap())
        }
    }

    fn symbols(declared: &Declared) -> Vec<&str> {
        let of = |id: &EntityId| declared.entities[id.0 as usize].symbol.as_str();
        declared.declarations.iter().map(of).collect()
    }

    #[test]
    fn a_model_that_ignores_the_siblings_gets_none_and_the_symbols_do_not_change() {
        let kinds = [
            DeclKind::Section,
            DeclKind::Variable,
            DeclKind::Class,
            DeclKind::Function,
        ];
        let one = |(n, kind): (usize, &DeclKind)| {
            declaration(*kind, "a", (n as u32 * 10, n as u32 * 10 + 5))
        };
        let document = document(kinds.iter().enumerate().map(one).collect());
        let (with, seen) = declare(&document, true);
        assert!(seen.iter().all(|(_, siblings)| siblings.len() == 3));
        let (without, seen) = declare(&document, false);
        assert!(seen.iter().all(|(_, siblings)| siblings.is_empty()));
        assert_eq!(symbols(&with), symbols(&without));
    }

    #[test]
    fn a_nameless_and_a_named_block_are_scopes() {
        let mut document = document(vec![
            declaration(DeclKind::Variable, "x", (12, 14)),
            declaration(DeclKind::Function, "f", (32, 40)),
        ]);
        document.scopes = vec![(10, 20)];
        document.named_scopes = vec![((30, 50), "T".to_owned())];
        let (declared, seen) = declare(&document, false);
        assert_eq!(seen[0].0, ["@10"]);
        assert_eq!(seen[1].0, ["T"]);
        assert_eq!(symbols(&declared), ["local 0", "scippy m n 1 T.f."]);
        // The block declares no class, so the function is no method.
        assert!(declared.methods.is_empty());
    }

    #[test]
    fn declarations_with_one_symbol_are_one_entity_with_the_record_of_the_one_with_digests() {
        let digests = Digests {
            signature: Some("s".into()),
            body: Some("b".into()),
            body_tokens: Some(1),
        };
        let mut document = document(vec![
            declaration(DeclKind::Variable, "f", (0, 5)),
            declaration(DeclKind::Function, "f", (10, 20)),
            declaration(DeclKind::Parameter, "p", (12, 13)),
        ]);
        document.declarations[1].digests = Some(digests.clone());
        let (declared, _) = declare(&document, false);
        assert_eq!(declared.entities.len(), 2);
        assert_eq!(declared.sites.len(), 3);
        assert_eq!(declared.entities[0].digests, Some(digests));
        // The parameter knows its function, and it has no digests of its own.
        let parameter = &declared.entities[1];
        assert_eq!(parameter.container, Some(EntityId(0)));
        let record = parameter.declaration.as_ref().unwrap();
        assert_eq!(record.container, ["f"]);
        assert_eq!(record.parent.as_deref(), Some("scippy m n 1 f."));
    }

    #[test]
    fn a_binding_number_tells_local_declarations_of_one_name_apart() {
        let mut document = document(vec![
            declaration(DeclKind::Variable, "x", (0, 1)),
            declaration(DeclKind::Variable, "x", (2, 3)),
            declaration(DeclKind::Variable, "x", (4, 5)),
        ]);
        for (d, binding) in document.declarations.iter_mut().zip([7, 9, 7]) {
            d.local = Some(binding);
        }
        let (declared, _) = declare(&document, false);
        assert_eq!(symbols(&declared), ["local 0", "local 1", "local 0"]);
    }

    struct Random(u64);

    impl Random {
        fn next(&mut self, bound: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % bound
        }
    }

    const KINDS: [DeclKind; 6] = [
        DeclKind::Section,
        DeclKind::Section,
        DeclKind::Anchor,
        DeclKind::Alias,
        DeclKind::Class,
        DeclKind::Module,
    ];

    /// Nested extents, with some equal extents: a tree of sections, anchors, and modules.
    fn nested(random: &mut Random, out: &mut Vec<Site>, extent: (u32, u32), depth: u32) {
        let kind = KINDS[random.next(KINDS.len() as u64) as usize];
        out.push(site(out.len() as u32, kind, extent));
        if depth == 0 {
            return;
        }
        // A child with the extent of its parent.
        if random.next(4) == 0 {
            nested(random, out, extent, depth - 1);
        }
        // Children that split a part of the extent.
        let mut at = extent.0;
        while at < extent.1 && random.next(5) != 0 {
            let end = (at + 1 + random.next(u64::from(extent.1 - at)) as u32).min(extent.1);
            nested(random, out, (at, end), depth - 1);
            at = end + random.next(2) as u32;
        }
    }

    #[test]
    fn the_sweep_gives_the_containers_of_the_scan() {
        let mut random = Random(0x2545_f491_4f6c_dd1d);
        for round in 0..300 {
            let mut all = Vec::new();
            nested(&mut random, &mut all, (0, 200), 4);
            compare(all, round);
        }
        // Any extents, also the ones that cross.
        for round in 0..500 {
            let all = (0..(2 + random.next(10) as u32))
                .map(|n| {
                    let start = random.next(12) as u32;
                    let end = start + random.next(6) as u32;
                    let kind = KINDS[random.next(KINDS.len() as u64) as usize];
                    site(n, kind, (start, end))
                })
                .collect();
            compare(all, round);
        }
    }

    #[test]
    fn the_sweep_is_used_for_a_note_of_sections() {
        // One module over the note, a section over the note, and sibling sections with blocks.
        let sites = placed(vec![
            site(0, DeclKind::Module, (0, 100)),
            site(1, DeclKind::Section, (0, 100)),
            site(2, DeclKind::Section, (10, 50)),
            site(3, DeclKind::Anchor, (20, 25)),
            site(4, DeclKind::Section, (50, 100)),
            site(5, DeclKind::Section, (60, 70)),
            site(6, DeclKind::Anchor, (61, 62)),
        ]);
        let swept = containers_by_sweep(&sites).expect("nested extents need no scan");
        assert_eq!(swept, containers_by_scan(&sites));
        // The section over the note holds the sections. The module holds that section.
        assert_eq!(
            swept,
            [None, Some(0), Some(1), Some(2), Some(1), Some(4), Some(5)]
        );
    }

    #[test]
    fn crossing_and_empty_extents_fall_back_to_the_scan() {
        // An empty site at the end of a section that another section follows: two holders have
        // the same length, and the scan picks the first in order.
        let empty = placed(vec![
            site(0, DeclKind::Section, (0, 5)),
            site(1, DeclKind::Section, (5, 10)),
            site(2, DeclKind::Anchor, (5, 5)),
        ]);
        assert!(containers_by_sweep(&empty).is_none());
        let crossing = placed(vec![
            site(0, DeclKind::Section, (0, 6)),
            site(1, DeclKind::Section, (3, 9)),
            site(2, DeclKind::Anchor, (4, 5)),
        ]);
        assert!(containers_by_sweep(&crossing).is_none());
        assert_eq!(crossing[2].container, Some(0));
    }
}
