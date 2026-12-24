//! `Railwork::KV` & `Railwork::Queue` native bindings backed by Contract Lock v2
//! `host_kv_get`, `host_kv_put`, `host_queue_send`. Both fail closed unless an
//! explicit host binding is configured; there is no implicit in-memory fallback.

#[cfg(target_arch = "wasm32")]
use crate::asyncify;
use crate::ruby_ffi::{self, GcPinned, Value};
use crate::unpack_and_free;
use std::ffi::c_int;
#[cfg(target_arch = "wasm32")]
use std::ptr;

#[cfg(target_arch = "wasm32")]
extern "C" {
    fn host_kv_get(key_ptr: *const u8, key_len: usize) -> u64;
    fn host_kv_put(
        key_ptr: *const u8,
        key_len: usize,
        val_ptr: *const u8,
        val_len: usize,
        ttl_secs: u32,
    ) -> c_int;
    fn host_queue_send(
        queue_ptr: *const u8,
        queue_len: usize,
        payload_ptr: *const u8,
        payload_len: usize,
    ) -> c_int;
}

const KV_GET_MISS: u64 = 0;
const KV_GET_UNCONFIGURED: u64 = 2;
const KV_GET_PROVIDER_ERROR: u64 = 3;
const KV_GET_INVALID: u64 = 4;

const KV_PUT_OK: c_int = 0;
const KV_PUT_UNCONFIGURED: c_int = -2;
const KV_PUT_INVALID: c_int = -4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KvError {
    Configuration,
    Provider,
    Validation,
}

static mut KV_ERROR_CLASS: Value = 0;
static mut KV_CONFIG_ERROR_CLASS: Value = 0;
static mut KV_PROVIDER_ERROR_CLASS: Value = 0;

unsafe fn raise_kv_error(err: KvError) -> ! {
    match err {
        KvError::Configuration => {
            let klass = if KV_CONFIG_ERROR_CLASS != 0 {
                KV_CONFIG_ERROR_CLASS
            } else {
                ruby_ffi::exception_class("RuntimeError")
            };
            ruby_ffi::raise(klass, "Railwork KV binding is not configured");
        }
        KvError::Provider => {
            let klass = if KV_PROVIDER_ERROR_CLASS != 0 {
                KV_PROVIDER_ERROR_CLASS
            } else {
                ruby_ffi::exception_class("RuntimeError")
            };
            ruby_ffi::raise(klass, "Railwork KV provider operation failed");
        }
        KvError::Validation => {
            ruby_ffi::raise(
                ruby_ffi::exception_class("ArgumentError"),
                "Railwork KV key or value is invalid",
            );
        }
    }
}

pub fn decode_kv_get(packed: u64) -> Result<Option<Vec<u8>>, KvError> {
    match packed {
        KV_GET_MISS => Ok(None),
        KV_GET_UNCONFIGURED => Err(KvError::Configuration),
        KV_GET_PROVIDER_ERROR => Err(KvError::Provider),
        KV_GET_INVALID => Err(KvError::Validation),
        _ => match unpack_and_free(packed) {
            Some(v) => Ok(Some(v)),
            None => Err(KvError::Provider),
        },
    }
}

pub fn decode_kv_put(code: c_int) -> Result<(), KvError> {
    match code {
        KV_PUT_OK => Ok(()),
        KV_PUT_UNCONFIGURED => Err(KvError::Configuration),
        KV_PUT_INVALID => Err(KvError::Validation),
        _ => Err(KvError::Provider),
    }
}

pub fn kv_get(key: &[u8]) -> Result<Option<Vec<u8>>, KvError> {
    #[cfg(target_arch = "wasm32")]
    {
        if !asyncify::in_wizer_init() {
            let packed = unsafe { host_kv_get(key.as_ptr(), key.len()) };
            return decode_kv_get(packed);
        }
    }
    let _ = key;
    Err(KvError::Configuration)
}

pub fn kv_put(key: &[u8], val: &[u8], ttl_secs: u32) -> Result<(), KvError> {
    #[cfg(target_arch = "wasm32")]
    {
        if !asyncify::in_wizer_init() {
            let code = unsafe { host_kv_put(key.as_ptr(), key.len(), val.as_ptr(), val.len(), ttl_secs) };
            return decode_kv_put(code);
        }
    }
    let _ = (key, val, ttl_secs);
    Err(KvError::Configuration)
}

pub fn kv_delete(key: &[u8]) -> Result<(), KvError> {
    // Contract Lock v2 signals deletion via ttl_secs = u32::MAX with empty val.
    #[cfg(target_arch = "wasm32")]
    {
        if !asyncify::in_wizer_init() {
            let code = unsafe { host_kv_put(key.as_ptr(), key.len(), ptr::null(), 0, u32::MAX) };
            return decode_kv_put(code);
        }
    }
    let _ = key;
    Err(KvError::Configuration)
}

