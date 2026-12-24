//! Symbol identities: give each declaration a symbol, and declare external assets.

use super::{Declared, Doc, SCHEME};
use crate::IndexRequest;
use crate::emit::SymbolInfo;
use crate::error::ScippyError;
use crate::extract::{DeclarationFact, Extractor, Facts};
use crate::identity::{Descriptor, IdentityBuilder, Package};
use crate::language::{Analysis, ExternalAsset, ProjectModel, Reach};
use crate::reconcile::DeclarationIndex;
use crate::report::IndexReport;
use scippy_model::{
    AnalysisSite, DeclKind, DeclRecord, Diagnostic, ProjectRelativePath, Scope, Severity,
    SourceAnchor, Stage, SymbolId,
};
use std::collections::{BTreeMap, HashMap};

/// The scope that a node without a name gives to the declarations inside it.
/// The name is `@` and the byte offset of the start of the node. No identifier can have that
/// name, and two nodes never share it.
pub(super) fn anonymous_scope(extent: (u32, u32)) -> Scope {
    Scope {
        kind: DeclKind::Function,
        name: format!("@{}", extent.0),
    }
}

/// The facts of the nodes that hold declarations and have no name. They are containers only.
pub(super) fn anonymous_facts(doc: &Doc) -> Vec<DeclarationFact> {
    doc.facts
        .scopes
        .iter()
        .map(|&extent| DeclarationFact {
            anchor: SourceAnchor {
                path: doc.path.clone(),
                start_byte: extent.0,
                end_byte: extent.0,
            },
            name: anonymous_scope(extent).name,
            kind: DeclKind::Function,
            extent,
            summary: extent,
            body: None,
            extra_anchors: Vec::new(),
            digests: None,
        })
        .collect()
}

/// The extent and the scope of each declaration and each nameless node that holds others. The
/// target policy of the pack reads them to tell where a reference stands.
pub(super) fn containers(facts: &Facts) -> Vec<((u32, u32), Scope)> {
    facts
        .declarations
        .iter()
        .filter(|f| f.kind.is_container())
        .map(|f| {
            let scope = Scope {
                kind: f.kind,
                name: f.name.clone(),
            };
            (f.extent, scope)
        })
        .chain(
            facts
                .scopes
                .iter()
                .map(|&extent| (extent, anonymous_scope(extent))),
        )
        .collect()
}

/// The indexes of the declarations that can hold other declarations.
pub(super) fn container_indexes(facts: &[DeclarationFact]) -> Vec<usize> {
    (0..facts.len())
        .filter(|&i| facts[i].kind.is_container())
        .collect()
}

/// The innermost container that holds declaration `i`, when there is one.
pub(super) fn innermost_container(
    facts: &[DeclarationFact],
    containers: &[usize],
    i: usize,
) -> Option<usize> {
    let fact = &facts[i];
    containers
        .iter()
        .copied()
        .filter(|&j| {
            j != i && facts[j].extent.0 <= fact.extent.0 && fact.extent.1 <= facts[j].extent.1
        })
        .min_by_key(|&j| facts[j].extent.1 - facts[j].extent.0)
}

/// The definition sites of a document: one for each declaration of a global symbol.
///
/// A site of a local symbol is out. A node without a name is out too: it is no `Declared`.
/// The container of a site is the innermost site that holds its summary extent, as
/// [`innermost_container`] finds it for the symbols. It is a module, a section, or a declaration
/// that [`DeclKind::is_container`] names. Two extents can be equal: the section that spans a
/// whole note and the module of the note. The module then is the outer one.
/// The sites are sorted by extent start, then by extent end, longest first. The container is an
/// index into that order.
pub(super) fn sites(declared: &[Declared]) -> Vec<AnalysisSite> {
    let mut kept: Vec<&Declared> = declared.iter().filter(|d| !d.symbol.is_local()).collect();
    kept.sort_by_key(|d| {
        (
            d.fact.summary.0,
            std::cmp::Reverse(d.fact.summary.1),
            d.fact.kind != DeclKind::Module,
            d.fact.anchor.start_byte,
            d.fact.anchor.end_byte,
            d.fact.kind,
            d.symbol.as_str().to_owned(),
        )
    });
    let containers = containers_by_sweep(&kept).unwrap_or_else(|| containers_by_scan(&kept));
    kept.iter()
        .zip(containers)
        .map(|(d, container)| AnalysisSite {
            symbol: d.symbol.clone(),
            kind: d.fact.kind,
            name: d.display_name.clone(),
            anchor: (d.fact.anchor.start_byte, d.fact.anchor.end_byte),
            extent: d.fact.summary,
            body: d.fact.body,
            container,
        })
        .collect()
}

