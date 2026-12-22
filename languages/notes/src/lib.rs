//! The Notes pack, tier 1: Markdown files, headings and blocks, front-matter aliases/tags and
//! links to notes or code. The data folder is `packs/notes`; a hand-written producer extracts
//! file facts because Markdown link spans are simpler to read reliably than grammar nodes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use scippy_core::{
    DeclKind, Descriptor, Engine, ExternalIdentity, Identity, IdentityFamily, InputLoss,
    LanguagePack, Manifest, NativeAnalysis, NativeDeclaration, NativeDocument, NativeInput,
    NativeLink, NativeOutput, NativeReference, NativeSource, OutlineKind, OutlineRecord, Package,
    PrepareError, PreparedPack, ProjectModel, ProjectRelativePath, Reach, ReferenceKind,
    ReferenceRole, RootMode, Scope, SymbolKind, VirtualSymbol, WalkRules,
};
use scippy_model::SourceAnchor;

pub struct NotesPack;

#[derive(Default, Clone)]
struct Ignores {
    patterns: Vec<String>,
}

impl Ignores {
    fn hidden(&self, path: &str) -> bool {
        self.patterns.iter().any(|pattern| {
            let pattern = pattern.trim();
            if pattern.is_empty() || pattern.starts_with('#') || pattern.starts_with('!') {
                return false;
            }
            let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
            if let Some(dir) = pattern.strip_suffix('/') {
                return path.split('/').next() == Some(dir) || path.starts_with(&format!("{dir}/"));
            }
            if let Some(prefix) = pattern.strip_suffix('*') {
                return path.starts_with(prefix)
                    || path
                        .rsplit('/')
                        .next()
                        .is_some_and(|n| n.starts_with(prefix));
            }
            path == pattern
                || path.ends_with(&format!("/{pattern}"))
                || path.rsplit('/').next() == Some(pattern)
        })
    }
}

struct PreparedNotes {
    root: PathBuf,
    ignores: Ignores,
}

impl LanguagePack for NotesPack {
    fn id(&self) -> &'static str {
        "notes"
    }
    fn identity_family(&self) -> IdentityFamily {
        IdentityFamily::Notes
    }
    fn scip_language(&self) -> &'static str {
        "Markdown"
    }
    fn accepts(&self, path: &Path) -> bool {
        path.extension().is_some_and(|e| e == "md")
    }
    fn engine(&self) -> Option<Engine<'_>> {
        Some(Engine::Native(self))
    }
    fn prepare(&self, root: &Path, _: RootMode) -> Result<Box<dyn PreparedPack>, PrepareError> {
        let mut patterns = Vec::new();
        for name in [".gitignore", ".ignore", ".lociignore"] {
            if let Ok(text) = std::fs::read_to_string(root.join(name)) {
                patterns.extend(text.lines().map(str::to_owned));
            }
        }
        Ok(Box::new(Prepared(
            NotesPack,
            PreparedNotes {
                root: root.to_path_buf(),
                ignores: Ignores { patterns },
            },
        )))
    }
}

impl NativeAnalysis for NotesPack {
    fn default_package(&self) -> Package {
        Package {
            manager: "notes".into(),
            name: "workspace".into(),
            version: String::new(),
        }
    }
    fn project_model(
        &self,
        _: &Path,
        _: &[ProjectRelativePath],
        _: &[Manifest],
    ) -> Box<dyn ProjectModel> {
        Box::new(NotesModel)
    }
}

struct NotesModel;

fn note_parts(path: &ProjectRelativePath) -> Vec<Descriptor> {
    // Only the extension of the file goes: `x.md` and `x.md.md` are two notes.
    let path = path.as_str();
    path.strip_suffix(".md")
        .unwrap_or(path)
        .split('/')
        .map(|part| Descriptor::Namespace(clean_name(part)))
        .collect()
}

fn clean_name(name: &str) -> String {
    name.replace(['/', '\\', '\n', '\r', '\t'], "_")
}

fn note_kind(kind: DeclKind) -> SymbolKind {
    match kind {
        DeclKind::Module => SymbolKind::Module,
        DeclKind::Class | DeclKind::Interface => SymbolKind::Class,
        DeclKind::Function => SymbolKind::Function,
        DeclKind::Parameter => SymbolKind::Parameter,
        DeclKind::Section => SymbolKind::Namespace,
        DeclKind::Anchor => SymbolKind::Variable,
        DeclKind::Alias => SymbolKind::Variable,
        _ => SymbolKind::Variable,
    }
}

