//! Populates a synthetic four-computer workspace and its settings fixtures.

use crate::{
    gui::{Desktop, Page, preview::sync_input_status},
    workspace::Node,
};
use eframe::egui;

impl Desktop {
    pub(super) fn workspace_fixture(&mut self, case: &str, local: &Node) {
        let mut members = std::collections::BTreeMap::new();
        for (index, (name, platform, key)) in [
            ("Studio PC", "windows", self.public_key.clone()),
            ("Ubuntu mini", "linux", "11".repeat(32)),
            ("Ubuntu laptop", "linux", "33".repeat(32)),
            ("Office PC", "windows", "44".repeat(32)),
        ]
        .into_iter()
        .enumerate()
        {
            let mut node = local.clone();
            node.key = key.clone();
            node.name = name.into();
            node.diagnostics.platform = platform.into();
            node.hardware.keyboard = index == 0;
            node.hardware.mouse = index == 0;
            if index != 0 {
                node.devices.keyboards.clear();
                node.devices.mice.clear();
            }
            node.hardware.audio_score = if index == 0 { 99 } else { 20 };
            node.hardware.audio_name = if index == 0 {
                "USB Headphones"
            } else {
                "System speakers"
            }
            .into();
            node.hardware.microphone_score = if index == 1 { 99 } else { 20 };
            node.hardware.microphone_name = if index == 1 {
                "USB microphone"
            } else {
                "Built-in microphone"
            }
            .into();
            node.hardware.microphone_receive = true;
            node.monitor.enabled = index < 2;
            node.monitor.id = format!("fixture-display-{index}");
            node.monitor.name = if index < 2 {
                "Shared display"
            } else if index == 2 {
                "Built-in display"
            } else {
                "Office display"
            }
            .into();
            node.monitor.fingerprint = format!("{:02x}", index + 11).repeat(32);
            node.monitor.input = (index < 2).then_some(if index == 0 { 15 } else { 17 });
            let varied = case.starts_with("shared-four-layout");
            node.devices.displays = vec![crate::workspace::devices::Display {
                id: node.monitor.id.clone(),
                name: node.monitor.name.clone(),
                fingerprint: node.monitor.fingerprint.clone(),
                native: Some(crate::edge::NativeScreen {
                    native_id: format!("fixture-screen-{index}"),
                    rect: crate::edge::ScreenRect {
                        x: 0,
                        y: 0,
                        width: if varied && index == 3 { 2560 } else { 1920 },
                        height: if varied && index == 2 {
                            1200
                        } else if varied && index == 3 {
                            1440
                        } else {
                            1080
                        },
                    },
                    epoch: index as u64 + 1,
                }),
            }];
            if varied && index == 0 {
                node.devices
                    .displays
                    .push(crate::workspace::devices::Display {
                        id: "fixture-portrait".into(),
                        name: "Portrait display".into(),
                        fingerprint: "aa".repeat(32),
                        native: Some(crate::edge::NativeScreen {
                            native_id: "fixture-screen-portrait".into(),
                            rect: crate::edge::ScreenRect {
                                x: -1080,
                                y: 0,
                                width: 1080,
                                height: 1920,
                            },
                            epoch: 10,
                        }),
                    });
            }
            node.shared = Default::default();
            if case.starts_with("shared-four-phones") {
                node.diagnostics
                    .logs
                    .push(crate::gui::topology::PHONE_RELAY_CAPABILITY.into());
                let phones: &[(u8, &str, &str)] = match index {
                    0 => &[(0xaa, "Pixel phone", ""), (0xbb, "Galaxy phone", "-local")],
                    1 => &[(0xdd, "Living room phone", "")],
                    3 => &[(0xcc, "Tablet", "-offline")],
                    _ => &[],
                };
                for (key, name, state) in phones {
                    let device = crate::audio::AudioDevice {
                        id: format!(
                            "desk-switch-phone{state}:{}",
                            format!("{key:02x}").repeat(32)
                        ),
                        name: (*name).into(),
                        default: false,
                    };
                    node.devices.keyboards.push(device.clone());
                    node.devices.mice.push(device);
                }
            }
            node.ack.clear();
            if let Some(management) = &mut node.management {
                management.update.ready = false;
                management.update.version = None;
                management.update.channel_version = None;
            }
            let mut preferences = crate::group::model::MemberPreferences::default();
            preferences.audio.volume = [100, 50, 25, 15][index];
            members.insert(
                key,
                crate::group::model::Member {
                    node,
                    address: format!("192.0.2.{}:45880", index + 1).parse().unwrap(),
                    online: true,
                    native_output: (index == 0).then_some(crate::workspace::AudioLevel {
                        volume: 90,
                        muted: false,
                    }),
                    preferences,
                    input_ready: 1,
                },
            );
        }
        let mut state = crate::group::model::Workspace {
            hub: self.public_key.clone(),
            authority: None,
            revision: 8,
            settings: crate::group::model::Settings {
                clipboard_enabled: true,
                microphone_enabled: true,
                monitor_enabled: true,
                ..Default::default()
            },
            edge_paused: false,
            edge_policy_revision: 0,
            members,
            phone_remotes: Default::default(),
            active_input: Some("11".repeat(32)),
            input_intent: None,
            input_request: 0,
            active_input_entry: None,
            activation: 1,
            active_monitor: Some("11".repeat(32)),
            confirmed_monitor: Some("11".repeat(32)),
            monitor_command: None,
            layout: Default::default(),
            active_display: None,
            display_entry: None,
        };
        state.bind_microphone();
        if case == "shared-four-offline" {
            state.members.get_mut(&"33".repeat(32)).unwrap().online = false;
        }
        if case == "shared-four-muted" {
            state.settings.microphone_level.muted = true;
            state.settings.audio_enabled = false;
            state.settings.keyboard_enabled = false;
        }
        if case.starts_with("shared-four-layout") {
            use crate::group::layout::{self, Point};
            state.settings.edge = true;
            state.layout = layout::draft(&state);
            state.layout.revision = 1;
            state
                .layout
                .positions
                .insert(layout::SHARED.into(), Point { x: 0, y: 0 });
            state
                .layout
                .positions
                .insert("33".repeat(32), Point { x: 0, y: -1200 });
            state
                .layout
                .positions
                .insert("44".repeat(32), Point { x: 1920, y: 0 });
            if case == "shared-four-layout-overlap" {
                state
                    .layout
                    .positions
                    .insert("44".repeat(32), Point { x: 1200, y: 200 });
            }
            if case == "shared-four-layout-offline" {
                state.members.get_mut(&"44".repeat(32)).unwrap().online = false;
            }
            if case == "shared-four-layout-unavailable" {
                state
                    .members
                    .get_mut(&"33".repeat(32))
                    .unwrap()
                    .node
                    .devices
                    .displays[0]
                    .native = None;
            }
            if case == "shared-four-layout-unknown" {
                state.confirmed_monitor = None;
            }
        }
        sync_input_status(&mut state);
        self.group.workspace = Some(state);
        self.group.preview = true;
        self.group.selected = self.public_key.clone();
        #[cfg(feature = "android-remote")]
        if case.starts_with("shared-four-phones") {
            self.mobile.fixture();
            if case == "shared-four-phones-settings" {
                self.ctx.data_mut(|data| {
                    data.insert_temp(
                        egui::Id::new(crate::gui::preview::SHOW_PHONE_SETTINGS),
                        true,
                    );
                });
            }
        }
        if matches!(
            case,
            "shared-four-settings"
                | "shared-four-phones-settings"
                | "shared-four-settings-error"
                | "shared-four-update-download-error"
                | "shared-four-edge-settings"
        ) {
            self.page = Page::Application;
        }
        if case == "shared-four-update-download-error" {
            let status = crate::gui::update_failure_status(
                true,
                &anyhow::anyhow!("Could not contact GitHub: http status: 504"),
            );
            let update = &mut self
                .group
                .workspace
                .as_mut()
                .unwrap()
                .members
                .get_mut(&self.public_key)
                .unwrap()
                .node
                .management
                .as_mut()
                .unwrap()
                .update;
            update.failed = true;
            update.status = status;
            update.ready = true;
            update.version = Some("99.0.0".into());
        }
        if case == "shared-four-settings-error" {
            self.notice = Some(("The selected monitor is unavailable".into(), true));
        }
        if case == "shared-four-edge-settings" || case == "shared-four-edge-paused-quick-controls" {
            let workspace = self.group.workspace.as_mut().unwrap();
            workspace.settings.edge = true;
            workspace.edge_paused = case.ends_with("quick-controls");
        }
        if case == "shared-four-reconnecting" || case == "shared-four-waiting" {
            let waiting = case == "shared-four-waiting";
            self.group.coordination = Some(crate::gui::group::Coordination {
                writable: false,
                online: if waiting { 2 } else { 3 },
                quorum: 3,
            });
            self.group
                .workspace
                .as_mut()
                .unwrap()
                .members
                .get_mut(&"44".repeat(32))
                .unwrap()
                .online = false;
            if waiting {
                self.group
                    .workspace
                    .as_mut()
                    .unwrap()
                    .members
                    .get_mut(&"33".repeat(32))
                    .unwrap()
                    .online = false;
            }
        }
        if case.starts_with("shared-four-transfers") {
            self.preview_transfers(case);
        }
        if case == "shared-four-file-progress-native" {
            self.preview_transfers("shared-four-transfers");
            self.transfers.close();
            self.transfers
                .preview
                .retain(|transfer| transfer.id == "active-fixture");
            let transfer = self.transfers.preview.first_mut().unwrap();
            transfer.direction = crate::group::file_transfer::Direction::Receiving;
            transfer.origin = crate::group::file_transfer::Origin::Clipboard;
            transfer.phase = crate::group::file_transfer::Phase::Paused;
            transfer.pause_reason = Some(crate::group::file_transfer::PauseReason::User);
            transfer.paste = Some(crate::group::file_transfer::PasteView {
                operation: crate::group::file_transfer::Operation::Copy,
                stage: crate::group::file_transfer::PasteStage::Paused,
                destination: None,
                reports_completion: false,
            });
            self.file_progress.started(transfer.id.clone(), &self.ctx);
            if std::env::var_os("DESK_SWITCH_RENDER_PROBE").is_some() {
                self.file_progress.native_probe_offscreen();
            }
            self.hidden = true;
            self.ctx.send_viewport_cmd_to(
                egui::ViewportId::ROOT,
                egui::ViewportCommand::Visible(false),
            );
        } else if case.starts_with("shared-four-file-progress") {
            self.file_progress.set_preview(case);
        }
        if case == "shared-four-diagnostics" {
            self.page = Page::Diagnostics;
        }
        if case == "shared-four-ip" {
            self.preview_manual_connection();
        }
        if case.starts_with("shared-four-layout") {
            self.page = Page::Application;
            let workspace = self.group.workspace.as_ref().unwrap();
            self.group.layout_editor.open(workspace);
            let focus = match case {
                "shared-four-layout-offline" | "shared-four-layout-overlap" => {
                    Some("44".repeat(32))
                }
                "shared-four-layout-unavailable" => Some("33".repeat(32)),
                _ => None,
            };
            if let Some(computer) = focus {
                self.group
                    .layout_editor
                    .preview_select_computer(workspace, &computer);
            }
            if case == "shared-four-layout-stale" {
                self.group.workspace.as_mut().unwrap().layout.revision += 1;
            }
        }
        self.preview_scroll = 0.0;
    }
}
