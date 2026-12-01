//! Isolated file transfer fixtures shared by storage-layer tests.
use super::{TEMP, export::Export, integrity::digest, receive::Receive};
use crate::group::file_transfer::protocol::{CHUNK, Kind};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) struct Fixture(pub(super) PathBuf);
impl Fixture {
    pub(super) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "desk-switch-transfer-storage-{}-{}",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    pub(super) fn prepare(&self, paths: &[PathBuf]) -> Export {
        fs::create_dir_all(self.path("state")).unwrap();
        Export::prepare(
            &self.path("state"),
            "0123456789abcdef0123456789abcdef",
            paths,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn copy(export: &Export, receive: &mut Receive) {
    for (index, entry) in export.manifest.entries.iter().enumerate() {
        if let Kind::File { size, .. } = entry.kind {
            let mut offset = receive.position(index as u32).unwrap().0;
            while offset < size {
                let bytes = export.read(index as u32, offset, CHUNK).unwrap();
                offset = receive
                    .write(index as u32, offset, &bytes, &digest(&bytes))
                    .unwrap();
            }
        }
    }
}
