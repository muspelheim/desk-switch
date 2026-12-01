//! Regression tests for the workspace route model and attached device list.

use super::WorkspaceVisual;
use crate::gui::view::device_icons::{DeviceIcon, attached_device_names};
use crate::{group::model::tests::fixture, workspace::Selection};

fn key(index: usize) -> String {
    format!("{index:064x}")
}

#[test]
fn input_icons_follow_the_confirmed_receiver_and_return_to_the_source() {
    use crate::lifecycle::InputStatus::{Here, Peer};

    let mut workspace = fixture(3);
    let source = key(1);
    let receiver = key(2);
    let assert_target = |workspace: &crate::group::model::Workspace, target: Option<&str>| {
        let visual = WorkspaceVisual::from_workspace(workspace);
        for key in workspace.members.keys() {
            let devices = visual.member_devices(workspace, key);
            for icon in [DeviceIcon::Keyboard, DeviceIcon::Mouse] {
                let enabled = if icon == DeviceIcon::Keyboard {
                    workspace.settings.keyboard_enabled
                } else {
                    workspace.settings.mouse_enabled
                };
                assert_eq!(
                    devices[icon.index()]
                        .as_ref()
                        .map(|device| device.key.as_str()),
                    (enabled && target == Some(key.as_str())).then_some(source.as_str()),
                );
            }
        }
    };

    workspace.members.get_mut(&source).unwrap().node.input = Some(Here);
    workspace.members.get_mut(&receiver).unwrap().node.input = Some(Peer);
    assert_target(&workspace, Some(&source));
    workspace.activate(&source, &receiver, None).unwrap();
    assert_target(&workspace, Some(&source));

    workspace.members.get_mut(&source).unwrap().node.input = Some(Peer);
    assert_target(&workspace, None);
    workspace.members.get_mut(&receiver).unwrap().node.input = Some(Here);
    assert_target(&workspace, Some(&receiver));
    workspace.members.get_mut(&key(3)).unwrap().node.input = Some(Here);
    assert_target(&workspace, None);
    workspace.members.get_mut(&key(3)).unwrap().node.input = Some(Peer);

    workspace.settings.keyboard_enabled = false;
    assert_target(&workspace, Some(&receiver));
    workspace.return_input().unwrap();
    assert_target(&workspace, Some(&receiver));
    workspace.members.get_mut(&receiver).unwrap().online = false;
    assert_target(&workspace, None);
    workspace.members.get_mut(&source).unwrap().node.input = Some(Here);
    assert_target(&workspace, Some(&source));
}

#[test]
fn attached_devices_follow_each_computers_inventory_independently_of_routes() {
    use crate::{
        audio::AudioDevice,
        group::model::Workspace,
        workspace::{Node, devices, hardware},
    };

    let mut workspace = fixture(2);
    let windows = key(1);
    let ubuntu = key(2);
    let mut old = workspace.members[&windows].node.clone();
    let mut new = workspace.members[&ubuntu].node.clone();
    let headset = AudioDevice {
        id: "usb-headset".into(),
        name: "USB headset".into(),
        default: false,
    };
    let microphone = AudioDevice {
        id: "usb-microphone".into(),
        name: "USB microphone".into(),
        default: false,
    };
    old.devices.speakers.push(headset.clone());
    old.devices.microphones.push(microphone.clone());
    old.devices.displays.push(devices::Display {
        id: "usb-display".into(),
        name: "External display".into(),
        fingerprint: String::new(),
        native: None,
    });
    workspace.settings.audio = Selection::Computer(windows.clone());
    workspace.settings.microphone_enabled = true;
    let binding = devices::Binding {
        computer: windows.clone(),
        device: microphone.id.clone(),
    };
    workspace.settings.microphone_binding = Some(binding.clone());
    let observe = |state: &mut Workspace, mut node: Node| {
        let key = node.key.clone();
        node.hardware = hardware::hardware(
            &node.devices,
            &state.members[&key].preferences.devices,
            true,
        );
        state.update_node(&key, node, None, 0).unwrap();
    };
    let attached = |state: &Workspace, key: &str, icon, name| {
        attached_device_names(&state.members[key])
            .unwrap()
            .iter()
            .any(|(kind, names)| *kind == icon && names.contains(&name))
    };
    observe(&mut workspace, old.clone());
    assert_eq!(workspace.plan().microphone, Some(binding.clone()));
    assert!(attached(
        &workspace,
        &windows,
        DeviceIcon::Keyboard,
        "keyboard"
    ));

    new.devices.keyboards.append(&mut old.devices.keyboards);
    observe(&mut workspace, old.clone());
    assert!(!attached(
        &workspace,
        &windows,
        DeviceIcon::Keyboard,
        "keyboard"
    ));
    assert!(!attached(
        &workspace,
        &ubuntu,
        DeviceIcon::Keyboard,
        "keyboard"
    ));
    observe(&mut workspace, new.clone());
    assert!(attached(
        &workspace,
        &ubuntu,
        DeviceIcon::Keyboard,
        "keyboard"
    ));
    assert!(attached(&workspace, &windows, DeviceIcon::Mouse, "mouse"));
    assert!(workspace.plan().input.is_none());

    new.devices.mice.append(&mut old.devices.mice);
    new.devices.displays.append(&mut old.devices.displays);
    new.devices
        .speakers
        .push(old.devices.speakers.pop().unwrap());
    new.devices
        .microphones
        .push(old.devices.microphones.pop().unwrap());
    observe(&mut workspace, old);
    observe(&mut workspace, new);
    for (icon, name) in [
        (DeviceIcon::Keyboard, "keyboard"),
        (DeviceIcon::Mouse, "mouse"),
        (DeviceIcon::Headphones, headset.name.as_str()),
        (DeviceIcon::Microphone, microphone.name.as_str()),
        (DeviceIcon::Display, "External display"),
    ] {
        assert!(attached(&workspace, &ubuntu, icon, name));
        assert!(!attached(&workspace, &windows, icon, name));
    }
    assert_eq!(workspace.plan().input.as_deref(), Some(ubuntu.as_str()));
    assert_eq!(workspace.plan().audio.as_deref(), Some(windows.as_str()));
    assert!(workspace.plan().microphone.is_none());
    assert_eq!(workspace.settings.microphone_binding, Some(binding));
    workspace.members.get_mut(&ubuntu).unwrap().online = false;
    assert!(attached_device_names(&workspace.members[&ubuntu]).is_none());
}

