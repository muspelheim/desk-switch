//! Bound Cloud Files work and maintain its native progress heartbeat.
use crate::group::clipboard_files::provider::{NativeResult, PasteSession};
use crate::group::clipboard_files::windows::cloud::callbacks::Request;
use crate::group::clipboard_files::windows::cloud::root::Root;
use crate::group::clipboard_files::windows::cloud::state::ActiveRequest;
use crate::group::clipboard_files::windows::cloud::{
    ACTIVE_WORKERS, HEARTBEAT, NATIVE_DEADLINE, REQUEST_LIMIT, STATUS_CANCELLED, STATUS_FAILED,
};
use anyhow::{Result, anyhow, ensure};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Instant;
use windows::Win32::Storage::CloudFilters::{CF_CONNECTION_KEY, CF_OPERATION_TYPE};

pub(super) struct Work {
    pub(super) root: Arc<Root>,
    pub(super) key: (i64, i64),
    pub(super) cancelled: Arc<AtomicBool>,
}
impl Work {
    pub(super) fn start(root: Arc<Root>, request: &Request) -> Result<Self> {
        ACTIVE_WORKERS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < REQUEST_LIMIT).then_some(count + 1)
            })
            .map_err(|_| anyhow!("Too many native file reads are pending"))?;
        let key = (request.transfer, request.key);
        let cancelled = Arc::new(AtomicBool::new(false));
        root.state.requests.lock().unwrap().insert(
            key,
            ActiveRequest {
                cancelled: cancelled.clone(),
                range: request.range,
                consumer: request.consumer.clone(),
            },
        );
        root.state.busy.fetch_add(1, Ordering::AcqRel);
        Ok(Self {
            root,
            key,
            cancelled,
        })
    }
    pub(super) fn check(&self) -> Result<()> {
        ensure!(
            !self.cancelled.load(Ordering::Acquire)
                && !self.root.state.tearing_down.load(Ordering::Acquire),
            "The native file read was cancelled"
        );
        Ok(())
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        let mut requests = self.root.state.requests.lock().unwrap();
        if requests
            .get(&self.key)
            .is_some_and(|current| Arc::ptr_eq(&current.cancelled, &self.cancelled))
        {
            requests.remove(&self.key);
        }
        drop(requests);
        self.root.state.busy.fetch_sub(1, Ordering::AcqRel);
        ACTIVE_WORKERS.fetch_sub(1, Ordering::AcqRel);
        self.root.state.release_idle_sessions();
    }
}
pub(super) struct Keepalive {
    stop: Arc<(Mutex<bool>, Condvar)>,
}
impl Keepalive {
    pub(super) fn start(
        work: &Work,
        request: &Request,
        deadline: Option<(CF_OPERATION_TYPE, Arc<dyn PasteSession>)>,
    ) -> Self {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = stop.clone();
        let root = work.root.clone();
        let request = request.clone();
        let cancelled = work.cancelled.clone();
        thread::spawn(move || {
            let started = Instant::now();
            let (lock, changed) = &*signal;
            let mut done = lock.lock().unwrap();
            loop {
                let result = changed.wait_timeout(done, HEARTBEAT).unwrap();
                done = result.0;
                if *done || cancelled.load(Ordering::Acquire) {
                    break;
                }
                if let Some((kind, session)) = &deadline {
                    if started.elapsed() >= NATIVE_DEADLINE {
                        cancelled.store(true, Ordering::Release);
                        let _ = root.state.ack_action(&request, *kind, STATUS_CANCELLED);
                        let _ = session.native_complete(NativeResult::Failed(
                            "The native file operation timed out; originals were retained".into(),
                        ));
                        break;
                    }
                } else {
                    // This is a liveness report while verified staging or a
                    // user pause is pending, not fictitious transferred bytes.
                    let total = root.state.file_size(request.index).unwrap_or(0).max(1) as i64;
                    if root
                        .state
                        .api
                        .report_provider_progress(
                            CF_CONNECTION_KEY(root.state.connection.load(Ordering::Acquire)),
                            request.transfer,
                            total,
                            0,
                        )
                        .is_err()
                    {
                        cancelled.store(true, Ordering::Release);
                        let _ = root.state.fail_data(&request, STATUS_FAILED);
                        break;
                    }
                }
            }
        });
        Self { stop }
    }
}
impl Drop for Keepalive {
    fn drop(&mut self) {
        let (lock, changed) = &*self.stop;
        *lock.lock().unwrap() = true;
        changed.notify_one();
    }
}
