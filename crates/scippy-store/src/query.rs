//! The questions that a reader asks a published snapshot.
//!
//! Every answer borrows from the snapshot. A [`Target`] names an entity or an outside entity,
//! and [`Facts::symbol`] tells what it is.

use std::collections::BTreeMap;

use scippy_model::{
    Edge, EdgeKind, FileFacts, FileIx, Reference, ReferenceUse, Severity, Snapshot, Target,
};

use crate::facts::Revision;

/// One published revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub revision: Revision,
    pub snapshot: Snapshot,
}

/// A symbol as a reader names it. The order is by symbol string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Symbol<'a> {
    /// The SCIP symbol string.
    pub symbol: &'a str,
    /// The file of a `local N` symbol, which is unique only inside one file.
    pub file: Option<&'a str>,
    /// The kind, such as `Class`. A symbol that no record declares has `Unspecified`.
    pub kind: &'a str,
    /// The display name. It is empty when no record declares the symbol.
    pub name: &'a str,
    /// The file that declares the symbol. `None` for an external symbol.
    pub defined_in: Option<&'a str>,
}

/// The dependencies of one file on one symbol, of one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Relation<'a> {
    pub path: &'a str,
    pub target: Symbol<'a>,
    pub usage: ReferenceUse,
    /// The references that support the relation.
    pub supports: usize,
    /// The supports that rest on a stopped search.
    pub limited: usize,
}

/// Which relations to read. A field that is `None` or empty does not filter.
#[derive(Clone, Debug, Default)]
pub struct RelationQuery<'a> {
    pub path: Option<&'a str>,
    /// The symbol string of the target, and its file for a `local N` symbol.
    pub target: Option<(&'a str, Option<&'a str>)>,
    /// The exact display name of the target.
    pub target_name: Option<&'a str>,
    pub kinds: Vec<ReferenceUse>,
    /// `Some(true)` keeps the external targets, and `Some(false)` the internal ones.
    pub external: Option<bool>,
}

/// Which edges to read. A field that is `None` or empty does not filter.
#[derive(Clone, Debug, Default)]
pub struct EdgeQuery<'a> {
    pub kinds: Vec<EdgeKind>,
    pub path: Option<&'a str>,
    /// The symbol string of the target, and its file for a `local N` symbol.
    pub target: Option<(&'a str, Option<&'a str>)>,
    /// The state of a link, such as `missing`.
    pub state: Option<&'a str>,
}

/// The counts of a snapshot. Each map holds every known key, also with the count zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counts {
    pub files: BTreeMap<&'static str, usize>,
    pub symbols: usize,
    pub references: BTreeMap<&'static str, usize>,
    pub edges: BTreeMap<&'static str, usize>,
    pub diagnostics: BTreeMap<&'static str, usize>,
}

fn count(
    known: &[&'static str],
    found: impl Iterator<Item = &'static str>,
) -> BTreeMap<&'static str, usize> {
    let mut out: BTreeMap<_, _> = known.iter().map(|key| (*key, 0)).collect();
    for key in found {
        *out.entry(key).or_default() += 1;
    }
    out
}

impl Facts {
    pub fn path(&self, file: FileIx) -> &str {
        self.snapshot.files[file.0 as usize].path.as_str()
    }

    pub fn file(&self, path: &str) -> Option<&FileFacts> {
        let files = &self.snapshot.files;
        files
            .binary_search_by(|file| file.path.as_str().cmp(path))
            .ok()
            .map(|at| &files[at])
    }

