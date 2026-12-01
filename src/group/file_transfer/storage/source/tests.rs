use super::SourceSelection;
use crate::group::file_transfer::{
    protocol::{DescriptorKind, MAX_TOTAL},
    storage::{confined::CONTENT_OPENS, integrity::NO_CANCEL, test_support::Fixture},
};
use std::{fs, sync::atomic::AtomicBool};

#[test]
fn clipboard_inventory_never_opens_file_contents_or_creates_transfer_storage() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.path("source/empty")).unwrap();
    fs::write(fixture.path("source/data"), b"read only after paste").unwrap();
    let before = CONTENT_OPENS.with(std::cell::Cell::get);
    let selection = SourceSelection::capture(&[fixture.path("source")], &NO_CANCEL).unwrap();
    assert_eq!(CONTENT_OPENS.with(std::cell::Cell::get), before);
    assert!(!fixture.path("state").exists());
    assert_eq!(selection.description.total, 21);
    assert_eq!(selection.description.entries.len(), 3);
    assert!(selection.description.entries.iter().any(|entry| {
        entry.path == ["source", "empty"] && entry.kind == DescriptorKind::Directory
    }));
    let mut progress = Vec::new();
    let export = selection
        .prepare(
            &fixture.path("state"),
            "0123456789abcdef0123456789abcdef",
            MAX_TOTAL,
            &NO_CANCEL,
            |bytes| progress.push(bytes),
        )
        .unwrap();
    assert_eq!(export.manifest.description(), selection.description);
    assert_eq!(progress.last(), Some(&21));
    assert!(CONTENT_OPENS.with(std::cell::Cell::get) > before);
}

#[cfg(windows)]
#[test]
fn metadata_inventory_succeeds_when_windows_denies_content_opens() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let path = fixture.path("source");
    fs::write(&path, b"content is locked").unwrap();
    let guard = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let before = CONTENT_OPENS.with(std::cell::Cell::get);
    let selection = SourceSelection::capture(&[path], &NO_CANCEL).unwrap();
    assert_eq!(CONTENT_OPENS.with(std::cell::Cell::get), before);
    assert!(
        selection
            .prepare(
                &fixture.path("state"),
                "0123456789abcdef0123456789abcdef",
                MAX_TOTAL,
                &NO_CANCEL,
                |_| {},
            )
            .is_err()
    );
    drop(guard);
    assert!(
        selection
            .prepare(
                &fixture.path("state"),
                "0123456789abcdef0123456789abcdef",
                MAX_TOTAL,
                &NO_CANCEL,
                |_| {},
            )
            .is_ok()
    );
}

#[test]
fn inventory_rejects_changed_or_replaced_files_before_reading_any_contents() {
    for replace in [false, true] {
        let fixture = Fixture::new();
        let path = fixture.path("source");
        fs::write(&path, b"original").unwrap();
        let selection = SourceSelection::capture(std::slice::from_ref(&path), &NO_CANCEL).unwrap();
        if replace {
            fs::rename(&path, fixture.path("old-source")).unwrap();
            fs::write(&path, b"original").unwrap();
        } else {
            fs::write(&path, b"changed length").unwrap();
        }
        let before = CONTENT_OPENS.with(std::cell::Cell::get);
        assert!(
            selection
                .prepare(
                    &fixture.path("state"),
                    "0123456789abcdef0123456789abcdef",
                    MAX_TOTAL,
                    &NO_CANCEL,
                    |_| {},
                )
                .is_err()
        );
        assert_eq!(CONTENT_OPENS.with(std::cell::Cell::get), before);
        assert!(!fixture.path("state").exists());
    }
}

#[test]
fn clipboard_capture_allows_local_folder_renames_and_rejects_rebound_sources() {
    for rename_parent in [false, true] {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.path("parent/source")).unwrap();
        fs::write(fixture.path("parent/source/data"), b"original").unwrap();
        let selection =
            SourceSelection::capture(&[fixture.path("parent/source")], &NO_CANCEL).unwrap();
        if rename_parent {
            fs::rename(fixture.path("parent"), fixture.path("old-parent")).unwrap();
            fs::create_dir_all(fixture.path("parent/source")).unwrap();
            fs::write(fixture.path("parent/source/data"), b"replacement").unwrap();
        } else {
            fs::rename(
                fixture.path("parent/source"),
                fixture.path("parent/old-source"),
            )
            .unwrap();
            fs::create_dir(fixture.path("parent/source")).unwrap();
            fs::write(fixture.path("parent/source/data"), b"replacement").unwrap();
        }
        assert!(
            selection
                .prepare(
                    &fixture.path("state"),
                    "0123456789abcdef0123456789abcdef",
                    MAX_TOTAL,
                    &NO_CANCEL,
                    |_| {},
                )
                .is_err()
        );
        assert!(!fixture.path("state").exists());
    }
}

#[test]
fn inventory_rejects_added_children_budget_changes_and_mutated_display_metadata() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.path("source")).unwrap();
    fs::write(fixture.path("source/data"), b"payload").unwrap();
    let selection = SourceSelection::capture(&[fixture.path("source")], &NO_CANCEL).unwrap();
    assert!(
        selection
            .prepare(
                &fixture.path("state"),
                "0123456789abcdef0123456789abcdef",
                6,
                &NO_CANCEL,
                |_| {},
            )
            .is_err()
    );
    assert!(!fixture.path("state").exists());
    fs::write(fixture.path("source/new-data"), b"new").unwrap();
    assert!(
        selection
            .prepare(
                &fixture.path("state"),
                "0123456789abcdef0123456789abcdef",
                MAX_TOTAL,
                &NO_CANCEL,
                |_| {},
            )
            .is_err()
    );
    let mut selection =
        SourceSelection::capture(&[fixture.path("source/data")], &NO_CANCEL).unwrap();
    selection.description.name = "different".into();
    assert!(
        selection
            .prepare(
                &fixture.path("state"),
                "0123456789abcdef0123456789abcdef",
                MAX_TOTAL,
                &NO_CANCEL,
                |_| {},
            )
            .is_err()
    );
    assert!(!fixture.path("state").exists());
    assert!(SourceSelection::capture(&[fixture.path("source")], &AtomicBool::new(true)).is_err());
}

#[cfg(unix)]
#[test]
fn inventory_rejects_directory_links_and_special_files_without_content_opens() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let fixture = Fixture::new();
    fs::create_dir(fixture.path("source")).unwrap();
    fs::create_dir(fixture.path("outside")).unwrap();
    symlink(fixture.path("outside"), fixture.path("source/link")).unwrap();
    let before = CONTENT_OPENS.with(std::cell::Cell::get);
    assert!(SourceSelection::capture(&[fixture.path("source")], &NO_CANCEL).is_err());
    fs::remove_file(fixture.path("source/link")).unwrap();
    fs::write(fixture.path("source/unreadable"), b"private bytes").unwrap();
    fs::set_permissions(
        fixture.path("source/unreadable"),
        fs::Permissions::from_mode(0o0),
    )
    .unwrap();
    let selection = SourceSelection::capture(&[fixture.path("source")], &NO_CANCEL).unwrap();
    assert_eq!(selection.description.total, 13);
    assert_eq!(CONTENT_OPENS.with(std::cell::Cell::get), before);
    let fifo = std::ffi::CString::new(fixture.path("fifo").as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: `fifo` is a NUL-terminated path inside the disposable fixture
    // directory and the call only creates the node.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    assert!(SourceSelection::capture(&[fixture.path("fifo")], &NO_CANCEL).is_err());
    assert_eq!(CONTENT_OPENS.with(std::cell::Cell::get), before);
}
