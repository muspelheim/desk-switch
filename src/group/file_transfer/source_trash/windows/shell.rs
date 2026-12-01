//! Drive the recycle-only COM transfer and verify its returned item.
use crate::group::file_transfer::source_trash::windows::paths::{
    MAX_NATIVE_PATH, ascii_path_eq, handle_path, native_identity, open_existing, ordinary_dos_path,
    pin_directory_path, validate_component, verify_payload, wide_path,
};
use crate::group::file_transfer::source_trash::windows::recycle::{
    existing_recycle_parent, verify_anchor_plan, volume_anchor,
};
use crate::group::file_transfer::source_trash::windows::{
    SHELL_WAIT, ensure_payload_absent, validate_windows_plan,
};
use crate::group::file_transfer::source_trash::{PAYLOAD, TrashPlan, TrashReceipt, identity};
use anyhow::{Context, Result, ensure};
use cap_std::fs::Dir;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
};
use windows::Win32::UI::Shell::{
    BHID_Transfer, COPYENGINE_E_USER_CANCELLED, FOLDERID_RecycleBinFolder, IKnownFolderManager,
    IShellItem, ITransferAdviseSink, ITransferAdviseSink_Impl, ITransferSource, KnownFolderManager,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH, TSF_NORMAL,
};
use windows::core::{Error as WindowsError, HRESULT, PCWSTR, PWSTR, Ref, implement};

pub(super) fn commit_sta(
    quarantine: &Dir,
    plan: &TrashPlan,
    cancelled: Arc<AtomicBool>,
) -> Result<TrashReceipt> {
    let deadline = Instant::now() + SHELL_WAIT;
    let _apartment = Apartment::new()?;
    validate_windows_plan(quarantine, plan, true)?;
    let quarantine_path = handle_path(quarantine)?;
    // Each component is opened from the volume root without following reparse
    // points. Denying both write and delete sharing prevents ancestor rename
    // and reparse mutation while a path-based Shell handler is using it. These
    // pins stay in this worker even if its caller has already timed out.
    let quarantine_pins = pin_directory_path(&quarantine_path)?;
    ensure!(
        quarantine_pins.identity() == plan.quarantine_identity,
        "quarantine path no longer names the owned directory"
    );
    let anchor = volume_anchor(&quarantine_path, plan.source_identity.0)?;
    verify_anchor_plan(&anchor, plan)?;
    let previous_recycle = existing_recycle_parent(&anchor)?;
    let payload_path = quarantine_path.join(PAYLOAD);
    let payload = open_existing(&payload_path, FILE_SHARE_READ | FILE_SHARE_DELETE, false)?;
    verify_payload(&payload, plan.source_identity)?;

    let source_parent = shell_item(&quarantine_path)?;
    let source_item = shell_item(&payload_path)?;
    let destination = virtual_recycle_item()?;
    // BHID_Transfer is documented for folders: use the owned source parent,
    // not an untrusted file association or a handler on the payload itself.
    let transfer: ITransferSource =
        // SAFETY: The Shell item was created in the single-threaded apartment
        // of this worker thread, and this COM call runs on that same thread;
        // the returned interface pointer is owned by the `transfer` binding and
        // released before the apartment is torn down.
        unsafe { source_parent.BindToHandler(None::<&IBindCtx>, &BHID_Transfer) }
            .context("the source folder has no supported recycling handler")?;
    let sink: ITransferAdviseSink = SilentTransferSink {
        cancelled: Arc::clone(&cancelled),
        deadline,
    }
    .into();
    // SAFETY: `transfer` is a live ITransferSource pointer in this apartment
    // and `sink` is a COM object created in the same apartment, so the advise
    // registration is valid; the returned cookie is stored in the
    // AdvisorySession guard, which removes the advice exactly once before the
    // apartment ends.
    let cookie = unsafe { transfer.Advise(&sink) }
        .context("the recycling handler cannot suppress interactive decisions")?;
    let _advice = AdvisorySession {
        transfer: &transfer,
        cookie,
    };

    ensure!(
        !cancelled.load(Ordering::Acquire) && Instant::now() < deadline,
        "Windows recycling was cancelled before its critical phase"
    );
    quarantine_pins.revalidate()?;
    anchor.pins.revalidate()?;
    if let Some(recycle) = &previous_recycle {
        recycle.pins.revalidate()?;
    }
    ensure!(
        native_identity(quarantine)?.0 == plan.quarantine_identity
            && identity(&quarantine.symlink_metadata(PAYLOAD)?)? == plan.source_identity,
        "the owned quarantine changed before the recycling call"
    );
    verify_payload(&payload, plan.source_identity)?;

    // No RemoveItem, IFileOperation delete, copy/delete flag, overwrite flag,
    // recycle-if-possible flag, elevation, or permanent-delete fallback exists.
    // SAFETY: The copy engine runs on this thread's single-threaded apartment
    // with the advised sink that refuses every interactive decision, and both
    // Shell items were created in that same apartment, so the recycle request
    // cannot be answered by an unrelated handler.
    let recycled = unsafe { transfer.RecycleItem(&source_item, &destination, TSF_NORMAL.0 as u32) }
        .context(
            "Windows did not return a recycled item; inspect the quarantine before retrying",
        )?;

    let item = shell_item_path(&recycled)?;
    let recycle = existing_recycle_parent(&anchor)?.with_context(|| {
        format!(
            "the returned item at {} has no verifiable per-user Recycle Bin",
            item.display()
        )
    })?;
    if let Some(previous) = &previous_recycle {
        ensure!(
            previous.pins.identity() == recycle.pins.identity(),
            "the existing Recycle Bin parent changed during recycling"
        );
    }

    // A success HRESULT is insufficient. Require the actual returned Shell
    // item to resolve directly inside the pinned per-user Recycle Bin and to
    // have exactly the payload's original volume/file ID.
    let parent = item
        .parent()
        .context("recycled item has no filesystem parent")?;
    ensure!(
        ascii_path_eq(parent, &recycle.path),
        "the returned item at {} is outside the verified Recycle Bin parent; recovery is required",
        item.display()
    );
    let name = item
        .file_name()
        .context("recycled item has no filesystem name")?;
    validate_component(name)?;
    let item = recycle.path.join(name);
    let recycled_handle = open_existing(&item, FILE_SHARE_READ, false).with_context(|| {
        format!(
            "could not verify the returned recycled item at {}",
            item.display()
        )
    })?;
    verify_payload(&recycled_handle, plan.source_identity).with_context(|| {
        format!(
            "the returned recycled item at {} needs recovery",
            item.display()
        )
    })?;
    verify_payload(&payload, plan.source_identity)?;
    ensure_payload_absent(quarantine)?;
    quarantine_pins.revalidate()?;
    anchor.pins.revalidate()?;
    recycle.pins.revalidate()?;
    Ok(TrashReceipt {
        plan: plan.clone(),
        item,
        item_identity: plan.source_identity,
    })
}

