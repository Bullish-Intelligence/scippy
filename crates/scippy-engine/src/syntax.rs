//! The parser runtime. This is the one module that names the `tree-sitter` crate.
//!
//! The rest of the engine sees grammars, trees, queries, slots, and spans. A move to another
//! version of the runtime changes this file only.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};

use streaming_iterator::StreamingIterator;
use tree_sitter_language::LanguageFn;

use crate::span::Span;

/// A grammar that a caller hands to the engine.
#[derive(Clone)]
pub struct Grammar {
    language: tree_sitter::Language,
    /// Tells grammars apart, so that a thread keeps one parser for each.
    id: usize,
}

impl Grammar {
    /// The grammar of a `tree-sitter-*` crate: `Grammar::new(tree_sitter_x::LANGUAGE)`.
    pub fn new(language: LanguageFn) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self {
            language: tree_sitter::Language::from(language),
            id: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }
}

thread_local! {
    /// One parser for each grammar and each thread. Making a parser costs more than parsing a
    /// small file.
    static PARSERS: RefCell<HashMap<usize, tree_sitter::Parser>> = RefCell::new(HashMap::new());
}

/// The syntax tree of one text.
pub struct Tree(tree_sitter::Tree);

impl Tree {
    /// Parse `text`. The result is `None` when the runtime gives up, which it does not do for
    /// a grammar that loaded.
    pub fn parse(grammar: &Grammar, text: &str) -> Option<Self> {
        PARSERS.with(|parsers| {
            let mut parsers = parsers.borrow_mut();
            let parser = match parsers.entry(grammar.id) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(slot) => {
                    let mut parser = tree_sitter::Parser::new();
                    parser.set_language(&grammar.language).ok()?;
                    slot.insert(parser)
                }
            };
            parser.parse(text, None).map(Self)
        })
    }

    /// The tree holds an error node or a missing node.
    pub fn has_error(&self) -> bool {
        self.0.root_node().has_error()
    }
}

/// A capture of a query, by position in the list of capture names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Slot(usize);

/// How often a pattern holds a capture in one match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Absent,
    Optional,
    Always,
    Repeated,
}

/// A query that does not compile.
#[derive(Debug, PartialEq, Eq)]
pub struct QueryError(String);

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for QueryError {}

/// A compiled query.
pub struct Query(tree_sitter::Query);

impl Query {
    pub fn compile(grammar: &Grammar, text: &str) -> Result<Self, QueryError> {
        tree_sitter::Query::new(&grammar.language, text)
            .map(Self)
            .map_err(|e| {
                QueryError(format!(
                    "line {}, column {}: {}",
                    e.row + 1,
                    e.column + 1,
                    e.message
                ))
            })
    }

    pub fn pattern_count(&self) -> usize {
        self.0.pattern_count()
    }

    /// Every capture of the query with its name.
    pub fn slots(&self) -> Vec<(Slot, &str)> {
        self.0
            .capture_names()
            .iter()
            .enumerate()
            .map(|(i, name)| (Slot(i), *name))
            .collect()
    }

    pub fn presence(&self, pattern: usize, slot: Slot) -> Presence {
        use tree_sitter::CaptureQuantifier as Q;
        match self.0.capture_quantifiers(pattern)[slot.0] {
            Q::Zero => Presence::Absent,
            Q::ZeroOrOne => Presence::Optional,
            Q::One => Presence::Always,
            Q::ZeroOrMore | Q::OneOrMore => Presence::Repeated,
        }
    }

    /// The `#set!` settings of a pattern, as key and value.
    pub fn settings(&self, pattern: usize) -> Vec<(&str, Option<&str>)> {
        self.0
            .property_settings(pattern)
            .iter()
            .map(|p| (&*p.key, p.value.as_deref()))
            .collect()
    }

    /// Call `each` for every match of the query in `tree`.
    pub fn for_each_match(&self, tree: &Tree, text: &str, mut each: impl FnMut(Match)) {
        let mut cursor = tree_sitter::QueryCursor::new();
        let mut matches = cursor.matches(&self.0, tree.0.root_node(), text.as_bytes());
        while let Some(found) = matches.next() {
            let captures = found
                .captures
                .iter()
                .map(|c| {
                    (
                        Slot(c.index as usize),
                        Span::new(c.node.start_byte(), c.node.end_byte()),
                    )
                })
                .collect();
            each(Match {
                pattern: found.pattern_index,
                captures,
            });
        }
    }
}

/// One match of a pattern: its captures in the order of the tree.
pub struct Match {
    pub pattern: usize,
    captures: Vec<(Slot, Span)>,
}

impl Match {
    /// Every span that `slot` captured.
    pub fn all(&self, slot: Slot) -> impl Iterator<Item = Span> + '_ {
        self.captures
            .iter()
            .filter(move |c| c.0 == slot)
            .map(|c| c.1)
    }

    pub fn first(&self, slot: Slot) -> Option<Span> {
        self.all(slot).next()
    }

    /// The span of a capture that the pack proved is present in every match of the pattern.
    pub fn one(&self, slot: Slot) -> Span {
        self.first(slot)
            .expect("the pack load proved that this capture is present")
    }
}
