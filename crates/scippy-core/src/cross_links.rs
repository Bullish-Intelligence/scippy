//! The shared resolver pass for links between packs.
//!
//! A payload of a link (a Markdown link or wikilink) is parsed by the referring pack into a
//! reference fact whose target is not known in that pack alone. Once every pack has built its
//! documents, this pass resolves the target against the whole inventory: a file path (relative
//! or absolute), a heading slug or block id, or a code line mapped to the declaration site at
//! that line. The pass reads file facts, never syntax of one language only.
//!
//! A Markdown link names a path: next to its note, or else from the project root. Only a
//! wikilink also searches by name. A path that leaves the project has the reason
//! [`OUTSIDE_PROJECT`]. It never falls back to a file of the same name in the project.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path};

use scippy_model::{
    AnalysisSite, Candidates, DeclKind, LineIndex, OutlineRecord, ReferenceOutcome, Role, SymbolId,
    SymbolKind,
};

use crate::emit::Occurrence;
use crate::report::IndexReport;
use crate::snapshot::Capture;

/// The reason of a reference that the pack leaves to this pass.
const PENDING: &str = "note-link";
const INVALID: &str = "note-link-invalid";
const MISSING: &str = "missing-target";
/// The link names a file outside the project root.
const OUTSIDE_PROJECT: &str = "outside-project";

fn slug(text: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in text.trim().chars() {
        if c.is_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.extend(c.to_lowercase());
        } else if matches!(c, ' ' | '-' | '_') {
            dash = true;
        }
    }
    out
}

/// The anchor text that GitHub makes of a heading, before the suffix of a repeated one.
fn github_slug(text: &str) -> String {
    text.trim()
        .chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || matches!(c, '-' | '_') => Some(c),
            _ => None,
        })
        .collect()
}

#[derive(Debug)]
struct ParsedLink {
    wiki: bool,
    target: String,
    anchor: Option<String>,
    line: Option<u32>,
}

fn parse_link(text: &str) -> Option<ParsedLink> {
    let text = text.trim();
    if let Some(wiki_start) = text.find("[[")
        && (wiki_start == 0 || (wiki_start == 1 && text.starts_with('!')))
    {
        let close = text.rfind("]]")?;
        let inner = &text[wiki_start + 2..close];
        if inner.trim_start().starts_with('@') {
            return None;
        }
        let head = inner.split('|').next().unwrap_or(inner).trim();
        let (target, anchor) = match head.split_once('#') {
            Some((t, a)) => (t.trim(), Some(a.trim().to_owned())),
            None => (head, None),
        };
        return Some(ParsedLink {
            wiki: true,
            target: target.to_owned(),
            anchor,
            line: None,
        });
    }
    // Markdown link: [label](dest) or ![alt](dest), optionally preceded by text.
    let open = text.find("](")? + 1;
    let close = text.rfind(')')?;
    if close <= open {
        return None;
    }
    let mut dest = text[open + 1..close].trim();
    if let Some((inner, _)) = dest.strip_prefix('<').and_then(|d| d.split_once('>')) {
        dest = inner;
    } else if let Some((path, rest)) = dest.split_once(char::is_whitespace)
        && rest.trim_start().starts_with(['"', '\'', '('])
    {
        // A title follows the path.
        dest = path;
    }
    if dest.starts_with("http://") || dest.starts_with("https://") || dest.starts_with("mailto:") {
        return None;
    }
    let mut target = dest.to_owned();
    let mut anchor = None;
    let mut line = None;
    if let Some((t, a)) = dest.split_once('#') {
        target = t.to_owned();
        if let Some(n) = a.strip_prefix('L') {
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                line = n.parse().ok();
            } else {
                anchor = Some(a.to_owned());
            }
        } else {
            anchor = Some(a.to_owned());
        }
    } else if let Some((t, n)) = dest.rsplit_once(':')
        && !n.is_empty()
        && n.chars().all(|c| c.is_ascii_digit())
    {
        target = t.to_owned();
        line = n.parse().ok();
    }
    Some(ParsedLink {
        wiki: false,
        target,
        anchor,
        line,
    })
}

