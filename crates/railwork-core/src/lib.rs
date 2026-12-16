//! Railwork core: statically linked CRuby 3.3 on `wasm32-wasip1`.
//!
//! C-ABI exports consumed by the WinterCG JSPI host (`packages/host-wintercg`):
//!  - `railwork_alloc(len) -> *mut u8`
//!  - `railwork_dealloc(ptr, len)`
//!  - `railwork_dispatch(ptr, len) -> u64` (`(response_ptr << 32) | response_len`)
//!  - `railwork_bootstrap()` — explicit boot for non-Wizer hosts
//!  - `wizer.initialize` / `wizer-initialize` — build-time snapshot hooks

pub mod asyncify;
pub mod abi_generated;
pub mod binary_abi;
pub mod ext;
#[cfg(all(target_arch = "wasm32", feature = "host-stubs"))]
mod host_stubs;
#[cfg(target_arch = "wasm32")]
mod libc_stubs;
pub mod ruby_ffi;
pub mod vfs;
#[cfg(target_arch = "wasm32")]
mod wasi_fs;

use binary_abi::{RequestFrame, ResponseFrame};
use ruby_ffi::Value;
use std::alloc::Layout;
use std::ffi::{c_char, c_int};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

// ---------------------------------------------------------------------------
// Linear memory allocation & packed (ptr << 32) | len helpers
// ---------------------------------------------------------------------------

pub(crate) fn alloc_bytes(len: usize) -> *mut u8 {
    if len == 0 {
        return ptr::NonNull::dangling().as_ptr();
    }
    let layout = match Layout::array::<u8>(len) {
        Ok(l) => l,
        Err(_) => return ptr::null_mut(),
    };
    let raw = unsafe { std::alloc::alloc(layout) };
    if raw.is_null() {
        return ptr::null_mut();
    }
    raw
}

pub(crate) fn dealloc_bytes(ptr_in: *mut u8, len: usize) {
    if ptr_in.is_null() || len == 0 {
        return;
    }
    let layout = match Layout::array::<u8>(len) {
        Ok(l) => l,
        Err(_) => return,
    };
    unsafe { std::alloc::dealloc(ptr_in, layout) };
}

/// Allocate linear memory, copy `bytes` in, and return `(ptr << 32) | len`.
pub(crate) fn pack_bytes(bytes: &[u8]) -> u64 {
    let ptr_out = alloc_bytes(bytes.len());
    if ptr_out.is_null() && !bytes.is_empty() {
        return 0;
    }
    if !bytes.is_empty() {
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), ptr_out, bytes.len());
        }
    }
    ((ptr_out as u64) << 32) | (bytes.len() as u64)
}

/// Read bytes from a host-allocated packed `(ptr << 32) | len` return value and
/// immediately release the linear-memory buffer. `0` means `None`.
pub(crate) fn unpack_and_free(packed: u64) -> Option<Vec<u8>> {
    if packed == 0 {
        return None;
    }
    let ptr_in = (packed >> 32) as usize as *mut u8;
    let len = (packed & 0xffff_ffff) as usize;
    if len == 0 {
        return Some(Vec::new());
    }
    if ptr_in.is_null() {
        return None;
    }
    let out = unsafe { std::slice::from_raw_parts(ptr_in, len) }.to_vec();
    dealloc_bytes(ptr_in, len);
    Some(out)
}

#[no_mangle]
pub extern "C" fn railwork_alloc(len: usize) -> *mut u8 {
    alloc_bytes(len)
}

#[no_mangle]
pub extern "C" fn railwork_dealloc(ptr_in: *mut u8, len: usize) {
    dealloc_bytes(ptr_in, len)
}

// ---------------------------------------------------------------------------
// Lifecycle (Asyncify-safe: plain bool guards outside rb_wasm_rt_start)
// ---------------------------------------------------------------------------

static mut CTORS_RAN: bool = false;
static mut BOOTSTRAPPED: bool = false;
static mut APP_STARTED: bool = false;
static mut PRELOADED_RACK: bool = false;

fn run_ctors_once() {
    unsafe {
        if CTORS_RAN {
            return;
        }
        CTORS_RAN = true;
        #[cfg(target_arch = "wasm32")]
        {
            extern "C" {
                fn __wasm_call_ctors();
            }
            __wasm_call_ctors();
        }
    }
}