#[test]
fn every_audio_route_shows_the_selected_headphones_on_its_computer_card() {
    let mut workspace = fixture(4);
    for output in [key(2), key(3)] {
        workspace.settings.audio = Selection::Computer(output.clone());
        let visual = WorkspaceVisual::from_workspace(&workspace);
        let selected = visual.devices[DeviceIcon::Headphones.index()]
            .as_ref()
            .unwrap();
        assert_eq!(selected.key, output);
        for member in workspace.members.keys() {
            let routes = workspace.routes(member);
            if member != &output {
                assert_eq!(routes.audio_output.unwrap().key, output);
            }
            let devices = visual.member_devices(&workspace, member);
            assert!(devices[DeviceIcon::Headphones.index()].as_ref() == Some(selected));
        }
    }
}

#[test]
fn relative_mute_dims_only_that_sender_and_system_mute_dims_every_route() {
    let mut workspace = fixture(4);
    let sender = key(1);
    let output = key(2);
    let headphones = DeviceIcon::Headphones.index();
    for relative in [
        crate::workspace::AudioLevel {
            volume: 50,
            muted: true,
        },
        crate::workspace::AudioLevel {
            volume: 0,
            muted: false,
        },
    ] {
        workspace
            .members
            .get_mut(&sender)
            .unwrap()
            .preferences
            .audio = relative;
        let visual = WorkspaceVisual::from_workspace(&workspace);
        for member in workspace.members.keys() {
            let devices = visual.member_devices(&workspace, member);
            let source = devices[headphones].as_ref().unwrap();
            assert_eq!(source.key, output);
            assert_eq!(source.muted, member == &sender);
        }
    }
    for system in [
        crate::workspace::AudioLevel {
            volume: 90,
            muted: true,
        },
        crate::workspace::AudioLevel {
            volume: 0,
            muted: false,
        },
    ] {
        workspace.members.get_mut(&output).unwrap().native_output = Some(system);
        let visual = WorkspaceVisual::from_workspace(&workspace);
        assert!(visual.devices[headphones].as_ref().unwrap().muted);
        for member in workspace.members.keys() {
            assert!(
                visual.member_devices(&workspace, member)[headphones]
                    .as_ref()
                    .unwrap()
                    .muted
            );
        }
    }
}

#[test]
fn disabled_or_unavailable_audio_routes_stay_unshared() {
    let mut workspace = fixture(4);
    let headphones = DeviceIcon::Headphones.index();
    workspace.settings.audio = Selection::Computer(key(2));
    workspace.members.get_mut(&key(3)).unwrap().online = false;
    workspace.members.get_mut(&key(4)).unwrap().node.version = None;
    let visual = WorkspaceVisual::from_workspace(&workspace);
    for unavailable in [key(3), key(4)] {
        assert!(visual.member_devices(&workspace, &unavailable)[headphones].is_none());
    }
    workspace.settings.audio_enabled = false;
    let visual = WorkspaceVisual::from_workspace(&workspace);
    assert!(visual.devices[headphones].is_none());
    for member in workspace.members.keys() {
        assert!(visual.member_devices(&workspace, member)[headphones].is_none());
    }
    workspace.settings.audio_enabled = true;
    workspace.members.get_mut(&key(2)).unwrap().online = false;
    let visual = WorkspaceVisual::from_workspace(&workspace);
    for member in workspace.members.keys() {
        assert!(visual.member_devices(&workspace, member)[headphones].is_none());
    }
}
