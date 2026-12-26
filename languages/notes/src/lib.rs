//! The Notes pack, tier 1: Markdown files, headings and blocks, front-matter aliases/tags and
//! links to notes or code. The data folder is `packs/notes`; a hand-written producer extracts
//! file facts because Markdown link spans are simpler to read reliably than grammar nodes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use scippy_core::{
    DeclKind, Descriptor, Engine, ExternalIdentity, Identity, IdentityFamily, InputLimits,
    InputLoss, LanguagePack, MENTION_KIND, Manifest, NOTE_LINK, NOTE_MENTION, NativeAnalysis,
    NativeDeclaration, NativeDocument, NativeInput, NativeLink, NativeOutput, NativeReference,
    NativeSource, OutlineKind, OutlineRecord, Package, PrepareError, PreparedPack, ProjectModel,
    ProjectRelativePath, Reach, ReferenceKind, ReferenceRole, RootMode, Scope, SymbolKind,
    VirtualSymbol, WalkRules,
};
use scippy_model::{SourceAnchor, sha256_hex};

#[derive(Clone, Copy, Debug, Default)]
pub struct NotesPack {
    /// Give a digest of each section and block. With it, `scippy-store` finds a renamed heading and
    /// sees that two equal headings changed places. The `metalayer` commands do not have it yet.
    pub section_digests: bool,
}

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
            *self,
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
    /// Notes are cheap to read, and a folder of notes is often larger than a project of code.
    fn input_limits(&self) -> Option<InputLimits> {
        Some(InputLimits {
            max_total_bytes: 256 * 1024 * 1024,
            ..InputLimits::default()
        })
    }
    fn walk_rules(&self) -> WalkRules {
        let ignores = self.1.ignores.clone();
        WalkRules {
            enter_ignored: None,
            hidden: Some(Box::new(move |path| ignores.hidden(path))),
        }
    }
    fn analyze(&self, input: &NativeInput) -> NativeOutput {
        analyze_notes(&self.1, input, self.0.section_digests)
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

/// The code of a note, as byte ranges in the order of the text.
#[derive(Default)]
struct Code {
    /// Fenced and indented blocks, by whole lines.
    blocks: Vec<(usize, usize)>,
    /// Inline code.
    spans: Vec<(usize, usize)>,
}

impl Code {
    fn in_block(&self, at: usize) -> bool {
        Self::end_at(&self.blocks, at).is_some()
    }

    /// The end of the code that holds `at`.
    fn end(&self, at: usize) -> Option<usize> {
        Self::end_at(&self.blocks, at).or_else(|| Self::end_at(&self.spans, at))
    }

    fn end_at(ranges: &[(usize, usize)], at: usize) -> Option<usize> {
        let next = ranges.partition_point(|r| r.0 <= at);
        let (_, end) = ranges.get(next.checked_sub(1)?)?;
        (at < *end).then_some(*end)
    }
}

/// The text of a line below its quote marks (`>`).
fn unquoted(line: &str) -> &str {
    let mut rest = line;
    while let Some(inner) = rest.trim_start().strip_prefix('>') {
        rest = inner.strip_prefix(' ').unwrap_or(inner);
    }
    rest
}

/// The marker of a list item at the start of a line, with the space after it.
fn list_marker(line: &str) -> Option<&str> {
    let text = line.trim_start();
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let mark = match text.as_bytes().get(digits)? {
        b'-' | b'*' | b'+' if digits == 0 => 1,
        b'.' | b')' if (1..=9).contains(&digits) => digits + 1,
        _ => return None,
    };
    let rest = &text[mark..];
    (rest.trim().is_empty() || rest.starts_with([' ', '\t'])).then(|| &text[..mark])
}

fn code_ranges(text: &str, body: usize) -> Code {
    let mut code = Code::default();
    let mut fence: Option<(usize, char, usize)> = None; // (start, mark, length)
    let mut in_list = false;
    let mut after_blank = true;
    let mut in_indented = false;
    let mut paragraph = body;
    let mut offset = body;
    for line in text[body..].split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let inner = unquoted(line);
        // A fence can open on the line of a list marker.
        let item = list_marker(inner);
        let mut trimmed = inner.trim();
        if fence.is_none()
            && let Some(marker) = item
        {
            trimmed = trimmed[marker.len()..].trim();
        }
        let mark = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'));
        let length = mark.map_or(0, |m| trimmed.chars().take_while(|c| *c == m).count());
        let info = &trimmed[length..];
        if let Some((open, opener, size)) = fence {
            if mark == Some(opener) && length >= size && info.is_empty() {
                code.blocks.push((open, offset));
                fence = None;
                paragraph = offset;
            }
            continue;
        }
        if let Some(mark) = mark.filter(|m| length >= 3 && !(*m == '`' && info.contains('`'))) {
            inline_code(text, (paragraph, start), &mut code.spans);
            fence = Some((start, mark, length));
            (after_blank, in_indented) = (true, false);
            continue;
        }
        if trimmed.is_empty() && item.is_none() {
            inline_code(text, (paragraph, start), &mut code.spans);
            paragraph = offset;
            after_blank = true;
            continue;
        }
        let indented = inner.starts_with("    ") || inner.starts_with('\t');
        if item.is_some() && !(indented && !in_list) {
            in_list = true;
        } else if !inner.starts_with([' ', '\t']) && after_blank {
            in_list = false;
        }
        // Text with this indent below a list item is a part of the item.
        if indented && !in_list && (after_blank || in_indented) {
            code.blocks.push((start, offset));
            paragraph = offset;
            in_indented = true;
        } else {
            in_indented = false;
        }
        after_blank = false;
    }
    match fence {
        Some((start, ..)) => code.blocks.push((start, text.len())),
        None => inline_code(text, (paragraph, text.len()), &mut code.spans),
    }
    code
}

