//! Safe Rust bindings to the CRuby 3.3 C-API.
//!
//! Everything in here talks to the statically linked `libruby-static.a`.
//! `VALUE` is `uintptr_t` (32-bit on `wasm32-wasip1`, `USE_FLONUM == 0`).
//! CRuby 3.3 32-bit immediate tagging (`special_consts.h`):
//! `FIXNUM(i) == ((i << 1) | 1)`, `Qfalse == 0x00`, `Qnil == 0x02`,
//! `Qtrue == 0x06`, `Qundef == 0x0a`.
//!
//! Important CRuby 3.3 static-archive invariants verified against `libruby-static.a`:
//!  - `rb_type`, `rb_class_of`, `rb_ary_size` are inline macros, NOT exported
//!    symbols; use `rb_obj_is_kind_of` + immediate checks and `Array#size`.
//!  - `rb_str_length` returns UTF-8 character count; always use `rb_str_bytesize`
//!    for binary byte lengths.
//!  - Nested modules/classes must be created with `rb_define_module_under` /
//!    `rb_define_class_under` (passing `"A::B"` to `rb_define_module` raises).
//!  - Never use `std::sync::Once` inside an Asyncify-instrumented function.

use std::ffi::{c_char, c_double, c_int, c_long, c_void, CStr, CString};
use std::os::raw::c_ulong;
use std::ptr;

/// CRuby object reference (`VALUE` / `uintptr_t`).
pub type Value = usize;
/// Ruby method/function identifier (`ID`).
pub type Id = c_ulong;
/// Variadic Ruby C method pointer (`arity = -1`): `VALUE (*)(int argc, VALUE *argv, VALUE self)`.
pub type RubyMethod = unsafe extern "C" fn(c_int, *const Value, Value) -> Value;
/// `rb_hash_foreach` callback (`ST_CONTINUE = 0`, `ST_STOP = 1`).
pub type HashForeachCb = unsafe extern "C" fn(Value, Value, Value) -> c_int;

pub const QFALSE: Value = 0x00;
pub const QNIL: Value = 0x02;
pub const QTRUE: Value = 0x06;
pub const QUNDEF: Value = 0x0a;

pub const ST_CONTINUE: c_int = 0;
pub const ST_STOP: c_int = 1;

#[inline]
pub fn is_fixnum(v: Value) -> bool {
    (v & 0x01) == 0x01
}

#[inline]
pub fn fixnum_from_i64(v: i64) -> Value {
    (((v as isize) << 1) | 0x01) as Value
}

#[inline]
pub fn fixnum_to_i64(v: Value) -> i64 {
    ((v as isize) >> 1) as i64
}

#[inline]
pub fn bool_to_value(b: bool) -> Value {
    if b { QTRUE } else { QFALSE }
}

#[inline]
pub fn value_truthy(v: Value) -> bool {
    v != QFALSE && v != QNIL
}

