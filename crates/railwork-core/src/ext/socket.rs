//! `Railwork::TCPSocket` & `Railwork::Socket` — native Ruby TCP/TLS socket
//! extension backed by Contract Lock v2 JSPI host imports:
//!   - `host_tcp_connect(host_ptr, host_len, port, tls) -> i32`
//!   - `host_tcp_start_tls(fd, servername_ptr, servername_len) -> i32`
//!   - `host_tcp_write(fd, data_ptr, data_len) -> i32`
//!   - `host_tcp_read(fd, max_len) -> u64` (`(out_ptr << 32) | out_len`, `0` on EOF/error)
//!   - `host_tcp_close(fd)`

#[cfg(target_arch = "wasm32")]
use crate::asyncify;
use crate::ruby_ffi::{self, GcPinned, Value};
use crate::unpack_and_free;
use std::ffi::c_int;

pub const MAX_RECV_BYTES: usize = 1024 * 1024;

#[cfg(target_arch = "wasm32")]
extern "C" {
    fn host_tcp_connect(host_ptr: *const u8, host_len: usize, port: u16, tls: u8) -> c_int;
    fn host_tcp_start_tls(fd: c_int, servername_ptr: *const u8, servername_len: usize) -> c_int;
    fn host_tcp_write(fd: c_int, data_ptr: *const u8, data_len: usize) -> c_int;
    fn host_tcp_read(fd: c_int, max_len: usize) -> u64;
    fn host_tcp_close(fd: c_int);
}

fn tcp_connect(host: &[u8], port: u16, tls: u8) -> c_int {
    #[cfg(target_arch = "wasm32")]
    {
        if asyncify::in_wizer_init() {
            return -2;
        }
        unsafe { host_tcp_connect(host.as_ptr(), host.len(), port, tls) }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (host, port, tls);
        -2
    }
}

fn tcp_start_tls(fd: c_int, servername: &[u8]) -> c_int {
    #[cfg(target_arch = "wasm32")]
    {
        if asyncify::in_wizer_init() {
            return -2;
        }
        unsafe { host_tcp_start_tls(fd, servername.as_ptr(), servername.len()) }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (fd, servername);
        -2
    }
}

fn tcp_write(fd: c_int, data: &[u8]) -> c_int {
    #[cfg(target_arch = "wasm32")]
    {
        if asyncify::in_wizer_init() {
            return -2;
        }
        unsafe { host_tcp_write(fd, data.as_ptr(), data.len()) }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (fd, data);
        -2
    }
}

fn tcp_read(fd: c_int, max_len: usize) -> Vec<u8> {
    #[cfg(target_arch = "wasm32")]
    {
        if asyncify::in_wizer_init() || max_len == 0 {
            return Vec::new();
        }
        let packed = unsafe { host_tcp_read(fd, max_len) };
        unpack_and_free(packed).unwrap_or_default()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (fd, max_len, unpack_and_free as *const ());
        Vec::new()
    }
}

fn tcp_close(fd: c_int) {
    #[cfg(target_arch = "wasm32")]
    {
        if !asyncify::in_wizer_init() {
            unsafe { host_tcp_close(fd) };
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = fd;
    }
}

fn io_error(message: &str) -> ! {
    ruby_ffi::raise(ruby_ffi::exception_class("IOError"), message)
}

// ---------------------------------------------------------------------------
// Module-level functions (Railwork::Socket)
// ---------------------------------------------------------------------------

unsafe extern "C" fn socket_connect(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc < 2 || argc > 3 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::Socket.connect expects (host, port, tls = false)",
        );
    }
    let host = ruby_ffi::string_to_bytes(*argv);
    let port = ruby_ffi::fixnum_arg_checked(argv, 1, 1, 65535)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "bad port"))
        as u16;
    let tls = if argc == 3 && ruby_ffi::value_truthy(*argv.add(2)) {
        1u8
    } else {
        0u8
    };
    let _pinned = GcPinned::new(*argv);
    let fd = tcp_connect(&host, port, tls);
    if fd < 0 {
        io_error(&format!("connect failed (host status {})", fd));
    }
    ruby_ffi::fixnum_from_i64(fd as i64)
}

unsafe extern "C" fn socket_start_tls(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc < 1 || argc > 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::Socket.start_tls expects (fd, servername = '')",
        );
    }
    let fd = ruby_ffi::fixnum_arg_checked(argv, 0, 0, i32::MAX as i64)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "invalid fd"))
        as c_int;
    let servername = if argc == 2 && *argv.add(1) != ruby_ffi::QNIL {
        ruby_ffi::string_to_bytes(*argv.add(1))
    } else {
        Vec::new()
    };
    let st = tcp_start_tls(fd, &servername);
    if st < 0 {
        io_error(&format!("start_tls failed (host status {})", st));
    }
    ruby_ffi::QTRUE
}

