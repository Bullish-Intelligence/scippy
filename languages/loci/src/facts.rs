//! Source-bound note facts and incremental resolution. This interface does not scan Markdown.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use scippy_core::ProjectRelativePath;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Classified, Note, Record, Settings, Vault};

type Dependency = (String, String);

/// The versions that define the meaning of the supplied facts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub format_version: u32,
    pub extractor_version: u32,
    pub pack_digests: BTreeMap<String, String>,
}

impl Profile {
    fn validate(&self) -> Result<(), String> {
        if self.format_version != 1 || self.extractor_version != 1 {
            return Err("Unsupported note fact version.".into());
        }
        for name in ["markdown", "markdown_inline", "yaml"] {
            let digest = self
                .pack_digests
                .get(name)
                .ok_or("A parser pack digest is missing.")?;
            if !digest.strip_prefix("sha256:").is_some_and(is_hash) {
                return Err("A parser pack digest is invalid.".into());
            }
        }
        Ok(())
    }
}

/// Name-resolution policy. A policy change requires a reset.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    pub case_sensitive: bool,
    pub alias_resolution: bool,
    pub path_links_only: bool,
    pub id_anchors: bool,
    pub roots: Vec<(String, bool)>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            alias_resolution: true,
            path_links_only: false,
            id_anchors: true,
            roots: Vec::new(),
        }
    }
}

/// Availability of a source. Unavailable sources retain their names but have no anchors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Indexed,
    Unavailable,
    Skipped,
}

/// Facts from a trusted language projection, bound to original source bytes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceFacts {
    pub path: String,
    pub sha256: String,
    pub text: Option<String>,
    pub note: Option<Note>,
    #[serde(default)]
    pub status: Status,
}

fn is_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn span(text: &str, range: (usize, usize)) -> Result<(), String> {
    if range.0 >= range.1 || text.get(range.0..range.1).is_none() {
        return Err("A fact has an invalid UTF-8 byte span.".into());
    }
    Ok(())
}

/// A source hash: 64 lowercase hexadecimal digits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceHash(String);

impl SourceHash {
    fn parse(value: &str) -> Result<Self, String> {
        if !is_hash(value) {
            return Err("The source hash is invalid.".into());
        }
        Ok(Self(value.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Note facts whose every span the parser checked against the source text.
/// Only `NoteSource::parse` constructs this type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedNote {
    note: Note,
}

impl ValidatedNote {
    pub fn note(&self) -> &Note {
        &self.note
    }
}

/// Why a source has no text and no facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WithheldStatus {
    Unavailable,
    Skipped,
}

/// A source after the boundary check. Both ingress paths, reset and update, produce it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoteSource {
    Indexed {
        path: ProjectRelativePath,
        hash: SourceHash,
        text: Arc<str>,
        note: ValidatedNote,
    },
    Withheld {
        path: ProjectRelativePath,
        hash: SourceHash,
        status: WithheldStatus,
    },
}

impl NoteSource {
    /// Check transport and source binding. The producer owns semantic correctness.
    pub fn parse(facts: SourceFacts) -> Result<Self, String> {
        let path = ProjectRelativePath::new(&facts.path).map_err(|e| e.to_string())?;
        let hash = SourceHash::parse(&facts.sha256)?;
        let status = match facts.status {
            Status::Indexed => None,
            Status::Unavailable => Some(WithheldStatus::Unavailable),
            Status::Skipped => Some(WithheldStatus::Skipped),
        };
        if let Some(status) = status {
            if facts.note.is_some() || facts.text.is_some() {
                return Err("An unavailable source must contain no facts or text.".into());
            }
            return Ok(Self::Withheld { path, hash, status });
        }
        let text = facts.text.ok_or("Source text is missing.")?;
        let note = facts.note.ok_or("Source facts are missing.")?;
        check_note(&text, &hash, &note)?;
        Ok(Self::Indexed {
            path,
            hash,
            text: text.into(),
            note: ValidatedNote { note },
        })
    }

    pub fn path(&self) -> &ProjectRelativePath {
        match self {
            Self::Indexed { path, .. } | Self::Withheld { path, .. } => path,
        }
    }

    pub fn hash(&self) -> &SourceHash {
        match self {
            Self::Indexed { hash, .. } | Self::Withheld { hash, .. } => hash,
        }
    }

    /// The note facts of an indexed source.
    pub fn note(&self) -> Option<&Note> {
        match self {
            Self::Indexed { note, .. } => Some(note.note()),
            Self::Withheld { .. } => None,
        }
    }

    fn text_len(&self) -> usize {
        match self {
            Self::Indexed { text, .. } => text.len(),
            Self::Withheld { .. } => 0,
        }
    }

