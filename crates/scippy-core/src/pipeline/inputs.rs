//! The manifests and the support files of a run.

use crate::language::{
    DependencyAlias, Engine, LanguagePack, Manifest, NativeManifest, PreparedPack,
};
use crate::project::ExtraFile;
use crate::project::ProjectFile;
use scippy_model::{AnalysisInput, InputProblem, LossReason, ProjectRelativePath, Severity, Stage};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// The bytes of each manifest that the run read, by virtual path.
///
/// The run reads each manifest once, when it hashes the support files. The hash and the parser
/// both use these bytes, so the hash always describes the text that the parser read. A manifest
/// that changes later in the run changes neither.
#[derive(Default)]
pub(super) struct ManifestTexts(HashMap<String, std::io::Result<Vec<u8>>>);

/// The virtual path of the manifest `name` of `folder`.
fn manifest_path(name: &str, folder: &str) -> String {
    if folder.is_empty() {
        name.to_string()
    } else {
        format!("{folder}/{name}")
    }
}

/// Where the core reads the manifest `name` of `folder`: its virtual path and its disk path.
/// A shard is a virtual folder, so its manifest is an extra file with a real path.
pub(super) fn manifest_location(
    root: &Path,
    name: &str,
    folder: &str,
    real: &HashMap<&str, &Path>,
) -> (String, std::path::PathBuf) {
    let virtual_path = manifest_path(name, folder);
    let disk = real
        .get(virtual_path.as_str())
        .map_or_else(|| root.join(&virtual_path), |p| p.to_path_buf());
    (virtual_path, disk)
}

/// The support files of the run, hashed, and the manifests that the run read for the hash.
pub(super) struct SupportInputs {
    /// The list of the inputs, sorted.
    pub inputs: Vec<AnalysisInput>,
    pub manifests: ManifestTexts,
}

/// Hash the support files of the run: the manifests of the packs in the root and in each shard,
/// and the files that each pack names with [`PreparedPack::support_inputs`]. A file that does
/// not exist gets no hash, so its later appearance counts as a change. The list is sorted.
///
/// Each file is read once. A manifest keeps its bytes for [`read_manifests`].
pub(super) fn read_support_inputs(
    root: &Path,
    languages: &[&dyn LanguagePack],
    prepared: &[&dyn PreparedPack],
    shards: &[ProjectRelativePath],
    extra_files: &[ExtraFile],
    all_files: &[ProjectFile],
) -> SupportInputs {
    hash_inputs(
        root,
        languages,
        prepared,
        shards,
        extra_files,
        Some(all_files),
    )
}

/// Hash the files that each pack names with [`PreparedPack::support_inputs`], and no manifest.
/// The fingerprint of a shard uses this list: the project model gives the manifest data that a
/// shard reads, so a manifest needs no hash of its own there.
pub(super) fn read_pack_inputs(
    root: &Path,
    languages: &[&dyn LanguagePack],
    prepared: &[&dyn PreparedPack],
    shards: &[ProjectRelativePath],
    extra_files: &[ExtraFile],
) -> Vec<AnalysisInput> {
    hash_inputs(root, languages, prepared, shards, extra_files, None).inputs
}

fn hash_inputs(
    root: &Path,
    languages: &[&dyn LanguagePack],
    prepared: &[&dyn PreparedPack],
    shards: &[ProjectRelativePath],
    extra_files: &[ExtraFile],
    manifest_files: Option<&[ProjectFile]>,
) -> SupportInputs {
    let real: HashMap<&str, &Path> = extra_files
        .iter()
        .map(|f| (f.path.as_str(), f.real.as_path()))
        .collect();
    // The path of an input maps to the file that holds it, when that file is not below the root.
    let mut inputs: BTreeMap<String, (Option<String>, std::path::PathBuf)> = BTreeMap::new();
    // The paths of the manifests, whose bytes the parser reads later.
    let mut manifest_paths: BTreeSet<String> = BTreeSet::new();
    for (pack, prepared) in languages.iter().zip(prepared) {
        let manifest =
            pack.analysis()
                .and_then(|a| a.manifest_name())
                .or_else(|| match pack.engine() {
                    Some(Engine::Native(native)) => native.manifest_name(),
                    _ => None,
                });
        if let Some(name) = manifest.filter(|_| manifest_files.is_some()) {
            let folders = std::iter::once("").chain(shards.iter().map(ProjectRelativePath::as_str));
            for folder in folders {
                let (path, disk) = manifest_location(root, name, folder, &real);
                let outside =
                    (!disk.starts_with(root)).then(|| disk.to_string_lossy().into_owned());
                manifest_paths.insert(path.clone());
                inputs.insert(path, (outside, disk));
            }
        }
        // The manifests that a native pack reads, wherever they lie.
        for path in manifest_files.map_or_else(Vec::new, |files| prepared.manifest_files(files)) {
            let disk = real
                .get(path.as_str())
                .map_or_else(|| root.join(path.as_str()), |p| p.to_path_buf());
            let outside = (!disk.starts_with(root)).then(|| disk.to_string_lossy().into_owned());
            manifest_paths.insert(path.as_str().to_owned());
            inputs.insert(path.as_str().to_owned(), (outside, disk));
        }
        for file in prepared.support_inputs() {
            let disk = root.join(file);
            match disk.strip_prefix(root) {
                Ok(inside) => {
                    let path = inside
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/");
                    inputs.entry(path).or_insert((None, disk));
                }
                Err(_) => {
                    let path = disk.to_string_lossy().into_owned();
                    inputs.entry(path.clone()).or_insert((Some(path), disk));
                }
            }
        }
    }
    let mut manifests = ManifestTexts::default();
    let inputs = inputs
        .into_iter()
        .map(|(path, (real_path, disk))| {
            // One read gives the hash and, for a manifest, the text that the parser gets.
            let read = std::fs::read(&disk);
            let sha256 = read
                .as_ref()
                .ok()
                .map(|bytes| scippy_model::sha256_hex(bytes));
            if manifest_paths.contains(&path) {
                manifests.0.insert(path.clone(), read);
            }
            AnalysisInput {
                path,
                real_path,
                sha256,
            }
        })
        .collect();
    SupportInputs { inputs, manifests }
}

