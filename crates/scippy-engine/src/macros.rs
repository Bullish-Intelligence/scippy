//! Calls of macros of the standard library, whose arguments are expressions.
//!
//! The parser gives the text of a macro call as a list of tokens. For a macro that the pack lists,
//! the name of the macro is blanked, and what stays is a unary operator on the arguments: code that
//! the parser reads as all other code, at the same positions. The facts of the file come from that
//! tree. The value of the operator has no type, so the value of the macro call has none.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Deserialize;
use tree_sitter::StreamingIterator;

use crate::span::Span;
use crate::syntax::{Grammar, Tree};

/// A macro call in a macro call is found only when the outer one is opened.
const MAX_ROUNDS: usize = 16;

/// `[macros]` of a pack.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawMacros {
    /// Patterns for the tree of a file.
    query: String,
    /// Patterns for the tree of the arguments of one call.
    arguments: String,
    /// The first words of a path that leads to the standard library.
    roots: Vec<String>,
    /// The first words of a path that stays in the project.
    local: Vec<String>,
    /// The text around the arguments of one call, to see that they parse as an expression.
    around: (String, String),
    /// A file without one of these words declares nothing for other files.
    reach: Vec<String>,
    standard: HashMap<String, Standard>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Standard {
    /// The position of the format string among the arguments.
    text: Option<usize>,
}

pub(crate) struct Macros {
    raw: RawMacros,
    query: tree_sitter::Query,
    arguments: tree_sitter::Query,
}

/// What a file says about which names can be another macro than the standard one.
#[derive(Default)]
pub(crate) struct Others {
    /// The macros that the file declares: they can reach other files.
    pub(crate) declared: HashSet<String>,
    /// The file takes every macro of another package for the whole project.
    pub(crate) project: bool,
    /// The names that the file imports.
    imported: HashSet<String>,
    /// The file takes every name of a package that is not known.
    pub(crate) glob: bool,
}

/// The text and the tree in which the calls are opened.
pub(crate) struct Opened {
    pub(crate) text: String,
    pub(crate) tree: Tree,
    /// The names that format strings read.
    pub(crate) names: Vec<Span>,
    /// The arguments of the opened calls. Each is an expression, but none is the value of its
    /// call.
    pub(crate) arguments: Vec<Span>,
}

/// A change to the text that opens one call.
struct Call {
    arguments: Span,
    blank: Vec<Span>,
    names: Vec<Span>,
}

impl Macros {
    pub(crate) fn new(grammar: &Grammar, raw: RawMacros) -> Result<Self, tree_sitter::QueryError> {
        let query = tree_sitter::Query::new(grammar.language(), &raw.query)?;
        let arguments = tree_sitter::Query::new(grammar.language(), &raw.arguments)?;
        Ok(Self {
            raw,
            query,
            arguments,
        })
    }

