use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::OpenOptions;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::group::file_transfer::source_trash::windows::access::{
    LocalAllocation, owner_sid, process_user_sid, require_empty_directory, sid_string,
    verify_private_directory,
};
use crate::group::file_transfer::source_trash::windows::paths::{
    handle_path, native_identity, ordinary_dos_path, pin_directory_path, reopen_for_security,
};
use crate::group::file_transfer::source_trash::windows::recycle::{
    existing_recycle_parent, volume_anchor,
};
use crate::group::file_transfer::source_trash::windows::{
    ensure_payload_absent, require_hosted_guards, require_test_quarantine_scope,
};
use crate::group::file_transfer::source_trash::{
    PAYLOAD, TrashStatus, identity, open_absolute_dir,
};
use anyhow::{Context, Result, ensure};
use cap_std::fs::Dir;
use std::ffi::OsStr;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_FILE_OBJECT, SetSecurityInfo,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    IsValidAcl, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID,
};
use windows::Win32::Storage::FileSystem::{FILE_READ_ATTRIBUTES, READ_CONTROL, WRITE_DAC};
use windows::core::{BOOL, PCWSTR};

struct Fixture {
    path: PathBuf,
    directory: Dir,
    token: String,
}

fn new_fixture(kind: &str) -> Result<Fixture> {
    // These checks deliberately precede RUNNER_TEMP resolution, directory
    // creation and every native API used by either fixture.
    require_hosted_guards()?;
    let runner = PathBuf::from(std::env::var_os("RUNNER_TEMP").context("RUNNER_TEMP is missing")?);
    let runner = runner.canonicalize()?;
    let runner = ordinary_dos_path(&runner.as_os_str().encode_wide().collect::<Vec<_>>())?;
    let runner_directory = open_absolute_dir(&runner, false)?;
    let value = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ^ ((std::process::id() as u128) << 64);
    let token = format!("{value:032x}");
    let name = format!("desk-switch-{kind}-{}-{token}", std::process::id());
    runner_directory.create_dir(&name)?;
    let directory = runner_directory.open_dir_nofollow(&name)?;
    let path = runner.join(name);
    ensure!(
        native_identity(&directory)?.0 == identity(&directory.dir_metadata()?)?,
        "the fresh hosted fixture changed identity"
    );
    Ok(Fixture {
        path,
        directory,
        token,
    })
}

#[derive(Debug, Eq, PartialEq)]
struct AclSnapshot {
    owner: String,
    control: u16,
    bytes: Vec<u8>,
}

fn acl_snapshot(directory: &Dir, fixture: &Path) -> Result<AclSnapshot> {
    require_test_quarantine_scope(directory, fixture)?;
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `directory` owns a live handle, and `owner`, `dacl` and
    // `descriptor` are live locals that the call fills; the descriptor is
    // allocated by GetSecurityInfo and owned by the LocalAllocation guard,
    // and the owner SID and the DACL point into it.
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
            && !dacl.is_null()
            // SAFETY: `dacl` is the non-null DACL inside the live security
            // descriptor owned by the LocalAllocation guard, so IsValidAcl
            // only inspects a structure that stays alive for the check.
            && unsafe { IsValidAcl(dacl) }.as_bool(),
        "the fixture ACL could not be captured"
    );
    // SAFETY: `dacl` is the non-null, validated ACL inside the live
    // security descriptor owned by the LocalAllocation guard, so reading its
    // header is in bounds and the guard keeps it alive.
    let size = unsafe { (*dacl).AclSize } as usize;
    ensure!(
        (size_of::<ACL>()..=65535).contains(&size),
        "invalid fixture ACL size"
    );
    // SAFETY: `dacl` points to the validated ACL inside the live security
    // descriptor owned by the LocalAllocation guard, and `size` is that
    // ACL's own AclSize, so the slice covers exactly the ACL bytes and
    // stays valid while the guard is alive.
    let bytes = unsafe { std::slice::from_raw_parts(dacl.cast::<u8>(), size) }.to_vec();
    let mut control = 0u16;
    let mut revision = 0;
    // SAFETY: `descriptor` is the live security descriptor owned by the
    // LocalAllocation guard, and `control` and `revision` are live locals
    // that the call writes; the descriptor outlives the call.
    unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) }?;
    ensure!(revision == 1, "unsupported fixture security revision");
    Ok(AclSnapshot {
        owner: sid_string(owner)?,
        control,
        bytes,
    })
}