extern "C" fn bootstrap_entry(_argc: c_int, _argv: *mut *mut c_char) -> c_int {
    ruby_ffi::init_ruby();
    configure_load_paths();
    ext::register_all();
    ext::install_fallback_rack_bridge();
    load_gem_bridge_from_vfs();
    if asyncify::in_wizer_init() && vfs::file_exists("/app/config/railwork.preload.rb") {
        let ready = ruby_ffi::eval_protect(
            "path = '/app/config/railwork.preload.rb'; eval(Railwork::RackBridge.read_app_file(path), TOPLEVEL_BINDING, path, 1); Railwork::RackBridge.app ? true : false"
        ).expect("railwork: snapshot preload failed");
        // Only an application that explicitly registers a ready Rack app in the
        // optional preload can skip config.ru. Other apps get a normal runtime boot.
        unsafe { PRELOADED_RACK = ready == ruby_ffi::QTRUE; }
    }
    ruby_ffi::gc_compact();
    0
}

/// Boot the interpreter, extensions, stdlib shims and gem bridge.
/// inside CRuby's Asyncify runtime loop. Idempotent after Wizer snapshot restore.
pub fn bootstrap() {
    unsafe {
        if BOOTSTRAPPED {
            return;
        }
        BOOTSTRAPPED = true;
    }
    run_ctors_once();
    let _ = asyncify::run_with_asyncify(bootstrap_entry);
}

