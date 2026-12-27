//! The settings of a project: `scippy.toml` in its root. The table `[code]` belongs to the core,
//! and every other table to the pack with that name.
//!
//! A file and not a flag, because the settings decide what the index holds and which entity an
//! annotation belongs to: a run without the flag would give other facts.

use std::io::ErrorKind;
use std::path::Path;

use scippy_model::{AnalysisInput, sha256_hex};
use serde::Deserialize;

use crate::error::ScippyError;

/// The file at the project root that holds the settings.
const FILE: &str = "scippy.toml";

/// The table of the core.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Code {
    /// The ignore files hide the files of every pack.
    ignore_files: bool,
}

pub(crate) struct Settings {
    pub ignore_files: bool,
    /// The tables of the packs.
    packs: toml::Table,
    /// The hash of the file. `None`: the project has none.
    sha256: Option<String>,
}

impl Settings {
    /// Read the settings of the project at `root`. A file that exists and is not valid fails the
    /// run, and so does a table that is not `[code]` or the name of one of `packs`.
    pub fn read(root: &Path, packs: &[&str]) -> Result<Self, ScippyError> {
        let fail = |message: String| ScippyError::Config(format!("{FILE}: {message}"));
        let bytes = match std::fs::read(root.join(FILE)) {
            Ok(bytes) => Some(bytes),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => None,
            Err(e) => return Err(fail(e.to_string())),
        };
        let text = std::str::from_utf8(bytes.as_deref().unwrap_or_default());
        let text = text.map_err(|e| fail(e.to_string()))?;
        let mut tables: toml::Table = toml::from_str(text).map_err(|e| fail(e.to_string()))?;
        // Serde reads an array as a struct too, so the kind of the value is checked first.
        let table_only = |name: &str, value: &toml::Value| match value.is_table() {
            true => Ok(()),
            false => Err(fail(format!("`{name}` must be a table"))),
        };
        let code = match tables.remove("code") {
            Some(code) => {
                table_only("code", &code)?;
                code.try_into()
                    .map_err(|e: toml::de::Error| fail(format!("[code]: {e}")))?
            }
            None => Code::default(),
        };
        for (name, value) in &tables {
            if !packs.contains(&name.as_str()) {
                return Err(fail(format!("unknown table or key `{name}`")));
            }
            table_only(name, value)?;
        }
        Ok(Self {
            ignore_files: code.ignore_files,
            packs: tables,
            sha256: bytes.map(|bytes| sha256_hex(&bytes)),
        })
    }

    /// The table of a pack, empty when the file has none.
    pub fn table(&self, pack: &str) -> toml::Table {
        let table = self.packs.get(pack).and_then(toml::Value::as_table);
        table.cloned().unwrap_or_default()
    }

    /// The record of the file, also when it does not exist: its later appearance counts.
    pub fn input(&self) -> AnalysisInput {
        AnalysisInput {
            path: FILE.to_owned(),
            sha256: self.sha256.clone(),
        }
    }
}
