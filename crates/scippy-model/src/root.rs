//! Which roots a run reads.

use serde::{Deserialize, Serialize};

/// Which roots of a project a run reads.
///
/// A pack can name extra roots: the code repositories of a notes workspace. In
/// [`RootMode::ProjectOnly`], the run reads the project root and nothing else. A pack then
/// ignores every source of an extra root. The vault rules of the project root still apply.
/// In [`RootMode::LinksOnly`], the packs still name the extra roots, but only a native pack
/// reads their files. A pack with a binding engine indexes the project root alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RootMode {
    /// The project root and the extra roots that the packs name.
    #[default]
    All,
    /// The project root only.
    ProjectOnly,
    /// The project root is indexed. The extra roots are link targets: the file lists of the
    /// roots take part in link resolution, and no stack-graph pack parses a file of a root.
    LinksOnly,
}

impl RootMode {
    /// The mode of a run from both flags. The flags exclude each other: `None` when both are set.
    pub fn from_flags(project_root_only: bool, roots_links_only: bool) -> Option<Self> {
        match (project_root_only, roots_links_only) {
            (true, true) => None,
            (true, false) => Some(Self::ProjectOnly),
            (false, true) => Some(Self::LinksOnly),
            (false, false) => Some(Self::All),
        }
    }

    pub fn is_project_only(self) -> bool {
        self == Self::ProjectOnly
    }

    pub fn is_links_only(self) -> bool {
        self == Self::LinksOnly
    }
}
