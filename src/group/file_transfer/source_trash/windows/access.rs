//! Protect and verify the owner and protected DACL of quarantine directories.
use crate::group::file_transfer::source_trash::identity;
use crate::group::file_transfer::source_trash::windows::paths::{
    native_identity, reopen_for_security,
};
use anyhow::{Context, Result, bail, ensure};
use cap_std::fs::Dir;
use std::ffi::c_void;
use std::fs::File;
use std::mem::size_of;
use std::os::windows::io::AsRawHandle;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT, SetSecurityInfo,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    GetTokenInformation, IsValidAcl, IsValidSid, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
    TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_READ_ATTRIBUTES, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{BOOL, PCWSTR, PWSTR};

const MAX_TOKEN_BYTES: usize = 65536;

pub(super) struct LocalAllocation(pub(super) *mut c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: The pointer is a block that the Windows API allocated with
        // LocalAlloc and transferred to this guard, so it is released exactly
        // once here with the matching LocalFree.
        unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}

struct TokenHandle(HANDLE);

impl Drop for TokenHandle {
    fn drop(&mut self) {
        // SAFETY: The handle is the process token that OpenProcessToken
        // returned and that this guard owns, so it is closed exactly once here
        // and no other path closes it.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub(super) fn process_user_sid() -> Result<String> {
    let mut token = HANDLE::default();
    // SAFETY: `token` is a live local that the call fills with a new token
    // handle, and the pseudo-handle returned by GetCurrentProcess must not be
    // closed; the returned token is owned by the TokenHandle guard.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .context("could not establish the process user for recycling")?;
    let token = TokenHandle(token);
    let mut required = 0u32;
    // SAFETY: The call is made with a null buffer and a zero length only to
    // query the required size; `required` is a live u32 that the call writes,
    // and the token handle is the live owned handle.
    let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut required) };
    ensure!(
        required as usize >= size_of::<TOKEN_USER>() && required as usize <= MAX_TOKEN_BYTES,
        "the process user token has no bounded identity"
    );
    // usize storage provides the native pointer alignment required by
    // TOKEN_USER; its SID points into this buffer until conversion completes.
    let words = (required as usize).div_ceil(size_of::<usize>());
    let mut buffer = vec![0usize; words];
    // SAFETY: `buffer` holds at least `required` bytes and its usize elements
    // give the pointer the alignment the native TOKEN_USER requires; the call
    // writes at most `required` bytes into it and `required` stays a live u32.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            required,
            &mut required,
        )
    }
    .context("could not read the process user identity")?;
    // SAFETY: The call above wrote a TOKEN_USER at the start of `buffer`, whose
    // allocation is at least `required` bytes long and usize-aligned, so this
    // initialized reference is aligned, in bounds and valid while `buffer` is
    // alive.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_string(user.User.Sid)
}

pub(super) fn sid_string(sid: PSID) -> Result<String> {
    let mut value = PWSTR::null();
    // SAFETY: `sid` is a SID that the caller has already validated (it comes
    // from a live security descriptor or from a checked access rule), and the
    // call allocates the returned string with LocalAlloc, transferring that
    // ownership to the LocalAllocation guard.
    unsafe { ConvertSidToStringSidW(sid, &mut value) }
        .context("could not read a filesystem owner SID")?;
    let _allocation = LocalAllocation(value.0.cast());
    ensure!(!value.is_null(), "the filesystem owner SID is empty");
    let mut length = 0;
    // SAFETY: `value.0` is the LocalAlloc'd NUL-terminated SID string owned by
    // the `_allocation` guard, and this scan reads one unit at a time until
    // the terminator or 185 units, so it never reads past the allocation.
    while length <= 184 && unsafe { *value.0.add(length) } != 0 {
        length += 1;
    }
    ensure!(length <= 184, "the filesystem owner SID is unbounded");
    // SAFETY: `value.0` points into the block that the `_allocation` guard
    // keeps alive until the end of this function, and `length` is the number
    // of units before the terminator that the bounded scan just found, so the
    // slice is in bounds and valid.
    let value = String::from_utf16(unsafe { std::slice::from_raw_parts(value.0, length) })?;
    ensure!(
        value.starts_with("S-1-")
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'S' || byte == b'-'),
        "the filesystem owner SID is not a safe directory name"
    );
    Ok(value)
}

