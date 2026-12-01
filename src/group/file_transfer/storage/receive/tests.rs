use super::{Receive, bundle::materialize};
#[cfg(unix)]
use crate::group::file_transfer::storage::confined::absolute_directory;
use crate::group::file_transfer::{
    protocol::{CHUNK, Kind},
    storage::{
        confined::{CONTENT_OPENS, directory, write_new},
        export::Export,
        integrity::{AFTER_HASH_BUFFER, BUFFER, HASH_BUFFERS, NO_CANCEL, digest, file_name},
        test_support::{Fixture, copy},
    },
};
use std::{
    ffi::OsStr,
    fs,
    io::{Read, Write},
    sync::atomic::{AtomicBool, Ordering},
};

#[test]
fn native_consumers_receive_readonly_verified_handles_after_completion_and_restart() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.path("source")).unwrap();
    fs::write(fixture.path("source/data"), b"payload").unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let index = export
        .manifest
        .entries
        .iter()
        .position(|entry| matches!(entry.kind, Kind::File { .. }))
        .unwrap();
    let downloads = fixture.path("downloads");
    let mut receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    assert!(receiving.open_verified(index).is_err());
    copy(&export, &mut receiving);
    receiving.finish().unwrap();
    assert!(receiving.open_verified(0).is_err());
    assert!(receiving.open_verified(usize::MAX).is_err());
    let mut file = receiving.open_verified(index).unwrap();
    assert!(file.write_all(b"forbidden").is_err());
    assert!(file.set_len(0).is_err());
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"payload");
    drop(file);
    drop(receiving);
    let receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    let mut file = receiving.open_verified(index).unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"payload");
}

#[test]
fn native_verified_open_cancels_before_open_and_between_hash_buffers() {
    let fixture = Fixture::new();
    let bytes = vec![0xd3; BUFFER * 3 + 17];
    fs::write(fixture.path("source"), &bytes).unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let mut receiving = Receive::open(
        &fixture.path("downloads"),
        export.manifest.clone(),
        "peer",
        "workspace",
    )
    .unwrap();
    copy(&export, &mut receiving);
    let roots = receiving.finish().unwrap();
    let cancel = std::sync::Arc::new(AtomicBool::new(true));
    let before_opens = CONTENT_OPENS.with(std::cell::Cell::get);
    assert!(receiving.open_verified_cancellable(0, &cancel).is_err());
    assert_eq!(CONTENT_OPENS.with(std::cell::Cell::get), before_opens);

    cancel.store(false, Ordering::Release);
    let before_buffers = HASH_BUFFERS.with(std::cell::Cell::get);
    let request_cancel = cancel.clone();
    AFTER_HASH_BUFFER.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            request_cancel.store(true, Ordering::Release);
        }));
    });
    let result = receiving.open_verified_cancellable(0, &cancel);
    // Clear the test hook before any assertion, including on a regression
    // that returns before reaching the first verification buffer.
    AFTER_HASH_BUFFER.with(|hook| {
        hook.borrow_mut().take();
    });
    assert!(cancel.load(Ordering::Acquire));
    assert!(result.is_err());
    assert_eq!(HASH_BUFFERS.with(std::cell::Cell::get), before_buffers + 1);
    assert_eq!(fs::read(&roots[0]).unwrap(), bytes);

    cancel.store(false, Ordering::Release);
    let mut file = receiving.open_verified_cancellable(0, &cancel).unwrap();
    assert!(file.write_all(b"forbidden").is_err());
    let mut verified = Vec::new();
    file.read_to_end(&mut verified).unwrap();
    assert_eq!(verified, bytes);
}

#[test]
fn native_verified_open_rehashes_public_files_and_rejects_mutated_manifests() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source"), b"payload").unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let mut receiving = Receive::open(
        &fixture.path("downloads"),
        export.manifest.clone(),
        "peer",
        "workspace",
    )
    .unwrap();
    copy(&export, &mut receiving);
    let paths = receiving.finish().unwrap();
    fs::write(&paths[0], b"changed").unwrap();
    assert!(receiving.open_verified(0).is_err());
    fs::write(&paths[0], b"payload").unwrap();
    assert!(receiving.open_verified(0).is_ok());
    receiving.manifest.entries[0].path = vec!["outside".into()];
    assert!(receiving.open_verified(0).is_err());
}

