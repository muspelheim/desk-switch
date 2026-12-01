//! Routing and availability of shared devices across the workspace.

use super::{fixture, key};

#[test]
fn shares_input_audio_and_microphone_with_more_than_two_computers() {
    for count in [3, 7, 65] {
        let mut workspace = fixture(count);
        workspace.settings.microphone_enabled = true;
        workspace.bind_microphone();
        workspace.validate().unwrap();
        let plan = workspace.plan();
        assert_eq!(plan.input, Some(key(1)));
        assert_eq!(plan.audio, Some(key(2)));
        assert_eq!(plan.microphone.unwrap().computer, key(3));
        let owner = workspace.routes(&key(1));
        assert_eq!(owner.input_targets.len(), count - 1);
        assert_eq!(owner.audio_output.unwrap().key, key(2));
        let headphones = workspace.routes(&key(2));
        assert_eq!(headphones.audio_sources.len(), count - 1);
        assert_eq!(headphones.input_source.unwrap().key, key(1));
        let microphone = workspace.routes(&key(3));
        assert_eq!(microphone.microphone_targets.len(), count - 1);
        assert!(workspace.routes(&key(count)).clipboard_peers.is_empty());
        workspace.settings.clipboard_enabled = true;
        assert_eq!(
            workspace.routes(&key(count)).clipboard_peers.len(),
            count - 1
        );
    }
}

#[test]
fn offline_microphone_never_silently_switches_to_another_physical_device() {
    let mut workspace = fixture(4);
    workspace.settings.microphone_enabled = true;
    workspace.bind_microphone();
    let binding = workspace.settings.microphone_binding.clone();
    workspace.members.get_mut(&key(3)).unwrap().online = false;
    workspace.bind_microphone();
    assert_eq!(workspace.settings.microphone_binding, binding);
    assert!(workspace.plan().microphone.is_none());
    assert!(workspace.routes(&key(3)).microphone_targets.is_empty());
    workspace.members.get_mut(&key(3)).unwrap().online = true;
    assert_eq!(workspace.plan().microphone, binding);
}

#[test]
fn offline_or_incompatible_computers_receive_no_routes() {
    let mut workspace = fixture(4);
    workspace.settings.clipboard_enabled = true;
    workspace.members.get_mut(&key(3)).unwrap().online = false;
    workspace
        .members
        .get_mut(&key(4))
        .unwrap()
        .node
        .version
        .as_mut()
        .unwrap()
        .protocol = crate::compatibility::PROTOCOL + 1;
    assert_eq!(workspace.routes(&key(1)).input_targets.len(), 1);
    assert_eq!(workspace.routes(&key(2)).audio_sources.len(), 1);
    assert_eq!(workspace.routes(&key(1)).clipboard_peers.len(), 1);
    let offline = workspace.routes(&key(3));
    assert!(offline.clipboard_peers.is_empty());
    assert!(offline.input_source.is_none());
    assert!(offline.audio_output.is_none());
}
