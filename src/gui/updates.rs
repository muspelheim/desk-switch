//! Coordinates signed releases, local installation, and update presentation.

use super::{Action, Desktop};
use crate::{
    updater::{Candidate, InstallJob, Job, Outcome, Prepared},
    workspace::management::{Update, status_text},
};
use eframe::egui;
use std::time::{Duration, Instant};

/// Keep long-running sessions current without repeatedly contacting the release server.
const RELEASE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// Let both computers converge on a compatible version without retrying on every event.
const COMPATIBILITY_RETRY_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Default)]
enum Installation {
    #[default]
    Idle,
    Queued(Prepared),
    Running(InstallJob),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterDownload {
    Install,
    UpdatePair,
}

enum ReleaseEffect {
    None,
    Unavailable(&'static str),
    Verified,
}

pub(super) struct LocalUpdate {
    job: Option<Job>,
    installation: Installation,
    after_download: Option<AfterDownload>,
    last_check: Option<Instant>,
    status: String,
    version: Option<String>,
    channel_version: Option<String>,
    ready: bool,
    failed: bool,
    candidate: Option<Candidate>,
    prepared: Option<Prepared>,
}

impl Default for LocalUpdate {
    fn default() -> Self {
        Self {
            job: None,
            installation: Installation::Idle,
            after_download: None,
            last_check: None,
            status: "Проверка ещё не выполнялась.".into(),
            version: None,
            channel_version: None,
            ready: false,
            failed: false,
            candidate: None,
            prepared: None,
        }
    }
}

impl LocalUpdate {
    pub(super) fn ready(&self) -> bool {
        self.ready
    }

    pub(super) fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub(super) fn status(&self) -> &str {
        &self.status
    }

    pub(super) fn set_status(&mut self, status: String) {
        self.status = status;
    }

    pub(super) fn has_candidate(&self) -> bool {
        self.candidate.is_some()
    }

    pub(super) fn has_prepared_installer(&self) -> bool {
        self.prepared.is_some() || self.install_queued()
    }

    pub(super) fn record_pair_failure(&mut self, status: String) {
        self.status = status;
        self.ready = self.has_prepared_installer() || self.has_candidate();
    }

    pub(super) fn install_queued(&self) -> bool {
        matches!(self.installation, Installation::Queued(_))
    }

    pub(super) fn install_running(&self) -> bool {
        matches!(self.installation, Installation::Running(_))
    }

    pub(super) fn installing(&self) -> bool {
        !matches!(self.installation, Installation::Idle)
    }

    pub(super) fn busy(&self) -> bool {
        self.job.is_some() || self.installing()
    }

    pub(super) fn downloading(&self) -> bool {
        self.after_download.is_some()
    }

    pub(super) fn downloading_for_pair(&self) -> bool {
        self.after_download == Some(AfterDownload::UpdatePair)
    }

    fn snapshot(&self, pair_handed_off: bool) -> Update {
        Update {
            version: self.version.clone(),
            channel_version: self.channel_version.clone(),
            ready: self.ready,
            prepared: self.has_prepared_installer() || (self.ready && !self.has_candidate()),
            independent_install: true,
            checking: self.job.is_some(),
            installing: self.installing() || pair_handed_off,
            failed: self.failed,
            status: status_text(self.status.clone(), 2048),
            progress: self.job.as_ref().and_then(Job::progress),
        }
    }

    fn record_verified(&mut self, version: String) {
        self.status = format!("Версия {version} проверена. Нажмите «Обновить и перезапустить».");
        self.version = Some(version);
        self.candidate = None;
        self.ready = true;
    }

    fn apply_outcome(&mut self, outcome: Outcome) -> ReleaseEffect {
        self.failed = false;
        match outcome {
            Outcome::Current(version) => {
                self.status = if version == crate::compatibility::VERSION {
                    "Установлена актуальная версия.".into()
                } else {
                    format!(
                        "Installed version is newer than the latest signed release ({version})."
                    )
                };
                self.channel_version = Some(version);
                self.version = None;
                self.prepared = None;
                self.candidate = None;
                self.ready = false;
                ReleaseEffect::Unavailable(
                    "The requested signed update is not available on this PC.",
                )
            }
            Outcome::Unpublished => {
                self.status = "Канал настроен. Релизы ещё не опубликованы.".into();
                ReleaseEffect::Unavailable("No signed release is available.")
            }
            Outcome::Available(candidate) => {
                let version = candidate.version();
                if self.version.as_deref() != Some(version) {
                    self.prepared = None;
                }
                self.status = format!(
                    "Version {version} is available. Choose Download and install to update."
                );
                self.channel_version = Some(version.into());
                self.version = Some(version.into());
                self.candidate = Some(candidate);
                self.ready = true;
                ReleaseEffect::None
            }
            Outcome::Ready(version) => {
                self.channel_version = Some(version.clone());
                self.record_verified(version);
                ReleaseEffect::Verified
            }
            Outcome::Prepared(version, prepared) => {
                self.channel_version = Some(version.clone());
                self.prepared = Some(prepared);
                self.record_verified(version);
                ReleaseEffect::Verified
            }
        }
    }
}

impl Desktop {
    pub(super) fn local_update_snapshot(&self) -> Update {
        self.local_update.snapshot(
            self.paired_update
                .as_ref()
                .is_some_and(|update| update.handed_off),
        )
    }