pub fn queue_send(queue: &[u8], payload: &[u8]) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        if !asyncify::in_wizer_init() {
            return unsafe {
                host_queue_send(queue.as_ptr(), queue.len(), payload.as_ptr(), payload.len()) == 0
            };
        }
    }
    let _ = (queue, payload);
    false
}

unsafe extern "C" fn rb_kv_get(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::KV.get expects (key)",
        );
    }
    let key = ruby_ffi::string_to_bytes(*argv);
    match kv_get(&key) {
        Ok(Some(v)) => ruby_ffi::string_from_bytes(&v),
        Ok(None) => ruby_ffi::QNIL,
        Err(e) => raise_kv_error(e),
    }
}

unsafe extern "C" fn rb_kv_put(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc < 2 || argc > 3 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::KV.put expects (key, value, ttl_secs = 0)",
        );
    }
    let key = ruby_ffi::string_to_bytes(*argv);
    let val = ruby_ffi::string_to_bytes(*argv.add(1));
    let ttl = if argc == 3 && *argv.add(2) != ruby_ffi::QNIL {
        ruby_ffi::fixnum_arg_checked(argv, 2, 0, (u32::MAX - 1) as i64).unwrap_or(0) as u32
    } else {
        0u32
    };
    match kv_put(&key, &val, ttl) {
        Ok(()) => ruby_ffi::bool_to_value(true),
        Err(e) => raise_kv_error(e),
    }
}

unsafe extern "C" fn rb_kv_delete(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::KV.delete expects (key)",
        );
    }
    let key = ruby_ffi::string_to_bytes(*argv);
    match kv_delete(&key) {
        Ok(()) => ruby_ffi::bool_to_value(true),
        Err(e) => raise_kv_error(e),
    }
}

unsafe extern "C" fn rb_queue_send(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::Queue.send expects (queue, payload)",
        );
    }
    let queue = ruby_ffi::string_to_bytes(*argv);
    let payload = ruby_ffi::string_to_bytes(*argv.add(1));
    ruby_ffi::bool_to_value(queue_send(&queue, &payload))
}

pub fn register(railwork_mod: Value) {
    let kv_mod = ruby_ffi::define_module_under(railwork_mod, "KV");
    std::mem::forget(GcPinned::new(kv_mod));
    let standard_error = ruby_ffi::exception_class("StandardError");
    let kv_err = ruby_ffi::define_class_under(kv_mod, "Error", standard_error);
    let kv_cfg_err = ruby_ffi::define_class_under(kv_mod, "ConfigurationError", kv_err);
    let kv_prov_err = ruby_ffi::define_class_under(kv_mod, "ProviderError", kv_err);
    std::mem::forget(GcPinned::new(kv_err));
    std::mem::forget(GcPinned::new(kv_cfg_err));
    std::mem::forget(GcPinned::new(kv_prov_err));
    unsafe {
        KV_ERROR_CLASS = kv_err;
        KV_CONFIG_ERROR_CLASS = kv_cfg_err;
        KV_PROVIDER_ERROR_CLASS = kv_prov_err;
    }
    ruby_ffi::define_module_function(kv_mod, "get", rb_kv_get);
    ruby_ffi::define_module_function(kv_mod, "put", rb_kv_put);
    ruby_ffi::define_module_function(kv_mod, "delete", rb_kv_delete);

    let queue_mod = ruby_ffi::define_module_under(railwork_mod, "Queue");
    std::mem::forget(GcPinned::new(queue_mod));
    ruby_ffi::define_module_function(queue_mod, "send", rb_queue_send);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kv_and_queue_fail_closed_without_host() {
        assert_eq!(kv_get(b"k1"), Err(KvError::Configuration));
        assert_eq!(kv_put(b"k1", b"v1", 60), Err(KvError::Configuration));
        assert_eq!(kv_delete(b"k1"), Err(KvError::Configuration));
        assert!(!queue_send(b"default", b"{\"job\":\"Test\"}"));
    }

    #[test]
    fn decodes_kv_status_codes() {
        assert_eq!(decode_kv_get(0), Ok(None));
        assert_eq!(decode_kv_get(2), Err(KvError::Configuration));
        assert_eq!(decode_kv_get(3), Err(KvError::Provider));
        assert_eq!(decode_kv_get(4), Err(KvError::Validation));
        assert_eq!(decode_kv_put(0), Ok(()));
        assert_eq!(decode_kv_put(-2), Err(KvError::Configuration));
        assert_eq!(decode_kv_put(-3), Err(KvError::Provider));
        assert_eq!(decode_kv_put(-1), Err(KvError::Provider));
        assert_eq!(decode_kv_put(-4), Err(KvError::Validation));
    }
}
