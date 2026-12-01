//! Route, layout and repaint regression tests for the workspace graph.

use super::{
    CYAN, Density, PHONE_RELAY_CAPABILITY, Scene,
    glyphs::waveform,
    layout::PhoneLayout,
    motion::{Fade, MouseWave},
    phone_id, show,
};
use crate::group::model::Workspace;
use eframe::egui::{self, Pos2, Rect, Vec2};

fn add_phone(state: &mut Workspace, owner: &str, status: &str, key: &str) {
    let member = state.members.get_mut(owner).unwrap();
    let device = crate::audio::AudioDevice {
        id: format!("desk-switch-phone{status}:{key}"),
        name: "Living room remote".into(),
        default: false,
    };
    member.node.devices.keyboards.push(device.clone());
    member.node.devices.mice.push(device);
}

#[test]
fn phones_are_non_voting_input_sources_with_shared_local_and_offline_routes() {
    let mut state = crate::group::model::tests::fixture(4);
    let key = |n: u8| format!("{n:064x}");
    state.active_input = Some(key(4));
    state
        .members
        .get_mut(&key(4))
        .unwrap()
        .node
        .diagnostics
        .logs
        .push(PHONE_RELAY_CAPABILITY.into());
    state.settings.keyboard_enabled = false;
    state.settings.mouse_enabled = false;
    add_phone(&mut state, &key(1), "", &key(11));
    add_phone(&mut state, &key(1), "-local", &key(12));
    add_phone(&mut state, &key(2), "-offline", &key(13));
    let scene = Scene::from_workspace(&state, &key(1));
    assert_eq!(scene.peers.len(), 4);
    assert_eq!(scene.phones.len(), 3);
    let shared = scene
        .phones
        .iter()
        .find(|phone| phone.key == key(11))
        .unwrap();
    assert!(shared.connected && shared.shared && shared.keyboard && shared.mouse);
    assert_eq!(shared.target, Some(key(4)));
    let local = scene
        .phones
        .iter()
        .find(|phone| phone.key == key(12))
        .unwrap();
    assert!(local.connected && !local.shared);
    assert_eq!(local.target, Some(key(1)));
    let offline = scene
        .phones
        .iter()
        .find(|phone| phone.key == key(13))
        .unwrap();
    assert!(!offline.connected && offline.target.is_none());
    assert!(scene.phone_shares(2) && scene.phone_shares(3));
    assert!(scene.ports[2].source.is_none() && scene.ports[3].source.is_none());
    state.members.get_mut(&key(4)).unwrap().online = false;
    let unavailable = Scene::from_workspace(&state, &key(1));
    assert!(
        unavailable
            .phones
            .iter()
            .find(|phone| phone.key == key(11))
            .unwrap()
            .target
            .is_none()
    );
    assert!(!unavailable.phone_shares(2));
    assert!(phone_id("desk-switch-phone:invalid-key").is_none());
}

#[test]
fn multiple_phone_sources_fit_without_overlapping_pc_cards_or_each_other() {
    for (density, peer_height) in [
        (Density::Tray, 76.0),
        (Density::workspace(530.0), 88.0),
        (Density::workspace(720.0), 126.0),
    ] {
        for width in [280.0, 386.0, 700.0, 1000.0] {
            for count in [0, 1, 2, 5, 16] {
                let layout = PhoneLayout::new(width, count, density);
                let rect = Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(width, peer_height + layout.height + 150.0),
                );
                let bounds = layout.bounds(rect, peer_height);
                assert_eq!(bounds.len(), count);
                for (index, tile) in bounds.iter().enumerate() {
                    assert!(rect.contains_rect(*tile));
                    assert!(tile.top() >= peer_height);
                    assert!(tile.bottom() < peer_height + layout.height);
                    for other in &bounds[..index] {
                        assert!(!tile.intersects(*other));
                    }
                }
            }
        }
    }
}

