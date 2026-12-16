//! Native `JSON` extension backed by Rust `serde_json`.
//!
//! Directly constructs CRuby `VALUE` trees (`rb_hash_new`, `rb_ary_new_capa`,
//! `rb_utf8_str_new`, `rb_ll2inum`, `rb_float_new`) on parse, and traverses
//! CRuby `VALUE` trees into `serde_json::Value` on generate, avoiding Ruby-level
//! tokenizer overhead.

use crate::ruby_ffi::{self, GcPinned, Value, QFALSE, QNIL, QTRUE, ST_CONTINUE};
use serde_json::{Map, Number, Value as JsonValue};
use std::ffi::c_int;

static mut JSON_ERROR_CLASS: Value = QNIL;
static mut PARSER_ERROR_CLASS: Value = QNIL;
static mut GENERATOR_ERROR_CLASS: Value = QNIL;

fn parser_error_class() -> Value {
    unsafe {
        if PARSER_ERROR_CLASS != QNIL {
            PARSER_ERROR_CLASS
        } else {
            ruby_ffi::exception_class("StandardError")
        }
    }
}

fn generator_error_class() -> Value {
    unsafe {
        if GENERATOR_ERROR_CLASS != QNIL {
            GENERATOR_ERROR_CLASS
        } else {
            ruby_ffi::exception_class("StandardError")
        }
    }
}

/// Convert a `serde_json::Value` directly into a CRuby `VALUE`.
pub fn json_to_ruby(val: &JsonValue, symbolize_names: bool) -> Value {
    match val {
        JsonValue::Null => QNIL,
        JsonValue::Bool(true) => QTRUE,
        JsonValue::Bool(false) => QFALSE,
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                ruby_ffi::int_from_i64(i)
            } else if let Some(u) = n.as_u64() {
                if u <= i64::MAX as u64 {
                    ruby_ffi::int_from_i64(u as i64)
                } else {
                    ruby_ffi::float_new(u as f64)
                }
            } else if let Some(f) = n.as_f64() {
                ruby_ffi::float_new(f)
            } else {
                QNIL
            }
        }
        JsonValue::String(s) => ruby_ffi::utf8_str_new(s),
        JsonValue::Array(items) => {
            let ary = ruby_ffi::array_new_capa(items.len());
            let pinned = GcPinned::new(ary);
            for item in items {
                let rv = json_to_ruby(item, symbolize_names);
                ruby_ffi::array_push(pinned.get(), rv);
            }
            pinned.get()
        }
        JsonValue::Object(map) => {
            let hash = ruby_ffi::hash_new();
            let pinned = GcPinned::new(hash);
            for (k, v) in map {
                let key_val = if symbolize_names {
                    ruby_ffi::funcallv(ruby_ffi::utf8_str_new(k), "to_sym", &[])
                } else {
                    ruby_ffi::utf8_str_new(k)
                };
                let pinned_key = GcPinned::new(key_val);
                let val_rb = json_to_ruby(v, symbolize_names);
                ruby_ffi::hash_aset(pinned.get(), pinned_key.get(), val_rb);
            }
            pinned.get()
        }
    }
}

unsafe extern "C" fn hash_collect_cb(key: Value, val: Value, arg: Value) -> c_int {
    let out_ptr = arg as *mut Result<Map<String, JsonValue>, String>;
    let map = match &mut *out_ptr {
        Ok(m) => m,
        Err(_) => return ruby_ffi::ST_STOP,
    };
    let key_str = if ruby_ffi::is_kind_of(key, ruby_ffi::symbol_class()) {
        ruby_ffi::sym_to_rust_string(key)
    } else {
        ruby_ffi::string_to_rust_string(key)
    };
    match ruby_to_json(val) {
        Ok(jv) => {
            map.insert(key_str, jv);
            ST_CONTINUE
        }
        Err(e) => {
            *out_ptr = Err(e);
            ruby_ffi::ST_STOP
        }
    }
}