pub(super) fn owner_sid(file: &File) -> Result<String> {
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `file` owns a live handle, and `owner` and `descriptor` are live
    // locals that the call fills; the returned security descriptor is
    // allocated by GetSecurityInfo and owned by the LocalAllocation guard,
    // while the owner SID points into that descriptor.
    let result = unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
    };
    let _allocation = LocalAllocation(descriptor.0);
    ensure!(
        result.0 == 0 && !owner.0.is_null(),
        "the Recycle Bin owner cannot be verified"
    );
    sid_string(owner)
}

/// Read-only proof required before detaching a Windows source into quarantine.
/// A directory that inherited grants for other users must be made private by
/// its creator, before the source move; recycling never changes those ACLs.
pub(in crate::group::file_transfer::source_trash) fn verify_private_directory(
    directory: &Dir,
) -> Result<()> {
    #[cfg(test)]
    super::super::require_hosted_native_scope(directory)?;
    let (_, information) = native_identity(directory)?;
    ensure!(
        information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
        "the source quarantine is not a directory"
    );
    let user = process_user_sid()?;
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `directory` owns a live handle, and `owner`, `dacl` and
    // `descriptor` are live locals that the call fills; the descriptor is
    // allocated by GetSecurityInfo and owned by the LocalAllocation guard, and
    // the owner SID and the DACL point into it, so they stay valid for as
    // long as that guard is alive.
    let result = unsafe {
        GetSecurityInfo(
            HANDLE(directory.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor),
        )
    };
    let _allocation = LocalAllocation(descriptor.0);
    ensure!(
        result.0 == 0
            && !owner.0.is_null()
            && !dacl.is_null()
            // SAFETY: `dacl` is the non-null DACL inside the live security
            // descriptor owned by the LocalAllocation guard, so IsValidAcl only
            // inspects a structure that stays alive for the whole check.
            && unsafe { IsValidAcl(dacl) }.as_bool(),
        "the source quarantine has no provably private Windows ACL"
    );
    let mut control = 0u16;
    let mut revision = 0;
    // SAFETY: `descriptor` is the live security descriptor owned by the
    // LocalAllocation guard, and `control` and `revision` are live locals that
    // the call writes; the descriptor outlives the call.
    unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) }
        .context("could not verify quarantine inheritance protection")?;
    ensure!(
        revision == 1 && control & SE_DACL_PROTECTED.0 != 0,
        "the source quarantine ACL is not protected from parent inheritance"
    );
    ensure!(
        sid_string(owner)? == user,
        "the source quarantine is not owned by this user"
    );
    // SAFETY: `dacl` is the non-null, validated ACL inside the live security
    // descriptor owned by the LocalAllocation guard, so reading its header is
    // in bounds and the guard keeps it alive.
    let ace_count = unsafe { (*dacl).AceCount } as u32;
    ensure!(
        ace_count <= 1024,
        "the source quarantine ACL is too complex to verify"
    );
    for index in 0..ace_count {
        let mut pointer = std::ptr::null_mut();
        // SAFETY: `index` is below the AceCount that was read from this same
        // ACL, and `pointer` is a live local that receives the address of an
        // ACE inside that ACL, which the LocalAllocation guard keeps alive.
        unsafe { GetAce(dacl, index, &mut pointer) }
            .context("could not verify a source quarantine access rule")?;
        ensure!(
            !pointer.is_null(),
            "the source quarantine contains an empty access rule"
        );
        // SAFETY: `pointer` is the non-null ACE address that GetAce returned inside
        // the live ACL, and read_unaligned copies the fixed-size header
        // without assuming alignment; the ACE stays alive through the
        // LocalAllocation guard.
        let header = unsafe { std::ptr::read_unaligned(pointer.cast::<ACE_HEADER>()) };
        // ACE_HEADER types 0/1 are the documented ordinary allow/deny ACEs.
        // Conditional, object and callback grants are conservatively rejected.
        if header.AceType == 1 {
            continue;
        }
        ensure!(
            header.AceType == 0 && header.AceSize as usize >= size_of::<ACCESS_ALLOWED_ACE>(),
            "the source quarantine has an unsupported access rule"
        );
        let ace = pointer.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: The ACE header proved that this is an allow ACE of at least
        // size_of::<ACCESS_ALLOWED_ACE>() bytes, so the Mask field lies inside
        // the ACE, and read_unaligned copies it without assuming alignment.
        let mask = unsafe { std::ptr::read_unaligned(std::ptr::addr_of!((*ace).Mask)) };
        if mask == 0 {
            continue;
        }
        let sid = PSID(
            // SAFETY: The ACE was checked to be an allow ACE of at least
            // size_of::<ACCESS_ALLOWED_ACE>() bytes, so its SidStart field
            // lies inside the ACE; addr_of! only computes that address without
            // reading it, and the ACE outlives the pointer through the
            // LocalAllocation guard.
            unsafe { std::ptr::addr_of!((*ace).SidStart) }
                .cast_mut()
                .cast(),
        );
        let sid_offset = (sid.0 as usize)
            .checked_sub(pointer as usize)
            .context("invalid source quarantine access rule")?;
        ensure!(
            sid_offset + 8 <= header.AceSize as usize,
            "the access rule SID is truncated"
        );
        // SAFETY: The SID header was proved to lie inside the access rule by the
        // size check above, and this reads only the SubAuthorityCount byte at
        // offset 1 of that header, so the read stays in bounds.
        let sub_authorities = unsafe { *sid.0.cast::<u8>().add(1) } as usize;
        ensure!(
            sub_authorities <= 15
                && sid_offset + 8 + sub_authorities * 4 <= header.AceSize as usize
                // SAFETY: `sid` points at the SID inside the validated access
                // rule, and IsValidSid only inspects the SID structure that
                // the access rule owns.
                && unsafe { IsValidSid(sid) }.as_bool(),
            "the source quarantine access rule has no bounded valid SID"
        );
        let granted = sid_string(sid)?;
        ensure!(
            granted == user || granted == "S-1-5-18" || granted == "S-1-5-32-544",
            "the source quarantine grants access to another user or group"
        );
    }
    Ok(())
}

