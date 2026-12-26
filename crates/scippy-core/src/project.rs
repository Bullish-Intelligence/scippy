//! Project discovery: the file walker and the file records.

use std::fs;
use std::path::{Path, PathBuf};

use scippy_model::{
    Diagnostic, InputLoss, InputProblem, LossReason, LostFile, ProjectRelativePath, Severity, Stage,
};

use crate::error::ScippyError;

/// What the walker needs from a language pack: the name and the file test.
pub(crate) trait Router {
    fn id(&self) -> &'static str;
    fn accepts(&self, path: &Path) -> bool;
    /// Say whether the pack takes a file of an extra root. The default follows `accepts`.
    fn accepts_extra(&self, path: &Path) -> bool {
        self.accepts(path)
    }
    /// Say whether the pack wants to enter a directory that the walker ignores by default.
    fn enter_ignored(&self, relative_dir: &str) -> bool {
        let _ = relative_dir;
        false
    }
    /// Say whether the pack hides a directory or a file from every pack.
    fn hidden(&self, relative: &str) -> bool {
        let _ = relative;
        false
    }
}

/// Limits on the input of one indexing run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputLimits {
    /// A file larger than this is skipped with a warning.
    pub max_file_bytes: u64,
    /// The walker stops to accept files of a pack when the accepted files of that pack would
    /// exceed this total. Each pack has its own total, so many notes hide no source file.
    pub max_total_bytes: u64,
}

/// Input limits that the caller fixes. Each field left `None` takes the limit that a prepared
/// pack suggests, and the default when no pack suggests one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LimitOverrides {
    pub max_file_bytes: Option<u64>,
    pub max_total_bytes: Option<u64>,
}

impl LimitOverrides {
    /// The limits of a run: the overrides, then `suggested`, then the default.
    pub fn resolve(self, suggested: Option<InputLimits>) -> InputLimits {
        let suggested = suggested.unwrap_or_default();
        InputLimits {
            max_file_bytes: self.max_file_bytes.unwrap_or(suggested.max_file_bytes),
            max_total_bytes: self.max_total_bytes.unwrap_or(suggested.max_total_bytes),
        }
    }
}

impl InputLimits {
    /// One MiB for a file. Hand-written source is far smaller. The largest mypy file is 413 KB.
    pub const DEFAULT_MAX_FILE_BYTES: u64 = 1024 * 1024;
    /// 32 MiB for all files of one pack.
    pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
}

impl Default for InputLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: Self::DEFAULT_MAX_FILE_BYTES,
            max_total_bytes: Self::DEFAULT_MAX_TOTAL_BYTES,
        }
    }
}

/// Directories that the walker never enters.
/// They hold version-control data, dependencies, or build output.
const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".jj",
    ".devenv",
    ".direnv",
    ".venv",
    "venv",
    "__pycache__",
    "node_modules",
    "target",
];

/// A file that the project owns but that lies outside its root.
#[derive(Clone, Debug)]
pub struct ExtraFile {
    /// The virtual path of the file in the project.
    pub path: ProjectRelativePath,
    /// Where the core reads the file.
    pub real: PathBuf,
    pub size: u64,
}

/// A regular file that the walker saw. A native pack sees all of them, not only its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFile {
    pub path: ProjectRelativePath,
    pub size: u64,
}

/// A file that the walker accepted.
pub(crate) struct FoundFile {
    pub path: ProjectRelativePath,
    /// The index of the pack in the `languages` slice.
    pub pack: usize,
    /// Where to read a file that lies outside the root. `None` for a file below the root.
    pub real: Option<PathBuf>,
}

impl FoundFile {
    /// The path to read the file from.
    pub fn disk_path(&self, root: &Path) -> PathBuf {
        self.real
            .clone()
            .unwrap_or_else(|| root.join(self.path.as_str()))
    }
}

