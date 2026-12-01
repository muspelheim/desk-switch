//! Handle native rename and delete decisions and their completion notifications.
use crate::group::clipboard_files::windows::cloud::callbacks::{
    bounded_text, callback, io_callback, parameters, snapshot,
};
use crate::group::clipboard_files::windows::cloud::move_target::move_target;
use crate::group::clipboard_files::windows::cloud::move_transaction::{complete_move, start_move};
use crate::group::clipboard_files::windows::cloud::{STATUS_FAILED, STATUS_OK};
use crate::group::file_transfer::protocol::Operation;
use std::sync::atomic::Ordering;
use windows::Win32::Storage::CloudFilters::{
    CF_CALLBACK_DELETE_FLAG_IS_UNDELETE, CF_CALLBACK_INFO, CF_CALLBACK_PARAMETERS,
    CF_CALLBACK_PARAMETERS_0_8, CF_CALLBACK_PARAMETERS_0_9, CF_CALLBACK_PARAMETERS_0_10,
    CF_CALLBACK_PARAMETERS_0_11, CF_CALLBACK_RENAME_FLAG_SOURCE_IN_SCOPE,
    CF_CALLBACK_RENAME_FLAG_TARGET_IN_SCOPE, CF_OPERATION_TYPE_ACK_DELETE,
    CF_OPERATION_TYPE_ACK_RENAME,
};

// SAFETY: The Cloud Files filter calls this with the `CF_CALLBACK_INFO` and
// `CF_CALLBACK_PARAMETERS` it supplied for this operation, both valid for the
// duration of the call, and the body routes every failure through
// `io_callback`, which catches panics so none unwind across the native
// boundary.
pub(super) unsafe extern "system" fn rename_callback(
    info: *const CF_CALLBACK_INFO,
    raw: *const CF_CALLBACK_PARAMETERS,
) {
    io_callback(info, CF_OPERATION_TYPE_ACK_RENAME, || {
        // SAFETY: `info` is the callback's own `CF_CALLBACK_INFO` pointer and its
        // context is the `Arc<State>` this provider registered, which stays alive for
        // as long as the filter can call back.
        let (root, request) = unsafe { snapshot(info) }?;
        // SAFETY: `raw` is the callback's own parameter pointer and its
        // `ParamSize` is checked against the `Rename` variant before the union arm
        // is read.
        let args = unsafe {
            parameters::<CF_CALLBACK_PARAMETERS_0_10>(raw)?
                .Anonymous
                .Rename
        };
        let scope = args.Flags.contains(CF_CALLBACK_RENAME_FLAG_SOURCE_IN_SCOPE)
            && !args.Flags.contains(CF_CALLBACK_RENAME_FLAG_TARGET_IN_SCOPE);
        if request.self_process && root.state.tearing_down.load(Ordering::Acquire) {
            return root
                .state
                .ack_action(&request, CF_OPERATION_TYPE_ACK_RENAME, STATUS_OK);
        }
        if !scope || root.state.offer.operation != Operation::Move {
            return root
                .state
                .ack_action(&request, CF_OPERATION_TYPE_ACK_RENAME, STATUS_FAILED);
        }
        // SAFETY: `args.TargetPath` is the NUL-terminated UTF-16 target path the
        // filter supplied with this rename notification, and it stays valid for the
        // duration of the callback.
        let target = unsafe { bounded_text(args.TargetPath) }
            .and_then(|target| move_target(&request.volume, &target, &root.path));
        match target {
            Ok(target) => start_move(root, request, Some(target)),
            Err(_) => root
                .state
                .ack_action(&request, CF_OPERATION_TYPE_ACK_RENAME, STATUS_FAILED),
        }
    });
}
// SAFETY: The Cloud Files filter calls this with the `CF_CALLBACK_INFO` and
// `CF_CALLBACK_PARAMETERS` it supplied for this operation, both valid for the
// duration of the call, and the body routes every failure through
// `io_callback`, which catches panics so none unwind across the native
// boundary.
pub(super) unsafe extern "system" fn delete_callback(
    info: *const CF_CALLBACK_INFO,
    raw: *const CF_CALLBACK_PARAMETERS,
) {
    io_callback(info, CF_OPERATION_TYPE_ACK_DELETE, || {
        // SAFETY: `info` is the callback's own `CF_CALLBACK_INFO` pointer and its
        // context is the `Arc<State>` this provider registered, which stays alive for
        // as long as the filter can call back.
        let (root, request) = unsafe { snapshot(info) }?;
        // SAFETY: `raw` is the callback's own parameter pointer and its
        // `ParamSize` is checked against the `Delete` variant before the union arm
        // is read.
        let args = unsafe {
            parameters::<CF_CALLBACK_PARAMETERS_0_8>(raw)?
                .Anonymous
                .Delete
        };
        if request.self_process && root.state.tearing_down.load(Ordering::Acquire) {
            return root
                .state
                .ack_action(&request, CF_OPERATION_TYPE_ACK_DELETE, STATUS_OK);
        }
        if root.state.offer.operation != Operation::Move
            || args.Flags.contains(CF_CALLBACK_DELETE_FLAG_IS_UNDELETE)
        {
            return root
                .state
                .ack_action(&request, CF_OPERATION_TYPE_ACK_DELETE, STATUS_FAILED);
        }
        start_move(root, request, None)
    });
}

// SAFETY: The Cloud Files filter calls this with the `CF_CALLBACK_INFO` and
// `CF_CALLBACK_PARAMETERS` it supplied for this operation, both valid for the
// duration of the call, and the body runs inside `callback`, which catches
// panics so none unwind across the native boundary.
pub(super) unsafe extern "system" fn rename_complete_callback(
    info: *const CF_CALLBACK_INFO,
    raw: *const CF_CALLBACK_PARAMETERS,
) {
    callback(|| {
        // SAFETY: `info` is the callback's own `CF_CALLBACK_INFO` pointer and its
        // context is the `Arc<State>` this provider registered, which stays alive for
        // as long as the filter can call back.
        let (root, request) = unsafe { snapshot(info) }?;
        // SAFETY: `raw` is the callback's own parameter pointer and its
        // `ParamSize` is checked against the `Rename` completion variant before the
        // parameter block is read.
        let _ = unsafe { parameters::<CF_CALLBACK_PARAMETERS_0_11>(raw)? };
        complete_move(root, request, true)
    });
}
// SAFETY: The Cloud Files filter calls this with the `CF_CALLBACK_INFO` and
// `CF_CALLBACK_PARAMETERS` it supplied for this operation, both valid for the
// duration of the call, and the body runs inside `callback`, which catches
// panics so none unwind across the native boundary.
pub(super) unsafe extern "system" fn delete_complete_callback(
    info: *const CF_CALLBACK_INFO,
    raw: *const CF_CALLBACK_PARAMETERS,
) {
    callback(|| {
        // SAFETY: `info` is the callback's own `CF_CALLBACK_INFO` pointer and its
        // context is the `Arc<State>` this provider registered, which stays alive for
        // as long as the filter can call back.
        let (root, request) = unsafe { snapshot(info) }?;
        // SAFETY: `raw` is the callback's own parameter pointer and its
        // `ParamSize` is checked against the `Delete` completion variant before the
        // parameter block is read.
        let _ = unsafe { parameters::<CF_CALLBACK_PARAMETERS_0_9>(raw)? };
        complete_move(root, request, false)
    });
}
