//! The key of a publish: a digest of everything that a publish writes.
//!
//! A publish with the same key as the stored revision would write the same rows again, so it
//! can stop. The key covers the facts of the result, not only the SCIP bytes. The facts hold
//! more than the SCIP index: statuses, diagnostics, support inputs, and real paths.

use scippy_core::{
    AnalysisDiagnostic, AnalysisDocument, AnalysisEdge, AnalysisFile, AnalysisInput, AnalysisParts,
    AnalysisReference, AnalysisResult, AnalysisSymbol, InputLoss, LossScope, ReferenceOutcome,
    SymbolId,
};
use sha2::{Digest, Sha256};

use crate::publish::sha256_hex;
use crate::schema::SCHEMA_VERSION;

/// The version of the key format. Change it when the key input changes.
const KEY_VERSION: u32 = 1;

/// A SHA-256 over typed, length-prefixed fields, so no field value can imitate another.
pub(crate) struct Fields(pub(crate) Sha256);

impl Fields {
    pub(crate) fn bytes(&mut self, value: &[u8]) {
        self.0.update((value.len() as u64).to_le_bytes());
        self.0.update(value);
    }

    pub(crate) fn text(&mut self, value: &str) {
        self.bytes(value.as_bytes());
    }

    pub(crate) fn maybe(&mut self, value: Option<&str>) {
        match value {
            Some(value) => {
                self.0.update([1]);
                self.text(value);
            }
            None => self.0.update([0]),
        }
    }

    pub(crate) fn number(&mut self, value: u64) {
        self.0.update(value.to_le_bytes());
    }

    pub(crate) fn span(&mut self, value: Option<(u32, u32)>) {
        match value {
            Some((start, end)) => {
                self.0.update([1]);
                self.number(u64::from(start));
                self.number(u64::from(end));
            }
            None => self.0.update([0]),
        }
    }

    pub(crate) fn flag(&mut self, value: bool) {
        self.0.update([u8::from(value)]);
    }

    pub(crate) fn list(&mut self, values: &[String]) {
        self.number(values.len() as u64);
        for value in values {
            self.text(value);
        }
    }

    pub(crate) fn symbols(&mut self, values: &[SymbolId]) {
        self.number(values.len() as u64);
        for value in values {
            self.text(value);
        }
    }

    /// A symbol record. The key leaves out `decl`: the identity store reads it, and the
    /// facts do not.
    pub(crate) fn symbol(&mut self, symbol: &AnalysisSymbol) {
        let AnalysisSymbol {
            symbol,
            kind,
            display_name,
            implements,
            references,
            decl: _,
        } = symbol;
        self.text(symbol);
        self.text(kind.name());
        self.text(display_name);
        self.symbols(implements);
        self.symbols(references);
    }

    /// A document. The key holds the size of the source and its hash, not the text.
    pub(crate) fn document(&mut self, document: &AnalysisDocument) {
        let AnalysisDocument {
            path,
            language,
            pack,
            identity: _,
            real_path,
            sha256,
            source,
            stale,
            occurrences,
            symbols,
            sites,
        } = document;
        self.text(path.as_str());
        self.text(language);
        self.maybe(pack.as_deref());
        self.maybe(real_path.as_deref());
        self.maybe(sha256.as_deref());
        self.number(source.len() as u64);
        self.flag(*stale);
        self.number(occurrences.len() as u64);
        for o in occurrences {
            let scippy_core::AnalysisOccurrence {
                start,
                end,
                symbol,
                role,
            } = o;
            self.number(u64::from(*start));
            self.number(u64::from(*end));
            self.text(symbol);
            self.text(role.code());
        }
        self.number(symbols.len() as u64);
        for symbol in symbols {
            self.symbol(symbol);
        }
        self.number(sites.len() as u64);
        for site in sites {
            let scippy_core::AnalysisSite {
                symbol,
                kind,
                name,
                anchor,
                extent,
                body,
                container,
            } = site;
            self.text(symbol);
            self.text(kind.code());
            self.text(name);
            self.span(Some(*anchor));
            self.span(Some(*extent));
            self.span(*body);
            self.maybe(container.map(|c| c.to_string()).as_deref());
        }
    }

    pub(crate) fn lost_file(&mut self, file: &AnalysisFile) {
        let AnalysisFile {
            path,
            pack,
            real_path,
            status,
            reason,
            sha256,
        } = file;
        self.text(path);
        self.maybe(pack.as_deref());
        self.maybe(real_path.as_deref());
        self.text(status);
        self.text(reason);
        self.maybe(sha256.as_deref());
    }

    pub(crate) fn reference(&mut self, reference: &AnalysisReference) {
        let AnalysisReference {
            path,
            start,
            end,
            outcome,
            kind,
        } = reference;
        self.text(path);
        self.number(u64::from(*start));
        self.number(u64::from(*end));
        match outcome {
            ReferenceOutcome::Resolved { target, limit } => {
                self.0.update([0]);
                self.text(target);
                self.maybe(limit.map(scippy_core::KeptBound::code));
            }
            ReferenceOutcome::Ambiguous {
                candidates,
                kind,
                unordered,
            } => {
                self.0.update([1]);
                self.list(candidates);
                self.text(kind.code());
                self.0.update([u8::from(*unordered)]);
            }
            ReferenceOutcome::Unresolved { reason } => {
                self.0.update([2]);
                self.text(reason);
            }
            ReferenceOutcome::Bounded { bound } => {
                self.0.update([3]);
                self.text(bound.code());
            }
        }
        self.maybe(kind.map(scippy_core::ReferenceKind::code));
    }

