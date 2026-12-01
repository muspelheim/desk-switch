use super::{Export, PreparationOwner};
use crate::group::file_transfer::{
    protocol::{CHUNK, Manifest},
    storage::{
        FORMAT,
        confined::{absolute_directory, directory, write_new},
        integrity::{BUFFER, NO_CANCEL},
        receive::Receive,
        test_support::{Fixture, copy},
    },
};
use std::{ffi::OsStr, fs, sync::atomic::AtomicBool};

#[test]
fn recursive_snapshots_preserve_empty_folders_and_never_read_changed_originals() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.path("source/empty")).unwrap();
    fs::create_dir_all(fixture.path("source/nested")).unwrap();
    fs::write(
        fixture.path("source/nested/sample.txt"),
        b"original contents",
    )
    .unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    fs::write(
        fixture.path("source/nested/sample.txt"),
        b"different later contents",
    )
    .unwrap();
    let mut receiving = Receive::open(
        &fixture.path("Downloads/Desk Switch"),
        export.manifest.clone(),
        "peer",
        "workspace",
    )
    .unwrap();
    copy(&export, &mut receiving);
    let roots = receiving.finish().unwrap();
    assert!(roots[0].join("empty").is_dir());
    assert_eq!(
        fs::read(roots[0].join("nested/sample.txt")).unwrap(),
        b"original contents"
    );
    assert_eq!(receiving.finish().unwrap(), roots);
}

#[test]
fn duplicate_root_names_are_preserved_with_distinct_portable_names() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.path("a")).unwrap();
    fs::create_dir_all(fixture.path("b")).unwrap();
    fs::write(fixture.path("a/same.txt"), b"first").unwrap();
    fs::write(fixture.path("b/same.txt"), b"second").unwrap();
    let export = fixture.prepare(&[fixture.path("a/same.txt"), fixture.path("b/same.txt")]);
    assert_eq!(export.manifest.roots, ["same.txt", "same.txt (2)"]);
    assert_eq!(export.read(0, 0, CHUNK).unwrap(), b"first");
    assert_eq!(export.read(1, 0, CHUNK).unwrap(), b"second");
}

#[test]
fn preparation_budget_cancellation_and_saved_manifest_tampering_fail_closed() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.path("state")).unwrap();
    fs::write(fixture.path("source"), b"bytes").unwrap();
    let id = "11111111111111111111111111111111";
    assert!(
        Export::prepare_with_limit(
            &fixture.path("state"),
            id,
            &[fixture.path("source")],
            4,
            &AtomicBool::new(false),
            |_| {}
        )
        .is_err()
    );
    assert!(
        !fixture
            .path(&format!("state/file-transfer/exports/{id}"))
            .exists()
    );
    assert!(
        Export::prepare(
            &fixture.path("state"),
            id,
            &[fixture.path("source")],
            &AtomicBool::new(true),
            |_| {}
        )
        .is_err()
    );
    assert!(
        !fixture
            .path(&format!("state/file-transfer/exports/{id}"))
            .exists()
    );
    let export = fixture.prepare(&[fixture.path("source")]);
    let id = export.manifest.id.clone();
    drop(export);
    let file = fixture.path(&format!("state/file-transfer/exports/{id}/manifest.json"));
    let mut manifest: Manifest = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    manifest.name = "different".into();
    fs::write(file, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(Export::load(&fixture.path("state"), &id).is_err());
}

#[test]
fn a_source_modified_during_copy_is_rejected_and_its_partial_export_is_removed() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.path("state")).unwrap();
    let source = fixture.path("source");
    fs::write(&source, vec![7; BUFFER * 3]).unwrap();
    let id = "11111111111111111111111111111111";
    let mut changed = false;
    let result = Export::prepare(
        &fixture.path("state"),
        id,
        std::slice::from_ref(&source),
        &NO_CANCEL,
        |_| {
            if !changed {
                changed = true;
                fs::write(&source, b"changed during snapshot").unwrap();
            }
        },
    );
    assert!(result.is_err());
    assert!(
        !fixture
            .path(&format!("state/file-transfer/exports/{id}"))
            .exists()
    );
}
#[test]
fn terminal_export_cleanup_checks_ownership_without_requiring_its_data_files() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source"), b"keep original").unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let id = export.manifest.id.clone();
    drop(export);
    let root = fixture.path(&format!("state/file-transfer/exports/{id}"));
    fs::remove_file(root.join("blobs/f00000000")).unwrap();
    assert!(Export::load(&fixture.path("state"), &id).is_err());
    Export::discard(&fixture.path("state"), &id).unwrap();
    Export::discard(&fixture.path("state"), &id).unwrap();
    assert!(!root.exists());
    assert_eq!(fs::read(fixture.path("source")).unwrap(), b"keep original");
    let unowned = fixture.path("state/file-transfer/exports/11111111111111111111111111111111");
    fs::create_dir(&unowned).unwrap();
    fs::write(unowned.join("keep.txt"), b"unrelated").unwrap();
    assert!(Export::discard(&fixture.path("state"), "11111111111111111111111111111111").is_err());
    assert_eq!(fs::read(unowned.join("keep.txt")).unwrap(), b"unrelated");
}

#[test]
fn interrupted_preparation_cleanup_requires_its_exact_durable_owner_marker() {
    let fixture = Fixture::new();
    let state_path = fixture.path("state");
    let state = absolute_directory(&state_path, true).unwrap();
    let transfer = directory(&state, OsStr::new("file-transfer"), true).unwrap();
    let exports = directory(&transfer, OsStr::new("exports"), true).unwrap();
    for (id, valid_marker) in [
        ("11111111111111111111111111111111", true),
        ("22222222222222222222222222222222", false),
    ] {
        let root = directory(&exports, OsStr::new(id), true).unwrap();
        write_new(
            &root,
            "preparing.json",
            &serde_json::to_vec(&PreparationOwner {
                format: FORMAT,
                id: if valid_marker {
                    id.into()
                } else {
                    "33333333333333333333333333333333".into()
                },
                purpose: "desk-switch-export-preparation".into(),
            })
            .unwrap(),
        )
        .unwrap();
        let blobs = directory(&root, OsStr::new("blobs"), true).unwrap();
        write_new(&blobs, "unfinished", b"partly copied bytes").unwrap();
        drop(blobs);
        drop(root);
        let result = Export::discard(&state_path, id);
        assert_eq!(result.is_ok(), valid_marker);
        assert_eq!(
            fixture
                .path(&format!("state/file-transfer/exports/{id}"))
                .exists(),
            !valid_marker
        );
    }
    let unowned_id = "44444444444444444444444444444444";
    let root = directory(&exports, OsStr::new(unowned_id), true).unwrap();
    write_new(&root, "keep.txt", b"not our incomplete export").unwrap();
    drop(root);
    assert!(Export::discard(&state_path, unowned_id).is_err());
    assert_eq!(
        fs::read(fixture.path(&format!(
            "state/file-transfer/exports/{unowned_id}/keep.txt"
        )))
        .unwrap(),
        b"not our incomplete export"
    );
}
