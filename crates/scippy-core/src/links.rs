//! The links between documents, over the documents of every pack.
//!
//! A pack reads the text of a link and says what it names: a path, and a place in the file. Once
//! every pack has its declarations, this module finds the file and the declaration: a heading or a
//! block, or a code line mapped to the declaration at that line. It reads facts, never the syntax
//! of a language.
//!
//! A Markdown link names a path: next to its note, or else from the project root. Only a
//! wikilink also searches by name. A path that leaves the project has the reason
//! [`OUTSIDE_PROJECT`]. It never falls back to a file of the same name in the project.
//!
//! In a Markdown link, percent encoded bytes are decoded. The path as written still counts when
//! only it names something.
//!
//! A path can name a file or a folder that no pack indexes, such as an image. Such a target is
//! not missing: it is [`LinkTarget::Unindexed`], also when it is a symbolic link. No link is
//! followed to find it, and nothing outside the root is looked at. The answer depends on the
//! disk, so each path that was looked for is kept as a [`PathProbe`].
//!
//! The files that the run writes, and the folders that hold them, are taken to exist. A look for
//! them would give another answer in the first run than in the next one.
//!
//! A path in plain text counts from the folder of the note, and then from each folder above it.
//! No name search: notes often name files of other projects.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};

use scippy_model::{DeclKind, Entity, EntityId, LineIndex, OutlineRecord, PathProbe, Site};

use crate::language::{LinkPlace, LinkStyle, PackLink};
use crate::project::ProjectFile;

/// No file or no place in it matches the link.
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

/// A document that a link can name.
struct Document<'a> {
    text: &'a str,
    entities: &'a [Entity],
    /// The sites of the global entities, in the order of the containers.
    sites: Vec<&'a Site>,
    all_sites: &'a [Site],
    /// The entities that stand outside their type. Their sites do not give the containers.
    owned: HashSet<EntityId>,
}

