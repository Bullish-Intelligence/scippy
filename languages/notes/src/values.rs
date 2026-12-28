//! The values of the front matter: a value of a key or a list item, read from one line. The parts
//! are slices of the line, so each one keeps its place in the note. This is no YAML parser.
//!
//! The rules. A quote opens a quoted part only where a part can start: at the start, or after `[`,
//! `{`, `,` or `:`. So the apostrophe of `it's` opens none. The part closes at the same quote
//! before `,`, `]`, `}`, `#` or the end. A `#` at the start or after white space, outside quotes,
//! starts a comment. But a `#` where an item starts (at the start, or after `[` or `,`) with a
//! name directly after it is text, as people write `[#a, #b]` in Obsidian.

/// The value without its comment and without the white space around it.
pub(crate) fn uncommented(value: &str) -> &str {
    let value = value.trim();
    value[..scan(value).0].trim_end()
}

/// The one item of a value: without its comment and its quotes.
pub(crate) fn scalar(value: &str) -> &str {
    unquote(uncommented(value))
}

/// The items of a value in brackets, else the value as one item. A bracket with no end holds the
/// rest of the line. Empty items are left out.
pub(crate) fn list(value: &str) -> Vec<&str> {
    let value = uncommented(value);
    let inner = value.strip_prefix('[').and_then(|rest| {
        rest.strip_suffix(']')
            .or_else(|| (!rest.contains(']')).then_some(rest))
    });
    let items = match inner {
        Some(inner) => split(inner),
        None => vec![value],
    };
    items
        .into_iter()
        .map(|item| unquote(item.trim()))
        .filter(|item| !item.is_empty())
        .collect()
}

/// The parts of a text between the commas that stand outside quotes.
pub(crate) fn split(text: &str) -> Vec<&str> {
    let mut start = 0;
    let mut parts = Vec::new();
    for comma in scan(text).1 {
        parts.push(&text[start..comma]);
        start = comma + 1;
    }
    parts.push(&text[start..]);
    parts
}

fn unquote(item: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|quote| item.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(item)
}

/// Where the comment of a text starts (else its length), and the commas before it that stand
/// outside quotes.
fn scan(text: &str) -> (usize, Vec<usize>) {
    let mut commas = Vec::new();
    // The last character before the current one that is no white space.
    let mut last: Option<char> = None;
    let mut spaced = true;
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let mut length = c.len_utf8();
        let rest = &text[at + length..];
        match c {
            '"' | '\'' if matches!(last, None | Some('[' | '{' | ',' | ':')) => {
                // The whole quoted part is one step. A quote with no close is text.
                length += closing_quote(rest, c).map_or(0, |close| close + 1);
            }
            '#' if spaced => {
                let item_start = matches!(last, None | Some('[' | ','));
                let named = rest.starts_with(|n: char| !n.is_whitespace() && n != '#');
                if !(item_start && named) {
                    return (at, commas);
                }
            }
            ',' => commas.push(at),
            _ => {}
        }
        spaced = c.is_whitespace();
        if !spaced {
            last = Some(c);
        }
        at += length;
    }
    (text.len(), commas)
}

/// Where the closing quote stands in the text after an opening one.
fn closing_quote(rest: &str, quote: char) -> Option<usize> {
    rest.match_indices(quote).map(|(at, _)| at).find(|at| {
        let after = rest[at + 1..].trim_start();
        after.is_empty() || after.starts_with([',', ']', '}', '#'])
    })
}
