//! Reference links: `[text][label]`, `[label][]` and `[label]`, with a definition
//! `[label]: path#place "title"` anywhere in the note. The rules are the rules of CommonMark.

use std::collections::HashMap;

use scippy_core::{LinkPlace, LinkStyle};

use crate::{Code, LinkText, destination, end_at, escaped, list_marker, unquoted};

/// The definitions of a note.
#[derive(Default)]
pub(crate) struct Definitions {
    /// The path and the place of each label. `None`: the target is a URL.
    targets: HashMap<String, Option<(String, LinkPlace)>>,
    /// The text of the definitions, in order.
    pub spans: Vec<(usize, usize)>,
}

impl Definitions {
    /// Read the definitions of the text below `body`. Code and HTML hold none. The first
    /// definition of a label wins.
    pub fn new(text: &str, body: usize, code: &Code, html: &[(usize, usize)]) -> Self {
        let mut found = Self::default();
        let mut offset = body;
        // The line before is text of a paragraph, which a definition cannot interrupt.
        let mut paragraph = false;
        let mut quotes = 0;
        // That paragraph started in a list item.
        let mut in_item = false;
        for line in text[body..].split_inclusive('\n') {
            let start = offset;
            offset += line.len();
            if found.spans.last().is_some_and(|s| start < s.1) {
                continue;
            }
            if code.in_block(start) {
                paragraph = false;
                continue;
            }
            let inner = unquoted(line);
            let marker = list_marker(inner);
            let depth = line[..line.len() - inner.len()].matches('>').count();
            let starts_block = !paragraph || depth > quotes || marker.is_some();
            // A lazy line, with less indent or fewer quote marks, underlines no heading.
            let lazy = depth < quotes || (in_item && !inner.starts_with([' ', '\t']));
            let rule = is_rule(inner, paragraph && !lazy);
            if starts_block {
                in_item = marker.is_some();
            }
            quotes = depth;
            let mut content = inner.trim_start();
            if let Some(marker) = marker {
                content = content[marker.len()..].trim_start();
            }
            // Both `unquoted` and `trim_start` leave the end of the line.
            let at = offset - content.len();
            if starts_block
                && (marker.is_some() || inner.len() - inner.trim_start().len() <= 3)
                && end_at(html, at).is_none()
                && let Some((label, target, length)) = definition(&text[at..])
            {
                found.targets.entry(label).or_insert(target);
                found.spans.push((at, at + length));
                paragraph = false;
                continue;
            }
            let trimmed = content.trim();
            let rest = trimmed.trim_start_matches('#');
            let heading = (1..=6).contains(&(trimmed.len() - rest.len()))
                && (rest.is_empty() || rest.starts_with([' ', '\t']));
            // A comment on lines of its own ends where it closes.
            paragraph = !(trimmed.is_empty() || heading || rule || trimmed.ends_with("-->"));
        }
        found
    }

    fn get(&self, label: &str) -> Option<&Option<(String, LinkPlace)>> {
        self.targets.get(&normal_label(label))
    }
}

/// Say whether a line is a thematic break, or the underline of a heading below a paragraph. No
/// paragraph goes on after it.
fn is_rule(line: &str, paragraph: bool) -> bool {
    let text = line.trim_start_matches(' ');
    if line.len() - text.len() > 3 {
        return false;
    }
    let text = text.trim_end();
    let only = |mark: char| !text.is_empty() && text.chars().all(|c| c == mark);
    let broken = ['-', '*', '_'].into_iter().any(|mark| {
        let marks = text.chars().filter(|c| *c == mark).count();
        marks >= 3 && text.chars().all(|c| c == mark || c == ' ' || c == '\t')
    });
    broken || (paragraph && (only('=') || only('-')))
}

/// A label as CommonMark matches it: case folded, and each run of white space is one space.
fn normal_label(label: &str) -> String {
    let words: Vec<&str> = label.split_whitespace().collect();
    // Lower then upper case folds also `ß` and `SS`.
    words.join(" ").to_lowercase().to_uppercase()
}

/// Say whether a line between the first and the last is empty, below its quote marks.
pub(crate) fn holds_empty_line(text: &str) -> bool {
    let mut lines = text.split('\n').skip(1).peekable();
    while let Some(line) = lines.next() {
        if lines.peek().is_some() && unquoted(line).trim().is_empty() {
            return true;
        }
    }
    false
}

