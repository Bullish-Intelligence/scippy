//! Inline tags, such as `#tag` and `#area/sub`, and the HTML of a note, which holds none.

use scippy_core::{LinkStyle, PackLink};

use crate::{Code, Markup, end_at, escaped, unquoted};

/// The HTML elements that start a block of raw text, which ends at an empty line.
const BLOCKS: &str = " address article aside blockquote body caption center col colgroup dd \
     details dialog dir div dl dt fieldset figcaption figure footer form frame frameset h1 h2 h3 \
     h4 h5 h6 head header hr html iframe legend li link main menu menuitem nav noframes ol \
     optgroup option p param search section summary table tbody td tfoot th thead title tr track \
     ul ";
/// The HTML elements whose block ends at their closing tag.
const VERBATIM: [&str; 4] = ["pre", "script", "style", "textarea"];

/// The HTML of the text below `body`: comments, tags, autolinks and blocks of raw HTML, as byte
/// ranges in the order of the text.
pub(crate) fn html_ranges(text: &str, body: usize, code: &Code) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = body;
    while let Some(found) = text[at..].find('<') {
        let start = at + found;
        at = start + 1;
        if let Some(end) = code.end(start) {
            at = end;
            continue;
        }
        if escaped(text, start) {
            continue;
        }
        let line = text[..start].rfind('\n').map_or(0, |n| n + 1);
        let opens_line = unquoted(&text[line..start]).trim().is_empty();
        if let Some(length) = html_length(&text[start..], opens_line) {
            out.push((start, start + length));
            at = start + length;
        }
    }
    out
}

/// The length of the HTML at the start of `text`, which begins with `<`.
fn html_length(text: &str, opens_line: bool) -> Option<usize> {
    if let Some(comment) = text.strip_prefix("<!--") {
        // A comment that opens a line and never closes holds the rest of the note.
        let end = comment.find("-->").map(|n| n + 7);
        return end.or_else(|| opens_line.then_some(text.len()));
    }
    let name_at = 1 + usize::from(text[1..].starts_with('/'));
    let name: String = text[name_at..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect::<String>()
        .to_ascii_lowercase();
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let after = text[name_at + name.len()..].chars().next();
    let tag = after.is_none_or(|c| c.is_whitespace() || matches!(c, '/' | '>'));
    if opens_line && tag {
        if VERBATIM.contains(&name.as_str()) && name_at == 1 {
            let close = format!("</{name}>");
            let closes = |n: &usize| {
                let found = text.as_bytes().get(*n..*n + close.len());
                found.is_some_and(|f| f.eq_ignore_ascii_case(close.as_bytes()))
            };
            let end = text.match_indices("</").map(|(n, _)| n).find(closes);
            return Some(end.map_or(text.len(), |n| n + close.len()));
        }
        if BLOCKS.contains(&format!(" {name} ")) {
            let mut length = 0;
            for line in text.split_inclusive('\n') {
                if length > 0 && line.trim().is_empty() {
                    break;
                }
                length += line.len();
            }
            return Some(length);
        }
    }
    // A tag or an autolink. A `>` in quotes is a part of a value.
    let mut quote = None;
    let mut newline = false;
    for (at, c) in text.char_indices().skip(1) {
        match (quote, c) {
            (_, '\n') if newline => return None,
            (Some(open), c) if c == open => quote = None,
            (None, '"' | '\'') if tag => quote = Some(c),
            (None, '>') => return Some(at + 1),
            (None, '<') => return None,
            // An autolink holds no white space.
            (None, c) if !tag && c.is_whitespace() => return None,
            _ => {}
        }
        newline = c == '\n' || (newline && c.is_whitespace());
    }
    None
}

/// The targets of the Markdown links, `](…)` and `][…]`, also of a link to a URL.
fn targets(text: &str, code: &Code) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (at, mark) in text.match_indices("](").chain(text.match_indices("][")) {
        if code.end(at).is_some() {
            continue;
        }
        let close = if mark == "](" { b')' } else { b']' };
        let mut depth = 0;
        for (i, byte) in text.bytes().enumerate().skip(at + 2) {
            if byte == b'\n' {
                break;
            }
            if byte == close && depth == 0 {
                out.push((at + 1, i + 1));
                break;
            }
            if close == b')' {
                depth += i32::from(byte == b'(') - i32::from(byte == b')');
            }
        }
    }
    out.sort_unstable();
    out
}

