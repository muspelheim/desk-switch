//! Configures the legacy shared audio and microphone workers.

use super::worker_endpoint;
use crate::{
    gui::{
        Desktop,
        worker::{Kind, Worker},
    },
    workspace::{self, Node, Plan},
};
use anyhow::Result;
use std::net::SocketAddr;

impl Desktop {
    pub(super) fn reconcile_audio(&mut self, plan: &Plan, remote: &Node, address: SocketAddr) {
        let mut audio_profile = String::new();
        if let Some(output) = &plan.audio_output {
            let receive = output == &self.public_key;
            self.prefs.audio_mode = if receive { "receive" } else { "send" }.into();
            self.prefs.audio_address =
                worker_endpoint(address, workspace::AUDIO_PORT, !receive).to_string();
            let shared = &self.prefs.workspace.shared;
            let choices = shared.devices_for(&self.public_key);
            let speaker = workspace::devices::selected(
                &self.pair.devices.speakers,
                choices.speaker.as_deref(),
            )
            .map(|d| d.id.clone())
            .unwrap_or_default();
            self.prefs.audio_output = speaker.clone();
            self.prefs.audio_source = speaker;
            let incoming = shared.audio_level(&remote.key);
            let native = shared.audio_level(&self.public_key);
            self.prefs.volume = incoming.volume;
            self.prefs.muted = incoming.muted;
            self.prefs.native_volume = native.volume;
            self.prefs.native_muted = native.muted;
            let source_choice = self.prefs.workspace.shared.devices_for(&remote.key);
            let output_device = format!(
                "{:?}:{:?}",
                workspace::devices::selected(
                    &self.pair.devices.speakers,
                    choices.speaker.as_deref()
                )
                .map(|d| &d.id),
                workspace::devices::selected(
                    &remote.devices.speakers,
                    source_choice.speaker.as_deref()
                )
                .map(|d| &d.id)
            );
            audio_profile = format!(
                "{}:{}:{}:{}:{output_device}",
                self.prefs.audio_mode,
                self.prefs.audio_address,
                self.prefs.audio_output,
                self.prefs.audio_source
            );
        }
        if audio_profile != self.pair.audio_profile {
            if let Some(worker) = &mut self.audio {
                worker.stop();
            }
            self.pair.audio_profile = audio_profile.clone();
            self.pair.audio_failed = false;
        }
        if !audio_profile.is_empty() {
            if !self.audio_running() && !self.pair.audio_failed {
                let result: Result<()> = (|| {
                    let args = self.prefs.audio_args()?;
                    self.audio = Some(Worker::start(
                        if self.prefs.audio_mode == "send" {
                            Kind::AudioSend
                        } else {
                            Kind::AudioReceive
                        },
                        &args,
                        &self.dir,
                        &self.ctx,
                    )?);
                    self.applied_mix.clear();
                    Ok(())
                })();
                if let Err(error) = result {
                    self.pair.audio_failed = true;
                    let error = format!("{error:#}");
                    self.device_notice = Some((
                        if self.prefs.audio_mode == "send" {
                            Kind::AudioSend
                        } else {
                            Kind::AudioReceive
                        },
                        error.clone(),
                    ));
                    self.notice = Some((error, true));
                }
            } else if self.prefs.audio_mode == "receive" && self.audio_running() {
                let shared = &self.prefs.workspace.shared;
                if let Some(worker) = &mut self.audio {
                    // Commands are small and only emitted when the shared mix changes.
                    let incoming = shared.audio_level(&remote.key);
                    let native = shared.audio_level(&self.public_key);
                    let mix = format!("{}:{}", incoming.volume, incoming.muted);
                    if self.applied_mix != mix {
                        let _ = worker.command(&format!("volume {}", incoming.volume));
                        let _ = worker.command(if incoming.muted { "mute" } else { "unmute" });
                        self.applied_mix = mix;
                    }
                    if let Err(error) = worker.set_output_level(native) {
                        self.notice = Some((format!("Changing system volume: {error:#}"), true));
                    }
                }
            }
        }
    }

    pub(super) fn reconcile_microphone(&mut self, plan: &Plan, address: SocketAddr) {
        let choices = self.prefs.workspace.shared.devices_for(&self.public_key);
        if choices.microphone != self.pair.microphone_choice {
            self.pair.microphone_capture = None;
            self.pair.microphone_choice = choices.microphone.clone();
        }
        let mut args = Vec::new();
        if let Some(source) = &plan.microphone_source {
            let sending = source == &self.public_key;
            let address = worker_endpoint(address, workspace::MICROPHONE_PORT, sending);
            args = vec![
                "microphone".into(),
                if sending { "serve" } else { "play" }.into(),
                address.to_string(),
            ];
            if sending {
                self.pair.microphone_capture = self
                    .prefs
                    .workspace
                    .shared
                    .microphone_binding
                    .as_ref()
                    .filter(|binding| binding.computer == self.public_key)
                    .map(|binding| binding.device.clone());
                if let Some(id) = &self.pair.microphone_capture {
                    args.extend(["--source".into(), id.clone()]);
                } else {
                    args.clear();
                }
            } else {
                if let Some(bridge) = workspace::devices::selected(
                    &self.pair.devices.microphone_bridges,
                    choices.microphone_bridge.as_deref(),
                ) {
                    args.extend(["--output".into(), bridge.id.clone()]);
                }
                args.extend([
                    "--volume".into(),
                    self.prefs
                        .workspace
                        .shared
                        .microphone_level
                        .volume
                        .to_string(),
                ]);
            }
        }
        let profile = serde_json::to_string(if args.get(1).is_some_and(|v| v == "play") {
            &args[..args.len() - 2]
        } else {
            &args
        })
        .unwrap();
        if profile != self.pair.microphone_profile {
            if let Some(worker) = &mut self.microphone {
                worker.stop();
            }
            self.pair.microphone_profile = profile;
            self.pair.microphone_failed = false;
        }
        if !args.is_empty() && !self.microphone_running() && !self.pair.microphone_failed {
            let sending = plan.microphone_source.as_ref() == Some(&self.public_key);
            match Worker::start(
                if sending {
                    Kind::MicrophoneSend
                } else {
                    Kind::MicrophoneReceive
                },
                &args,
                &self.dir,
                &self.ctx,
            ) {
                Ok(worker) => {
                    self.microphone = Some(worker);
                    self.applied_microphone_volume = None;
                }
                Err(error) => {
                    self.pair.microphone_failed = true;
                    let error = format!("{error:#}");
                    self.device_notice = Some((
                        if sending {
                            Kind::MicrophoneSend
                        } else {
                            Kind::MicrophoneReceive
                        },
                        error.clone(),
                    ));
                    self.notice = Some((error, true));
                }
            }
        }
        if args.get(1).is_some_and(|v| v == "play") && self.microphone_running() {
            let volume = self.prefs.workspace.shared.microphone_level.volume;
            if self.applied_microphone_volume != Some(volume)
                && let Some(worker) = &mut self.microphone
                && worker.command(&format!("volume {volume}")).is_ok()
            {
                self.applied_microphone_volume = Some(volume);
            }
        }
    }
}
