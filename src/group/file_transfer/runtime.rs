//! Dispatches service commands, connections, and bounded connection retries.

use super::control::{cancel_job, queue_control};
use super::incoming::incoming_connection;
use super::jobs::{load, save};
use super::outgoing::{prepare, send_job};
use super::protocol::Origin;
use super::receive::publish_saved;
use super::{Command, Core, Direction, Phase, TrustSnapshot, lazy};
use anyhow::Result;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, mpsc, watch};

pub(super) async fn run(
    core: Arc<Core>,
    listener: std::net::TcpListener,
    mut commands: mpsc::Receiver<Command>,
    mut trust: watch::Receiver<TrustSnapshot>,
    mut stopping: watch::Receiver<bool>,
) -> Result<()> {
    load(core.clone()).await?;
    let listener = TcpListener::from_std(listener)?;
    let incoming = Arc::new(Semaphore::new(8));
    let mut retry = tokio::time::interval(Duration::from_secs(1));
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _=stopping.changed()=>{break;},
            changed=trust.changed()=>{
                if changed.is_err(){break;}
                let value=trust.borrow().clone();
                *core.trust.lock().unwrap()=value.clone();
                if !value.clipboard_enabled {core.clipboard.lock().unwrap().clear();lazy::disable(&core);}
                let jobs=core.jobs.lock().unwrap().values().cloned().collect::<Vec<_>>();
                for job in jobs {let r=job.record.lock().unwrap();
                    let invalidate_clipboard=!value.clipboard_enabled&&r.view.phase==Phase::Completed&&r.view.clipboard_pending;
                    let discard_notice=!value.workspace_id.is_empty()&&r.view.phase==Phase::Cancelled&&!core.allowed(&r.workspace,&r.view.peer,Origin::Send);
                    let forbidden=!value.workspace_id.is_empty() && !r.view.phase.terminal() && !core.allowed(&r.workspace,&r.view.peer,if r.offer.is_some() && r.view.paste.is_some(){Origin::Send}else{r.view.origin});drop(r);
                    if invalidate_clipboard {let mut r=job.record.lock().unwrap();r.view.clipboard_pending=false;r.view.clipboard_skipped=true;drop(r);core.wake();let c=core.clone();let j=job.clone();tokio::spawn(async move{let _=save(c,j).await;});}
                    if discard_notice {job.record.lock().unwrap().cancel_notified=true;let c=core.clone();let j=job.clone();tokio::spawn(async move{let _=save(c,j).await;});}
                    if forbidden {job.record.lock().unwrap().cancel_notified=true;job.cancel.store(true,Ordering::Release);job.cancelled.notify_waiters();job.pause_changed.notify_all();let c=core.clone();tokio::spawn(async move{let _=cancel_job(c,job,false).await;});}
                }
            },
            Some(command)=commands.recv()=>{match command {
                Command::Send{id,target,paths}=>{let c=core.clone();tokio::spawn(async move{let _=prepare(c,id,vec![target],paths,Origin::Send).await;});},
                Command::CopiedSelection(selection)=>{
                    let generation=lazy::begin_capture(&core);
                    let c=core.clone();
                    tokio::spawn(async move {
                        if let Err(error)=lazy::capture(c.clone(),selection,generation).await {
                            c.note(format!("Could not share copied files: {error:#}"));
                        }
                    });
                },
                Command::NativeBegin(fetch)=>{let c=core.clone();tokio::spawn(async move{lazy::request(c,fetch).await;});},
                Command::NativeResult(session,result)=>{let c=core.clone();tokio::spawn(async move{let _=lazy::native_result(c,session,result).await;});},
                Command::AcquireLease{offer,peer,lease}=>{let c=core.clone();tokio::spawn(async move{let _=lazy::lease_remote(c,peer,offer,lease,false).await;});},
                Command::ReleaseLease{offer,peer,lease}=>{let c=core.clone();tokio::spawn(async move{let _=lazy::lease_remote(c,peer,offer,lease,true).await;});},
                Command::Cancel(id)=>{let job=core.jobs.lock().unwrap().get(&id).cloned();if let Some(job)=job{let c=core.clone();tokio::spawn(async move{let _=cancel_job(c,job,true).await;});}},
                Command::Pause(id)=>{
                    let job=core.jobs.lock().unwrap().get(&id).cloned();
                    if let Some(job)=job {
                        lazy::set_user_pause(&core,&job,true);
                        core.phase(&job,Phase::Paused,None);
                        let c=core.clone();
                        tokio::spawn(async move {
                            let _=save(c.clone(),job.clone()).await;
                            let _=lazy::pause_peer(c,job).await;
                        });
                    }
                },
                Command::Resume(id)=>{
                    let job=core.jobs.lock().unwrap().get(&id).cloned();
                    if let Some(job)=job {
                        let record=job.record.lock().unwrap().clone();
                        if record.view.phase==Phase::Completed && record.offer.is_none()
                            && record.view.direction==Direction::Receiving {
                            let c=core.clone();tokio::spawn(async move{let _=publish_saved(c,job).await;});
                        } else if !matches!(record.view.phase,Phase::Completed|Phase::Cancelled) {
                            lazy::resume(core.clone(),job);
                        }
                    }
                },
                Command::ClipboardReady(id,ready)=>{lazy::published(&core,&id,ready);let job=core.jobs.lock().unwrap().get(&id).cloned();if let Some(job)=job{
                    {let mut r=job.record.lock().unwrap();r.view.clipboard_ready=ready;r.view.clipboard_pending=false;r.view.clipboard_skipped = !ready;}core.wake();let c=core.clone();tokio::spawn(async move{let _=save(c,job).await;});
                }},
            }},
            accepted=listener.accept()=>{if let Ok((stream,_))=accepted && let Ok(permit)=incoming.clone().try_acquire_owned(){let c=core.clone();tokio::spawn(async move{let _permit=permit;let _=incoming_connection(c,stream).await;});}},
            _=retry.tick()=>{
                lazy::maintain(&core);
                let jobs=core.jobs.lock().unwrap().values().cloned().collect::<Vec<_>>();
                for job in jobs {
                    if job.record.lock().unwrap().view.phase==Phase::Cancelled && !job.running.load(Ordering::Acquire) && !job.cleaned.load(Ordering::Acquire)&&!job.cleaning.swap(true,Ordering::AcqRel) {
                        let c=core.clone();let j=job.clone();tokio::spawn(async move{let _=cancel_job(c,j,false).await;});
                    }
                    let (eligible,peer)={let r=job.record.lock().unwrap();(!r.user_paused&&!r.peer_paused&&r.view.direction==Direction::Sending&&r.manifest.is_some()&&matches!(r.view.phase,Phase::Paused|Phase::Connecting),r.view.peer.clone())};
                    let online=core.trust.lock().unwrap().peers.get(&peer).is_some_and(|p|p.online);
                    let pending_move={let r=job.record.lock().unwrap();r.view.direction==Direction::Receiving&&r.native_move.is_some()&&r.move_outcome.is_none()};
                    if pending_move && online && Instant::now()>=*job.retry.lock().unwrap() {
                        lazy::retry_move(core.clone(),job.clone());
                        continue;
                    }
                    let retry_demand={let r=job.record.lock().unwrap();r.view.direction==Direction::Receiving&&r.offer.is_some()
                        && !r.user_paused && !r.peer_paused && r.view.phase==Phase::Paused && r.native_move.is_none()};
                    if retry_demand && online && !job.control_running.load(Ordering::Acquire)
                        && Instant::now()>=*job.retry.lock().unwrap() {
                        if let Some(fetch)=lazy::fetch(&core,&job.record.lock().unwrap().view.id) {
                            let c=core.clone();tokio::spawn(async move{lazy::request(c,fetch).await;});
                        } else {queue_control(core.clone(),job.clone(),false);}
                    }
                    let retry_cancel={let r=job.record.lock().unwrap();(r.view.phase==Phase::Cancelled||(r.view.phase==Phase::Failed&&r.manifest.is_none()&&r.view.origin==Origin::Clipboard))&&!r.cancel_notified
                        && core.allowed(&r.workspace,&r.view.peer,Origin::Send)};
                    if retry_cancel&&online&&Instant::now()>=*job.retry.lock().unwrap(){queue_control(core.clone(),job.clone(),true);}
                    if eligible && online && !job.cancel.load(Ordering::Acquire) && Instant::now()>=*job.retry.lock().unwrap()
                        && !job.running.swap(true,Ordering::AcqRel) {let c=core.clone();tokio::spawn(async move{send_job(c,job).await;});}
                }
                let c=core.clone();tokio::task::spawn_blocking(move||{
                    let ids={let jobs=c.jobs.lock().unwrap();jobs.values().filter_map(|job|{let r=job.record.lock().unwrap();
                        (r.view.direction==Direction::Sending&&matches!(r.view.phase,Phase::Completed|Phase::Cancelled)).then_some(r.export.clone())}).collect::<BTreeSet<_>>()};
                    for id in ids {c.collect_export(&id);}c.reap();
                });
            },
        }
    }
    core.stopping.store(true, Ordering::Release);
    lazy::stop(&core);
    for job in core.jobs.lock().unwrap().values() {
        job.cancelled.notify_waiters();
        job.pause_changed.notify_all();
    }
    Ok(())
}
