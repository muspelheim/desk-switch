//! Drives desktop startup, service polling, and orderly shutdown.

use super::{
    Action, Desktop, Page,
    model::{Form, Preferences},
    popup,
    routing::SWITCH_COOLDOWN,
    session, tray, view,
    worker::Worker,
};
use crate::config;
use anyhow::Result;
use eframe::egui;
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

/// Give the rest of the desktop loop a turn during bursts of tray commands.
const TRAY_ACTION_BATCH: usize = 32;

pub(super) enum LaunchMode {
    Window,
    Tray,
    #[cfg(debug_assertions)]
    Capture,
}

impl Desktop {
    pub(super) fn new(ctx: egui::Context, dir: PathBuf, mode: LaunchMode) -> Self {
        let (prefs, prefs_error) = match Preferences::load(&dir) {
            Ok(prefs) => (prefs, None),
            Err(error) => (Preferences::default(), Some(format!("{error:#}"))),
        };
        crate::i18n::set_language(&prefs.language);
        view::style(&ctx, &prefs.theme);
        view::motion(&ctx, prefs.reduced_motion);
        let (document, settings_error) = match config::read_settings(&dir) {
            Ok(document) => (document, None),
            Err(error) => (config::FileSettings::default(), Some(format!("{error:#}"))),
        };
        let public_key = config::load_identity(&dir)
            .map(|key| config::hex(&key.public))
            .unwrap_or_default();
        let peer_key = config::load_peer(&dir)
            .map(|key| config::hex(&key))
            .unwrap_or_default();
        let (send, actions) = mpsc::channel();
        let startup_valid = prefs_error.is_none() && settings_error.is_none();
        let quick = popup::Popup::new(send.clone());
        let (tray, tray_error) = match mode {
            #[cfg(debug_assertions)]
            LaunchMode::Capture => (None, None),
            LaunchMode::Window | LaunchMode::Tray => match tray::Tray::new(send, ctx.clone()) {
                Ok(tray) => (Some(tray), None),
                Err(error) => (None, Some(format!("{error:#}"))),
            },
        };
        Self {
            #[cfg(feature = "android-remote")]
            mobile: Default::default(),
            group: Default::default(),
            ctx,
            dir,
            prefs,
            form: Form::from_document(document),
            page: Page::Overview,
            public_key,
            peer_key,
            input: None,
            monitor: None,
            audio: None,
            microphone: None,
            query: None,
            monitors: Vec::new(),
            notice: prefs_error.or(settings_error).map(|error| (error, true)),
            device_notice: None,
            tray,
            tray_error,
            #[cfg(target_os = "linux")]
            linux_tray: Default::default(),
            tray_snapshot: tray::State::default(),
            quick,
            transfers: Default::default(),
            resources: None,
            resource_panel: Default::default(),
            file_progress: Default::default(),
            monitor_setup_open: false,
            actions,
            hidden: false,
            start_hidden: matches!(mode, LaunchMode::Tray),
            tray_splash_pending: false,
            quitting: false,
            last_switch: None,
            startup_pending: true,
            startup_valid,
            local_update: Default::default(),
            update_confirmation: false,
            paired_update: None,
            last_version_error: None,
            cable_open: false,
            cable_remote: false,
            cable_platform: Default::default(),
            cable_job: None,
            cable_reply: None,
            cable_result: None,
            cable_remote_done: false,
            settings_remote: false,
            management_pending: None,
            remote_updates: Default::default(),
            presented: false,
            discovery: None,
            discovered: std::collections::BTreeMap::new(),
            discovery_error: None,
            pair: session::Pair::default(),
            applied_mix: String::new(),
            applied_microphone_volume: None,
            quitting_since: None,
            #[cfg(debug_assertions)]
            preview: None,
            #[cfg(debug_assertions)]
            preview_scroll: 0.0,
            #[cfg(debug_assertions)]
            preview_popup: false,
            #[cfg(debug_assertions)]
            preview_file_progress: false,
        }
    }

    pub(super) fn save(&mut self) -> Result<()> {
        config::save_settings(&self.dir, &self.form.document()?)?;
        self.prefs.save(&self.dir)?;
        Ok(())
    }

    pub(super) fn message(&mut self, result: Result<()>, success: &str) {
        self.notice = Some(match result {
            Ok(()) => (success.into(), false),
            Err(error) => (format!("{error:#}"), true),
        });
    }

