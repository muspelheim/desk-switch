//! Atomic settings edits and independent computer preferences.

use super::super::{MemberPreferences, Settings};
use super::{fixture, key};
use crate::workspace::AudioLevel;

#[test]
fn settings_edits_are_atomic_and_reject_stale_revisions() {
    let mut workspace = fixture(3);
    let mut settings = workspace.settings.clone();
    settings.clipboard_enabled = true;
    workspace.set_settings(0, settings).unwrap();
    let accepted = workspace.clone();
    assert!(workspace.set_settings(0, Settings::default()).is_err());
    assert_eq!(workspace, accepted);
    let member = workspace.members[&key(3)].preferences.clone();
    let mut changed = member.clone();
    changed.audio.volume = 23;
    workspace.set_member(&key(3), &member, changed).unwrap();
    let accepted = workspace.clone();
    assert!(
        workspace
            .set_member(&key(3), &member, MemberPreferences::default())
            .is_err()
    );
    assert_eq!(workspace, accepted);
    workspace.revision = u64::MAX - 1;
    let exhausted = workspace.clone();
    assert!(
        workspace
            .set_settings(workspace.revision, Settings::default())
            .is_err()
    );
    assert_eq!(workspace, exhausted);
}

#[test]
fn source_status_does_not_override_another_computers_preferences() {
    let mut workspace = fixture(3);
    workspace
        .members
        .get_mut(&key(2))
        .unwrap()
        .preferences
        .audio
        .volume = 37;
    let mut node = workspace.members[&key(2)].node.clone();
    node.shared.audio_levels.insert(
        key(1),
        AudioLevel {
            volume: 1,
            muted: true,
        },
    );
    node.shared.microphone_enabled = true;
    workspace.update_node(&key(2), node, None, 0).unwrap();
    assert_eq!(workspace.members[&key(2)].preferences.audio.volume, 37);
    assert!(!workspace.settings.microphone_enabled);
    assert_eq!(workspace.revision, 0);
    let wrong_identity = workspace.members[&key(3)].node.clone();
    assert!(
        workspace
            .update_node(&key(2), wrong_identity, None, 0)
            .is_err()
    );
}
