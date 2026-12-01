use super::Fixture;
use crate::group::file_transfer::{
    protocol::{self, MAX_ENTRIES},
    source_trash::{self, TrashPlan, TrashReceipt},
    storage::{
        confined::absolute_directory,
        integrity::NO_CANCEL,
        source::SourceSelection,
        source_move::{
            MOVE_FORMAT,
            captured::{CapturedEntry, Identity, captured_root_digest, identity_tuple},
            journal::{
                Journal, RootPhase, RootRecord, checkpoint_bytes, journal_bytes, quarantine_name,
                trash_token, validate_journal,
            },
            rename::rename_no_replace,
            rename_for_trash,
        },
    },
};
use std::{ffi::OsStr, fs};

#[test]
fn no_replace_rename_never_overwrites_a_collision() {
    let fixture = Fixture::new();
    fixture.write("source/original.txt", b"original");
    fixture.write("source/existing.txt", b"existing");
    let parent = absolute_directory(&fixture.path("source"), false).unwrap();
    let expected = Identity::of(&parent.symlink_metadata("original.txt").unwrap()).unwrap();
    assert!(
        rename_no_replace(
            &parent,
            OsStr::new("original.txt"),
            &parent,
            OsStr::new("existing.txt"),
            &expected
        )
        .is_err()
    );
    assert_eq!(
        fs::read(fixture.path("source/original.txt")).unwrap(),
        b"original"
    );
    assert_eq!(
        fs::read(fixture.path("source/existing.txt")).unwrap(),
        b"existing"
    );
}

#[test]
fn shared_rename_primitive_rejects_parent_path_authority() {
    let fixture = Fixture::new();
    fixture.write("outside.txt", b"unrelated fixture data");
    fs::create_dir(fixture.path("source")).unwrap();
    let parent = absolute_directory(&fixture.0, false).unwrap();
    let outside = Identity::of(&parent.symlink_metadata("outside.txt").unwrap()).unwrap();
    let confined = absolute_directory(&fixture.path("source"), false).unwrap();
    assert!(
        rename_for_trash(
            &confined,
            OsStr::new("../outside.txt"),
            &confined,
            OsStr::new("payload"),
            identity_tuple(&outside)
        )
        .is_err()
    );
    assert_eq!(
        fs::read(fixture.path("outside.txt")).unwrap(),
        b"unrelated fixture data"
    );
    assert!(!fixture.path("source/payload").exists());
}

#[test]
fn duplicate_and_overlapping_cut_roots_are_rejected_without_reading_bytes() {
    let fixture = Fixture::new();
    fixture.write("source/folder/child.txt", b"contents");
    for names in [
        ["source/folder", "source/folder"],
        ["source/folder", "source/folder/child.txt"],
    ] {
        let paths = names
            .iter()
            .map(|name| fixture.path(name))
            .collect::<Vec<_>>();
        let selection = SourceSelection::capture(&paths, &NO_CANCEL).unwrap();
        assert!(selection.cut_root_digest().is_err());
    }
    assert_eq!(
        fs::read(fixture.path("source/folder/child.txt")).unwrap(),
        b"contents"
    );
}

#[test]
fn captured_deep_tree_round_trips_with_normal_json_parser_limits() {
    let fixture = Fixture::new();
    let mut name = "source/r".to_owned();
    for _ in 0..62 {
        name.push_str("/d");
    }
    name.push_str("/f");
    fixture.write(&name, b"deep");
    let selection = SourceSelection::capture(&[fixture.path("source/r")], &NO_CANCEL).unwrap();
    let captured = CapturedEntry::from_source(&selection.roots[0].entry).unwrap();
    let encoded = serde_json::to_vec(&captured).unwrap();
    let decoded: CapturedEntry = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded, captured);
}

