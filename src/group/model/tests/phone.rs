//! Approval and revocation of phone access to a workspace.

use super::super::{Authority, PHONE_WORKSPACE_CAPABILITY, Workspace};
use super::{fixture, key};

#[test]
fn phone_access_is_committed_to_one_workspace_and_revocable() {
    let mut state = fixture(10);
    let workspace = key(41);
    state.authority = Some(Authority {
        workspace_id: workspace.clone(),
        term: 1,
        index: 1,
    });
    let phone = key(42);
    assert!(
        state
            .set_phone_remote(&workspace, phone.clone(), Some("Phone".into()), false)
            .is_err()
    );
    for member in state.members.values_mut() {
        member
            .node
            .diagnostics
            .logs
            .push(PHONE_WORKSPACE_CAPABILITY.into());
    }
    assert!(
        state
            .set_phone_remote(&key(43), phone.clone(), Some("Phone".into()), false)
            .is_err()
    );
    state
        .set_phone_remote(&workspace, phone.clone(), Some("Phone".into()), false)
        .unwrap();
    let revision = state.revision;
    state
        .set_phone_remote(&workspace, phone.clone(), Some("Phone".into()), false)
        .unwrap();
    assert_eq!(state.revision, revision);
    let decoded: Workspace = serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
    assert!(decoded.phone_remotes[&phone].is_some());
    state
        .set_phone_remote(&workspace, phone.clone(), None, false)
        .unwrap();
    assert_eq!(state.phone_remotes.get(&phone), Some(&None));
    assert!(
        state
            .set_phone_remote(&workspace, phone.clone(), Some("Phone".into()), false)
            .is_err()
    );
    state
        .set_phone_remote(&workspace, phone, Some("Phone".into()), true)
        .unwrap();
    state.validate().unwrap();
}