impl ProjectModel for NotesModel {
    fn module_identity(&self, path: &ProjectRelativePath) -> Option<Identity> {
        let mut descriptors = vec![Descriptor::Namespace("notes".into())];
        descriptors.extend(note_parts(path));
        Some(Identity {
            reach: Reach::Global,
            descriptors,
            kind: SymbolKind::Module,
            display_name: path.as_str().to_owned(),
        })
    }
    fn identity(
        &self,
        path: &ProjectRelativePath,
        scopes: &[Scope],
        declaration: &Scope,
        _: &[Scope],
    ) -> Identity {
        let mut descriptors = vec![Descriptor::Namespace("notes".into())];
        descriptors.extend(note_parts(path));
        for s in scopes {
            descriptors.push(Descriptor::Term(clean_name(&s.name)));
        }
        let local = declaration.kind == DeclKind::Alias;
        descriptors.push(match declaration.kind {
            DeclKind::Section => Descriptor::Namespace(clean_name(&declaration.name)),
            DeclKind::Alias => Descriptor::Term(clean_name(&declaration.name)),
            _ => Descriptor::Term(clean_name(&declaration.name)),
        });
        Identity {
            reach: if local {
                Reach::Document
            } else {
                Reach::Global
            },
            descriptors,
            kind: note_kind(declaration.kind),
            display_name: declaration.name.clone(),
        }
    }
    fn reads_siblings(&self) -> bool {
        false
    }
}

struct Prepared(NotesPack, PreparedNotes);

impl PreparedPack for Prepared {
    fn walk_rules(&self) -> WalkRules {
        let ignores = self.1.ignores.clone();
        WalkRules {
            enter_ignored: None,
            hidden: Some(Box::new(move |path| ignores.hidden(path))),
        }
    }
    fn analyze(&self, input: &NativeInput) -> NativeOutput {
        analyze_notes(&self.1, input)
    }
}

fn line_starts(text: &str) -> Vec<u32> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(i, _)| i as u32 + 1));
    starts
}

fn span_of_line(starts: &[u32], text: &str, line: usize) -> (u32, u32) {
    let start = starts[line];
    let end = starts.get(line + 1).copied().unwrap_or(text.len() as u32);
    (start, end)
}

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
        } else if c == ' ' || c == '-' || c == '_' {
            dash = true;
        }
    }
    out
}

#[derive(Default)]
struct Front {
    id: Option<String>,
    aliases: Vec<String>,
    tags: Vec<String>,
    end_line: usize,
}

fn unquote(text: &str) -> String {
    let t = text.trim();
    t.trim_matches(|c| c == '"' || c == '\'').to_owned()
}

fn parse_list(text: &str) -> Vec<String> {
    let t = text.trim();
    if t.starts_with('[') && t.ends_with(']') {
        t[1..t.len() - 1]
            .split(',')
            .map(unquote)
            .filter(|s| !s.is_empty())
            .collect()
    } else if !t.is_empty() {
        vec![unquote(t)]
    } else {
        Vec::new()
    }
}

impl Front {
    /// The first line of the text below the front matter, from 0.
    fn body_line(&self) -> usize {
        if self.end_line == 0 {
            0
        } else {
            self.end_line + 1
        }
    }
}

fn front_matter(text: &str) -> Front {
    let lines: Vec<&str> = text.lines().collect();
    if lines.first().map(|l| l.trim()) != Some("---") {
        return Front::default();
    }
    let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---") else {
        return Front::default();
    };
    let end_line = end + 1;
    let mut front = Front {
        end_line,
        ..Front::default()
    };
    let mut key = String::new();
    let mut in_loci = false;
    for line in lines.iter().take(end_line + 1).skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- ") {
            match key.as_str() {
                "aliases" | "alias" => front.aliases.push(unquote(rest)),
                "tags" | "tag" => front.tags.push(unquote(rest)),
                _ if in_loci && key == "id" => front.id = Some(unquote(rest)),
                _ => {}
            }
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if k == "loci" {
                in_loci = true;
                key.clear();
                continue;
            }
            key = k.to_owned();
            if in_loci {
                if k == "id" {
                    front.id = Some(unquote(v));
                }
                continue;
            }
            match k {
                "id" => {
                    if !v.is_empty() {
                        front.id = Some(unquote(v));
                    }
                }
                "loci.id" => front.id = Some(unquote(v)),
                "aliases" | "alias" => front.aliases.extend(parse_list(v)),
                "tags" | "tag" => front.tags.extend(parse_list(v)),
                _ => {}
            }
        }
    }
    // `loci: { id: "x" }` on one line.
    if front.id.is_none() {
        for line in lines.iter().take(end_line + 1).skip(1) {
            if let Some((k, v)) = line.trim().split_once(':')
                && k.trim() == "loci"
            {
                let v = v.trim().trim_start_matches('{').trim_end_matches('}');
                if let Some((k2, v2)) = v.split_once(':')
                    && k2.trim() == "id"
                {
                    front.id = Some(unquote(v2));
                }
            }
        }
    }
    front
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct LinkSpan {
    span: (u32, u32),
    target_span: (u32, u32),
    anchor_span: Option<(u32, u32)>,
    embed: bool,
    kind: &'static str,
}

