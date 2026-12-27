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

/// Spans with a value each, to find the ones that hold a place without a look at the others. A
/// name can have a binding in every function of a file, and a lookup needs only the few around it.
#[derive(Debug)]
pub(crate) struct Cover<T> {
    /// Sorted by start: the span, the place in the given order, and the value.
    spans: Vec<(Span, usize, T)>,
    /// The largest end of the range of `spans` that each place is the middle of.
    ends: Vec<u32>,
}

impl<T: Copy> Cover<T> {
    pub(crate) fn new(spans: impl IntoIterator<Item = (Span, T)>) -> Self {
        let numbered = spans.into_iter().enumerate();
        let mut spans: Vec<_> = numbered
            .map(|(i, (span, value))| (span, i, value))
            .collect();
        spans.sort_by_key(|(span, i, _)| (span.start, *i));
        let mut ends = vec![0; spans.len()];
        Self::fill(&spans, &mut ends);
        Self { spans, ends }
    }

    fn fill(spans: &[(Span, usize, T)], ends: &mut [u32]) -> u32 {
        if spans.is_empty() {
            return 0;
        }
        let middle = spans.len() / 2;
        let (before, after) = ends.split_at_mut(middle);
        let end = spans[middle]
            .0
            .end
            .max(Self::fill(&spans[..middle], before))
            .max(Self::fill(&spans[middle + 1..], &mut after[1..]));
        after[0] = end;
        end
    }

    /// The values of the spans that hold the byte at `at`, in the order that `new` got them.
    pub(crate) fn holding(&self, at: u32) -> Vec<T> {
        let mut found = Vec::new();
        Self::search(&self.spans, &self.ends, at, &mut found);
        found.sort_unstable_by_key(|(i, _)| *i);
        found.into_iter().map(|(_, value)| value).collect()
    }

    fn search(spans: &[(Span, usize, T)], ends: &[u32], at: u32, found: &mut Vec<(usize, T)>) {
        let middle = spans.len() / 2;
        // No span of the range reaches the place.
        if spans.is_empty() || ends[middle] <= at {
            return;
        }
        Self::search(&spans[..middle], &ends[..middle], at, found);
        let (span, i, value) = spans[middle];
        // A span that starts after the place ends the search: the later ones start there too.
        if span.start <= at {
            if span.holds(at) {
                found.push((i, value));
            }
            Self::search(&spans[middle + 1..], &ends[middle + 1..], at, found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cover_finds_the_spans_that_a_look_at_each_one_finds() {
        let mut seed = 7_usize;
        let mut next = move |below: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 8) % below
        };
        for count in 0..60 {
            // Spans that nest, lie apart, and cross.
            let spans: Vec<Span> = (0..count)
                .map(|_| {
                    let start = next(100);
                    let long = next(4) == 0;
                    Span::new(start, start + next(if long { 100 } else { 8 }))
                })
                .collect();
            let cover = Cover::new(spans.iter().copied().zip(0..));
            for at in 0..200 {
                let each: Vec<usize> = (0..count).filter(|i| spans[*i].holds(at)).collect();
                assert_eq!(cover.holding(at), each, "{at} {spans:?}");
            }
        }
    }
}
