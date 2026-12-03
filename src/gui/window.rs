//! Translates desktop and tray actions into window commands.

#[cfg(target_os = "linux")]
use super::linux_activation;
use super::{Action, Desktop, Page, tray, view};
use eframe::egui;

impl Desktop {
    pub(super) fn tray_state(&self) -> tray::State {
        if let Some(workspace) = &self.group.workspace {
            let available = workspace
                .members
                .values()
                .filter(|member| member.compatible())
                .count()
                > 1;
            return tray::State {
                connected: available && !workspace.switch_pending(),
                emergency: self.group.data.input.is_some(),
                sound: workspace.settings.audio_enabled,
                monitor: false,
                combined: workspace.settings.monitor_enabled,
            };
        }
        tray::State {
            connected: self.input_switch_ready(),
            emergency: self.input_running(),
            sound: self.audio_running(),
            monitor: self.monitor_switch_ready(),
            combined: self.pair.plan.as_ref().is_some_and(|p| p.monitor.is_some()),
        }
    }

    pub(super) fn action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Show | Action::OpenFromTray => {
                if action == Action::OpenFromTray && self.prefs.show_splash_from_tray {
                    self.tray_splash_pending |= self.hidden
                        || self.start_hidden
                        || ctx.input(|input| input.viewport().minimized == Some(true));
                }
                #[cfg(target_os = "linux")]
                linux_activation::request(linux_activation::Role::Main);
                self.quick.close(ctx);
                self.start_hidden = false;
                self.hidden = false;
                for command in [
                    egui::ViewportCommand::Visible(true),
                    egui::ViewportCommand::Minimized(false),
                    egui::ViewportCommand::Focus,
                ] {
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, command);
                }
            }
            Action::Switch => self.switch(),
            Action::MonitorSwitch => self.switch_monitor(ctx),
            Action::MonitorSetup => {
                if self.group.workspace.is_some() {
                    self.group.add_open = false;
                    self.group.selected = self.public_key.clone();
                    self.page = Page::Application;
                } else {
                    self.page = Page::Overview;
                    self.monitor_setup_open = true;
                }
                self.action(Action::Show, ctx);
            }
            Action::Emergency => {
                if self.group.workspace.is_some() {
                    if let Err(error) = self.group.data.emergency() {
                        self.notice = Some((error.to_string(), true));
                    }
                    self.group.return_pending = true;
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                    return;
                }
                if let Some(input) = &mut self.input {
                    let result = input.command("emergency");
                    self.message(result, "Запрошен аварийный возврат управления.");
                }
            }
            Action::Sound => self.toggle_audio(),
            Action::QuickOpen { x, y } => self.quick.open(
                ctx,
                x,
                y,
                self.prefs.show_splash_from_tray && !self.prefs.reduced_motion,
            ),
            #[cfg(target_os = "linux")]
            Action::TraySetup => {
                self.page = Page::Application;
                self.action(Action::Show, ctx);
                #[cfg(target_os = "linux")]
                self.linux_tray.start(ctx, false);
            }
            Action::QuickClose => self.quick.close(ctx),
            Action::FileTransfers => {
                self.quick.close(ctx);
                self.reopen_transfer_progress(ctx);
            }
            Action::Quick(command) => self.quick_action(command),
            Action::Hide => {
                if self.tray.as_ref().is_some_and(tray::Tray::available) {
                    self.hidden = true;
                    self.tray_splash_pending = false;
                    ctx.send_viewport_cmd_to(
                        egui::ViewportId::ROOT,
                        egui::ViewportCommand::Visible(false),
                    );
                }
            }
            Action::Quit => {
                self.quick.close(ctx);
                if self.local_update.installing() {
                    self.notice = Some(("Installing the verified update…".into(), false));
                    self.hidden = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    return;
                }
                self.begin_shutdown();
            }
        }
    }

    pub(super) fn close_window(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::CancelClose);
        self.action(
            if self.tray.as_ref().is_some_and(tray::Tray::available) {
                Action::Hide
            } else {
                Action::Quit
            },
            ctx,
        );
    }

    pub(super) fn sync_window(&mut self, ctx: &egui::Context) {
        let tray_available = self.tray.as_ref().is_some_and(tray::Tray::available);
        if self.hidden && !tray_available {
            self.action(Action::Show, ctx);
        }
        let snapshot = self.tray_state();
        if snapshot != self.tray_snapshot {
            if let Some(tray) = &mut self.tray {
                tray.update(snapshot);
            }
            self.tray_snapshot = snapshot;
        }
        if self.start_hidden {
            self.start_hidden = false;
            self.hidden = tray_available;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(!self.hidden));
        }
        if ctx.input(|input| input.viewport().close_requested()) && !self.quitting {
            self.close_window(ctx);
        }
    }

    pub(super) fn appearance_changed(&mut self, ctx: &egui::Context) {
        crate::i18n::set_language(&self.prefs.language);
        view::style(ctx, &self.prefs.theme);
        view::motion(ctx, self.prefs.reduced_motion);
        if let Some(tray) = &mut self.tray {
            tray.update(self.tray_snapshot);
        }
        if let Err(error) = self.prefs.save(&self.dir) {
            self.notice = Some((error.to_string(), true));
        }
        ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
    }
}