#[cfg(unix)]
#[test]
fn native_verified_open_rejects_links_and_keeps_the_actual_finished_tree_pinned() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.path("source/nested")).unwrap();
    fs::write(fixture.path("source/nested/data"), b"payload").unwrap();
    fs::write(fixture.path("outside"), b"private").unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let index = export
        .manifest
        .entries
        .iter()
        .position(|entry| matches!(entry.kind, Kind::File { .. }))
        .unwrap();
    let mut receiving = Receive::open(
        &fixture.path("downloads"),
        export.manifest.clone(),
        "peer",
        "workspace",
    )
    .unwrap();
    copy(&export, &mut receiving);
    let roots = receiving.finish().unwrap();
    let data = roots[0].join("nested/data");
    fs::remove_file(&data).unwrap();
    symlink(fixture.path("outside"), &data).unwrap();
    assert!(receiving.open_verified(index).is_err());
    fs::remove_file(&data).unwrap();
    fs::write(&data, b"payload").unwrap();
    fs::rename(roots[0].join("nested"), roots[0].join("old-nested")).unwrap();
    symlink(roots[0].join("old-nested"), roots[0].join("nested")).unwrap();
    assert!(receiving.open_verified(index).is_err());
    fs::remove_file(roots[0].join("nested")).unwrap();
    fs::rename(roots[0].join("old-nested"), roots[0].join("nested")).unwrap();
    let files = roots[0].parent().unwrap();
    let pinned = files.with_file_name("original-files");
    fs::rename(files, &pinned).unwrap();
    fs::create_dir_all(files.join("source/nested")).unwrap();
    fs::write(files.join("source/nested/data"), b"private").unwrap();
    let mut file = receiving.open_verified(index).unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"payload");
    assert_eq!(fs::read(fixture.path("outside")).unwrap(), b"private");
}

#[test]
fn receiver_survives_restart_checks_prefixes_and_does_not_overwrite_collisions() {
    let fixture = Fixture::new();
    let bytes = vec![123; CHUNK * 2 + 17];
    fs::write(fixture.path("source.bin"), &bytes).unwrap();
    let export = fixture.prepare(&[fixture.path("source.bin")]);
    let downloads = fixture.path("Downloads/Desk Switch");
    let manifest = export.manifest.clone();
    let mut receiving = Receive::open(&downloads, manifest.clone(), "peer", "workspace").unwrap();
    let first = export.read(0, 0, CHUNK).unwrap();
    receiving.write(0, 0, &first, &digest(&first)).unwrap();
    drop(receiving);
    drop(export);
    let export = Export::load(&fixture.path("state"), &manifest.id).unwrap();
    let mut receiving = Receive::open(&downloads, manifest.clone(), "peer", "workspace").unwrap();
    assert_eq!(
        receiving.position(0).unwrap(),
        (CHUNK as u64, digest(&first))
    );
    assert_eq!(export.prefix(0, CHUNK as u64).unwrap(), digest(&first));
    let collision = downloads.join(format!("Transfer {}", &manifest.id[..12]));
    fs::create_dir(&collision).unwrap();
    fs::write(collision.join("keep.txt"), b"never overwrite").unwrap();
    copy(&export, &mut receiving);
    let roots = receiving.finish().unwrap();
    assert_eq!(fs::read(&roots[0]).unwrap(), bytes);
    assert_eq!(
        fs::read(collision.join("keep.txt")).unwrap(),
        b"never overwrite"
    );
    assert!(roots[0].to_string_lossy().contains("(1)"));
}
#[test]
fn corrupt_chunks_prefixes_and_rebound_sessions_are_rejected() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source"), vec![1; CHUNK + 1]).unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let downloads = fixture.path("downloads");
    let mut receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    let bytes = export.read(0, 0, CHUNK).unwrap();
    assert!(receiving.write(0, 0, &bytes, "wrong").is_err());
    assert_eq!(receiving.position(0).unwrap().0, 0);
    receiving.write(0, 0, &bytes, &digest(&bytes)).unwrap();
    assert!(
        Receive::open(
            &downloads,
            export.manifest.clone(),
            "other-peer",
            "workspace"
        )
        .is_err()
    );
    assert!(
        Receive::open(
            &downloads,
            export.manifest.clone(),
            "peer",
            "other-workspace"
        )
        .is_err()
    );
    drop(receiving);
    let blob = downloads
        .join(format!(".partial-{}", export.manifest.id))
        .join("blobs/f00000000");
    fs::write(blob, vec![2; CHUNK]).unwrap();
    let mut receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    assert!(receiving.position(0).is_err());
}
#[test]
fn cancellation_removes_only_owned_partials_and_cannot_be_resumed() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source"), b"copy").unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let downloads = fixture.path("downloads");
    let mut receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    fs::write(downloads.join("keep.txt"), b"user data").unwrap();
    receiving.position(0).unwrap();
    receiving.cancel().unwrap();
    assert!(Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").is_err());
    assert!(
        !downloads
            .join(format!(".partial-{}", export.manifest.id))
            .exists()
    );
    assert_eq!(fs::read(downloads.join("keep.txt")).unwrap(), b"user data");
}
#[test]
fn unowned_partial_folders_and_unsafe_manifests_are_never_modified() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source"), b"copy").unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let downloads = fixture.path("downloads");
    let partial = downloads.join(format!(".partial-{}", export.manifest.id));
    fs::create_dir_all(&partial).unwrap();
    fs::write(partial.join("keep.txt"), b"user data").unwrap();
    assert!(Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").is_err());
    assert_eq!(fs::read(partial.join("keep.txt")).unwrap(), b"user data");
    let mut manifest = export.manifest.clone();
    manifest.entries[0].path = vec!["..".into(), "outside".into()];
    assert!(Receive::open(&downloads, manifest, "peer", "workspace").is_err());
}

