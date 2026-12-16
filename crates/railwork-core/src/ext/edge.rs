//! `Railwork::KV` & `Railwork::Queue` native bindings backed by Contract Lock v2
//! `host_kv_get`, `host_kv_put`, `host_queue_send`, with in-memory fallback
//! during `wizer.initialize` or native unit tests.

#[cfg(target_arch = "wasm32")]
use crate::asyncify;
use crate::ruby_ffi::{self, GcPinned, Value};
use crate::unpack_and_free;
use std::collections::BTreeMap;
use std::ffi::c_int;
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

static mut MEM_KV: Option<BTreeMap<Vec<u8>, Vec<u8>>> = None;
static mut MEM_QUEUE: Option<Vec<(Vec<u8>, Vec<u8>)>> = None;

fn mem_kv() -> &'static mut BTreeMap<Vec<u8>, Vec<u8>> {
    unsafe {
        if (*ptr::addr_of!(MEM_KV)).is_none() {
            MEM_KV = Some(BTreeMap::new());
        }
        (*ptr::addr_of_mut!(MEM_KV)).as_mut().unwrap()
    }
}

fn mem_queue() -> &'static mut Vec<(Vec<u8>, Vec<u8>)> {
    unsafe {
        if (*ptr::addr_of!(MEM_QUEUE)).is_none() {
            MEM_QUEUE = Some(Vec::new());
        }
        (*ptr::addr_of_mut!(MEM_QUEUE)).as_mut().unwrap()
    }
}

pub fn kv_get(key: &[u8]) -> Option<Vec<u8>> {
    #[cfg(target_arch = "wasm32")]
    {
        if !asyncify::in_wizer_init() {
            let packed = unsafe { host_kv_get(key.as_ptr(), key.len()) };
            return unpack_and_free(packed);
        }
    }
    let _ = unpack_and_free as *const ();
    mem_kv().get(key).cloned()
}

pub fn kv_put(key: &[u8], val: &[u8], ttl_secs: u32) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        if !asyncify::in_wizer_init() {
            return unsafe {
                host_kv_put(key.as_ptr(), key.len(), val.as_ptr(), val.len(), ttl_secs) == 0
            };
        }
    }
    let _ = ttl_secs;
    mem_kv().insert(key.to_vec(), val.to_vec());
    true
}

pub fn kv_delete(key: &[u8]) -> bool {
    // Contract Lock v2 signals deletion via ttl_secs = u32::MAX with empty val or dedicated key removal.
    #[cfg(target_arch = "wasm32")]
    {
        if !asyncify::in_wizer_init() {
            return unsafe { host_kv_put(key.as_ptr(), key.len(), ptr::null(), 0, u32::MAX) == 0 };
        }
    }
    mem_kv().remove(key);
    true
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
    mem_queue().push((queue.to_vec(), payload.to_vec()));
    true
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
        Some(v) => ruby_ffi::string_from_bytes(&v),
        None => ruby_ffi::QNIL,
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
    ruby_ffi::bool_to_value(kv_put(&key, &val, ttl))
}

unsafe extern "C" fn rb_kv_delete(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::KV.delete expects (key)",
        );
    }
    let key = ruby_ffi::string_to_bytes(*argv);
    ruby_ffi::bool_to_value(kv_delete(&key))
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
    fn kv_and_queue_in_memory_fallback() {
        assert!(kv_put(b"k1", b"v1", 60));
        assert_eq!(kv_get(b"k1").unwrap(), b"v1");
        assert!(kv_delete(b"k1"));
        assert!(kv_get(b"k1").is_none());

        assert!(queue_send(b"default", b"{\"job\":\"Test\"}"));
        assert_eq!(mem_queue().last().unwrap().0, b"default");
    }
}
