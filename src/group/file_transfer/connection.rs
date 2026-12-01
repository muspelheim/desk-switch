//! Classifies retryable I/O and waits on peer traffic and storage work.

use super::protocol::Packet;
use super::{Core, Job, transport};
use anyhow::Result;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Debug)]
pub(super) struct RetryLater(pub(super) &'static str);
impl std::fmt::Display for RetryLater {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for RetryLater {}
pub(super) fn retryable(error: &anyhow::Error) -> bool {
    if error.downcast_ref::<RetryLater>().is_some() {
        return true;
    }
    !error.chain().any(|e| {
        e.is::<snow::Error>() || e.is::<serde_json::Error>() || e.is::<Box<bincode::ErrorKind>>()
    }) && error.chain().any(|e| {
        e.is::<tokio::time::error::Elapsed>()
            || e.downcast_ref::<std::io::Error>().is_some_and(|e| {
                matches!(
                    e.kind(),
                    std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::NotConnected
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::NetworkUnreachable
                        | std::io::ErrorKind::HostUnreachable
                        | std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                )
            })
    })
}

pub(super) async fn receive_packet(
    pipe: &mut transport::Connection,
    core: &Core,
    job: &Job,
) -> Result<Packet> {
    loop {
        core.check(job)?;
        let packet = tokio::select! {biased;
            _=job.cancelled.notified()=>{core.check(job)?;return Err(RetryLater("The file transfer was interrupted").into());},
            result=pipe.receive()=>result?,
        };
        if matches!(packet, Packet::Working) {
            continue;
        }
        if matches!(packet, Packet::Busy) {
            return Err(RetryLater("Waiting for another file transfer to finish").into());
        }
        return Ok(packet);
    }
}
/// Verification can take longer than one socket deadline. Heartbeats are sent
/// only while real storage work runs, and its token is cancelled before reuse.
pub(super) async fn work<T: Send + 'static>(
    core: &Arc<Core>,
    job: &Arc<Job>,
    pipe: &mut transport::Connection,
    operation: impl FnOnce(Arc<AtomicBool>) -> Result<T> + Send + 'static,
) -> Result<T> {
    let cancelled = Arc::new(AtomicBool::new(false));
    struct AbortOnDrop(Arc<AtomicBool>);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let _abort = AbortOnDrop(cancelled.clone());
    let token = cancelled.clone();
    let mut task = tokio::task::spawn_blocking(move || operation(token));
    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(2),
        Duration::from_secs(2),
    );
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {biased;
            result=&mut task=>return result?,
            _=job.cancelled.notified()=>{
                if let Err(error)=core.check(job){cancelled.store(true,Ordering::Release);let _=(&mut task).await;return Err(error);}
            },
            _=heartbeat.tick()=>{
                let result=match core.check(job) {Ok(())=>pipe.send(&Packet::Working).await,Err(error)=>Err(error)};
                if let Err(error)=result {cancelled.store(true,Ordering::Release);let _=(&mut task).await;return Err(error);}
            },
        }
    }
}