#[test]
fn uncommitted_bytes_are_trimmed_after_restart_and_empty_files_complete() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.path("source")).unwrap();
    fs::write(fixture.path("source/empty"), []).unwrap();
    fs::write(fixture.path("source/data"), vec![3; CHUNK + 1]).unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let index = export
        .manifest
        .entries
        .iter()
        .position(|entry| entry.path.last().map(String::as_str) == Some("data"))
        .unwrap() as u32;
    let downloads = fixture.path("downloads");
    let mut receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    let bytes = export.read(index, 0, CHUNK).unwrap();
    receiving.write(index, 0, &bytes, &digest(&bytes)).unwrap();
    drop(receiving);
    let blob = downloads
        .join(format!(".partial-{}", export.manifest.id))
        .join("blobs")
        .join(file_name(index));
    let mut dirty = fs::OpenOptions::new().append(true).open(&blob).unwrap();
    dirty.write_all(b"unacknowledged bytes").unwrap();
    drop(dirty);
    let mut receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    assert_eq!(receiving.position(index).unwrap().0, CHUNK as u64);
    assert_eq!(fs::metadata(&blob).unwrap().len(), CHUNK as u64);
    copy(&export, &mut receiving);
    let roots = receiving.finish().unwrap();
    assert_eq!(fs::metadata(roots[0].join("empty")).unwrap().len(), 0);
}

