//! `Railwork::Crypto` — Phase 1 compatibility facade delegating to `ext::openssl`.

use crate::ext::openssl;
use crate::ruby_ffi::{self, Value};
use std::ffi::c_int;

pub const MAX_RANDOM_BYTES: usize = openssl::MAX_RANDOM_BYTES;

pub fn digest_bytes(algo_name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    openssl::digest_bytes(algo_name, data)
}

#[cfg(test)]
pub(crate) fn sha256(input: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(input).into()
}

unsafe extern "C" fn crypto_digest(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::Crypto.digest expects (algorithm, data)",
        );
    }
    let algo = ruby_ffi::string_to_rust_string(*argv);
    let data = ruby_ffi::string_to_bytes(*argv.add(1));
    match digest_bytes(&algo, &data) {
        Ok(bytes) => {
            let _pinned = ruby_ffi::GcPinned::new(*argv.add(1));
            ruby_ffi::string_from_bytes(&bytes)
        }
        Err(msg) => ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), &msg),
    }
}

unsafe extern "C" fn crypto_hexdigest(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::Crypto.hexdigest expects (algorithm, data)",
        );
    }
    let algo = ruby_ffi::string_to_rust_string(*argv);
    let data = ruby_ffi::string_to_bytes(*argv.add(1));
    match digest_bytes(&algo, &data) {
        Ok(bytes) => {
            let hex: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
            ruby_ffi::string_from_bytes(hex.as_bytes())
        }
        Err(msg) => ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), &msg),
    }
}

unsafe extern "C" fn crypto_random_bytes(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::Crypto.random_bytes expects (n)",
        );
    }
    let n = ruby_ffi::fixnum_arg_checked(argv, 0, 0, MAX_RANDOM_BYTES as i64)
        .unwrap_or_else(|| {
            ruby_ffi::raise(
                ruby_ffi::exception_class("ArgumentError"),
                "random_bytes size out of range",
            )
        }) as usize;
    match openssl::random_bytes(n) {
        Ok(out) => ruby_ffi::string_from_bytes(&out),
        Err(msg) => ruby_ffi::raise(ruby_ffi::exception_class("RuntimeError"), &msg),
    }
}

pub fn register(module: Value) {
    ruby_ffi::define_module_function(module, "digest", crypto_digest);
    ruby_ffi::define_module_function(module, "hexdigest", crypto_hexdigest);
    ruby_ffi::define_module_function(module, "random_bytes", crypto_random_bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vectors() {
        let empty = sha256(b"");
        let hex_empty: String = empty.iter().map(|b| format!("{:02x}", b)).collect();
        assert_eq!(
            hex_empty,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let abc = sha256(b"abc");
        let hex_abc: String = abc.iter().map(|b| format!("{:02x}", b)).collect();
        assert_eq!(
            hex_abc,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn digest_bytes_uses_fallback_on_native() {
        let d = digest_bytes("sha-256", b"abc").unwrap();
        assert_eq!(d.len(), 32);
        assert!(digest_bytes("UNKNOWN_DIGEST", b"abc").is_err());
    }
}