fn configure_load_paths() {
    let mut paths: Vec<String> = vec![
        "/stdlib".to_string(),
        "/stdlib/3.3.0".to_string(),
        "/stdlib/3.3.0/wasm32-wasi".to_string(),
        "/gems/railwork/lib".to_string(),
    ];
    for entry in vfs::entries("/gems") {
        if entry == "railwork" {
            continue;
        }
        let lib_path = format!("/gems/{}/lib", entry);
        if vfs::dir_exists(&lib_path) {
            paths.push(lib_path);
        }
    }
    if vfs::dir_exists("/app/lib") {
        paths.push("/app/lib".to_string());
    }
    if vfs::dir_exists("/app") {
        paths.push("/app".to_string());
    }
    for p in paths.into_iter().rev() {
        let escaped = p.replace('\\', "\\\\").replace('"', "\\\"");
        let code = format!(r#"$LOAD_PATH.unshift("{0}") unless $LOAD_PATH.include?("{0}")"#, escaped);
        let _ = ruby_ffi::eval_protect(&code);
    }
}

fn load_gem_bridge_from_vfs() {
    let _ = ruby_ffi::eval_protect(
        r##"
begin
  require "railwork"
rescue Exception => e
  $stderr.puts("railwork gem boot error: #{e.class}: #{e.message}")
end
"##,
    );
}

fn load_app_config_from_vfs() {
    if !vfs::file_exists("/app/config.ru") {
        return;
    }
    let _ = ruby_ffi::eval_protect(
        r##"
begin
  Railwork::RackBridge.load_config_ru('/app/config.ru')
rescue Exception => e
  msg = "#{e.class}: #{e.message} (#{Array(e.backtrace).first(5).join(' | ')})"
  Railwork::RackBridge.boot_error = msg
  $stderr.puts("railwork: config.ru boot failed: #{msg}")
end
"##,
    );
}

#[cfg(target_arch = "wasm32")]
#[export_name = "wizer.initialize"]
pub extern "C" fn wizer_initialize() {
    asyncify::set_in_wizer_init(true);
    bootstrap();
    asyncify::set_in_wizer_init(false);
}

#[cfg(target_arch = "wasm32")]
#[export_name = "wizer-initialize"]
pub extern "C" fn wizer_initialize_hyphen() {
    asyncify::set_in_wizer_init(true);
    bootstrap();
    asyncify::set_in_wizer_init(false);
}

extern "C" fn app_start_entry(_argc: c_int, _argv: *mut *mut c_char) -> c_int {
    load_app_config_from_vfs();
    0
}

fn start_app() {
    bootstrap();
    // Restore a ready, explicitly opted-in Rack app or boot config.ru after
    // installing runtime ENV. String bindings are never present during Wizer.
    unsafe {
        if APP_STARTED {
            return;
        }
        APP_STARTED = true;
        if PRELOADED_RACK {
            return;
        }
    }
    let _ = asyncify::run_with_asyncify(app_start_entry);
}

#[no_mangle]
pub extern "C" fn railwork_bootstrap() {
    if let Some(_guard) = DispatchGuard::enter() {
        start_app();
    }
}

/// Import NUL-terminated key/value pairs into the WASI libc environment.
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn railwork_set_env(p: *const u8, len: usize) -> c_int {
    let Some(_guard) = DispatchGuard::enter() else { return 1; };
    if unsafe { APP_STARTED } || asyncify::in_wizer_init() { return 1; }
    if len == 0 { return 0; }
    if p.is_null() { return 1; }
    let data = unsafe { std::slice::from_raw_parts(p, len) };
    let fields: Vec<_> = data.split_inclusive(|&b| b == 0).collect();
    if fields.len() % 2 != 0 || fields.chunks_exact(2).any(|pair| {
        pair[0].len() < 2 || pair[0].contains(&b'=') || pair[1].last() != Some(&0)
    }) {
        return 1;
    }
    extern "C" {
        fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    }
    run_ctors_once();
    for pair in fields.chunks_exact(2) {
        if unsafe { setenv(pair[0].as_ptr().cast(), pair[1].as_ptr().cast(), 1) } != 0 {
            return 1;
        }
    }
    0
}

// ---------------------------------------------------------------------------
// Request dispatch (executed inside Asyncify loop)
// ---------------------------------------------------------------------------

static DISPATCH_BUSY: AtomicBool = AtomicBool::new(false);

struct DispatchGuard;

impl DispatchGuard {
    fn enter() -> Option<Self> {
        DISPATCH_BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok().map(|_| Self)
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        DISPATCH_BUSY.store(false, Ordering::Release);
    }
}

enum Dispatch {
    Http(RequestFrame),
    Queue(Vec<u8>),
}

static mut ACTIVE_REQ: Option<Dispatch> = None;
static mut ACTIVE_RESP: Option<u64> = None;

extern "C" fn dispatch_entry(_argc: c_int, _argv: *mut *mut c_char) -> c_int {
    let req = unsafe { (*ptr::addr_of!(ACTIVE_REQ)).as_ref() };
    let packed = match req {
        Some(Dispatch::Queue(payload)) => pack_response(&dispatch_queue_to_ruby(payload)),
        Some(Dispatch::Http(r)) => match dispatch_to_ruby(r) {
            Ok(resp) => pack_response(&resp),
            Err(message) => pack_response(&ResponseFrame::plain_text(500, &message)),
        },
        None => pack_response(&ResponseFrame::plain_text(500, "railwork: missing request")),
    };
    unsafe {
        ACTIVE_RESP = Some(packed);
    }
    0
}

fn pack_response(resp: &ResponseFrame) -> u64 {
    let encoded = match binary_abi::encode_response(resp) {
        Ok(bytes) => bytes,
        Err(_) => {
            let fallback = ResponseFrame {
                status: 500,
                headers: vec![("content-type".into(), "text/plain".into())],
                body: b"railwork: failed to encode response".to_vec(),
            };
            match binary_abi::encode_response(&fallback) {
                Ok(bytes) => bytes,
                Err(_) => return 0,
            }
        }
    };
    pack_bytes(&encoded)
}

#[no_mangle]
pub extern "C" fn railwork_dispatch(ptr_in: *const u8, len: usize) -> u64 {
    run_dispatch(ptr_in, len, false)
}

#[no_mangle]
pub extern "C" fn railwork_dispatch_queue(ptr_in: *const u8, len: usize) -> u64 {
    run_dispatch(ptr_in, len, true)
}

fn run_dispatch(ptr_in: *const u8, len: usize, queue: bool) -> u64 {
    let Some(_guard) = DispatchGuard::enter() else {
        return pack_response(&ResponseFrame::plain_text(503, "railwork: interpreter busy"));
    };

    if ptr_in.is_null() && len > 0 {
        return pack_response(&ResponseFrame::plain_text(
            400,
            "railwork: null request buffer",
        ));
    }
    let buf: &[u8] = if len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr_in, len) }
    };

    let request = if queue {
        Dispatch::Queue(buf[abi_generated::queue_dispatch_frame::PAYLOAD..].to_vec())
    } else {
        match binary_abi::decode_request(buf) {
            Ok(req) => Dispatch::Http(req),
            Err(e) => return pack_response(&ResponseFrame::plain_text(
                400, &format!("railwork: malformed request frame: {}", e),
            )),
        }
    };

    start_app();
    unsafe {
        ACTIVE_REQ = Some(request);
        ACTIVE_RESP = None;
    }
    let _ = asyncify::run_with_asyncify(dispatch_entry);
    unsafe {
        ACTIVE_REQ = None;
        let resp = *ptr::addr_of!(ACTIVE_RESP);
        ACTIVE_RESP = None;
        resp.unwrap_or_else(|| {
            pack_response(&ResponseFrame::plain_text(500, "railwork: empty dispatch result"))
        })
    }
}