    pub(super) fn record_staged_update(&mut self, version: String) {
        self.local_update.record_verified(version);
    }

    pub(super) fn handle_compatibility_change(&mut self, ctx: &egui::Context) {
        let version_error = self
            .pair
            .remote
            .as_ref()
            .and_then(|remote| {
                crate::compatibility::Version::current()
                    .require(remote.version.as_ref())
                    .err()
            })
            .map(|error| error.to_string())
            .or_else(|| {
                [&self.input, &self.audio, &self.microphone]
                    .into_iter()
                    .flatten()
                    .find_map(|worker| worker.version_error.clone())
            });
        if let Some(error) = &version_error
            && self.last_version_error.as_ref() != Some(error)
        {
            self.notice = Some((error.clone(), true));
            self.action(Action::Show, ctx);
            if self.prefs.auto_update
                && self
                    .local_update
                    .last_check
                    .is_none_or(|time| time.elapsed() > COMPATIBILITY_RETRY_INTERVAL)
            {
                self.check_updates(ctx);
            }
        }
        self.last_version_error = version_error;
    }

    pub(super) fn poll_updates(&mut self, ctx: &egui::Context) {
        self.poll_release_job(ctx);
        self.poll_installation(ctx);
        self.tick_paired_update(ctx);
        self.tick_remote_updates(ctx);
    }

    fn poll_release_job(&mut self, ctx: &egui::Context) {
        let Some((preparing, result)) = self
            .local_update
            .job
            .as_ref()
            .and_then(|job| job.poll().map(|result| (job.is_preparing(), result)))
        else {
            return;
        };
        self.local_update.job = None;
        let after_download = self.local_update.after_download.take();
        match result {
            Ok(outcome) => match self.local_update.apply_outcome(outcome) {
                ReleaseEffect::None => {}
                ReleaseEffect::Unavailable(reason) => self.fail_paired_update(reason.into(), ctx),
                ReleaseEffect::Verified => {
                    self.paired_download_ready(ctx);
                    match after_download {
                        Some(AfterDownload::Install) => self.begin_install_update(ctx),
                        Some(AfterDownload::UpdatePair) => self.start_paired_update(ctx),
                        None => {}
                    }
                }
            },
            Err(error) => {
                self.local_update.failed = true;
                self.fail_paired_update(format!("{error:#}"), ctx);
                self.local_update.status = update_failure_status(preparing, &error);
            }
        }
    }

    fn poll_installation(&mut self, ctx: &egui::Context) {
        match std::mem::take(&mut self.local_update.installation) {
            Installation::Idle => {}
            Installation::Queued(prepared) => {
                match InstallJob::start(prepared, &self.dir, ctx.clone()) {
                    Ok(job) => self.local_update.installation = Installation::Running(job),
                    Err(error) => {
                        let message = error.to_string();
                        self.local_update.failed = true;
                        self.local_update.status = message.clone();
                        self.fail_paired_update(message, ctx);
                    }
                }
            }
            Installation::Running(job) => match job.poll() {
                None => self.local_update.installation = Installation::Running(job),
                Some((_, Ok(()))) => {
                    if let Some(coordinator) = &mut self.paired_update {
                        let effects = coordinator.installed();
                        self.apply_update_effects(effects, ctx);
                    } else {
                        self.action(Action::Quit, ctx);
                    }
                }
                Some((prepared, Err(error))) => {
                    self.local_update.failed = true;
                    self.local_update.prepared = Some(prepared);
                    self.local_update.ready = true;
                    self.local_update.status =
                        format!("Установка отменена или не удалась: {error}");
                    self.fail_paired_update(error, ctx);
                }
            },
        }
    }

    pub(super) fn refresh_release_channel(&mut self, ctx: &egui::Context) {
        if self.time_until_release_check() == Some(Duration::ZERO) {
            self.check_updates(ctx);
        }
    }

    pub(super) fn schedule_release_check(&self, ctx: &egui::Context) {
        if let Some(remaining) = self.time_until_release_check() {
            ctx.request_repaint_after(remaining);
        }
    }

    fn time_until_release_check(&self) -> Option<Duration> {
        if !self.prefs.auto_update || self.update_action_busy() {
            return None;
        }
        self.local_update
            .last_check
            .map(|since| RELEASE_CHECK_INTERVAL.saturating_sub(since.elapsed()))
    }