fn code_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut fence: Option<(usize, usize)> = None; // (start, marker length)
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let marker = if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            Some(3)
        } else {
            None
        };
        match (&mut fence, marker) {
            (None, Some(n)) => fence = Some((offset + (line.len() - trimmed.len()), n)),
            (Some((start, _)), Some(_)) => {
                ranges.push((*start, offset + line.len()));
                fence = None;
            }
            _ => {}
        }
        offset += line.len();
    }
    if let Some((start, _)) = fence {
        ranges.push((start, text.len()));
    }
    // Inline code spans on lines outside fenced blocks.
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'`'
            && !ranges.iter().any(|r| r.0 <= i && i < r.1)
            && let Some(end) = text[i + 1..].find('`')
        {
            let end = i + 1 + end + 1;
            ranges.push((i, end));
            i = end;
            continue;
        }
        i += 1;
    }
    ranges
}

fn find_links(text: &str) -> Vec<LinkSpan> {
    let bytes = text.as_bytes();
    let code = code_ranges(text);
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some((_, end)) = code.iter().find(|(start, end)| *start <= i && i < *end) {
            i = *end;
            continue;
        }
        if bytes.get(i) == Some(&b'!')
            && bytes.get(i + 1) == Some(&b'[')
            && let Some(link) = parse_wiki(text, i + 1, true)
        {
            out.push(link);
            i = out.last().unwrap().span.1 as usize;
            continue;
        }
        if bytes[i] == b'[' {
            if let Some(link) = parse_wiki(text, i, false) {
                out.push(link);
                i = out.last().unwrap().span.1 as usize;
                continue;
            }
            if let Some((link, end)) = parse_md_link(text, i, false) {
                out.push(link);
                i = end;
                continue;
            }
        }
        if bytes[i] == b'!'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'['
            && let Some((link, end)) = parse_md_link(text, i + 1, true)
        {
            let mut link = link;
            link.span.0 = i as u32;
            link.embed = true;
            out.push(link);
            i = end;
            continue;
        }
        i += 1;
    }
    out
}

fn parse_wiki(text: &str, start: usize, embed: bool) -> Option<LinkSpan> {
    let rest = text.get(start..)?;
    if !rest.starts_with("[[") {
        return None;
    }
    let close = rest[2..].find("]]")? + start + 4;
    let inner_start = start + 2;
    let inner_empty = text[inner_start..close - 2].trim();
    if inner_empty.starts_with('@') {
        return None;
    }
    let inner = &text[inner_start..close - 2];
    let target_part = inner.split('|').next().unwrap_or(inner);
    let target_trim = target_part.trim_start();
    let leading = target_part.len() - target_trim.len();
    let hash = target_trim.find('#');
    let (target, anchor) = match hash {
        Some(at) => (&target_trim[..at], Some(&target_trim[at + 1..])),
        None => (target_trim, None),
    };
    let target_start = (inner_start + leading) as u32;
    let target_end = target_start + target.len() as u32;
    let anchor_span = anchor.map(|a| {
        let astart = target_end + 1;
        (astart, astart + a.len() as u32)
    });
    let whole_start = if embed { start - 1 } else { start } as u32;
    Some(LinkSpan {
        span: (whole_start, close as u32),
        target_span: (target_start, target_end),
        anchor_span,
        embed,
        kind: "wikilink",
    })
}

fn parse_md_link(text: &str, start: usize, embed: bool) -> Option<(LinkSpan, usize)> {
    let rest = text.get(start..)?;
    if !rest.starts_with('[') {
        return None;
    }
    let close = rest.find(']')?;
    if text.as_bytes().get(start + close + 1) != Some(&b'(') {
        return None;
    }
    let dest_start = start + close + 2;
    let dest_rest = text.get(dest_start..)?;
    let dest_close = dest_rest.find(')')?;
    let dest = &dest_rest[..dest_close];
    if dest.starts_with("http://") || dest.starts_with("https://") || dest.starts_with("mailto:") {
        return None;
    }
    let mut target = dest.trim();
    if target.starts_with('<') && target.ends_with('>') {
        target = &target[1..target.len() - 1];
    }
    let target_offset = dest.find(target).unwrap_or(0);
    let target_start = (dest_start + target_offset) as u32;
    let target_end = target_start + target.len() as u32;
    let anchor_span = target.find('#').map(|at| {
        let s = target_start + at as u32 + 1;
        (s, target_end)
    });
    let whole_start = if embed { start - 1 } else { start } as u32;
    let end = dest_start + dest_close + 1;
    Some((
        LinkSpan {
            span: (whole_start, end as u32),
            target_span: (target_start, target_end),
            anchor_span,
            embed,
            kind: "markdown",
        },
        end,
    ))
}

