//! The parser runtime. This is the one module that names the `tree-sitter` crate.
//!
//! The rest of the engine sees grammars, trees, queries, slots, and spans. A move to another
//! version of the runtime changes this file only.

use crate::facts::Step;
use crate::tables::{Shape, Targets};
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sha2::{Digest, Sha256};
use streaming_iterator::StreamingIterator;
use tree_sitter_language::LanguageFn;

use crate::span::Span;
use crate::tables::ImportTree;

/// A grammar that a caller hands to the engine.
#[derive(Clone)]
pub struct Grammar {
    language: tree_sitter::Language,
    /// Tells grammars apart, so that a thread keeps one parser for each.
    id: usize,
    repair: Option<Repair>,
}

/// Turns source text that the grammar rejects but the language accepts into text that the grammar
/// parses. `None`: there is nothing to repair.
type Repair = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The accepted ABI range of the linked tree-sitter runtime.
pub const ACCEPTED_ABI_MIN: usize = tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION;
pub const ACCEPTED_ABI_MAX: usize = tree_sitter::LANGUAGE_VERSION;

/// Why a grammar cannot load in this runtime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrammarError {
    pub pack: String,
    pub grammar: String,
    pub source: &'static str,
    pub abi_version: usize,
    pub accepted_min: usize,
    pub accepted_max: usize,
    pub parseable: bool,
}

impl fmt::Display for GrammarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "pack {:?} grammar {:?} ({}): ABI version {}; accepted ABI range {}..={}",
            self.pack,
            self.grammar,
            self.source,
            self.abi_version,
            self.accepted_min,
            self.accepted_max
        )?;
        if !self.parseable {
            f.write_str("; the language is not parseable")?;
        }
        Ok(())
    }
}

impl std::error::Error for GrammarError {}

impl Grammar {
    /// The grammar of a `tree-sitter-*` crate: `Grammar::new(tree_sitter_x::LANGUAGE)`.
    pub(crate) fn language(&self) -> &tree_sitter::Language {
        &self.language
    }

