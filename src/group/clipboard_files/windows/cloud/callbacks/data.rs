//! Handle native fetch, validate, cancellation, open and close notifications.
use crate::group::clipboard_files::provider::NativeResult;
use crate::group::clipboard_files::windows::cloud::callbacks::{
    callback, io_callback, parameters, snapshot,
};
use crate::group::clipboard_files::windows::cloud::hydration::{
    cancelled_range_covers, hydrate, requested_range,
};
use crate::group::clipboard_files::windows::cloud::paths::attributes;
use crate::group::clipboard_files::windows::cloud::state::Opened;
use crate::group::clipboard_files::windows::cloud::worker::Work;
use crate::group::clipboard_files::windows::cloud::{STATUS_FAILED, STATUS_OK};
use anyhow::{Context, ensure};
use std::mem::size_of;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Instant;
use windows::Win32::Storage::CloudFilters::{
    CF_CALLBACK_INFO, CF_CALLBACK_PARAMETERS, CF_CALLBACK_PARAMETERS_0_0_0_0,
    CF_CALLBACK_PARAMETERS_0_1, CF_CALLBACK_PARAMETERS_0_2, CF_OPERATION_TYPE_ACK_DATA,
    CF_OPERATION_TYPE_TRANSFER_DATA,
};

// SAFETY: The Cloud Files filter calls this with the `CF_CALLBACK_INFO` and
// `CF_CALLBACK_PARAMETERS` it supplied for this operation, both valid for the
// duration of the call, and the body routes every failure through
// `io_callback`, which catches panics so none unwind across the native
// boundary.
pub(super) unsafe extern "system" fn fetch_callback(
    info: *const CF_CALLBACK_INFO,
    raw: *const CF_CALLBACK_PARAMETERS,
) {
    io_callback(info, CF_OPERATION_TYPE_TRANSFER_DATA, || {
        // SAFETY: `info` is the callback's own `CF_CALLBACK_INFO` pointer and its
        // context is the `Arc<State>` this provider registered, which stays alive for
        // as long as the filter can call back.
        let (root, mut request) = unsafe { snapshot(info) }?;
        // SAFETY: `raw` is the callback's own parameter pointer and its
        // `ParamSize` is checked against the `FetchData` variant before the union arm
        // is read.
        let args = unsafe {
            parameters::<CF_CALLBACK_PARAMETERS_0_1>(raw)?
                .Anonymous
                .FetchData
        };
        let range = requested_range(
            args.RequiredFileOffset,
            args.RequiredLength,
            root.state.file_size(request.index)?,
        );
        if range.is_none() {
            return root.state.fail_data(&request, STATUS_FAILED);
        }
        request.range = range;
        let work = match Work::start(root.clone(), &request) {
            Ok(work) => work,
            Err(_) => return root.state.fail_data(&request, STATUS_FAILED),
        };
        thread::spawn(move || {
            if let Err(error) = hydrate(&work, &request) {
                let _ = work.root.state.fail_data(&request, STATUS_FAILED);
                // A range cancellation does not cancel another reader's lease.
                if !work.cancelled.load(Ordering::Acquire)
                    && let Some(consumer) = &request.consumer
                    && let Some(session) = work
                        .root
                        .state
                        .sessions
                        .lock()
                        .unwrap()
                        .get(&(consumer.process_id, consumer.started))
                {
                    let _ = session
                        .handle
                        .native_complete(NativeResult::Failed(error.to_string()));
                }
            }
        });
        Ok(())
    });
}
// SAFETY: The Cloud Files filter calls this with the `CF_CALLBACK_INFO` and
// `CF_CALLBACK_PARAMETERS` it supplied for this operation, both valid for the
// duration of the call, and the body routes every failure through
// `io_callback`, which catches panics so none unwind across the native
// boundary.
pub(super) unsafe extern "system" fn validate_callback(
    info: *const CF_CALLBACK_INFO,
    raw: *const CF_CALLBACK_PARAMETERS,
) {
    io_callback(info, CF_OPERATION_TYPE_ACK_DATA, || {
        // SAFETY: `info` is the callback's own `CF_CALLBACK_INFO` pointer and its
        // context is the `Arc<State>` this provider registered, which stays alive for
        // as long as the filter can call back.
        let (root, request) = unsafe { snapshot(info) }?;
        // SAFETY: `raw` is the callback's own parameter pointer and its
        // `ParamSize` is checked against the `ValidateData` variant before the union
        // arm is read.
        let args = unsafe {
            parameters::<CF_CALLBACK_PARAMETERS_0_2>(raw)?
                .Anonymous
                .ValidateData
        };
        let size = root.state.file_size(request.index)?;
        let (offset, length) = requested_range(args.RequiredFileOffset, args.RequiredLength, size)
            .context("Invalid native validation range")?;
        // A hydration worker acknowledges its entire verified file. Validation
        // may be delivered while that worker is still waiting for remote bytes;
        // leave it pending for that ACK rather than racing a second verdict.
        if root
            .state
            .requests
            .lock()
            .unwrap()
            .keys()
            .any(|(transfer, _)| *transfer == request.transfer)
        {
            return Ok(());
        }
        let _file_lock = match root.state.file_locks[request.index].try_lock() {
            Ok(lock) => lock,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
            Err(_) => {
                return root.state.ack_data(&request, offset, length, STATUS_FAILED);
            }
        };
        let state = &root.state;
        let verified = state.verified.lock().unwrap().get(&request.index).copied();
        let current = attributes(&state.path(&root, request.index))
            .ok()
            .map(|(_, id)| id);
        let status = if verified.is_some() && verified == current {
            STATUS_OK
        } else {
            STATUS_FAILED
        };
        state.ack_data(&request, offset, length, status)
    });
}
// SAFETY: The Cloud Files filter calls this with the `CF_CALLBACK_INFO` and
// `CF_CALLBACK_PARAMETERS` it supplied for this operation, both valid for the
// duration of the call, and the body runs inside `callback`, which catches
// panics so none unwind across the native boundary.
pub(super) unsafe extern "system" fn cancel_callback(
    info: *const CF_CALLBACK_INFO,
    raw: *const CF_CALLBACK_PARAMETERS,
) {
    callback(|| {
        // SAFETY: `info` is the callback's own `CF_CALLBACK_INFO` pointer and its
        // context is the `Arc<State>` this provider registered, which stays alive for
        // as long as the filter can call back.
        let (root, request) = unsafe { snapshot(info) }?;
        ensure!(
            !raw.is_null()
                // SAFETY: `raw` is non-null here and points at the live
                // `CF_CALLBACK_PARAMETERS` the filter supplied, so reading its `ParamSize`
                // field is in bounds.
                && unsafe { (*raw).ParamSize } as usize
                    >= size_of::<CF_CALLBACK_PARAMETERS_0_0_0_0>() + 2 * size_of::<u32>(),
            "The Cloud Files cancellation layout is unsupported"
        );
        // SAFETY: `raw` is non-null and its `ParamSize` was checked above to cover
        // the cancellation variant, so the `Cancel` union arm can be read.
        let args = unsafe { (*raw).Anonymous.Cancel.Anonymous.FetchData };
        let cancelled_session = {
            let mut requests = root.state.requests.lock().unwrap();
            let Some(active) = requests.get_mut(&(request.transfer, request.key)) else {
                return Ok(());
            };
            // Partial cancellation does not retire remaining range readers or
            // cancel the shared network fetch owned by another native lease.
            if !active.range.is_some_and(|required| {
                cancelled_range_covers(args.FileOffset, args.Length, required)
            }) {
                return Ok(());
            }
            active.cancelled.store(true, Ordering::Release);
            let consumer = active.consumer.clone();
            let has_live_range = consumer.as_ref().is_some_and(|consumer| {
                requests.values().any(|other| {
                    other.consumer.as_ref() == Some(consumer)
                        && !other.cancelled.load(Ordering::Acquire)
                })
            });
            (!has_live_range).then_some(consumer).flatten()
        };
        if let Some(consumer) = cancelled_session {
            let session = root
                .state
                .sessions
                .lock()
                .unwrap()
                .get(&(consumer.process_id, consumer.started))
                .map(|session| session.handle.clone());
            if let Some(session) = session {
                let _ = session.native_complete(NativeResult::Cancelled);
            }
        }
        Ok(())
    });
}
// SAFETY: The Cloud Files filter calls this with the `CF_CALLBACK_INFO` it
// supplied for this operation, valid for the duration of the call, and the
// body runs inside `callback`, which catches panics so none unwind across the
// native boundary.
pub(super) unsafe extern "system" fn open_callback(
    info: *const CF_CALLBACK_INFO,
    _raw: *const CF_CALLBACK_PARAMETERS,
) {
    callback(|| {
        // SAFETY: `info` is the callback's own `CF_CALLBACK_INFO` pointer and its
        // context is the `Arc<State>` this provider registered, which stays alive for
        // as long as the filter can call back.
        let (root, request) = unsafe { snapshot(info) }?;
        if request.self_process || root.state.tearing_down.load(Ordering::Acquire) {
            return Ok(());
        }
        let Some(consumer) = request.consumer else {
            return Ok(());
        };
        *root.state.native_activity.lock().unwrap() = Instant::now();
        let key = (request.file, consumer.process_id, consumer.started);
        let mut opened = root.state.opened.lock().unwrap();
        if let Some(existing) = opened.get_mut(&key) {
            existing.count += 1;
        } else if root.state.accepting.load(Ordering::Acquire) {
            opened.insert(
                key,
                Opened {
                    count: 1,
                    lease: root.state.offer.provider.lease()?,
                },
            );
        }
        Ok(())
    });
}
// SAFETY: The Cloud Files filter calls this with the `CF_CALLBACK_INFO` it
// supplied for this operation, valid for the duration of the call, and the
// body runs inside `callback`, which catches panics so none unwind across the
// native boundary.
pub(super) unsafe extern "system" fn close_callback(
    info: *const CF_CALLBACK_INFO,
    _raw: *const CF_CALLBACK_PARAMETERS,
) {
    callback(|| {
        // SAFETY: `info` is the callback's own `CF_CALLBACK_INFO` pointer and its
        // context is the `Arc<State>` this provider registered, which stays alive for
        // as long as the filter can call back.
        let (root, request) = unsafe { snapshot(info) }?;
        if request.self_process {
            return Ok(());
        }
        let Some(consumer) = request.consumer else {
            return Ok(());
        };
        *root.state.native_activity.lock().unwrap() = Instant::now();
        let key = (request.file, consumer.process_id, consumer.started);
        let mut opened = root.state.opened.lock().unwrap();
        if let Some(existing) = opened.get_mut(&key) {
            existing.count = existing.count.saturating_sub(1);
            if existing.count == 0 {
                opened.remove(&key);
            }
        }
        // Metadata-only closes must not create a session or declare a Copy or
        // Move completed. Copy's verified stage is owned by the transfer service.
        let has_handles = opened
            .keys()
            .any(|(_, id, started)| *id == consumer.process_id && *started == consumer.started);
        drop(opened);
        if !has_handles {
            root.state.release_idle_sessions();
        }
        Ok(())
    });
}