/// Protect only a freshly, exclusively created empty quarantine child.
///
/// The caller must own the creation result, call this before adding a journal
/// or detaching any source, and abandon the operation if it fails. Neither the
/// source nor any existing parent directory is authority for this mutation.
/// ReOpenFile upgrades the exact directory object; there is no path fallback.
pub(in crate::group::file_transfer::source_trash) fn protect_new_private_directory(
    directory: &Dir,
) -> Result<()> {
    #[cfg(test)]
    super::super::require_hosted_native_scope(directory)?;
    let expected = identity(&directory.dir_metadata()?)?;
    let (actual, information) = native_identity(directory)?;
    ensure!(
        actual == expected && information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
        "the new quarantine directory has no stable identity"
    );
    require_empty_directory(directory)?;
    let user = process_user_sid()?;
    let mut exact = reopen_for_security(
        directory,
        FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0 | WRITE_DAC.0,
    )
    .context("could not safely reopen the new quarantine for private access rules")?;
    let prior_owner = owner_sid(&exact)?;
    ensure!(
        native_identity(&exact)?.0 == expected
            && (prior_owner == user || prior_owner == "S-1-5-32-544"),
        "the new quarantine is not the exact directory owned by this user"
    );
    let change_owner = prior_owner != user;
    if change_owner {
        let upgraded = reopen_for_security(
            &exact,
            FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0 | WRITE_DAC.0 | WRITE_OWNER.0,
        )
        .context("the fresh administrator-owned quarantine cannot grant current-user ownership")?;
        ensure!(
            native_identity(&upgraded)?.0 == expected && owner_sid(&upgraded)? == prior_owner,
            "the new quarantine changed while acquiring owner access"
        );
        exact = upgraded;
    }

    // No inheritable grants. The caller's exclusive empty-creation contract
    // ensures there is no existing child for security propagation. The
    // user-owned case preserves its owner with minimum rights. A fresh object
    // created under an elevated token may instead default to Administrators;
    // only that case requests already-granted WRITE_OWNER and assigns User.
    // No token privilege or elevation changes are requested.
    let descriptor_text = format!("O:{user}D:P(A;;FA;;;{user})(A;;FA;;;SY)");
    let mut descriptor_wide: Vec<u16> = descriptor_text.encode_utf16().collect();
    descriptor_wide.push(0);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `descriptor_wide` is a NUL-terminated SDDL string that outlives
    // the call, and `descriptor` is a live local that receives the new
    // security descriptor, which the API allocates with LocalAlloc and this
    // code owns through the LocalAllocation guard.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(descriptor_wide.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .context("could not prepare private quarantine access rules")?;
    let _allocation = LocalAllocation(descriptor.0);
    let mut present = BOOL::default();
    let mut defaulted = BOOL::default();
    let mut dacl = std::ptr::null_mut();
    // SAFETY: `descriptor` is the live security descriptor owned by the
    // LocalAllocation guard, and `present`, `dacl` and `defaulted` are live
    // locals that the call writes; the returned DACL points into that
    // descriptor.
    unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) }
        .context("could not extract private quarantine access rules")?;
    ensure!(
        present.as_bool()
            && !dacl.is_null()
            // SAFETY: `dacl` is the non-null DACL inside the live security
            // descriptor owned by the LocalAllocation guard, so IsValidAcl only
            // inspects a structure that stays alive for the whole check.
            && unsafe { IsValidAcl(dacl) }.as_bool(),
        "private quarantine access rules are not a valid non-null DACL"
    );
    let mut desired_owner = PSID::default();
    let mut owner_defaulted = BOOL::default();
    // SAFETY: `descriptor` is the live security descriptor owned by the
    // LocalAllocation guard, and `desired_owner` and `owner_defaulted` are
    // live locals; the returned owner SID points into that descriptor.
    unsafe { GetSecurityDescriptorOwner(descriptor, &mut desired_owner, &mut owner_defaulted) }
        .context("could not extract the intended quarantine owner")?;
    ensure!(
        sid_string(desired_owner)? == user,
        "the intended quarantine owner is not this user"
    );
    require_empty_directory(directory)?;
    ensure!(
        native_identity(&exact)?.0 == expected && native_identity(directory)?.0 == expected,
        "the new quarantine changed before protection"
    );
    let mut security_information = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    if change_owner {
        security_information |= OWNER_SECURITY_INFORMATION;
    }
    // SAFETY: `exact` owns the live handle of the exact directory whose identity
    // was verified above, `desired_owner` is the owner SID inside the live
    // descriptor owned by the LocalAllocation guard, and `dacl` is the
    // validated DACL inside that same descriptor; both stay alive across the
    // call.
    let result = unsafe {
        SetSecurityInfo(
            HANDLE(exact.as_raw_handle()),
            SE_FILE_OBJECT,
            security_information,
            change_owner.then_some(desired_owner),
            None,
            Some(dacl.cast_const()),
            None,
        )
    };
    ensure!(
        result.0 == 0,
        "could not protect the new quarantine DACL (Windows error {})",
        result.0
    );
    ensure!(
        native_identity(&exact)?.0 == expected && native_identity(directory)?.0 == expected,
        "the new quarantine changed while its access rules were protected"
    );
    verify_private_directory(directory)?;
    require_empty_directory(directory)?;
    Ok(())
}

pub(super) fn require_empty_directory(directory: &Dir) -> Result<()> {
    if let Some(entry) = directory.entries()?.next() {
        entry?;
        bail!("only a newly created empty quarantine directory can be protected")
    }
    Ok(())
}
