//! The Notes pack, tier 1: Markdown files, headings and blocks, front-matter aliases, tags and
//! links to notes or code. A hand-written producer extracts file facts because Markdown link spans
//! are simpler to read reliably than grammar nodes.

mod reference;
mod settings;
mod tags;
mod values;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use scippy_core::{
    DeclKind, Descriptor, Identity, IdentityFamily, InputLimits, InputProblem, LanguagePack,
    LinkPlace, LinkStyle, Manifest, OutlineKind, OutlineRecord, OutsideIdentity, PackDeclaration,
    PackDocument, PackInput, PackLink, PackOutput, PackReference, PackTarget, Package,
    PrepareError, PreparedPack, ProjectModel, ProjectRelativePath, Reach, ReferenceKind, Scope,
    SymbolKind,
};
use scippy_model::sha256_hex;

use reference::{Definitions, parse_reference};

#[derive(Clone, Copy, Debug, Default)]
pub struct NotesPack;

struct PreparedNotes {
    settings: settings::Notes,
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
    /// Ignored notes are drafts and private notes, which nobody wants in an index.
    fn ignore_files_by_default(&self) -> bool {
        true
    }
    fn prepare(&self, table: &toml::Table) -> Result<Box<dyn PreparedPack>, PrepareError> {
        Ok(Box::new(PreparedNotes {
            settings: settings::parse(table)?,
        }))
    }
}

/// The package of the notes and of their tags.
fn package() -> Package {
    Package {
        manager: "notes".into(),
        name: "workspace".into(),
        version: String::new(),
    }
}

struct NotesModel;

fn note_parts(path: &ProjectRelativePath) -> Vec<Descriptor> {
    // Only the extension of the file goes: `x.md` and `x.md.md` are two notes.
    let path = path.as_str();
    path.strip_suffix(".md")
        .unwrap_or(path)
        .split('/')
        .map(|part| Descriptor::Namespace(part.to_owned()))
        .collect()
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
    fn package(&self) -> Package {
        package()
    }
    fn module_identity(&self, document: &PackDocument) -> Option<Identity> {
        let path = &document.path;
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
        document: &PackDocument,
        _: &[Scope],
        declaration: &Scope,
        _: &[Scope],
    ) -> Identity {
        let mut descriptors = vec![Descriptor::Namespace("notes".into())];
        descriptors.extend(note_parts(&document.path));
        let name = declaration.name.clone();
        // A heading is no namespace: `# b` in `a.md` and the note `a/b.md` would be one symbol.
        descriptors.push(match declaration.kind {
            DeclKind::Section => Descriptor::Type(name),
            _ => Descriptor::Term(name),
        });
        let reach = match declaration.kind {
            DeclKind::Alias => Reach::Document,
            _ => Reach::Global,
        };
        Identity {
            reach,
            descriptors,
            kind: note_kind(declaration.kind),
            display_name: declaration.name.clone(),
        }
    }
    fn reads_siblings(&self) -> bool {
        false
    }
}

