use crate::ruby_ffi::{self, GcPinned, Value};
use std::ffi::c_int;

#[cfg(target_arch = "wasm32")]
extern "C" {
    fn host_d1_exec(req_frame_ptr: *const u8, req_frame_len: usize) -> u64;
}

unsafe extern "C" fn rb_d1_exec_frame(
    argc: c_int,
    argv: *const Value,
    _self_val: Value,
) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::D1.exec_frame expects (frame)",
        );
    }
    let frame = ruby_ffi::string_to_bytes(*argv);

    #[cfg(target_arch = "wasm32")]
    {
        let packed = host_d1_exec(frame.as_ptr(), frame.len());
        if packed == 0 {
            return ruby_ffi::QNIL;
        }
        let out_ptr = (packed >> 32) as usize as *mut u8;
        let out_len = (packed & 0xffff_ffff) as usize;
        if out_ptr.is_null() && out_len > 0 {
            return ruby_ffi::QNIL;
        }
        let out = if out_len == 0 {
            ruby_ffi::string_from_bytes(&[])
        } else {
            ruby_ffi::string_from_bytes(std::slice::from_raw_parts(out_ptr, out_len))
        };
        crate::railwork_dealloc(out_ptr, out_len);
        out
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = frame;
        use crate::abi_generated::d1_exec_response_frame as frame;
        let mut response = [0u8; frame::OK + frame::CHANGES + frame::LAST_ROW_ID + frame::COLUMNS + frame::ROWS];
        response[0] = 1;
        ruby_ffi::string_from_bytes(&response)
    }
}

pub fn init(railwork_mod: Value) {
    let d1_mod = ruby_ffi::define_module_under(railwork_mod, "D1");
    std::mem::forget(GcPinned::new(d1_mod));
    ruby_ffi::define_module_function(d1_mod, "exec_frame", rb_d1_exec_frame);
}
