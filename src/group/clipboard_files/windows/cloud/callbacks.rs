//! Decode kernel callbacks into owned requests and dispatch Cloud Files handlers.
mod data;
mod moves;

use crate::group::clipboard_files::provider::NativeConsumer;
use crate::group::clipboard_files::windows::cloud::STATUS_FAILED;
use crate::group::clipboard_files::windows::cloud::callbacks::data::{
    cancel_callback, close_callback, fetch_callback, open_callback, validate_callback,
};
use crate::group::clipboard_files::windows::cloud::callbacks::moves::{
    delete_callback, delete_complete_callback, rename_callback, rename_complete_callback,
};
use crate::group::clipboard_files::windows::cloud::paths::{decode_identity, native_consumer};
use crate::group::clipboard_files::windows::cloud::root::Root;
use crate::group::clipboard_files::windows::cloud::state::State;
use crate::group::file_transfer::protocol::DescriptorKind;
use anyhow::{Context, Result, bail, ensure};
use std::ffi::OsString;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use windows::Win32::Storage::CloudFilters::{
    CF_CALLBACK_INFO, CF_CALLBACK_PARAMETERS, CF_CALLBACK_REGISTRATION,
    CF_CALLBACK_TYPE_CANCEL_FETCH_DATA, CF_CALLBACK_TYPE_FETCH_DATA, CF_CALLBACK_TYPE_NONE,
    CF_CALLBACK_TYPE_NOTIFY_DELETE, CF_CALLBACK_TYPE_NOTIFY_DELETE_COMPLETION,
    CF_CALLBACK_TYPE_NOTIFY_FILE_CLOSE_COMPLETION, CF_CALLBACK_TYPE_NOTIFY_FILE_OPEN_COMPLETION,
    CF_CALLBACK_TYPE_NOTIFY_RENAME, CF_CALLBACK_TYPE_NOTIFY_RENAME_COMPLETION,
    CF_CALLBACK_TYPE_VALIDATE_DATA, CF_CONNECTION_KEY, CF_OPERATION_INFO, CF_OPERATION_PARAMETERS,
    CF_OPERATION_PARAMETERS_0_0, CF_OPERATION_PARAMETERS_0_2, CF_OPERATION_PARAMETERS_0_6,
    CF_OPERATION_PARAMETERS_0_7, CF_OPERATION_TYPE, CF_OPERATION_TYPE_ACK_DATA,
    CF_OPERATION_TYPE_ACK_RENAME, CF_OPERATION_TYPE_TRANSFER_DATA, CF_PROCESS_INFO,
};
use windows::core::PCWSTR;