    pub(super) fn check_updates(&mut self, ctx: &egui::Context) {
        if self.update_action_busy() {
            return;
        }
        let result = std::env::current_exe()
            .map_err(anyhow::Error::from)
            .and_then(|exe| Job::start(self.dir.clone(), exe, ctx.clone()));
        self.local_update.last_check = Some(Instant::now());
        match result {
            Ok(job) => {
                self.local_update.job = Some(job);
                self.local_update.failed = false;
                self.local_update.status = "Checking the signed release…".into();
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Err(error) => {
                self.local_update.failed = true;
                self.local_update.status = update_failure_status(false, &error);
            }
        }
    }

    pub(super) fn prepare_pair_update(&mut self, version: String, ctx: &egui::Context) {
        self.local_update.after_download = Some(AfterDownload::UpdatePair);
        self.prepare_update(version, ctx);
    }

    pub(super) fn prepare_update(&mut self, version: String, ctx: &egui::Context) {
        if self.local_update.busy() || self.quitting {
            self.local_update.after_download = None;
            self.fail_paired_update(
                "Another update operation is already in progress.".into(),
                ctx,
            );
            return;
        }
        let candidate = self
            .local_update
            .candidate
            .as_ref()
            .filter(|candidate| candidate.version() == version)
            .cloned();
        let result = std::env::current_exe()
            .map_err(anyhow::Error::from)
            .and_then(|exe| Job::prepare(self.dir.clone(), exe, version, candidate, ctx.clone()));
        match result {
            Ok(job) => {
                self.local_update.job = Some(job);
                self.local_update.failed = false;
                self.local_update.status = "Downloading and verifying the signed update…".into();
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Err(error) => {
                self.local_update.after_download = None;
                self.local_update.failed = true;
                self.fail_paired_update(error.to_string(), ctx);
                self.local_update.status = update_failure_status(true, &error);
            }
        }
    }

    pub(super) fn begin_install_update(&mut self, ctx: &egui::Context) {
        if self.local_update.installing() {
            return;
        }
        if let Some(prepared) = self.local_update.prepared.take() {
            if let Err(error) = self.save() {
                self.local_update.prepared = Some(prepared);
                self.notice = Some((error.to_string(), true));
                self.fail_paired_update(error.to_string(), ctx);
                return;
            }
            // Keep the pair and existing devices alive during installation.
            // Quit releases them only after the verified installer succeeds.
            self.local_update.installation = Installation::Queued(prepared);
            self.local_update.ready = false;
            self.local_update.status = "Installing the update…".into();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            return;
        }
        if let Some(candidate) = &self.local_update.candidate {
            let version = candidate.version().to_owned();
            self.local_update.after_download = Some(AfterDownload::Install);
            self.prepare_update(version, ctx);
            return;
        }
        match crate::updater::launch_apply(&self.dir) {
            Ok(()) => {
                let _ = std::fs::remove_file(self.dir.join("updates/last-error.txt"));
                self.action(Action::Quit, ctx);
            }
            Err(error) => self.notice = Some((format!("{error:#}"), true)),
        }
    }
}

pub(super) fn update_failure_status(preparing: bool, error: &anyhow::Error) -> String {
    if preparing {
        format!("Could not download or verify the update: {error:#}")
    } else {
        format!("Could not check for updates: {error:#}")
    }
}

#[cfg(test)]
mod tests {
    use super::{LocalUpdate, Outcome, ReleaseEffect, update_failure_status};

    #[test]
    fn the_same_gateway_error_is_labelled_by_operation_and_keeps_its_cause_chain() {
        let error = anyhow::anyhow!("HTTP 504 Gateway Timeout").context("GitHub request failed");
        let check = update_failure_status(false, &error);
        let prepare = update_failure_status(true, &error);
        assert!(check.starts_with("Could not check for updates: "));
        assert!(prepare.starts_with("Could not download or verify the update: "));
        for status in [check, prepare] {
            assert!(status.contains("GitHub request failed: HTTP 504 Gateway Timeout"));
        }
    }

    #[test]
    fn a_staged_update_survives_an_unpublished_channel_until_a_new_check_finds_current() {
        let mut update = LocalUpdate::default();
        update.record_verified("9.0.0".into());
        assert!(matches!(
            update.apply_outcome(Outcome::Unpublished),
            ReleaseEffect::Unavailable(_)
        ));
        let staged = update.snapshot(false);
        assert!(staged.can_install());
        assert_eq!(staged.version.as_deref(), Some("9.0.0"));

        update.apply_outcome(Outcome::Current("9.0.0".into()));
        let current = update.snapshot(false);
        assert!(!current.can_install());
        assert_eq!(current.version, None);
        assert_eq!(current.channel_version.as_deref(), Some("9.0.0"));
    }
}
