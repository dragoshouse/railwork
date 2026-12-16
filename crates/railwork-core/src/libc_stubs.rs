//! Minimal POSIX libc stubs for the `wasm32-wasip1` link.
//!
//! The ruby.wasm `libruby-static.a` is built against the full wasi-libc
//! sysroot, while Rust's bundled `wasm32-wasip1` libc is a trimmed subset
//! used by `std`. A handful of symbols that CRuby references
//! (`mmap`, `munmap`, `getpid`, `getrusage`) are not present in Rust's
//! libc archive, so the final link fails without definitions for them.
//!
//! These stubs provide single-threaded, isolate-appropriate semantics:
//!  - `mmap`/`munmap`: anonymous mappings backed by the Rust allocator
//!    (CRuby's shape tree and fiber stacks require a working mmap).
//!  - `getpid` returns `1` (the isolate is the only process).
//!  - `getrusage` fails: GC resource accounting degrades gracefully.
//!
//! Everything else (stdio, clock, random, sockets via WASI preview1)
//! resolves against Rust's bundled wasi-libc.

#![cfg(target_arch = "wasm32")]

use std::ffi::{c_int, c_void};

/// `void *mmap(void *addr, size_t length, int prot, int flags, int fd, off_t offset)`
///
/// Anonymous mappings (fd == -1) are backed by the Rust global allocator:
/// CRuby's `Init_default_shapes` requires a working mmap for its shape
/// tree (`HAVE_MMAP` is defined in the ruby.wasm build), and returning
/// `MAP_FAILED` there aborts interpreter initialization. The allocation
/// is 64-byte aligned with the total layout size stored in the first
/// word so `munmap` can release it. File-backed mappings fail with
/// `MAP_FAILED` (the VFS is served through `read` instead).
#[no_mangle]
pub extern "C" fn mmap(
    _addr: *mut c_void,
    length: usize,
    _prot: c_int,
    _flags: c_int,
    fd: c_int,
    _offset: i64,
) -> *mut c_void {
    if fd != -1 || length == 0 || length > 8 * 1024 * 1024 {
        return (-1isize) as *mut c_void;
    }
    use std::alloc::Layout;
    const ALIGN: usize = 64;
    let total = match length.checked_add(ALIGN + 8) {
        Some(t) => t,
        None => return (-1isize) as *mut c_void,
    };
    let layout = match Layout::from_size_align(total, ALIGN) {
        Ok(l) => l,
        Err(_) => return (-1isize) as *mut c_void,
    };
    let base = unsafe { std::alloc::alloc_zeroed(layout) };
    if base.is_null() {
        return (-1isize) as *mut c_void;
    }
    // Store the total allocation size at the start of the block; the
    // returned pointer is the first ALIGN-aligned address after it.
    let ret = unsafe { base.add(ALIGN) };
    unsafe { base.cast::<usize>().write(total) };
    ret as *mut c_void
}

/// `int munmap(void *addr, size_t length)`
#[no_mangle]
pub extern "C" fn munmap(addr: *mut c_void, _length: usize) -> c_int {
    if addr.is_null() {
        return -1;
    }
    use std::alloc::Layout;
    const ALIGN: usize = 64;
    let base = (addr as usize) & !(ALIGN - 1);
    let total = unsafe { (base as *const usize).read() };
    if total == 0 {
        return -1;
    }
    if let Ok(layout) = Layout::from_size_align(total, ALIGN) {
        unsafe { std::alloc::dealloc(base as *mut u8, layout) };
        return 0;
    }
    -1
}

/// `pid_t getpid(void)` — the isolate is the only process; report pid 1.
#[no_mangle]
pub extern "C" fn getpid() -> c_int {
    1
}

/// `int getrusage(int who, struct rusage *usage)`
#[no_mangle]
pub extern "C" fn getrusage(_who: c_int, _usage: *mut c_void) -> c_int {
    -1
}

/// `clock_t times(struct tms *buf)` — process times are unavailable.
/// wasi-libc `clock_t` is 64-bit, matching CRuby's reference signature.
#[no_mangle]
pub extern "C" fn times(_buf: *mut c_void) -> i64 {
    -1
}

/// `clock_t clock(void)` — report zero CPU time.
#[no_mangle]
pub extern "C" fn clock() -> i64 {
    0
}

/// `sighandler_t signal(int signum, sighandler_t handler)` — signals are
/// not delivered inside an isolate; echo the requested handler back.
#[no_mangle]
pub extern "C" fn signal(_signum: c_int, handler: usize) -> usize {
    handler
}

/// `int raise(int sig)` — signal delivery is unsupported in an isolate.
#[no_mangle]
pub extern "C" fn raise(_sig: c_int) -> c_int {
    -1
}

/// wasi-libc `SIG_IGN` handler. CRuby's `signal.o` references this symbol
/// with function type, so it is defined as a (never-called) function whose
/// address serves as the ignore-handler value.
#[no_mangle]
pub extern "C" fn __SIG_IGN() -> usize {
    1
}

/// wasi-libc `SIG_ERR` handler (see `__SIG_IGN` above).
#[no_mangle]
pub extern "C" fn __SIG_ERR() -> usize {
    (-1isize) as usize
}