/// Convert a CRuby `VALUE` into a `serde_json::Value`.
pub fn ruby_to_json(val: Value) -> Result<JsonValue, String> {
    if val == QNIL {
        return Ok(JsonValue::Null);
    }
    if val == QTRUE {
        return Ok(JsonValue::Bool(true));
    }
    if val == QFALSE {
        return Ok(JsonValue::Bool(false));
    }
    if ruby_ffi::is_fixnum(val) {
        return Ok(JsonValue::Number(Number::from(ruby_ffi::fixnum_to_i64(val))));
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::integer_class()) {
        let i = ruby_ffi::num_to_i64(val);
        return Ok(JsonValue::Number(Number::from(i)));
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::float_class()) {
        let f = ruby_ffi::num_to_f64(val);
        let n = Number::from_f64(f)
            .ok_or_else(|| "NaN/Infinity cannot be serialized to JSON".to_string())?;
        return Ok(JsonValue::Number(n));
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::string_class()) {
        let bytes = ruby_ffi::string_to_bytes(val);
        let s = std::str::from_utf8(&bytes)
            .map(|x| x.to_string())
            .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned());
        return Ok(JsonValue::String(s));
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::symbol_class()) {
        return Ok(JsonValue::String(ruby_ffi::sym_to_rust_string(val)));
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::array_class()) {
        let len = ruby_ffi::array_len(val);
        let mut vec = Vec::with_capacity(len);
        for i in 0..len {
            let item = ruby_ffi::array_entry(val, i);
            vec.push(ruby_to_json(item)?);
        }
        return Ok(JsonValue::Array(vec));
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::hash_class()) {
        let mut res: Result<Map<String, JsonValue>, String> = Ok(Map::new());
        let ptr = (&mut res as *mut Result<Map<String, JsonValue>, String>) as Value;
        ruby_ffi::hash_foreach(val, hash_collect_cb, ptr);
        return Ok(JsonValue::Object(res?));
    }
    // Fallback for custom objects (Time, ObjectId, ActiveSupport objects):
    // try `as_json`, then `to_s`.
    if ruby_ffi::value_truthy(ruby_ffi::funcallv(
        val,
        "respond_to?",
        &[ruby_ffi::funcallv(ruby_ffi::utf8_str_new("as_json"), "to_sym", &[])],
    )) {
        let as_j = ruby_ffi::funcallv(val, "as_json", &[]);
        if as_j != val {
            return ruby_to_json(as_j);
        }
    }
    let s = ruby_ffi::string_to_rust_string(ruby_ffi::funcallv(val, "to_s", &[]));
    Ok(JsonValue::String(s))
}

pub fn parse_json_bytes(bytes: &[u8]) -> Result<JsonValue, String> {
    serde_json::from_slice::<JsonValue>(bytes).map_err(|e| e.to_string())
}

pub fn generate_json_string(val: &JsonValue, pretty: bool) -> Result<String, String> {
    if pretty {
        serde_json::to_string_pretty(val).map_err(|e| e.to_string())
    } else {
        serde_json::to_string(val).map_err(|e| e.to_string())
    }
}

unsafe fn opt_symbolize_names(opts: Value) -> bool {
    if opts == QNIL || !ruby_ffi::is_kind_of(opts, ruby_ffi::hash_class()) {
        return false;
    }
    let sym_key = ruby_ffi::funcallv(ruby_ffi::utf8_str_new("symbolize_names"), "to_sym", &[]);
    let v = ruby_ffi::hash_aref(opts, sym_key);
    if v != QNIL {
        return ruby_ffi::value_truthy(v);
    }
    let str_key = ruby_ffi::utf8_str_new("symbolize_names");
    ruby_ffi::value_truthy(ruby_ffi::hash_aref(opts, str_key))
}

