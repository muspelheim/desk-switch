//! Delivers a second launch to the Windows instance that owns the profile.

use sha2::{Digest, Sha256};
use std::{
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject,
    },
};

fn event_name(profile: &Path) -> io::Result<Vec<u16>> {
    let profile = profile.canonicalize()?;
    let mut digest = Sha256::new();
    for unit in profile.as_os_str().encode_wide() {
        digest.update(unit.to_le_bytes());
    }
    Ok(format!("Local\\DeskSwitch.Show.{:x}", digest.finalize())
        .encode_utf16()
        .chain(Some(0))
        .collect())
}

fn own(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateEventW and OpenEventW return a new owned handle on success.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn signal(event: &OwnedHandle) -> bool {
    // SAFETY: the owner keeps the event handle alive through SetEvent.
    unsafe { SetEvent(event.as_raw_handle()) != 0 }
}

pub(super) fn create_event(profile: &Path) -> io::Result<OwnedHandle> {
    let name = event_name(profile)?;
    // SAFETY: the name is NUL-terminated. Windows supplies default security
    // attributes and creates an initially unsignaled, auto-reset event.
    own(unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) })
}

pub(super) fn notify_existing(profile: &Path, show: bool) -> bool {
    let Ok(name) = event_name(profile) else {
        return false;
    };
    // A competing launch can reach the locked profile just before the owner
    // creates its event. A bounded wait also supports older versions that lack it.
    let deadline = Instant::now() + Duration::from_millis(750);
    loop {
        // SAFETY: the name is NUL-terminated and the handle is not inheritable.
        match own(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) }) {
            Ok(event) => return !show || signal(&event),
            Err(error) if error.kind() == io::ErrorKind::NotFound && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return false,
        }
    }
}

pub(super) struct Listener {
    event: Arc<OwnedHandle>,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    pub(super) fn start(event: OwnedHandle, show: impl Fn() + Send + 'static) -> io::Result<Self> {
        let event = Arc::new(event);
        let stopping = Arc::new(AtomicBool::new(false));
        let worker_event = event.clone();
        let worker_stopping = stopping.clone();
        let thread = thread::Builder::new()
            .name("Desk Switch window activation".into())
            .spawn(move || {
                loop {
                    // SAFETY: the worker owns a reference to the auto-reset event
                    // for the entire wait, including during listener shutdown.
                    let result =
                        unsafe { WaitForSingleObject(worker_event.as_raw_handle(), INFINITE) };
                    if result != WAIT_OBJECT_0 || worker_stopping.load(Ordering::Acquire) {
                        break;
                    }
                    show();
                }
            })?;
        Ok(Self {
            event,
            stopping,
            thread: Some(thread),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        if signal(&self.event)
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_existing_profile_can_be_shown_without_waking_other_profiles() {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "desk-switch-activation-{}-{timestamp}",
            std::process::id()
        ));
        let first = root.join("first");
        let second = root.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let first_event = create_event(&first).unwrap();
        let second_event = create_event(&second).unwrap();
        // The owner accepts a launch before its GUI has installed the listener.
        assert!(notify_existing(&first, true));
        let (send, receive) = std::sync::mpsc::channel();
        let first_send = send.clone();
        let first_listener =
            Listener::start(first_event, move || first_send.send(1).unwrap()).unwrap();
        let second_listener = Listener::start(second_event, move || send.send(2).unwrap()).unwrap();
        assert_eq!(receive.recv_timeout(Duration::from_secs(2)).unwrap(), 1);
        assert!(notify_existing(&first, false));
        assert!(notify_existing(&second, true));
        assert_eq!(receive.recv_timeout(Duration::from_secs(2)).unwrap(), 2);
        assert!(receive.try_recv().is_err());
        drop((first_listener, second_listener));
        std::fs::remove_dir(first).unwrap();
        std::fs::remove_dir(second).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