#[test]
fn shared_phone_routes_follow_target_changes_and_do_not_keep_an_idle_animation_clock() {
    let mut state = crate::group::model::tests::fixture(2);
    let key = |n: u8| format!("{n:064x}");
    add_phone(&mut state, &key(1), "", &key(11));
    state.active_input = Some(key(2));
    state
        .members
        .get_mut(&key(2))
        .unwrap()
        .node
        .diagnostics
        .logs
        .push(PHONE_RELAY_CAPABILITY.into());
    let scene = Scene::from_workspace(&state, &key(1));
    assert_eq!(scene.phones[0].target, Some(key(2)));
    let ctx = egui::Context::default();
    assert!(settled_repaint_delay(&ctx, &scene, 0.0, false) < std::time::Duration::MAX);
    assert_eq!(
        settled_repaint_delay(&ctx, &scene, 2.0, false),
        std::time::Duration::MAX
    );
    state.active_input = Some(key(1));
    let scene = Scene::from_workspace(&state, &key(1));
    assert_eq!(scene.phones[0].target, Some(key(1)));
    assert!(settled_repaint_delay(&ctx, &scene, 2.1, false) < std::time::Duration::MAX);
    assert_eq!(
        settled_repaint_delay(&ctx, &scene, 4.0, false),
        std::time::Duration::MAX
    );
    assert_eq!(
        settled_repaint_delay(&ctx, &scene, 5.0, true),
        std::time::Duration::MAX
    );
}

#[test]
fn mouse_waves_turn_across_the_short_arc_and_fade_without_visibility_steps() {
    let initial = 179.0_f32.to_radians();
    let target = Vec2::angled((-179.0_f32).to_radians());
    let mut wave = MouseWave {
        angle: initial,
        opacity: 0.0,
        updated: 0.0,
        fade: Fade::default(),
    };
    wave.update(target, f64::INFINITY, 0.016);
    assert!(wave.angle > initial && wave.angle < initial + 2.0_f32.to_radians());
    assert_eq!(wave.opacity, 0.0);
    wave.update(target, f64::INFINITY, 0.032);
    assert!(wave.opacity > 0.0 && wave.opacity < 1.0);
    for frame in 2..=100 {
        wave.update(target, f64::INFINITY, frame as f64 * 0.016);
    }
    assert!(wave.opacity > 0.99);
    let before = wave.opacity;
    wave.update(target, 1.616, 1.616);
    assert_eq!(wave.opacity, before);
    wave.update(target, 1.616, 1.632);
    assert!(wave.opacity > 0.0 && wave.opacity < before);
    for frame in 102..=220 {
        wave.update(target, 1.616, frame as f64 * 0.016);
    }
    assert_eq!(wave.opacity, 0.0);
}

#[test]
fn microphone_bars_stack_vertically_with_clearance_inside_both_capsule_sizes() {
    let ctx = egui::Context::default();
    let center = egui::pos2(50.0, 50.0);
    for scale in [0.95, 1.85] {
        let interior = Rect::from_center_size(
            center - egui::vec2(0.0, 3.0 * scale),
            egui::vec2(9.0, 17.0) * scale,
        )
        .shrink(2.5 * scale);
        for time in [0.0, 0.5, 1.0, 2.7] {
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                waveform(ui.painter(), center, scale, CYAN, time, 4);
            });
            let mut bars = 0;
            let mut previous_y = f32::NEG_INFINITY;
            for shape in output.shapes {
                if let egui::Shape::LineSegment { points, stroke } = shape.shape {
                    bars += 1;
                    assert_eq!(points[0].y, points[1].y);
                    assert!(points[0].y > previous_y);
                    previous_y = points[0].y;
                    assert!(interior.contains_rect(
                        Rect::from_two_pos(points[0], points[1]).expand(stroke.width * 0.5)
                    ));
                }
            }
            assert_eq!(bars, 5);
        }
    }
}

