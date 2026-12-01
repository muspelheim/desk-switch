use super::{
    CANCELLATION_LIMIT, cancellation, remember_cancel, remember_cancel_with_limit, was_cancelled,
};
use crate::group::file_transfer::storage::test_support::Fixture;
use std::fs;

#[test]
fn unknown_export_cancellation_is_durable_and_bound_to_workspace_and_pinned_peer() {
    let fixture = Fixture::new();
    let state = fixture.path("state");
    let peer = "ab".repeat(32);
    let other_peer = "cd".repeat(32);
    let id = "11".repeat(16);
    assert!(!was_cancelled(&state, "workspace-a", &peer, &id).unwrap());
    assert!(!state.exists());
    remember_cancel(&state, "workspace-a", &peer, &id).unwrap();
    remember_cancel(&state, "workspace-a", &peer, &id).unwrap();
    assert!(was_cancelled(&state, "workspace-a", &peer, &id).unwrap());
    assert!(!was_cancelled(&state, "workspace-b", &peer, &id).unwrap());
    assert!(!was_cancelled(&state, "workspace-a", &other_peer, &id).unwrap());
    assert!(!was_cancelled(&state, "workspace-a", &peer, &"22".repeat(16)).unwrap());
    assert!(!state.join("file-transfer/exports").exists());
    assert_eq!(
        fs::read_dir(state.join("file-transfer/cancellations"))
            .unwrap()
            .count(),
        1
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(state.join("file-transfer/cancellations"))
                .unwrap()
                .permissions()
                .mode()
                & 0o077,
            0
        );
    }
}
#[test]
fn cancellation_capacity_never_evicts_or_silently_acknowledges_another_export() {
    let fixture = Fixture::new();
    let state = fixture.path("state");
    let peer = "ab".repeat(32);
    for id in ["11".repeat(16), "22".repeat(16)] {
        remember_cancel_with_limit(&state, "workspace", &peer, &id, 2).unwrap();
    }
    assert!(remember_cancel_with_limit(&state, "workspace", &peer, &"33".repeat(16), 2).is_err());
    remember_cancel_with_limit(&state, "workspace", &peer, &"11".repeat(16), 2).unwrap();
    assert!(was_cancelled(&state, "workspace", &peer, &"11".repeat(16)).unwrap());
    assert!(was_cancelled(&state, "workspace", &peer, &"22".repeat(16)).unwrap());
    assert!(!was_cancelled(&state, "workspace", &peer, &"33".repeat(16)).unwrap());
}
#[test]
fn cancellation_binding_corruption_and_oversized_metadata_fail_closed_without_overwrite() {
    let fixture = Fixture::new();
    let state = fixture.path("state");
    let peer = "ab".repeat(32);
    let id = "11".repeat(16);
    remember_cancel(&state, "workspace", &peer, &id).unwrap();
    let (mut binding, name) = cancellation("workspace", &peer, &id).unwrap();
    binding.workspace = "different-workspace".into();
    let metadata = state.join("file-transfer/cancellations").join(name);
    let altered = serde_json::to_vec(&binding).unwrap();
    fs::write(&metadata, &altered).unwrap();
    assert!(was_cancelled(&state, "workspace", &peer, &id).is_err());
    assert!(remember_cancel(&state, "workspace", &peer, &id).is_err());
    assert_eq!(fs::read(&metadata).unwrap(), altered);
    fs::write(&metadata, vec![b' '; CANCELLATION_LIMIT + 1]).unwrap();
    assert!(was_cancelled(&state, "workspace", &peer, &id).is_err());
    assert!(remember_cancel(&state, "workspace", &peer, &id).is_err());
}