#[test]
fn final_file_hash_is_checked_and_cancellation_cannot_delete_completed_data() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source"), b"payload").unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let downloads = fixture.path("downloads");
    let mut receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    let wrong = b"changed";
    assert!(receiving.write(0, 0, wrong, &digest(wrong)).is_err());
    assert_eq!(receiving.position(0).unwrap().0, 0);
    copy(&export, &mut receiving);
    assert!(
        receiving
            .finish_with_cancel(&AtomicBool::new(true))
            .is_err()
    );
    let roots = receiving.finish().unwrap();
    assert!(receiving.cancel().is_err());
    assert_eq!(fs::read(&roots[0]).unwrap(), b"payload");
}
#[test]
fn interrupted_cancellation_cleans_up_before_and_after_reserved_folder_removal() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source"), b"payload").unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    for (phase, tombstone, saved_cancelled, removed_bundle) in [
        (0, false, false, true),
        (1, true, false, false),
        (2, true, true, true),
    ] {
        let downloads = fixture.path(&format!("downloads-{phase}"));
        let mut receiving =
            Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
        receiving.position(0).unwrap();
        let (_, bundle) = receiving.bundle().unwrap();
        if tombstone {
            write_new(
                &receiving.base,
                &format!(".cancelled-{}.json", export.manifest.id),
                &serde_json::to_vec(&receiving.owner.binding).unwrap(),
            )
            .unwrap();
        }
        if saved_cancelled {
            receiving.owner.cancelled = true;
            receiving.persist().unwrap();
        }
        if removed_bundle {
            bundle.remove_open_dir_all().unwrap();
        } else {
            drop(bundle);
        }
        drop(receiving);
        if tombstone {
            Receive::cleanup_cancelled(&downloads, &export.manifest, "peer", "workspace").unwrap();
        } else {
            let mut receiving =
                Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
            receiving.cancel().unwrap();
        }
        assert!(
            !downloads
                .join(format!(".partial-{}", export.manifest.id))
                .exists()
        );
        assert!(Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").is_err());
    }
}
#[test]
fn atomic_finalization_recovers_when_the_completion_receipt_was_not_written() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source"), b"payload").unwrap();
    let export = fixture.prepare(&[fixture.path("source")]);
    let downloads = fixture.path("downloads");
    let mut receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    copy(&export, &mut receiving);
    let (name, bundle) = receiving.bundle().unwrap();
    let (stage, blobs) = receiving.active().unwrap();
    let payload = directory(stage, OsStr::new("payload"), true).unwrap();
    materialize(&payload, blobs, &export.manifest, &NO_CANCEL).unwrap();
    drop(payload);
    stage.rename("payload", &bundle, "files").unwrap();
    drop(bundle);
    drop(receiving);
    let mut receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    let roots = receiving.finish().unwrap();
    assert_eq!(roots, vec![downloads.join(name).join("files/source")]);
    assert_eq!(fs::read(&roots[0]).unwrap(), b"payload");
    assert!(receiving.is_complete());
}

#[test]
fn native_cache_removal_deletes_its_private_stage() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.path("source")).unwrap();
    fs::write(fixture.path("source/data"), b"cached").unwrap();
    let export = fixture.prepare(&[fixture.path("source/data")]);
    let downloads = fixture.path("downloads");
    let stage = downloads.join(format!(".partial-{}", export.manifest.id));
    let mut receive =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    assert!(stage.exists());
    receive.remove_cache().unwrap();
    assert!(!stage.exists());
    assert!(
        !downloads
            .join(format!("Transfer {}", &export.manifest.id[..12]))
            .exists()
    );
}

#[cfg(unix)]
#[test]
fn symlink_sources_ancestors_and_checkpoint_hardlinks_cannot_escape() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let fixture = Fixture::new();
    fs::write(fixture.path("outside"), b"private").unwrap();
    fs::create_dir(fixture.path("source")).unwrap();
    symlink(fixture.path("outside"), fixture.path("source/link")).unwrap();
    fs::create_dir(fixture.path("state")).unwrap();
    let cancel = AtomicBool::new(false);
    assert!(
        Export::prepare(
            &fixture.path("state"),
            "11111111111111111111111111111111",
            &[fixture.path("source")],
            &cancel,
            |_| {}
        )
        .is_err()
    );
    symlink(fixture.path("source"), fixture.path("alias")).unwrap();
    assert!(absolute_directory(&fixture.path("alias"), false).is_err());
    fs::remove_file(fixture.path("source/link")).unwrap();
    fs::write(fixture.path("source/data"), b"safe").unwrap();
    let export = fixture.prepare(&[fixture.path("source/data")]);
    let downloads = fixture.path("downloads");
    let mut receiving =
        Receive::open(&downloads, export.manifest.clone(), "peer", "workspace").unwrap();
    let blobs = downloads
        .join(format!(".partial-{}", export.manifest.id))
        .join("blobs");
    fs::hard_link(fixture.path("outside"), blobs.join("f00000000")).unwrap();
    assert!(receiving.position(0).is_err());
    assert_eq!(fs::read(fixture.path("outside")).unwrap(), b"private");
    let _ = fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o700));
}
