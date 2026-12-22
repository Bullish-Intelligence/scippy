//! The shared resolver pass for links between packs.
//!
//! A payload of a link (a Markdown link or wikilink) is parsed by the referring pack into a
//! reference fact whose target is not known in that pack alone. Once every pack has built its
//! documents, this pass resolves the target against the whole inventory: a file path (relative
//! or absolute), a heading slug or block id, or a code line mapped to the declaration site at
//! that line. The pass reads file facts, never syntax of one language only.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use scippy_model::{
    AnalysisSite, Candidates, DeclKind, LineIndex, ReferenceOutcome, SymbolId, SymbolKind,
};

use crate::snapshot::Capture;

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

#[derive(Debug)]
struct ParsedLink {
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
            target: target.to_owned(),
            anchor,
            line: None,
        });
    }
    // Markdown link: [label](dest) or ![alt](dest), optionally preceded by text.
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close <= open {
        return None;
    }
    let mut dest = text[open + 1..close].trim();
    if dest.starts_with('<') && dest.ends_with('>') {
        dest = &dest[1..dest.len() - 1];
    }
    if dest.starts_with("http://") || dest.starts_with("https://") || dest.starts_with("mailto:") {
        return None;
    }
    let dest = dest.split_whitespace().next().unwrap_or(dest);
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

fn target_at_line(doc: &DocInfo<'_>, line: u32) -> Option<SymbolId> {
    let mut hits: Vec<(u32, &AnalysisSite)> = doc
        .sites
        .iter()
        .filter(|site| site.kind != DeclKind::Module)
        .filter_map(|site| {
            let (start, end) = site_span_lines(&doc.lines, site);
            (start <= line && line <= end).then_some((end - start, site))
        })
        .collect();
    hits.sort_by_key(|(len, site)| (*len, site.anchor.0, site.anchor.1));
    hits.first().map(|(_, site)| site.symbol.clone())
}

fn heading_target(doc: &DocInfo<'_>, anchor: &str) -> Option<SymbolId> {
    let want = anchor.trim().trim_start_matches('^');
    let block = want.starts_with('^') || anchor.starts_with('^');
    let block_id = anchor.trim_start_matches('^');
    let slug_want = slug(anchor.trim_start_matches('#'));
    for symbol in doc.symbols {
        let Some(outline) = symbol.decl.as_ref().and_then(|d| d.outline.as_ref()) else {
            continue;
        };
        if block {
            if outline.block_id.as_deref() == Some(block_id) {
                return Some(symbol.symbol.clone());
            }
        } else if let Some(text) = &outline.text
            && slug(text) == slug_want
        {
            return Some(symbol.symbol.clone());
        }
    }
    for site in doc.sites {
        if block && (site.name == block_id || site.name == format!("block:{block_id}")) {
            return Some(site.symbol.clone());
        }
        if !block && (slug(&site.name) == slug_want) {
            return Some(site.symbol.clone());
        }
    }
    None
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

fn find_documents<'a>(
    all: &'a [DocInfo<'a>],
    from: &str,
    target: &str,
    root: &Path,
) -> Vec<&'a DocInfo<'a>> {
    if target.is_empty() {
        return all.iter().filter(|d| d.path == from).collect();
    }
    let absolute = Path::new(target);
    let mut candidates: Vec<String> = Vec::new();
    if absolute.is_absolute() {
        let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let root_text = canonical_root.to_string_lossy().replace('\\', "/");
        let target_text = target.replace('\\', "/");
        if let Some(rel) = target_text.strip_prefix(&format!("{root_text}/")) {
            candidates.push(rel.to_owned());
        }
        // Match the suffix of any project path after the root.
        let clean = normalize(absolute);
        if let Some((_, rest)) = clean.split_once("/") {
            let _ = rest;
        }
        let mut trimmed = target_text.trim_start_matches('/').to_owned();
        if trimmed.starts_with(root_text.trim_start_matches('/')) {
            trimmed = trimmed[root_text.trim_start_matches('/').len()..]
                .trim_start_matches('/')
                .to_owned();
        }
        candidates.push(trimmed);
    } else {
        let dir = Path::new(from).parent().unwrap_or_else(|| Path::new(""));
        candidates.push(normalize(&dir.join(target)));
    }
    let raw = target.trim_start_matches("./").replace('\\', "/");
    candidates.push(raw.clone());
    if !raw.ends_with(".md") {
        candidates.push(format!("{raw}.md"));
    }
    let mut hits: Vec<&'a DocInfo<'a>> = Vec::new();
    for candidate in &candidates {
        for doc in all {
            if doc.path == candidate {
                hits.push(doc);
            }
        }
    }
    if hits.is_empty() {
        let tail = raw.rsplit('/').next().unwrap_or(&raw);
        let tail_md = if tail.ends_with(".md") {
            tail.to_owned()
        } else {
            format!("{tail}.md")
        };
        for doc in all {
            if doc.path == tail
                || doc.path == tail_md
                || doc.path.ends_with(&format!("/{tail_md}"))
                || doc
                    .aliases
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(tail.trim_end_matches(".md")))
            {
                hits.push(doc);
            }
        }
    }
    hits.sort_by(|a, b| a.path.cmp(b.path));
    hits.dedup_by(|a, b| a.path == b.path);
    hits
}

