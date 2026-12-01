use super::Fixture;
#[cfg(target_os = "linux")]
use crate::group::file_transfer::storage::source_move::detach::{AFTER_RENAME, BEFORE_RENAME};
use crate::group::file_transfer::{
    protocol::Manifest,
    source_trash,
    storage::{
        confined::{absolute_directory, directory, private_builder, write_new},
        source::SourceSelection,
        source_move::{
            MOVE_FORMAT, SourceMoveBinding, SourceMoveState,
            captured::{CapturedEntry, Identity, identity_tuple},
            journal::{
                Journal, QuarantineOwner, RootPhase, RootRecord, create_checkpoints, journal_bytes,
                journal_directory, load_journal, persist_root, quarantine_name, trash_token,
                write_atomic,
            },
            recover_source_move,
            rename::rename_no_replace,
        },
    },
};
use std::{ffi::OsStr, fs};

fn interrupted(
    fixture: &Fixture,
    selection: &SourceSelection,
    manifest: &Manifest,
    binding: &SourceMoveBinding,
    detach: bool,
) {
    let source = &selection.roots[0];
    let parent = absolute_directory(&source.parent_path, false).unwrap();
    let mut root = RootRecord {
        parent: source.parent_path.clone(),
        parent_identity: Identity::from(&source.parent_identity),
        entry: CapturedEntry::from_source(&source.entry).unwrap(),
        quarantine: quarantine_name(binding, 0),
        quarantine_identity: None,
        trash_plan: None,
        trash_receipt: None,
        phase: RootPhase::Intent,
        detail: "Fixture interrupted before receipt completion".into(),
    };
    parent
        .create_dir_with(&root.quarantine, &private_builder())
        .unwrap();
    let quarantine = directory(&parent, OsStr::new(&root.quarantine), false).unwrap();
    let identity = Identity::of(&quarantine.dir_metadata().unwrap()).unwrap();
    write_new(
        &quarantine,
        "owner.json",
        &serde_json::to_vec(&QuarantineOwner::new(binding, &root, identity.clone())).unwrap(),
    )
    .unwrap();
    root.quarantine_identity = Some(identity);
    let mut journal = Journal {
        format: MOVE_FORMAT,
        binding: binding.clone(),
        manifest: manifest.clone(),
        roots: vec![root],
    };
    let journals = journal_directory(&fixture.path("state"), true)
        .unwrap()
        .unwrap();
    let intent = journal.roots[0].clone();
    journal.roots[0].phase = RootPhase::Untouched;
    journal.roots[0].quarantine_identity = None;
    let name = binding.journal_name().unwrap();
    create_checkpoints(&journals, &name, binding).unwrap();
    write_new(&journals, &name, &journal_bytes(&journal).unwrap()).unwrap();
    journal.roots[0] = intent;
    persist_root(&journals, &name, &journal, 0).unwrap();
    if detach {
        rename_no_replace(
            &parent,
            &source.entry.name,
            &quarantine,
            OsStr::new("payload"),
            &journal.roots[0].entry.metadata.identity,
        )
        .unwrap();
    }
}

#[test]
fn crash_before_rename_never_retries_the_original_name() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"original");
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt"]);
    interrupted(&fixture, &selection, &manifest, &binding, false);
    fs::rename(
        fixture.path("source/report.txt"),
        fixture.path("source/parked.txt"),
    )
    .unwrap();
    fixture.write("source/report.txt", b"replacement after interruption");
    let outcome = selection
        .finalize_move(&fixture.path("state"), &manifest, &binding)
        .unwrap();
    assert_eq!(outcome.state, SourceMoveState::NeedsRecovery);
    assert_eq!(
        fs::read(fixture.path("source/report.txt")).unwrap(),
        b"replacement after interruption"
    );
    assert_eq!(
        fs::read(fixture.path("source/parked.txt")).unwrap(),
        b"original"
    );
}