#[test]
fn ten_thousand_roots_have_a_linear_encoded_checkpoint_write_budget() {
    let fixture = Fixture::new();
    fixture.write("source/template", b"");
    let (selection, mut manifest, mut binding) = fixture.prepare(&["source/template"]);
    let source = &selection.roots[0];
    let metadata = CapturedEntry::from_source(&source.entry).unwrap().metadata;
    manifest.roots.clear();
    manifest.entries.clear();
    manifest.name = format!("{MAX_ENTRIES} items");
    let mut roots = Vec::new();
    for index in 0..MAX_ENTRIES {
        let name = format!("f{index:08x}");
        let mut metadata = metadata.clone();
        metadata.identity.inode = metadata.identity.inode.wrapping_add(index as u64 + 1);
        manifest.roots.push(name.clone());
        manifest.entries.push(protocol::Entry {
            path: vec![name.clone()],
            kind: protocol::Kind::File {
                size: 0,
                sha256: protocol::hash(b""),
            },
        });
        roots.push(RootRecord {
            parent: source.parent_path.clone(),
            parent_identity: Identity::from(&source.parent_identity),
            entry: CapturedEntry {
                name: name.clone(),
                path: vec![name],
                metadata,
                children: Vec::new(),
            },
            quarantine: quarantine_name(&binding, index),
            quarantine_identity: None,
            trash_plan: None,
            trash_receipt: None,
            phase: RootPhase::Untouched,
            detail: "The original source was retained".into(),
        });
    }
    binding.manifest_digest = manifest.digest().unwrap();
    let captured = roots
        .iter()
        .map(|root| (&root.parent, &root.parent_identity, &root.entry))
        .collect::<Vec<_>>();
    binding.cut_roots = captured_root_digest(&captured).unwrap();
    let mut journal = Journal {
        format: MOVE_FORMAT,
        binding,
        manifest,
        roots,
    };
    validate_journal(&journal, &journal.binding).unwrap();
    let mut encoded_write_bytes = journal_bytes(&journal).unwrap().len();
    for index in 0..MAX_ENTRIES {
        let identity = identity_tuple(&journal.roots[index].entry.metadata.identity);
        let quarantine_identity = (identity.0, identity.1.wrapping_add(MAX_ENTRIES as u64 + 1));
        let token = trash_token(&journal.binding, index);
        let plan = TrashPlan {
            format: MOVE_FORMAT,
            backend: source_trash::TrashBackend::Freedesktop,
            token: token.clone(),
            original: journal.roots[index].original(),
            source_identity: identity,
            quarantine_identity,
            target: fixture
                .path("fake-trash/files")
                .join(format!("desk-switch-{token}")),
            info: Some(
                fixture
                    .path("fake-trash/info")
                    .join(format!("desk-switch-{token}.trashinfo")),
            ),
            target_parent_identity: (identity.0, 1),
            info_parent_identity: Some((identity.0, 2)),
            deletion_date: "2026-11-08T00:00:00".into(),
        };
        journal.roots[index].quarantine_identity = Some(Identity {
            device: quarantine_identity.0,
            inode: quarantine_identity.1,
        });
        for phase in [
            RootPhase::Intent,
            RootPhase::Retained,
            RootPhase::TrashIntent,
            RootPhase::TrashCommitted,
        ] {
            journal.roots[index].phase = phase;
            if matches!(phase, RootPhase::TrashIntent | RootPhase::TrashCommitted) {
                journal.roots[index].trash_plan = Some(plan.clone());
            }
            if phase == RootPhase::TrashCommitted {
                journal.roots[index].trash_receipt = Some(TrashReceipt {
                    plan: plan.clone(),
                    item: plan.target.clone(),
                    item_identity: identity,
                });
            }
            let checkpoint = checkpoint_bytes(&journal, index).unwrap();
            // Each call must encode only this root, never the 10k-root
            // manifest/tree. A regression fails on its first large record.
            assert!(checkpoint.len() < 16 * 1024);
            encoded_write_bytes += checkpoint.len();
        }
    }
    assert!(
        encoded_write_bytes < 256 * 1024 * 1024,
        "Encoded {encoded_write_bytes} bytes for the 10k-root batch"
    );
}