/// A character that a tag can hold. The marks are the accents of a letter written in two parts.
fn in_tag(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '\u{300}'..='\u{36f}')
}

/// The tags of the text of a note, by the rules of Obsidian: each name, and where it starts. A tag
/// holds letters, digits, `_`, `-` and `/`, at least one of which is no digit. Its `#` stands at
/// the start of a line or after white space. Code, HTML, wikilinks, definitions and the targets of
/// links hold none.
pub(crate) fn inline_tags<'t>(
    text: &'t str,
    code: &Code,
    markup: &Markup,
    links: &[PackLink],
) -> Vec<(&'t str, usize)> {
    let wikilinks: Vec<(usize, usize)> = links
        .iter()
        .filter(|l| l.style == LinkStyle::Wiki)
        .map(|l| (l.span.0 as usize, l.span.1 as usize))
        .collect();
    let targets = targets(text, code);
    let mut out = Vec::new();
    for (at, _) in text[markup.body..].match_indices('#') {
        let at = markup.body + at;
        let before = text[..at].chars().next_back();
        if !before.is_none_or(|c| c.is_whitespace() || c == '\u{feff}') {
            continue;
        }
        let rest = &text[at + 1..];
        let name = &rest[..rest.find(|c| !in_tag(c)).unwrap_or(rest.len())];
        let name = name.trim_end_matches('/');
        if !name.chars().any(|c| c != '/' && !c.is_numeric()) {
            continue;
        }
        let hidden = code.end(at).is_some()
            || [
                &markup.html,
                &markup.definitions.spans,
                &wikilinks,
                &targets,
            ]
            .iter()
            .any(|ranges| end_at(ranges, at).is_some());
        if !hidden {
            out.push((name, at + 1));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{code_ranges, find_links};

    fn tags(text: &str) -> Vec<&str> {
        let code = code_ranges(text, 0);
        let markup = Markup::new(text, 0, &code);
        let links = find_links(text, &code, &markup);
        inline_tags(text, &code, &markup, &links)
            .into_iter()
            .map(|(name, at)| {
                assert_eq!(&text[at..at + name.len()], name);
                name
            })
            .collect()
    }

    #[test]
    fn a_tag_stands_at_the_start_of_a_line_or_after_white_space() {
        assert_eq!(
            tags("#a text #area/sub,\t#b-c_d. #1984x #é/ü\n- #e\n> #f\n## #g\n#h"),
            ["a", "area/sub", "b-c_d", "1984x", "é/ü", "e", "f", "g", "h"]
        );
        assert_eq!(
            tags("#_ #y1984 #x/ [see #in](a.md) (x) #y"),
            ["_", "y1984", "x", "in", "y"]
        );
        assert_eq!(tags("#cafe\u{301}"), ["cafe\u{301}"]);
        assert_eq!(tags("a < b #x > c"), ["x"]);
        assert_eq!(tags("<div>\ntext\n\n#after"), ["after"]);
        assert_eq!(tags("<!-- c --> #after <b>#no</b>"), ["after"]);
    }

    #[test]
    fn what_is_no_tag() {
        for text in [
            "#1984 #2026/12 #/ # heading ## two ### ",
            "a#b (#c) \\#d \"#e\" ##f",
            "`#a` `` x #b ``\n\n```\n#c\n```\n\n    #d",
            "https://x.org/#a <https://x.org/?q=#b>",
            "[t](a.md #x) [t](a.md \"see #x\") [t](<a #x.md>) [t](https://x.org \"#x\")",
            "[[Note #x]] ![[Note| #x]] [t][ #x]",
            "[t]: a.md \"see #x\"",
            "<span title=\"a #x\">  <!-- #x -->",
            "<!--\n\n#x\n-->",
            "<!-- #x",
            "<div>\n #x\n</div>",
            "<pre>\n\n #x\n</pre>",
        ] {
            assert_eq!(tags(text), [""; 0], "{text}");
        }
    }
}
