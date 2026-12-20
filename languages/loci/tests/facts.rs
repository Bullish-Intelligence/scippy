use std::collections::BTreeMap;

use scippy_loci::facts::{
    Change, NoteSource, NotesIndex, Policy, Profile, SourceFacts, Status, WithheldStatus,
};
use scippy_loci::{Settings, analyze_note};
use sha2::{Digest, Sha256};

fn profile() -> Profile {
    Profile {
        format_version: 1,
        extractor_version: 1,
        pack_digests: ["markdown", "markdown_inline", "yaml"]
            .map(|n| (n.into(), format!("sha256:{}", "0".repeat(64))))
            .into(),
    }
}

fn source(path: &str, text: &str) -> SourceFacts {
    SourceFacts {
        path: path.into(),
        text: Some(text.into()),
        sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
        note: Some(analyze_note(text.as_bytes(), &Settings::default())),
        status: Status::Indexed,
    }
}

fn fresh(
    sources: &BTreeMap<String, SourceFacts>,
    attachments: Vec<String>,
    policy: Policy,
) -> NotesIndex {
    NotesIndex::new(
        profile(),
        policy,
        sources.values().cloned().collect(),
        attachments,
    )
    .unwrap()
}

#[test]
fn incremental_matches_clean_after_names_anchors_and_source_changes() {
    let mut sources = BTreeMap::from([
        (
            "A.md".into(),
            source(
                "A.md",
                "[[Late]] [[Dup]] [[Nick]] [[B#Plans]] [[B#^p]] [[pic.png]]\n",
            ),
        ),
        (
            "B.md".into(),
            source("B.md", "---\naliases: [Nick]\n---\n# Plans\n\ntext ^p\n"),
        ),
        ("one/Dup.md".into(), source("one/Dup.md", "# One\n")),
    ]);
    let attachments = vec!["pic.png".into()];
    let mut index = fresh(&sources, attachments.clone(), Policy::default());
    let mut seed = 42u64;
    for step in 0..600 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let n = (seed >> 32) % 8;
        let path = match step % 6 {
            0 => "Late.md".into(),
            1 => format!("folder{n}/Dup.md"),
            2 => "Nick.md".into(),
            _ => "B.md".into(),
        };
        let next = match step % 6 {
            0..=2 if n.is_multiple_of(2) => None,
            0..=2 => Some(source(&path, "# Added\n")),
            3 => Some(source(
                &path,
                &format!("---\naliases: [Nick, 'Nick {n}']\n---\n# Plans\n\n😀 text ^p\r\n"),
            )),
            4 => Some(source(
                &path,
                &format!("prefix {step}\n\n# Schedule\n\nfirst ^p\n\nsecond ^p\n[[Late]]\n"),
            )),
            _ => None,
        };
        let change = Change {
            path: path.clone(),
            base_sha256: sources.get(&path).map(|s| s.sha256.clone()),
            source: next.clone(),
        };
        index
            .update(index.generation(), &profile(), vec![change], None)
            .unwrap();
        match next {
            Some(s) => {
                sources.insert(path, s);
            }
            None => {
                sources.remove(&path);
            }
        }
        let clean = fresh(&sources, attachments.clone(), Policy::default());
        assert_eq!(index.records(), clean.records(), "step {step}");
        assert_eq!(index.sources(), clean.sources(), "step {step}");
        assert_eq!(index.attachments(), clean.attachments(), "step {step}");
    }
}

#[test]
fn failed_batch_and_profile_changes_leave_the_index_unchanged() {
    let a = source("A.md", "[[B]]");
    let mut index = NotesIndex::new(profile(), Policy::default(), vec![a.clone()], vec![]).unwrap();
    let before = index.records().clone();
    let changes = vec![
        Change {
            path: "A.md".into(),
            base_sha256: Some(a.sha256),
            source: None,
        },
        Change {
            path: "B.md".into(),
            base_sha256: Some("wrong".into()),
            source: Some(source("B.md", "# B")),
        },
    ];
    assert!(index.update(1, &profile(), changes, None).is_err());
    assert_eq!(index.records(), &before);
    assert_eq!(index.generation(), 1);
    let mut changed = profile();
    changed.extractor_version = 2;
    assert!(index.update(1, &changed, vec![], None).is_err());
    assert!(index.update(0, &profile(), vec![], None).is_err());
    assert_eq!(index.records(), &before);
}