impl PreparedPack for PreparedNotes {
    /// Notes are cheap to read, and a folder of notes is often larger than a project of code.
    fn input_limits(&self) -> Option<InputLimits> {
        Some(InputLimits {
            max_total_bytes: 256 * 1024 * 1024,
            ..InputLimits::default()
        })
    }
    fn project_model(
        &self,
        _: &[ProjectRelativePath],
        _: &[Manifest],
        _: &mut dyn FnMut(InputProblem),
    ) -> Box<dyn ProjectModel> {
        Box::new(NotesModel)
    }
    fn analyze(&self, input: &PackInput) -> PackOutput {
        analyze_notes(input, &self.settings.id_keys)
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
struct Front<'t> {
    id: Option<String>,
    aliases: Vec<String>,
    /// Each tag with its place in the note, as a byte offset.
    tags: Vec<(usize, &'t str)>,
    end_line: usize,
}

impl Front<'_> {
    /// The first line of the text below the front matter, from 0.
    fn body_line(&self) -> usize {
        if self.end_line == 0 {
            0
        } else {
            self.end_line + 1
        }
    }
}

/// Read the front matter: the block between two lines `---` at the start of the text. `id_keys`
/// are the keys that can hold the id, the strongest first.
fn front_matter<'t>(text: &'t str, id_keys: &[String]) -> Front<'t> {
    let lines: Vec<&str> = text.lines().collect();
    let first = lines
        .first()
        .map(|l| l.trim_start_matches('\u{feff}').trim());
    if first != Some("---") {
        return Front::default();
    }
    let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---") else {
        return Front::default();
    };
    let mut front = Front {
        end_line: end + 1,
        ..Front::default()
    };
    let mut ids: Vec<Option<String>> = vec![None; id_keys.len()];
    let mut offer = |key: &str, value: &str| {
        let value = values::scalar(value);
        if let Some(n) = id_keys.iter().position(|k| k == key)
            && !value.is_empty()
        {
            ids[n].get_or_insert_with(|| value.to_owned());
        }
    };
    let mut tags = Vec::new();
    // The key of the last line and the keys that hold it, from the outermost, with their indents.
    let mut open: Vec<(usize, &str)> = Vec::new();
    for line in &lines[1..=end] {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            match open.last() {
                Some((_, "aliases" | "alias")) => {
                    front.aliases.push(values::scalar(item).to_owned());
                }
                Some((_, "tags" | "tag")) => tags.push(values::scalar(item)),
                _ => {}
            }
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim(), values::uncommented(value));
        let indent = line.len() - line.trim_start().len();
        open.retain(|(i, _)| *i < indent);
        open.push((indent, key));
        let path = open.iter().map(|(_, k)| *k).collect::<Vec<_>>().join(".");
        match key {
            "aliases" | "alias" => {
                let aliases = values::list(value).into_iter().map(str::to_owned);
                front.aliases.extend(aliases);
            }
            "tags" | "tag" => tags.extend(values::list(value)),
            _ => match value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
                // A block on one line: `zettel: { id: "x" }`.
                Some(block) => values::split(block)
                    .into_iter()
                    .filter_map(|part| part.split_once(':'))
                    .for_each(|(k, v)| offer(&format!("{path}.{}", k.trim()), v)),
                None => offer(&path, value),
            },
        }
    }
    front.id = ids.into_iter().flatten().next();
    front.aliases.retain(|a| !a.is_empty());
    // A tag holds no comma and no white space, so `a, b` and `a b` are two tags. `#tag` and `tag`
    // are one tag, as in the text.
    front.tags = tags
        .iter()
        .flat_map(|item| item.split(|c: char| c == ',' || c.is_whitespace()))
        .map(|tag| tag.trim_matches(['"', '\'']).trim_start_matches('#'))
        .filter(|tag| !tag.is_empty())
        .map(|tag| (tag.as_ptr().addr() - text.as_ptr().addr(), tag))
        .collect();
    front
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
        end_at(&self.blocks, at).is_some()
    }

    /// The end of the code that holds `at`.
    fn end(&self, at: usize) -> Option<usize> {
        end_at(&self.blocks, at).or_else(|| end_at(&self.spans, at))
    }
}