/// The text in the brackets that open `text`, when they hold no other bracket and no empty line.
fn bracketed(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('[')?;
    let end = rest
        .match_indices(['[', ']'])
        .find(|(at, _)| !escaped(rest, *at))?;
    let inner = &rest[..end.0];
    (end.1 == "]" && !holds_empty_line(inner)).then_some(inner)
}

/// A label that a definition can have. `[^1]` is a footnote.
fn is_label(label: &str) -> bool {
    !label.trim().is_empty() && !label.starts_with('^') && label.len() <= 999
}

/// The definition at the start of `text`: its label, its target and its length.
#[allow(clippy::type_complexity)]
fn definition(text: &str) -> Option<(String, Option<(String, LinkPlace)>, usize)> {
    let label = bracketed(text).filter(|l| is_label(l))?;
    let rest = text[label.len() + 2..].strip_prefix(':')?;
    // The target can stand on the next line.
    let blank = |c: char| matches!(c, ' ' | '\t' | '\r');
    let mut rest = rest.trim_start_matches(blank);
    if let Some(next) = rest.strip_prefix('\n') {
        rest = next.trim_start_matches(blank);
    }
    let (target, after) = match rest.strip_prefix('<') {
        Some(angle) => {
            let (target, after) = angle.split_once('>')?;
            (!target.contains('\n')).then_some((target, after))?
        }
        None => {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            // `[key]: [[Note]]` is text with a wikilink.
            (end > 0 && !rest.starts_with("[[")).then(|| rest.split_at(end))?
        }
    };
    let used = |rest: &str| text.len() - rest.len();
    let line_end = |rest: &str| {
        let line = rest.split('\n').next().unwrap_or(rest);
        line.trim().is_empty().then(|| used(rest) + line.len())
    };
    // A title stands on the line of the target or below it, and nothing follows it.
    let spaced = after.starts_with(char::is_whitespace);
    let titled = spaced.then(|| title(after.trim_start()).and_then(line_end));
    let length = titled.flatten().or_else(|| line_end(after))?;
    Some((normal_label(label), destination(target), length))
}

/// The text after the title at the start of `text`.
fn title(text: &str) -> Option<&str> {
    let close = match text.chars().next()? {
        '"' => '"',
        '\'' => '\'',
        '(' => ')',
        _ => return None,
    };
    let inner = &text[1..];
    let (end, _) = inner
        .match_indices(close)
        .find(|(at, _)| !escaped(inner, *at))?;
    (!holds_empty_line(&inner[..end])).then(|| &inner[end + 1..])
}