#[test]
fn attachments_and_unavailable_sources_invalidate_old_results() {
    let a = source("A.md", "[[pic.png]] [[B#Plans]]");
    let b = source("B.md", "# Plans\n");
    let mut index =
        NotesIndex::new(profile(), Policy::default(), vec![a, b.clone()], vec![]).unwrap();
    assert_eq!(index.records()["A.md"][0].state.name(), "missing");
    index
        .update(1, &profile(), vec![], Some(vec!["pic.png".into()]))
        .unwrap();
    assert_eq!(index.records()["A.md"][0].state.name(), "resolved");
    let mut unavailable = b.clone();
    unavailable.status = Status::Unavailable;
    unavailable.note = None;
    unavailable.text = None;
    index
        .update(
            2,
            &profile(),
            vec![Change {
                path: "B.md".into(),
                base_sha256: Some(b.sha256.clone()),
                source: Some(unavailable),
            }],
            None,
        )
        .unwrap();
    assert_eq!(index.records()["A.md"][1].state.name(), "skipped-target");
    index
        .update(
            3,
            &profile(),
            vec![Change {
                path: "B.md".into(),
                base_sha256: Some(b.sha256.clone()),
                source: Some(b),
            }],
            Some(vec![]),
        )
        .unwrap();
    assert_eq!(index.records()["A.md"][0].state.name(), "missing");
    assert_eq!(index.records()["A.md"][1].anchor_state, "resolved");
}

#[test]
fn root_local_precedence_and_atomic_rename_match_clean() {
    let mut sources: BTreeMap<_, _> = [
        source("repo/A.md", "[[B#Plans]]"),
        source("repo/B.md", "# Plans"),
        source("B.md", "# Elsewhere"),
    ]
    .into_iter()
    .map(|s| (s.path.clone(), s))
    .collect();
    let policy = Policy {
        roots: vec![("repo".into(), false)],
        ..Policy::default()
    };
    let mut index = fresh(&sources, vec![], policy.clone());
    assert_eq!(
        index.records()["repo/A.md"][0].target_path.as_deref(),
        Some("repo/B.md")
    );
    let old = sources.remove("repo/B.md").unwrap();
    let next = source("repo/C.md", "# Plans");
    sources.insert(next.path.clone(), next.clone());
    index
        .update(
            1,
            &profile(),
            vec![
                Change {
                    path: old.path,
                    base_sha256: Some(old.sha256),
                    source: None,
                },
                Change {
                    path: next.path.clone(),
                    base_sha256: None,
                    source: Some(next),
                },
            ],
            None,
        )
        .unwrap();
    let clean = fresh(&sources, vec![], policy);
    assert_eq!(index.records(), clean.records());
    assert_eq!(index.sources(), clean.sources());
}

type Edit = Box<dyn Fn(&mut scippy_loci::Note)>;

fn refused(facts: SourceFacts) -> bool {
    NoteSource::parse(facts).is_err()
}

#[test]
fn parser_accepts_indexed_and_withheld_sources() {
    let parsed = NoteSource::parse(source("A.md", "😀 [[B]]")).unwrap();
    assert!(matches!(parsed, NoteSource::Indexed { .. }));
    assert_eq!(parsed.path().as_str(), "A.md");
    assert!(parsed.note().is_some());
    for (status, expected) in [
        (Status::Unavailable, WithheldStatus::Unavailable),
        (Status::Skipped, WithheldStatus::Skipped),
    ] {
        let mut s = source("B.md", "x");
        s.status = status;
        s.text = None;
        s.note = None;
        let parsed = NoteSource::parse(s).unwrap();
        assert!(matches!(&parsed, NoteSource::Withheld { status, .. } if *status == expected));
        assert!(parsed.note().is_none());
    }
}

#[test]
fn parser_refuses_invalid_hashes() {
    let mut s = source("A.md", "hello");
    s.sha256 = "0".repeat(64);
    assert!(refused(s));
    for bad in ["", "abc", &"g".repeat(64), &"A".repeat(64), &"a".repeat(65)] {
        let mut s = source("A.md", "hello");
        s.sha256 = bad.into();
        assert!(refused(s), "{bad}");
    }
    let mut s = source("A.md", "hello");
    s.status = Status::Skipped;
    s.text = None;
    s.note = None;
    s.sha256 = "xyz".into();
    assert!(refused(s));
}

#[test]
fn parser_refuses_invalid_paths() {
    for bad in ["../A.md", "/A.md", "", "a/../../b.md"] {
        assert!(refused(source(bad, "hello")), "{bad}");
    }
}