/// The end of the range that holds `at`. The ranges are in order and do not overlap.
fn end_at(ranges: &[(usize, usize)], at: usize) -> Option<usize> {
    let next = ranges.partition_point(|r| r.0 <= at);
    let (_, end) = ranges.get(next.checked_sub(1)?)?;
    (at < *end).then_some(*end)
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

/// What the reference links of a note need: where its text starts, its HTML, and its
/// definitions.
struct Markup {
    body: usize,
    html: Vec<(usize, usize)>,
    definitions: Definitions,
}

impl Markup {
    fn new(text: &str, body: usize, code: &Code) -> Self {
        let html = tags::html_ranges(text, body, code);
        let definitions = Definitions::new(text, body, code, &html);
        Self {
            body,
            html,
            definitions,
        }
    }
}

fn find_links(text: &str, code: &Code, markup: &Markup) -> Vec<PackLink> {
    let bytes = text.as_bytes();
    let mut out: Vec<PackLink> = Vec::new();
    let mut i = 0;
    while let Some(next) = text[i..].find(['[', '!']) {
        i += next;
        // A definition is no link of its own. It names the target of the links that use it.
        if let Some(end) = code.end(i).or_else(|| end_at(&markup.definitions.spans, i)) {
            i = end;
            continue;
        }
        let embed = bytes[i] == b'!' && !escaped(text, i);
        let start = i + usize::from(embed);
        let found = parse_wiki(text, start)
            .or_else(|| parse_md_link(text, start))
            .or_else(|| {
                let prose = start >= markup.body && end_at(&markup.html, start).is_none();
                prose
                    .then(|| parse_reference(text, start, &markup.definitions))
                    .flatten()
            });
        i = match found {
            Some(link) => {
                let end = link.end;
                out.push(PackLink {
                    span: (i as u32, end as u32),
                    embed,
                    style: link.style,
                    path: link.path,
                    place: link.place,
                    label: text[i..end].to_owned(),
                });
                end
            }
            None => i + 1,
        };
    }
    out
}

/// What the text of a link says, and where the link ends.
struct LinkText {
    end: usize,
    style: LinkStyle,
    path: String,
    place: LinkPlace,
}

/// The wikilink at `start`: `[[path#anchor|label]]`.
fn parse_wiki(text: &str, start: usize) -> Option<LinkText> {
    let rest = text.get(start..)?.strip_prefix("[[")?;
    // The target lies on one line. The label can go on in the same paragraph.
    let inner = rest.split("\n\n").next()?.split_once("]]")?.0;
    let target = inner.split('|').next().unwrap_or(inner);
    // `[[@key]]` cites a source.
    if target.contains('\n') || inner.trim_start().starts_with('@') {
        return None;
    }
    let (path, place) = match target.split_once('#') {
        Some((path, anchor)) => (path, LinkPlace::Anchor(anchor.trim().to_owned())),
        None => (target, LinkPlace::File),
    };
    Some(LinkText {
        end: start + inner.len() + 4,
        style: LinkStyle::Wiki,
        path: path.trim().to_owned(),
        place,
    })
}

/// The Markdown link at `start`: `[label](path#anchor "title")`. A URL is no link to a file.
/// A path between `<` and `>` can hold spaces and brackets.
fn parse_md_link(text: &str, start: usize) -> Option<LinkText> {
    let rest = text.get(start..)?.strip_prefix('[')?;
    let label = rest.split_once(']')?.0;
    let after = rest[label.len() + 1..].strip_prefix('(')?;
    let angle = after
        .trim_start()
        .strip_prefix('<')
        .and_then(|t| t.split_once('>'))
        .filter(|(path, _)| !path.contains('\n'));
    // The `)` that ends the link comes after the path in angle brackets.
    let skip = angle.map_or(0, |(_, rest)| after.len() - rest.len());
    let length = skip + after[skip..].find(')')?;
    let mut target = after[..length].trim();
    if let Some((path, _)) = angle {
        target = path;
    } else if let Some((path, rest)) = target.split_once(char::is_whitespace)
        && rest.trim_start().starts_with(['"', '\'', '('])
    {
        // A title follows the path.
        target = path;
    }
    let (path, place) = destination(target)?;
    Some(LinkText {
        end: start + label.len() + length + 4,
        style: LinkStyle::Markdown,
        path,
        place,
    })
}

/// The path and the place of the target of a Markdown link. `None`: the target is a URL.
/// Percent encoding stays: the core decodes it, since it knows which files exist.
fn destination(target: &str) -> Option<(String, LinkPlace)> {
    if ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| target.starts_with(scheme))
    {
        return None;
    }
    let (path, place) = if let Some((path, anchor)) = target.split_once('#') {
        let line = anchor.strip_prefix('L').and_then(first_line);
        let anchor = || LinkPlace::Anchor(anchor.to_owned());
        (path, line.map_or_else(anchor, LinkPlace::Line))
    } else if let Some((path, line)) = target.split_once(':')
        && let Some(line) = first_line(line)
    {
        (path, LinkPlace::Line(line))
    } else {
        (target, LinkPlace::File)
    };
    Some((path.to_owned(), place))
}

