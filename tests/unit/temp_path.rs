//! Temporary paths for tests, which run in parallel in one process.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// A path in the system's temporary folder that no other call returns, so tests that share a
/// helper cannot delete each other's files. Nothing exists there yet.
pub(super) fn unique_temp_path(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("heaven-{label}-{}-{n}", std::process::id()));
    // Left by an earlier run whose process had the same id.
    let _ = std::fs::remove_dir_all(&path);
    path
}

#[test]
fn the_same_label_never_gives_the_same_path_twice() {
    assert_ne!(unique_temp_path("same"), unique_temp_path("same"));
}