fn dispatch_queue_to_ruby(payload: &[u8]) -> ResponseFrame {
    let result = ruby_ffi::protect(|| {
        let data = ruby_ffi::GcPinned::new(ruby_ffi::string_from_bytes(payload));
        let bridge = ruby_ffi::const_get(ext::railwork_module(), "RackBridge");
        ruby_ffi::funcallv(bridge, "dispatch_job", &[data.get()])
    });
    match result {
        Ok(value) => {
            let result = ruby_ffi::GcPinned::new(value);
            if let Ok(status) = ruby_ffi::protect(|| ruby_ffi::array_entry(result.get(), 0)) {
                let status = ruby_ffi::num_to_i64(status);
                let message = ruby_ffi::string_to_rust_string(ruby_ffi::array_entry(result.get(), 1));
                return ResponseFrame::plain_text(if status == 200 { 200 } else { 500 }, &message);
            }
        }
        Err(_) => {}
    }
    ResponseFrame::plain_text(500, "railwork: queue job failed")
}

fn ruby_array_len(ary: Value) -> usize {
    ruby_ffi::array_len(ary)
}

fn ruby_array_get(ary: Value, index: usize) -> Value {
    ruby_ffi::array_entry(ary, index)
}

fn dispatch_to_ruby(request: &RequestFrame) -> Result<ResponseFrame, String> {
    let pinned_method = ruby_ffi::GcPinned::new(ruby_ffi::string_from_bytes(request.method.as_bytes()));
    let pinned_path = ruby_ffi::GcPinned::new(ruby_ffi::string_from_bytes(request.path.as_bytes()));
    let pinned_query = ruby_ffi::GcPinned::new(ruby_ffi::string_from_bytes(request.query.as_bytes()));
    let pinned_body = ruby_ffi::GcPinned::new(ruby_ffi::string_from_bytes(&request.body));

    let headers_ary = ruby_ffi::array_new();
    let pinned_headers = ruby_ffi::GcPinned::new(headers_ary);
    for (key, val) in &request.headers {
        let pair_ary = ruby_ffi::array_new();
        let pinned_pair = ruby_ffi::GcPinned::new(pair_ary);
        ruby_ffi::array_push(
            pinned_pair.get(),
            ruby_ffi::string_from_bytes(key.as_bytes()),
        );
        ruby_ffi::array_push(
            pinned_pair.get(),
            ruby_ffi::string_from_bytes(val.as_bytes()),
        );
        ruby_ffi::array_push(pinned_headers.get(), pinned_pair.get());
    }

    let args: Vec<Value> = vec![
        pinned_method.get(),
        pinned_path.get(),
        pinned_query.get(),
        pinned_headers.get(),
        pinned_body.get(),
    ];
    let _guards = (pinned_method, pinned_path, pinned_query, pinned_body, pinned_headers);

    let result = ruby_ffi::protect(|| {
        let bridge = ruby_ffi::const_get(ext::railwork_module(), "RackBridge");
        ruby_ffi::funcallv(bridge, "dispatch", &args)
    });

    let triple = match result {
        Ok(v) => v,
        Err(_) => {
            let message = ruby_ffi::eval_protect(
                r##"$! ? "#{$!.class}: #{$!.message}" : 'ruby exception'"##,
            )
            .map(ruby_ffi::string_to_rust_string)
            .unwrap_or_else(|_| "ruby exception".to_string());
            return Err(format!("railwork: Rack app raised: {}", message));
        }
    };

    let parsed = ruby_ffi::protect(|| {
        let status_v = ruby_array_get(triple, 0);
        let headers_v = ruby_array_get(triple, 1);
        let body_v = ruby_array_get(triple, 2);
        let status = ruby_ffi::num_to_i64(status_v);
        let mut frame = ResponseFrame {
            status: status.clamp(100, 599) as u16,
            headers: Vec::new(),
            body: Vec::new(),
        };
        let count = ruby_array_len(headers_v);
        for i in 0..count {
            let pair = ruby_array_get(headers_v, i);
            let key = ruby_ffi::string_to_rust_string(ruby_array_get(pair, 0));
            let val = ruby_ffi::string_to_rust_string(ruby_array_get(pair, 1));
            frame.headers.push((key.to_ascii_lowercase(), val));
        }
        if ruby_ffi::is_kind_of(body_v, ruby_ffi::string_class()) {
            frame.body = ruby_ffi::string_to_bytes(body_v);
        } else {
            let chunks = ruby_ffi::funcallv(body_v, "to_a", &[]);
            let n = ruby_array_len(chunks);
            for i in 0..n {
                let chunk = ruby_array_get(chunks, i);
                frame.body.extend_from_slice(&ruby_ffi::string_to_bytes(chunk));
            }
            let _ = ruby_ffi::funcallv(body_v, "close", &[]);
        }
        let encoded = binary_abi::encode_response(&frame).unwrap_or_default();
        ruby_ffi::string_from_bytes(&encoded)
    });

    match parsed {
        Ok(encoded_value) => {
            let bytes = ruby_ffi::string_to_bytes(encoded_value);
            binary_abi::decode_response(&bytes)
                .map_err(|e| format!("railwork: invalid response from Rack app: {}", e))
        }
        Err(_) => Err("railwork: failed to read Rack response triple".to_string()),
    }
}