fn shell_item(path: &Path) -> Result<IShellItem> {
    let wide = wide_path(path)?;
    // SAFETY: `wide` is a NUL-terminated path that outlives the call, and the
    // Shell item is created in the caller's single-threaded apartment, which
    // owns the returned interface pointer until it is dropped.
    unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>) }
        .context("could not bind the protected filesystem object to the Shell")
}

fn virtual_recycle_item() -> Result<IShellItem> {
    // SHGetKnownFolderItem excludes virtual folders. The documented known
    // folder manager and GetShellItem expose this actual namespace location
    // without manufacturing a physical $Recycle.Bin directory or private data.
    // SAFETY: The known-folder manager is created in the single-threaded
    // apartment of this worker thread, and the returned interface pointer is
    // owned by the `manager` binding, which releases it before the thread
    // leaves the apartment.
    let manager: IKnownFolderManager = unsafe {
        CoCreateInstance(
            &KnownFolderManager,
            None::<&windows::core::IUnknown>,
            CLSCTX_INPROC_SERVER,
        )
    }
    .context("the Windows known-folder manager is unavailable")?;
    // SAFETY: `manager` is a live IKnownFolderManager pointer in this
    // apartment, and the returned IKnownFolder pointer is owned by the
    // `folder` binding and released before the thread ends.
    let folder = unsafe { manager.GetFolder(&FOLDERID_RecycleBinFolder) }
        .context("the Windows Recycle Bin namespace is unavailable")?;
    ensure!(
        // SAFETY: `folder` is a live IKnownFolder pointer created in this
        // apartment; the call only reads the folder id and transfers no
        // ownership.
        unsafe { folder.GetId() }? == FOLDERID_RecycleBinFolder,
        "the known-folder manager returned another namespace"
    );
    // SAFETY: `folder` is a live IKnownFolder pointer in this apartment, and
    // the returned IShellItem pointer is owned by the caller and released
    // before the thread leaves the apartment.
    unsafe { folder.GetShellItem(0) }
        .context("could not obtain the actual Recycle Bin namespace item")
}

