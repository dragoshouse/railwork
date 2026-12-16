//! Read-only embedded filesystem, packing policy, and WASI hooks.
pub mod policy;
#[cfg(feature = "embedded")]
pub mod vfs;
#[cfg(all(feature = "embedded", target_arch = "wasm32"))]
mod wasi_fs;

use std::sync::atomic::{AtomicBool, Ordering};
static SNAPSHOTTING: AtomicBool = AtomicBool::new(false);

#[inline]
pub fn set_in_wizer_init(active: bool) {
    SNAPSHOTTING.store(active, Ordering::Relaxed);
}

#[inline]
pub fn in_wizer_init() -> bool {
    SNAPSHOTTING.load(Ordering::Relaxed)
}