fn normalize(path: &Path) -> String {
    let mut out: Vec<Component> = Vec::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.last(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(c);
                }
            }
            other => out.push(other),
        }
    }
    out.iter()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

struct DocInfo<'a> {
    path: &'a str,
    source: &'a str,
    lines: LineIndex<'a>,
    sites: &'a [AnalysisSite],
    symbols: &'a [crate::emit::SymbolInfo],
    aliases: Vec<String>,
    outlines: HashMap<&'a SymbolId, &'a OutlineRecord>,
}

impl<'a> DocInfo<'a> {
    /// The sites that a link from another file can name, in the order of the text. A local
    /// symbol has no meaning outside its document.
    fn named_sites(&self) -> Vec<&'a AnalysisSite> {
        let mut sites: Vec<_> = self
            .sites
            .iter()
            .filter(|s| !matches!(s.kind, DeclKind::Module | DeclKind::Parameter))
            .filter(|s| !s.symbol.is_local())
            .collect();
        sites.sort_by_key(|s| s.anchor);
        sites
    }
}

fn front_matter_aliases(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.first().map(|l| l.trim()) != Some("---") {
        return Vec::new();
    }
    let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut in_alias = false;
    for line in &lines[1..end + 1] {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("- ") {
            if in_alias {
                out.push(rest.trim_matches(['"', '\'']).to_owned());
            }
            continue;
        }
        if let Some((k, v)) = t.split_once(':') {
            in_alias = matches!(k.trim(), "alias" | "aliases");
            if in_alias && !v.trim().is_empty() {
                let v = v.trim();
                if v.starts_with('[') && v.ends_with(']') {
                    for part in v[1..v.len() - 1].split(',') {
                        let part = part.trim().trim_matches(['"', '\'']);
                        if !part.is_empty() {
                            out.push(part.to_owned());
                        }
                    }
                } else {
                    out.push(v.trim_matches(['"', '\'']).to_owned());
                }
            }
        }
    }
    out
}

fn line_of(lines: &LineIndex<'_>, at: u32) -> u32 {
    lines.point(at).map_or(1, |r| r.start_line + 1)
}

fn site_span_lines(lines: &LineIndex<'_>, site: &AnalysisSite) -> (u32, u32) {
    let start = line_of(lines, site.extent.0);
    let end = if site.extent.1 > site.extent.0 {
        line_of(lines, site.extent.1.saturating_sub(1))
    } else {
        start
    };
    (start, end.max(start))
}

/// The declaration at a line: the innermost one whose extent holds it. A line of the file that no
/// declaration holds names the file.
fn target_at_line(doc: &DocInfo<'_>, line: u32) -> Option<SymbolId> {
    doc.named_sites()
        .into_iter()
        .filter_map(|site| {
            let (start, end) = site_span_lines(&doc.lines, site);
            (start <= line && line <= end).then_some((end - start, site))
        })
        .min_by_key(|(len, site)| (*len, site.anchor))
        .map(|(_, site)| site.symbol.clone())
        .or_else(|| {
            (line >= 1 && line as usize <= doc.source.lines().count())
                .then(|| module_symbol(doc))
                .flatten()
        })
}

/// The section that a link names. `Heading` is the first section with that text. `A#B` is the
/// first section `B` below a section `A`. A Markdown anchor is the text that GitHub makes, where
/// `setup-1` is the second section `Setup`.
fn section_target(
    sections: &[(&AnalysisSite, &OutlineRecord)],
    anchor: &str,
    wiki: bool,
) -> Option<SymbolId> {
    let parts: Vec<String> = anchor
        .split('#')
        .map(slug)
        .filter(|p| !p.is_empty())
        .collect();
    let by_text = || {
        let (last, above) = parts.split_last()?;
        sections
            .iter()
            .find(|(_, outline)| {
                let mut ancestors = outline.ancestors.iter().map(|a| slug(a));
                outline.text.as_deref().is_some_and(|t| slug(t) == *last)
                    && above.iter().all(|want| ancestors.any(|a| a == *want))
            })
            .map(|(site, _)| site.symbol.clone())
    };
    let by_github = || {
        let mut used: HashMap<String, u32> = HashMap::new();
        sections.iter().find_map(|(site, outline)| {
            let base = github_slug(outline.text.as_deref()?);
            let mut unique = base.clone();
            while used.contains_key(&unique) {
                let n = used.entry(base.clone()).or_default();
                *n += 1;
                unique = format!("{base}-{n}");
            }
            let found = unique == anchor.to_lowercase();
            used.insert(unique, 0);
            found.then(|| site.symbol.clone())
        })
    };
    if wiki {
        by_text().or_else(by_github)
    } else {
        by_github().or_else(by_text)
    }
}