unsafe extern "C" fn socket_send(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::Socket.send expects (fd, data)",
        );
    }
    let fd = ruby_ffi::fixnum_arg_checked(argv, 0, 0, i32::MAX as i64)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "invalid fd"))
        as c_int;
    let data = ruby_ffi::string_to_bytes(*argv.add(1));
    let _pinned = GcPinned::new(*argv.add(1));
    let sent = tcp_write(fd, &data);
    if sent < 0 {
        io_error(&format!("write failed (host status {})", sent));
    }
    ruby_ffi::fixnum_from_i64(sent as i64)
}

unsafe extern "C" fn socket_recv(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::Socket.recv expects (fd, maxlen)",
        );
    }
    let fd = ruby_ffi::fixnum_arg_checked(argv, 0, 0, i32::MAX as i64)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "invalid fd"))
        as c_int;
    let maxlen = ruby_ffi::fixnum_arg_checked(argv, 1, 0, MAX_RECV_BYTES as i64)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "bad maxlen"))
        as usize;
    let buf = tcp_read(fd, maxlen);
    ruby_ffi::string_from_bytes(&buf)
}

unsafe extern "C" fn socket_close(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::Socket.close expects (fd)",
        );
    }
    let fd = ruby_ffi::fixnum_arg_checked(argv, 0, 0, i32::MAX as i64)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "invalid fd"))
        as c_int;
    tcp_close(fd);
    ruby_ffi::QNIL
}

// ---------------------------------------------------------------------------
// Object-oriented class: Railwork::TCPSocket
// ---------------------------------------------------------------------------

unsafe extern "C" fn tcp_cls_connect(argc: c_int, argv: *const Value, klass: Value) -> Value {
    let fd_v = socket_connect(argc, argv, klass);
    let obj = ruby_ffi::funcallv(klass, "allocate", &[]);
    ruby_ffi::iv_set(obj, "@fd", fd_v);
    ruby_ffi::iv_set(obj, "@closed", ruby_ffi::QFALSE);
    ruby_ffi::iv_set(obj, "@buf", ruby_ffi::string_from_bytes(&[]));
    obj
}

unsafe extern "C" fn tcp_inst_init(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    let fd_v = socket_connect(argc, argv, self_val);
    ruby_ffi::iv_set(self_val, "@fd", fd_v);
    ruby_ffi::iv_set(self_val, "@closed", ruby_ffi::QFALSE);
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&[]));
    self_val
}

unsafe fn check_open_fd(self_val: Value) -> c_int {
    if ruby_ffi::value_truthy(ruby_ffi::iv_get(self_val, "@closed")) {
        io_error("stream closed");
    }
    let fd_v = ruby_ffi::iv_get(self_val, "@fd");
    if fd_v == ruby_ffi::QNIL {
        io_error("socket not connected");
    }
    ruby_ffi::fixnum_to_i64(fd_v) as c_int
}

unsafe extern "C" fn tcp_inst_start_tls(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    let fd = check_open_fd(self_val);
    let servername = if argc >= 1 && *argv != ruby_ffi::QNIL {
        ruby_ffi::string_to_bytes(*argv)
    } else {
        Vec::new()
    };
    let st = tcp_start_tls(fd, &servername);
    if st < 0 {
        io_error(&format!("start_tls failed (host status {})", st));
    }
    self_val
}

unsafe extern "C" fn tcp_inst_write(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "write expects (data)");
    }
    let fd = check_open_fd(self_val);
    let data = ruby_ffi::string_to_bytes(*argv);
    let _pinned = GcPinned::new(*argv);
    let mut offset = 0usize;
    while offset < data.len() {
        let n = tcp_write(fd, &data[offset..]);
        if n <= 0 {
            io_error(&format!("write failed (host status {})", n));
        }
        offset += n as usize;
    }
    ruby_ffi::fixnum_from_i64(data.len() as i64)
}

unsafe extern "C" fn tcp_inst_read(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    let fd = check_open_fd(self_val);
    let maxlen = if argc >= 1 && *argv != ruby_ffi::QNIL {
        ruby_ffi::fixnum_arg_checked(argv, 0, 0, MAX_RECV_BYTES as i64).unwrap_or(65536) as usize
    } else {
        65536
    };
    let mut buf = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@buf"));
    if buf.is_empty() && maxlen > 0 {
        let chunk = tcp_read(fd, maxlen);
        return ruby_ffi::string_from_bytes(&chunk);
    }
    let take = maxlen.min(buf.len());
    let head = buf[..take].to_vec();
    let rest = buf.split_off(take);
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&rest));
    ruby_ffi::string_from_bytes(&head)
}

