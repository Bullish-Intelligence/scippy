//! A parsed file: its text, its hash, and the facts of its syntax tree, bound together.

use std::fmt;
use std::sync::Arc;

use crate::assemble::assemble;
use crate::extract::extract;
use crate::facts::FileFacts;
use crate::inventory::{FileId, Inventory};
use crate::span::Span;
use crate::syntax::Tree;

/// A file that the runtime parsed. The facts hold spans of exactly this text.
#[derive(Debug)]
pub struct ParsedFile {
    id: FileId,
    text: Arc<str>,
    sha256: String,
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
        let pack = self.pack();
        let files = self
            .ids()
            .map(|id| {
                let source = self.file(id);
                let tree = Tree::parse(&pack.grammar, source.text())
                    .ok_or_else(|| NoTree(source.path().to_string()))?;
                let drafts = extract(pack, &tree, source.text());
                Ok(ParsedFile {
                    id,
                    text: Arc::clone(source.text()),
                    sha256: source.sha256().to_owned(),
                    facts: assemble(source.text(), drafts, tree.has_error()),
                })
            })
            .collect::<Result<_, NoTree>>()?;
        Ok(ParsedFiles {
            inventory: self,
            files,
        })
    }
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
