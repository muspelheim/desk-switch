mod receipts;
mod recovery;
mod validation;

use super::SourceMoveBinding;
use crate::group::file_transfer::{
    protocol::{MAX_TOTAL, Manifest},
    storage::{TEMP, integrity::NO_CANCEL, source::SourceSelection},
};
use std::{fs, path::PathBuf, sync::atomic::Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        for _ in 0..128 {
            let path = std::env::temp_dir().join(format!(
                "desk-switch-source-move-test-{}-{}",
                std::process::id(),
                TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                    }
                    return Self(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("Could not create isolated source Move fixture: {error}"),
            }
        }
        panic!("Could not reserve isolated source Move fixture")
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn prepare(&self, names: &[&str]) -> (SourceSelection, Manifest, SourceMoveBinding) {
        let paths = names.iter().map(|name| self.path(name)).collect::<Vec<_>>();
        let selection = SourceSelection::capture(&paths, &NO_CANCEL).unwrap();
        let export = selection
            .prepare(
                &self.path("state"),
                &"44".repeat(16),
                MAX_TOTAL,
                &NO_CANCEL,
                |_| {},
            )
            .unwrap();
        let manifest = export.manifest.clone();
        let binding = SourceMoveBinding {
            workspace: "fixture-workspace".into(),
            peer: "11".repeat(32),
            offer: "22".repeat(16),
            paste: "33".repeat(16),
            export: manifest.id.clone(),
            manifest_digest: manifest.digest().unwrap(),
            cut_grant: "55".repeat(16),
            cut_roots: selection.cut_root_digest().unwrap(),
        };
        (selection, manifest, binding)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Only the unique directory just reserved by this fixture is
        // removed. Production code never recursively removes sources.
        let _ = fs::remove_dir_all(&self.0);
    }
}
