//! Manages local device workers and applies native probe results.

use super::{
    Desktop, QueryKind,
    worker::{Kind, Worker},
};
use crate::platform::MonitorInfo;
use anyhow::{Context, Result, ensure};
use eframe::egui;

impl QueryKind {
    fn success(self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::InputAccess => {
                "Keyboard and mouse permission is saved, including after USB reconnection and restart."
            }
            #[cfg(target_os = "linux")]
            Self::NativeInputAccess => "Native keyboard and mouse permission is saved.",
            Self::Monitors => "Список устройств обновлён.",
        }
    }
}

impl Desktop {
    pub(super) fn scan(&mut self, kind: QueryKind) {
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        if self.query.is_some() {
            return;
        }
        let args: Vec<String> = match kind {
            #[cfg(target_os = "linux")]
            QueryKind::InputAccess => {
                let selection = self.input_access_selection();
                self.pair.input_access_attempts.insert(selection);
                let mut args = vec!["input-access".into()];
                args.extend(self.input_permission_paths());
                args
            }
            #[cfg(target_os = "linux")]
            QueryKind::NativeInputAccess => vec!["native-input-access".into()],
            QueryKind::Monitors => vec![
                "monitor-read".into(),
                self.prefs.workspace.monitor.id.clone(),
            ],
        };
        match Worker::start(Kind::Query, &args, &self.dir, &self.ctx) {
            Ok(worker) => self.query = Some((kind, worker)),
            Err(error) => self.notice = Some((format!("{error:#}"), true)),
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn input_access_selection(&self) -> String {
        input_generation(&self.input_permission_paths())
    }

    pub(super) fn poll_pair_workers(&mut self) {
        for (worker, failed) in [
            (&mut self.input, &mut self.pair.input_failed),
            (&mut self.monitor, &mut self.pair.monitor_failed),
            (&mut self.audio, &mut self.pair.audio_failed),
            (&mut self.microphone, &mut self.pair.microphone_failed),
        ] {
            let Some(worker) = worker else { continue };
            if worker.poll() {
                *failed = true;
                let error = worker
                    .logs
                    .back()
                    .cloned()
                    .unwrap_or_else(|| "Служба завершилась с ошибкой.".into());
                self.device_notice = Some((worker.kind, error.clone()));
                self.notice = Some((error, true));
            }
            if let Some(error) = worker.new_switch_error.take() {
                self.notice = Some((format!("Switch failed: {error}"), true));
            }
        }
        if let Some(level) = self
            .audio
            .as_mut()
            .filter(|worker| worker.kind == Kind::AudioReceive && !worker.stopping)
            .and_then(|worker| worker.output_level.changed.take())
            && self.prefs.workspace.shared.audio_level(&self.public_key) != level
        {
            self.prefs
                .workspace
                .shared
                .audio_levels
                .insert(self.public_key.clone(), level);
            self.shared_changed();
        }
    }

    pub(super) fn clear_recovered_device_notice(&mut self) {
        if let Some((kind, error)) = &self.device_notice {
            let ready = [&self.input, &self.monitor, &self.audio, &self.microphone]
                .into_iter()
                .flatten()
                .find(|worker| worker.kind == *kind)
                .is_some_and(|worker| {
                    if *kind == Kind::Input {
                        worker.connected()
                    } else if *kind == Kind::Monitor {
                        worker.running() && worker.monitor_input.is_some()
                    } else {
                        worker.running() && worker.audio_playing
                    }
                });
            if ready {
                if self
                    .notice
                    .as_ref()
                    .is_some_and(|(message, failed)| *failed && message == error)
                {
                    self.notice = None;
                }
                self.device_notice = None;
            }
        }
    }

    pub(super) fn poll_device_query(&mut self, ctx: &egui::Context) {
        if let Some((_, query)) = &mut self.query {
            query.poll();
        }
        let Some((kind, mut query)) = self.query.take_if(|(_, worker)| worker.settled()) else {
            return;
        };
        let result = query
            .data
            .take()
            .with_context(|| {
                query.logs.back().cloned().unwrap_or_else(|| {
                    "Устройства не ответили. Проверьте системные зависимости.".into()
                })
            })
            .and_then(|value| self.apply_device_query(kind, value));
        if matches!(kind, QueryKind::Monitors) {
            self.finish_monitor_read(&result, ctx);
        }
        self.message(result, kind.success());
    }

    fn apply_device_query(&mut self, kind: QueryKind, value: serde_json::Value) -> Result<()> {
        match kind {
            #[cfg(target_os = "linux")]
            QueryKind::InputAccess => {
                ensure!(
                    value["input_access"] == true,
                    "input access was not granted"
                );
                ensure!(
                    value["persistent"] == true,
                    "Install the current Debian package to enable saved input permissions."
                );
                self.retry_devices();
            }
            #[cfg(target_os = "linux")]
            QueryKind::NativeInputAccess => {
                ensure!(
                    value["native_input_access"] == true,
                    "Native input permission was not granted"
                );
                self.group.data.restart_input();
                if let Some(worker) = &mut self.input {
                    worker.stop();
                }
                self.retry_devices();
            }
            QueryKind::Monitors => self.save_monitor_input(serde_json::from_value(value)?)?,
        }
        Ok(())
    }

    fn save_monitor_input(&mut self, monitor: MonitorInfo) -> Result<()> {
        ensure!(
            monitor.id == self.prefs.workspace.monitor.id,
            "Monitor settings changed while reading the current input. Try again."
        );
        ensure!(
            monitor.current.is_some_and(|input| input != 0),
            "The monitor did not report a usable current input. No input was changed."
        );
        let mut saved = self.prefs.workspace.monitor.clone();
        saved.input = monitor.current;
        saved.fingerprint = monitor.fingerprint;
        self.prefs
            .workspace
            .record_monitor(saved, !self.monitor_setup_is_local());
        self.pair.monitor_input = monitor.current;
        self.prefs.save(&self.dir)
    }
}

#[cfg(target_os = "linux")]
pub(super) fn input_permission_error(line: &str) -> bool {
    !line.starts_with("Native input is unavailable.")
        && (line.contains("Permission denied") || line.contains("os error 13"))
}

#[cfg(target_os = "linux")]
fn input_generation(paths: &[String]) -> String {
    use std::os::unix::fs::MetadataExt;
    paths
        .iter()
        .map(|path| {
            let inode = std::fs::metadata(path).map(|m| (m.dev(), m.ino())).ok();
            format!("{path}:{inode:?}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(all(test, target_os = "linux"))]
mod hotplug_tests {
    use super::*;
    #[test]
    fn an_unplugged_device_does_not_request_administrator_permission() {
        let context = "opening /dev/input/event2; grant this desktop user access to this selected event device during setup: ";
        assert!(!input_permission_error(&format!(
            "{context}No such file or directory (os error 2)"
        )));
        assert!(!input_permission_error(&format!(
            "{context}No such device (os error 19)"
        )));
        assert!(input_permission_error(&format!(
            "{context}Permission denied (os error 13)"
        )));
        assert!(input_permission_error("localized error text (os error 13)"));
    }
    #[test]
    fn a_recreated_event_path_is_a_new_input_generation_even_with_the_same_name() {
        let dir =
            std::env::temp_dir().join(format!("desk-switch-generation-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("event2");
        let replacement = dir.join("new-event");
        std::fs::write(&path, "old device").unwrap();
        let paths = [path.to_string_lossy().into_owned()];
        let old = input_generation(&paths);
        assert_eq!(old, input_generation(&paths));
        std::fs::write(&replacement, "replugged device").unwrap();
        std::fs::rename(replacement, &path).unwrap();
        assert_ne!(old, input_generation(&paths));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
