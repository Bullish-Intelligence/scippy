//! The settings of the notes of a project: the table `[notes]` of `scippy.toml` in its root.
//!
//! A file and not a flag, because the ids decide which note an annotation belongs to: a run
//! without the flag would give every note another identity.

use std::io::ErrorKind;
use std::path::Path;

use scippy_core::PrepareError;
use serde::Deserialize;

/// The file at the project root that holds the settings.
pub(crate) const FILE: &str = "scippy.toml";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Settings {
    notes: Notes,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct Notes {
    /// The keys of the front matter that can hold the id of a note. The first one with a value
    /// wins. A dot leads into a block: `zettel.id` is the key `id` in the block `zettel`.
    pub id_keys: Vec<String>,
}

impl Default for Notes {
    fn default() -> Self {
        Self {
            id_keys: vec!["loci.id".into(), "id".into()],
        }
    }
}

/// Read the settings of the project at `root`. A file that exists and is not valid fails the run.
pub(crate) fn read(root: &Path) -> Result<Notes, PrepareError> {
    let fail = |message: String| PrepareError {
        pack: "notes".into(),
        message: format!("{FILE}: {message}"),
    };
    let text = match std::fs::read_to_string(root.join(FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Notes::default()),
        Err(error) => return Err(fail(error.to_string())),
    };
    let settings: Settings = toml::from_str(&text).map_err(|error| fail(error.to_string()))?;
    Ok(settings.notes)
}
