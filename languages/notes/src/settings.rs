//! The settings of the notes of a project: the table `[notes]` of `scippy.toml`.
//!
//! The ids decide which note an annotation belongs to.

use scippy_core::PrepareError;
use serde::Deserialize;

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

/// Read the table of the notes. A table that is not valid fails the run.
pub(crate) fn parse(table: &toml::Table) -> Result<Notes, PrepareError> {
    table
        .clone()
        .try_into()
        .map_err(|error: toml::de::Error| PrepareError {
            pack: "notes".into(),
            message: format!("scippy.toml: [notes]: {error}"),
        })
}
