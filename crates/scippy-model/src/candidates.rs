//! The candidates of an ambiguous reference.

use std::fmt;
use std::ops::Deref;

use serde::{Deserialize, Serialize};

/// The targets of an ambiguous reference: two or more. No target is an unresolved reference,
/// and one target is a resolved reference. The type makes an ambiguous outcome with fewer than
/// two candidates impossible. Its text form is a plain list, and reading a list with fewer than
/// two items fails.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "Vec<T>")]
pub struct Candidates<T>(Vec<T>);

impl<T: Serialize> Serialize for Candidates<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// A list of fewer than two candidates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooFewCandidates(pub usize);

impl fmt::Display for TooFewCandidates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "an ambiguous reference needs at least two candidates, not {}",
            self.0
        )
    }
}

impl std::error::Error for TooFewCandidates {}

impl<T> Candidates<T> {
    /// The candidates in the given order. A list of fewer than two comes back as the error.
    pub fn new(items: Vec<T>) -> Result<Self, Vec<T>> {
        if items.len() >= 2 {
            Ok(Self(items))
        } else {
            Err(items)
        }
    }

    /// The same candidates, each one changed by `f`. The count stays.
    pub fn map<'a, U>(&'a self, f: impl FnMut(&'a T) -> U) -> Candidates<U> {
        Candidates(self.0.iter().map(f).collect())
    }

    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<T> {
        self.0
    }
}

impl<T> Deref for Candidates<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T> TryFrom<Vec<T>> for Candidates<T> {
    type Error = TooFewCandidates;

    fn try_from(items: Vec<T>) -> Result<Self, TooFewCandidates> {
        Self::new(items).map_err(|items| TooFewCandidates(items.len()))
    }
}

impl<T> From<Candidates<T>> for Vec<T> {
    fn from(candidates: Candidates<T>) -> Self {
        candidates.0
    }
}

impl<'a, T> IntoIterator for &'a Candidates<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fewer_than_two_candidates_do_not_build() {
        assert_eq!(Candidates::<String>::new(vec![]), Err(vec![]));
        assert_eq!(
            Candidates::new(vec!["a".to_owned()]),
            Err(vec!["a".to_owned()])
        );
        let two = Candidates::new(vec!["a".to_owned(), "b".to_owned()]).unwrap();
        assert_eq!(two.len(), 2);
        assert_eq!(two.into_vec(), ["a", "b"]);
    }

    #[test]
    fn the_text_form_is_a_list_and_reading_checks_the_count() {
        let two = Candidates::new(vec!["a".to_owned(), "b".to_owned()]).unwrap();
        let json = serde_json::to_string(&two).unwrap();
        assert_eq!(json, r#"["a","b"]"#);
        assert_eq!(
            serde_json::from_str::<Candidates<String>>(&json).unwrap(),
            two
        );
        for bad in ["[]", r#"["a"]"#] {
            let error = serde_json::from_str::<Candidates<String>>(bad).unwrap_err();
            assert!(error.to_string().contains("at least two"), "{error}");
        }
    }
}