/// The inline code of one paragraph. A run of backticks ends at the next run of the same length,
/// and a run with no end is text.
fn inline_code(text: &str, (start, end): (usize, usize), out: &mut Vec<(usize, usize)>) {
    let bytes = &text.as_bytes()[..end];
    let run = |at: usize| bytes[at..].iter().take_while(|b| **b == b'`').count();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut i = start;
    while i < end {
        if bytes[i] == b'`' {
            let length = run(i);
            runs.push((i, length));
            i += length;
        } else {
            i += 1;
        }
    }
    // The next run of the same length, for each run.
    let mut next: Vec<Option<usize>> = vec![None; runs.len()];
    let mut later: BTreeMap<usize, usize> = BTreeMap::new();
    for (n, (_, length)) in runs.iter().enumerate().rev() {
        next[n] = later.insert(*length, n);
    }
    let mut n = 0;
    while n < runs.len() {
        let (at, length) = runs[n];
        // A backslash takes the first backtick out of the run that opens.
        let escaped = bytes[start..at]
            .iter()
            .rev()
            .take_while(|b| **b == b'\\')
            .count()
            % 2
            == 1;
        match next[n].filter(|_| !escaped) {
            Some(close) => {
                out.push((at, runs[close].0 + length));
                n = close + 1;
            }
            None => n += 1,
        }
    }
}