    /// What a target is.
    pub fn symbol(&self, target: Target) -> Symbol<'_> {
        let (symbol, kind, name, defined_in, local) = match target {
            Target::Entity(id) => {
                let e = &self.snapshot.entities[id.0 as usize];
                let file = Some(self.path(e.file));
                (&e.symbol, &e.kind, &e.name, file, e.is_local())
            }
            Target::Outside(id) => {
                let o = &self.snapshot.outside[id.0 as usize];
                (&o.key, &o.kind, &o.name, None, false)
            }
        };
        Symbol {
            symbol,
            file: defined_in.filter(|_| local),
            kind: kind.label.as_ref().map_or("Unspecified", |l| l.as_str()),
            name,
            defined_in,
        }
    }

    /// The target with this symbol string. A `local N` symbol needs its file, and any other
    /// symbol has none.
    pub fn find(&self, symbol: &str, file: Option<&str>) -> Option<Target> {
        let targets = self.targets();
        targets
            .map(|target| (target, self.symbol(target)))
            .find(|(_, s)| s.symbol == symbol && s.file == file)
            .map(|(target, _)| target)
    }

    fn targets(&self) -> impl Iterator<Item = Target> + '_ {
        use scippy_model::{EntityId, OutsideId};
        let entities = 0..self.snapshot.entities.len() as u32;
        let outside = 0..self.snapshot.outside.len() as u32;
        entities
            .map(|id| Target::Entity(EntityId(id)))
            .chain(outside.map(|id| Target::Outside(OutsideId(id))))
    }

    /// The references of a file that make it depend on another symbol: they have one target,
    /// it is not local, and the place does not define it.
    pub fn supports<'a>(
        &'a self,
        file: &'a FileFacts,
    ) -> impl Iterator<Item = (&'a Reference, Target)> + 'a {
        file.references.iter().filter_map(|r| {
            let target = *r.outcome.target()?;
            let depends = r.usage != ReferenceUse::Definition && self.symbol(target).file.is_none();
            depends.then_some((r, target))
        })
    }

    /// The relations that match the query, sorted by path, target symbol, and kind.
    pub fn relations(&self, q: &RelationQuery<'_>) -> Vec<Relation<'_>> {
        let mut out = Vec::new();
        let wanted = q.target.map(|(symbol, file)| self.find(symbol, file));
        if wanted == Some(None) {
            return out;
        }
        let wanted = wanted.flatten();
        for file in &self.snapshot.files {
            let path = file.path.as_str();
            if q.path.is_some_and(|wanted| wanted != path) {
                continue;
            }
            let mut groups: BTreeMap<(Target, ReferenceUse), (usize, usize)> = BTreeMap::new();
            for (r, target) in self.supports(file) {
                if wanted.is_none_or(|wanted| wanted == target)
                    && (q.kinds.is_empty() || q.kinds.contains(&r.usage))
                {
                    let (supports, limited) = groups.entry((target, r.usage)).or_default();
                    *supports += 1;
                    *limited += usize::from(r.outcome.limit().is_some());
                }
            }
            let first = out.len();
            for ((target, usage), (supports, limited)) in groups {
                let target = self.symbol(target);
                if q.target_name.is_none_or(|name| name == target.name)
                    && q.external
                        .is_none_or(|external| external == target.defined_in.is_none())
                {
                    out.push(Relation {
                        path,
                        target,
                        usage,
                        supports,
                        limited,
                    });
                }
            }
            out[first..].sort_by_key(|r| (r.target.symbol, r.usage.code()));
        }
        out
    }

    /// The edges that match the query, sorted by path, span, kind, source, and target.
    pub fn edges(&self, q: &EdgeQuery<'_>) -> Vec<&Edge> {
        let wanted = q.target.map(|(symbol, file)| self.find(symbol, file));
        let mut out: Vec<&Edge> = self
            .snapshot
            .edges
            .iter()
            .filter(|e| {
                (q.kinds.is_empty() || q.kinds.contains(&e.kind))
                    && q.path.is_none_or(|path| path == self.path(e.file))
                    && wanted
                        .is_none_or(|wanted| wanted.is_some() && wanted.as_ref() == e.to.target())
                    && q.state.is_none_or(|state| {
                        e.link.as_ref().and_then(|l| l.state.as_deref()) == Some(state)
                    })
            })
            .collect();
        let name = |target: Option<Target>| target.map(|t| self.symbol(t).symbol);
        out.sort_by(|a, b| {
            (a.file, a.span, a.kind)
                .cmp(&(b.file, b.span, b.kind))
                .then_with(|| name(a.from).cmp(&name(b.from)))
                .then_with(|| name(a.to.target().copied()).cmp(&name(b.to.target().copied())))
        });
        out
    }

    pub fn counts(&self) -> Counts {
        let s = &self.snapshot;
        let references = s.files.iter().flat_map(|file| &file.references);
        Counts {
            files: count(
                &["indexed", "skipped", "failed", "shadowed"],
                s.files.iter().map(|file| file.status.code()),
            ),
            symbols: s.entities.len() + s.outside.len(),
            references: count(
                &["resolved", "ambiguous", "unresolved", "bounded"],
                references.map(|r| r.outcome.code()),
            ),
            edges: count(
                &EdgeKind::ALL.map(EdgeKind::code),
                s.edges.iter().map(|e| e.kind.code()),
            ),
            diagnostics: count(
                &["error", "warning", "info"],
                s.diagnostics.iter().map(|d| match d.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                    Severity::Info => "info",
                }),
            ),
        }
    }
}