/// Say whether a backslash escapes the character at `at`.
fn escaped(text: &str, at: usize) -> bool {
    let before = text.as_bytes()[..at].iter().rev();
    before.take_while(|b| **b == b'\\').count() % 2 == 1
}

/// The first line of `12`, `12-20`, `12-L20`, or `12:5` (a line and a column).
fn first_line(text: &str) -> Option<u32> {
    let number = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let (line, rest) = match text.split_once(['-', ':']) {
        Some((line, rest)) => (line, rest.strip_prefix('L').unwrap_or(rest)),
        None => (text, "0"),
    };
    (number(line) && number(rest)).then(|| line.parse().ok())?
}

/// The path and the place of a path in plain text, such as `a.py:12` or `a.py::Class.method`.
fn parse_mention(text: &str) -> (&str, LinkPlace) {
    if let Some((path, line)) = text.split_once("#L")
        && let Some(line) = first_line(line)
    {
        return (path, LinkPlace::Line(line));
    }
    if let Some((path, name)) = text.split_once("::") {
        let names = name.split(['.', ':']).filter(|n| !n.is_empty());
        return (path, LinkPlace::Name(names.map(str::to_owned).collect()));
    }
    match text.split_once(':') {
        Some((path, line)) => (
            path,
            first_line(line).map_or(LinkPlace::File, LinkPlace::Line),
        ),
        None => (text, LinkPlace::File),
    }
}

/// The extensions of the source files that the other packs read.
const SOURCE_FILES: [&str; 3] = [".go", ".py", ".rs"];

/// The paths of source files in the text, with the place that follows: `a.py:12`, `a.py:12-20`,
/// `a.py#L12` or `a.py::Class.method`. A path in inline code counts, since that is the usual way
/// to write one. A path in a code block, in a link or in a definition does not. The core keeps the ones
/// whose file exists.
fn code_mentions(text: &str, body: usize, code: &Code, links: &[(usize, usize)]) -> Vec<PackLink> {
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
        let next = links.partition_point(|l| l.1 <= start);
        if links.get(next).is_some_and(|l| l.0 < end) {
            continue;
        }
        at = at.max(end);
        let (path, place) = parse_mention(&text[start..end]);
        out.push(PackLink {
            span: (start as u32, end as u32),
            embed: false,
            style: LinkStyle::Mention,
            path: path.to_owned(),
            place,
            label: text[start..end].to_owned(),
        });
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

fn analyze_notes(input: &PackInput, id_keys: &[String]) -> PackOutput {
    let mut output = PackOutput::default();
    let mut tags: BTreeMap<String, usize> = BTreeMap::new();
    for source in input.sources {
        let text = source.text.as_ref();
        let starts = line_starts(text);
        let front = front_matter(text, id_keys);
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
            while !names.insert(unique.clone()) {
                n += 1;
                unique = format!("{heading} ({n})");
            }
            let (name_start, name_end) = {
                let line_start = starts[*line];
                let line_text = lines[*line];
                let at = line_text.find(heading.as_str()).unwrap_or(0) as u32;
                (line_start + at, line_start + at + heading.len() as u32)
            };
            let (section_digest, section_tokens) = words_digest(&lines[*line + 1..next_line]);
            declarations.push(PackDeclaration {
                whole: (start, end),
                summary: (start, end),
                body: Some((name_end, end)),
                outline: Some(OutlineRecord {
                    kind: OutlineKind::Section,
                    external_id: None,
                    level: Some(*level),
                    ancestors,
                    text: Some(heading.clone()),
                    ordinal: Some(ordinal),
                    section_digest: Some(section_digest),
                    section_tokens: Some(section_tokens),
                    block_id: None,
                }),
                ..PackDeclaration::new(DeclKind::Section, unique, (name_start, name_end))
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
                    let (section_digest, section_tokens) =
                        words_digest(&block_above(&lines, i, at));
                    let start = line_start + at as u32;
                    let end = start + 1 + id.len() as u32;
                    let name = format!("block:{id}");
                    declarations.push(PackDeclaration {
                        outline: Some(OutlineRecord {
                            kind: OutlineKind::Block,
                            block_id: Some(id.to_owned()),
                            section_digest: Some(section_digest),
                            section_tokens: Some(section_tokens),
                            ..OutlineRecord::default()
                        }),
                        ..PackDeclaration::new(DeclKind::Anchor, name, (start, end))
                    });
                }
            }
        }
        // Front-matter aliases as declarations.
        if let Some(at) = text.find("---") {
            let at = (at as u32, at as u32);
            let alias = |name| PackDeclaration::new(DeclKind::Alias, name, at);
            declarations.extend(front.aliases.iter().map(alias));
        }
        let markup = Markup::new(text, body, &code);
        let mut links = find_links(text, &code, &markup);
        // A tag is an outside entity: every note with the tag names the same one. A tag stands in
        // the front matter or in the text. Its case does not count, as for an alias. Its symbol and
        // its name are in lower case, so they do not depend on which note comes first. A span is
        // of the text as written, which can have another length.
        let front_tags = front.tags.iter().map(|(at, tag)| (*tag, Some(*at)));
        let inline = tags::inline_tags(text, &code, &markup, &links);
        let inline = inline.iter().map(|(tag, at)| (*tag, Some(*at)));
        let mut references = Vec::new();
        for (tag, at) in front_tags.chain(inline) {
            let entity = *tags.entry(tag.to_lowercase()).or_insert_with_key(|name| {
                output.outside.push(tag_identity(name));
                output.outside.len() - 1
            });
            if let Some(at) = at {
                let span = (at as u32, (at + tag.len()) as u32);
                references.push(PackReference {
                    kind: Some(ReferenceKind::Plain),
                    ..PackReference::new(span, vec![PackTarget::Outside(entity)])
                });
            }
        }
        let mut taken: Vec<(usize, usize)> = links
            .iter()
            .map(|l| (l.span.0 as usize, l.span.1 as usize))
            .chain(markup.definitions.spans.iter().copied())
            .collect();
        taken.sort_unstable();
        links.extend(code_mentions(text, body, &code, &taken));
        output.documents.push(PackDocument {
            outline: Some(OutlineRecord {
                kind: OutlineKind::Document,
                external_id: front.id,
                ..OutlineRecord::default()
            }),
            names: front.aliases,
            declarations,
            references,
            links,
            ..PackDocument::new(source.path.clone())
        });
    }
    output
}

