//! `host-stubs` feature: definitions for all Contract Lock v2 `env.host_*`
//! imports backed by pure Rust / WASI, for running standalone under
//! `wasmtime` / `wizer` without a JS host.

#![cfg(all(target_arch = "wasm32", feature = "host-stubs"))]

use crate::ext::openssl::rust_crypto_op;
use crate::pack_bytes;
use std::collections::BTreeMap;
use std::ffi::c_int;
use std::ptr;

extern "C" {
    #[link_name = "__real___wasi_random_get"]
    fn real_random_get(buf: *mut u8, len: usize) -> u16;
    fn clock_gettime(id: u32, ts: *mut u8) -> c_int;
    #[link_name = "__real___wasi_fd_write"]
    fn real_fd_write(fd: u32, iovs: *const u8, iovs_len: usize, nwritten: *mut u32) -> u16;
    #[link_name = "__real___wasi_proc_exit"]
    fn real_proc_exit(code: u32) -> !;
}

static mut STUB_KV: Option<BTreeMap<Vec<u8>, Vec<u8>>> = None;
static mut STUB_QUEUES: Option<Vec<(Vec<u8>, Vec<u8>)>> = None;

fn kv_map() -> &'static mut BTreeMap<Vec<u8>, Vec<u8>> {
    unsafe {
        if (*ptr::addr_of!(STUB_KV)).is_none() {
            STUB_KV = Some(BTreeMap::new());
        }
        (*ptr::addr_of_mut!(STUB_KV)).as_mut().unwrap()
    }
}

fn queue_vec() -> &'static mut Vec<(Vec<u8>, Vec<u8>)> {
    unsafe {
        if (*ptr::addr_of!(STUB_QUEUES)).is_none() {
            STUB_QUEUES = Some(Vec::new());
        }
        (*ptr::addr_of_mut!(STUB_QUEUES)).as_mut().unwrap()
    }
}

unsafe fn slice_from<'a>(p: *const u8, len: usize) -> &'a [u8] {
    if p.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(p, len)
    }
}

#[no_mangle]
pub extern "C" fn host_crypto_op(
    alg: u32,
    key_ptr: *const u8,
    key_len: usize,
    iv_ptr: *const u8,
    iv_len: usize,
    data_ptr: *const u8,
    data_len: usize,
) -> u64 {
    let key = unsafe { slice_from(key_ptr, key_len) };
    let iv = unsafe { slice_from(iv_ptr, iv_len) };
    let data = unsafe { slice_from(data_ptr, data_len) };
    match rust_crypto_op(alg, key, iv, data) {
        Some(out) => pack_bytes(&out),
        None => 0,
    }
}

#[no_mangle]
pub extern "C" fn host_random_bytes(out_ptr: *mut u8, len: usize) -> c_int {
    if len == 0 {
        return 0;
    }
    if out_ptr.is_null() {
        return -1;
    }
    let status = unsafe { real_random_get(out_ptr, len) };
    if status == 0 {
        0
    } else {
        -1
    }
}

#[no_mangle]
pub extern "C" fn host_tcp_connect(
    _host_ptr: *const u8,
    _host_len: usize,
    _port: u16,
    _tls: u8,
) -> c_int {
    -2
}

#[no_mangle]
pub extern "C" fn host_tcp_start_tls(
    _fd: c_int,
    _servername_ptr: *const u8,
    _servername_len: usize,
) -> c_int {
    -2
}

#[no_mangle]
pub extern "C" fn host_tcp_write(_fd: c_int, _data_ptr: *const u8, _data_len: usize) -> c_int {
    -2
}

#[no_mangle]
pub extern "C" fn host_tcp_read(_fd: c_int, _max_len: usize) -> u64 {
    0
}

#[no_mangle]
pub extern "C" fn host_tcp_close(_fd: c_int) {}

#[no_mangle]
pub extern "C" fn host_http_fetch(_req_frame_ptr: *const u8, _req_frame_len: usize) -> u64 {
    0
}

#[no_mangle]
pub extern "C" fn host_d1_exec(_req_frame_ptr: *const u8, _req_frame_len: usize) -> u64 {
    let mut response = [0u8; 19];
    response[0] = 1;
    pack_bytes(&response)
}

#[no_mangle]
pub extern "C" fn host_kv_get(key_ptr: *const u8, key_len: usize) -> u64 {
    let key = unsafe { slice_from(key_ptr, key_len) };
    match kv_map().get(key) {
        Some(val) => pack_bytes(val),
        None => 0,
    }
}

#[no_mangle]
pub extern "C" fn host_kv_put(
    key_ptr: *const u8,
    key_len: usize,
    val_ptr: *const u8,
    val_len: usize,
    _ttl_secs: u32,
) -> c_int {
    let key = unsafe { slice_from(key_ptr, key_len) }.to_vec();
    let val = unsafe { slice_from(val_ptr, val_len) }.to_vec();
    kv_map().insert(key, val);
    0
}

#[no_mangle]
pub extern "C" fn host_queue_send(
    queue_ptr: *const u8,
    queue_len: usize,
    payload_ptr: *const u8,
    payload_len: usize,
) -> c_int {
    let q = unsafe { slice_from(queue_ptr, queue_len) }.to_vec();
    let payload = unsafe { slice_from(payload_ptr, payload_len) }.to_vec();
    queue_vec().push((q, payload));
    0
}

#[no_mangle]
pub extern "C" fn host_fd_write(fd: c_int, ptr_in: *const u8, len: usize) -> c_int {
    let mut iovec = [0u32; 2];
    iovec[0] = ptr_in as u32;
    iovec[1] = len as u32;
    let mut nwritten: u32 = 0;
    let status = unsafe { real_fd_write(fd as u32, iovec.as_ptr() as *const u8, 1, &mut nwritten) };
    if status == 0 {
        0
    } else {
        -1
    }
}

#[no_mangle]
pub extern "C" fn host_time_ns() -> u64 {
    let mut ts = [0u8; 16];
    let status = unsafe { clock_gettime(0, ts.as_mut_ptr()) };
    if status != 0 {
        return 0;
    }
    let sec = i64::from_le_bytes(ts[0..8].try_into().unwrap());
    let nsec = i64::from_le_bytes(ts[8..16].try_into().unwrap());
    (sec.max(0) as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(nsec.max(0) as u64)
}

#[no_mangle]
pub extern "C" fn host_proc_exit(code: c_int) -> ! {
    unsafe { real_proc_exit(code as u32) }
}