fn anchor_target(doc: &DocInfo<'_>, anchor: &str, wiki: bool) -> Option<SymbolId> {
    let sites = doc.named_sites();
    // `Heading#^id` names the block.
    if let Some(id) = anchor
        .rsplit('#')
        .next()
        .and_then(|a| a.trim().strip_prefix('^'))
    {
        return sites
            .iter()
            .find(|site| {
                doc.outlines
                    .get(&site.symbol)
                    .is_some_and(|o| o.block_id.as_deref() == Some(id))
            })
            .map(|site| site.symbol.clone());
    }
    let sections: Vec<_> = sites
        .iter()
        .filter_map(|site| Some((*site, *doc.outlines.get(&site.symbol)?)))
        .filter(|(_, outline)| outline.text.is_some())
        .collect();
    if !sections.is_empty() {
        return section_target(&sections, anchor, wiki);
    }
    // A file of code: the anchor is the name of a declaration.
    let want = slug(anchor);
    sites
        .iter()
        .find(|site| site.name == anchor)
        .or_else(|| sites.iter().find(|site| slug(&site.name) == want))
        .map(|site| site.symbol.clone())
}

fn module_symbol(doc: &DocInfo<'_>) -> Option<SymbolId> {
    doc.sites
        .iter()
        .find(|s| s.kind == DeclKind::Module)
        .map(|s| s.symbol.clone())
        .or_else(|| {
            doc.symbols
                .iter()
                .find(|s| s.kind == SymbolKind::Module)
                .map(|s| s.symbol.clone())
        })
        .or_else(|| doc.sites.first().map(|s| s.symbol.clone()))
}

/// Where a link leads.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    /// The indexes of the documents, in the order of the paths. Several are a tie.
    Documents(Vec<usize>),
    Outside,
}

/// The documents of the run by path, by the name of a note, and by alias.
#[derive(Default)]
struct Directory {
    root: String,
    paths: Vec<String>,
    by_path: HashMap<String, usize>,
    by_stem: HashMap<String, BTreeSet<usize>>,
    by_alias: HashMap<String, BTreeSet<usize>>,
}