extern "C" {
    // --- interpreter lifecycle -------------------------------------------
    fn ruby_init();
    #[allow(dead_code)]
    fn ruby_init_loadpath();
    fn ruby_options(argc: c_int, argv: *mut *mut c_char) -> *mut c_void;
    fn ruby_cleanup(exitcode: c_int) -> c_int;

    // --- GC ---------------------------------------------------------------
    fn rb_gc_register_address(addr: *mut Value);
    fn rb_gc_unregister_address(addr: *mut Value);
    fn rb_gc_enable() -> Value;

    // --- dispatch & exceptions --------------------------------------------
    fn rb_protect(
        func: unsafe extern "C" fn(*mut c_void) -> Value,
        data: *mut c_void,
        state: *mut c_int,
    ) -> Value;
    fn rb_funcallv(recv: Value, mid: Id, argc: c_int, argv: *const Value) -> Value;
    fn rb_eval_string_protect(code: *const c_char, state: *mut c_int) -> Value;
    fn rb_require(fname: *const c_char) -> Value;
    #[allow(dead_code)]
    fn rb_provide(feature: *const c_char);
    fn rb_encdb_declare(name: *const c_char);
    fn rb_encdb_alias(alias: *const c_char, orig: *const c_char) -> c_int;
    fn rb_errinfo() -> Value;
    fn rb_set_errinfo(err: Value);

    // --- definition & introspection ---------------------------------------
    fn rb_define_module(name: *const c_char) -> Value;
    fn rb_define_module_under(outer: Value, name: *const c_char) -> Value;
    fn rb_define_class(name: *const c_char, super_klass: Value) -> Value;
    fn rb_define_class_under(outer: Value, name: *const c_char, super_klass: Value) -> Value;
    fn rb_define_module_function(
        module: Value,
        name: *const c_char,
        func: RubyMethod,
        arity: c_int,
    );
    fn rb_define_method(klass: Value, name: *const c_char, func: RubyMethod, arity: c_int);
    fn rb_define_singleton_method(obj: Value, name: *const c_char, func: RubyMethod, arity: c_int);
    fn rb_define_const(module: Value, name: *const c_char, val: Value);
    fn rb_intern(name: *const c_char) -> Id;
    fn rb_const_get(klass: Value, id: Id) -> Value;
    fn rb_const_defined(klass: Value, id: Id) -> c_int;
    fn rb_iv_get(obj: Value, name: *const c_char) -> Value;
    fn rb_iv_set(obj: Value, name: *const c_char, val: Value) -> Value;
    fn rb_gv_get(name: *const c_char) -> Value;
    fn rb_obj_is_kind_of(obj: Value, klass: Value) -> Value;
    fn rb_raise(exc: Value, fmt: *const c_char, ...) -> !;

    // --- strings & symbols ------------------------------------------------
    fn rb_str_new(ptr: *const c_char, len: c_long) -> Value;
    fn rb_utf8_str_new(ptr: *const c_char, len: c_long) -> Value;
    fn rb_str_new_cstr(ptr: *const c_char) -> Value;
    fn rb_string_value_ptr(v: *mut Value) -> *const c_char;
    fn rb_str_bytesize(v: Value) -> Value;
    fn rb_obj_as_string(v: Value) -> Value;
    fn rb_sym2str(sym: Value) -> Value;
    fn rb_id2name(id: Id) -> *const c_char;

    // --- numbers & time ---------------------------------------------------
    fn rb_float_new(d: c_double) -> Value;
    fn rb_ll2inum(v: i64) -> Value;
    fn rb_num2ll(v: Value) -> i64;
    fn rb_num2dbl(v: Value) -> c_double;
    fn rb_time_nano_new(sec: i64, nsec: c_long) -> Value;

    // --- containers -------------------------------------------------------
    fn rb_ary_new() -> Value;
    fn rb_ary_new_capa(capa: c_long) -> Value;
    fn rb_ary_push(ary: Value, item: Value) -> Value;
    fn rb_ary_entry(ary: Value, offset: c_long) -> Value;
    fn rb_hash_new() -> Value;
    fn rb_hash_aref(hash: Value, key: Value) -> Value;
    fn rb_hash_aset(hash: Value, key: Value, val: Value) -> Value;
    fn rb_hash_foreach(hash: Value, func: HashForeachCb, farg: Value);

    // --- core classes & exceptions ----------------------------------------
    static rb_cObject: Value;
    static rb_cHash: Value;
    static rb_cArray: Value;
    static rb_cString: Value;
    static rb_cSymbol: Value;
    static rb_cInteger: Value;
    static rb_cFloat: Value;
    static rb_cTime: Value;
    static rb_eStandardError: Value;
    static rb_eArgError: Value;
    static rb_eRuntimeError: Value;
    static rb_eIOError: Value;
    static rb_eTypeError: Value;
    static rb_eRangeError: Value;
}

