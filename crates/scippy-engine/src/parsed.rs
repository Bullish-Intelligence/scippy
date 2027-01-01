//! A parsed file: its text, its hash, and the facts of its syntax tree, bound together.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use crate::assemble::assemble;
use crate::extract::extract;
use crate::facts::FileFacts;
use crate::inventory::{FileId, Inventory};
use crate::native::{CodeExports, collect};
use crate::span::Span;
use crate::syntax::{Grammar, Tree};
use crate::units::{Units, name_imports};

/// Where the text of a parsed file comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The text that the run read.
    AsRead,
    /// A repair of the text that the run read. It has the same length and the same line breaks.
    Repaired,
}

/// A file that the runtime parsed. The facts hold spans of exactly this text. The hash is the
/// hash of the bytes that the run read, which differ from the text of a repaired file.
#[derive(Debug)]
pub struct ParsedFile {
    id: FileId,
    text: Arc<str>,
    sha256: String,
    origin: Origin,
    facts: FileFacts,
    /// What the file gives to another language, in a project that builds a native module.
    exports: Option<Box<CodeExports>>,
}

impl ParsedFile {
    pub fn id(&self) -> FileId {
        self.id
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    pub fn facts(&self) -> &FileFacts {
        &self.facts
    }

    pub(crate) fn facts_mut(&mut self) -> &mut FileFacts {
        &mut self.facts
    }

    pub(crate) fn exports(&self) -> Option<&CodeExports> {
        self.exports.as_deref()
    }

    /// The text of a span of this file.
    pub fn slice(&self, span: Span) -> &str {
        &self.text[span.start as usize..span.end as usize]
    }
}

/// The runtime gave no tree for a file.
#[derive(Debug, PartialEq, Eq)]
pub struct NoTree(pub String);

impl fmt::Display for NoTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the parser gave no tree for {}", self.0)
    }
}

impl std::error::Error for NoTree {}

/// The number of hand-written fact sets does not match the files of the inventory.
#[derive(Debug, PartialEq, Eq)]
pub struct FactCount {
    pub expected: usize,
    pub got: usize,
}

impl fmt::Display for FactCount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the inventory has {} files but {} fact sets",
            self.expected, self.got
        )
    }
}

impl std::error::Error for FactCount {}

/// Every file of an inventory, parsed. The files are in the order of the inventory, so the
/// file of an id is at the place of the id.
pub struct ParsedFiles<'a> {
    pub(crate) inventory: &'a Inventory,
    pub(crate) files: Vec<ParsedFile>,
    /// The units of a pack with `[unit]`.
    pub(crate) units: Option<Units>,
}