/// Parse the manifest `name` of the project root and of each shard from the bytes that the hash
/// step read. A folder with no manifest, or with a manifest that the hash step did not read, has
/// none.
pub(super) fn read_manifests(
    texts: &ManifestTexts,
    name: &str,
    shards: &[ProjectRelativePath],
    aliases: &[DependencyAlias],
) -> (Vec<Manifest>, Vec<InputProblem>) {
    let folders = std::iter::once("").chain(shards.iter().map(ProjectRelativePath::as_str));
    let mut manifests = Vec::new();
    let mut problems = Vec::new();
    for folder in folders {
        let virtual_path = manifest_path(name, folder);
        let read = match texts.0.get(&virtual_path) {
            Some(Ok(bytes)) => std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| invalid_utf8()),
            Some(Err(e)) => Err(std::io::Error::new(e.kind(), e.to_string())),
            None => continue,
        };
        match read {
            Ok(text) => manifests.push(Manifest {
                folder: folder.to_string(),
                text,
                aliases: aliases
                    .iter()
                    .filter(|a| a.declaring == folder)
                    .map(|a| (a.name.clone(), a.target.clone()))
                    .collect(),
            }),
            // A folder with no manifest is normal.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => problems.push(InputProblem::at(
                Severity::Warning,
                Stage::Discover,
                LossReason::ManifestError,
                &virtual_path,
                format!("ignored: the manifest cannot be read: {e}"),
            )),
        }
    }
    (manifests, problems)
}

/// The text of each manifest in `paths`, from the bytes that the hash step read, and a problem
/// for each one that cannot be used.
pub(super) fn read_claimed<'a>(
    texts: &'a ManifestTexts,
    paths: &[ProjectRelativePath],
) -> (Vec<NativeManifest<'a>>, Vec<InputProblem>) {
    let mut manifests = Vec::with_capacity(paths.len());
    let mut problems = Vec::new();
    for path in paths {
        let read = match texts.0.get(path.as_str()) {
            Some(Ok(bytes)) => std::str::from_utf8(bytes).map_err(|_| invalid_utf8()),
            Some(Err(e)) => Err(std::io::Error::new(e.kind(), e.to_string())),
            None => Err(std::io::Error::other("the run did not read it")),
        };
        match read {
            Ok(text) => manifests.push(NativeManifest {
                path: path.clone(),
                text,
            }),
            Err(e) => problems.push(InputProblem::at(
                Severity::Warning,
                Stage::Discover,
                LossReason::ManifestError,
                path.as_str(),
                format!("ignored: the manifest cannot be read: {e}"),
            )),
        }
    }
    (manifests, problems)
}

/// The error of a read of a file that holds no valid UTF-8, with the text of the standard
/// library.
fn invalid_utf8() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "stream did not contain valid UTF-8",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(entries: Vec<(&str, std::io::Result<Vec<u8>>)>) -> ManifestTexts {
        ManifestTexts(
            entries
                .into_iter()
                .map(|(path, read)| (path.to_owned(), read))
                .collect(),
        )
    }

    fn shard(path: &str) -> ProjectRelativePath {
        ProjectRelativePath::new(path).unwrap()
    }

    #[test]
    fn a_manifest_parses_from_the_bytes_that_the_hash_step_read() {
        let texts = texts(vec![
            ("pyproject.toml", Ok(b"root".to_vec())),
            ("a/pyproject.toml", Ok(b"shard".to_vec())),
        ]);
        let (manifests, problems) =
            read_manifests(&texts, "pyproject.toml", &[shard("a"), shard("b")], &[]);
        assert!(problems.is_empty());
        let read: Vec<_> = manifests
            .iter()
            .map(|m| (&m.folder[..], &m.text[..]))
            .collect();
        // The folder `b` has no manifest: it is not an error.
        assert_eq!(read, [("", "root"), ("a", "shard")]);
    }

    #[test]
    fn a_manifest_that_cannot_be_read_is_a_problem_with_the_same_text_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad");
        std::fs::write(&bad, [0xff, 0xfe]).unwrap();
        let expected = std::fs::read_to_string(&bad).unwrap_err().to_string();
        let texts = texts(vec![
            ("pyproject.toml", Ok(vec![0xff, 0xfe])),
            (
                "a/pyproject.toml",
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
            ),
        ]);
        let (manifests, problems) = read_manifests(&texts, "pyproject.toml", &[shard("a")], &[]);
        assert!(manifests.is_empty());
        assert_eq!(problems.len(), 2);
        assert!(
            problems[0].diagnostic().message.ends_with(&expected),
            "{}",
            problems[0].diagnostic().message
        );
        assert_eq!(
            problems[1].diagnostic().file.as_deref(),
            Some("a/pyproject.toml")
        );
    }
}