#[test]
fn crash_after_rename_recovers_the_owned_payload_without_replaying() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"original");
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt"]);
    interrupted(&fixture, &selection, &manifest, &binding, true);
    fixture.write("source/report.txt", b"replacement after detachment");
    let outcome = recover_source_move(&fixture.path("state"), &binding).unwrap();
    assert_eq!(outcome.state, SourceMoveState::NeedsRecovery);
    assert_eq!(
        fs::read(
            outcome.locations[0]
                .recovery
                .as_ref()
                .unwrap()
                .join("payload")
        )
        .unwrap(),
        b"original"
    );
    assert_eq!(
        fs::read(fixture.path("source/report.txt")).unwrap(),
        b"replacement after detachment"
    );
}

#[test]
fn crash_after_trash_commit_before_journal_receipt_is_reconciled_read_only() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"original");
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt"]);
    interrupted(&fixture, &selection, &manifest, &binding, true);
    source_trash::with_test_trash(&fixture.path("fake-trash"), || {
        let journals = journal_directory(&fixture.path("state"), false)
            .unwrap()
            .unwrap();
        let name = binding.journal_name().unwrap();
        let mut journal = load_journal(&journals, &name, &binding).unwrap();
        let parent = journal.roots[0].pin_parent().unwrap();
        let quarantine = journal.roots[0].pin_quarantine(&parent, &binding).unwrap();
        let plan = source_trash::prepare(
            &quarantine,
            &journal.roots[0].original(),
            identity_tuple(&journal.roots[0].entry.metadata.identity),
            &trash_token(&binding, 0),
        )
        .unwrap();
        journal.roots[0].trash_plan = Some(plan.clone());
        journal.roots[0].phase = RootPhase::TrashIntent;
        persist_root(&journals, &name, &journal, 0).unwrap();
        let committed = source_trash::commit(&quarantine, &plan).unwrap();
        fixture.write("source/report.txt", b"new file after committed Trash");
        let outcome = recover_source_move(&fixture.path("state"), &binding).unwrap();
        assert_eq!(outcome.state, SourceMoveState::Moved);
        assert_eq!(
            outcome.locations[0].recovery.as_ref(),
            Some(&committed.item)
        );
        assert_eq!(
            fs::read(fixture.path("source/report.txt")).unwrap(),
            b"new file after committed Trash"
        );
        assert_eq!(fs::read(committed.item).unwrap(), b"original");
        assert_eq!(
            load_journal(&journals, &name, &binding).unwrap().roots[0].phase,
            RootPhase::TrashIntent
        );
    });
}