static mut RUBY_ARGV: [*mut c_char; 4] = [
    b"ruby\0".as_ptr() as *mut c_char,
    b"--disable=gems,did_you_mean,syntax_suggest,error_highlight\0".as_ptr() as *mut c_char,
    b"-e\0".as_ptr() as *mut c_char,
    b"\0".as_ptr() as *mut c_char,
];

#[cfg(target_arch = "wasm32")]
extern "C" {
    // Must go through libc, not `std::env::set_var`: on wasip1 the Rust env
    // table is separate from the C `environ` that CRuby's `getenv` reads.
    fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
}

#[cfg(target_arch = "wasm32")]
const GC_ENV: [(&[u8], &[u8]); 5] = [
    (b"RUBY_GC_HEAP_GROWTH_FACTOR\0", b"1.1\0"),
    (b"RUBY_GC_MALLOC_LIMIT\0", b"2097152\0"),
    (b"RUBY_GC_MALLOC_LIMIT_MAX\0", b"4194304\0"),
    (b"RUBY_GC_OLDMALLOC_LIMIT\0", b"2097152\0"),
    (b"RUBY_GC_OLDMALLOC_LIMIT_MAX\0", b"4194304\0"),
];

/// Boot CRuby once. Must be called inside `asyncify::run_with_asyncify`
/// because `ruby_init_loadpath` / `ruby_options` uses CRuby's `setjmp`/`longjmp`.
/// Guarded outside `rb_wasm_rt_start` by `BOOTSTRAPPED` so an Asyncify unwind/rewind
/// inside `ruby_init_loadpath` always re-enters the exact same call path.
pub fn init_ruby() {
    #[cfg(target_arch = "wasm32")]
    unsafe {
        for (name, value) in GC_ENV {
            setenv(name.as_ptr().cast(), value.as_ptr().cast(), 1);
        }
    }
    unsafe {
        ruby_init();
        let _ = ruby_options(4, ptr::addr_of_mut!(RUBY_ARGV).cast::<*mut c_char>());
        let _ = rb_gc_enable();
    }
    let _ = eval_protect("begin; require 'enc/encdb'; require 'enc/trans/transdb'; rescue LoadError; end");
    unsafe {
        rb_encdb_declare(b"ASCII-8BIT\0".as_ptr() as *const c_char);
        rb_encdb_declare(b"UTF-8\0".as_ptr() as *const c_char);
        rb_encdb_declare(b"US-ASCII\0".as_ptr() as *const c_char);
        let _ = rb_encdb_alias(
            b"BINARY\0".as_ptr() as *const c_char,
            b"ASCII-8BIT\0".as_ptr() as *const c_char,
        );
        let _ = rb_encdb_alias(
            b"ASCII\0".as_ptr() as *const c_char,
            b"US-ASCII\0".as_ptr() as *const c_char,
        );
    }
}

/// Compact the GC heap at the end of `wizer.initialize`.
pub fn gc_compact() {
    let _ = eval_protect(
        "GC.start(full_mark: true, immediate_sweep: true); begin; GC.compact; rescue NotImplementedError; end",
    );
}

/// Evaluate a Ruby source string under `rb_protect`.
pub fn eval_protect(code: &str) -> Result<Value, c_int> {
    let cstr = CString::new(code).expect("ruby code must not contain NUL");
    let mut state: c_int = 0;
    let val = unsafe { rb_eval_string_protect(cstr.as_ptr(), &mut state) };
    if state == 0 {
        Ok(val)
    } else {
        Err(state)
    }
}

/// `Kernel#require` under the caller's protection.
pub fn require(path: &str) -> Value {
    let cstr = match CString::new(path) {
        Ok(c) => c,
        Err(_) => return QUNDEF,
    };
    unsafe { rb_require(cstr.as_ptr()) }
}