/// Whether the site `outer` holds the site `inner`. Equal extents hold only when the outer site
/// is the module.
fn holds(outer: &Declared, inner: &Declared) -> bool {
    let (o, i) = (outer.fact.summary, inner.fact.summary);
    o.0 <= i.0
        && i.1 <= o.1
        && (o != i || (outer.fact.kind == DeclKind::Module && inner.fact.kind != DeclKind::Module))
}

/// Whether a site can hold other sites.
fn can_hold(d: &Declared) -> bool {
    d.fact.kind.is_container() || matches!(d.fact.kind, DeclKind::Module | DeclKind::Section)
}

/// The container of each site, found by a scan of all sites for each site. This is quadratic. It
/// defines the rule: the holder with the shortest extent, a site that is not a module first, then
/// the first in the order of `kept`.
fn containers_by_scan(kept: &[&Declared]) -> Vec<Option<u32>> {
    kept.iter()
        .enumerate()
        .map(|(i, d)| {
            kept.iter()
                .enumerate()
                .filter(|&(j, c)| j != i && can_hold(c) && holds(c, d))
                .min_by_key(|(_, c)| {
                    (
                        c.fact.summary.1 - c.fact.summary.0,
                        c.fact.kind == DeclKind::Module,
                    )
                })
                .map(|(j, _)| j as u32)
        })
        .collect()
}

