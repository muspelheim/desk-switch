//! Prepares the isolated native worker profile and migrates an existing portal grant.

use super::{Kind, Spec};
use crate::{config, gui::model::Preferences};
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

pub(super) fn configure(root: &Path, spec: &Spec) -> Result<PathBuf> {
    crate::group::model::valid_key(&spec.peer)?;
    ensure!(
        spec.name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
        "Invalid service profile"
    );
    let services = root.join("group-services");
    let dir = services.join(&spec.name);
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(services, std::fs::Permissions::from_mode(0o700))?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    if !dir.join("identity").exists() {
        std::fs::copy(root.join("identity"), dir.join("identity"))?;
    }
    config::write_atomic(&dir.join("peer"), &spec.peer)?;
    config::save_settings(
        &dir,
        &config::FileSettings {
            monitor: None,
            edge: None,
            routes: (spec.kind == Kind::Input).then(|| spec.routes.clone()),
            #[cfg(target_os = "linux")]
            absolute_input: (spec.kind == Kind::Input).then_some(spec.absolute_input),
            capture: Some(config::CaptureSettings {
                devices: spec.capture.clone(),
                keyboard: spec.keyboard.clone(),
                mouse: spec.mouse.clone(),
                sharing: spec.sharing,
            }),
        },
    )?;
    let prefs = Preferences {
        show_remote_cursor: spec.cursor,
        autostart: false,
        auto_connect: false,
        auto_update: false,
        ..Default::default()
    };
    prefs.save(&dir)?;
    if spec.kind == Kind::Input {
        migrate_portal_token(root, &dir)?;
        config::write_atomic(&dir.join("group-input"), "1")?;
    }
    Ok(dir)
}

fn migrate_portal_token(root: &Path, dir: &Path) -> Result<()> {
    let source = root.join("wayland-restore-token");
    let destination = dir.join("wayland-restore-token");
    if source.exists() && !destination.exists() {
        // Portal restore tokens are single use. Move the old token while its
        // session lock is available, and preserve any newer group grant.
        let _lock = config::lock(root, "portal.lock")?;
        if source.exists() && !destination.exists() {
            std::fs::rename(source, destination)
                .context("Moving the existing Wayland permission into the group input profile")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Path, config, configure};
    use crate::{gui::group_data::plan::desired, workspace::hardware::InputEndpoint};

    #[test]
    fn native_profile_keeps_identity_permissions_and_token_when_switching_between_three_targets() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "desk-switch-group-profile-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        let identity = config::create_identity(&root).unwrap();
        config::write_atomic(&root.join("wayland-restore-token"), "existing-portal-grant").unwrap();
        let mut state = crate::group::model::tests::fixture(4);
        state.settings.edge = true;
        let source = state.plan().input.unwrap();
        let endpoint = InputEndpoint {
            info: crate::audio::AudioDevice {
                id: "combined-hid".into(),
                name: "Fixture HID".into(),
                default: true,
            },
            path: root.join("fixture-event"),
            #[cfg(target_os = "linux")]
            generation: None,
            keyboard: true,
            mouse: true,
        };
        let inputs = vec![endpoint.clone(), endpoint];
        for target in state
            .members
            .keys()
            .filter(|key| *key != &source)
            .cloned()
            .collect::<Vec<_>>()
        {
            state.active_input = Some(target.clone());
            let wanted = desired(&state, &source, &inputs, true).unwrap();
            assert_eq!(wanted["input"].capture.len(), 1);
            let profile = configure(&root, &wanted["input"]).unwrap();
            assert_eq!(profile, root.join("group-services").join("input"));
            assert_eq!(
                config::load_identity(&profile).unwrap().public,
                identity.public
            );
            assert_eq!(config::hex(&config::load_peer(&profile).unwrap()), target);
            let settings = config::read_settings(&profile).unwrap();
            assert!(
                settings.monitor.is_none(),
                "native workers must not send another DDC command"
            );
            assert!(
                settings.edge.is_none(),
                "groups must not enable the legacy right-edge cycle"
            );
            assert_eq!(settings.routes, Some(wanted["input"].routes.clone()));
            assert_eq!(
                std::fs::read_to_string(profile.join("wayland-restore-token")).unwrap(),
                "existing-portal-grant"
            );
            assert!(!root.join("wayland-restore-token").exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                for path in [
                    profile.join("identity"),
                    profile.join("peer"),
                    profile.join("settings.toml"),
                    profile.join("wayland-restore-token"),
                ] {
                    assert_eq!(
                        std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                        0o600
                    );
                }
                assert_eq!(
                    std::fs::metadata(profile).unwrap().permissions().mode() & 0o777,
                    0o700
                );
            }
        }
        config::write_atomic(&root.join("wayland-restore-token"), "stale-original-grant").unwrap();
        let wanted = desired(&state, &source, &inputs, true).unwrap();
        let profile = configure(&root, &wanted["input"]).unwrap();
        assert_eq!(
            std::fs::read_to_string(profile.join("wayland-restore-token")).unwrap(),
            "existing-portal-grant"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