    pub(crate) fn edge(&mut self, edge: &AnalysisEdge) {
        let AnalysisEdge {
            kind,
            path,
            source,
            span,
            reference_span,
            anchor_span,
            link_kind,
            label,
            state,
            anchor_state,
        } = edge;
        self.text(kind);
        self.text(path);
        self.maybe(source.as_deref());
        self.span(Some(*span));
        self.span(*reference_span);
        self.span(*anchor_span);
        self.maybe(link_kind.as_deref());
        self.maybe(label.as_deref());
        self.maybe(state.as_deref());
        self.maybe(anchor_state.as_deref());
    }

    pub(crate) fn diagnostic(&mut self, diagnostic: &AnalysisDiagnostic) {
        let AnalysisDiagnostic {
            severity,
            stage,
            file,
            range,
            code,
            message,
        } = diagnostic;
        self.text(severity.code());
        self.text(stage.code());
        self.maybe(file.as_deref());
        self.span(*range);
        self.text(code);
        self.text(message);
    }

    pub(crate) fn loss(&mut self, loss: &InputLoss) {
        let InputLoss { scope, reason } = loss;
        self.maybe(match scope {
            LossScope::Path(path) => Some(path.as_str()),
            LossScope::Run => None,
        });
        self.text(reason.code());
    }

    pub(crate) fn input(&mut self, input: &AnalysisInput) {
        let AnalysisInput {
            path,
            real_path,
            sha256,
        } = input;
        self.text(path);
        self.maybe(real_path.as_deref());
        self.maybe(sha256.as_deref());
    }
}

/// What a publish writes, besides the analysis result.
pub(crate) struct KeyContext<'a> {
    /// The digest of the input. It holds the tool version, the format version, the root-set key,
    /// the run options, the manifest, and the support files.
    pub input_digest: &'a str,
    /// The documents in the order that the publish inserts them.
    pub documents: &'a [&'a AnalysisDocument],
    /// The SCIP bytes of the same run. The caller encodes them once.
    pub scip: &'a [u8],
    /// The run asked for `--strict`. The revision records it. The key keeps it apart from a
    /// run that did not ask.
    pub strict: bool,
}

/// The key of one publish. It is a lowercase hex SHA-256.
///
/// It covers the tool version, the storage format version, the input digest, the run options,
/// the flags, the SCIP bytes, and every field of the result that a publish writes. The
/// destructuring pattern here has no `..`, and neither has the pattern of
/// `AnalysisResult::parts`. A new field of the result stops the build in `parts` until it joins
/// `AnalysisParts`, and it stops the build here until the key covers it. Add the field to the
/// key, or leave it out on purpose with `field: _`.
pub(crate) fn publish_key(result: &AnalysisResult, context: &KeyContext<'_>) -> String {
    let AnalysisParts {
        documents: _,
        lost_files,
        references,
        edges,
        external_symbols,
        diagnostics,
        input_complete,
        lost_input,
        analysis_exact,
        bounded_references: _,
        tool_version,
        project_root,
        shards,
        options,
        root_mode,
        support_inputs,
    } = result.parts();
    let scip = context.scip;
    let mut f = Fields(Sha256::new());
    f.number(u64::from(KEY_VERSION));
    f.number(SCHEMA_VERSION as u64);
    f.text(tool_version);
    f.text(context.input_digest);
    f.text(&project_root);
    f.text(options);
    f.flag(context.strict);
    f.flag(input_complete);
    f.flag(analysis_exact);
    f.flag(root_mode.is_project_only());
    f.flag(root_mode.is_links_only());
    f.text(&sha256_hex(scip));
    f.number(scip.len() as u64);
    f.list(shards);
    f.section(context.documents, 16, |f, d| f.document(d));
    f.section(lost_files, 1024, Fields::lost_file);
    f.section(references, 4096, Fields::reference);
    f.section(edges, 4096, Fields::edge);
    f.section(external_symbols, 4096, Fields::symbol);
    f.section(diagnostics, 1024, Fields::diagnostic);
    f.section(lost_input, 1024, Fields::loss);
    f.section(support_inputs, 1024, Fields::input);
    sha256_hex_of(&f.0.finalize())
}

/// The most threads that hash a section.
const MAX_THREADS: usize = 8;

impl Fields {
    /// A section of items. Each chunk of `size` items has its own digest, and the section holds
    /// the digests in order. The chunks have a fixed size, so the key does not depend on the
    /// number of threads. The threads read the items and share nothing else.
    fn section<T: Sync>(
        &mut self,
        items: &[T],
        size: usize,
        each: impl Fn(&mut Fields, &T) + Sync,
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        self.number(items.len() as u64);
        let chunks: Vec<&[T]> = items.chunks(size).collect();
        let digest_of = |chunk: &[T]| {
            let mut f = Fields(Sha256::new());
            for item in chunk {
                each(&mut f, item);
            }
            f.0.finalize()
        };
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(MAX_THREADS)
            .min(chunks.len());
        if threads <= 1 {
            for chunk in &chunks {
                self.0.update(digest_of(chunk));
            }
            return;
        }
        let next = AtomicUsize::new(0);
        let mut done: Vec<(usize, _)> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads)
                .map(|_| {
                    scope.spawn(|| {
                        let mut out = Vec::new();
                        loop {
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            let Some(chunk) = chunks.get(index) else {
                                break out;
                            };
                            out.push((index, digest_of(chunk)));
                        }
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|w| w.join().expect("a hashing thread panicked"))
                .collect()
        });
        done.sort_by_key(|(index, _)| *index);
        for (_, digest) in done {
            self.0.update(digest);
        }
    }
}

fn sha256_hex_of(digest: &[u8]) -> String {
    use std::fmt::Write;
    digest
        .iter()
        .fold(String::with_capacity(digest.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}
