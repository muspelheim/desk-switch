//! Connects the desktop workspace to authenticated, majority-committed control.

mod actions;
mod connection;
mod coordination;
mod framing;
mod links;
mod protocol;
mod service;
mod storage;
#[cfg(test)]
mod tests;

pub use protocol::{Action, Event, Request};
#[cfg(feature = "android-remote")]
pub(crate) use protocol::{remote_text, remote_text_ack};
pub use service::Service;

pub(crate) const CONSENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);