    pub fn new(language: LanguageFn) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self {
            language: tree_sitter::Language::from(language),
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            repair: None,
        }
    }

    /// Give the grammar a repair for syntax that it does not know. The engine calls it for a text
    /// whose tree has an error, and for no other text. It keeps the repaired text when it has the
    /// same length and the same line breaks, and when its tree has no error.
    pub fn with_repair(
        mut self,
        repair: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.repair = Some(Arc::new(repair));
        self
    }

    pub(crate) fn repair(&self, text: &str) -> Option<String> {
        self.repair.as_ref()?(text)
    }

    /// Check that this runtime accepts the grammar, naming the pack and grammar in the error.
    pub fn check(
        &self,
        pack: &str,
        grammar: &str,
        source: &'static str,
    ) -> Result<(), GrammarError> {
        let abi_version = self.language.abi_version();
        let parseable = self.language.is_parseable();
        if (ACCEPTED_ABI_MIN..=ACCEPTED_ABI_MAX).contains(&abi_version) && parseable {
            return Ok(());
        }
        Err(GrammarError {
            pack: pack.to_owned(),
            grammar: grammar.to_owned(),
            source,
            abi_version,
            accepted_min: ACCEPTED_ABI_MIN,
            accepted_max: ACCEPTED_ABI_MAX,
            parseable,
        })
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
    /// The tree of `text`, which is `old` with spaces over the spans of `blanked`. The parser
    /// reads again only what the change reaches.
    pub(crate) fn reparse(
        &self,
        grammar: &Grammar,
        old: &str,
        text: &str,
        blanked: &[crate::span::Span],
    ) -> Option<Self> {
        let mut tree = self.0.clone();
        let lines: Vec<usize> = std::iter::once(0)
            .chain(old.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        let point = |at: usize| {
            let row = lines.partition_point(|start| *start <= at) - 1;
            tree_sitter::Point::new(row, at - lines[row])
        };
        for span in blanked {
            let (start, end) = (span.start as usize, span.end as usize);
            tree.edit(&tree_sitter::InputEdit {
                start_byte: start,
                old_end_byte: end,
                new_end_byte: end,
                start_position: point(start),
                old_end_position: point(end),
                new_end_position: point(end),
            });
        }
        Self::parse_after(grammar, text, Some(&tree))
    }

    pub(crate) fn root(&self) -> tree_sitter::Node<'_> {
        self.0.root_node()
    }

    /// Parse `text`. The result is `None` when the runtime gives up, which it does not do for
    /// a grammar that loaded.
    pub fn parse(grammar: &Grammar, text: &str) -> Option<Self> {
        Self::parse_after(grammar, text, None)
    }

    fn parse_after(grammar: &Grammar, text: &str, old: Option<&tree_sitter::Tree>) -> Option<Self> {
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
            parser.parse(text, old).map(Self)
        })
    }

    /// The digests of declarations with a body, in one walk of the tree.
    ///
    /// The tokens of a declaration are the leaf nodes in its extent, in document order. A token is
    /// the kind and the text of a leaf. The body part holds the tokens inside the body. The
    /// signature part holds all other tokens, except the name. A decorator is not in the extent,
    /// so it is in neither part. Comments and nodes with no width add nothing, so whitespace and
    /// comments never change a digest.
    pub fn digests(&self, text: &str, entries: &[DigestSpans]) -> Vec<BodyDigests> {
        digest_walk(&self.0, text, entries)
    }

    /// The names that a target binds, in the order of the file. Each one has its way from the
    /// value that the target takes apart. `None`: the pack does not say which part it is.
    pub(crate) fn leaves(&self, target: Span, targets: &Targets) -> Vec<(Span, Option<Vec<Step>>)> {
        let Some(node) = self
            .0
            .root_node()
            .descendant_for_byte_range(target.start as usize, target.end as usize)
        else {
            return Vec::new();
        };
        let mut found = Vec::new();
        let mut open = vec![(node, Some(Vec::new()))];
        while let Some((node, way)) = open.pop() {
            let kind = node.kind();
            if targets.leaves.iter().any(|l| l == kind) {
                // As in a match: a node with no width is no name.
                if node.start_byte() < node.end_byte() {
                    found.push((span_of(node), way));
                }
                continue;
            }
            let shape = targets.shapes.get(kind).copied();
            if shape.is_none() && !targets.containers.iter().any(|c| c == kind) {
                continue;
            }
            let head = node.child_by_field_name("type").map(span_of);
            let then = |step: Step| {
                way.clone().map(|mut steps| {
                    steps.push(step);
                    steps
                })
            };
            // A position counts the commas before it. After `..` the code does not show it.
            let mut position = Some(0);
            for i in 0..node.child_count() {
                let Some(child) = node.child(i) else {
                    continue;
                };
                if child.kind() == "," {
                    position = position.map(|p| p + 1);
                    continue;
                }
                if targets.rest.iter().any(|r| r == child.kind()) {
                    position = None;
                    continue;
                }
                let field = node.field_name_for_child(i);
                let skipped = field.is_some_and(|f| targets.skip.iter().any(|s| s == f));
                if !child.is_named() && child.kind() != "_" || skipped {
                    continue;
                }
                let way = match shape {
                    Some(Shape::Same) => way.clone(),
                    Some(Shape::Tuple) => position.and_then(|p| then(Step::Tuple(p))),
                    Some(Shape::Parts) => head
                        .zip(position)
                        .and_then(|(head, index)| then(Step::Part { head, index })),
                    Some(Shape::Fields) => way.clone(),
                    Some(Shape::Field) => None,
                    None => None,
                };
                // A field of a record names itself, and its pattern may bind other names.
                if shape == Some(Shape::Fields) && child.child_by_field_name("name").is_some() {
                    let name = child.child_by_field_name("name");
                    let outer = node.child_by_field_name("type").map(span_of);
                    let pattern = child.child_by_field_name("pattern");
                    if let (Some(name), Some(head)) = (name, outer) {
                        let field = Step::Field {
                            head,
                            name: span_of(name),
                        };
                        open.push((pattern.unwrap_or(name), then(field)));
                    }
                    continue;
                }
                open.push((child, way));
            }
        }
        found.sort_by_key(|(span, _)| *span);
        found
    }

    /// The node that the annotation at `at` annotates: the next one of another kind.
    pub fn annotated(&self, at: Span) -> Option<Span> {
        let node = self
            .0
            .root_node()
            .descendant_for_byte_range(at.start as usize, at.end as usize)?;
        let mut next = node.next_named_sibling();
        while let Some(other) = next {
            if !other.is_extra() && other.kind() != node.kind() {
                return Some(span_of(other));
            }
            next = other.next_named_sibling();
        }
        None
    }

    /// The place of the node at `name` among the named children of its parent, comments aside.
    /// A node that is alone has no place: it stands for the whole value.
    pub fn place_among_siblings(&self, name: Span) -> Option<usize> {
        let node = self
            .0
            .root_node()
            .descendant_for_byte_range(name.start as usize, name.end as usize)?;
        let parent = node.parent()?;
        let mut cursor = parent.walk();
        let siblings: Vec<_> = parent
            .named_children(&mut cursor)
            .filter(|c| !c.is_extra())
            .collect();
        (siblings.len() > 1)
            .then(|| siblings.iter().position(|c| *c == node))
            .flatten()
    }

    /// The paths of an import that holds a tree of paths, such as `a::{b, c::{self, d as e}, f::*}`.
    pub fn import_tree(&self, tree: Span, kinds: &ImportTree) -> Vec<ImportPath> {
        let mut found = Vec::new();
        let node = self
            .0
            .root_node()
            .descendant_for_byte_range(tree.start as usize, tree.end as usize);
        if let Some(node) = node {
            import_paths(node, kinds, &mut Vec::new(), &mut found);
        }
        found
    }

    /// The node at `span` has no child: it is one piece of text, with no escape or interpolation.
    pub fn is_plain(&self, span: Span) -> bool {
        self.0
            .root_node()
            .descendant_for_byte_range(span.start as usize, span.end as usize)
            .is_some_and(|n| {
                n.start_byte() == span.start as usize
                    && n.end_byte() == span.end as usize
                    && n.child_count() == 0
            })
    }

    /// The tree holds an error node or a missing node.
    pub fn has_error(&self) -> bool {
        self.0.root_node().has_error()
    }
}