/// The reference link at `start`. A label with no definition is text.
pub(crate) fn parse_reference(
    text: &str,
    start: usize,
    definitions: &Definitions,
) -> Option<LinkText> {
    if escaped(text, start) {
        return None;
    }
    let first = bracketed(text.get(start..)?)?;
    let mut end = start + first.len() + 2;
    let rest = &text[end..];
    // `[a](url)` is an inline link, also when it is no link to a file. `[[a]]` is a wikilink.
    if rest.starts_with('(') || (text[..start].ends_with('[') && rest.starts_with(']')) {
        return None;
    }
    let label = match bracketed(rest) {
        Some(second) => {
            end += second.len() + 2;
            if second.trim().is_empty() {
                first
            } else {
                second
            }
        }
        None => first,
    };
    if !is_label(label) {
        return None;
    }
    let (path, place) = definitions.get(label)?.clone()?;
    Some(LinkText {
        end,
        style: LinkStyle::Markdown,
        path,
        place,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Markup, code_ranges, find_links};

    /// The text, the path and the place of each link of a note.
    fn links(text: &str) -> Vec<(&str, String, LinkPlace)> {
        let code = code_ranges(text, 0);
        find_links(text, &code, &Markup::new(text, 0, &code))
            .into_iter()
            .map(|l| (&text[l.span.0 as usize..l.span.1 as usize], l.path, l.place))
            .collect()
    }

    fn to(text: &str) -> Vec<(&str, String)> {
        links(text).into_iter().map(|l| (l.0, l.1)).collect()
    }

    fn a(link: &str) -> (&str, String) {
        (link, "a.md".to_owned())
    }

    #[test]
    fn the_three_forms_use_a_definition_anywhere_in_the_note() {
        let text = "[one][x] [X][] ![x] [two][ X ]\n\n[x]: a.md#Top \"a title\"\n";
        let anchor = LinkPlace::Anchor("Top".to_owned());
        let found = links(text);
        assert!(
            found.iter().all(|l| l.1 == "a.md" && l.2 == anchor),
            "{found:?}"
        );
        let spans: Vec<&str> = found.iter().map(|l| l.0).collect();
        assert_eq!(spans, ["[one][x]", "[X][]", "![x]", "[two][ X ]"]);
        assert_eq!(to("[x]: a.md\n\n[x]"), [a("[x]")]);
    }

    #[test]
    fn a_label_matches_with_folded_case_and_collapsed_space() {
        assert_eq!(
            to("[Two\n  Words]\n\n[two words]: a.md"),
            [a("[Two\n  Words]")]
        );
        assert_eq!(to("[ẞ]\n\n[SS]: a.md"), [a("[ẞ]")]);
    }

    #[test]
    fn a_definition_takes_every_form() {
        assert_eq!(
            to("[x]\n\n[x]: <a b.md> 'title'"),
            [("[x]", "a b.md".to_owned())]
        );
        assert_eq!(to("[x]\n\n[x]:\n  a.md\n  (title)\n"), [a("[x]")]);
        assert_eq!(to("[x]\n\n> [x]: a.md\n"), [a("[x]")]);
        assert_eq!(to("[x]\n\n- [x]: a.md\n"), [a("[x]")]);
        assert_eq!(to("# T\n[x]: a.md\n[y]: a.md\n\n[y]"), [a("[y]")]);
        assert_eq!(to("<!-- refs -->\n[x]: a.md\n\n[x]"), [a("[x]")]);
    }

    #[test]
    fn a_definition_follows_a_line_that_ends_a_paragraph() {
        for before in [
            "---",
            "text\n***",
            "_ _ _",
            "- - -",
            "Title\n===",
            "Title\n-",
            "> Title\n> ===",
            "- Title\n  ===",
            "#",
            "## Title",
            "```\ncode\n```",
            "> # Title",
        ] {
            let text = format!("[x]\n\n{before}\n[x]: a.md");
            assert_eq!(to(&text), [a("[x]")], "{before}");
        }
        // Text of a paragraph, also as a lazy line below a quote or a list item.
        for before in [
            "===",
            "text\n**",
            "text\n    ---",
            "> text\n===",
            "- text\n===",
            "####### text",
            "- text",
        ] {
            let text = format!("[x]\n\n{before}\n[x]: a.md");
            assert_eq!(to(&text), [], "{before}");
        }
    }

    #[test]
    fn the_first_definition_wins() {
        assert_eq!(to("[x]\n\n[x]: a.md\n[X]: b.md\n"), [a("[x]")]);
        assert_eq!(to("[x]\n\n[x]: https://x.org\n[x]: b.md\n"), []);
    }

    #[test]
    fn brackets_with_no_definition_are_text() {
        for text in [
            "[x] [a][x] [x][] - [ ] [!note]",
            // A label that has no definition takes the brackets before it.
            "[x][gone]\n\n[x]: a.md",
            // Not a definition: text follows, a paragraph goes on, or it is code or HTML.
            "[x]: a.md and more",
            "text\n[x]: a.md",
            "[x]\n\n```\n[x]: a.md\n```",
            "[x]\n\n    [x]: a.md",
            "[x]\n\n`[x]: a.md`",
            "[x]\n\n<!--\n[x]: a.md\n-->",
            "[x]\n\n[x]:\n",
            "[x]\n\n[x]: a.md \"open",
            // A footnote, an escape, code, and an inline link to a URL.
            "[^1]\n\n[^1]: a.md",
            "\\[x]\n\n[x]: a.md",
            "`[x]` <!-- [x] -->\n\n[x]: a.md",
            "[x](https://x.org)\n\n[x]: a.md",
            "[[@x]]\n\n[@x]: a.md",
        ] {
            assert_eq!(to(text), [], "{text}");
        }
    }

    #[test]
    fn a_wikilink_after_a_colon_stays_a_wikilink() {
        assert_eq!(to("[x]: [[a]]\n"), [("[[a]]", "a".to_owned())]);
    }

    #[test]
    fn a_link_of_another_form_keeps_its_own_target() {
        let text = "[x](b.md) [[x]]\n\n[x]: a.md";
        assert_eq!(
            to(text),
            [("[x](b.md)", "b.md".to_owned()), ("[[x]]", "x".to_owned())]
        );
    }
}
