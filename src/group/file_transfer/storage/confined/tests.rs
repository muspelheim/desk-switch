use super::{absolute_directory, directory, open_file, sync_dir, write_new};
use crate::group::file_transfer::storage::test_support::Fixture;
use std::ffi::OsStr;

#[test]
fn directory_durability_reopens_a_capability_only_descriptor_for_real_fsync() {
    use std::os::fd::AsRawFd;
    let fixture = Fixture::new();
    let parent = absolute_directory(&fixture.0, false).unwrap();
    let child = directory(&parent, OsStr::new("durable"), true).unwrap();
    // SAFETY: the descriptor is open and the call only reads its status
    // flags.
    let flags = unsafe { libc::fcntl(child.as_raw_fd(), libc::F_GETFL) };
    assert!(
        flags >= 0 && flags & libc::O_PATH != 0,
        "The regression must exercise an actual O_PATH capability descriptor"
    );
    write_new(&child, "receipt.json", b"durably written").unwrap();
    sync_dir(&child).unwrap();
    drop(child);
    let reopened = directory(&parent, OsStr::new("durable"), false).unwrap();
    assert_eq!(
        open_file(&reopened, "receipt.json", false, false)
            .unwrap()
            .metadata()
            .unwrap()
            .len(),
        15
    );
    sync_dir(&reopened).unwrap();
}