unsafe extern "C" fn rb_json_parse(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc < 1 || argc > 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "JSON.parse expects (source, opts = nil)",
        );
    }
    let bytes = ruby_ffi::string_to_bytes(*argv);
    let symbolize = if argc == 2 {
        opt_symbolize_names(*argv.add(1))
    } else {
        false
    };
    match parse_json_bytes(&bytes) {
        Ok(jv) => json_to_ruby(&jv, symbolize),
        Err(msg) => ruby_ffi::raise(parser_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_json_generate(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc < 1 || argc > 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "JSON.generate expects (obj, opts = nil)",
        );
    }
    match ruby_to_json(*argv).and_then(|jv| generate_json_string(&jv, false)) {
        Ok(s) => ruby_ffi::utf8_str_new(&s),
        Err(msg) => ruby_ffi::raise(generator_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_json_pretty_generate(
    argc: c_int,
    argv: *const Value,
    _recv: Value,
) -> Value {
    if argc < 1 || argc > 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "JSON.pretty_generate expects (obj, opts = nil)",
        );
    }
    match ruby_to_json(*argv).and_then(|jv| generate_json_string(&jv, true)) {
        Ok(s) => ruby_ffi::utf8_str_new(&s),
        Err(msg) => ruby_ffi::raise(generator_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_json_dump(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc < 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "JSON.dump expects (obj, ...)",
        );
    }
    match ruby_to_json(*argv).and_then(|jv| generate_json_string(&jv, false)) {
        Ok(s) => ruby_ffi::utf8_str_new(&s),
        Err(msg) => ruby_ffi::raise(generator_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_obj_to_json(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    match ruby_to_json(self_val).and_then(|jv| generate_json_string(&jv, false)) {
        Ok(s) => ruby_ffi::utf8_str_new(&s),
        Err(msg) => ruby_ffi::raise(generator_error_class(), &msg),
    }
}

pub fn register() {
    let std_err = ruby_ffi::exception_class("StandardError");
    let json_mod = ruby_ffi::define_module("JSON");
    std::mem::forget(GcPinned::new(json_mod));

    let json_err = ruby_ffi::define_class_under(json_mod, "JSONError", std_err);
    let parser_err = ruby_ffi::define_class_under(json_mod, "ParserError", json_err);
    let gen_err = ruby_ffi::define_class_under(json_mod, "GeneratorError", json_err);
    unsafe {
        JSON_ERROR_CLASS = json_err;
        PARSER_ERROR_CLASS = parser_err;
        GENERATOR_ERROR_CLASS = gen_err;
    }
    std::mem::forget(GcPinned::new(json_err));
    std::mem::forget(GcPinned::new(parser_err));
    std::mem::forget(GcPinned::new(gen_err));

    ruby_ffi::define_module_function(json_mod, "parse", rb_json_parse);
    ruby_ffi::define_module_function(json_mod, "load", rb_json_parse);
    ruby_ffi::define_module_function(json_mod, "generate", rb_json_generate);
    ruby_ffi::define_module_function(json_mod, "fast_generate", rb_json_generate);
    ruby_ffi::define_module_function(json_mod, "pretty_generate", rb_json_pretty_generate);
    ruby_ffi::define_module_function(json_mod, "dump", rb_json_dump);

    // Expose `#to_json` on Object so Hash/Array/String/Integer/etc. all respond cleanly.
    ruby_ffi::define_method(ruby_ffi::object_class(), "to_json", rb_obj_to_json);

    for feat in [
        "json",
        "json.rb",
        "json/ext",
        "json/ext.rb",
        "json/ext/parser",
        "json/ext/parser.so",
        "json/ext/generator",
        "json/ext/generator.so",
    ] {
        ruby_ffi::provide(feat);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_generate_nested_json() {
        let src = br#"{"name":"Railwork","v":2,"ok":true,"tags":["wasm","rails"],"meta":{"mem":64}}"#;
        let parsed = parse_json_bytes(src).unwrap();
        assert_eq!(parsed["name"], "Railwork");
        assert_eq!(parsed["v"], 2);
        assert_eq!(parsed["tags"][1], "rails");
        let out = generate_json_string(&parsed, false).unwrap();
        let reparsed = parse_json_bytes(out.as_bytes()).unwrap();
        assert_eq!(parsed, reparsed);
    }

    #[test]
    fn invalid_json_returns_err() {
        assert!(parse_json_bytes(br#"{"unclosed":"#).is_err());
    }
}