#[test]
fn parser_refuses_bad_spans() {
    let text = "😀 [[B]] #tag\n# Head\n";
    let base = source("A.md", text);
    let note = base.note.clone().unwrap();
    assert!(!note.relations.is_empty() && !note.anchors.is_empty() && !note.tags.is_empty());
    let cases: Vec<(&str, Edit)> = vec![
        (
            "reversed relation",
            Box::new(|n| n.relations[0].span = (8, 5)),
        ),
        ("empty relation", Box::new(|n| n.relations[0].span = (5, 5))),
        (
            "range relation",
            Box::new(|n| n.relations[0].span = (5, 999)),
        ),
        ("split relation", Box::new(|n| n.relations[0].span = (1, 8))),
        ("reversed anchor", Box::new(|n| n.anchors[0].span = (8, 5))),
        ("range anchor", Box::new(|n| n.anchors[0].span = (0, 999))),
        ("split anchor", Box::new(|n| n.anchors[0].span = (2, 8))),
        ("reversed tag", Box::new(|n| n.tags[0].span = (12, 10))),
        ("range tag", Box::new(|n| n.tags[0].span = (10, 999))),
        ("split tag", Box::new(|n| n.tags[0].span = (1, 12))),
        (
            "reversed alias",
            Box::new(|n| n.aliases.push(("x".into(), 8, 5))),
        ),
        (
            "range alias",
            Box::new(|n| n.aliases.push(("x".into(), 5, 999))),
        ),
        (
            "split alias",
            Box::new(|n| n.aliases.push(("x".into(), 1, 8))),
        ),
        ("length", Box::new(|n| n.len += 1)),
    ];
    for (name, edit) in cases {
        let mut s = base.clone();
        edit(s.note.as_mut().unwrap());
        assert!(refused(s), "{name}");
    }
    let mut s = base;
    let part = s.note.as_mut().unwrap().relations[0].span;
    s.note.as_mut().unwrap().relations[0].parts = Some(((part.0, part.1 + 1), (part.0, part.0)));
    assert!(refused(s));
}

#[test]
fn parser_refuses_withheld_sources_with_text_or_facts() {
    for status in [Status::Unavailable, Status::Skipped] {
        let mut with_text = source("A.md", "hello");
        with_text.status = status;
        with_text.note = None;
        assert!(refused(with_text));
        let mut with_note = source("A.md", "hello");
        with_note.status = status;
        with_note.text = None;
        assert!(refused(with_note));
    }
    let mut missing = source("A.md", "hello");
    missing.text = None;
    assert!(refused(missing));
    let mut missing = source("A.md", "hello");
    missing.note = None;
    assert!(refused(missing));
}

#[test]
fn refused_reset_and_update_leave_the_index_unchanged() {
    let a = source("A.md", "[[B]]");
    let mut bad = source("C.md", "😀 [[B]]");
    bad.note.as_mut().unwrap().relations[0].span = (1, 8);
    assert!(
        NotesIndex::new(
            profile(),
            Policy::default(),
            vec![a.clone(), bad.clone()],
            vec![]
        )
        .is_err()
    );
    let mut index = NotesIndex::new(profile(), Policy::default(), vec![a.clone()], vec![]).unwrap();
    let records = index.records().clone();
    let sources = index.sources().clone();
    let changes = vec![
        Change {
            path: "A.md".into(),
            base_sha256: Some(a.sha256.clone()),
            source: Some(source("A.md", "# Changed")),
        },
        Change {
            path: "C.md".into(),
            base_sha256: None,
            source: Some(bad),
        },
    ];
    assert!(index.update(1, &profile(), changes, None).is_err());
    assert_eq!(index.records(), &records);
    assert_eq!(index.sources(), &sources);
    assert_eq!(index.generation(), 1);
    let accepted = Change {
        path: "A.md".into(),
        base_sha256: Some(a.sha256),
        source: Some(source("A.md", "# Changed")),
    };
    assert_eq!(
        index
            .update(1, &profile(), vec![accepted], None)
            .unwrap()
            .generation,
        2
    );
}

#[test]
fn parser_accepts_a_nul_in_an_anchor_name() {
    // `index` accepts a NUL in a heading, a footnote id, and an HTML id. The parser must too:
    // one refused note refuses the whole reset.
    let text = "# a\0b\n\ntext[^f\0]\n\n[^f\0]: x\n\n<a id=\"x\0\">y</a>\n";
    let facts = source("A.md", text);
    let note = facts.note.as_ref().unwrap();
    assert!(note.anchors.iter().any(|a| a.text.contains('\0')));
    assert!(NoteSource::parse(facts.clone()).is_ok());
    let index = NotesIndex::new(
        profile(),
        Policy::default(),
        vec![facts, source("B.md", "[[A]]\n")],
        vec![],
    );
    assert!(index.is_ok());
}

#[test]
fn parser_still_refuses_a_heading_level_out_of_range() {
    let mut s = source("A.md", "# Head\n");
    s.note.as_mut().unwrap().anchors[0].level = 7;
    assert!(refused(s));
}