/// Resolve the references whose pack marked them as cross-pack links.
pub(crate) fn resolve(documents: &[crate::emit::Document], capture: &mut Capture, root: &Path) {
    if documents.is_empty() || capture.references.is_empty() {
        return;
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
        })
        .collect();
    let by_path: BTreeMap<&str, &DocInfo<'_>> = infos.iter().map(|d| (d.path, d)).collect();
    type LinkState = (&'static str, &'static str);
    let mut link_states: BTreeMap<(String, (u32, u32)), LinkState> = BTreeMap::new();
    for reference in &mut capture.references {
        if !matches!(&reference.outcome, ReferenceOutcome::Unresolved { reason } if reason == "note-link")
        {
            continue;
        }
        let Some(doc) = by_path.get(reference.path.as_str()) else {
            continue;
        };
        let Some(slice) = doc
            .source
            .get(reference.start as usize..reference.end as usize)
        else {
            continue;
        };
        let Some(parsed) = parse_link(slice) else {
            reference.outcome = ReferenceOutcome::Unresolved {
                reason: "note-link-invalid".into(),
            };
            continue;
        };
        let targets = find_documents(&infos, &reference.path, &parsed.target, root);
        let outcome = match targets.as_slice() {
            [] => ReferenceOutcome::Unresolved {
                reason: "missing-target".into(),
            },
            [target_doc] => {
                let symbol = if let Some(line) = parsed.line {
                    target_at_line(target_doc, line)
                } else if let Some(anchor) = &parsed.anchor {
                    heading_target(target_doc, anchor)
                } else {
                    module_symbol(target_doc)
                };
                match symbol {
                    Some(symbol) => ReferenceOutcome::Resolved {
                        target: symbol.as_str().to_owned(),
                        limit: None,
                    },
                    None => ReferenceOutcome::Unresolved {
                        reason: "missing-target".into(),
                    },
                }
            }
            many => {
                let mut candidates: Vec<String> = many
                    .iter()
                    .filter_map(|d| module_symbol(d).map(|s| s.as_str().to_owned()))
                    .collect();
                candidates.sort();
                candidates.dedup();
                match Candidates::new(candidates) {
                    Ok(candidates) => ReferenceOutcome::Ambiguous {
                        candidates,
                        kind: scippy_model::AmbiguityKind::Competing,
                        unordered: false,
                    },
                    Err(_) => ReferenceOutcome::Unresolved {
                        reason: "missing-target".into(),
                    },
                }
            }
        };
        let state = match &outcome {
            ReferenceOutcome::Resolved { .. } => "resolved",
            ReferenceOutcome::Ambiguous { .. } => "ambiguous",
            _ => "missing",
        };
        link_states.insert(
            (reference.path.clone(), (reference.start, reference.end)),
            (
                state,
                if parsed.anchor.is_some() || parsed.line.is_some() {
                    state
                } else {
                    "none"
                },
            ),
        );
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
}
