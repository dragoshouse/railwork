//! Native Ruby extension registration.
//!
//! All nested modules/classes MUST use `define_module_under` / `define_class_under`
//! (CRuby raises `NameError` if `"A::B"` is passed to `rb_define_module`).

pub mod bson;
pub mod crypto;
pub mod d1;
pub mod edge;
pub mod json;
pub mod net_http;
pub mod openssl;
pub mod socket;

use crate::ruby_ffi::{self, GcPinned, Value};
use crate::vfs;
use std::ffi::c_int;

static mut RAILWORK_MODULE: Value = 0;

pub fn railwork_module() -> Value {
    unsafe { RAILWORK_MODULE }
}

/// Register all native extensions statically into CRuby at boot.
pub fn register_all() {
    let railwork = ruby_ffi::define_module("Railwork");
    unsafe { RAILWORK_MODULE = railwork };
    std::mem::forget(GcPinned::new(railwork));

    ruby_ffi::define_const(
        railwork,
        "VERSION",
        ruby_ffi::string_cstr(env!("CARGO_PKG_VERSION")),
    );

    let crypto_mod = ruby_ffi::define_module_under(railwork, "Crypto");
    std::mem::forget(GcPinned::new(crypto_mod));
    crypto::register(crypto_mod);

    let vfs_mod = ruby_ffi::define_module_under(railwork, "VFS");
    std::mem::forget(GcPinned::new(vfs_mod));
    register_vfs(vfs_mod);

    openssl::register();
    json::register();
    bson::register(railwork);
    net_http::register(railwork);
    socket::register(railwork);
    edge::register(railwork);
    d1::init(railwork);
    ruby_ffi::provide("railwork/d1");
}

// ---------------------------------------------------------------------------
// Railwork::VFS — Ruby facade over the embedded .rodata table
// ---------------------------------------------------------------------------

unsafe extern "C" fn vfs_read(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::VFS.read expects (path)",
        );
    }
    let path = ruby_ffi::string_to_rust_string(*argv);
    match vfs::read_file(&path) {
        Some(bytes) => ruby_ffi::string_from_bytes(bytes),
        None => ruby_ffi::QNIL,
    }
}

unsafe extern "C" fn vfs_exist(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::VFS.exist? expects (path)",
        );
    }
    let path = ruby_ffi::string_to_rust_string(*argv);
    ruby_ffi::bool_to_value(vfs::file_exists(&path))
}

unsafe extern "C" fn vfs_directory(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::VFS.directory? expects (path)",
        );
    }
    let path = ruby_ffi::string_to_rust_string(*argv);
    ruby_ffi::bool_to_value(vfs::dir_exists(&path))
}

unsafe extern "C" fn vfs_entries(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::VFS.entries expects (dir)",
        );
    }
    let dir = ruby_ffi::string_to_rust_string(*argv);
    let ary = ruby_ffi::array_new();
    let pinned = GcPinned::new(ary);
    for name in vfs::entries(&dir) {
        ruby_ffi::array_push(pinned.get(), ruby_ffi::string_from_bytes(name.as_bytes()));
    }
    pinned.get()
}

unsafe extern "C" fn vfs_paths(_argc: c_int, _argv: *const Value, _recv: Value) -> Value {
    let ary = ruby_ffi::array_new();
    let pinned = GcPinned::new(ary);
    for path in vfs::all_paths() {
        ruby_ffi::array_push(pinned.get(), ruby_ffi::string_from_bytes(path.as_bytes()));
    }
    pinned.get()
}

fn register_vfs(module: Value) {
    ruby_ffi::define_module_function(module, "read", vfs_read);
    ruby_ffi::define_module_function(module, "exist?", vfs_exist);
    ruby_ffi::define_module_function(module, "directory?", vfs_directory);
    ruby_ffi::define_module_function(module, "entries", vfs_entries);
    ruby_ffi::define_module_function(module, "paths", vfs_paths);
}

// ---------------------------------------------------------------------------
// Rack bridge fallback (replaced when gems/railwork is required from VFS)
// ---------------------------------------------------------------------------

pub const FALLBACK_RACK_BRIDGE_RUBY: &str = r#"
module Railwork
  module RackBridge
    @app = nil
    class << self
      attr_accessor :app
      def dispatch(method, path, query, headers, body)
        if @app.nil?
          return [404, [["content-type", "text/plain"]], "Railwork: no Rack app loaded"]
        end
        env = {
          "REQUEST_METHOD" => method,
          "PATH_INFO" => path,
          "QUERY_STRING" => query.to_s,
          "SERVER_NAME" => "railwork",
          "SERVER_PORT" => "443",
          "rack.input" => body.to_s,
          "rack.errors" => $stderr,
        }
        headers.each { |k, v| env["HTTP_" + k.upcase.tr("-", "_")] = v }
        status, resp_headers, resp_body = @app.call(env)
        flat = []
        resp_headers.each do |k, v|
          vals = v.is_a?(Array) ? v : v.to_s.split("\n")
          vals.each { |one| flat << [k.to_s.downcase, one.to_s] }
        end
        chunks = []
        resp_body.each { |chunk| chunks << chunk.to_s }
        resp_body.close if resp_body.respond_to?(:close)
        [status.to_i, flat, chunks.join]
      end
    end
  end
end
"#;

pub fn install_fallback_rack_bridge() -> bool {
    ruby_ffi::eval_protect(FALLBACK_RACK_BRIDGE_RUBY).is_ok()
}