impl Directory {
    fn new<'a>(root: &Path, documents: impl Iterator<Item = (&'a str, &'a [String])>) -> Self {
        let mut directory = Self {
            root: normalize(root),
            ..Self::default()
        };
        for (i, (path, aliases)) in documents.enumerate() {
            directory.paths.push(path.to_owned());
            directory.by_path.insert(path.to_owned(), i);
            let name = path.rsplit('/').next().unwrap_or(path);
            if let Some(stem) = name.strip_suffix(".md") {
                directory
                    .by_stem
                    .entry(stem.to_owned())
                    .or_default()
                    .insert(i);
            }
            for alias in aliases {
                directory
                    .by_alias
                    .entry(alias.to_lowercase())
                    .or_default()
                    .insert(i);
            }
        }
        directory
    }

    /// The document at a path below the root, with or without its extension `.md`.
    fn at(&self, path: &str) -> Option<usize> {
        self.by_path
            .get(path)
            .or_else(|| self.by_path.get(&format!("{path}.md")))
            .copied()
    }

    /// The path below the root of a path next to the note `from`, or `None` when it lies outside.
    fn inside(&self, from: &str, target: &str) -> Option<String> {
        let folder = Path::new(from).parent().unwrap_or_else(|| Path::new(""));
        let full = normalize(&Path::new(&self.root).join(folder).join(target));
        let rest = full.strip_prefix(self.root.as_str())?;
        if rest.is_empty() || self.root.ends_with('/') {
            return Some(rest.to_owned());
        }
        rest.strip_prefix('/').map(str::to_owned)
    }

    fn find(&self, from: &str, link: &ParsedLink) -> Found {
        let one = |i: usize| Found::Documents(vec![i]);
        let target = link.target.replace('\\', "/");
        if target.is_empty() {
            return Found::Documents(self.by_path.get(from).copied().into_iter().collect());
        }
        let beside = self.inside(from, &target);
        // A path from the root. It can start with a slash, as on a web site.
        let from_root = || {
            let path = normalize(Path::new(target.trim_start_matches('/')));
            self.at(&path)
        };
        if target.starts_with('/') {
            return match &beside {
                Some(path) => Found::Documents(self.at(path).into_iter().collect()),
                None => from_root().map_or(Found::Outside, one),
            };
        }
        let explicit = target
            .split('/')
            .next()
            .is_some_and(|p| p == "." || p == "..");
        let Some(beside) = beside else {
            return Found::Outside;
        };
        if explicit {
            return Found::Documents(self.at(&beside).into_iter().collect());
        }
        if !link.wiki {
            return Found::Documents(self.at(&beside).or_else(from_root).into_iter().collect());
        }
        // A name with a folder or an extension is a path. Next to the note and from the root are
        // both good, so two files are a tie.
        let near = (target.contains('/') || target.ends_with(".md"))
            .then(|| self.at(&beside))
            .flatten();
        let exact: BTreeSet<usize> = near.into_iter().chain(from_root()).collect();
        if !exact.is_empty() {
            return Found::Documents(exact.into_iter().collect());
        }
        // The name of a note anywhere in the project. A note can move, so the folders of the link
        // only choose between notes of the same name: the ones that share the most of them.
        let path = target.strip_suffix(".md").unwrap_or(&target);
        let mut folders: Vec<&str> = path.split('/').collect();
        let stem = folders.pop().unwrap_or(path);
        let shared = |i: usize| {
            let parents = self.paths[i].rsplit('/').skip(1);
            let wanted = folders.iter().rev();
            parents.zip(wanted).take_while(|(a, b)| a == *b).count()
        };
        let named: Vec<usize> = self
            .by_stem
            .get(stem)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        let most = named.iter().map(|i| shared(*i)).max().unwrap_or(0);
        if !folders.is_empty() && most == 0 && named.len() > 1 {
            return Found::Documents(Vec::new());
        }
        let mut hits: Vec<usize> = named.into_iter().filter(|i| shared(*i) == most).collect();
        // An alias is a title. The link can put old folders before it, as before a name.
        for title in [target.as_str(), stem] {
            if hits.is_empty() {
                let aliases = self.by_alias.get(&title.to_lowercase());
                hits = aliases.into_iter().flatten().copied().collect();
            }
        }
        Found::Documents(hits)
    }
}