/// Mark a feature as already required by appending GC-managed Ruby strings
/// to `$LOADED_FEATURES` (avoiding `rb_provide`/`rb_fstring_cstr` which assumes
/// `'static` C-string pointers).
pub fn provide(feature: &str) {
    let features = gv_get("$LOADED_FEATURES");
    if features == QNIL {
        return;
    }
    let push_one = |s: &str| {
        let rstr = utf8_str_new(s);
        let pinned = GcPinned::new(rstr);
        array_push(features, pinned.get());
    };
    push_one(feature);
    if feature.ends_with(".rb") {
        push_one(&format!("/stdlib/3.3.0/{feature}"));
        push_one(&format!("/stdlib/{feature}"));
    }
}

pub fn errinfo() -> Value {
    unsafe { rb_errinfo() }
}

pub fn set_errinfo(err: Value) {
    unsafe { rb_set_errinfo(err) };
}

// ---------------------------------------------------------------------------
// rb_protect trampoline
// ---------------------------------------------------------------------------

struct ProtectData<F: FnMut() -> Value> {
    f: Option<F>,
    result: Value,
}

unsafe extern "C" fn protect_trampoline<F: FnMut() -> Value>(data: *mut c_void) -> Value {
    let boxed = &mut *(data as *mut ProtectData<F>);
    let value = match boxed.f.as_mut() {
        Some(f) => f(),
        None => QNIL,
    };
    boxed.result = value;
    value
}

/// Run a closure under `rb_protect`.
pub fn protect<F: FnMut() -> Value>(f: F) -> Result<Value, c_int> {
    let mut data = ProtectData {
        f: Some(f),
        result: QNIL,
    };
    let mut state: c_int = 0;
    let ptr = &mut data as *mut ProtectData<F> as *mut c_void;
    let val = unsafe { rb_protect(protect_trampoline::<F>, ptr, &mut state) };
    drop(data.f.take());
    if state == 0 {
        Ok(val)
    } else {
        Err(state)
    }
}

// ---------------------------------------------------------------------------
// GC pinning
// ---------------------------------------------------------------------------

pub struct GcPinned {
    slot: *mut Value,
}

impl GcPinned {
    pub fn new(value: Value) -> Self {
        let slot = Box::into_raw(Box::new(value));
        unsafe { rb_gc_register_address(slot) };
        Self { slot }
    }

    pub fn get(&self) -> Value {
        unsafe { *self.slot }
    }

    pub fn set(&self, v: Value) {
        unsafe { *self.slot = v };
    }
}

impl Drop for GcPinned {
    fn drop(&mut self) {
        unsafe {
            rb_gc_unregister_address(self.slot);
            let _ = Box::from_raw(self.slot);
        }
    }
}

// ---------------------------------------------------------------------------
// Object construction & introspection helpers
// ---------------------------------------------------------------------------

pub fn intern(name: &str) -> Id {
    let cstr = CString::new(name).expect("method name must not contain NUL");
    unsafe { rb_intern(cstr.as_ptr()) }
}

pub fn define_module(name: &str) -> Value {
    let cstr = CString::new(name).expect("module name must not contain NUL");
    unsafe { rb_define_module(cstr.as_ptr()) }
}

pub fn define_module_under(outer: Value, name: &str) -> Value {
    let cstr = CString::new(name).expect("module name must not contain NUL");
    unsafe { rb_define_module_under(outer, cstr.as_ptr()) }
}

pub fn define_class(name: &str, super_klass: Value) -> Value {
    let cstr = CString::new(name).expect("class name must not contain NUL");
    unsafe { rb_define_class(cstr.as_ptr(), super_klass) }
}

pub fn define_class_under(outer: Value, name: &str, super_klass: Value) -> Value {
    let cstr = CString::new(name).expect("class name must not contain NUL");
    unsafe { rb_define_class_under(outer, cstr.as_ptr(), super_klass) }
}

pub fn define_module_function(module: Value, name: &str, func: RubyMethod) {
    let cstr = CString::new(name).expect("function name must not contain NUL");
    unsafe { rb_define_module_function(module, cstr.as_ptr(), func, -1) };
}

pub fn define_method(klass: Value, name: &str, func: RubyMethod) {
    let cstr = CString::new(name).expect("method name must not contain NUL");
    unsafe { rb_define_method(klass, cstr.as_ptr(), func, -1) };
}