// ---------------------------------------------------------------------------
// Native-target CRuby C-API stubs (only for host `cargo test`)
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
#[allow(non_snake_case)]
mod native_test_stubs {
    use crate::ruby_ffi::{HashForeachCb, Id, RubyMethod, Value, QFALSE, QNIL, QTRUE};
    use std::ffi::{c_char, c_double, c_int, c_long, c_void};

    #[no_mangle]
    pub static rb_cObject: Value = QNIL;
    #[no_mangle]
    pub static rb_cHash: Value = QNIL;
    #[no_mangle]
    pub static rb_cArray: Value = QNIL;
    #[no_mangle]
    pub static rb_cString: Value = QNIL;
    #[no_mangle]
    pub static rb_cSymbol: Value = QNIL;
    #[no_mangle]
    pub static rb_cInteger: Value = QNIL;
    #[no_mangle]
    pub static rb_cFloat: Value = QNIL;
    #[no_mangle]
    pub static rb_cTime: Value = QNIL;
    #[no_mangle]
    pub static rb_eStandardError: Value = QNIL;
    #[no_mangle]
    pub static rb_eArgError: Value = QNIL;
    #[no_mangle]
    pub static rb_eRuntimeError: Value = QNIL;
    #[no_mangle]
    pub static rb_eIOError: Value = QNIL;
    #[no_mangle]
    pub static rb_eTypeError: Value = QNIL;
    #[no_mangle]
    pub static rb_eRangeError: Value = QNIL;