impl<'a> Document<'a> {
    fn entity(&self, site: &Site) -> &'a Entity {
        &self.entities[site.entity.0 as usize]
    }

    fn outline(&self, site: &Site) -> Option<&'a OutlineRecord> {
        self.entity(site).declaration.as_ref()?.outline.as_ref()
    }

    /// The containers of a site, from the innermost.
    fn holders(&self, site: &Site) -> impl Iterator<Item = &'a Site> {
        let sites = self.all_sites;
        let holder = move |site: &Site| sites.get(site.container? as usize);
        std::iter::successors(holder(site), move |s| holder(s))
    }

    /// The sites that a link from another file can name, in the order of the text. A local
    /// symbol has no meaning outside its document.
    fn named_sites(&self) -> Vec<&'a Site> {
        let mut sites = self.sites.clone();
        sites.retain(|s| !matches!(s.kind, DeclKind::Module | DeclKind::Parameter));
        sites.sort_by_key(|s| s.name);
        sites
    }

    /// The entity that stands for the whole file.
    fn module(&self) -> Option<EntityId> {
        let module = self.sites.iter().find(|s| s.kind == DeclKind::Module);
        module.or(self.sites.first()).map(|s| s.entity)
    }

    fn at(&self, place: &LinkPlace, style: LinkStyle) -> Option<EntityId> {
        match place {
            LinkPlace::File => self.module(),
            LinkPlace::Line(line) => self.at_line(*line),
            LinkPlace::Anchor(anchor) => self.at_anchor(anchor, style == LinkStyle::Wiki),
            LinkPlace::Name(names) => self.at_name(names),
        }
    }

    /// The names of what a declaration is in, from the innermost: the containers of its site,
    /// and for a declaration outside its type first the type.
    fn outer_names(&self, site: &Site) -> impl Iterator<Item = &'a str> {
        let entity = self.entity(site);
        let outside = self.owned.contains(&site.entity);
        let types = entity.declaration.as_ref().filter(|_| outside);
        let types = types.into_iter().flat_map(|d| d.container.iter().rev());
        let entities = self.entities;
        let holders = self.holders(site);
        types
            .map(String::as_str)
            .chain(holders.map(move |s| entities[s.entity.0 as usize].name.as_str()))
    }

    /// The declaration that `names` gives from the outside to the inside. The outermost one wins:
    /// `run` is the function before a method `run`.
    fn at_name(&self, names: &[String]) -> Option<EntityId> {
        let (last, outer) = names.split_last()?;
        let sites = self.named_sites().into_iter();
        sites
            .filter(|site| self.entity(site).name == *last)
            .filter(|site| {
                let mut holders = self.outer_names(site);
                let mut wanted = outer.iter().rev();
                wanted.all(|want| holders.any(|name| name == want))
            })
            .min_by_key(|site| (self.outer_names(site).count(), site.name))
            .map(|site| site.entity)
    }

    /// The declaration at a line: the innermost one whose extent holds it. A line of the file that
    /// no declaration holds names the file.
    fn at_line(&self, line: u32) -> Option<EntityId> {
        let lines = LineIndex::new(self.text);
        let line_of = |at: u32| lines.point(at).map_or(1, |r| r.start_line + 1);
        let sites = self.named_sites().into_iter();
        sites
            .filter_map(|site| {
                let start = line_of(site.extent.start);
                let last = site.extent.end.saturating_sub(1).max(site.extent.start);
                let end = line_of(last).max(start);
                (start <= line && line <= end).then_some((end - start, site))
            })
            .min_by_key(|(length, site)| (*length, site.name))
            .map(|(_, site)| site.entity)
            .or_else(|| {
                let inside = line >= 1 && line as usize <= self.text.lines().count();
                inside.then(|| self.module()).flatten()
            })
    }

    fn at_anchor(&self, anchor: &str, wiki: bool) -> Option<EntityId> {
        let sites = self.named_sites();
        // `Heading#^id` names the block.
        let last = anchor.rsplit('#').next();
        if let Some(id) = last.and_then(|a| a.trim().strip_prefix('^')) {
            return sites
                .iter()
                .find(|site| {
                    self.outline(site)
                        .is_some_and(|o| o.block_id.as_deref() == Some(id))
                })
                .map(|site| site.entity);
        }
        let sections: Vec<_> = sites
            .iter()
            .filter_map(|site| Some((*site, self.outline(site)?)))
            .filter(|(_, outline)| outline.text.is_some())
            .collect();
        if !sections.is_empty() {
            return section_target(&sections, anchor, wiki);
        }
        // A file of code: the anchor is the name of a declaration.
        let want = slug(anchor);
        let name = |site: &Site| self.entity(site).name.as_str();
        sites
            .iter()
            .find(|site| name(site) == anchor)
            .or_else(|| sites.iter().find(|site| slug(name(site)) == want))
            .map(|site| site.entity)
    }
}

/// The section that a link names. `Heading` is the first section with that text. `A#B` is the
/// first section `B` below a section `A`. A Markdown anchor is the text that GitHub makes, where
/// `setup-1` is the second section `Setup`.
fn section_target(
    sections: &[(&Site, &OutlineRecord)],
    anchor: &str,
    wiki: bool,
) -> Option<EntityId> {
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
            .map(|(site, _)| site.entity)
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
            found.then_some(site.entity)
        })
    };
    if wiki {
        by_text().or_else(by_github)
    } else {
        by_github().or_else(by_text)
    }
}