pub fn define_singleton_method(obj: Value, name: &str, func: RubyMethod) {
    let cstr = CString::new(name).expect("method name must not contain NUL");
    unsafe { rb_define_singleton_method(obj, cstr.as_ptr(), func, -1) };
}

pub fn define_const(module: Value, name: &str, value: Value) {
    let cstr = CString::new(name).expect("constant name must not contain NUL");
    unsafe { rb_define_const(module, cstr.as_ptr(), value) };
}

pub fn const_defined(klass: Value, name: &str) -> bool {
    let id = intern(name);
    unsafe { rb_const_defined(klass, id) != 0 }
}

pub fn const_get(module: Value, name: &str) -> Value {
    let id = intern(name);
    unsafe { rb_const_get(module, id) }
}

pub fn iv_get(obj: Value, name: &str) -> Value {
    let cstr = CString::new(name).expect("ivar name must not contain NUL");
    unsafe { rb_iv_get(obj, cstr.as_ptr()) }
}

pub fn iv_set(obj: Value, name: &str, value: Value) {
    let cstr = CString::new(name).expect("ivar name must not contain NUL");
    unsafe {
        let _ = rb_iv_set(obj, cstr.as_ptr(), value);
    }
}

pub fn gv_get(name: &str) -> Value {
    let cstr = CString::new(name).expect("gvar name must not contain NUL");
    unsafe { rb_gv_get(cstr.as_ptr()) }
}

pub fn is_kind_of(obj: Value, klass: Value) -> bool {
    unsafe { value_truthy(rb_obj_is_kind_of(obj, klass)) }
}

pub fn object_class() -> Value {
    unsafe { rb_cObject }
}

pub fn hash_class() -> Value {
    unsafe { rb_cHash }
}

pub fn array_class() -> Value {
    unsafe { rb_cArray }
}

pub fn string_class() -> Value {
    unsafe { rb_cString }
}

pub fn symbol_class() -> Value {
    unsafe { rb_cSymbol }
}

pub fn integer_class() -> Value {
    unsafe { rb_cInteger }
}

pub fn float_class() -> Value {
    unsafe { rb_cFloat }
}

pub fn time_class() -> Value {
    unsafe { rb_cTime }
}

/// Build a binary-safe Ruby `String` (ASCII-8BIT) from bytes.
pub fn string_from_bytes(bytes: &[u8]) -> Value {
    unsafe { rb_str_new(bytes.as_ptr() as *const c_char, bytes.len() as c_long) }
}

/// Build a UTF-8 Ruby `String` from a Rust `&str`.
pub fn utf8_str_new(s: &str) -> Value {
    unsafe { rb_utf8_str_new(s.as_ptr() as *const c_char, s.len() as c_long) }
}

/// Build a Ruby `String` from a NUL-terminated Rust `&str`.
pub fn string_cstr(s: &str) -> Value {
    let cstr = CString::new(s).expect("string must not contain NUL");
    unsafe { rb_str_new_cstr(cstr.as_ptr()) }
}

/// Copy a Ruby String's raw bytes out (using `rb_str_bytesize` for binary accuracy).
pub fn string_to_bytes(value: Value) -> Vec<u8> {
    if value == QNIL || value == QFALSE || value == QTRUE {
        return Vec::new();
    }
    unsafe {
        let str_val = rb_obj_as_string(value);
        let mut slot = str_val;
        let ptr = rb_string_value_ptr(&mut slot);
        let len_val = rb_str_bytesize(slot);
        let len = fixnum_to_i64(len_val);
        if ptr.is_null() || len <= 0 {
            return Vec::new();
        }
        std::slice::from_raw_parts(ptr as *const u8, len as usize).to_vec()
    }
}

pub fn string_to_rust_string(value: Value) -> String {
    String::from_utf8_lossy(&string_to_bytes(value)).into_owned()
}

