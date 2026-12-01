use super::Fixture;
use crate::group::file_transfer::{
    source_trash,
    storage::{
        integrity::NO_CANCEL,
        source::SourceSelection,
        source_move::{
            NoSourceMoveJournal, SourceMoveState, journal::quarantine_name, recover_source_move,
        },
    },
};
use std::fs;

#[test]
fn verified_file_and_folder_are_retained_and_never_reported_as_moved() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"verified report");
    fixture.write("source/folder/nested.txt", b"nested data");
    fs::create_dir(fixture.path("source/folder/empty")).unwrap();
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt", "source/folder"]);
    let outcome = selection
        .finalize_move(&fixture.path("state"), &manifest, &binding)
        .unwrap();
    assert_eq!(outcome.state, SourceMoveState::NeedsRecovery);
    assert!(!fixture.path("source/report.txt").exists());
    assert!(!fixture.path("source/folder").exists());
    let first = outcome.locations[0].recovery.as_ref().unwrap();
    let second = outcome.locations[1].recovery.as_ref().unwrap();
    assert_eq!(fs::read(first.join("payload")).unwrap(), b"verified report");
    assert_eq!(
        fs::read(second.join("payload/nested.txt")).unwrap(),
        b"nested data"
    );
    assert!(second.join("payload/empty").is_dir());
    assert_eq!(
        recover_source_move(&fixture.path("state"), &binding)
            .unwrap()
            .state,
        SourceMoveState::NeedsRecovery
    );
}

#[test]
fn every_root_must_have_a_real_fixture_trash_commit_before_moved() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"verified report");
    fixture.write("source/folder/nested.txt", b"nested data");
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt", "source/folder"]);
    source_trash::with_test_trash(&fixture.path("fake-trash"), || {
        let outcome = selection
            .finalize_move(&fixture.path("state"), &manifest, &binding)
            .unwrap();
        assert_eq!(outcome.state, SourceMoveState::Moved);
        assert!(!fixture.path("source/report.txt").exists());
        assert!(!fixture.path("source/folder").exists());
        assert_eq!(
            fs::read(outcome.locations[0].recovery.as_ref().unwrap()).unwrap(),
            b"verified report"
        );
        assert_eq!(
            fs::read(
                outcome.locations[1]
                    .recovery
                    .as_ref()
                    .unwrap()
                    .join("nested.txt")
            )
            .unwrap(),
            b"nested data"
        );
        fixture.write("source/report.txt", b"new user file");
        let recovered = recover_source_move(&fixture.path("state"), &binding).unwrap();
        assert_eq!(recovered.state, SourceMoveState::Moved);
        assert_eq!(
            fs::read(fixture.path("source/report.txt")).unwrap(),
            b"new user file"
        );
    });
}

#[test]
fn completed_move_stays_completed_after_fixture_trash_is_emptied() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"original");
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt"]);
    source_trash::with_test_trash(&fixture.path("fake-trash"), || {
        let outcome = selection
            .finalize_move(&fixture.path("state"), &manifest, &binding)
            .unwrap();
        assert_eq!(outcome.state, SourceMoveState::Moved);
        // Simulate the user emptying only this explicit fixture's Trash.
        fs::remove_file(outcome.locations[0].recovery.as_ref().unwrap()).unwrap();
        fixture.write("source/report.txt", b"new user file");
        let recovered = recover_source_move(&fixture.path("state"), &binding).unwrap();
        assert_eq!(recovered.state, SourceMoveState::Moved);
        assert!(recovered.locations[0].recovery.is_none());
        fs::remove_dir_all(fixture.path("source").join(quarantine_name(&binding, 0))).unwrap();
        let recovered = recover_source_move(&fixture.path("state"), &binding).unwrap();
        assert_eq!(recovered.state, SourceMoveState::Moved);
        assert!(recovered.locations[0].recovery.is_none());
        assert_eq!(
            fs::read(fixture.path("source/report.txt")).unwrap(),
            b"new user file"
        );
    });
}

#[test]
fn duplicate_receipt_never_detaches_a_recreated_source() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"first version");
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt"]);
    let duplicate =
        SourceSelection::capture(&[fixture.path("source/report.txt")], &NO_CANCEL).unwrap();
    assert_eq!(duplicate.cut_root_digest().unwrap(), binding.cut_roots);
    selection
        .finalize_move(&fixture.path("state"), &manifest, &binding)
        .unwrap();
    fixture.write("source/report.txt", b"a new user file at the same path");
    let outcome = duplicate
        .finalize_move(&fixture.path("state"), &manifest, &binding)
        .unwrap();
    assert_eq!(outcome.state, SourceMoveState::NeedsRecovery);
    assert_eq!(
        fs::read(fixture.path("source/report.txt")).unwrap(),
        b"a new user file at the same path"
    );
}

#[test]
fn a_changed_source_prevents_any_root_detachment() {
    let fixture = Fixture::new();
    fixture.write("source/first.txt", b"first");
    fixture.write("source/second.txt", b"second");
    let (selection, manifest, binding) =
        fixture.prepare(&["source/first.txt", "source/second.txt"]);
    fixture.write(
        "source/second.txt",
        b"changed by the user after the destination commit",
    );
    let outcome = selection
        .finalize_move(&fixture.path("state"), &manifest, &binding)
        .unwrap();
    assert_eq!(outcome.state, SourceMoveState::OriginalsRetained);
    assert!(
        outcome
            .locations
            .iter()
            .all(|location| location.recovery.is_none())
    );
    assert_eq!(
        fs::read(fixture.path("source/first.txt")).unwrap(),
        b"first"
    );
    assert_eq!(
        fs::read(fixture.path("source/second.txt")).unwrap(),
        b"changed by the user after the destination commit"
    );
}

#[test]
fn a_missing_journal_is_terminal_and_never_detaches_originals() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"original");
    let (selection, _manifest, binding) = fixture.prepare(&["source/report.txt"]);
    let error = recover_source_move(&fixture.path("state"), &binding).unwrap_err();
    assert!(error.downcast_ref::<NoSourceMoveJournal>().is_some());
    drop(selection);
    assert_eq!(
        fs::read(fixture.path("source/report.txt")).unwrap(),
        b"original"
    );
}

#[test]
fn second_paste_or_peer_cannot_reuse_a_cut_journal() {
    let fixture = Fixture::new();
    fixture.write("source/report.txt", b"original");
    let (selection, manifest, binding) = fixture.prepare(&["source/report.txt"]);
    selection
        .finalize_move(&fixture.path("state"), &manifest, &binding)
        .unwrap();
    fixture.write("source/report.txt", b"replacement");
    for changed in ["paste", "peer", "manifest", "cut_roots"] {
        let mut other = binding.clone();
        match changed {
            "paste" => other.paste = "66".repeat(16),
            "peer" => other.peer = "77".repeat(32),
            "manifest" => other.manifest_digest = "88".repeat(32),
            "cut_roots" => other.cut_roots = "99".repeat(32),
            _ => unreachable!(),
        }
        assert!(recover_source_move(&fixture.path("state"), &other).is_err());
    }
    assert_eq!(
        fs::read(fixture.path("source/report.txt")).unwrap(),
        b"replacement"
    );
}
