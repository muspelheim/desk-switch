use crate::group::clipboard_files::windows::cloud::hydration::{
    cancelled_range_covers, requested_range, valid_range,
};
use crate::group::clipboard_files::windows::cloud::move_target::move_target;
use crate::group::clipboard_files::windows::cloud::paths::{decode_identity, source_identity};
use crate::group::clipboard_files::windows::cloud::publication::same_selection;
use crate::group::clipboard_files::windows::cloud::root::LivePermit;
use crate::group::clipboard_files::windows::cloud::state::{Coverage, retain_native_session};
use crate::group::clipboard_files::windows::cloud::{LIVE_ROOTS, ROOT_LIMIT};
use crate::group::file_transfer::protocol::Operation;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

#[test]
fn identities_bind_root_and_entry_without_ambient_paths() {
    let token = [7u8; 16];
    let identity = source_identity(&token, 4);
    assert_eq!(decode_identity(&identity, &token, 5), Some(4));
    assert_eq!(decode_identity(&identity, &token, 4), None);
    assert_eq!(decode_identity(&identity, &[8u8; 16], 5), None);
    assert_eq!(decode_identity(&identity[..23], &token, 5), None);
    let mut changed = identity;
    changed[0] ^= 1;
    assert_eq!(decode_identity(&changed, &token, 5), None);
}

#[test]
fn identical_provider_paths_remain_current_after_owner_or_serial_rewrite() {
    let original = vec![PathBuf::from(r"\\?\C:\Cache\offer-1\Folder")];
    let manager = vec![PathBuf::from(r"c:\cache\offer-1\Folder")];
    assert!(same_selection(
        &original,
        Operation::Copy,
        &manager,
        Operation::Copy
    ));
    assert!(!same_selection(
        &original,
        Operation::Move,
        &manager,
        Operation::Copy
    ));
    assert!(!same_selection(
        &original,
        Operation::Copy,
        &[PathBuf::from(r"C:\Cache\offer-2\Folder")],
        Operation::Copy
    ));
    assert!(!same_selection(
        &original,
        Operation::Copy,
        &[],
        Operation::Copy
    ));
}

#[test]
fn data_ranges_are_aligned_bounded_and_overflow_checked() {
    assert!(valid_range(0, 4096, 8192));
    assert!(valid_range(4096, 13, 4109));
    assert!(!valid_range(-1, 4096, 8192));
    assert!(!valid_range(1, 4096, 8192));
    assert!(!valid_range(0, -1, 8192));
    assert!(!valid_range(0, 0, 8192));
    assert!(!valid_range(4096, 8192, 8192));
    assert!(!valid_range(i64::MAX - 4095, i64::MAX, u64::MAX));
    assert_eq!(requested_range(4096, -1, 8193), Some((4096, 4097)));
    assert_eq!(requested_range(0, -1, 17), Some((0, 17)));
    assert_eq!(requested_range(4096, 4096, 4109), Some((4096, 13)));
    assert_eq!(requested_range(0, -2, 8192), None);
    assert_eq!(requested_range(0, 1, 8192), None);
}

#[test]
fn tiny_reads_do_not_authorize_move_and_disjoint_ranges_merge() {
    let mut coverage = Coverage::default();
    coverage.add(0, 4096, 16_384).unwrap();
    assert!(!coverage.covers(16_384));
    coverage.add(12_288, 4096, 16_384).unwrap();
    assert!(!coverage.covers(16_384));
    coverage.add(8192, 4096, 16_384).unwrap();
    assert!(!coverage.covers(16_384));
    coverage.add(4096, 4096, 16_384).unwrap();
    assert!(coverage.covers(16_384));
    coverage.add(0, 16_384, 16_384).unwrap();
    assert_eq!(coverage.ranges(), [(0, 16_384)]);
    assert!(coverage.add(u64::MAX, 1, u64::MAX).is_err());
}

#[test]
fn consumer_coverage_does_not_transfer_between_processes_or_entries() {
    let mut reads = BTreeMap::new();
    let mut coverage = Coverage::default();
    coverage.add(0, 8192, 8192).unwrap();
    reads.insert((7u32, 100u64, 3usize), coverage);
    assert!(
        reads
            .get(&(7, 100, 3))
            .is_some_and(|coverage| coverage.covers(8192))
    );
    assert!(
        !reads
            .get(&(8, 100, 3))
            .is_some_and(|coverage| coverage.covers(8192))
    );
    assert!(
        !reads
            .get(&(7, 101, 3))
            .is_some_and(|coverage| coverage.covers(8192))
    );
    assert!(
        !reads
            .get(&(7, 100, 4))
            .is_some_and(|coverage| coverage.covers(8192))
    );
}

#[test]
fn partial_range_cancel_keeps_other_native_reads_alive() {
    assert!(!cancelled_range_covers(0, 4096, (0, 8192)));
    assert!(!cancelled_range_covers(4096, 4096, (0, 8192)));
    assert!(cancelled_range_covers(0, 8192, (0, 8192)));
    assert!(cancelled_range_covers(0, -1, (4096, 8192)));
    assert!(!cancelled_range_covers(-1, 8192, (0, 8192)));
}

#[test]
fn completed_moves_release_native_sessions_beyond_root_limit() {
    assert!(retain_native_session(Operation::Move, false, false));
    assert!(retain_native_session(Operation::Move, true, true));
    assert!(!retain_native_session(Operation::Move, false, true));
    let before = LIVE_ROOTS.load(Ordering::Acquire);
    for _ in 0..ROOT_LIMIT * 4 {
        let permit = LivePermit::acquire().unwrap();
        assert!(!retain_native_session(Operation::Move, false, true));
        drop(permit);
    }
    assert_eq!(LIVE_ROOTS.load(Ordering::Acquire), before);
}

#[test]
fn move_targets_require_out_of_root_volume_relative_paths() {
    let root = Path::new(r"C:\cache\offer-1");
    let volume = Path::new("C:");
    assert_eq!(
        move_target(volume, &OsString::from(r"\Users\Name\file.txt"), root).unwrap(),
        PathBuf::from(r"C:\Users\Name\file.txt")
    );
    assert!(move_target(volume, &OsString::from(r"\cache\offer-1\file"), root).is_err());
    assert!(move_target(volume, &OsString::from(r"\Users\..\file"), root).is_err());
    assert!(move_target(volume, &OsString::from(r"D:\file"), root).is_err());
}
