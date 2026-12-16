//! Native `Railwork::HTTP` extension backed by Contract Lock v2 `host_http_fetch`
//! using Binary Frame v2 (`binary_abi::RequestFrame` / `ResponseFrame`).

#[cfg(target_arch = "wasm32")]
use crate::asyncify;
use crate::binary_abi::{self, RequestFrame};
use crate::ruby_ffi::{self, GcPinned, Value};
use crate::unpack_and_free;
use std::ffi::c_int;

#[cfg(target_arch = "wasm32")]
extern "C" {
    fn host_http_fetch(req_frame_ptr: *const u8, req_frame_len: usize) -> u64;
}

pub fn call_http_fetch(req: &RequestFrame) -> Result<binary_abi::ResponseFrame, String> {
    let encoded = binary_abi::encode_request(req).map_err(|e| e.to_string())?;
    #[cfg(target_arch = "wasm32")]
    {
        if asyncify::in_wizer_init() {
            return Err("outbound HTTP disabled during Wizer snapshot".to_string());
        }
        let packed = unsafe { host_http_fetch(encoded.as_ptr(), encoded.len()) };
        let resp_bytes = unpack_and_free(packed)
            .ok_or_else(|| "host_http_fetch failed or returned empty frame".to_string())?;
        return binary_abi::decode_response(&resp_bytes).map_err(|e| e.to_string());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = encoded;
        Err("host_http_fetch is only available inside wasm32 isolate".to_string())
    }
}

/// `Railwork::HTTP.fetch(method, url, headers_ary, body) -> [status, headers_ary, body]`
unsafe extern "C" fn rb_http_fetch(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc < 2 || argc > 4 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::HTTP.fetch expects (method, url, headers = [], body = '')",
        );
    }
    let method = ruby_ffi::string_to_rust_string(*argv).to_ascii_uppercase();
    let full_url = ruby_ffi::string_to_rust_string(*argv.add(1));

    let mut headers: Vec<(String, String)> = Vec::new();
    if argc >= 3 && *argv.add(2) != ruby_ffi::QNIL {
        let h_val = *argv.add(2);
        if ruby_ffi::is_kind_of(h_val, ruby_ffi::array_class()) {
            let n = ruby_ffi::array_len(h_val);
            for i in 0..n {
                let pair = ruby_ffi::array_entry(h_val, i);
                if ruby_ffi::is_kind_of(pair, ruby_ffi::array_class()) {
                    let k = ruby_ffi::string_to_rust_string(ruby_ffi::array_entry(pair, 0));
                    let v = ruby_ffi::string_to_rust_string(ruby_ffi::array_entry(pair, 1));
                    headers.push((k, v));
                }
            }
        }
    }

    let body = if argc >= 4 && *argv.add(3) != ruby_ffi::QNIL {
        ruby_ffi::string_to_bytes(*argv.add(3))
    } else {
        Vec::new()
    };

    let req = RequestFrame {
        method,
        path: full_url,
        query: String::new(),
        headers,
        body,
    };

    let resp = match call_http_fetch(&req) {
        Ok(r) => r,
        Err(msg) => ruby_ffi::raise(ruby_ffi::exception_class("IOError"), &msg),
    };

    let out = ruby_ffi::array_new_capa(3);
    let pinned_out = GcPinned::new(out);
    ruby_ffi::array_push(pinned_out.get(), ruby_ffi::fixnum_from_i64(resp.status as i64));

    let hdrs_ary = ruby_ffi::array_new_capa(resp.headers.len());
    let pinned_hdrs = GcPinned::new(hdrs_ary);
    for (k, v) in &resp.headers {
        let pair = ruby_ffi::array_new_capa(2);
        let pinned_pair = GcPinned::new(pair);
        ruby_ffi::array_push(pinned_pair.get(), ruby_ffi::utf8_str_new(k));
        ruby_ffi::array_push(pinned_pair.get(), ruby_ffi::utf8_str_new(v));
        ruby_ffi::array_push(pinned_hdrs.get(), pinned_pair.get());
    }
    ruby_ffi::array_push(pinned_out.get(), pinned_hdrs.get());
    ruby_ffi::array_push(pinned_out.get(), ruby_ffi::string_from_bytes(&resp.body));
    pinned_out.get()
}

pub fn register(railwork_mod: Value) {
    let http_mod = ruby_ffi::define_module_under(railwork_mod, "HTTP");
    std::mem::forget(GcPinned::new(http_mod));
    ruby_ffi::define_module_function(http_mod, "fetch", rb_http_fetch);
    let _ = unpack_and_free as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outbound_request_frame_encodes_cleanly() {
        let req = RequestFrame {
            method: "POST".into(),
            path: "https://firestore.googleapis.com/v1/projects/p/databases/(default)/documents/items".into(),
            query: String::new(),
            headers: vec![("authorization".into(), "Bearer tok".into())],
            body: br#"{"fields":{}}"#.to_vec(),
        };
        let bytes = binary_abi::encode_request(&req).unwrap();
        let decoded = binary_abi::decode_request(&bytes).unwrap();
        assert_eq!(decoded, req);
    }
}