fn shell_item_path(item: &IShellItem) -> Result<PathBuf> {
    // SAFETY: `item` is a live IShellItem pointer in this apartment, and
    // GetDisplayName allocates the returned string with CoTaskMemAlloc and
    // transfers that ownership to this code, which keeps it in the
    // TaskAllocation guard.
    let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }
        .context("the recycled Shell item has no verifiable filesystem path")?;
    let allocation = TaskAllocation(name.0.cast());
    ensure!(
        !name.is_null(),
        "the recycled Shell item returned an empty path"
    );
    let mut length = 0;
    // SAFETY: `name.0` is the CoTaskMemAlloc'd NUL-terminated string that
    // GetDisplayName returned and that the `allocation` guard still owns, and
    // this scan reads one unit at a time until the terminator or
    // MAX_NATIVE_PATH units, so it never reads past the allocation.
    while length < MAX_NATIVE_PATH && unsafe { *name.0.add(length) } != 0 {
        length += 1;
    }
    ensure!(
        length < MAX_NATIVE_PATH,
        "the recycled Shell item path is unbounded"
    );
    // SAFETY: `name.0` points into the allocation that the `allocation` guard
    // keeps alive until the end of this function, and `length` is the number
    // of units before the terminator that the bounded scan just found, so the
    // slice is in bounds, aligned and valid.
    let wide = unsafe { std::slice::from_raw_parts(name.0, length) };
    let path = ordinary_dos_path(wide);
    drop(allocation);
    path
}

struct TaskAllocation(*mut c_void);

impl Drop for TaskAllocation {
    fn drop(&mut self) {
        // SAFETY: The pointer is the buffer that GetDisplayName allocated with
        // CoTaskMemAlloc and transferred to this guard, so it is freed exactly
        // once here with the matching allocator.
        unsafe { CoTaskMemFree(Some(self.0.cast_const())) };
    }
}

struct Apartment;

impl Apartment {
    fn new() -> Result<Self> {
        // SAFETY: This recycling worker thread has not initialized COM before,
        // so the call starts its apartment in single-threaded mode; the guard
        // calls CoUninitialize exactly once on this same thread when it is
        // dropped.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
            .ok()
            .context("could not initialize the dedicated recycling apartment")?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: CoUninitialize must run on the thread that initialized COM;
        // this guard was created by CoInitializeEx on the same recycling worker
        // thread and is dropped exactly once there.
        unsafe { CoUninitialize() };
    }
}

struct AdvisorySession<'a> {
    transfer: &'a ITransferSource,
    cookie: u32,
}

impl Drop for AdvisorySession<'_> {
    fn drop(&mut self) {
        // SAFETY: `self.transfer` is the live ITransferSource pointer owned by
        // the caller of commit_sta and `self.cookie` is the cookie that the
        // matching Advise call returned; the guard drops before the apartment
        // is torn down, so the advice is removed exactly once while the
        // interface is still alive.
        let _ = unsafe { self.transfer.Unadvise(self.cookie) };
    }
}

// The copy-engine contract delegates user decisions and failures to this sink.
// We never display a prompt, approve an overwrite, grant elevation, suggest an
// alternate path, or turn an error into an ignored/success result.
#[implement(ITransferAdviseSink)]
struct SilentTransferSink {
    cancelled: Arc<AtomicBool>,
    deadline: Instant,
}

#[allow(non_snake_case)]
impl ITransferAdviseSink_Impl for SilentTransferSink_Impl {
    fn UpdateProgress(
        &self,
        _: u64,
        _: u64,
        _: i32,
        _: i32,
        _: i32,
        _: i32,
    ) -> windows::core::Result<()> {
        self.check_deadline()
    }

    fn UpdateTransferState(&self, _: u32) -> windows::core::Result<()> {
        self.check_deadline()
    }

    fn ConfirmOverwrite(
        &self,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(WindowsError::from_hresult(COPYENGINE_E_USER_CANCELLED))
    }

    fn ConfirmEncryptionLoss(&self, _: Ref<IShellItem>) -> windows::core::Result<()> {
        Err(WindowsError::from_hresult(COPYENGINE_E_USER_CANCELLED))
    }

    fn FileFailure(
        &self,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        error: HRESULT,
        _: PWSTR,
        _: u32,
    ) -> windows::core::Result<()> {
        Err(failure(error))
    }

    fn SubStreamFailure(
        &self,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        error: HRESULT,
    ) -> windows::core::Result<()> {
        Err(failure(error))
    }

    fn PropertyFailure(
        &self,
        _: Ref<IShellItem>,
        _: *const PROPERTYKEY,
        error: HRESULT,
    ) -> windows::core::Result<()> {
        Err(failure(error))
    }
}

impl SilentTransferSink_Impl {
    fn check_deadline(&self) -> windows::core::Result<()> {
        if self.cancelled.load(Ordering::Acquire) || Instant::now() >= self.deadline {
            Err(WindowsError::from_hresult(COPYENGINE_E_USER_CANCELLED))
        } else {
            Ok(())
        }
    }
}

fn failure(error: HRESULT) -> WindowsError {
    WindowsError::from_hresult(if error.is_err() {
        error
    } else {
        COPYENGINE_E_USER_CANCELLED
    })
}
