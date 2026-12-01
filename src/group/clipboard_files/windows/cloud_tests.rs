//! Native Cloud Files coverage runs only on an explicitly opted-in disposable
//! GitHub-hosted Windows runner. The consumer is a separate test process because
//! production blocks its own implicit placeholder hydration.

#[path = "cloud_tests/actor.rs"]
mod actor;
#[path = "cloud_tests/fixture.rs"]
mod fixture;
#[path = "cloud_tests/provider.rs"]
mod provider;
#[path = "cloud_tests/scenarios.rs"]
mod scenarios;

use self::fixture::{Fixture, check_bound, require_isolated_ci};
use self::scenarios::{run_held_read, run_move, run_native_range_cancel, run_tiny_read_delete};
use crate::group::clipboard_files::windows::cloud::REPARSE;
use crate::group::clipboard_files::windows::cloud::paths::inside;
use anyhow::{Context, Result, ensure};
use std::fs::{self};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, PathBuf};

fn write_proof(fixture: &Fixture) -> Result<()> {
    let requested = std::env::var_os("DESK_SWITCH_NATIVE_FILE_PASTE_PROOF")
        .map(PathBuf::from)
        .unwrap_or_else(|| fixture.root.join("windows-file-paste-proof.json"));
    let workspace = std::env::current_dir()?.canonicalize()?;
    let path = if requested.is_absolute() {
        requested
    } else {
        workspace.join(requested)
    };
    let target = workspace.join("target");
    let mut allowed_roots = vec![fixture.root.clone()];
    if target.try_exists()? {
        allowed_roots.push(target.canonicalize()?);
    }
    if let Some(proof_root) = std::env::var_os("DESK_SWITCH_NATIVE_TRASH_PROOF_DIR") {
        let proof_root = PathBuf::from(proof_root).canonicalize()?;
        let runner_temp = PathBuf::from(
            std::env::var_os("RUNNER_TEMP").context("Missing hosted runner temporary directory")?,
        )
        .canonicalize()?;
        let metadata = fs::symlink_metadata(&proof_root)?;
        ensure!(
            proof_root.parent() == Some(runner_temp.as_path())
                && proof_root.file_name().is_some_and(|name| {
                    let name = name.to_string_lossy();
                    name.starts_with("desk-switch-native-proof-")
                        && name
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                })
                && metadata.is_dir()
                && metadata.file_attributes() & REPARSE == 0,
            "The native launcher proof directory is not an owned hosted-runner fixture"
        );
        allowed_roots.push(proof_root);
    }
    ensure!(
        path.components()
            .all(|part| !matches!(part, Component::ParentDir | Component::CurDir))
            && allowed_roots.iter().any(|root| inside(&path, root)),
        "The proof output must stay in the fixture, workspace target, or guarded launcher proof directory"
    );
    let allowed = allowed_roots
        .iter()
        .find(|root| inside(&path, root))
        .context("Missing allowed proof directory")?;
    let parent = path.parent().context("Missing proof output directory")?;
    let mut existing = parent;
    while !existing.try_exists()? {
        existing = existing.parent().context("Missing proof output ancestor")?;
    }
    ensure!(
        inside(&existing.canonicalize()?, allowed),
        "The proof output parent was redirected"
    );
    fs::create_dir_all(parent)?;
    let path = parent
        .canonicalize()?
        .join(path.file_name().context("Missing proof output file name")?);
    check_bound(allowed, &path)?;
    let coverage = serde_json::json!({
        "metadata_zero_demand": true,
        "real_read": true,
        "retired_handle": true,
        "newer_copy_preserved": true,
        "rename_move": true,
        "copy_delete_move": true,
        "provider_removed_target_read": true,
        "cancel_retains_original": true,
        "source_cleanup_verified": true,
        "native_consumer_cancel_releases_work": true,
        "zero_and_eof_zero_demand": true,
        "tiny_read_missing_destination_retains_original": true
    });
    let proof = serde_json::json!({
        "schema_version": 1,
        "platform": "windows",
        "backend": "Cloud Files",
        "passed": true,
        "fixture": fixture.root,
        "test": "group::clipboard_files::windows::cloud::native_tests::isolated_ci_cloud_file_paste_roundtrip",
        "coverage": coverage,
        "copy_delete_destination_capture": "Explicit PID-bound test capability for the CLI actor's canonical fixture folder; Explorer automatic destination capture is not exercised by this harness.",
        "tiny_read_case_detail": "The actual native cache Delete may be denied or complete, but a missing real destination must produce Failed and no MoveCommitted receipt; captured source originals remain unchanged.",
        "copy_and_cancel_originals_retained_and_rehashed": true,
        "move_originals_rehashed_before_recycle": true,
        "source_cleanup_verified": true,
        "source_cleanup_detail": "After real full-batch NativeResult::MoveCommitted and standalone destination re-reads, the test invokes SourceSelection::finalize_move with its demand-prepared bound manifest under the guarded hosted-native Trash context; it requires Moved, absent originals, and existing native Recycle Bin receipt items."
    });
    fs::write(&path, serde_json::to_vec_pretty(&proof)?)?;
    fixture.log(&format!("Wrote native proof: {}", path.display()))?;
    Ok(())
}

#[test]
#[ignore = "Requires explicitly opted-in disposable GitHub-hosted Windows CI"]
fn isolated_ci_cloud_file_paste_roundtrip() -> Result<()> {
    // Keep this first: no API, filesystem, owner-window, provider, or child
    // setup may happen before all three independent CI markers are checked.
    require_isolated_ci();
    let mut fixture = Fixture::create()?;
    run_held_read(&mut fixture, false)?;
    run_held_read(&mut fixture, true)?;
    run_native_range_cancel(&mut fixture)?;
    run_tiny_read_delete(&mut fixture)?;
    run_move(&mut fixture, true)?;
    run_move(&mut fixture, false)?;
    fixture.clean()?;
    write_proof(&fixture)?;
    fixture.log("All isolated native Cloud Files assertions passed")?;
    Ok(())
}

#[test]
#[ignore = "Child actor used only by the isolated Cloud Files roundtrip"]
fn isolated_ci_cloud_file_consumer() -> Result<()> {
    actor::consume()
}