    /// The captures of each match, by their names.
    fn matches<'q>(
        query: &'q tree_sitter::Query,
        tree: &Tree,
        text: &str,
    ) -> Vec<BTreeMap<&'q str, Span>> {
        let names = query.capture_names();
        let mut cursor = tree_sitter::QueryCursor::new();
        let mut matches = cursor.matches(query, tree.root(), text.as_bytes());
        let mut found = Vec::new();
        while let Some(m) = matches.next() {
            let captures = m.captures().iter().map(|c| {
                let range = c.node.byte_range();
                (names[c.index as usize], Span::new(range.start, range.end))
            });
            found.push(captures.collect());
        }
        found
    }

    pub(crate) fn can_reach_others(&self, text: &str) -> bool {
        self.raw.reach.iter().any(|word| text.contains(word))
    }

    /// What the patterns for a file find in its tree.
    pub(crate) fn find<'q>(&'q self, tree: &Tree, text: &str) -> Vec<BTreeMap<&'q str, Span>> {
        Self::matches(&self.query, tree, text)
    }

    pub(crate) fn others(&self, text: &str, matches: &[BTreeMap<&str, Span>]) -> Others {
        let mut others = Others::default();
        for found in matches {
            if let Some(name) = found.get("declared") {
                others.declared.insert(slice(text, *name).to_owned());
            }
            if found.contains_key("wild") {
                others.project = true;
            }
            let Some(path) = found.get("use") else {
                continue;
            };
            let path = slice(text, *path).trim_start_matches("::");
            let mut words = path
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .filter(|word| !word.is_empty());
            let first = words.next().unwrap_or_default();
            if self.raw.roots.iter().any(|root| root == first) {
                continue;
            }
            others.imported.extend(
                words
                    .filter(|w| self.raw.standard.contains_key(*w))
                    .map(str::to_owned),
            );
            // A name with a capital letter is a type of the project, not a package.
            others.glob |= path.contains('*')
                && first.starts_with(char::is_lowercase)
                && !self.raw.local.iter().any(|word| word == first);
        }
        others
    }

    /// Open every call of a standard macro. `None`: the file has none. `matches` is what `find`
    /// gave for the file.
    pub(crate) fn open(
        &self,
        grammar: &Grammar,
        tree: &Tree,
        text: &str,
        matches: &[BTreeMap<&str, Span>],
        others: &Others,
        declared: &HashSet<String>,
    ) -> Option<Opened> {
        let mut opened: Option<Opened> = None;
        let mut again = Vec::new();
        for _ in 0..MAX_ROUNDS {
            let (now, now_tree, matches) = match &opened {
                Some(o) => (o.text.as_str(), &o.tree, again.as_slice()),
                None => (text, tree, matches),
            };
            let calls: Vec<Call> = matches
                .iter()
                .filter_map(|found| self.call(grammar, now, found, others, declared))
                .collect();
            if calls.is_empty() {
                break;
            }
            // Only a call in the arguments of an opened one is new to the next round.
            let nested = calls.iter().any(|c| slice(now, c.arguments).contains('!'));
            let mut bytes = now.as_bytes().to_vec();
            let mut blanked = Vec::new();
            let (mut names, mut arguments) = (Vec::new(), Vec::new());
            for call in calls {
                for span in call.blank {
                    let range = span.start as usize..span.end as usize;
                    for byte in &mut bytes[range] {
                        if !matches!(*byte, b'\n' | b'\r') {
                            *byte = b' ';
                        }
                    }
                    blanked.push(span);
                }
                names.extend(call.names);
                arguments.push(call.arguments);
            }
            let next_text = String::from_utf8(bytes).ok()?;
            let next = now_tree.reparse(grammar, now, &next_text, &blanked)?;
            // An error that the text of the file does not have comes from the change.
            if next.has_error() && !tree.has_error() {
                return None;
            }
            again = if nested {
                self.find(&next, &next_text)
            } else {
                Vec::new()
            };
            if let Some(earlier) = opened.take() {
                names.extend(earlier.names);
                arguments.extend(earlier.arguments);
            }
            opened = Some(Opened {
                text: next_text,
                tree: next,
                names,
                arguments,
            });
        }
        opened
    }

    fn call(
        &self,
        grammar: &Grammar,
        text: &str,
        found: &BTreeMap<&str, Span>,
        others: &Others,
        declared: &HashSet<String>,
    ) -> Option<Call> {
        let (path, bang, args) = (found.get("path")?, found.get("bang")?, found.get("args")?);
        let path_text = slice(text, *path);
        let parts: Vec<&str> = path_text
            .split("::")
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        let (first, name) = (*parts.first()?, *parts.last()?);
        let standard = self.raw.standard.get(name)?;
        let by_path = parts.len() > 1 || path_text.starts_with("::");
        if by_path && !self.raw.roots.iter().any(|root| root == first) {
            return None;
        }
        let shadowed = declared.contains(name) || others.imported.contains(name) || others.glob;
        if !by_path && shadowed {
            return None;
        }
        let arguments = slice(text, *args);
        if !arguments.starts_with(['(', '[']) {
            return None;
        }
        // The operator is the `!` of the call: only the name goes.
        let mut blank = vec![Span::new(path.start as usize, bang.start as usize)];

        let (before, after) = &self.raw.around;
        let snippet = format!("{before}{arguments}{after}");
        let tree = Tree::parse(grammar, &snippet).filter(|tree| !tree.has_error())?;
        let in_file = |span: Span| {
            let shift = |at: u32| at as usize - before.len() + args.start as usize;
            Span::new(shift(span.start), shift(span.end))
        };
        let mut values = Vec::new();
        let mut named = HashSet::new();
        let mut comments = Vec::new();
        for found in Self::matches(&self.arguments, &tree, &snippet) {
            comments.extend(found.get("comment").copied());
            values.extend(found.get("value").copied());
            if let Some(name) = found.get("named") {
                // `name = value` in a format call: the name is no variable.
                let rest = &snippet[name.end as usize..];
                let equals = rest.find(|c: char| !c.is_whitespace())?;
                if !rest[equals..].starts_with('=') {
                    return None;
                }
                named.insert(slice(&snippet, *name).to_owned());
                let end = name.end as usize + equals + 1;
                blank.push(in_file(Span::new(name.start as usize, end)));
            }
        }
        values.retain(|value| !comments.contains(value));
        values.sort();
        let mut names = Vec::new();
        if let Some(value) = standard.text.and_then(|at| values.get(at)) {
            let literal = slice(&snippet, *value);
            for (start, end) in format_names(literal) {
                if !named.contains(&literal[start..end]) {
                    let at = value.start as usize;
                    names.push(in_file(Span::new(at + start, at + end)));
                }
            }
        }
        Some(Call {
            arguments: *args,
            blank,
            names,
        })
    }
}