#[test]
fn modified_journal_paths_cannot_become_recovery_authority() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"original");
    fixture.write("unrelated/report.txt", b"unrelated user data");
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt"]);
    interrupted(&fixture, &selection, &manifest, &binding, false);
    let directory = journal_directory(&fixture.path("state"), false)
        .unwrap()
        .unwrap();
    let name = binding.journal_name().unwrap();
    let mut journal = load_journal(&directory, &name, &binding).unwrap();
    journal.roots[0].parent = fixture.path("unrelated");
    write_atomic(&directory, &name, &journal_bytes(&journal).unwrap()).unwrap();
    assert!(recover_source_move(&fixture.path("state"), &binding).is_err());
    assert_eq!(
        fs::read(fixture.path("unrelated/report.txt")).unwrap(),
        b"unrelated user data"
    );
    assert_eq!(
        fs::read(fixture.path("source/report.txt")).unwrap(),
        b"original"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_replacement_between_precheck_and_rename_is_restored_without_deletion() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"original bytes");
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt"]);
    let original = fixture.path("source/report.txt");
    let parked = fixture.path("source/parked.txt");
    BEFORE_RENAME.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            fs::rename(&original, parked).unwrap();
            fs::write(original, b"racing replacement").unwrap();
        }))
    });
    let outcome = selection
        .finalize_move(&fixture.path("state"), &manifest, &binding)
        .unwrap();
    assert_eq!(outcome.state, SourceMoveState::OriginalsRetained);
    assert_eq!(
        fs::read(fixture.path("source/report.txt")).unwrap(),
        b"racing replacement"
    );
    assert_eq!(
        fs::read(fixture.path("source/parked.txt")).unwrap(),
        b"original bytes"
    );
    assert_eq!(
        recover_source_move(&fixture.path("state"), &binding)
            .unwrap()
            .state,
        SourceMoveState::OriginalsRetained
    );
    assert_eq!(
        fs::read(fixture.path("source/report.txt")).unwrap(),
        b"racing replacement"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn rollback_conflict_retains_both_source_and_recovery_payload() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"original bytes");
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt"]);
    let original = fixture.path("source/report.txt");
    let parked = fixture.path("source/parked.txt");
    BEFORE_RENAME.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            fs::rename(&original, parked).unwrap();
            fs::write(original, b"racing replacement").unwrap();
        }))
    });
    let source = fixture.path("source/report.txt");
    AFTER_RENAME.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            fs::write(source, b"new source occupant").unwrap()
        }))
    });
    let outcome = selection
        .finalize_move(&fixture.path("state"), &manifest, &binding)
        .unwrap();
    assert_eq!(outcome.state, SourceMoveState::NeedsRecovery);
    assert_eq!(
        fs::read(fixture.path("source/report.txt")).unwrap(),
        b"new source occupant"
    );
    assert_eq!(
        fs::read(fixture.path("source/parked.txt")).unwrap(),
        b"original bytes"
    );
    assert_eq!(
        fs::read(
            outcome.locations[0]
                .recovery
                .as_ref()
                .unwrap()
                .join("payload")
        )
        .unwrap(),
        b"racing replacement"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_partially_trashed_batch_is_never_reported_as_moved() {
    let fixture = Fixture::new();
    fixture.write("source/first.txt", b"first original");
    fixture.write("source/second.txt", b"second original");
    let (selection, manifest, binding) =
        fixture.prepare(&["source/first.txt", "source/second.txt"]);
    let second = fixture.path("source/second.txt");
    let parked = fixture.path("source/parked-second.txt");
    AFTER_RENAME.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            BEFORE_RENAME.with(|next| {
                *next.borrow_mut() = Some(Box::new(move || {
                    fs::rename(&second, parked).unwrap();
                    fs::write(second, b"racing second replacement").unwrap();
                }))
            });
        }))
    });
    source_trash::with_test_trash(&fixture.path("fake-trash"), || {
        let outcome = selection
            .finalize_move(&fixture.path("state"), &manifest, &binding)
            .unwrap();
        assert_eq!(outcome.state, SourceMoveState::NeedsRecovery);
        assert_eq!(
            fs::read(outcome.locations[0].recovery.as_ref().unwrap()).unwrap(),
            b"first original"
        );
        assert_eq!(
            fs::read(fixture.path("source/second.txt")).unwrap(),
            b"racing second replacement"
        );
        assert_eq!(
            fs::read(fixture.path("source/parked-second.txt")).unwrap(),
            b"second original"
        );
    });
}

#[cfg(unix)]
#[test]
fn a_replaced_symlink_is_never_followed_or_detached() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    fixture.write("source/folder/child.txt", b"original");
    fixture.write("outside.txt", b"unrelated data");
    let (selection, manifest, binding) = fixture.prepare(&["source/folder"]);
    fs::remove_file(fixture.path("source/folder/child.txt")).unwrap();
    symlink(
        fixture.path("outside.txt"),
        fixture.path("source/folder/child.txt"),
    )
    .unwrap();
    let outcome = selection
        .finalize_move(&fixture.path("state"), &manifest, &binding)
        .unwrap();
    assert_eq!(outcome.state, SourceMoveState::OriginalsRetained);
    assert!(
        fs::symlink_metadata(fixture.path("source/folder/child.txt"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read(fixture.path("outside.txt")).unwrap(),
        b"unrelated data"
    );
}