#[test]
fn shared_devices_connect_their_physical_source_to_eligible_receivers() {
    let mut state = crate::group::model::tests::fixture(4);
    let key = |n: u8| format!("{n:064x}");
    state.active_input = Some(key(4));
    state.members.get_mut(&key(1)).unwrap().node.input = Some(crate::lifecycle::InputStatus::Peer);
    state.members.get_mut(&key(4)).unwrap().node.input = Some(crate::lifecycle::InputStatus::Here);
    state.settings.microphone_enabled = true;
    state.bind_microphone();
    let scene = Scene::from_workspace(&state, &key(1));
    assert_eq!(scene.ports[2].source, Some(key(1)));
    assert_eq!(scene.ports[2].destinations, [key(4)]);
    assert_eq!(scene.ports[0].source, Some(key(2)));
    assert_eq!(scene.ports[0].destinations, [key(1), key(3), key(4)]);
    assert_eq!(scene.ports[4].source, Some(key(3)));
    state.members.get_mut(&key(4)).unwrap().online = false;
    state.settings.keyboard_enabled = false;
    state.settings.microphone_level.muted = true;
    let scene = Scene::from_workspace(&state, &key(1));
    assert!(scene.ports[2].source.is_none());
    assert!(!scene.ports[0].destinations.contains(&key(4)));
    assert!(scene.ports[4].muted);
}

fn repaint_delay(
    ctx: &egui::Context,
    scene: &Scene,
    time: f64,
    minimized: bool,
) -> std::time::Duration {
    let mut input = egui::RawInput {
        time: Some(time),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 900.0))),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .minimized = Some(minimized);
    ctx.run_ui(input, |ui| {
        show(ui, scene, Density::workspace(720.0), true);
    })
    .viewport_output[&egui::ViewportId::ROOT]
        .repaint_delay
}

fn settled_repaint_delay(
    ctx: &egui::Context,
    scene: &Scene,
    time: f64,
    minimized: bool,
) -> std::time::Duration {
    // Drain egui's initial layout/repaint requests independently of the
    // workspace transition, without advancing the synthetic input clock.
    for _ in 0..8 {
        repaint_delay(ctx, scene, time, minimized);
    }
    repaint_delay(ctx, scene, time, minimized)
}

#[test]
fn workspace_transitions_finish_and_only_scene_changes_restart_them() {
    let ctx = egui::Context::default();
    let scene = Scene::from_workspace(&crate::group::model::tests::fixture(2), "");
    assert!(settled_repaint_delay(&ctx, &scene, 0.0, false) < std::time::Duration::MAX);
    for time in [0.1, 0.2, 0.36] {
        assert!(repaint_delay(&ctx, &scene, time, false) < std::time::Duration::MAX);
    }
    assert!(repaint_delay(&ctx, &scene, 0.6, false) < std::time::Duration::MAX);
    for time in [1.3, 4.0, 60.0] {
        assert_eq!(
            settled_repaint_delay(&ctx, &scene, time, false),
            std::time::Duration::MAX
        );
    }
    let mut changed = scene.clone();
    changed.ports[0].muted = !changed.ports[0].muted;
    assert!(repaint_delay(&ctx, &changed, 60.1, false) < std::time::Duration::MAX);
    assert!(repaint_delay(&ctx, &changed, 60.3, false) < std::time::Duration::MAX);
    assert_eq!(
        settled_repaint_delay(&ctx, &changed, 61.4, false),
        std::time::Duration::MAX
    );
}

#[test]
fn minimized_and_reduced_motion_scenes_do_not_schedule_animation_frames() {
    let scene = Scene::from_workspace(&crate::group::model::tests::fixture(2), "");
    for (minimized, reduced) in [(true, false), (false, true), (true, true)] {
        let ctx = egui::Context::default();
        super::super::view::motion(&ctx, reduced);
        assert_eq!(
            settled_repaint_delay(&ctx, &scene, 0.1, minimized),
            std::time::Duration::MAX
        );
    }
}