pub fn sym_to_rust_string(sym: Value) -> String {
    unsafe {
        let s = rb_sym2str(sym);
        string_to_rust_string(s)
    }
}

pub fn id_to_name(id: Id) -> String {
    unsafe {
        let p = rb_id2name(id);
        if p.is_null() {
            String::new()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

pub fn float_new(v: f64) -> Value {
    unsafe { rb_float_new(v) }
}

pub fn int_from_i64(v: i64) -> Value {
    unsafe { rb_ll2inum(v) }
}

pub fn num_to_i64(v: Value) -> i64 {
    if is_fixnum(v) {
        fixnum_to_i64(v)
    } else {
        unsafe { rb_num2ll(v) }
    }
}

pub fn num_to_f64(v: Value) -> f64 {
    unsafe { rb_num2dbl(v) }
}

pub fn time_nano_new(sec: i64, nsec: i32) -> Value {
    unsafe { rb_time_nano_new(sec, nsec as c_long) }
}

/// `rb_raise` helper: never returns.
pub fn raise(exc_class: Value, message: &str) -> ! {
    let fmt = CString::new("%s").expect("format contains NUL");
    let msg = CString::new(message).unwrap_or_else(|_| CString::new("railwork error").unwrap());
    unsafe {
        rb_raise(exc_class, fmt.as_ptr(), msg.as_ptr());
    }
}

pub fn exception_class(name: &str) -> Value {
    unsafe {
        match name {
            "StandardError" => rb_eStandardError,
            "ArgumentError" => rb_eArgError,
            "RuntimeError" => rb_eRuntimeError,
            "IOError" => rb_eIOError,
            "TypeError" => rb_eTypeError,
            "RangeError" => rb_eRangeError,
            _ => const_get(rb_cObject, name),
        }
    }
}

// ---------------------------------------------------------------------------
// Array / hash helpers
// ---------------------------------------------------------------------------

pub fn array_new() -> Value {
    unsafe { rb_ary_new() }
}

pub fn array_new_capa(capa: usize) -> Value {
    unsafe { rb_ary_new_capa(capa as c_long) }
}

pub fn array_push(ary: Value, item: Value) {
    unsafe {
        let _ = rb_ary_push(ary, item);
    }
}

pub fn array_len(ary: Value) -> usize {
    let v = funcallv(ary, "size", &[]);
    num_to_i64(v).max(0) as usize
}

pub fn array_entry(ary: Value, index: usize) -> Value {
    unsafe { rb_ary_entry(ary, index as c_long) }
}

pub fn hash_new() -> Value {
    unsafe { rb_hash_new() }
}

pub fn hash_aref(hash: Value, key: Value) -> Value {
    unsafe { rb_hash_aref(hash, key) }
}

pub fn hash_aset(hash: Value, key: Value, val: Value) {
    unsafe {
        let _ = rb_hash_aset(hash, key, val);
    }
}

pub fn hash_foreach(hash: Value, func: HashForeachCb, farg: Value) {
    unsafe { rb_hash_foreach(hash, func, farg) };
}

pub fn funcallv(recv: Value, method: &str, args: &[Value]) -> Value {
    let mid = intern(method);
    unsafe { rb_funcallv(recv, mid, args.len() as c_int, args.as_ptr()) }
}

pub fn fixnum_arg(argv: *const Value, index: usize) -> i64 {
    unsafe {
        let v = *argv.add(index);
        if is_fixnum(v) {
            fixnum_to_i64(v)
        } else {
            num_to_i64(v)
        }
    }
}

pub fn fixnum_arg_checked(argv: *const Value, index: usize, min: i64, max: i64) -> Option<i64> {
    let v = fixnum_arg(argv, index);
    if (min..=max).contains(&v) {
        Some(v)
    } else {
        None
    }
}

#[allow(dead_code)]
fn _lifecycle_keepalive() {
    let _ = ptr::null::<c_void>();
    unsafe {
        let _ = ruby_cleanup(0);
    }
}