    fn is_withheld(&self) -> bool {
        matches!(self, Self::Withheld { .. })
    }
}

fn check_note(text: &str, hash: &SourceHash, note: &Note) -> Result<(), String> {
    if text.len() > 2 * 1024 * 1024 {
        return Err("The note exceeds two mebibytes.".into());
    }
    if format!("{:x}", Sha256::digest(text.as_bytes())) != hash.as_str() {
        return Err("The source hash does not match the text.".into());
    }
    if note.len != text.len() {
        return Err("The source length does not match the facts.".into());
    }
    for anchor in &note.anchors {
        span(text, anchor.span)?;
        // A NUL in an anchor name is legal: `index` accepts it, and so does loci-core.
        if anchor.kind == crate::AnchorKind::Heading && !(1..=6).contains(&anchor.level) {
            return Err("An anchor has an invalid heading level.".into());
        }
    }
    for reference in &note.relations {
        span(text, reference.span)?;
        if let Some((target, anchor)) = reference.parts {
            for part in [target, anchor] {
                if part.0 > part.1
                    || text.get(part.0..part.1).is_none()
                    || part.0 < reference.span.0
                    || part.1 > reference.span.1
                {
                    return Err("A reference part lies outside its source span.".into());
                }
            }
        }
    }
    for (_, start, end) in &note.aliases {
        span(text, (*start, *end))?;
    }
    for tag in &note.tags {
        span(text, tag.span)?;
    }
    Ok(())
}

/// One source replacement or deletion, with an expected previous source hash.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    pub base_sha256: Option<String>,
    pub source: Option<SourceFacts>,
}

/// The records that changed in one atomic index generation.
#[derive(Debug)]
pub struct Update {
    pub generation: u64,
    pub changed: BTreeMap<String, Vec<Record>>,
    pub removed: Vec<String>,
}

/// A reusable resolver over trusted source facts. It owns no files or persistent database.
pub struct NotesIndex {
    profile: Profile,
    policy: Policy,
    sources: BTreeMap<String, NoteSource>,
    attachments: Vec<String>,
    vault: Vault,
    records: BTreeMap<String, Vec<Record>>,
    dependencies: BTreeMap<String, BTreeSet<Dependency>>,
    generation: u64,
}

impl NotesIndex {
    pub fn new(
        profile: Profile,
        policy: Policy,
        sources: Vec<SourceFacts>,
        attachments: Vec<String>,
    ) -> Result<Self, String> {
        profile.validate()?;
        let mut paths = HashSet::new();
        let mut total = 0;
        let mut parsed = Vec::with_capacity(sources.len());
        for facts in sources {
            let source = NoteSource::parse(facts)?;
            total += source.text_len();
            if !paths.insert(source.path().clone()) {
                return Err("A source path occurs twice.".into());
            }
            parsed.push(source);
        }
        if parsed.len() > 50_000 || total > 256 * 1024 * 1024 {
            return Err("The source set exceeds the index limits.".into());
        }
        validate_attachments(&attachments)?;
        let mut roots = HashSet::new();
        for (root, _) in &policy.roots {
            ProjectRelativePath::new(root).map_err(|e| e.to_string())?;
            if root.contains('/') || !roots.insert(root) {
                return Err("A root name is invalid or repeated.".into());
            }
        }
        let sources: BTreeMap<_, _> = parsed
            .into_iter()
            .map(|s| (s.path().as_str().to_string(), s))
            .collect();
        let vault = build_vault(&policy, &sources, &attachments);
        let mut index = Self {
            profile,
            policy,
            sources,
            attachments,
            vault,
            records: BTreeMap::new(),
            dependencies: BTreeMap::new(),
            generation: 1,
        };
        index.resolve(index.sources.keys().cloned().collect());
        Ok(index)
    }