/// Resolve the references whose pack marked them as cross-pack links, and count them in the
/// report. It returns the occurrence of each link that has one target, by path: an embed reads
/// its target. The index holds no occurrence of a link that is missing or has several targets.
pub(crate) fn resolve(
    documents: &[crate::emit::Document],
    capture: &mut Capture,
    report: &mut IndexReport,
    root: &Path,
) -> BTreeMap<String, Vec<Occurrence>> {
    let mut occurrences: BTreeMap<String, Vec<Occurrence>> = BTreeMap::new();
    let pending = |outcome: &ReferenceOutcome| matches!(outcome, ReferenceOutcome::Unresolved { reason } if reason == PENDING);
    if !capture.references.iter().any(|r| pending(&r.outcome)) {
        return occurrences;
    }
    let infos: Vec<DocInfo<'_>> = documents
        .iter()
        .map(|d| DocInfo {
            path: d.path.as_str(),
            source: d.source.as_ref(),
            lines: LineIndex::new(&d.source),
            sites: &d.sites,
            symbols: &d.symbols,
            aliases: front_matter_aliases(&d.source),
            outlines: d
                .symbols
                .iter()
                .filter_map(|s| Some((&s.symbol, s.decl.as_ref()?.outline.as_ref()?)))
                .collect(),
        })
        .collect();
    let directory = Directory::new(root, infos.iter().map(|d| (d.path, d.aliases.as_slice())));
    let embeds: BTreeSet<(String, (u32, u32))> = capture
        .edges
        .iter()
        .filter(|e| e.kind == "embed")
        .map(|e| (e.path.clone(), e.reference_span.unwrap_or(e.span)))
        .collect();
    type LinkState = (&'static str, &'static str);
    let mut link_states: BTreeMap<(String, (u32, u32)), LinkState> = BTreeMap::new();
    for reference in &mut capture.references {
        if !pending(&reference.outcome) {
            continue;
        }
        let Some(doc) = directory.by_path.get(&reference.path).map(|i| &infos[*i]) else {
            continue;
        };
        let Some(slice) = doc
            .source
            .get(reference.start as usize..reference.end as usize)
        else {
            continue;
        };
        let unresolved = |reason: &'static str| ReferenceOutcome::Unresolved {
            reason: reason.into(),
        };
        let Some(parsed) = parse_link(slice) else {
            count(report, INVALID);
            reference.outcome = unresolved(INVALID);
            continue;
        };
        let key = (reference.path.clone(), (reference.start, reference.end));
        let outcome = match directory.find(&reference.path, &parsed) {
            Found::Outside => {
                count(report, OUTSIDE_PROJECT);
                unresolved(OUTSIDE_PROJECT)
            }
            Found::Documents(targets) => {
                let symbols: BTreeSet<SymbolId> = match targets.as_slice() {
                    [target] => {
                        let target = &infos[*target];
                        if let Some(line) = parsed.line {
                            target_at_line(target, line)
                        } else if let Some(anchor) = &parsed.anchor {
                            anchor_target(target, anchor, parsed.wiki)
                        } else {
                            module_symbol(target)
                        }
                        .into_iter()
                        .collect()
                    }
                    many => many
                        .iter()
                        .filter_map(|i| module_symbol(&infos[*i]))
                        .collect(),
                };
                let names = symbols.iter().map(|s| s.as_str().to_owned()).collect();
                match (symbols.first(), Candidates::new(names)) {
                    (None, _) => {
                        count(report, MISSING);
                        unresolved(MISSING)
                    }
                    (Some(_), Ok(candidates)) => {
                        settle(report);
                        report.references_ambiguous += 1;
                        ReferenceOutcome::Ambiguous {
                            candidates,
                            kind: scippy_model::AmbiguityKind::Competing,
                            unordered: false,
                        }
                    }
                    (Some(symbol), Err(_)) => {
                        settle(report);
                        report.references_resolved += 1;
                        report.occurrences += 1;
                        occurrences
                            .entry(reference.path.clone())
                            .or_default()
                            .push(Occurrence {
                                start_byte: reference.start,
                                end_byte: reference.end,
                                symbol: symbol.clone(),
                                role: if embeds.contains(&key) {
                                    Role::ReadAccess
                                } else {
                                    Role::Reference
                                },
                            });
                        ReferenceOutcome::Resolved {
                            target: symbol.as_str().to_owned(),
                            limit: None,
                        }
                    }
                }
            }
        };
        let state = match &outcome {
            ReferenceOutcome::Resolved { .. } => "resolved",
            ReferenceOutcome::Ambiguous { .. } => "ambiguous",
            _ => "missing",
        };
        let anchor_state = if parsed.anchor.is_some() || parsed.line.is_some() {
            state
        } else {
            "none"
        };
        link_states.insert(key, (state, anchor_state));
        reference.outcome = outcome;
    }
    for edge in &mut capture.edges {
        for span in [edge.span, edge.reference_span.unwrap_or(edge.span)] {
            if let Some((state, anchor)) = link_states.get(&(edge.path.clone(), span)) {
                edge.state = Some((*state).to_owned());
                edge.anchor_state = Some((*anchor).to_owned());
                break;
            }
        }
    }
    occurrences
}