    #[no_mangle]
    pub extern "C" fn ruby_init() {}
    #[no_mangle]
    pub extern "C" fn ruby_init_loadpath() {}
    #[no_mangle]
    pub extern "C" fn ruby_options(_: c_int, _: *mut *mut c_char) -> *mut c_void {
        core::ptr::null_mut()
    }
    #[no_mangle]
    pub extern "C" fn ruby_cleanup(_: c_int) -> c_int { 0 }
    #[no_mangle]
    pub extern "C" fn rb_gc_register_address(_: *mut Value) {}
    #[no_mangle]
    pub extern "C" fn rb_gc_unregister_address(_: *mut Value) {}
    #[no_mangle]
    pub extern "C" fn rb_gc_enable() -> Value { QTRUE }
    #[no_mangle]
    pub extern "C" fn rb_protect(
        func: unsafe extern "C" fn(*mut c_void) -> Value,
        data: *mut c_void,
        state: *mut c_int,
    ) -> Value {
        unsafe {
            *state = 0;
            func(data)
        }
    }
    #[no_mangle]
    pub extern "C" fn rb_funcallv(_: Value, _: Id, _: c_int, _: *const Value) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_eval_string_protect(_: *const c_char, state: *mut c_int) -> Value {
        unsafe { *state = 0 };
        QNIL
    }
    #[no_mangle]
    pub extern "C" fn rb_require(_: *const c_char) -> Value { QTRUE }
    #[no_mangle]
    pub extern "C" fn rb_provide(_: *const c_char) {}
    #[no_mangle]
    pub extern "C" fn rb_encdb_declare(_: *const c_char) {}
    #[no_mangle]
    pub extern "C" fn rb_encdb_alias(_: *const c_char, _: *const c_char) -> c_int { 0 }
    #[no_mangle]
    pub extern "C" fn rb_errinfo() -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_set_errinfo(_: Value) {}
    #[no_mangle]
    pub extern "C" fn rb_define_module(_: *const c_char) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_define_module_under(_: Value, _: *const c_char) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_define_class(_: *const c_char, _: Value) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_define_class_under(_: Value, _: *const c_char, _: Value) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_define_module_function(_: Value, _: *const c_char, _: RubyMethod, _: c_int) {}
    #[no_mangle]
    pub extern "C" fn rb_define_method(_: Value, _: *const c_char, _: RubyMethod, _: c_int) {}
    #[no_mangle]
    pub extern "C" fn rb_define_singleton_method(_: Value, _: *const c_char, _: RubyMethod, _: c_int) {}
    #[no_mangle]
    pub extern "C" fn rb_define_const(_: Value, _: *const c_char, _: Value) {}
    #[no_mangle]
    pub extern "C" fn rb_intern(_: *const c_char) -> Id { 0 }
    #[no_mangle]
    pub extern "C" fn rb_const_get(_: Value, _: Id) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_const_defined(_: Value, _: Id) -> c_int { 0 }
    #[no_mangle]
    pub extern "C" fn rb_iv_get(_: Value, _: *const c_char) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_iv_set(_: Value, _: *const c_char, v: Value) -> Value { v }
    #[no_mangle]
    pub extern "C" fn rb_gv_get(_: *const c_char) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_obj_is_kind_of(_: Value, _: Value) -> Value { QFALSE }
    #[no_mangle]
    pub extern "C" fn rb_raise(_: Value, _: *const c_char) -> ! { std::process::abort() }
    #[no_mangle]
    pub extern "C" fn rb_str_new(_: *const c_char, _: c_long) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_utf8_str_new(_: *const c_char, _: c_long) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_str_new_cstr(_: *const c_char) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_string_value_ptr(_: *mut Value) -> *const c_char { std::ptr::null() }
    #[no_mangle]
    pub extern "C" fn rb_str_bytesize(_: Value) -> Value { 1 }
    #[no_mangle]
    pub extern "C" fn rb_obj_as_string(v: Value) -> Value { v }
    #[no_mangle]
    pub extern "C" fn rb_sym2str(_: Value) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_id2name(_: Id) -> *const c_char { std::ptr::null() }
    #[no_mangle]
    pub extern "C" fn rb_float_new(_: c_double) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_ll2inum(_: i64) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_num2ll(_: Value) -> i64 { 0 }
    #[no_mangle]
    pub extern "C" fn rb_num2dbl(_: Value) -> c_double { 0.0 }
    #[no_mangle]
    pub extern "C" fn rb_time_nano_new(_: i64, _: c_long) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_ary_new() -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_ary_new_capa(_: c_long) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_ary_push(a: Value, _: Value) -> Value { a }
    #[no_mangle]
    pub extern "C" fn rb_ary_entry(_: Value, _: c_long) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_hash_new() -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_hash_aref(_: Value, _: Value) -> Value { QNIL }
    #[no_mangle]
    pub extern "C" fn rb_hash_aset(_: Value, _: Value, v: Value) -> Value { v }
    #[no_mangle]
    pub extern "C" fn rb_hash_foreach(_: Value, _: HashForeachCb, _: Value) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloc_dealloc_round_trip() {
        let p = alloc_bytes(64);
        assert!(!p.is_null());
        unsafe { ptr::write_bytes(p, 0xAB, 64) };
        dealloc_bytes(p, 64);
        dealloc_bytes(ptr::null_mut(), 0);
    }

    #[test]
    fn interpreter_guard_rejects_reentry_and_releases_on_drop() {
        let owner = DispatchGuard::enter().expect("first entry");
        assert!(DispatchGuard::enter().is_none());
        drop(owner);
        assert!(DispatchGuard::enter().is_some());
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn pack_unpack_round_trip() {
        let packed = pack_bytes(b"hello-railwork");
        assert_ne!(packed, 0);
        let decoded = unpack_and_free(packed).unwrap();
        assert_eq!(decoded, b"hello-railwork");
    }
}