/// The result of [`containers_by_scan`], found in one pass over the sorted sites.
///
/// The pass keeps the stack of the open holders: each holds the one above it. It returns `None`
/// when the extents are not nested, because then the stack cannot give the rule: a site that
/// crosses an open holder, or a site with an empty extent, which a holder can hold at its end.
fn containers_by_sweep(kept: &[&Declared]) -> Option<Vec<Option<u32>>> {
    if kept.iter().any(|d| d.fact.summary.0 >= d.fact.summary.1) {
        return None;
    }
    let mut stack: Vec<usize> = Vec::new();
    let mut containers = Vec::with_capacity(kept.len());
    for (i, d) in kept.iter().enumerate() {
        let (start, end) = d.fact.summary;
        // `kept` is sorted by start, so each open holder starts at or before this site. A holder
        // that ends at or before the start holds no later site, because no extent is empty.
        while let Some(&top) = stack.last() {
            let outer_end = kept[top].fact.summary.1;
            if end <= outer_end {
                break;
            }
            if outer_end > start {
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
            let extent = kept[stack[group_end - 1]].fact.summary;
            let mut group_start = group_end - 1;
            while group_start > 0 && kept[stack[group_start - 1]].fact.summary == extent {
                group_start -= 1;
            }
            container = stack[group_start..group_end]
                .iter()
                .copied()
                .filter(|&j| holds(kept[j], d))
                .min_by_key(|&j| kept[j].fact.kind == DeclKind::Module);
            group_end = group_start;
        }
        containers.push(container.map(|j| j as u32));
        if can_hold(d) {
            stack.push(i);
        }
    }
    Some(containers)
}

/// The innermost class that holds declaration `i`, when there is one.
fn innermost_class(facts: &[DeclarationFact], containers: &[usize], i: usize) -> Option<usize> {
    let fact = &facts[i];
    containers
        .iter()
        .copied()
        .filter(|&j| {
            j != i
                && facts[j].kind == DeclKind::Class
                && facts[j].extent.0 <= fact.extent.0
                && fact.extent.1 <= facts[j].extent.1
        })
        .min_by_key(|&j| facts[j].extent.1 - facts[j].extent.0)
}

/// The enclosing declarations of declaration `i`, from the outermost to the innermost.
pub(super) fn scope_chain(facts: &[DeclarationFact], containers: &[usize], i: usize) -> Vec<Scope> {
    let fact = &facts[i];
    let mut ancestors: Vec<&DeclarationFact> = containers
        .iter()
        .filter(|&&j| {
            j != i && facts[j].extent.0 <= fact.extent.0 && fact.extent.1 <= facts[j].extent.1
        })
        .map(|&j| &facts[j])
        .collect();
    ancestors.sort_by_key(|a| (a.extent.0, std::cmp::Reverse(a.extent.1)));
    ancestors
        .iter()
        .map(|a| Scope {
            kind: a.kind,
            name: a.name.clone(),
        })
        .collect()
}

/// The identity builder of a run. The request can replace the name and the version of the package.
pub(super) fn identity_builder(request: &IndexRequest, mut package: Package) -> IdentityBuilder {
    if let Some(name) = &request.package_name {
        package.name = name.clone();
    }
    if let Some(version) = &request.package_version {
        package.version = version.clone();
    }
    IdentityBuilder::new(SCHEME, package)
}

/// Give each declaration of a document its symbol.
pub(super) fn assign_identities(
    model: &dyn ProjectModel,
    builder: &mut IdentityBuilder,
    doc: &Doc,
) -> Result<Vec<Declared>, ScippyError> {
    // The declarations come first. The nodes without a name follow. They are containers only.
    let declared_count = doc.facts.declarations.len();
    let mut facts = doc.facts.declarations.clone();
    facts.extend(anonymous_facts(doc));
    let facts = &facts;
    let containers = container_indexes(facts);
    let mut locals: BTreeMap<Vec<Descriptor>, u32> = BTreeMap::new();
    let mut out = Vec::with_capacity(declared_count + 1);
    // The module of the document. The pack decides whether it has a symbol.
    if let (Some(fact), Some(identity)) = (&doc.facts.module, model.module_identity(&doc.path))
        && identity.reach == Reach::Global
    {
        let symbol = builder.define(&identity.descriptors, fact.anchor.clone())?;
        out.push(Declared {
            fact: fact.clone(),
            symbol,
            kind: identity.kind,
            scopes: Vec::new(),
            declaration: Scope {
                kind: DeclKind::Module,
                name: identity.display_name.clone(),
            },
            display_name: identity.display_name,
            decl: Some(DeclRecord::default()),
        });
    }
    // The declarations that each container holds directly, keyed by the extent of the container.
    let holders: Vec<Option<(u32, u32)>> = (0..facts.len())
        .map(|i| innermost_container(facts, &containers, i).map(|j| facts[j].extent))
        .collect();
    let mut held: HashMap<Option<(u32, u32)>, Vec<Scope>> = HashMap::new();
    for (fact, holder) in facts.iter().zip(&holders).take(declared_count) {
        held.entry(*holder).or_default().push(Scope {
            kind: fact.kind,
            name: fact.name.clone(),
        });
    }
    // The index of the first declaration in `out`. The module can come before it.
    let first = out.len();
    let mut global = vec![false; declared_count];
    for (i, fact) in facts.iter().enumerate().take(declared_count) {
        let scopes = scope_chain(facts, &containers, i);
        let declaration = Scope {
            kind: fact.kind,
            name: fact.name.clone(),
        };
        // A field belongs to its class. Its siblings are the members of the class, so that a
        // field can share the symbol of a method or a property of the same name.
        let holder = if fact.kind == DeclKind::Field {
            innermost_class(facts, &containers, i)
                .map(|j| Some(facts[j].extent))
                .unwrap_or(holders[i])
        } else {
            holders[i]
        };
        // The list is as long as the container. A pack that ignores it gets none.
        let siblings: Vec<Scope> = if model.reads_siblings() {
            held.get(&holder)
                .map(|v| v.as_slice())
                .unwrap_or(&[])
                .iter()
                .filter(|s| **s != declaration)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let identity = model.identity(&doc.path, &scopes, &declaration, &siblings);
        let symbol = match identity.reach {
            Reach::Global => builder.define(&identity.descriptors, fact.anchor.clone())?,
            Reach::Document => {
                let next = locals.len() as u32;
                SymbolId::local(*locals.entry(identity.descriptors).or_insert(next))
            }
        };
        global[i] = identity.reach == Reach::Global;
        let carries = !matches!(fact.kind, DeclKind::TypeParameter | DeclKind::Parameter);
        let decl = (global[i] && carries).then(|| {
            let mut decl = DeclRecord::default();
            decl.container = scopes.iter().map(|s| s.name.clone()).collect();
            decl.sig_digest = fact.digests.as_ref().map(|d| d.sig.clone());
            decl.body_digest = fact.digests.as_ref().map(|d| d.body.clone());
            decl.body_tokens = fact.digests.as_ref().map(|d| d.body_tokens);
            decl
        });
        out.push(Declared {
            fact: fact.clone(),
            symbol,
            kind: identity.kind,
            display_name: identity.display_name,
            scopes,
            declaration,
            decl,
        });
    }
    // A parameter carries its facts when a global function or method holds it. The rule reads
    // the holder, not the reach of the parameter. The parent symbol builds the identity key.
    for i in 0..declared_count {
        if facts[i].kind != DeclKind::Parameter {
            continue;
        }
        let Some(holder) = innermost_container(facts, &containers, i) else {
            continue;
        };
        if holder >= declared_count || facts[holder].kind != DeclKind::Function || !global[holder] {
            continue;
        }
        let parent = out[first + holder].symbol.as_str().to_owned();
        let mut decl = DeclRecord::default();
        decl.container = out[first + i]
            .scopes
            .iter()
            .map(|s| s.name.clone())
            .collect();
        decl.parent = Some(parent);
        out[first + i].decl = Some(decl);
    }
    Ok(out)
}

/// Parse the external assets of the pack and give their declarations identities.
///
/// The assets are the builtins and the other assets that the pack lists, such as stub modules.
/// The declarations join to references by anchor, like project declarations.
/// The result maps each external symbol to its metadata.
pub(super) fn declare_external(
    extractor: &Extractor,
    analysis: &dyn Analysis,
    model: &dyn ProjectModel,
    report: &mut IndexReport,
    index: &mut DeclarationIndex,
) -> BTreeMap<SymbolId, SymbolInfo> {
    let mut symbols = BTreeMap::new();
    for asset in analysis.binding_rules().external_assets() {
        declare_asset(extractor, &asset, model, report, index, &mut symbols);
    }
    symbols
}

/// Give the declarations of one external asset their identities.
pub(super) fn declare_asset(
    extractor: &Extractor,
    asset: &ExternalAsset,
    model: &dyn ProjectModel,
    report: &mut IndexReport,
    index: &mut DeclarationIndex,
    symbols: &mut BTreeMap<SymbolId, SymbolInfo>,
) {
    if asset.source.trim().is_empty() {
        return;
    }
    let warn = |code, message: String| Diagnostic {
        severity: Severity::Warning,
        stage: Stage::Identity,
        file: None,
        range: None,
        code,
        message,
    };
    let Ok(path) = ProjectRelativePath::new(&asset.name) else {
        return;
    };
    let tree = match extractor.parse(asset.source) {
        Ok(tree) => tree,
        Err(_) => {
            report.diagnostics.push(warn(
                "external-asset-syntax-error",
                format!(
                    "the asset {} has a syntax error. Its names stay unresolved",
                    asset.path
                ),
            ));
            return;
        }
    };
    // An asset holds declarations only. No reference of it needs a receiver.
    let facts = extractor.facts(&path, asset.source, &tree, &[]);
    let declarations = &facts.declarations;
    let containers = container_indexes(declarations);
    // The module of the asset is a declaration too. Its name is the stem of the file name.
    let stem = asset.name.rsplit('/').next().unwrap_or(&asset.name);
    let module = facts.module.iter().map(|fact| {
        let name = stem.rsplit_once('.').map_or(stem, |(stem, _)| stem);
        let declaration = Scope {
            kind: DeclKind::Module,
            name: name.to_string(),
        };
        (fact, Vec::new(), declaration)
    });
    let members = declarations.iter().enumerate().map(|(i, fact)| {
        let declaration = Scope {
            kind: fact.kind,
            name: fact.name.clone(),
        };
        (fact, scope_chain(declarations, &containers, i), declaration)
    });
    for (fact, scopes, declaration) in module.chain(members) {
        let Some(identity) = model.external_identity(&asset.name, &scopes, &declaration) else {
            continue;
        };
        match IdentityBuilder::new(SCHEME, identity.package).symbol(&identity.descriptors) {
            Ok(symbol) => {
                index.insert_external_scoped(
                    fact.anchor.clone(),
                    symbol.clone(),
                    scopes.clone(),
                    declaration.clone(),
                );
                symbols.entry(symbol.clone()).or_insert(SymbolInfo {
                    symbol,
                    kind: identity.kind,
                    display_name: identity.display_name,
                    implements: Vec::new(),
                    references: Vec::new(),
                    decl: None,
                });
            }
            Err(error) => report
                .diagnostics
                .push(warn("external-symbol-invalid", error.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scippy_model::SymbolKind;

    fn declared(n: usize, kind: DeclKind, extent: (u32, u32)) -> Declared {
        let anchor = SourceAnchor {
            path: ProjectRelativePath::new("a.md").unwrap(),
            start_byte: extent.0,
            end_byte: extent.0 + 1,
        };
        Declared {
            fact: DeclarationFact {
                anchor,
                name: format!("d{n}"),
                kind,
                extent,
                summary: extent,
                body: None,
                extra_anchors: Vec::new(),
                digests: None,
            },
            symbol: SymbolId::parse(&format!("scippy . . . `a.md`/d{n}.")).unwrap(),
            kind: SymbolKind::Unspecified,
            display_name: format!("d{n}"),
            scopes: Vec::new(),
            declaration: Scope {
                kind,
                name: format!("d{n}"),
            },
            decl: None,
        }
    }

    /// The sites in the order that [`sites`] sorts them, as `containers_by_scan` sees them.
    fn sorted(declared: &[Declared]) -> Vec<&Declared> {
        let mut kept: Vec<&Declared> = declared.iter().collect();
        kept.sort_by_key(|d| {
            (
                d.fact.summary.0,
                std::cmp::Reverse(d.fact.summary.1),
                d.fact.kind != DeclKind::Module,
                d.fact.anchor.start_byte,
                d.fact.anchor.end_byte,
                d.fact.kind,
                d.symbol.as_str().to_owned(),
            )
        });
        kept
    }

    /// A model that records how many siblings each declaration gets.
    struct Counting {
        reads: bool,
        seen: std::sync::Mutex<Vec<usize>>,
    }

    impl ProjectModel for Counting {
        fn resolver_globals(&self, _: &ProjectRelativePath) -> Vec<(String, String)> {
            Vec::new()
        }

        fn reads_siblings(&self) -> bool {
            self.reads
        }

        fn identity(
            &self,
            path: &ProjectRelativePath,
            _: &[Scope],
            declaration: &Scope,
            siblings: &[Scope],
        ) -> crate::language::Identity {
            self.seen.lock().unwrap().push(siblings.len());
            crate::language::Identity {
                reach: Reach::Global,
                descriptors: vec![
                    Descriptor::Namespace(path.as_str().to_owned()),
                    Descriptor::Term(declaration.name.clone()),
                ],
                kind: SymbolKind::Variable,
                display_name: declaration.name.clone(),
            }
        }
    }

    #[test]
    fn a_model_that_ignores_the_siblings_gets_none_and_the_symbols_do_not_change() {
        let doc = |names: &[&str]| {
            let mut facts = crate::extract::Facts::default();
            for (n, name) in names.iter().enumerate() {
                let extent = (n as u32 * 10, n as u32 * 10 + 5);
                let mut fact = declared(n, DeclKind::Section, extent).fact;
                fact.name = (*name).to_owned();
                facts.declarations.push(fact);
            }
            Doc {
                path: ProjectRelativePath::new("a.md").unwrap(),
                source: "".into(),
                facts,
                declared: Vec::new(),
            }
        };
        let package = Package {
            manager: "m".into(),
            name: "n".into(),
            version: "1".into(),
        };
        let run = |reads: bool| {
            let model = Counting {
                reads,
                seen: Default::default(),
            };
            let mut builder = IdentityBuilder::new(SCHEME, package.clone());
            let declared =
                assign_identities(&model, &mut builder, &doc(&["a", "b", "c", "a2"])).unwrap();
            let symbols: Vec<String> = declared
                .iter()
                .map(|d| d.symbol.as_str().to_owned())
                .collect();
            (symbols, model.seen.into_inner().unwrap())
        };
        let (with, seen_with) = run(true);
        let (without, seen_without) = run(false);
        assert_eq!(seen_with, [3, 3, 3, 3]);
        assert_eq!(seen_without, [0, 0, 0, 0]);
        assert_eq!(with, without);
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
    fn nested(random: &mut Random, out: &mut Vec<Declared>, extent: (u32, u32), depth: u32) {
        let kind = KINDS[random.next(KINDS.len() as u64) as usize];
        out.push(declared(out.len(), kind, extent));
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
    fn the_sweep_gives_the_containers_of_the_scan_for_nested_extents() {
        let mut random = Random(0x2545_f491_4f6c_dd1d);
        for round in 0..300 {
            let mut all = Vec::new();
            nested(&mut random, &mut all, (0, 200), 4);
            let kept = sorted(&all);
            let swept = containers_by_sweep(&kept);
            let scanned = containers_by_scan(&kept);
            if let Some(swept) = swept {
                assert_eq!(swept, scanned, "round {round}");
            }
        }
    }

    #[test]
    fn the_sweep_is_used_for_a_note_of_sections() {
        // One module over the note, a section over the note, and sibling sections with blocks.
        let all = vec![
            declared(0, DeclKind::Module, (0, 100)),
            declared(1, DeclKind::Section, (0, 100)),
            declared(2, DeclKind::Section, (10, 50)),
            declared(3, DeclKind::Anchor, (20, 25)),
            declared(4, DeclKind::Section, (50, 100)),
            declared(5, DeclKind::Section, (60, 70)),
            declared(6, DeclKind::Anchor, (61, 62)),
        ];
        let kept = sorted(&all);
        let swept = containers_by_sweep(&kept).expect("nested extents need no scan");
        assert_eq!(swept, containers_by_scan(&kept));
        // The section over the note holds the sections. The module holds that section.
        let names: Vec<(&str, Option<&str>)> = kept
            .iter()
            .zip(&swept)
            .map(|(d, c)| {
                (
                    d.fact.name.as_str(),
                    c.map(|j| kept[j as usize].fact.name.as_str()),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("d0", None),
                ("d1", Some("d0")),
                ("d2", Some("d1")),
                ("d3", Some("d2")),
                ("d4", Some("d1")),
                ("d5", Some("d4")),
                ("d6", Some("d5")),
            ]
        );
    }

    #[test]
    fn crossing_and_empty_extents_fall_back_to_the_scan() {
        // An empty site at the end of a section that another section follows: two holders have
        // the same length, and the scan picks the first in order.
        let empty = vec![
            declared(0, DeclKind::Section, (0, 5)),
            declared(1, DeclKind::Section, (5, 10)),
            declared(2, DeclKind::Anchor, (5, 5)),
        ];
        assert!(containers_by_sweep(&sorted(&empty)).is_none());
        let crossing = vec![
            declared(0, DeclKind::Section, (0, 6)),
            declared(1, DeclKind::Section, (3, 9)),
            declared(2, DeclKind::Anchor, (4, 5)),
        ];
        assert!(containers_by_sweep(&sorted(&crossing)).is_none());
        // `sites` still answers, by the scan.
        assert_eq!(sites(&empty).len(), 3);
        let found = sites(&crossing);
        assert_eq!(found.len(), 3);
        assert_eq!(found[2].container, Some(0));
    }

    #[test]
    fn the_sweep_gives_the_containers_of_the_scan_for_any_extents() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        for round in 0..500 {
            let all: Vec<Declared> = (0..(2 + random.next(10) as usize))
                .map(|n| {
                    let start = random.next(12) as u32;
                    let end = start + random.next(6) as u32;
                    let kind = KINDS[random.next(KINDS.len() as u64) as usize];
                    declared(n, kind, (start, end))
                })
                .collect();
            let kept = sorted(&all);
            if let Some(swept) = containers_by_sweep(&kept) {
                assert_eq!(swept, containers_by_scan(&kept), "round {round}");
            }
        }
    }
}