/// Take a pending link out of the unresolved references of the report.
fn settle(report: &mut IndexReport) {
    report.references_unresolved = report.references_unresolved.saturating_sub(1);
    if let Some(n) = report.unresolved_reasons.get_mut(PENDING) {
        *n -= 1;
        if *n == 0 {
            report.unresolved_reasons.remove(PENDING);
        }
    }
}

/// Count a pending link as unresolved for `reason`.
fn count(report: &mut IndexReport, reason: &'static str) {
    settle(report);
    report.references_unresolved += 1;
    *report.unresolved_reasons.entry(reason).or_default() += 1;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(from: &str, link: &str) -> Vec<&'static str> {
        let paths = [
            "Home.md",
            "README.md",
            "a/Note.md",
            "a/x.md",
            "b/Note.md",
            "b/x.md",
            "b/y.md",
            "src/app.py",
        ];
        let aliases = [vec![], vec![], vec!["Start".to_owned()]];
        let directory = Directory::new(
            Path::new("/work/vault"),
            paths
                .iter()
                .enumerate()
                .map(|(i, p)| (*p, aliases.get(i).map_or(&[][..], |a| a.as_slice()))),
        );
        match directory.find(from, &parse_link(link).unwrap()) {
            Found::Outside => vec!["outside"],
            Found::Documents(found) => found.into_iter().map(|i| paths[i]).collect(),
        }
    }

    #[test]
    fn a_markdown_link_is_a_path_and_never_a_name() {
        assert_eq!(find("a/x.md", "[l](Note.md)"), ["a/Note.md"]);
        assert_eq!(find("a/x.md", "[l](../b/y.md)"), ["b/y.md"]);
        // From the root, when nothing lies next to the note.
        assert_eq!(find("a/x.md", "[l](b/y.md)"), ["b/y.md"]);
        assert_eq!(find("a/x.md", "[l](/b/y.md)"), ["b/y.md"]);
        assert_eq!(find("a/x.md", "[l](y.md)"), [""; 0]);
        assert_eq!(find("a/x.md", "[l](gone/README.md)"), [""; 0]);
        assert_eq!(find("a/x.md", "[l (see b)](x.md \"title\")"), ["a/x.md"]);
        assert_eq!(find("a/x.md", "[l](<Note.md>)"), ["a/Note.md"]);
    }

    #[test]
    fn a_path_that_leaves_the_project_is_outside() {
        assert_eq!(find("a/x.md", "[l](../../README.md)"), ["outside"]);
        assert_eq!(find("a/x.md", "[l](/etc/README.md)"), ["outside"]);
        assert_eq!(find("a/x.md", "[l](/work/vault2/README.md)"), ["outside"]);
        assert_eq!(find("a/x.md", "[[../../README]]"), ["outside"]);
        // It can come back in.
        assert_eq!(find("a/x.md", "[l](../../vault/README.md)"), ["README.md"]);
        assert_eq!(
            find("a/x.md", "[l](/work/vault/src/app.py#L3)"),
            ["src/app.py"]
        );
    }

    #[test]
    fn a_wikilink_also_searches_by_name() {
        assert_eq!(find("a/x.md", "[[Home]]"), ["Home.md"]);
        assert_eq!(find("a/x.md", "[[y]]"), ["b/y.md"]);
        assert_eq!(find("a/x.md", "[[start]]"), ["a/Note.md"]);
        assert_eq!(find("Home.md", "[[Note]]"), ["a/Note.md", "b/Note.md"]);
        assert_eq!(find("Home.md", "[[b/Note]]"), ["b/Note.md"]);
        // A file next to the note, when the link has the extension.
        assert_eq!(find("a/x.md", "[[Note.md]]"), ["a/Note.md"]);
        // A note that moved, and a folder that fits no note of a common name.
        assert_eq!(find("Home.md", "[[old/y]]"), ["b/y.md"]);
        assert_eq!(find("Home.md", "[[old/b/Note.md]]"), ["b/Note.md"]);
        assert_eq!(find("Home.md", "[[old/Note]]"), [""; 0]);
        assert_eq!(find("Home.md", "[[old/Start]]"), ["a/Note.md"]);
    }
}