    /// Assign a later generation after a successful reset.
    pub fn set_generation(&mut self, generation: u64) {
        assert!(generation >= self.generation);
        self.generation = generation;
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn profile(&self) -> &Profile {
        &self.profile
    }
    pub fn records(&self) -> &BTreeMap<String, Vec<Record>> {
        &self.records
    }
    pub fn sources(&self) -> &BTreeMap<String, NoteSource> {
        &self.sources
    }
    pub fn attachments(&self) -> &[String] {
        &self.attachments
    }

    /// Apply a validated batch. A refusal leaves the index unchanged.
    pub fn update(
        &mut self,
        base_generation: u64,
        profile: &Profile,
        changes: Vec<Change>,
        attachments: Option<Vec<String>>,
    ) -> Result<Update, String> {
        if base_generation != self.generation {
            return Err("The index generation changed.".into());
        }
        if profile != &self.profile {
            return Err("The source fact profile changed. Reset the index.".into());
        }
        let mut paths = HashSet::new();
        let mut total: usize = self.sources.values().map(NoteSource::text_len).sum();
        let mut count = self.sources.len();
        let mut parsed = Vec::with_capacity(changes.len());
        for change in changes {
            ProjectRelativePath::new(&change.path).map_err(|e| e.to_string())?;
            if !paths.insert(change.path.clone()) {
                return Err("A change path occurs twice.".into());
            }
            let previous = self.sources.get(&change.path);
            if previous.map(|s| s.hash().as_str()) != change.base_sha256.as_deref() {
                return Err("The source hash changed.".into());
            }
            if let Some(old) = previous {
                total -= old.text_len();
                count -= 1;
            }
            let source = match change.source {
                Some(facts) => {
                    let source = NoteSource::parse(facts)?;
                    if source.path().as_str() != change.path {
                        return Err("The change names another source path.".into());
                    }
                    total += source.text_len();
                    count += 1;
                    Some(source)
                }
                None => None,
            };
            parsed.push((change.path, source));
        }
        if total > 256 * 1024 * 1024 || count > 50_000 {
            return Err("The source set exceeds the index limits.".into());
        }
        if let Some(attachments) = &attachments {
            validate_attachments(attachments)?;
        }
        // Status and attachment transitions rebuild the lookup maps conservatively.
        let rebuild = attachments.is_some()
            || parsed.iter().any(|(path, source)| {
                self.sources.get(path).is_some_and(NoteSource::is_withheld)
                    || source.as_ref().is_some_and(NoteSource::is_withheld)
            });
        let mut buckets = BTreeSet::new();
        let mut removed = Vec::new();
        for (path, source) in parsed {
            let old = self.sources.remove(&path);
            if !rebuild {
                buckets.extend(self.vault.update_note(
                    &path,
                    old.as_ref().and_then(NoteSource::note),
                    source.as_ref().and_then(NoteSource::note),
                ));
            }
            match source {
                Some(source) => {
                    self.sources.insert(path, source);
                }
                None => {
                    self.records.remove(&path);
                    self.dependencies.remove(&path);
                    removed.push(path);
                }
            }
        }
        if let Some(attachments) = attachments {
            self.attachments = attachments;
        }
        let dirty = if rebuild {
            self.vault = build_vault(&self.policy, &self.sources, &self.attachments);
            self.sources.keys().cloned().collect()
        } else {
            self.sources
                .keys()
                .filter(|path| {
                    paths.contains(*path)
                        || self
                            .dependencies
                            .get(*path)
                            .is_some_and(|d| !d.is_disjoint(&buckets))
                })
                .cloned()
                .collect()
        };
        let changed = self.resolve(dirty);
        self.generation += 1;
        Ok(Update {
            generation: self.generation,
            changed,
            removed,
        })
    }

    fn resolve(&mut self, dirty: BTreeSet<String>) -> BTreeMap<String, Vec<Record>> {
        let mut changed = BTreeMap::new();
        self.vault.take_dependencies();
        for path in dirty {
            let records = self.sources[&path]
                .note()
                .map_or_else(Vec::new, |note| self.vault.records(&path, note));
            self.dependencies
                .insert(path.clone(), self.vault.take_dependencies());
            self.records.insert(path.clone(), records.clone());
            changed.insert(path, records);
        }
        changed
    }
}

fn validate_attachments(attachments: &[String]) -> Result<(), String> {
    if attachments.len() > 100_000 {
        return Err("The attachment set exceeds the index limit.".into());
    }
    let mut seen = HashSet::new();
    for path in attachments {
        ProjectRelativePath::new(path).map_err(|e| e.to_string())?;
        if !seen.insert(path) {
            return Err("An attachment path occurs twice.".into());
        }
    }
    Ok(())
}

fn build_vault(
    policy: &Policy,
    sources: &BTreeMap<String, NoteSource>,
    attachments: &[String],
) -> Vault {
    let settings = Settings {
        case_sensitive: policy.case_sensitive,
        alias_resolution: policy.alias_resolution,
        path_links_only: policy.path_links_only,
        id_anchors: policy.id_anchors,
        ..Settings::default()
    };
    let classified = Classified {
        sources: sources
            .iter()
            .filter(|(_, s)| !s.is_withheld())
            .map(|(path, _)| path.clone())
            .collect(),
        skipped: sources
            .iter()
            .filter(|(_, s)| s.is_withheld())
            .map(|(path, _)| (path.clone(), 0, 0))
            .collect(),
        link_targets: attachments.to_vec(),
        roots: policy.roots.clone(),
    };
    let notes = sources
        .iter()
        .filter_map(|(path, s)| s.note().map(|n| (path.clone(), n.clone())))
        .collect();
    Vault::new(&settings, &classified, &notes)
}