fn slice(text: &str, span: Span) -> &str {
    &text[span.start as usize..span.end as usize]
}

/// Where a format string literal names a variable: `{x}`, `{x:?}` and the `w` of `{:w$}`.
fn format_names(literal: &str) -> Vec<(usize, usize)> {
    let raw = literal.starts_with('r');
    let mut found = Vec::new();
    if !raw && !literal.starts_with('"') {
        return found;
    }
    let bytes = literal.as_bytes();
    let word = |b: u8| b == b'_' || b.is_ascii_alphanumeric() || !b.is_ascii();
    let starts = |b: u8| b == b'_' || b.is_ascii_alphabetic() || !b.is_ascii();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' if !raw => {
                // `\u{41}` holds braces that are no part of the format.
                if literal[at..].starts_with("\\u{") {
                    at += literal[at..].find('}').unwrap_or(1);
                }
                at += 2;
            }
            b'{' if bytes.get(at + 1) == Some(&b'{') => at += 2,
            b'{' => {
                let Some(length) = literal[at..].find('}') else {
                    break;
                };
                let (from, to) = (at + 1, at + length);
                let colon = literal[from..to].find(':').map_or(to, |i| from + i);
                let mut i = from;
                while i < to {
                    if !word(bytes[i]) {
                        i += 1;
                        continue;
                    }
                    let end = (i..to).find(|&j| !word(bytes[j])).unwrap_or(to);
                    let is_argument = i == from && end == colon;
                    let is_count = i > colon && bytes.get(end) == Some(&b'$');
                    if starts(bytes[i]) && (is_argument || is_count) {
                        found.push((i, end));
                    }
                    i = end;
                }
                at = to + 1;
            }
            _ => at += 1,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::format_names;

    fn names(literal: &str) -> Vec<&str> {
        let found = format_names(literal);
        found.into_iter().map(|(s, e)| &literal[s..e]).collect()
    }

    #[test]
    fn a_format_string_names_its_variables() {
        assert_eq!(
            names(r#""{a} {b:?} {{c}} {} {0} {:w$} {d:>e$.f$}""#),
            ["a", "b", "w", "d", "e", "f"]
        );
        assert_eq!(names(r#""\u{41} \"{a}\"""#), ["a"]);
        assert_eq!(names(r##"r#"\{a}"#"##), ["a"]);
        assert_eq!(names("b\"{a}\""), Vec::<&str>::new());
    }
}