    pub(super) fn tick(&mut self, ctx: &egui::Context) {
        #[cfg(feature = "android-remote")]
        if self.mobile.tick(self.quitting) {
            self.action(Action::Show, ctx);
            self.page = Page::Application;
        }
        self.transfers.tick(ctx);
        self.resource_panel.tick(ctx);
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            // Only the private GNOME integration test opts into setup. Ordinary
            // synthetic previews must never change the user's desktop state.
            #[cfg(target_os = "linux")]
            if std::env::var_os("DESK_SWITCH_PREVIEW_TRAY_SETUP").is_some() {
                self.linux_tray.tick(
                    ctx,
                    self.tray.as_ref().is_some_and(tray::Tray::direct_popup),
                );
            }
            self.preview_tick(ctx);
            return;
        }
        if self.presented {
            crate::updater::acknowledge_shared_start(&self.dir);
        }
        #[cfg(target_os = "linux")]
        self.linux_tray.tick(
            ctx,
            self.tray.as_ref().is_some_and(tray::Tray::direct_popup),
        );
        if self.startup_pending {
            self.startup_pending = false;
            self.startup(ctx);
        }
        self.dispatch_tray_actions(ctx);
        self.poll_pair_workers();
        self.tick_pair(ctx);
        #[cfg(target_os = "linux")]
        self.request_input_access_if_needed();
        self.clear_recovered_device_notice();
        self.handle_compatibility_change(ctx);
        self.poll_updates(ctx);
        self.tick_management(ctx);
        self.tick_cable(ctx);
        if let Some(service) = &self.pair.service {
            service.publish(self.local_node());
        }
        self.refresh_release_channel(ctx);
        self.poll_device_query(ctx);
        self.sync_window(ctx);
        self.tick_shutdown(ctx);
        // Services wake the GUI on changed data. Only unfinished operations need
        // a short deadline; a settled window has no recurring render timer.
        if self.quitting
            || self.pair.busy
            || self
                .paired_update
                .as_ref()
                .is_some_and(|update| !update.done())
            || [&self.input, &self.monitor, &self.audio, &self.microphone]
                .into_iter()
                .flatten()
                .any(Worker::needs_poll)
        {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        if let Some((_, worker)) = &self.query {
            ctx.request_repaint_after(worker.next_poll());
        }
        if let Some(since) = self.last_switch {
            let remaining = SWITCH_COOLDOWN.saturating_sub(since.elapsed());
            if !remaining.is_zero() {
                ctx.request_repaint_after(remaining);
            }
        }
        self.schedule_release_check(ctx);
    }

    fn dispatch_tray_actions(&mut self, ctx: &egui::Context) {
        for _ in 0..TRAY_ACTION_BATCH {
            let Ok(action) = self.actions.try_recv() else {
                return;
            };
            self.action(action, ctx);
        }
        // Multiple incoming commands may have shared a single wakeup.
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    fn startup(&mut self, ctx: &egui::Context) {
        if !self.startup_valid {
            return;
        }
        #[cfg(feature = "android-remote")]
        if self.prefs.phone_remote {
            let name = crate::discovery::computer_name();
            self.mobile.enable(&self.dir, name, ctx);
        }
        let result = if cfg!(feature = "android-remote")
            && std::env::args().any(|arg| arg == "--experimental-mobile")
        {
            Ok(())
        } else {
            std::env::current_exe()
                .map_err(anyhow::Error::from)
                .and_then(|exe| crate::autostart::sync(self.prefs.autostart, &exe, &self.dir))
        };
        if let Err(error) = result {
            self.notice = Some((format!("{error:#}"), true));
        }
        let managed =
            std::env::current_exe().is_ok_and(|path| crate::updater::shared_managed(&path));
        let failed_update = if managed && !cfg!(target_os = "macos") {
            None
        } else {
            std::fs::read_to_string(self.dir.join("updates/last-error.txt")).ok()
        };
        if let Some(error) = &failed_update {
            self.notice = Some((format!("Обновление не установлено: {error}"), true));
        }
        if let Some(report) = crate::crash::take_report(&self.dir)
            && let Some(summary) = crate::crash::report_summary(&report)
        {
            self.notice = Some((format!("Desk Switch crashed last time: {summary}"), true));
        }
        if self.prefs.auto_update && failed_update.is_none() {
            if !std::env::current_exe().is_ok_and(|path| crate::updater::shared_managed(&path))
                && let Ok(version) = crate::updater::staged(&self.dir)
            {
                self.record_staged_update(version);
            }
            self.check_updates(ctx);
        }
    }

    pub(super) fn begin_shutdown(&mut self) {
        self.quitting = true;
        self.quitting_since.get_or_insert_with(Instant::now);
        self.group.data.stop();
        self.group.return_pending = false;
        self.group.service.take();
        self.group.clipboard.take();
        self.group.probe.take();
        self.group.monitor_job.take();
        self.group.monitor_wait = None;
        self.stop_pair();
        if let Some(input) = &mut self.input {
            input.stop();
        }
        if let Some(audio) = &mut self.audio {
            audio.stop();
        }
        self.query.take();
        self.discovery.take();
    }

    fn tick_shutdown(&mut self, ctx: &egui::Context) {
        if self
            .quitting_since
            .is_some_and(|time| time.elapsed() > Duration::from_secs(6))
        {
            self.group.data.force_stop();
            for worker in [
                &mut self.input,
                &mut self.monitor,
                &mut self.audio,
                &mut self.microphone,
            ]
            .into_iter()
            .flatten()
            {
                worker.force_stop();
            }
        }
        if self.quitting
            && self.group.data.quiet()
            && !self.input_running()
            && !self.monitor_running()
            && !self.audio_running()
            && !self.microphone_running()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