fn span_of(node: tree_sitter::Node<'_>) -> Span {
    Span::new(node.start_byte(), node.end_byte())
}

/// One path of an import tree.
#[derive(Debug, PartialEq, Eq)]
pub struct ImportPath {
    /// The names of the path. The path starts at the packages when the first one is `None`.
    pub names: Vec<Option<Span>>,
    pub end: ImportEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportEnd {
    /// The import binds the last name of the path, or this other name.
    Name(Option<Span>),
    /// The import brings every name of what the path names.
    Glob,
}

fn import_paths(
    node: tree_sitter::Node<'_>,
    kinds: &ImportTree,
    before: &mut Vec<Option<Span>>,
    out: &mut Vec<ImportPath>,
) {
    let kind = node.kind();
    let held = before.len();
    if kind == kinds.list {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if !child.is_extra() {
                import_paths(child, kinds, before, out);
            }
        }
    } else if kind == kinds.group {
        match node.child_by_field_name("path") {
            Some(path) => path_names(path, kinds, before),
            None if held == 0 => before.push(None),
            None => {}
        }
        if let Some(list) = node.child_by_field_name("list") {
            import_paths(list, kinds, before, out);
        }
    } else if kind == kinds.rename {
        if let Some(path) = node.child_by_field_name("path") {
            path_names(path, kinds, before);
            let alias = node.child_by_field_name("alias").map(span_of);
            out.push(ImportPath {
                names: before.clone(),
                end: ImportEnd::Name(alias),
            });
        }
    } else if kind == kinds.glob {
        let mut cursor = node.walk();
        let path = node
            .named_children(&mut cursor)
            .find(|child| !child.is_extra());
        if let Some(path) = path {
            path_names(path, kinds, before);
        }
        out.push(ImportPath {
            names: before.clone(),
            end: ImportEnd::Glob,
        });
    } else {
        path_names(node, kinds, before);
        out.push(ImportPath {
            names: before.clone(),
            end: ImportEnd::Name(None),
        });
    }
    before.truncate(held);
}