impl Inventory {
    /// Parse every file of the inventory. A file with a syntax error gets the repair of the
    /// grammar, when it has one: see [`Grammar::with_repair`]. A repair that does not help is not
    /// kept: the file keeps its text, and the loss of the syntax error stays. A repaired file says
    /// so: see [`ParsedFile::origin`].
    pub fn parse(&self) -> Result<ParsedFiles<'_>, NoTree> {
        // A macro that one file declares can take the place of a standard one in another. Only
        // the files that can say so are read for it, before all files.
        let (mut declared, mut project) = (HashSet::new(), false);
        if let Some(macros) = &self.pack().macros {
            for id in self.ids() {
                if macros.can_reach_others(self.file(id).text()) {
                    let source = self.tree_of(id)?;
                    let found = macros.find(&source.tree, &source.text);
                    let others = macros.others(&source.text, &found);
                    declared.extend(others.declared);
                    project |= others.project;
                }
            }
        }
        let files = self
            .ids()
            .map(|id| Ok(self.parsed_file(id, self.tree_of(id)?, &declared, project)))
            .collect::<Result<_, NoTree>>()?;
        Ok(ParsedFiles::new(self, files))
    }

    fn tree_of(&self, id: FileId) -> Result<Source, NoTree> {
        let pack = self.pack();
        let source = self.file(id);
        let tree = Tree::parse(&pack.grammar, source.text())
            .ok_or_else(|| NoTree(source.path().to_string()))?;
        let (text, tree, origin) = match repaired(&pack.grammar, source.text(), &tree) {
            Some((fixed, tree)) => (Arc::from(fixed), tree, Origin::Repaired),
            None => (Arc::clone(source.text()), tree, Origin::AsRead),
        };
        Ok(Source { text, tree, origin })
    }

    fn parsed_file(
        &self,
        id: FileId,
        source: Source,
        declared: &HashSet<String>,
        project: bool,
    ) -> ParsedFile {
        let pack = self.pack();
        let Source { text, tree, origin } = source;
        let opened = pack.macros.as_ref().and_then(|macros| {
            let found = macros.find(&tree, &text);
            let mut others = macros.others(&text, &found);
            // A package gives its macros to every file: a bare name is then not known.
            others.glob |= project;
            macros.open(&pack.grammar, &tree, &text, &found, &others, declared)
        });
        let drafts = match &opened {
            Some(o) => {
                let mut drafts = extract(pack, &o.tree, &o.text, &o.names);
                // A method after the call takes the operator apart from its arguments: they must
                // not give the value of the call.
                for arguments in &o.arguments {
                    drafts.exprs.remove(arguments);
                }
                drafts
            }
            None => extract(pack, &tree, &text, &[]),
        };
        let exports = pack
            .exports
            .as_ref()
            .filter(|_| !self.builds().is_empty())
            .map(|table| Box::new(collect(table, &tree, &text)));
        // The digests come from the text as it is.
        let mut facts = assemble(&text, drafts, &tree, pack.split_types);
        if let Some(mirror) = self.mirrored(self.file(id).path().as_str()) {
            facts.open = mirror.open;
            facts.optional = mirror.optional.iter().copied().collect();
        }
        ParsedFile {
            id,
            exports,
            facts,
            text,
            sha256: self.file(id).sha256().to_owned(),
            origin,
        }
    }
}

/// The text of one file and its tree.
struct Source {
    text: Arc<str>,
    tree: Tree,
    origin: Origin,
}

/// The repaired text and its tree, when the tree of the text has an error and the repair gives a
/// text that has the same length and the same line breaks and parses with no error.
fn repaired(grammar: &Grammar, text: &str, tree: &Tree) -> Option<(String, Tree)> {
    if !tree.has_error() {
        return None;
    }
    let fixed = grammar.repair(text)?;
    let breaks = |t: &str| -> Vec<usize> { t.match_indices('\n').map(|(at, _)| at).collect() };
    if fixed.len() != text.len() || breaks(&fixed) != breaks(text) {
        return None;
    }
    let fixed_tree = Tree::parse(grammar, &fixed)?;
    (!fixed_tree.has_error()).then_some((fixed, fixed_tree))
}

impl<'a> ParsedFiles<'a> {
    /// Build parsed files from facts that a pack or a hand-written producer made without the
    /// syntax runtime. There must be one fact set for each file of the inventory, in its order.
    pub fn from_facts(inventory: &'a Inventory, facts: Vec<FileFacts>) -> Result<Self, FactCount> {
        if facts.len() != inventory.len() {
            return Err(FactCount {
                expected: inventory.len(),
                got: facts.len(),
            });
        }
        let files = inventory
            .ids()
            .zip(facts)
            .map(|(id, facts)| {
                let source = inventory.file(id);
                ParsedFile {
                    id,
                    text: std::sync::Arc::clone(source.text()),
                    sha256: source.sha256().to_owned(),
                    origin: Origin::AsRead,
                    facts,
                    exports: None,
                }
            })
            .collect();
        Ok(Self::new(inventory, files))
    }

    /// Group the files into units, and give the imports the names that come from their targets:
    /// no later stage sees another name.
    fn new(inventory: &'a Inventory, mut files: Vec<ParsedFile>) -> Self {
        let units = Units::of(inventory, &files);
        name_imports(inventory, units.as_ref(), &mut files);
        Self {
            inventory,
            files,
            units,
        }
    }

    pub fn inventory(&self) -> &'a Inventory {
        self.inventory
    }

    pub fn get(&self, id: FileId) -> &ParsedFile {
        &self.files[id.index()]
    }

    pub fn iter(&self) -> impl Iterator<Item = &ParsedFile> {
        self.files.iter()
    }
}