fn analyze_notes(prepared: &PreparedNotes, input: &NativeInput) -> NativeOutput {
    let mut output = NativeOutput::default();
    for source in input.sources {
        let text = source.text.as_ref();
        let starts = line_starts(text);
        let front = front_matter(text);
        let lines: Vec<&str> = text.lines().collect();
        let mut declarations = Vec::new();
        let mut headings: Vec<(usize, String, u8)> = Vec::new();
        for (i, line) in lines.iter().enumerate().skip(front.body_line()) {
            let trimmed = line.trim_start();
            let hashes = trimmed.chars().take_while(|c| *c == '#').count();
            if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
                let heading = trimmed[hashes + 1..].trim_end_matches('#').trim();
                if !heading.is_empty() {
                    headings.push((i, heading.to_owned(), hashes as u8));
                }
            }
        }
        // Heading declarations with extents to the next same-or-higher heading.
        let mut seen: BTreeMap<String, u32> = BTreeMap::new();
        for (idx, (line, heading, level)) in headings.iter().enumerate() {
            let next_line = headings[idx + 1..]
                .iter()
                .find(|(_, _, l)| l <= level)
                .map(|(l, _, _)| *l)
                .unwrap_or(lines.len());
            let (start, _) = span_of_line(&starts, text, *line);
            let end = starts.get(next_line).copied().unwrap_or(text.len() as u32);
            let ordinal = *seen
                .entry(format!("{}:{}", slug(heading), level))
                .and_modify(|n| *n += 1)
                .or_insert(0);
            let unique = if ordinal == 0 {
                heading.clone()
            } else {
                format!("{heading} ({})", ordinal + 1)
            };
            let ancestors: Vec<String> = headings[..idx]
                .iter()
                .rev()
                .take_while(|(_, _, l)| *l < *level)
                // take_while from reverse stops at first lower; collect all enclosing by stack below
                .map(|(_, h, _)| h.clone())
                .collect();
            let mut ancestors = ancestors;
            ancestors.reverse();
            let (name_start, name_end) = {
                let line_start = starts[*line];
                let line_text = lines[*line];
                let at = line_text.find(heading.as_str()).unwrap_or(0) as u32;
                (line_start + at, line_start + at + heading.len() as u32)
            };
            declarations.push(NativeDeclaration {
                span: (name_start, name_end),
                name: unique,
                kind: DeclKind::Section,
                of_module: false,
                whole: Some((start, end)),
                outline: Some(OutlineRecord {
                    kind: OutlineKind::Section,
                    external_id: None,
                    level: Some(*level),
                    ancestors,
                    text: Some(heading.clone()),
                    ordinal: Some(ordinal),
                    section_digest: None,
                    section_tokens: None,
                    block_id: None,
                }),
                extent: Some((start, end)),
                body: Some((name_end, end)),
                digests: None,
            });
        }
        // Block anchors: a line ending with ^id.
        for (i, line) in lines.iter().enumerate().skip(front.body_line()) {
            if let Some(at) = line.rfind('^') {
                let id = line[at + 1..].trim();
                if !id.is_empty()
                    && id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                {
                    let line_start = starts[i];
                    let start = line_start + at as u32;
                    let end = start + 1 + id.len() as u32;
                    declarations.push(NativeDeclaration {
                        span: (start, end),
                        name: format!("block:{id}"),
                        kind: DeclKind::Anchor,
                        of_module: false,
                        whole: Some((start, end)),
                        outline: Some(OutlineRecord {
                            kind: OutlineKind::Block,
                            block_id: Some(id.to_owned()),
                            ..OutlineRecord::default()
                        }),
                        extent: Some((start, end)),
                        body: None,
                        digests: None,
                    });
                }
            }
        }
        // Front-matter aliases as declarations.
        if let Some(block_start) = text.find("---") {
            for alias in &front.aliases {
                declarations.push(NativeDeclaration {
                    span: (block_start as u32, block_start as u32),
                    name: alias.clone(),
                    kind: DeclKind::Alias,
                    of_module: false,
                    whole: None,
                    outline: None,
                    extent: None,
                    body: None,
                    digests: None,
                });
            }
        }
        let links = find_links(text);
        let mut references = Vec::new();
        let mut native_links = Vec::new();
        // Front-matter tags are open symbols: each tag occurrence refers to a virtual symbol.
        for tag in &front.tags {
            if let Some(at) = text
                .get(
                    ..starts
                        .get(front.body_line())
                        .copied()
                        .unwrap_or(text.len() as u32) as usize,
                )
                .and_then(|head| head.find(tag.as_str()))
            {
                let start = at as u32;
                let end = start + tag.len() as u32;
                references.push(NativeReference {
                    span: (start, end),
                    role: ReferenceRole::Reference,
                    targets: vec![scippy_core::NativeTarget::Virtual(format!("tag:{tag}"))],
                    reason: None,
                    kind: Some(ReferenceKind::Plain),
                    supertype: None,
                });
            }
        }
        for link in &links {
            let role = if link.embed {
                ReferenceRole::Read
            } else {
                ReferenceRole::Reference
            };
            references.push(NativeReference {
                span: link.span,
                role,
                targets: Vec::new(),
                reason: Some("note-link"),
                kind: Some(ReferenceKind::Plain),
                supertype: None,
            });
            let label = text
                .get(link.span.0 as usize..link.span.1 as usize)
                .map(str::to_owned);
            native_links.push(NativeLink {
                path: source.path.clone(),
                embed: link.embed,
                kind: link.kind.to_owned(),
                span: link.span,
                reference_span: Some(link.span),
                anchor_span: None,
                label,
                state: "missing",
                anchor_state: if link.anchor_span.is_some() {
                    "missing"
                } else {
                    "none"
                },
            });
        }
        // Inline absolute code path+line references not inside a link.
        let mut scanned = Vec::new();
        for token_start in text.char_indices().filter_map(|(i, c)| {
            if c == '/' && (i == 0 || !text.as_bytes()[i - 1].is_ascii_alphanumeric()) {
                Some(i)
            } else {
                None
            }
        }) {
            let rest = &text[token_start..];
            let end_rel = rest
                .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '>' | '"'))
                .unwrap_or(rest.len());
            let token = &rest[..end_rel];
            let has_line = token.contains(":")
                && token
                    .rsplit_once(':')
                    .is_some_and(|(_, n)| n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty())
                || token.contains("#L")
                    && token.rsplit_once("#L").is_some_and(|(_, n)| {
                        n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty()
                    });
            if !has_line || !(token.contains(".py") || token.contains(".rs")) {
                continue;
            }
            let span = (token_start as u32, (token_start + token.len()) as u32);
            if links
                .iter()
                .any(|l| l.span.0 <= span.0 && span.1 <= l.span.1)
                || scanned
                    .iter()
                    .any(|s: &(u32, u32)| s.0 <= span.0 && span.1 <= s.1)
            {
                continue;
            }
            scanned.push(span);
            references.push(NativeReference {
                span,
                role: ReferenceRole::Reference,
                targets: Vec::new(),
                reason: Some("note-link"),
                kind: Some(ReferenceKind::Plain),
                supertype: None,
            });
            native_links.push(NativeLink {
                path: source.path.clone(),
                embed: false,
                kind: "code-path".to_owned(),
                span,
                reference_span: Some(span),
                anchor_span: None,
                label: None,
                state: "missing",
                anchor_state: "none",
            });
        }
        let document = NativeDocument {
            path: source.path.clone(),
            stub: false,
            module: true,
            outline: Some(OutlineRecord {
                kind: OutlineKind::Document,
                external_id: front.id.clone(),
                ..OutlineRecord::default()
            }),
            declarations,
            scopes: Vec::new(),
            references,
        };
        output.documents.push(document);
        output.links.extend(native_links);
        for tag in front.tags {
            output.virtual_symbols.push(VirtualSymbol {
                key: format!("tag:{tag}"),
                identity: ExternalIdentity {
                    package: Package {
                        manager: "notes".into(),
                        name: "workspace".into(),
                        version: String::new(),
                    },
                    descriptors: vec![
                        Descriptor::Namespace("tags".into()),
                        Descriptor::Term(tag.clone()),
                    ],
                    kind: SymbolKind::Variable,
                    display_name: tag,
                },
            });
        }
    }
    let _ = &prepared.root;
    output
}

// Keep unused imports quiet when the pack is built alone.
#[allow(dead_code)]
fn _types(_: InputLoss, _: NativeSource, _: SourceAnchor) {}