fn tag_identity(tag: &str) -> OutsideIdentity {
    OutsideIdentity {
        package: package(),
        descriptors: vec![
            Descriptor::Namespace("tags".into()),
            Descriptor::Term(tag.to_owned()),
        ],
        kind: SymbolKind::Variable,
        display_name: tag.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scippy_core::SourceText;

    fn links_of(text: &str) -> Vec<PackLink> {
        let code = code_ranges(text, 0);
        find_links(text, &code, &Markup::new(text, 0, &code))
    }

    /// The text of the links that a note has.
    fn links(text: &str) -> Vec<&str> {
        links_of(text)
            .iter()
            .map(|l| &text[l.span.0 as usize..l.span.1 as usize])
            .collect()
    }

    /// The id in this front matter, with the keys that can hold it.
    fn id(keys: &[&str], front: &str) -> Option<String> {
        let keys: Vec<String> = keys.iter().map(|k| (*k).to_owned()).collect();
        front_matter(&format!("---\n{front}---\n"), &keys).id
    }

    #[test]
    fn a_block_of_the_front_matter_holds_lists_and_the_id() {
        let front = front_matter(
            "---\nloci:\n  id: a\n  tags: [s]\nid: b\naliases: [Foo, \"Bar\"]\ntags:\n- t\n- \"\"\n---\n",
            &settings::Notes::default().id_keys,
        );
        assert_eq!(front.id.as_deref(), Some("a"));
        assert_eq!(front.aliases, ["Foo", "Bar"]);
        assert_eq!(names(&front), ["s", "t"]);
    }

    fn read(front: &str) -> (Vec<String>, Vec<String>) {
        let text = format!("---\n{front}---\n");
        let front = front_matter(&text, &[]);
        let tags = names(&front).into_iter().map(str::to_owned).collect();
        (tags, front.aliases)
    }

    fn names<'t>(front: &Front<'t>) -> Vec<&'t str> {
        front.tags.iter().map(|(_, tag)| *tag).collect()
    }

    #[test]
    fn a_tag_value_splits_at_commas_and_white_space() {
        let tags = |front: &str| read(front).0;
        assert_eq!(tags("tags: Foo, Bar\n"), ["Foo", "Bar"]);
        assert_eq!(tags("tags: a b,c\n"), ["a", "b", "c"]);
        assert_eq!(tags("tags: \"a, b\"\n"), ["a", "b"]);
        assert_eq!(tags("tags: ['a', \"#b\"]\n"), ["a", "b"]);
        assert_eq!(tags("tags:\n- a, b\n- a\n"), ["a", "b", "a"]);
        assert_eq!(tags("loci:\n  tags: [s, t]\n"), ["s", "t"]);
    }

    #[test]
    fn an_alias_without_brackets_is_one_alias() {
        let aliases = |front: &str| read(front).1;
        assert_eq!(aliases("aliases: Smith, John\n"), ["Smith, John"]);
        assert_eq!(aliases("aliases: [\"Foo, Bar\", B]\n"), ["Foo, Bar", "B"]);
        assert_eq!(
            aliases("aliases: [it's, 'a, b', 'it''s, x', '90s, c]\n"),
            ["it's", "a, b", "it''s, x", "'90s", "c"]
        );
        assert_eq!(aliases("aliases: [WIP] plan\n"), ["[WIP] plan"]);
        assert_eq!(
            aliases("aliases: [\u{c9}t\u{e9}, \u{3a3}]\n"),
            ["\u{c9}t\u{e9}", "\u{3a3}"]
        );
    }

    #[test]
    fn a_comment_of_the_front_matter_is_no_part_of_a_value() {
        assert_eq!(read("tags: [A] # c, d\n"), (vec!["A".into()], vec![]));
        assert_eq!(read("tags: [A] #c\n").0, ["A"]);
        assert_eq!(read("tags: a # c\n").0, ["a"]);
        assert_eq!(read("tags: # c\n- a # c\n").0, ["a"]);
        assert_eq!(read("tags:\n- # c\n").0, [""; 0]);
        assert_eq!(read("aliases: [A, B] # c\n").1, ["A", "B"]);
        assert_eq!(read("aliases: C# and F#\n").1, ["C# and F#"]);
        assert_eq!(read("aliases: \"x # y\" # c\n").1, ["x # y"]);
        assert_eq!(read("aliases:\n- A # c\n").1, ["A"]);
        // Obsidian users write these, and they are no comments.
        assert_eq!(read("tags: [#a, #b]\n").0, ["a", "b"]);
        assert_eq!(read("tags: #a\n").0, ["a"]);
        assert_eq!(read("tags:\n- #a\n").0, ["a"]);
        assert_eq!(id(&["id"], "id: x # c\n").as_deref(), Some("x"));
        assert_eq!(id(&["id"], "id: a#b\n").as_deref(), Some("a#b"));
        assert_eq!(id(&["id"], "id: \"#1\" # c\n").as_deref(), Some("#1"));
        assert_eq!(id(&["id"], "id: # c\n"), None);
        assert_eq!(
            id(&["a.id"], "a: { id: \"x # y\" } # c\n").as_deref(),
            Some("x # y")
        );
    }

    #[test]
    fn an_empty_list_and_an_open_bracket_are_read() {
        assert_eq!(read("tags: []\naliases: [ ]\n"), (vec![], vec![]));
        assert_eq!(read("tags: [a, b\naliases: [\"c\n").0, ["a", "b"]);
        assert_eq!(read("aliases: [\"c\n").1, ["\"c"]);
        assert_eq!(read("tags: [\n").0, [""; 0]);
    }

    #[test]
    fn a_front_matter_tag_has_the_place_of_its_item() {
        let note = "\u{feff}---\r\ntags: [ags, Tag, a/b, A, b, #b]\r\n# \u{e9}\r\nloci:\r\n  tag: \u{e9}t\u{e9} # c\r\n---\r\n";
        let front = front_matter(note, &[]);
        let after = |mark: &str, tag| (note.find(mark).unwrap() + mark.len(), tag);
        assert_eq!(
            front.tags,
            [
                after("[", "ags"),
                after("ags, ", "Tag"),
                after("Tag, ", "a/b"),
                after("a/b, ", "A"),
                after("A, ", "b"),
                after("b, #", "b"),
                after("tag: ", "\u{e9}t\u{e9}"),
            ]
        );
        let (_, uses) = tag_uses(&[note]);
        assert_eq!(uses.len(), 7);
        assert!(uses.iter().all(|(w, n)| w.to_lowercase() == *n));
    }

    /// The names of the tags of these notes, and each use of one: its text and its name.
    fn tag_uses(notes: &[&str]) -> (Vec<String>, Vec<(String, String)>) {
        let sources: Vec<SourceText> = notes
            .iter()
            .enumerate()
            .map(|(n, text)| SourceText {
                path: ProjectRelativePath::new(&format!("{n}.md")).unwrap(),
                text: (*text).into(),
            })
            .collect();
        let input = PackInput {
            sources: &sources,
            manifests: &[],
            reported: &[],
            mirrors: &[],
        };
        let output = analyze_notes(&input, &[]);
        let mut uses = Vec::new();
        for (document, text) in output.documents.iter().zip(notes) {
            for reference in &document.references {
                let PackTarget::Outside(entity) = reference.targets[0] else {
                    panic!("a tag is an outside entity");
                };
                let written = &text[reference.span.0 as usize..reference.span.1 as usize];
                let name = output.outside[entity].display_name.clone();
                uses.push((written.to_owned(), name));
            }
        }
        let names = output.outside.into_iter().map(|o| {
            assert_eq!(o.descriptors[1], Descriptor::Term(o.display_name.clone()));
            o.display_name
        });
        (names.collect(), uses)
    }

    #[test]
    fn the_case_of_a_tag_does_not_count() {
        let notes = [
            "---\nloci:\n  tag: Area/Sub\ntags: [PROJECT]\n---\n#Project #project\n",
            "#area/SUB #project\n",
        ];
        let (names, uses) = tag_uses(&notes);
        assert_eq!(names, ["area/sub", "project"]);
        let written: Vec<(&str, &str)> = uses.iter().map(|(w, n)| (&**w, &**n)).collect();
        assert_eq!(
            written,
            [
                ("Area/Sub", "area/sub"),
                ("PROJECT", "project"),
                ("Project", "project"),
                ("project", "project"),
                ("area/SUB", "area/sub"),
                ("project", "project"),
            ]
        );
    }

    /// Lower case can be longer or shorter than the text, and a sigma at the end of a part has
    /// its own form. A mark that is written apart stays apart.
    #[test]
    fn the_span_of_a_tag_is_of_the_text_as_written() {
        let notes =
            ["#\u{130}x #STRA\u{1e9e}E #stra\u{df}e #ΟΔΟΣ/Α #οδος/α #CAFE\u{301} #caf\u{e9}\n"];
        let (names, uses) = tag_uses(&notes);
        assert_eq!(
            names,
            [
                "i\u{307}x",
                "stra\u{df}e",
                "οδος/α",
                "cafe\u{301}",
                "caf\u{e9}"
            ]
        );
        let written: Vec<&str> = uses.iter().map(|(w, _)| &**w).collect();
        assert_eq!(
            written,
            [
                "\u{130}x",
                "STRA\u{1e9e}E",
                "stra\u{df}e",
                "ΟΔΟΣ/Α",
                "οδος/α",
                "CAFE\u{301}",
                "caf\u{e9}"
            ]
        );
    }

    #[test]
    fn the_first_id_key_with_a_value_wins() {
        let both = "uid: u\nzettel:\n  id: z\n";
        assert_eq!(id(&["zettel.id", "uid"], both).as_deref(), Some("z"));
        assert_eq!(id(&["uid", "zettel.id"], both).as_deref(), Some("u"));
        assert_eq!(id(&["id"], both), None);
        let empty = "zettel:\n  id:\nuid: 'u'\n";
        assert_eq!(id(&["zettel.id", "uid"], empty).as_deref(), Some("u"));
        let lines = "zettel: { kind: x, id: \"z\" }\n";
        assert_eq!(id(&["zettel.id"], lines).as_deref(), Some("z"));
        assert_eq!(id(&["zettel.id"], "zettel.id: z\n").as_deref(), Some("z"));
        assert_eq!(
            id(&["a.b.id"], "a:\n  c: 1\n  b:\n    id: z\n").as_deref(),
            Some("z")
        );
    }

    /// The id of something else that the front matter describes is not the id of the note.
    #[test]
    fn a_key_in_another_block_holds_no_id() {
        let other = "source:\n  id: s\nrelated:\n  - name: r\n    id: r\n";
        assert_eq!(id(&["loci.id", "id"], other), None);
        assert_eq!(
            id(&["id"], &format!("{other}id: n\n")).as_deref(),
            Some("n")
        );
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
        let links = links_of(text);
        let taken: Vec<_> = links
            .iter()
            .map(|l| (l.span.0 as usize, l.span.1 as usize))
            .collect();
        code_mentions(text, 0, &code, &taken)
            .iter()
            .map(|l| &text[l.span.0 as usize..l.span.1 as usize])
            .collect()
    }

    /// The path and the place of the one link of a text.
    fn parsed(text: &str) -> (String, LinkPlace) {
        let mut links = links_of(text);
        let link = links.pop().expect("a link");
        assert!(links.is_empty(), "{text}");
        (link.path, link.place)
    }

    #[test]
    fn a_link_names_a_path_and_a_place() {
        let anchor = |a: &str| LinkPlace::Anchor(a.to_owned());
        let is = |text: &str, path: &str, place| {
            assert_eq!(parsed(text), (path.to_owned(), place), "{text}");
        };
        is("[[a/Note]]", "a/Note", LinkPlace::File);
        is("![[ Note # Two words |label]]", "Note", anchor("Two words"));
        is("[[#^block]]", "", anchor("^block"));
        is("[l (see b)](x.md \"title\")", "x.md", LinkPlace::File);
        is("[l](<a b.md>)", "a b.md", LinkPlace::File);
        is("[l](x.md#setup-1)", "x.md", anchor("setup-1"));
        is("[l](b.py#L3-L9)", "b.py", LinkPlace::Line(3));
        is("![l](b.py:12)", "b.py", LinkPlace::Line(12));
        is("[l](<a (1) b.md>)", "a (1) b.md", LinkPlace::File);
        is("[l](<a b.md> \"t\")", "a b.md", LinkPlace::File);
        // The core decodes, since it knows which files exist.
        is("[l](a%20b.md#c%20d)", "a%20b.md", anchor("c%20d"));
        for text in ["[l](https://x.org)", "[l](<https://x.org>)", "[[@key]]"] {
            assert_eq!(links(text), [""; 0], "{text}");
        }
    }

    #[test]
    fn a_mention_names_a_file_a_line_or_a_declaration() {
        let name = |n: &[&str]| LinkPlace::Name(n.iter().map(|s| (*s).to_owned()).collect());
        assert_eq!(parse_mention("a/b.py"), ("a/b.py", LinkPlace::File));
        assert_eq!(parse_mention("b.py:12"), ("b.py", LinkPlace::Line(12)));
        assert_eq!(parse_mention("b.py:12-20"), ("b.py", LinkPlace::Line(12)));
        assert_eq!(parse_mention("b.py:12:5"), ("b.py", LinkPlace::Line(12)));
        assert_eq!(parse_mention("b.py#L12-L20"), ("b.py", LinkPlace::Line(12)));
        assert_eq!(parse_mention("b.py::A.run"), ("b.py", name(&["A", "run"])));
        assert_eq!(parse_mention("b.rs::A::run"), ("b.rs", name(&["A", "run"])));
    }

    #[test]
    fn notes_have_a_larger_total_than_code() {
        let prepared = NotesPack.prepare(&toml::Table::new()).unwrap();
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