unsafe extern "C" fn tcp_inst_read_exact(
    argc: c_int,
    argv: *const Value,
    self_val: Value,
) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "read_exact expects (n)",
        );
    }
    let fd = check_open_fd(self_val);
    let n = ruby_ffi::fixnum_arg_checked(argv, 0, 0, 16 * 1024 * 1024)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "bad length"))
        as usize;
    let mut buf = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@buf"));
    while buf.len() < n {
        let need = (n - buf.len()).max(4096).min(MAX_RECV_BYTES);
        let chunk = tcp_read(fd, need);
        if chunk.is_empty() {
            io_error("EOF reached while reading from socket");
        }
        buf.extend_from_slice(&chunk);
    }
    let head = buf[..n].to_vec();
    let rest = buf.split_off(n);
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&rest));
    ruby_ffi::string_from_bytes(&head)
}

unsafe extern "C" fn tcp_inst_close(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    if !ruby_ffi::value_truthy(ruby_ffi::iv_get(self_val, "@closed")) {
        let fd_v = ruby_ffi::iv_get(self_val, "@fd");
        if fd_v != ruby_ffi::QNIL {
            tcp_close(ruby_ffi::fixnum_to_i64(fd_v) as c_int);
        }
        ruby_ffi::iv_set(self_val, "@closed", ruby_ffi::QTRUE);
    }
    ruby_ffi::QNIL
}

unsafe extern "C" fn tcp_inst_closed_p(
    _argc: c_int,
    _argv: *const Value,
    self_val: Value,
) -> Value {
    ruby_ffi::iv_get(self_val, "@closed")
}

unsafe extern "C" fn tcp_inst_fd(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_get(self_val, "@fd")
}

pub fn register(railwork_mod: Value) {
    let socket_mod = ruby_ffi::define_module_under(railwork_mod, "Socket");
    std::mem::forget(GcPinned::new(socket_mod));
    ruby_ffi::define_module_function(socket_mod, "connect", socket_connect);
    ruby_ffi::define_module_function(socket_mod, "start_tls", socket_start_tls);
    ruby_ffi::define_module_function(socket_mod, "send", socket_send);
    ruby_ffi::define_module_function(socket_mod, "write", socket_send);
    ruby_ffi::define_module_function(socket_mod, "recv", socket_recv);
    ruby_ffi::define_module_function(socket_mod, "read", socket_recv);
    ruby_ffi::define_module_function(socket_mod, "close", socket_close);

    let tcp_cls = ruby_ffi::define_class_under(railwork_mod, "TCPSocket", ruby_ffi::object_class());
    std::mem::forget(GcPinned::new(tcp_cls));
    ruby_ffi::define_singleton_method(tcp_cls, "connect", tcp_cls_connect);
    ruby_ffi::define_method(tcp_cls, "initialize", tcp_inst_init);
    ruby_ffi::define_method(tcp_cls, "start_tls", tcp_inst_start_tls);
    ruby_ffi::define_method(tcp_cls, "write", tcp_inst_write);
    ruby_ffi::define_method(tcp_cls, "send", tcp_inst_write);
    ruby_ffi::define_method(tcp_cls, "read", tcp_inst_read);
    ruby_ffi::define_method(tcp_cls, "recv", tcp_inst_read);
    ruby_ffi::define_method(tcp_cls, "read_exact", tcp_inst_read_exact);
    ruby_ffi::define_method(tcp_cls, "close", tcp_inst_close);
    ruby_ffi::define_method(tcp_cls, "closed?", tcp_inst_closed_p);
    ruby_ffi::define_method(tcp_cls, "fd", tcp_inst_fd);

    ruby_ffi::provide("socket");
    ruby_ffi::provide("socket.rb");
    ruby_ffi::provide("socket.so");
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_fallback_reports_enosys() {
        #[cfg(not(target_arch = "wasm32"))]
        {
            assert_eq!(super::tcp_connect(b"example.test", 5432, 0), -2);
            assert_eq!(super::tcp_start_tls(1, b"example.test"), -2);
            assert_eq!(super::tcp_write(1, b"hi"), -2);
            assert!(super::tcp_read(1, 64).is_empty());
        }
    }
}