fn find_links(text: &str, code: &Code) -> Vec<LinkSpan> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(end) = code.end(i) {
            i = end;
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
    // The target lies on one line. The label can go on in the same paragraph.
    let paragraph = rest.split("\n\n").next().unwrap_or(rest);
    let close = paragraph[2..].find("]]")? + start + 4;
    let inner_start = start + 2;
    let inner_empty = text[inner_start..close - 2].trim();
    if inner_empty.starts_with('@') {
        return None;
    }
    let inner = &text[inner_start..close - 2];
    let target_part = inner.split('|').next().unwrap_or(inner);
    if target_part.contains('\n') {
        return None;
    }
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

/// The extensions of the source files that the other packs read.
const SOURCE_FILES: [&str; 2] = [".py", ".rs"];

/// The paths of source files in the text, with the place that follows: `a.py:12`, `a.py:12-20`,
/// `a.py#L12` or `a.py::Class.method`. A path in inline code counts, since that is the usual way
/// to write one. A path in a code block or in a link does not. The core keeps the ones that
/// exist.
fn code_mentions(text: &str, body: usize, code: &Code, links: &[LinkSpan]) -> Vec<(u32, u32)> {
    let in_path = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+' | '@');
    let mut out = Vec::new();
    let mut at = body;
    while let Some(found) = text[at..].find(in_path) {
        let start = at + found;
        let run = &text[start..];
        let run = &run[..run.find(|c| !in_path(c)).unwrap_or(run.len())];
        at = start + run.len();
        let path = run.trim_end_matches(['.', '-', '/']);
        let name = path.rsplit('/').next().unwrap_or(path);
        if !SOURCE_FILES
            .iter()
            .any(|e| name.strip_suffix(e).is_some_and(|stem| !stem.is_empty()))
        {
            continue;
        }
        // A part of a URL, of a pattern such as `test_*.py`, or of a variable such as `$ROOT/a.py`.
        let before = &text[body..start];
        let starred = before.trim_end_matches('*');
        if run.starts_with("//")
            || before.ends_with(['#', '?', '=', '%', '&', '\\', '$', '}', '>', '~'])
            || (starred.len() < before.len()
                && (path.starts_with(['/', '.']) || starred.ends_with(in_path)))
        {
            continue;
        }
        if code.in_block(start) {
            continue;
        }
        let end = start + path.len();
        let end = end
            + if path == run {
                place_length(&text[end..])
            } else {
                0
            };
        let next = links.partition_point(|l| l.span.1 as usize <= start);
        if links.get(next).is_some_and(|l| (l.span.0 as usize) < end) {
            continue;
        }
        at = at.max(end);
        out.push((start as u32, end as u32));
    }
    out
}

/// The length of the place that follows a path, or 0.
fn place_length(rest: &str) -> usize {
    let digits = |t: &str| t.bytes().take_while(u8::is_ascii_digit).count();
    if let Some(names) = rest.strip_prefix("::") {
        let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | ':');
        let names = &names[..names.find(|c| !word(c)).unwrap_or(names.len())];
        let names = names.trim_end_matches(['.', ':']);
        return if names.is_empty() { 0 } else { 2 + names.len() };
    }
    let mark = if rest.starts_with("#L") { 2 } else { 1 };
    if mark == 1 && !rest.starts_with(':') {
        return 0;
    }
    let line = digits(&rest[mark..]);
    if line == 0 {
        return 0;
    }
    let mut end = mark + line;
    let more = &rest[end..];
    let sep = ["-L", "-", ":"].into_iter().find(|s| more.starts_with(s));
    if let Some(sep) = sep {
        let n = digits(&more[sep.len()..]);
        end += if n == 0 { 0 } else { sep.len() + n };
    }
    end
}

/// The digest of the words of some lines, and their number. White space does not count.
fn words_digest(lines: &[&str]) -> (String, u32) {
    let words: Vec<&str> = lines.iter().flat_map(|l| l.split_whitespace()).collect();
    (sha256_hex(words.join(" ").as_bytes()), words.len() as u32)
}

/// The lines that a block id names: its paragraph, or the one above when the id stands alone.
fn block_above<'t>(lines: &[&'t str], line: usize, at: usize) -> Vec<&'t str> {
    let own = &lines[line][..at];
    let above = lines[..line].iter().rev().copied();
    let mut block: Vec<&str> = if own.trim().is_empty() {
        let text = above.skip_while(|l| l.trim().is_empty());
        text.take_while(|l| !l.trim().is_empty()).collect()
    } else {
        let text = above.take_while(|l| !l.trim().is_empty());
        std::iter::once(own).chain(text).collect()
    };
    block.reverse();
    block
}