fn make_permissive_fixture_parent(directory: &Dir, fixture: &Path) -> Result<()> {
    require_test_quarantine_scope(directory, fixture)?;
    require_empty_directory(directory)?;
    let expected = native_identity(directory)?.0;
    let user = process_user_sid()?;
    let exact = reopen_for_security(
        directory,
        FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0 | WRITE_DAC.0,
    )?;
    let owner = owner_sid(&exact)?;
    ensure!(
        native_identity(&exact)?.0 == expected && (owner == user || owner == "S-1-5-32-544"),
        "unowned ACL fixture parent"
    );
    let text = format!("D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)(A;OICI;FA;;;WD)");
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `wide` is a NUL-terminated SDDL string that outlives the
    // call, and `descriptor` is a live local that receives the new
    // security descriptor, which the API allocates with LocalAlloc and
    // this code owns through the LocalAllocation guard.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(wide.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }?;
    let _allocation = LocalAllocation(descriptor.0);
    let mut present = BOOL::default();
    let mut defaulted = BOOL::default();
    let mut dacl = std::ptr::null_mut();
    // SAFETY: `descriptor` is the live security descriptor owned by the
    // LocalAllocation guard, and `present`, `dacl` and `defaulted` are live
    // locals that the call writes; the returned DACL points into that
    // descriptor.
    unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) }?;
    ensure!(present.as_bool() && !dacl.is_null(), "missing fixture DACL");
    require_empty_directory(directory)?;
    // SAFETY: `exact` owns the live handle of the fixture parent directory
    // whose identity was verified above, and `dacl` is the DACL inside the
    // live descriptor owned by the LocalAllocation guard; both stay alive
    // across the call.
    let result = unsafe {
        SetSecurityInfo(
            HANDLE(exact.as_raw_handle()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl.cast_const()),
            None,
        )
    };
    ensure!(
        result.0 == 0 && native_identity(&exact)?.0 == expected,
        "could not initialize fresh fixture parent ACL"
    );
    Ok(())
}

fn write_proof(name: &str, proof: &serde_json::Value) -> Result<()> {
    require_hosted_guards()?;
    let runner = PathBuf::from(std::env::var_os("RUNNER_TEMP").context("RUNNER_TEMP is missing")?)
        .canonicalize()?;
    let runner = ordinary_dos_path(&runner.as_os_str().encode_wide().collect::<Vec<_>>())?;
    let proof_path = PathBuf::from(
        std::env::var_os("DESK_SWITCH_NATIVE_TRASH_PROOF_DIR")
            .context("native Trash proof directory is missing")?,
    );
    let parent = proof_path
        .parent()
        .context("proof directory has no parent")?
        .canonicalize()?;
    let parent = ordinary_dos_path(&parent.as_os_str().encode_wide().collect::<Vec<_>>())?;
    let leaf = proof_path
        .file_name()
        .and_then(OsStr::to_str)
        .context("invalid native proof directory")?;
    ensure!(
        parent == runner
            && leaf.starts_with("desk-switch-")
            && leaf
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
        "native proof directory must be its own direct desk-switch-* child of RUNNER_TEMP"
    );
    let runner_directory = open_absolute_dir(&runner, false)?;
    match runner_directory.create_dir(leaf) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let proof_directory = runner_directory.open_dir_nofollow(leaf)?;
    identity(&proof_directory.dir_metadata()?)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = proof_directory.open_with(name, &options)?;
    file.write_all(&serde_json::to_vec_pretty(proof)?)?;
    file.sync_all()?;
    println!(
        "DESK_SWITCH_NATIVE_TRASH_PROOF {}",
        serde_json::to_string(proof)?
    );
    Ok(())
}

#[test]
#[ignore = "requires an explicitly authorized disposable hosted Windows runner"]
fn hosted_windows_quarantine_acl_fixture() -> Result<()> {
    require_hosted_guards()?;
    let fixture = new_fixture("native-trash-acl")?;
    let proof = super::super::with_hosted_native_trash(&fixture.path, || -> Result<_> {
        fixture.directory.create_dir("permissive-parent")?;
        let parent = fixture.directory.open_dir_nofollow("permissive-parent")?;
        make_permissive_fixture_parent(&parent, &fixture.path)?;
        let before = acl_snapshot(&parent, &fixture.path)?;
        parent.create_dir("quarantine")?;
        let child = parent.open_dir_nofollow("quarantine")?;
        require_test_quarantine_scope(&child, &fixture.path)?;
        let child_identity = native_identity(&child)?.0;
        ensure!(
            verify_private_directory(&child).is_err(),
            "permissive inheritance was not observed"
        );
        super::super::protect_new_private_dir(&child)?;
        verify_private_directory(&child)?;
        let after = acl_snapshot(&parent, &fixture.path)?;
        ensure!(
            before == after,
            "protecting the new child changed its parent ACL"
        );
        ensure!(
            native_identity(&child)?.0 == child_identity,
            "the child changed identity"
        );
        Ok(serde_json::json!({
            "schema": 1, "kind": "windows_quarantine_acl", "status": "passed",
            "fixture": fixture.path, "parent_acl_unchanged": true,
            "parent_acl_sha256_before": format!("{:x}", Sha256::digest(&before.bytes)),
            "parent_acl_sha256_after": format!("{:x}", Sha256::digest(&after.bytes)),
            "child_private": true, "child_acl_protected": true,
            "child_identity": child_identity,
        }))
    })??;
    write_proof("acl.json", &proof)
}

