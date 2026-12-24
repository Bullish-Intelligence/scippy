//! The document path type.

use std::fmt;

/// A path that breaks the document path rules. It names the path and the rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathError {
    pub path: String,
    pub reason: &'static str,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid document path {:?}: {}", self.path, self.reason)
    }
}

impl std::error::Error for PathError {}

impl fmt::Display for ProjectRelativePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<str> for ProjectRelativePath {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for ProjectRelativePath {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for ProjectRelativePath {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

/// A canonical document path: UTF-8, `/` separators, no empty, `.` or `..` segment.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    bincode::Encode,
    bincode::Decode,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct ProjectRelativePath(String);

impl TryFrom<String> for ProjectRelativePath {
    type Error = PathError;

    fn try_from(path: String) -> Result<Self, PathError> {
        Self::new(&path)
    }
}

impl From<ProjectRelativePath> for String {
    fn from(path: ProjectRelativePath) -> Self {
        path.0
    }
}

impl ProjectRelativePath {
    pub fn new(path: &str) -> Result<Self, PathError> {
        let reason = if path.is_empty() {
            Some("path is empty")
        } else if path.starts_with('/') {
            Some("path is absolute")
        } else if path.contains('\\') {
            Some("path has a backslash")
        } else if path
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
        {
            Some("path has an empty, `.` or `..` segment")
        } else {
            None
        };
        match reason {
            Some(reason) => Err(PathError {
                path: path.to_string(),
                reason,
            }),
            None => Ok(Self(path.to_string())),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_rules() {
        for good in ["a.py", "src/a.py", "src/café/ü.py", "a b/c.py"] {
            assert!(ProjectRelativePath::new(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "/a.py",
            "a//b.py",
            "./a.py",
            "a/./b.py",
            "../a.py",
            "a/../b.py",
            "a/",
            "a\\b.py",
        ] {
            assert!(ProjectRelativePath::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_bad_path_has_the_text_of_the_run_error() {
        let error = ProjectRelativePath::new("a//b").unwrap_err();
        assert_eq!(
            error.to_string(),
            r#"invalid document path "a//b": path has an empty, `.` or `..` segment"#
        );
    }
}
