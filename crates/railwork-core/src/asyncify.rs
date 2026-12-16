//! In-binary Asyncify runtime for CRuby `wasm32-wasip1` `setjmp`/`longjmp` and fibers.
//!
//! CRuby's `wasm32-wasip1` static archive (`libruby-static.a`) already embeds
//! `wasm/runtime.c` (`rb_wasm_rt_start`), `wasm/setjmp.c`, `wasm/fiber.c`, and
//! `wasm/machine.c`. Those C translation units import `asyncify::start_unwind`,
//! `asyncify::stop_unwind`, `asyncify::start_rewind`, and `asyncify::stop_rewind`.
//!
//! When `railwork_core.wasm` is post-processed with:
//!   `wasm-opt --asyncify --pass-arg=asyncify-ignore-imports ...`
//! Binaryen lowers those four `asyncify::*` intrinsics into internal Wasm
//! globals and control-flow branches inside the module itself, eliminating all
//! `asyncify::*` host imports so `wizer`, `wasmtime`, and `workerd` see zero
//! asyncify imports.
//!
//! Every entry into CRuby that may raise an exception, scan the C stack, or
//! switch fibers MUST execute inside [`run_with_asyncify`] so `rb_wasm_rt_start`
//! drives the unwind/rewind loop to completion.

use std::ffi::{c_char, c_int};
#[cfg(target_arch = "wasm32")]
use std::ffi::c_void;
use std::ptr;

/// Flag set during `wizer.initialize` so WASI/host shims avoid JS-only imports
/// and non-deterministic snapshot entropy.
static mut IN_WIZER_INIT: bool = false;

/// Set whether execution is currently inside `wizer.initialize`.
#[inline]
pub fn set_in_wizer_init(active: bool) {
    unsafe {
        IN_WIZER_INIT = active;
    }
}

/// Returns `true` when executing inside `wizer.initialize`.
#[inline]
pub fn in_wizer_init() -> bool {
    unsafe { IN_WIZER_INIT }
}

/// Default scratch buffer size (24 KiB) matching CRuby's `WASM_SETJMP_STACK_BUFFER_SIZE`.
pub const ASYNCIFY_SCRATCH_BYTES: usize = 24 * 1024;

#[repr(C)]
pub struct AsyncifyScratchBuf {
    pub top: *mut u8,
    pub end: *mut u8,
    pub buffer: [u8; ASYNCIFY_SCRATCH_BYTES],
}

static mut SCRATCH_BUF: AsyncifyScratchBuf = AsyncifyScratchBuf {
    top: ptr::null_mut(),
    end: ptr::null_mut(),
    buffer: [0u8; ASYNCIFY_SCRATCH_BYTES],
};

/// Initialize the linear-memory Asyncify scratch buffer.
pub fn init_scratch_buffer() {
    unsafe {
        let base = ptr::addr_of_mut!(SCRATCH_BUF.buffer).cast::<u8>();
        SCRATCH_BUF.top = base;
        SCRATCH_BUF.end = base.add(ASYNCIFY_SCRATCH_BYTES);
    }
}

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "asyncify")]
extern "C" {
    #[allow(dead_code)]
    fn start_unwind(buf: *mut c_void);
    #[allow(dead_code)]
    fn stop_unwind();
    #[allow(dead_code)]
    fn start_rewind(buf: *mut c_void);
    #[allow(dead_code)]
    fn stop_rewind();
}

#[cfg(target_arch = "wasm32")]
extern "C" {
    /// CRuby's top-level Asyncify unwind/rewind loop (`wasm/runtime.c`).
    pub fn rb_wasm_rt_start(
        main_fn: extern "C" fn(c_int, *mut *mut c_char) -> c_int,
        argc: c_int,
        argv: *mut *mut c_char,
    ) -> c_int;

    pub fn rb_wasm_handle_jmp_unwind() -> *mut c_void;
    pub fn rb_wasm_handle_scan_unwind() -> *mut c_void;
    pub fn rb_wasm_handle_fiber_unwind(
        new_fiber_entry: *mut *mut c_void,
        arg0: *mut *mut c_void,
        arg1: *mut *mut c_void,
        is_new_fiber_started: *mut bool,
    ) -> *mut c_void;
    pub fn rb_wasm_stack_get_base() -> *mut c_void;
    pub fn rb_wasm_get_stack_pointer() -> *mut c_void;
    pub static mut rb_asyncify_unwind_buf: *mut c_void;
}

/// Returns `true` when CRuby is currently unwinding the Wasm stack for a
/// `setjmp`, `longjmp`, GC stack scan, or Fiber context switch.
///
/// Rust callers in `lib.rs` / `ext::*` can check this on return from a CRuby
/// call that might unwind; during unwind, `rb_wasm_rt_start` will immediately
/// rewind back into the caller.
#[inline]
pub fn is_unwinding() -> bool {
    #[cfg(target_arch = "wasm32")]
    unsafe {
        !(*ptr::addr_of!(rb_asyncify_unwind_buf)).is_null()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}

/// Execute `entry` inside CRuby's Asyncify runtime loop (`rb_wasm_rt_start`).
///
/// On `wasm32`, any `setjmp`/`longjmp` (Ruby `raise`/`rescue`, `throw`/`catch`,
/// `LoadError` during `require`, or `GC.compact` stack scanning) unwinds back to
/// `rb_wasm_rt_start`, which stops the unwind and rewinds directly to the
/// target `jmp_buf` or resumes the fiber.
#[inline]
pub fn run_with_asyncify(entry: extern "C" fn(c_int, *mut *mut c_char) -> c_int) -> c_int {
    init_scratch_buffer();
    #[cfg(target_arch = "wasm32")]
    unsafe {
        rb_wasm_rt_start(entry, 0, ptr::null_mut())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        entry(0, ptr::null_mut())
    }
}

/// Keep CRuby's Asyncify runtime symbols referenced so LTO preserves them.
#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
pub fn keepalive_symbols() {
    let _ = rb_wasm_handle_jmp_unwind as *const ();
    let _ = rb_wasm_handle_scan_unwind as *const ();
    let _ = rb_wasm_handle_fiber_unwind as *const ();
    let _ = rb_wasm_stack_get_base as *const ();
    let _ = rb_wasm_get_stack_pointer as *const ();
    let _ = ptr::addr_of!(rb_asyncify_unwind_buf);
    let _ = start_unwind as *const ();
    let _ = stop_unwind as *const ();
    let _ = start_rewind as *const ();
    let _ = stop_rewind as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn sample_entry(_argc: c_int, _argv: *mut *mut c_char) -> c_int {
        42
    }

    #[test]
    fn scratch_buffer_initializes_bounds() {
        init_scratch_buffer();
        unsafe {
            let top = SCRATCH_BUF.top as usize;
            let end = SCRATCH_BUF.end as usize;
            assert!(top != 0);
            assert_eq!(end - top, ASYNCIFY_SCRATCH_BYTES);
        }
    }

    #[test]
    fn run_with_asyncify_returns_entry_code() {
        assert_eq!(run_with_asyncify(sample_entry), 42);
        assert!(!is_unwinding());
    }

    #[test]
    fn wizer_init_flag_toggles() {
        set_in_wizer_init(true);
        assert!(in_wizer_init());
        set_in_wizer_init(false);
        assert!(!in_wizer_init());
    }
}