#[test]
#[ignore = "requires an explicitly authorized disposable hosted Windows runner"]
fn hosted_windows_recycle_item_fixture() -> Result<()> {
    require_hosted_guards()?;
    let fixture = new_fixture("native-trash-recycle")?;
    let proof = super::super::with_hosted_native_trash(&fixture.path, || -> Result<_> {
        fixture.directory.create_dir("quarantine")?;
        let quarantine = fixture.directory.open_dir_nofollow("quarantine")?;
        require_test_quarantine_scope(&quarantine, &fixture.path)?;
        super::super::protect_new_private_dir(&quarantine)?;
        let bytes = b"DeskSwitch hosted-only recoverable recycling fixture\r\n\0\xff";
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let mut source = fixture.directory.open_with("original.bin", &options)?;
        source.write_all(bytes)?;
        source.sync_all()?;
        let expected = identity(&source.metadata()?)?;
        drop(source);
        let original = fixture.path.join("original.bin");
        fixture
            .directory
            .rename("original.bin", &quarantine, PAYLOAD)?;
        ensure!(
            identity(&quarantine.symlink_metadata(PAYLOAD)?)? == expected,
            "the fixture detach changed identity"
        );
        let anchor = volume_anchor(&handle_path(&quarantine)?, expected.0)?;
        let bin_existed_before = existing_recycle_parent(&anchor)?.is_some();
        drop(anchor);
        let plan = super::super::prepare(&quarantine, &original, expected, &fixture.token)?;
        let receipt = super::super::commit(&quarantine, &plan)?;
        ensure_payload_absent(&quarantine)?;
        let bin_path = receipt
            .item
            .parent()
            .context("the receipt has no bin parent")?;
        let bin_pins = pin_directory_path(bin_path)?;
        let bin = open_absolute_dir(bin_path, false)?;
        ensure!(
            identity(&bin.dir_metadata()?)? == bin_pins.identity(),
            "the receipt parent changed"
        );
        let mut read_options = OpenOptions::new();
        read_options.read(true).follow(FollowSymlinks::No);
        let mut recycled = bin.open_with(
            receipt
                .item
                .file_name()
                .context("the receipt has no item name")?,
            &read_options,
        )?;
        ensure!(
            identity(&recycled.metadata()?)? == expected,
            "the actual receipt file identity differs"
        );
        let mut actual = Vec::new();
        recycled.read_to_end(&mut actual)?;
        ensure!(
            actual.as_slice() == &bytes[..],
            "the actual recycled fixture bytes differ"
        );
        ensure!(
            identity(&recycled.metadata()?)? == expected,
            "the receipt changed while reading bytes"
        );
        let recovered = super::super::inspect(&quarantine, &plan)?;
        ensure!(
            matches!(recovered, TrashStatus::Committed(ref found) if found == &receipt),
            "the durable plan did not recover the exact native recycling receipt"
        );
        Ok(serde_json::json!({
            "schema": 1, "kind": "windows_recycle_item", "status": "passed",
            "fixture": fixture.path, "source_identity": expected,
            "source_absent": true, "recycled_item": receipt.item,
            "recycled_identity": receipt.item_identity,
            "byte_count": bytes.len(), "bytes_verified": true,
            "expected_sha256": format!("{:x}", Sha256::digest(bytes)),
            "recycled_sha256": format!("{:x}", Sha256::digest(&actual)),
            "volume_anchor": plan.target,
            "volume_anchor_identity": plan.target_parent_identity,
            "recovery_inspect": "Committed", "bin_existed_before": bin_existed_before,
            "native_bin_bootstrap_observed": !bin_existed_before,
        }))
    })??;
    // The recycled item is deliberately retained. There is no purge,
    // empty-bin operation or source cleanup in this fixture.
    write_proof("recycle.json", &proof)
}