/// Add the names of a path node, from the outer to the inner one.
fn path_names(node: tree_sitter::Node<'_>, kinds: &ImportTree, out: &mut Vec<Option<Span>>) {
    if node.kind() != kinds.path {
        out.push(Some(span_of(node)));
        return;
    }
    match node.child_by_field_name("path") {
        Some(path) => path_names(path, kinds, out),
        None if out.is_empty() => out.push(None),
        None => {}
    }
    out.extend(node.child_by_field_name("name").map(|n| Some(span_of(n))));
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
pub struct Query {
    inner: tree_sitter::Query,
    /// The captures of `#adjacent?` of each pattern: only whitespace stands between them.
    adjacent: Vec<Vec<(Slot, Slot)>>,
    /// The `#follows?` and `#touches-before?` predicates of each pattern.
    follows: Vec<Vec<Follows>>,
}

/// `(#follows? @a "(" ",")`: one of these tokens stands before the capture, with no named node
/// between them. `#follows-adjacent?` asks that the token stands right before it, with only
/// whitespace between. A pattern can start at the capture then, which is much faster than a
/// pattern that starts at each of these tokens.
struct Follows {
    capture: Slot,
    tokens: Vec<Box<str>>,
    adjacent: bool,
}

fn follows(predicate: &tree_sitter::QueryPredicate) -> Option<Follows> {
    use tree_sitter::QueryPredicateArg::{Capture, String};
    let adjacent = match &*predicate.operator {
        "follows?" => false,
        "follows-adjacent?" => true,
        _ => return None,
    };
    let [Capture(capture), tokens @ ..] = &*predicate.args else {
        return None;
    };
    let tokens = tokens.iter().map(|token| match token {
        String(token) => Some(token.clone()),
        Capture(_) => None,
    });
    Some(Follows {
        capture: Slot(*capture as usize),
        tokens: tokens.collect::<Option<_>>()?,
        adjacent,
    })
}

impl Follows {
    fn holds(&self, captures: &[tree_sitter::QueryCapture<'_>], text: &str) -> bool {
        let mut nodes = captures
            .iter()
            .filter(|c| c.index as usize == self.capture.0)
            .map(|c| c.node);
        nodes.all(|node| {
            let listed = |b: tree_sitter::Node<'_>| self.tokens.iter().any(|t| **t == *b.kind());
            let mut tokens = std::iter::successors(node.prev_sibling(), |b| b.prev_sibling())
                .filter(|b| !b.is_extra())
                .take_while(|b| !b.is_named());
            if self.adjacent {
                tokens.next().is_some_and(|b| {
                    listed(b) && text[b.end_byte()..node.start_byte()].trim().is_empty()
                })
            } else {
                tokens.any(listed)
            }
        })
    }
}

/// The two captures of `(#adjacent? @a @b)`. The anchor of a query does not see the punctuation
/// that it skips, and this predicate does.
fn adjacent(predicate: &tree_sitter::QueryPredicate) -> Option<(Slot, Slot)> {
    use tree_sitter::QueryPredicateArg::Capture;
    match (&*predicate.operator, &*predicate.args) {
        ("adjacent?", [Capture(a), Capture(b)]) => Some((Slot(*a as usize), Slot(*b as usize))),
        _ => None,
    }
}

impl Query {
    pub fn compile(grammar: &Grammar, text: &str) -> Result<Self, QueryError> {
        let query = tree_sitter::Query::new(&grammar.language, text).map_err(|e| {
            QueryError(format!(
                "line {}, column {}: {}",
                e.row + 1,
                e.column + 1,
                e.message
            ))
        })?;
        let mut pairs = Vec::with_capacity(query.pattern_count());
        let mut before = Vec::new();
        for pattern in 0..query.pattern_count() {
            let mut of_pattern = Vec::new();
            let mut tokens = Vec::new();
            for predicate in query.general_predicates(pattern) {
                if let Some(pair) = adjacent(predicate) {
                    of_pattern.push(pair);
                } else if let Some(follows) = follows(predicate) {
                    tokens.push(follows);
                } else {
                    return Err(QueryError(format!(
                        "pattern {}: unknown predicate or directive #{}",
                        pattern + 1,
                        predicate.operator
                    )));
                }
            }
            before.push(tokens);
            pairs.push(of_pattern);
            if let Some((property, _)) = query.property_predicates(pattern).first() {
                return Err(QueryError(format!(
                    "pattern {}: unknown predicate or directive #{}",
                    pattern + 1,
                    property.key
                )));
            }
        }
        Ok(Self {
            inner: query,
            adjacent: pairs,
            follows: before,
        })
    }

    pub fn pattern_count(&self) -> usize {
        self.inner.pattern_count()
    }

    /// The byte of the query text where a pattern starts.
    pub fn pattern_start(&self, pattern: usize) -> usize {
        self.inner.start_byte_for_pattern(pattern)
    }

    /// Every capture of the query with its name.
    pub fn slots(&self) -> Vec<(Slot, &str)> {
        self.inner
            .capture_names()
            .iter()
            .enumerate()
            .map(|(i, name)| (Slot(i), *name))
            .collect()
    }

    pub fn presence(&self, pattern: usize, slot: Slot) -> Presence {
        use tree_sitter::CaptureQuantifier as Q;
        match self.inner.capture_quantifiers(pattern)[slot.0] {
            Q::Zero => Presence::Absent,
            Q::ZeroOrOne => Presence::Optional,
            Q::One => Presence::Always,
            Q::ZeroOrMore | Q::OneOrMore => Presence::Repeated,
        }
    }

    /// The `#set!` settings of a pattern, as key and value.
    pub fn settings(&self, pattern: usize) -> Vec<(&str, Option<&str>)> {
        self.inner
            .property_settings(pattern)
            .iter()
            .map(|p| (&*p.key, p.value.as_deref()))
            .collect()
    }

    /// Call `each` for every match of the query in `tree`.
    pub fn for_each_match(&self, tree: &Tree, text: &str, each: impl FnMut(Match)) {
        self.for_each_match_at(tree, text, 0, each);
    }

    /// Call `each` for every match of the query in `tree` of `text`, which is a part of a larger
    /// text. `offset` is the place of `text` in that text: the spans of the captures count from it.
    pub fn for_each_match_at(
        &self,
        tree: &Tree,
        text: &str,
        offset: u32,
        mut each: impl FnMut(Match),
    ) {
        let mut cursor = tree_sitter::QueryCursor::new();
        let root = tree.0.root_node();
        let mut matches = cursor.matches(&self.inner, root, text.as_bytes());
        while let Some(found) = matches.next() {
            // A wildcard must not take a comment, which can stand anywhere, for the node that
            // the pattern means.
            if found.captures().iter().any(|c| c.node.is_extra()) {
                continue;
            }
            let follows = &self.follows[found.pattern_index];
            if !follows.iter().all(|f| f.holds(found.captures(), text)) {
                continue;
            }
            let captures: Vec<(Slot, Span)> = found
                .captures()
                .iter()
                // The root of an empty file has no width, and the parser did not make it up.
                .filter(|c| c.node == root || c.node.start_byte() < c.node.end_byte())
                .map(|c| {
                    // The root node starts after the blank lines at the top of the text. What a
                    // query says about the root holds for the whole text.
                    let (start, end) = if c.node == root {
                        (0, text.len())
                    } else {
                        (c.node.start_byte(), c.node.end_byte())
                    };
                    let span = Span::new(start + offset as usize, end + offset as usize);
                    (Slot(c.index as usize), span)
                })
                .collect();
            let found = Match {
                pattern: found.pattern_index,
                captures,
            };
            let touch = |(a, b): &(Slot, Slot)| match (found.first(*a), found.first(*b)) {
                (Some(a), Some(b)) if a.end <= b.start => {
                    let (from, to) = (a.end - offset, b.start - offset);
                    text[from as usize..to as usize].trim().is_empty()
                }
                _ => false,
            };
            if self.adjacent[found.pattern].iter().all(touch) {
                each(found);
            }
        }
    }
}

/// One match of a pattern: its captures in the order of the tree.
///
/// After a syntax error, the parser can go on with a node that it made up: the node has no width,
/// and no name or other part of the code can be read from it. A match holds no capture of such a
/// node, so no caller gets an empty text.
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

    /// The first span that `slot` captured. It is `None` for a capture that the pattern does not
    /// hold, and for a part that the file does not write.
    pub fn first(&self, slot: Slot) -> Option<Span> {
        self.all(slot).next()
    }
}

/// The spans of a declaration with a body, which split its tokens.
#[derive(Clone, Copy, Debug)]
pub struct DigestSpans {
    pub extent: Span,
    pub name: Span,
    /// The name of the type of a member that stands outside it. It is no part of the signature,
    /// as for a member inside its type, so a rename of the type does not change the member.
    pub owner: Option<Span>,
    pub body: Span,
}

/// The digests of one declaration with a body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyDigests {
    /// The first 128 bits of the SHA-256 of the signature tokens, as lowercase hex.
    pub sig: String,
    /// The first 128 bits of the SHA-256 of the body tokens, as lowercase hex.
    pub body: String,
    /// The number of named nodes in the body, comments excluded.
    pub body_tokens: u32,
}