/// The files that the walker routed to a language pack.
pub(crate) struct Discovery {
    /// The canonical project root.
    pub root: PathBuf,
    pub files: Vec<FoundFile>,
    /// Every regular file that the walker saw, whether a pack accepted it or not.
    pub all_files: Vec<ProjectFile>,
    /// Count of all regular files that the walker saw.
    pub files_discovered: usize,
    /// Count of files that a pack accepts and the walker skipped. Each has a diagnostic.
    pub files_skipped: usize,
    pub diagnostics: Vec<Diagnostic>,
    /// The skipped files that have a valid path.
    pub lost: Vec<LostFile>,
    /// The input that the walker lost and that has no lost file row: a folder that it cannot
    /// read, and a name that it cannot use.
    pub losses: Vec<InputLoss>,
}

/// Walk the project in a deterministic order and route each file to one pack.
///
/// The walker never follows symbolic links and never reads file content.
/// `limits` holds the limits of each pack, in the order of `languages`.
/// It skips the output file. It enforces the input limits from the sizes that the file system reports.
pub(crate) fn discover(
    root: &Path,
    output: &Path,
    languages: &[&dyn Router],
    limits: &[InputLimits],
    extra: &[ExtraFile],
) -> Result<Discovery, ScippyError> {
    let invalid = |reason: String| ScippyError::InvalidRoot {
        path: root.to_path_buf(),
        reason,
    };
    let root = fs::canonicalize(root).map_err(|e| invalid(e.to_string()))?;
    if !root.is_dir() {
        return Err(invalid("not a directory".to_string()));
    }
    fs::read_dir(&root).map_err(|e| invalid(e.to_string()))?;

    let mut walk = Walk {
        languages,
        limits,
        budgets: vec![Budget::default(); languages.len()],
        output: absolute_output(output),
        found: Discovery {
            root: root.clone(),
            files: Vec::new(),
            all_files: Vec::new(),
            files_discovered: 0,
            files_skipped: 0,
            diagnostics: Vec::new(),
            lost: Vec::new(),
            losses: Vec::new(),
        },
    };
    walk.directory(&root, "", None, &[]);
    for file in extra {
        let name = file.path.as_str().rsplit('/').next().unwrap_or_default();
        walk.found.files_discovered += 1;
        walk.found.all_files.push(ProjectFile {
            path: file.path.clone(),
            size: file.size,
        });
        walk.route(
            file.path.clone(),
            Path::new(name),
            file.size,
            None,
            Some(file.real.clone()),
        );
    }
    Ok(walk.found)
}

/// Resolve the output path even when the file does not exist yet.
fn absolute_output(output: &Path) -> PathBuf {
    if let Ok(path) = fs::canonicalize(output) {
        return path;
    }
    let name = output.file_name().map(PathBuf::from).unwrap_or_default();
    let parent = match output.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::canonicalize(parent)
        .map(|p| p.join(&name))
        .unwrap_or_else(|_| output.to_path_buf())
}

#[derive(Clone, Default)]
struct Budget {
    /// The sum of the sizes of the accepted files.
    bytes: u64,
    limit_reached: bool,
}

struct Walk<'a> {
    languages: &'a [&'a dyn Router],
    limits: &'a [InputLimits],
    /// What each pack used of its total.
    budgets: Vec<Budget>,
    output: PathBuf,
    found: Discovery,
}

