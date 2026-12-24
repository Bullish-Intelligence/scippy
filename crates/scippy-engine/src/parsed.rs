//! A parsed file: its text, its hash, and the facts of its syntax tree, bound together.

use std::fmt;
use std::sync::Arc;

use crate::assemble::assemble;
use crate::extract::extract;
use crate::facts::FileFacts;
use crate::inventory::{FileId, Inventory};
use crate::span::Span;
use crate::syntax::{Grammar, Tree};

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

/// Every file of an inventory, parsed. The files are in the order of the inventory, so the
/// file of an id is at the place of the id.
pub struct ParsedFiles<'a> {
    pub(crate) inventory: &'a Inventory,
    pub(crate) files: Vec<ParsedFile>,
}

impl Inventory {
    /// Parse every file of the inventory.
    pub fn parse(&self) -> Result<ParsedFiles<'_>, NoTree> {
        self.parse_with(&|_| None)
    }

    /// Parse every file of the inventory. The caller gives a repair for a text with a syntax error.
    /// The engine calls it for a file whose tree has an error, and for no other file. It keeps
    /// the repaired text when it has the length and the line breaks of the text that the run read,
    /// and when its tree has no error. Otherwise the file keeps its text, and the loss of the
    /// syntax error stays. A repaired file says so: see [`ParsedFile::origin`].
    pub fn parse_with(
        &self,
        repair: &dyn Fn(&str) -> Option<String>,
    ) -> Result<ParsedFiles<'_>, NoTree> {
        let files = self
            .ids()
            .map(|id| self.parse_file(id, repair))
            .collect::<Result<_, NoTree>>()?;
        Ok(ParsedFiles {
            inventory: self,
            files,
        })
    }

    fn parse_file(
        &self,
        id: FileId,
        repair: &dyn Fn(&str) -> Option<String>,
    ) -> Result<ParsedFile, NoTree> {
        let pack = self.pack();
        let source = self.file(id);
        let tree = Tree::parse(&pack.grammar, source.text())
            .ok_or_else(|| NoTree(source.path().to_string()))?;
        let (text, tree, origin) = match repaired(&pack.grammar, source.text(), &tree, repair) {
            Some((fixed, tree)) => (Arc::from(fixed), tree, Origin::Repaired),
            None => (Arc::clone(source.text()), tree, Origin::AsRead),
        };
        let drafts = extract(pack, &tree, &text);
        Ok(ParsedFile {
            id,
            facts: assemble(&text, drafts, &tree),
            text,
            sha256: source.sha256().to_owned(),
            origin,
        })
    }
}

/// The repaired text and its tree, when the tree of the text has an error and the repair gives a
/// text that has the same length and the same line breaks and parses with no error.
fn repaired(
    grammar: &Grammar,
    text: &str,
    tree: &Tree,
    repair: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, Tree)> {
    if !tree.has_error() {
        return None;
    }
    let fixed = repair(text)?;
    let breaks = |t: &str| -> Vec<usize> { t.match_indices('\n').map(|(at, _)| at).collect() };
    if fixed.len() != text.len() || breaks(&fixed) != breaks(text) {
        return None;
    }
    let fixed_tree = Tree::parse(grammar, &fixed)?;
    (!fixed_tree.has_error()).then_some((fixed, fixed_tree))
}

impl<'a> ParsedFiles<'a> {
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
