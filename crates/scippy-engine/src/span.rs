//! A byte span in the text of one file.

/// A half-open byte span. The parser makes every span from the text that it parsed, so a span
/// always lies inside that text and on character boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub(crate) fn new(start: usize, end: usize) -> Self {
        Self {
            start: start as u32,
            end: end as u32,
        }
    }

    /// The span holds `other`, which can be the same span.
    pub fn contains(self, other: Span) -> bool {
        self.start <= other.start && other.end <= self.end
    }

    /// The span holds the byte at `at`.
    pub fn holds(self, at: u32) -> bool {
        self.start <= at && at < self.end
    }

    pub fn len(self) -> u32 {
        self.end - self.start
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// The spans, sorted, with the overlapping ones joined.
pub(crate) fn disjoint(spans: &[Span]) -> Vec<Span> {
    let mut sorted = spans.to_vec();
    sorted.sort();
    let mut out: Vec<Span> = Vec::new();
    for span in sorted {
        match out.last_mut() {
            Some(last) if span.start < last.end => last.end = last.end.max(span.end),
            _ => out.push(span),
        }
    }
    out
}

/// The one of the disjoint spans that holds `span`.
pub(crate) fn containing(disjoint: &[Span], span: Span) -> Option<Span> {
    let after = disjoint.partition_point(|s| s.start <= span.start);
    let found = *disjoint.get(after.checked_sub(1)?)?;
    found.contains(span).then_some(found)
}