/// The running hashes of one declaration.
struct DigestState {
    sig: Sha256,
    body: Sha256,
    body_tokens: u32,
}

fn hex128(hash: Sha256) -> String {
    use std::fmt::Write;
    hash.finalize()[..16]
        .iter()
        .fold(String::with_capacity(32), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// The walk visits each node once. A token goes to the hash of every declaration whose extent holds
/// it, so nested declarations need no second walk.
fn digest_walk(tree: &tree_sitter::Tree, text: &str, spans: &[DigestSpans]) -> Vec<BodyDigests> {
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|&i| {
        (
            spans[i].extent.start,
            std::cmp::Reverse(spans[i].extent.end),
        )
    });
    let mut states: Vec<DigestState> = spans
        .iter()
        .map(|_| DigestState {
            sig: Sha256::new(),
            body: Sha256::new(),
            body_tokens: 0,
        })
        .collect();
    let bytes = text.as_bytes();
    let mut token = Vec::new();
    // Hash the bytes from `start` to `end` as one token of every active declaration.
    let mut add =
        |states: &mut [DigestState], active: &[usize], kind: &str, start: u32, end: u32| {
            token.clear();
            token.extend_from_slice(kind.as_bytes());
            token.push(0);
            token.extend_from_slice(&(end - start).to_le_bytes());
            token.extend_from_slice(&bytes[start as usize..end as usize]);
            for &i in active {
                let (name, body) = (spans[i].name, spans[i].body);
                let holds = |s: Span| s.start <= start && end <= s.end;
                if holds(name) || spans[i].owner.is_some_and(holds) {
                    continue;
                }
                if body.start <= start && end <= body.end {
                    states[i].body.update(&token);
                } else {
                    states[i].sig.update(&token);
                }
            }
        };
    // The declarations that hold the current node, from the outermost to the innermost.
    let mut active: Vec<usize> = Vec::new();
    let mut next = 0;
    let mut cursor = tree.walk();
    'walk: loop {
        let node = cursor.node();
        let (start, end) = (node.start_byte() as u32, node.end_byte() as u32);
        while active.last().is_some_and(|&i| spans[i].extent.end <= start) {
            active.pop();
        }
        while next < order.len() && spans[order[next]].extent.start <= start {
            if spans[order[next]].extent.end > start {
                active.push(order[next]);
            }
            next += 1;
        }
        let outside = active.is_empty()
            && order
                .get(next)
                .is_none_or(|&i| end <= spans[i].extent.start);
        let mut descend = !outside && !node.kind().contains("comment");
        if descend && !active.is_empty() {
            if node.is_named() {
                for &i in &active {
                    if spans[i].body.start <= start && end <= spans[i].body.end {
                        states[i].body_tokens += 1;
                    }
                }
            }
            if node.child_count() == 0 {
                descend = false;
                if end > start {
                    add(&mut states, &active, node.kind(), start, end);
                }
            } else {
                // Text that no child holds, such as the text around an escape in a string.
                let mut at = start;
                let mut children = node.walk();
                let ends = node
                    .children(&mut children)
                    .map(|c| (c.start_byte(), c.end_byte()));
                for (from, to) in ends.chain([(end as usize, end as usize)]) {
                    let gap = at as usize..from;
                    if text.get(gap).is_some_and(|t| !t.trim().is_empty()) {
                        add(&mut states, &active, node.kind(), at, from as u32);
                    }
                    at = to as u32;
                }
            }
        }
        if descend && cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                continue 'walk;
            }
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    states
        .into_iter()
        .map(|s| BodyDigests {
            sig: hex128(s.sig),
            body: hex128(s.body),
            body_tokens: s.body_tokens,
        })
        .collect()
}