/// The text with its percent encoded UTF-8 bytes decoded. What is no UTF-8 stays as written.
fn percent_decoded(text: &str) -> String {
    let byte = |at: usize| -> Option<u8> {
        let hex = text.get(at..at + 3)?.strip_prefix('%')?;
        let digits = hex.bytes().all(|b| b.is_ascii_hexdigit());
        digits.then(|| u8::from_str_radix(hex, 16).ok())?
    };
    let mut out = String::new();
    let mut at = 0;
    while let Some(found) = text[at..].find('%') {
        out.push_str(&text[at..at + found]);
        at += found;
        // The bytes of one run of codes.
        let bytes: Vec<u8> = (at..).step_by(3).map_while(byte).collect();
        if bytes.is_empty() {
            out.push('%');
            at += 1;
            continue;
        }
        for chunk in bytes.utf8_chunks() {
            out.push_str(chunk.valid());
            at += 3 * chunk.valid().len();
            let invalid = 3 * chunk.invalid().len();
            out.push_str(&text[at..at + invalid]);
            at += invalid;
        }
    }
    out.push_str(&text[at..]);
    out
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

    /// The file that a path in plain text names. The nearest folder wins.
    fn mentioned(&self, from: &str, path: &str) -> Option<usize> {
        if path.starts_with(['/', '.']) {
            return self.by_path.get(&self.inside(from, path)?).copied();
        }
        Path::new(from)
            .ancestors()
            .skip(1)
            .find_map(|folder| self.by_path.get(&normalize(&folder.join(path))).copied())
    }

    /// The paths below the root that a path of a link can mean, without the added `.md`.
    fn candidates(&self, from: &str, target: &str) -> BTreeSet<String> {
        let beside = self.inside(from, target);
        let explicit = matches!(target.split('/').next(), Some("." | ".."));
        let from_root = normalize(Path::new(target.trim_start_matches('/')));
        let from_root = Some(from_root).filter(|path| path.split('/').next() != Some(".."));
        let (first, second) = match beside {
            Some(beside) if target.starts_with('/') || explicit => (Some(beside), None),
            Some(beside) => (Some(beside), from_root),
            None if target.starts_with('/') => (None, from_root),
            None => (None, None),
        };
        first.into_iter().chain(second).collect()
    }

    fn find(&self, from: &str, style: LinkStyle, path: &str) -> Found {
        let one = |i: usize| Found::Documents(vec![i]);
        let target = path.replace('\\', "/");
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
        if style != LinkStyle::Wiki {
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

/// What a link names.
pub(crate) enum LinkTarget {
    /// One target or more. Several are a tie.
    Entities(BTreeSet<EntityId>),
    /// A file or a folder that exists and that no pack indexes.
    Unindexed,
    Missing(&'static str),
}

/// The file that the path of a link names.
enum Named {
    /// Documents, several for a tie.
    Documents(Vec<usize>),
    Unindexed,
    Missing(&'static str),
}

/// The documents of a run, ready for the links.
pub(crate) struct Links<'a> {
    documents: Vec<Document<'a>>,
    directory: Directory,
    root: &'a Path,
    /// The files that no document holds, by their name.
    others: HashMap<&'a str, BTreeSet<&'a str>>,
    /// The files that the run writes below the root, and the folders above them. `true` marks a
    /// folder.
    written: HashMap<String, bool>,
    /// The paths that were looked for, and whether an entry stood there.
    probes: BTreeMap<String, bool>,
}

/// What a document gives to the links.
pub(crate) struct LinkedDocument<'a> {
    pub path: &'a str,
    pub text: &'a str,
    pub sites: &'a [Site],
    /// The entities that stand outside their type.
    pub owned: HashSet<EntityId>,
    /// The other names of the document.
    pub names: &'a [String],
}

impl<'a> Links<'a> {
    /// `files` lists every file of the project, and `written` the files that the run writes, by
    /// their full paths.
    pub fn new(
        root: &'a Path,
        files: &'a [ProjectFile],
        written: &[PathBuf],
        entities: &'a [Entity],
        documents: &[LinkedDocument<'a>],
    ) -> Self {
        let named = documents.iter().map(|d| (d.path, d.names));
        let directory = Directory::new(root, named);
        let mut others: HashMap<&str, BTreeSet<&str>> = HashMap::new();
        let mut own = HashMap::new();
        for file in written.iter().filter_map(|p| p.strip_prefix(root).ok()) {
            for (at, path) in file.ancestors().enumerate() {
                let path = normalize(path);
                if !path.is_empty() {
                    own.insert(path, at > 0);
                }
            }
        }
        for file in files {
            let path = file.path.as_str();
            if !directory.by_path.contains_key(path) && !own.contains_key(path) {
                let name = path.rsplit('/').next().unwrap_or(path);
                others.entry(name).or_default().insert(path);
            }
        }
        Self {
            directory,
            root,
            others,
            written: own,
            probes: BTreeMap::new(),
            documents: documents
                .iter()
                .map(|d| Document {
                    text: d.text,
                    entities,
                    sites: d
                        .sites
                        .iter()
                        .filter(|s| !entities[s.entity.0 as usize].is_local())
                        .collect(),
                    all_sites: d.sites,
                    owned: d.owned.clone(),
                })
                .collect(),
        }
    }

    /// The paths that the links only looked for, sorted by path.
    pub fn probes(self) -> Vec<PathProbe> {
        let probes = self.probes.into_iter();
        probes
            .map(|(path, exists)| PathProbe { path, exists })
            .collect()
    }

    /// Say whether a path of a link names a file or a folder that no document holds.
    ///
    /// A wikilink names a note, so only a path with an extension can mean another file, and it
    /// finds that file also by its name, anywhere in the project.
    fn unindexed(&mut self, from: &str, style: LinkStyle, target: &str) -> bool {
        let wiki = style == LinkStyle::Wiki;
        if !target.is_empty() && !target.ends_with('/') && !target.ends_with(".md") {
            // A link can leave out the extension of a note. One that appears here is its target.
            let paths = self.directory.candidates(from, target).into_iter();
            for path in paths.filter(|path| !path.is_empty()) {
                self.look_for(&format!("{path}.md"));
            }
        }
        if target.is_empty() || (wiki && Path::new(target).extension().is_none()) {
            return false;
        }
        let folder_only = target.ends_with('/');
        let mut found = false;
        for path in self.directory.candidates(from, target) {
            // The root itself always exists.
            let fits = path.is_empty() || self.looked_for(&path, wiki, folder_only);
            found |= fits && !self.directory.by_path.contains_key(&path);
        }
        if found || !wiki {
            return found;
        }
        let name = target.rsplit('/').next().unwrap_or(target);
        let below = format!("/{target}");
        let named = self.others.get(name).into_iter().flatten();
        let first = named
            .copied()
            .find(|path| *path == target || path.ends_with(&below));
        if let Some(path) = first {
            self.probes.insert(path.to_owned(), true);
        }
        first.is_some()
    }

    /// Say whether a file or a folder of the kind that the link wants stands at a path below
    /// the root. A symbolic link can be either: nothing follows it to tell.
    fn looked_for(&mut self, path: &str, wiki: bool, folder_only: bool) -> bool {
        let fits = |folder: bool| if folder { !wiki } else { !folder_only };
        if let Some(folder) = self.written.get(path) {
            return fits(*folder);
        }
        let entry = self.look_for(path);
        entry.is_some_and(|e| e.is_symlink() || fits(e.is_dir()))
    }

    /// The entry at a path below the root. The answer shapes the facts, so the run records it.
    fn look_for(&mut self, path: &str) -> Option<Metadata> {
        let entry = PathProbe::entry(self.root, path);
        self.probes.insert(path.to_owned(), entry.is_some());
        entry
    }

    /// The file that a path of a link names.
    fn file(&mut self, from: &str, style: LinkStyle, path: &str) -> Named {
        let target = path.replace('\\', "/");
        let found = self.directory.find(from, style, path);
        // `docs/` names a folder, never the note `docs.md`.
        let folder = style == LinkStyle::Markdown && target.ends_with('/');
        match found {
            Found::Documents(found) if !found.is_empty() && !folder => Named::Documents(found),
            _ if self.unindexed(from, style, &target) => Named::Unindexed,
            Found::Outside => Named::Missing(OUTSIDE_PROJECT),
            Found::Documents(_) => Named::Missing(MISSING),
        }
    }

    /// The target of a link in the document at `from`. `None`: the link is a mention that names
    /// no file, so it is text.
    pub fn target(&mut self, from: &str, link: &PackLink) -> Option<LinkTarget> {
        let one = |entity| LinkTarget::Entities(BTreeSet::from([entity]));
        if link.style == LinkStyle::Mention {
            let found = self.directory.mentioned(from, &link.path)?;
            let place = self.documents[found].at(&link.place, link.style);
            return Some(place.map_or(LinkTarget::Missing(MISSING), one));
        }
        let mut place = link.place.clone();
        let mut path = link.path.clone();
        if link.style == LinkStyle::Markdown {
            path = percent_decoded(&path);
            if let LinkPlace::Anchor(anchor) = &mut place {
                *anchor = percent_decoded(anchor);
            }
        }
        let mut named = self.file(from, link.style, &path);
        if path != link.path && matches!(named, Named::Missing(_)) {
            // A file can hold the text of the code in its name.
            let written = self.file(from, link.style, &link.path);
            if !matches!(written, Named::Missing(_)) {
                named = written;
            }
        }
        let entities: BTreeSet<EntityId> = match named {
            Named::Missing(reason) => return Some(LinkTarget::Missing(reason)),
            Named::Unindexed => return Some(LinkTarget::Unindexed),
            Named::Documents(found) => match found.as_slice() {
                [only] => {
                    let target = self.documents[*only].at(&place, link.style);
                    target.into_iter().collect()
                }
                many => {
                    let modules = many.iter().filter_map(|i| self.documents[*i].module());
                    modules.collect()
                }
            },
        };
        Some(if entities.is_empty() {
            LinkTarget::Missing(MISSING)
        } else {
            LinkTarget::Entities(entities)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The files that a link in `from` names. `[[path]]` is a wikilink, and any other text is the
    /// path of a Markdown link.
    fn find(from: &str, link: &str) -> Vec<&'static str> {
        let wiki = link.strip_prefix("[[").and_then(|l| l.strip_suffix("]]"));
        let (style, path) = match wiki {
            Some(path) => (LinkStyle::Wiki, path),
            None => (LinkStyle::Markdown, link),
        };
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
        match directory.find(from, style, path) {
            Found::Outside => vec!["outside"],
            Found::Documents(found) => found.into_iter().map(|i| paths[i]).collect(),
        }
    }

    #[test]
    fn a_markdown_link_is_a_path_and_never_a_name() {
        assert_eq!(find("a/x.md", "Note.md"), ["a/Note.md"]);
        assert_eq!(find("a/x.md", "../b/y.md"), ["b/y.md"]);
        // From the root, when nothing lies next to the note.
        assert_eq!(find("a/x.md", "b/y.md"), ["b/y.md"]);
        assert_eq!(find("a/x.md", "/b/y.md"), ["b/y.md"]);
        assert_eq!(find("a/x.md", "y.md"), [""; 0]);
        assert_eq!(find("a/x.md", "gone/README.md"), [""; 0]);
    }

    #[test]
    fn a_path_that_leaves_the_project_is_outside() {
        assert_eq!(find("a/x.md", "../../README.md"), ["outside"]);
        assert_eq!(find("a/x.md", "/etc/README.md"), ["outside"]);
        assert_eq!(find("a/x.md", "/work/vault2/README.md"), ["outside"]);
        assert_eq!(find("a/x.md", "[[../../README]]"), ["outside"]);
        // It can come back in.
        assert_eq!(find("a/x.md", "../../vault/README.md"), ["README.md"]);
        assert_eq!(find("a/x.md", "/work/vault/src/app.py"), ["src/app.py"]);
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

    #[test]
    fn a_path_in_plain_text_counts_from_the_folders_above_the_note() {
        let paths = [
            "src/app.py",
            "sub/src/app.py",
            "sub/docs/x.md",
            "other/tool.py",
        ];
        let directory = Directory::new(
            Path::new("/work/vault"),
            paths.iter().map(|p| (*p, &[][..])),
        );
        let find = |from: &str, path: &str| directory.mentioned(from, path).map(|i| paths[i]);
        assert_eq!(find("sub/docs/x.md", "src/app.py"), Some("sub/src/app.py"));
        assert_eq!(find("sub/docs/x.md", "app.py"), None);
        assert_eq!(find("x.md", "src/app.py"), Some("src/app.py"));
        assert_eq!(
            find("sub/docs/x.md", "../src/app.py"),
            Some("sub/src/app.py")
        );
        assert_eq!(find("sub/x.md", "./src/app.py"), Some("sub/src/app.py"));
        assert_eq!(find("x.md", "/work/vault/src/app.py"), Some("src/app.py"));
        assert_eq!(find("x.md", "/src/app.py"), None);
        // A name alone reaches no file of another folder.
        assert_eq!(find("sub/docs/x.md", "tool.py"), None);
    }

    #[test]
    fn percent_codes_of_utf8_are_decoded_and_others_stay() {
        for (written, path) in [
            ("a%20b.md", "a b.md"),
            ("%C3%a9%2e", "é."),
            ("100% %zz %2 %", "100% %zz %2 %"),
            ("%+1 %é0", "%+1 %é0"),
            // No UTF-8: one byte of two, and a byte that no text holds.
            ("%C3x %ff%20%C3", "%C3x %ff %C3"),
            ("%%41", "%A"),
        ] {
            assert_eq!(percent_decoded(written), path, "{written}");
        }
    }
}