fn analyze_notes(prepared: &PreparedNotes, input: &NativeInput, digests: bool) -> NativeOutput {
    let mut output = NativeOutput::default();
    for source in input.sources {
        let text = source.text.as_ref();
        let starts = line_starts(text);
        let front = front_matter(text);
        let lines: Vec<&str> = text.lines().collect();
        let body = starts
            .get(front.body_line())
            .map_or(text.len(), |at| *at as usize);
        let code = code_ranges(text, body);
        let mut declarations = Vec::new();
        let mut headings: Vec<(usize, String, u8)> = Vec::new();
        for (i, line) in lines.iter().enumerate().skip(front.body_line()) {
            // A comment of a shell script is no heading.
            if code.in_block(starts[i] as usize) {
                continue;
            }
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
        let mut names: BTreeSet<String> = BTreeSet::new();
        let mut places: BTreeMap<(Vec<String>, String), u32> = BTreeMap::new();
        // The sections that hold the current one, from the outermost.
        let mut open: Vec<(u8, String)> = Vec::new();
        for (idx, (line, heading, level)) in headings.iter().enumerate() {
            let next_line = headings[idx + 1..]
                .iter()
                .find(|(_, _, l)| l <= level)
                .map(|(l, _, _)| *l)
                .unwrap_or(lines.len());
            let (start, _) = span_of_line(&starts, text, *line);
            let end = starts.get(next_line).copied().unwrap_or(text.len() as u32);
            open.retain(|(l, _)| l < level);
            let ancestors: Vec<String> = open.iter().map(|(_, h)| h.clone()).collect();
            open.push((*level, heading.clone()));
            let place = places
                .entry((ancestors.clone(), heading.clone()))
                .or_default();
            let ordinal = *place;
            *place += 1;
            // Each section of a note has its own name, and so its own symbol.
            let mut unique = heading.clone();
            let mut n = 1;
            while !names.insert(clean_name(&unique)) {
                n += 1;
                unique = format!("{heading} ({n})");
            }
            let (name_start, name_end) = {
                let line_start = starts[*line];
                let line_text = lines[*line];
                let at = line_text.find(heading.as_str()).unwrap_or(0) as u32;
                (line_start + at, line_start + at + heading.len() as u32)
            };
            let section = digests.then(|| words_digest(&lines[*line + 1..next_line]));
            declarations.push(NativeDeclaration {
                local: None,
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
                    section_digest: section.as_ref().map(|s| s.0.clone()),
                    section_tokens: section.map(|s| s.1),
                    block_id: None,
                }),
                extent: Some((start, end)),
                body: Some((name_end, end)),
                digests: None,
            });
        }
        // Block anchors: a line ending with ^id.
        for (i, line) in lines.iter().enumerate().skip(front.body_line()) {
            if code.in_block(starts[i] as usize) {
                continue;
            }
            if let Some(at) = line.rfind('^') {
                let id = line[at + 1..].trim();
                if !id.is_empty()
                    && id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                {
                    let line_start = starts[i];
                    let block = digests.then(|| words_digest(&block_above(&lines, i, at)));
                    let start = line_start + at as u32;
                    let end = start + 1 + id.len() as u32;
                    declarations.push(NativeDeclaration {
                        local: None,
                        span: (start, end),
                        name: format!("block:{id}"),
                        kind: DeclKind::Anchor,
                        of_module: false,
                        whole: Some((start, end)),
                        outline: Some(OutlineRecord {
                            kind: OutlineKind::Block,
                            block_id: Some(id.to_owned()),
                            section_digest: block.as_ref().map(|b| b.0.clone()),
                            section_tokens: block.map(|b| b.1),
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
                    local: None,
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
        let links = find_links(text, &code);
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
                    union: false,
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
                reason: Some(NOTE_LINK),
                kind: Some(ReferenceKind::Plain),
                supertype: None,
                union: false,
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
        for span in code_mentions(text, body, &code, &links) {
            references.push(NativeReference {
                span,
                role: ReferenceRole::Reference,
                targets: Vec::new(),
                reason: Some(NOTE_MENTION),
                kind: Some(ReferenceKind::Plain),
                supertype: None,
                union: false,
            });
            native_links.push(NativeLink {
                path: source.path.clone(),
                embed: false,
                kind: MENTION_KIND.to_owned(),
                span,
                reference_span: Some(span),
                anchor_span: None,
                label: Some(text[span.0 as usize..span.1 as usize].to_owned()),
                state: "missing",
                anchor_state: "none",
            });
        }
        let document = NativeDocument {
            named_scopes: Vec::new(),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of the links that a note has.
    fn links(text: &str) -> Vec<&str> {
        find_links(text, &code_ranges(text, 0))
            .iter()
            .map(|l| &text[l.span.0 as usize..l.span.1 as usize])
            .collect()
    }

    #[test]
    fn a_link_in_a_code_block_is_code() {
        assert_eq!(links("```\n[[a]]\n```\n[[b]]\n"), ["[[b]]"]);
        assert_eq!(links("~~~md\n```\n[[a]]\n~~~\n[[b]]\n"), ["[[b]]"]);
        // A longer fence holds a shorter one, and a fence with an info text closes nothing.
        assert_eq!(
            links("````\n```\n[[a]]\n```\n[[a]]\n````\n[[b]]"),
            ["[[b]]"]
        );
        assert_eq!(links("```\n```py\n[[a]]\n```\n[[b]]"), ["[[b]]"]);
        assert_eq!(links("> ```\n> [[a]]\n> ```\n\n[[b]]"), ["[[b]]"]);
        assert_eq!(links("- ```\n  [[a]]\n  ```\n- [[b]]"), ["[[b]]"]);
        assert_eq!(links("text\n\n    [[a]]\n\n    [[a]]\n\n[[b]]"), ["[[b]]"]);
        assert_eq!(links("[[b]]\n\n```\n[[a]]"), ["[[b]]"]);
    }

    #[test]
    fn an_indent_in_a_list_or_a_paragraph_is_no_code() {
        assert_eq!(
            links("- one\n\n    [[a]]\n    - [[b]]\n"),
            ["[[a]]", "[[b]]"]
        );
        assert_eq!(links("1. one\n    [[a]]\n"), ["[[a]]"]);
        assert_eq!(links("text\n    [[a]]\n"), ["[[a]]"]);
        assert_eq!(links("- one\n\ntext\n\n    [[a]]\n"), [""; 0]);
    }

    #[test]
    fn inline_code_ends_at_the_same_run_in_its_paragraph() {
        assert_eq!(links("`[[a]]` [[b]]"), ["[[b]]"]);
        assert_eq!(links("``x ` [[a]]`` [[b]]"), ["[[b]]"]);
        assert_eq!(links("a stray ` here\n\n[[b]] and `x`"), ["[[b]]"]);
        assert_eq!(links("\\`[[b]]`"), ["[[b]]"]);
        assert_eq!(links("[[ -f x ]\n]] [[b]]"), ["[[b]]"]);
        assert_eq!(links("[[b|two\nlines]]"), ["[[b|two\nlines]]"]);
    }

    fn mentions(text: &str) -> Vec<&str> {
        let code = code_ranges(text, 0);
        code_mentions(text, 0, &code, &find_links(text, &code))
            .iter()
            .map(|(start, end)| &text[*start as usize..*end as usize])
            .collect()
    }

    #[test]
    fn notes_have_a_larger_total_than_code() {
        let prepared = NotesPack::default()
            .prepare(Path::new("."), RootMode::All)
            .unwrap();
        let limits = prepared.input_limits().unwrap();
        let default = InputLimits::default();
        assert_eq!(limits.max_total_bytes, 8 * default.max_total_bytes);
        assert_eq!(limits.max_file_bytes, default.max_file_bytes);
    }

    #[test]
    fn a_path_of_a_source_file_counts_with_its_place() {
        assert_eq!(
            mentions("See src/app.py. Then `a/b.rs:12`, (c.py:3-9) and **d.py**: x"),
            ["src/app.py", "a/b.rs:12", "c.py:3-9", "d.py"]
        );
        assert_eq!(
            mentions("`t.py::A.run`, t.py::run() u.py#L3-L5, v.py:3:7. w.py:x é/z.py"),
            [
                "t.py::A.run",
                "t.py::run",
                "u.py#L3-L5",
                "v.py:3:7",
                "w.py",
                "é/z.py"
            ]
        );
        assert_eq!(
            mentions("../a.py /abs/a.py ./a.py"),
            ["../a.py", "/abs/a.py", "./a.py"]
        );
    }

    #[test]
    fn a_pattern_a_url_a_link_or_a_code_block_is_no_mention() {
        assert_eq!(
            mentions("*.py test_*.py **/a.py https://x.org/a.py $R/a.py {r}/a.py ~/a.py .py a.pyc"),
            [""; 0]
        );
        assert_eq!(mentions("[a.py](b.py) [[c.py]] d.py"), ["d.py"]);
        assert_eq!(mentions("```\na.py\n```\nb.py"), ["b.py"]);
    }
}