impl Walk<'_> {
    /// `only` names the one pack that owns the files of this directory. The walker entered the
    /// directory for that pack, although it ignores such a directory by default.
    /// `hidden` lists the packs whose own rules hide this directory. A rule of one pack hides
    /// nothing from the others.
    fn directory(&mut self, dir: &Path, prefix: &str, only: Option<usize>, hidden: &[usize]) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                let file = (!prefix.is_empty()).then(|| prefix.trim_end_matches('/').to_string());
                self.lose_folder(
                    Severity::Error,
                    LossReason::UnreadableDirectory,
                    prefix,
                    file,
                    e.to_string(),
                );
                return;
            }
        };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let name = entry.file_name();
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let utf8 = name.to_str();

            let mut hidden = hidden.to_vec();
            if let Some(n) = utf8 {
                let relative = format!("{prefix}{n}");
                hidden.extend(
                    (0..self.languages.len())
                        .filter(|i| !hidden.contains(i) && self.languages[*i].hidden(&relative))
                        .collect::<Vec<_>>(),
                );
                if !hidden.is_empty() && hidden.len() == self.languages.len() {
                    continue;
                }
            }

            if kind.is_dir() {
                let mut owner = only;
                if let Some(n) = utf8.filter(|n| IGNORED_DIRS.contains(n)) {
                    let relative = format!("{prefix}{n}");
                    let wanting = (0..self.languages.len()).find(|&i| {
                        only.is_none_or(|o| o == i) && self.languages[i].enter_ignored(&relative)
                    });
                    if wanting.is_none() {
                        continue;
                    }
                    owner = wanting;
                }
                match utf8 {
                    Some(n) => self.directory(&path, &format!("{prefix}{n}/"), owner, &hidden),
                    None => {
                        self.found.files_skipped += 1;
                        self.lose_folder(
                            Severity::Warning,
                            LossReason::NonUtf8Path,
                            prefix,
                            None,
                            format!("skipped directory with a non-UTF-8 name: {name:?}"),
                        );
                    }
                }
                continue;
            }

            let accepting: Vec<usize> = (0..self.languages.len())
                .filter(|&i| only.is_none_or(|o| o == i) && !hidden.contains(&i))
                .filter(|&i| self.languages[i].accepts(Path::new(&name)))
                .collect();

            if kind.is_symlink() {
                if let (Some(n), false) = (utf8, accepting.is_empty()) {
                    self.found.files_skipped += 1;
                    let pack = (accepting.len() == 1).then(|| self.languages[accepting[0]].id());
                    self.lose_file(
                        format!("{prefix}{n}"),
                        pack,
                        None,
                        LossReason::SymlinkSkipped,
                        Some((
                            Severity::Warning,
                            "symbolic links are not indexed".to_string(),
                        )),
                    );
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            self.found.files_discovered += 1;
            if path == self.output {
                continue;
            }
            if let Some(relative) =
                utf8.and_then(|n| ProjectRelativePath::new(&format!("{prefix}{n}")).ok())
            {
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                self.found.all_files.push(ProjectFile {
                    path: relative,
                    size,
                });
            }
            if accepting.is_empty() {
                continue;
            }
            let Some(n) = utf8 else {
                self.found.files_skipped += 1;
                self.lose_folder(
                    Severity::Warning,
                    LossReason::NonUtf8Path,
                    prefix,
                    None,
                    format!("skipped file with a non-UTF-8 name: {name:?}"),
                );
                continue;
            };
            let relative = format!("{prefix}{n}");
            let relative = match ProjectRelativePath::new(&relative) {
                Ok(relative) => relative,
                Err(e) => {
                    self.found.files_skipped += 1;
                    self.lose_folder(
                        Severity::Warning,
                        LossReason::InvalidPath,
                        prefix,
                        None,
                        e.to_string(),
                    );
                    continue;
                }
            };
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            self.route(relative, Path::new(&name), size, only, None);
        }
    }

    /// Give a file that the walker saw to the pack that accepts it, within the input limits.
    /// `real` is where to read a file that lies outside the root.
    fn route(
        &mut self,
        relative: ProjectRelativePath,
        name: &Path,
        size: u64,
        only: Option<usize>,
        real: Option<PathBuf>,
    ) {
        let accepting: Vec<usize> = (0..self.languages.len())
            .filter(|&i| only.is_none_or(|o| o == i))
            .filter(|&i| {
                if real.is_some() {
                    self.languages[i].accepts_extra(name)
                } else {
                    self.languages[i].accepts(name)
                }
            })
            .collect();
        if accepting.is_empty() {
            return;
        }
        if accepting.len() > 1 {
            self.found.files_skipped += 1;
            let ids: Vec<_> = accepting.iter().map(|&i| self.languages[i].id()).collect();
            self.lose_file(
                relative.as_str().to_owned(),
                None,
                real.as_deref(),
                LossReason::AmbiguousLanguage,
                Some((
                    Severity::Error,
                    format!("claimed by more than one language pack: {}", ids.join(", ")),
                )),
            );
            return;
        }
        let pack = Some(self.languages[accepting[0]].id());
        let limits = self.limits[accepting[0]];
        if size > limits.max_file_bytes {
            self.found.files_skipped += 1;
            self.lose_file(
                relative.as_str().to_owned(),
                pack,
                real.as_deref(),
                LossReason::FileTooLarge,
                Some((
                    Severity::Warning,
                    format!(
                        "skipped: {size} bytes exceed the limit of {} bytes",
                        limits.max_file_bytes
                    ),
                )),
            );
            return;
        }
        let budget = &mut self.budgets[accepting[0]];
        if budget.limit_reached {
            self.found.files_skipped += 1;
            // The diagnostic of the first file that hit the limit already says that every later
            // file is lost.
            self.lose_file(
                relative.as_str().to_owned(),
                pack,
                real.as_deref(),
                LossReason::InputLimitReached,
                None,
            );
            return;
        }
        if budget.bytes + size > limits.max_total_bytes {
            budget.limit_reached = true;
            self.found.files_skipped += 1;
            self.lose_file(
                relative.as_str().to_owned(),
                pack,
                real.as_deref(),
                LossReason::InputLimitReached,
                Some((
                    Severity::Error,
                    format!(
                        "skipped this file and every later file of the pack {}: its total input would exceed {} bytes",
                        self.languages[accepting[0]].id(),
                        limits.max_total_bytes
                    ),
                )),
            );
            return;
        }
        budget.bytes += size;
        self.found.files.push(FoundFile {
            path: relative,
            pack: accepting[0],
            real,
        });
    }

    /// Record a skipped file that has a valid path, and the diagnostic that reports it. The
    /// code of the diagnostic is the reason. `warning` is `None` only for a file that an earlier
    /// diagnostic covers.
    fn lose_file(
        &mut self,
        path: String,
        pack: Option<&'static str>,
        real: Option<&Path>,
        reason: LossReason,
        warning: Option<(Severity, String)>,
    ) {
        if let Some((severity, message)) = warning {
            self.found.diagnostics.push(Diagnostic {
                severity,
                stage: Stage::Discover,
                file: Some(path.clone()),
                range: None,
                code: reason.code(),
                message,
            });
        }
        self.found.lost.push(LostFile {
            path,
            pack: pack.map(str::to_owned),
            real_path: real.map(|p| p.to_string_lossy().into_owned()),
            reason,
            sha256: None,
        });
    }

    /// Record input that the walker lost below the folder `prefix` (`""` for the project root,
    /// else a path that ends in `/`), and the diagnostic that reports it. The loss lies at the
    /// folder. It lies in the run when the folder is not a valid project path.
    fn lose_folder(
        &mut self,
        severity: Severity,
        reason: LossReason,
        prefix: &str,
        file: Option<String>,
        message: String,
    ) {
        let scope = InputLoss::at_text(prefix.trim_end_matches('/'), reason).scope;
        let (diagnostic, loss) =
            InputProblem::new(severity, Stage::Discover, reason, scope, file, message).into_parts();
        self.found.diagnostics.push(diagnostic);
        self.found.losses.push(loss);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lost files as (path, pack, reason).
    fn lost(found: &Discovery) -> Vec<(&str, Option<&str>, &'static str)> {
        found
            .lost
            .iter()
            .map(|l| (l.path.as_str(), l.pack.as_deref(), l.reason.code()))
            .collect()
    }

    struct Ext(&'static str, &'static str);
    impl Router for Ext {
        fn id(&self) -> &'static str {
            self.0
        }
        fn accepts(&self, path: &Path) -> bool {
            path.extension().is_some_and(|e| e == self.1)
        }
    }

    fn touch(root: &Path, relative: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    #[test]
    fn walks_in_order_and_skips_ignored_directories() {
        let dir = tempfile::tempdir().unwrap();
        for f in [
            "b.py",
            "a.py",
            "pkg/z.py",
            "pkg/y.py",
            "node_modules/x.py",
            ".git/h.py",
            "notes.txt",
        ] {
            touch(dir.path(), f);
        }
        let py = Ext("python", "py");
        let found = discover(
            dir.path(),
            &dir.path().join("index.scip"),
            &[&py],
            &[InputLimits::default(); 3],
            &[],
        )
        .unwrap();
        let paths: Vec<_> = found.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a.py", "b.py", "pkg/y.py", "pkg/z.py"]);
        assert_eq!(found.files_discovered, 5);
        assert!(found.diagnostics.is_empty());
    }

    /// A pack that hides the paths of its own ignore rules.
    struct Hiding(Ext, &'static [&'static str]);
    impl Router for Hiding {
        fn id(&self) -> &'static str {
            self.0.id()
        }
        fn accepts(&self, path: &Path) -> bool {
            self.0.accepts(path)
        }
        fn hidden(&self, relative: &str) -> bool {
            self.1.contains(&relative)
        }
    }

    #[test]
    fn an_ignore_rule_of_one_pack_hides_nothing_from_another_pack() {
        let dir = tempfile::tempdir().unwrap();
        for f in [
            "a.py",
            "b.py",
            "n.md",
            "gen/c.py",
            "gen/deep/m.md",
            "gen/deep/d.py",
        ] {
            touch(dir.path(), f);
        }
        let py = Ext("python", "py");
        let notes = Hiding(Ext("notes", "md"), &["b.py", "gen"]);
        let paths = |packs: &[&dyn Router]| -> Vec<String> {
            let output = dir.path().join("index.scip");
            discover(
                dir.path(),
                &output,
                packs,
                &[InputLimits::default(); 3],
                &[],
            )
            .unwrap()
            .files
            .iter()
            .map(|f| f.path.as_str().to_owned())
            .collect()
        };
        assert_eq!(
            paths(&[&py, &notes]),
            ["a.py", "b.py", "gen/c.py", "gen/deep/d.py", "n.md"]
        );
        assert_eq!(paths(&[&notes]), ["n.md"]);
    }

    #[test]
    fn skips_the_output_file() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "a.scip");
        let scip = Ext("scip", "scip");
        let found = discover(
            dir.path(),
            &dir.path().join("a.scip"),
            &[&scip],
            &[InputLimits::default(); 3],
            &[],
        )
        .unwrap();
        assert!(found.files.is_empty());
    }

    #[test]
    fn reports_ambiguous_files_and_skips_them() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "a.py");
        let (one, two) = (Ext("one", "py"), Ext("two", "py"));
        let found = discover(
            dir.path(),
            &dir.path().join("o.scip"),
            &[&one, &two],
            &[InputLimits::default(); 3],
            &[],
        )
        .unwrap();
        assert!(found.files.is_empty());
        assert_eq!(found.diagnostics[0].code, "ambiguous-language");
        assert_eq!(lost(&found), [("a.py", None, "ambiguous-language")]);
    }

    #[test]
    fn lists_every_regular_file_for_native_packs() {
        let dir = tempfile::tempdir().unwrap();
        for f in ["a.py", "b.png", "sub/c.txt", "node_modules/x.js"] {
            touch(dir.path(), f);
        }
        let py = Ext("python", "py");
        let found = discover(
            dir.path(),
            &dir.path().join("o.scip"),
            &[&py],
            &[InputLimits::default(); 3],
            &[],
        )
        .unwrap();
        let all: Vec<_> = found.all_files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(all, ["a.py", "b.png", "sub/c.txt"]);
        assert_eq!(found.files.len(), 1);
    }

    struct Enter(&'static str, &'static str, bool);
    impl Router for Enter {
        fn id(&self) -> &'static str {
            self.0
        }
        fn accepts(&self, path: &Path) -> bool {
            path.extension().is_some_and(|e| e == self.1)
        }
        fn enter_ignored(&self, relative_dir: &str) -> bool {
            self.2 && relative_dir.ends_with("target")
        }
    }

    #[test]
    fn a_pack_can_enter_an_ignored_folder_for_its_own_files() {
        let dir = tempfile::tempdir().unwrap();
        for f in [
            "target/n.md",
            "target/x.py",
            "a/target/m.md",
            "node_modules/q.md",
        ] {
            touch(dir.path(), f);
        }
        let (md, py) = (Enter("md", "md", true), Enter("py", "py", false));
        let found = discover(
            dir.path(),
            &dir.path().join("o.scip"),
            &[&md, &py],
            &[InputLimits::default(); 3],
            &[],
        )
        .unwrap();
        let paths: Vec<_> = found.files.iter().map(|f| f.path.as_str()).collect();
        // The other pack gets no file below the folder. `node_modules` stays closed.
        assert_eq!(paths, ["a/target/m.md", "target/n.md"]);
    }

    #[cfg(unix)]
    #[test]
    fn skips_symlinks_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "real.py");
        std::os::unix::fs::symlink("real.py", dir.path().join("link.py")).unwrap();
        let py = Ext("python", "py");
        let found = discover(
            dir.path(),
            &dir.path().join("o.scip"),
            &[&py],
            &[InputLimits::default(); 3],
            &[],
        )
        .unwrap();
        assert_eq!(found.files.len(), 1);
        assert_eq!(found.diagnostics[0].code, "symlink-skipped");
        assert_eq!(
            lost(&found),
            [("link.py", Some("python"), "symlink-skipped")]
        );
    }

    #[test]
    fn rejects_a_bad_root() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("o.scip");
        assert!(
            discover(
                &dir.path().join("missing"),
                &out,
                &[],
                &[InputLimits::default(); 3],
                &[]
            )
            .is_err()
        );
        touch(dir.path(), "file.txt");
        assert!(
            discover(
                &dir.path().join("file.txt"),
                &out,
                &[],
                &[InputLimits::default(); 3],
                &[]
            )
            .is_err()
        );
    }

    fn write(root: &Path, relative: &str, bytes: usize) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    #[test]
    fn skips_a_file_over_the_file_limit() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "small.py", 10);
        write(dir.path(), "big.py", 11);
        let py = Ext("python", "py");
        let limits = InputLimits {
            max_file_bytes: 10,
            max_total_bytes: 1000,
        };
        let found = discover(
            dir.path(),
            &dir.path().join("o.scip"),
            &[&py],
            &[limits],
            &[],
        )
        .unwrap();
        let paths: Vec<_> = found.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["small.py"]);
        assert_eq!(found.diagnostics.len(), 1);
        assert_eq!(found.diagnostics[0].code, "file-too-large");
        assert_eq!(lost(&found), [("big.py", Some("python"), "file-too-large")]);
        assert_eq!(found.diagnostics[0].file.as_deref(), Some("big.py"));
    }

    #[test]
    fn stops_at_the_total_limit_in_walk_order() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.py", "b.py", "c.py", "d.py"] {
            write(dir.path(), name, 10);
        }
        let py = Ext("python", "py");
        let limits = InputLimits {
            max_file_bytes: 10,
            max_total_bytes: 25,
        };
        let found = discover(
            dir.path(),
            &dir.path().join("o.scip"),
            &[&py],
            &[limits],
            &[],
        )
        .unwrap();
        let paths: Vec<_> = found.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a.py", "b.py"]);
        // One diagnostic names the first file that the walker dropped.
        assert_eq!(found.diagnostics.len(), 1);
        assert_eq!(found.diagnostics[0].code, "input-limit-reached");
        // The file that hit the limit and every later file have a row.
        let reasons: Vec<_> = lost(&found).into_iter().map(|l| (l.0, l.2)).collect();
        assert_eq!(
            reasons,
            [
                ("c.py", "input-limit-reached"),
                ("d.py", "input-limit-reached")
            ]
        );
        assert_eq!(found.files_skipped, found.lost.len());
        assert_eq!(found.diagnostics[0].severity, Severity::Error);
        assert_eq!(found.diagnostics[0].file.as_deref(), Some("c.py"));
    }

    #[test]
    fn each_pack_has_its_own_total() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.md", "b.md", "c.md", "d.py", "e.py"] {
            write(dir.path(), name, 10);
        }
        let (md, py) = (Ext("notes", "md"), Ext("python", "py"));
        let limits = InputLimits {
            max_file_bytes: 10,
            max_total_bytes: 20,
        };
        let output = dir.path().join("o.scip");
        let found = discover(dir.path(), &output, &[&md, &py], &[limits; 2], &[]).unwrap();
        let paths: Vec<_> = found.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a.md", "b.md", "d.py", "e.py"]);
        assert_eq!(
            lost(&found),
            [("c.md", Some("notes"), "input-limit-reached")]
        );
        // And its own limits.
        let more = InputLimits {
            max_total_bytes: 30,
            ..limits
        };
        let found = discover(dir.path(), &output, &[&md, &py], &[more, limits], &[]).unwrap();
        assert_eq!(found.files.len(), 5);
    }
}
