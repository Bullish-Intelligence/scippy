//! Inline tags, such as `#tag` and `#area/sub`, and the HTML of a note, which holds none.

use std::sync::LazyLock;

use regex::Regex;
use scippy_core::{LinkStyle, PackLink};

use crate::reference::holds_empty_line;
use crate::{Code, Markup, end_at, escaped};

/// The HTML elements that start a block of raw text, which ends at an empty line.
const BLOCKS: &str = " address article aside blockquote body caption center col colgroup dd \
     details dialog dir div dl dt fieldset figcaption figure footer form frame frameset h1 h2 h3 \
     h4 h5 h6 head header hr html iframe legend li link main menu menuitem nav noframes ol \
     optgroup option p param search section summary table tbody td tfoot th thead title tr track \
     ul ";
/// The HTML elements whose block ends at their closing tag.
const VERBATIM: [&str; 4] = ["pre", "script", "style", "textarea"];
/// An open tag, a closing tag or an autolink at the start of a text, by the syntax of
/// CommonMark. So `i<n then #x ->` is text.
static INLINE: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = concat!(
        r"\A<(?:",
        // An open tag: its name, then each attribute with its value.
        r"[A-Za-z][A-Za-z0-9-]*(?:[ \t\r\n]+[A-Za-z_:][A-Za-z0-9_.:-]*",
        r#"(?:[ \t\r\n]*=[ \t\r\n]*(?:[^ \t\r\n"'=<>`]+|'[^']*'|"[^"]*"))?)*[ \t\r\n]*/?"#,
        // A closing tag.
        r"|/[A-Za-z][A-Za-z0-9-]*[ \t\r\n]*",
        // An autolink: a URL or a mail address.
        r"|[A-Za-z][A-Za-z0-9+.-]{1,31}:[^\x00-\x20<>]*",
        r"|[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]+@[A-Za-z0-9][A-Za-z0-9.-]*",
        r")>",
    );
    Regex::new(pattern).expect("the pattern is valid")
});
/// The characters of a tag: letters, marks, digits, emoji with what joins them, `_`, `-`, `/`.
static NAME: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = concat!(
        r"\A[\p{L}\p{M}\p{N}_/\-",
        r"\p{Extended_Pictographic}\p{Emoji_Modifier}\p{Regional_Indicator}\p{Join_Control}]*",
    );
    Regex::new(pattern).expect("the pattern is valid")
});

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
        // Only white space and quote marks stand before it in its line. A search for the start
        // of the line would read a long line once for each `<`.
        let before = text[..start].trim_end_matches([' ', '\t', '\r', '>']);
        let opens_line = before.is_empty() || before.ends_with(['\n', '\u{feff}']);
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
    let found = INLINE.find(text)?.as_str();
    (!holds_empty_line(found)).then_some(found.len())
}

/// The targets of the Markdown links, `](…)` and `][…]`, also of a link to a URL, in order. One
/// pass matches the marks of each line, so a long line costs no more than its length.
fn targets(text: &str, code: &Code) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut out: Vec<(usize, usize)> = Vec::new();
    // Each open `(`. It holds the start of a target, or nothing for one in the text.
    let mut open = Vec::new();
    // The start of the first `][` that waits for its `]`.
    let mut label = None;
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            b'\n' => {
                open.clear();
                label = None;
            }
            b'(' => {
                let target = at > 0 && bytes[at - 1] == b']' && code.end(at - 1).is_none();
                open.push(target.then_some(at));
            }
            b')' => {
                if let Some(Some(start)) = open.pop() {
                    out.push((start, at + 1));
                }
            }
            b']' => {
                if let Some(start) = label.take() {
                    out.push((start, at + 1));
                }
                if bytes.get(at + 1) == Some(&b'[') && code.end(at).is_none() {
                    label = Some(at + 1);
                }
            }
            _ => {}
        }
    }
    // `end_at` needs ranges that do not overlap.
    out.sort_unstable();
    out.dedup_by(|next, last| {
        let overlaps = next.0 < last.1;
        if overlaps {
            last.1 = last.1.max(next.1);
        }
        overlaps
    });
    out
}

/// The tags of the text of a note, by the rules of Obsidian: each name, and where it starts. A tag
/// holds letters, digits, emoji, `_`, `-` and `/`, at least one of which is no digit. Its `#` stands at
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
        let name = NAME.find(rest).map_or("", |m| m.as_str());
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
    fn a_tag_holds_every_mark_and_emoji() {
        assert_eq!(
            tags("#हिन्दी #ไม้ #🎉 #a/👍🏽 #👨\u{200d}👩\u{200d}👧 #1️⃣ #x\u{2014}y"),
            [
                "हिन्दी",
                "ไม้",
                "🎉",
                "a/👍🏽",
                "👨\u{200d}👩\u{200d}👧",
                "1️⃣",
                "x"
            ]
        );
    }

    #[test]
    fn a_less_than_sign_in_prose_hides_nothing() {
        assert_eq!(tags("if i<n then #x ->"), ["x"]);
        assert_eq!(tags("a<b and #y, a</b c> #z"), ["y", "z"]);
        for text in [
            "<a b c = d e='>' f=\"#no\" />",
            "<a\n  title=\"#no\">",
            "</a >",
            "<x+y:#no>",
            "<me@x.org>",
        ] {
            assert_eq!(
                html_ranges(text, 0, &Code::default()),
                [(0, text.len())],
                "{text}"
            );
        }
    }

    #[test]
    fn a_nested_target_stays_in_the_outer_one() {
        assert_eq!(tags("[t](a.md \"see [x](y) #no\") #yes"), ["yes"]);
        assert_eq!(tags("[t](a.md \"][ ] #no\") (b [u](c) #yes)"), ["yes"]);
    }

    /// A line of marks that never close. A search from each mark to the end of the line would
    /// take minutes here.
    #[test]
    fn a_long_line_of_open_marks_is_read_once() {
        for mark in ["](", "][", "<a ", "<a x='"] {
            let text = mark.repeat(200_000 / mark.len()) + " #x";
            assert!(tags(&text).len() <= 1, "{mark}");
        }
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