// The kernel owns all callback pointers. Only bounded, owned values leave the
// callback; in particular neither a PCWSTR nor CF_CALLBACK_INFO is queued.
#[derive(Clone)]
pub(super) struct Request {
    pub(super) index: usize,
    pub(super) file: i64,
    pub(super) transfer: i64,
    pub(super) key: i64,
    pub(super) consumer: Option<NativeConsumer>,
    pub(super) self_process: bool,
    pub(super) volume: PathBuf,
    pub(super) range: Option<(u64, u64)>,
}
impl Request {
    pub(super) fn operation(&self, state: &State, kind: CF_OPERATION_TYPE) -> CF_OPERATION_INFO {
        CF_OPERATION_INFO {
            StructSize: size_of::<CF_OPERATION_INFO>() as u32,
            Type: kind,
            ConnectionKey: CF_CONNECTION_KEY(state.connection.load(Ordering::Acquire)),
            TransferKey: self.transfer,
            RequestKey: self.key,
            ..Default::default()
        }
    }
}
// SAFETY: `value` must be a non-null pointer to a NUL-terminated UTF-16
// string that stays valid for the whole call; the function only reads it and
// copies at most 32_768 units into an owned `OsString`.
unsafe fn bounded_text(value: PCWSTR) -> Result<OsString> {
    ensure!(!value.is_null(), "Missing native clipboard path");
    for length in 0..32_768 {
        // SAFETY: `value` is non-null and points at the NUL-terminated UTF-16
        // string the Cloud Files filter supplied; the loop stops at the first NUL, so
        // this read stays inside that string.
        if unsafe { *value.0.add(length) } == 0 {
            // SAFETY: `length` is the index of the NUL terminator, so the string holds
            // exactly `length` UTF-16 units inside the filter's allocation, and
            // `OsString::from_wide` copies them before this borrow ends.
            return Ok(OsString::from_wide(unsafe {
                std::slice::from_raw_parts(value.0, length)
            }));
        }
    }
    bail!("The native clipboard path is too long")
}
// SAFETY: `info` must be the non-null `CF_CALLBACK_INFO` the Cloud Files
// filter supplied for this callback, its `CallbackContext` must still point at
// the `Arc<State>` this provider registered, and that state must stay alive for
// the whole call.
unsafe fn snapshot(info: *const CF_CALLBACK_INFO) -> Result<(Arc<Root>, Request)> {
    ensure!(!info.is_null(), "Missing Cloud Files callback information");
    // RequestKey is version dependent; reject older layouts rather than reading
    // beyond their allocation or matching an ambiguous native operation.
    ensure!(
        // SAFETY: `info` is non-null and points at the live `CF_CALLBACK_INFO` the
        // filter supplied, so reading its `StructSize` field is in bounds.
        unsafe { (*info).StructSize } as usize >= size_of::<CF_CALLBACK_INFO>(),
        "The Cloud Files callback layout is unsupported"
    );
    // SAFETY: `info` is non-null and points at the live `CF_CALLBACK_INFO` the
    // filter supplied, which outlives this borrow of it.
    let info = unsafe { &*info };
    ensure!(
        !info.CallbackContext.is_null(),
        "Missing native file provider"
    );
    // SAFETY: `info.CallbackContext` is non-null and is the exact pointer this
    // provider passed to `CfConnectSyncRoot`, which addresses the boxed
    // `Arc<State>` that stays alive until the connection is disconnected; the
    // clone below takes an owned reference before the borrow ends.
    let state = unsafe { &*info.CallbackContext.cast::<Arc<State>>() }.clone();
    let root = state
        .owner
        .lock()
        .unwrap()
        .upgrade()
        .context("The native file provider stopped")?;
    ensure!(
        state.initialized.load(Ordering::Acquire),
        "The native file provider is not ready"
    );
    ensure!(
        info.ConnectionKey.0 == state.connection.load(Ordering::Acquire)
            && info.VolumeSerialNumber == state.root_identity.volume
            && info.SyncRootFileId == state.root_identity.file,
        "The native file request belongs to another cache"
    );
    ensure!(
        info.SyncRootIdentityLength as usize == state.token.len()
            && !info.SyncRootIdentity.is_null(),
        "Missing native cache identity"
    );
    ensure!(
        // SAFETY: The identity length was checked to equal `state.token.len()`
        // above and the pointer is non-null, so the buffer holds exactly that many
        // bytes.
        unsafe {
            std::slice::from_raw_parts(info.SyncRootIdentity.cast::<u8>(), state.token.len())
        } == state.token,
        "The native cache identity changed"
    );
    ensure!(
        info.FileIdentityLength == 24 && !info.FileIdentity.is_null(),
        "Missing native file identity"
    );
    let index = decode_identity(
        // SAFETY: The identity length was checked to be 24 and the pointer is
        // non-null, so the buffer holds exactly those 24 bytes.
        unsafe { std::slice::from_raw_parts(info.FileIdentity.cast::<u8>(), 24) },
        &state.token,
        state.offer.description.entries.len(),
    )
    .context("Unknown native file identity")?;
    ensure!(
        state
            .identities
            .lock()
            .unwrap()
            .get(&index)
            .is_some_and(|id| id.file == info.FileId),
        "The native file identity changed"
    );
    if let DescriptorKind::File { size } = state.offer.description.entries[index].kind {
        ensure!(
            info.FileSize >= 0 && info.FileSize as u64 == size,
            "The native file size changed"
        );
    }
    let mut process = 0;
    if !info.ProcessInfo.is_null() {
        // SAFETY: `info.ProcessInfo` is non-null and points at the live
        // `CF_PROCESS_INFO` the filter supplied; the `StructSize` check below reads
        // `ProcessId` only when that field is inside the structure.
        let process_info = unsafe { &*info.ProcessInfo };
        if process_info.StructSize as usize
            >= offset_of!(CF_PROCESS_INFO, ProcessId) + size_of::<u32>()
        {
            process = process_info.ProcessId;
        }
    }
    let self_process = process == std::process::id();
    let consumer = if self_process {
        state.explicit.lock().unwrap().get(&index).cloned()
    } else {
        native_consumer(process, &crate::config::hex(&state.token))
    };
    // SAFETY: `info.VolumeDosName` is the volume name the filter supplied; it is
    // a NUL-terminated UTF-16 string that stays valid for this callback.
    let volume = PathBuf::from(unsafe { bounded_text(info.VolumeDosName) }?);
    Ok((
        root,
        Request {
            index,
            file: info.FileId,
            transfer: info.TransferKey,
            key: info.RequestKey,
            consumer,
            self_process,
            volume,
            range: None,
        },
    ))
}
// SAFETY: `raw` must be the non-null `CF_CALLBACK_PARAMETERS` the Cloud
// Files filter supplied for this callback and `ParamSize` must cover the
// variant `T` the caller reads; the returned reference borrows that native
// structure, so the caller may only use it inside the callback.
unsafe fn parameters<'a, T>(
    raw: *const CF_CALLBACK_PARAMETERS,
) -> Result<&'a CF_CALLBACK_PARAMETERS> {
    ensure!(!raw.is_null(), "Missing Cloud Files callback parameters");
    // CF_CALLBACK_PARAMETERS documents ParamSize as ULONG plus the specific
    // variant, rather than the native union's padded x64 offset.
    ensure!(
        // SAFETY: `raw` is non-null and points at the live `CF_CALLBACK_PARAMETERS`
        // the filter supplied, so reading its `ParamSize` field is in bounds.
        unsafe { (*raw).ParamSize } as usize >= size_of::<u32>() + size_of::<T>(),
        "The Cloud Files request layout is unsupported"
    );
    // SAFETY: `raw` is non-null and points at the live `CF_CALLBACK_PARAMETERS`
    // the filter supplied, and the borrow the caller receives is used only inside
    // this callback.
    Ok(unsafe { &*raw })
}
fn callback(action: impl FnOnce() -> Result<()>) {
    // Rust unwinding must never cross the system callback boundary. Individual
    // workers explicitly fail native I/O; malformed metadata does not gain a
    // content lease or a source-deletion receipt.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action));
}
fn io_callback(
    info: *const CF_CALLBACK_INFO,
    kind: CF_OPERATION_TYPE,
    action: impl FnOnce() -> Result<()>,
) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action));
    if matches!(result, Ok(Ok(()))) {
        return;
    }
    // Reject unsupported callback versions and tampered identities promptly.
    // Failing this native request grants neither file access nor a Move receipt.
    // SAFETY: `info` is the callback's own `CF_CALLBACK_INFO` pointer; the
    // closure below rejects a null pointer or a short structure before
    // dereferencing it, and the context it reads is the `Arc<State>` this provider
    // registered, which outlives the connection.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if info.is_null() || ((*info).StructSize as usize) < size_of::<CF_CALLBACK_INFO>() {
            return;
        }
        let info = &*info;
        if info.CallbackContext.is_null() {
            return;
        }
        let state = &*info.CallbackContext.cast::<Arc<State>>();
        if info.ConnectionKey.0 != state.connection.load(Ordering::Acquire)
            || info.SyncRootFileId != state.root_identity.file
            || info.VolumeSerialNumber != state.root_identity.volume
        {
            return;
        }
        let operation = CF_OPERATION_INFO {
            StructSize: size_of::<CF_OPERATION_INFO>() as u32,
            Type: kind,
            ConnectionKey: info.ConnectionKey,
            TransferKey: info.TransferKey,
            RequestKey: info.RequestKey,
            ..Default::default()
        };
        let mut args = CF_OPERATION_PARAMETERS::default();
        if kind == CF_OPERATION_TYPE_TRANSFER_DATA {
            args.ParamSize = (offset_of!(CF_OPERATION_PARAMETERS, Anonymous)
                + size_of::<CF_OPERATION_PARAMETERS_0_0>()) as u32;
            args.Anonymous.TransferData = CF_OPERATION_PARAMETERS_0_0 {
                CompletionStatus: STATUS_FAILED,
                Length: info.FileSize.max(0),
                ..Default::default()
            };
        } else if kind == CF_OPERATION_TYPE_ACK_DATA {
            args.ParamSize = (offset_of!(CF_OPERATION_PARAMETERS, Anonymous)
                + size_of::<CF_OPERATION_PARAMETERS_0_2>()) as u32;
            args.Anonymous.AckData = CF_OPERATION_PARAMETERS_0_2 {
                CompletionStatus: STATUS_FAILED,
                Length: info.FileSize.max(0),
                ..Default::default()
            };
        } else if kind == CF_OPERATION_TYPE_ACK_RENAME {
            args.ParamSize = (offset_of!(CF_OPERATION_PARAMETERS, Anonymous)
                + size_of::<CF_OPERATION_PARAMETERS_0_6>()) as u32;
            args.Anonymous.AckRename = CF_OPERATION_PARAMETERS_0_6 {
                CompletionStatus: STATUS_FAILED,
                ..Default::default()
            };
        } else {
            args.ParamSize = (offset_of!(CF_OPERATION_PARAMETERS, Anonymous)
                + size_of::<CF_OPERATION_PARAMETERS_0_7>()) as u32;
            args.Anonymous.AckDelete = CF_OPERATION_PARAMETERS_0_7 {
                CompletionStatus: STATUS_FAILED,
                ..Default::default()
            };
        }
        let _ = state.api.execute(&operation, &mut args);
    }));
}
pub(super) fn callbacks() -> [CF_CALLBACK_REGISTRATION; 10] {
    [
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_FETCH_DATA,
            Callback: Some(fetch_callback),
        },
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_VALIDATE_DATA,
            Callback: Some(validate_callback),
        },
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_CANCEL_FETCH_DATA,
            Callback: Some(cancel_callback),
        },
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_NOTIFY_FILE_OPEN_COMPLETION,
            Callback: Some(open_callback),
        },
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_NOTIFY_FILE_CLOSE_COMPLETION,
            Callback: Some(close_callback),
        },
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_NOTIFY_RENAME,
            Callback: Some(rename_callback),
        },
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_NOTIFY_RENAME_COMPLETION,
            Callback: Some(rename_complete_callback),
        },
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_NOTIFY_DELETE,
            Callback: Some(delete_callback),
        },
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_NOTIFY_DELETE_COMPLETION,
            Callback: Some(delete_complete_callback),
        },
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_NONE,
            Callback: None,
        },
    ]
}
