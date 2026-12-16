//! Native `Railwork::BSON` extension backed by the Rust `bson` crate.
//!
//! Exposes:
//!  - `Railwork::BSON.serialize(hash) -> binary String`
//!  - `Railwork::BSON.deserialize(bytes) -> Hash`
//!  - `Railwork::BSON::ObjectId` (12-byte Mongo ObjectId)
//!  - `Railwork::BSON::Binary` (binary data + subtype)
//!  - `Railwork::BSON::Decimal128` (128-bit IEEE 754-2008 decimal)

use crate::ruby_ffi::{self, GcPinned, Value, QFALSE, QNIL, QTRUE, ST_CONTINUE};
use bson::oid::ObjectId;
use bson::{Binary, Bson, DateTime as BsonDateTime, Decimal128, Document};
use std::ffi::c_int;
use std::str::FromStr;

static mut BSON_MOD: Value = QNIL;
static mut OBJECT_ID_CLASS: Value = QNIL;
static mut BINARY_CLASS: Value = QNIL;
static mut DECIMAL128_CLASS: Value = QNIL;

fn oid_class() -> Value {
    unsafe { OBJECT_ID_CLASS }
}

fn binary_class() -> Value {
    unsafe { BINARY_CLASS }
}

fn decimal128_class() -> Value {
    unsafe { DECIMAL128_CLASS }
}

pub fn bson_doc_to_ruby(doc: &Document) -> Value {
    let hash = ruby_ffi::hash_new();
    let pinned = GcPinned::new(hash);
    for (k, v) in doc.iter() {
        let key_v = GcPinned::new(ruby_ffi::utf8_str_new(k));
        let val_v = bson_to_ruby(v);
        ruby_ffi::hash_aset(pinned.get(), key_v.get(), val_v);
    }
    pinned.get()
}

pub fn bson_to_ruby(val: &Bson) -> Value {
    match val {
        Bson::Null | Bson::Undefined => QNIL,
        Bson::Boolean(true) => QTRUE,
        Bson::Boolean(false) => QFALSE,
        Bson::Int32(i) => ruby_ffi::int_from_i64(*i as i64),
        Bson::Int64(i) => ruby_ffi::int_from_i64(*i),
        Bson::Double(f) => ruby_ffi::float_new(*f),
        Bson::String(s) => ruby_ffi::utf8_str_new(s),
        Bson::Array(items) => {
            let ary = ruby_ffi::array_new_capa(items.len());
            let pinned = GcPinned::new(ary);
            for item in items {
                let rv = bson_to_ruby(item);
                ruby_ffi::array_push(pinned.get(), rv);
            }
            pinned.get()
        }
        Bson::Document(doc) => bson_doc_to_ruby(doc),
        Bson::DateTime(dt) => {
            let millis = dt.timestamp_millis();
            let secs = millis.div_euclid(1000);
            let nsec = (millis.rem_euclid(1000) * 1_000_000) as i32;
            ruby_ffi::time_nano_new(secs, nsec)
        }
        Bson::ObjectId(oid) => {
            let bytes = ruby_ffi::string_from_bytes(&oid.bytes());
            ruby_ffi::funcallv(oid_class(), "from_bytes", &[bytes])
        }
        Bson::Binary(bin) => {
            let data = ruby_ffi::string_from_bytes(&bin.bytes);
            let pinned = GcPinned::new(data);
            let sub = ruby_ffi::fixnum_from_i64(u8::from(bin.subtype) as i64);
            ruby_ffi::funcallv(binary_class(), "new", &[pinned.get(), sub])
        }
        Bson::Decimal128(dec) => {
            let s = ruby_ffi::utf8_str_new(&dec.to_string());
            ruby_ffi::funcallv(decimal128_class(), "from_string", &[s])
        }
        other => ruby_ffi::utf8_str_new(&other.to_string()),
    }
}

unsafe extern "C" fn bson_hash_cb(key: Value, val: Value, arg: Value) -> c_int {
    let out_ptr = arg as *mut Result<Document, String>;
    let doc = match &mut *out_ptr {
        Ok(d) => d,
        Err(_) => return ruby_ffi::ST_STOP,
    };
    let key_str = if ruby_ffi::is_kind_of(key, ruby_ffi::symbol_class()) {
        ruby_ffi::sym_to_rust_string(key)
    } else {
        ruby_ffi::string_to_rust_string(key)
    };
    match ruby_to_bson(val) {
        Ok(bv) => {
            doc.insert(key_str, bv);
            ST_CONTINUE
        }
        Err(e) => {
            *out_ptr = Err(e);
            ruby_ffi::ST_STOP
        }
    }
}

pub fn ruby_to_bson_doc(val: Value) -> Result<Document, String> {
    if !ruby_ffi::is_kind_of(val, ruby_ffi::hash_class()) {
        return Err("expected a Hash for BSON document".to_string());
    }
    let mut res: Result<Document, String> = Ok(Document::new());
    let ptr = (&mut res as *mut Result<Document, String>) as Value;
    ruby_ffi::hash_foreach(val, bson_hash_cb, ptr);
    res
}

pub fn ruby_to_bson(val: Value) -> Result<Bson, String> {
    if val == QNIL {
        return Ok(Bson::Null);
    }
    if val == QTRUE {
        return Ok(Bson::Boolean(true));
    }
    if val == QFALSE {
        return Ok(Bson::Boolean(false));
    }
    if ruby_ffi::is_fixnum(val) {
        let i = ruby_ffi::fixnum_to_i64(val);
        return if (i32::MIN as i64..=i32::MAX as i64).contains(&i) {
            Ok(Bson::Int32(i as i32))
        } else {
            Ok(Bson::Int64(i))
        };
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::integer_class()) {
        let i = ruby_ffi::num_to_i64(val);
        return if (i32::MIN as i64..=i32::MAX as i64).contains(&i) {
            Ok(Bson::Int32(i as i32))
        } else {
            Ok(Bson::Int64(i))
        };
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::float_class()) {
        return Ok(Bson::Double(ruby_ffi::num_to_f64(val)));
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::string_class()) {
        let bytes = ruby_ffi::string_to_bytes(val);
        return match std::str::from_utf8(&bytes) {
            Ok(s) => Ok(Bson::String(s.to_string())),
            Err(_) => Ok(Bson::Binary(Binary {
                subtype: bson::spec::BinarySubtype::Generic,
                bytes,
            })),
        };
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::symbol_class()) {
        return Ok(Bson::String(ruby_ffi::sym_to_rust_string(val)));
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::time_class()) {
        let sec_v = ruby_ffi::funcallv(val, "to_i", &[]);
        let nsec_v = ruby_ffi::funcallv(val, "nsec", &[]);
        let secs = ruby_ffi::num_to_i64(sec_v);
        let nsec = ruby_ffi::num_to_i64(nsec_v);
        let millis = secs.saturating_mul(1000).saturating_add(nsec / 1_000_000);
        return Ok(Bson::DateTime(BsonDateTime::from_millis(millis)));
    }
    if oid_class() != QNIL && ruby_ffi::is_kind_of(val, oid_class()) {
        let raw = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(val, "@bytes"));
        let arr: [u8; 12] = raw
            .try_into()
            .map_err(|_| "invalid ObjectId bytes".to_string())?;
        return Ok(Bson::ObjectId(ObjectId::from_bytes(arr)));
    }
    if binary_class() != QNIL && ruby_ffi::is_kind_of(val, binary_class()) {
        let bytes = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(val, "@data"));
        let sub_v = ruby_ffi::iv_get(val, "@subtype");
        let sub = if ruby_ffi::is_fixnum(sub_v) {
            ruby_ffi::fixnum_to_i64(sub_v) as u8
        } else {
            0
        };
        return Ok(Bson::Binary(Binary {
            subtype: bson::spec::BinarySubtype::from(sub),
            bytes,
        }));
    }
    if decimal128_class() != QNIL && ruby_ffi::is_kind_of(val, decimal128_class()) {
        let s = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(val, "@value"));
        let dec = Decimal128::from_str(&s).map_err(|e| e.to_string())?;
        return Ok(Bson::Decimal128(dec));
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::array_class()) {
        let len = ruby_ffi::array_len(val);
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            out.push(ruby_to_bson(ruby_ffi::array_entry(val, i))?);
        }
        return Ok(Bson::Array(out));
    }
    if ruby_ffi::is_kind_of(val, ruby_ffi::hash_class()) {
        return Ok(Bson::Document(ruby_to_bson_doc(val)?));
    }
    let s = ruby_ffi::string_to_rust_string(ruby_ffi::funcallv(val, "to_s", &[]));
    Ok(Bson::String(s))
}

pub fn serialize_document(doc: &Document) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    doc.to_writer(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn deserialize_document(bytes: &[u8]) -> Result<Document, String> {
    Document::from_reader(bytes).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Ruby callbacks
// ---------------------------------------------------------------------------

unsafe extern "C" fn rb_bson_serialize(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::BSON.serialize expects (hash)",
        );
    }
    let doc = match ruby_to_bson_doc(*argv) {
        Ok(d) => d,
        Err(msg) => ruby_ffi::raise(ruby_ffi::exception_class("TypeError"), &msg),
    };
    match serialize_document(&doc) {
        Ok(bytes) => ruby_ffi::string_from_bytes(&bytes),
        Err(msg) => ruby_ffi::raise(ruby_ffi::exception_class("RuntimeError"), &msg),
    }
}

unsafe extern "C" fn rb_bson_deserialize(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Railwork::BSON.deserialize expects (bytes)",
        );
    }
    let bytes = ruby_ffi::string_to_bytes(*argv);
    match deserialize_document(&bytes) {
        Ok(doc) => bson_doc_to_ruby(&doc),
        Err(msg) => ruby_ffi::raise(ruby_ffi::exception_class("RuntimeError"), &msg),
    }
}

unsafe extern "C" fn rb_oid_init(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    let oid = if argc == 0 || *argv == QNIL {
        ObjectId::new()
    } else {
        let s = ruby_ffi::string_to_rust_string(*argv);
        match ObjectId::parse_str(&s) {
            Ok(o) => o,
            Err(e) => ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), &e.to_string()),
        }
    };
    ruby_ffi::iv_set(self_val, "@bytes", ruby_ffi::string_from_bytes(&oid.bytes()));
    self_val
}

unsafe extern "C" fn rb_oid_from_string(argc: c_int, argv: *const Value, klass: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "ObjectId.from_string expects (hex)",
        );
    }
    ruby_ffi::funcallv(klass, "new", &[*argv])
}

unsafe extern "C" fn rb_oid_from_bytes(argc: c_int, argv: *const Value, klass: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "ObjectId.from_bytes expects (bytes)",
        );
    }
    let raw = ruby_ffi::string_to_bytes(*argv);
    if raw.len() != 12 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "ObjectId bytes must be 12 bytes",
        );
    }
    let obj = ruby_ffi::funcallv(klass, "allocate", &[]);
    ruby_ffi::iv_set(obj, "@bytes", ruby_ffi::string_from_bytes(&raw));
    obj
}

unsafe extern "C" fn rb_oid_to_s(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    let raw = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@bytes"));
    let hex: String = raw.iter().map(|b| format!("{:02x}", b)).collect();
    ruby_ffi::utf8_str_new(&hex)
}

unsafe extern "C" fn rb_oid_bytes(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_get(self_val, "@bytes")
}

unsafe extern "C" fn rb_oid_eq(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 || !ruby_ffi::is_kind_of(*argv, oid_class()) {
        return QFALSE;
    }
    let a = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@bytes"));
    let b = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(*argv, "@bytes"));
    ruby_ffi::bool_to_value(a == b)
}

unsafe extern "C" fn rb_oid_hash(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    let b = ruby_ffi::iv_get(self_val, "@bytes");
    ruby_ffi::funcallv(b, "hash", &[])
}

unsafe extern "C" fn rb_oid_generation_time(
    _argc: c_int,
    _argv: *const Value,
    self_val: Value,
) -> Value {
    let raw = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@bytes"));
    if raw.len() < 4 {
        return QNIL;
    }
    let ts = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as i64;
    ruby_ffi::time_nano_new(ts, 0)
}

unsafe extern "C" fn rb_bin_init(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc < 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "BSON::Binary.new expects (data, subtype = 0)",
        );
    }
    let sub = if argc >= 2 && *argv.add(1) != QNIL {
        ruby_ffi::fixnum_arg(argv, 1)
    } else {
        0
    };
    ruby_ffi::iv_set(self_val, "@data", *argv);
    ruby_ffi::iv_set(self_val, "@subtype", ruby_ffi::fixnum_from_i64(sub));
    self_val
}

unsafe extern "C" fn rb_bin_data(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_get(self_val, "@data")
}

unsafe extern "C" fn rb_bin_subtype(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_get(self_val, "@subtype")
}

unsafe extern "C" fn rb_dec_init(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "BSON::Decimal128.new expects (value)",
        );
    }
    let s = ruby_ffi::string_to_rust_string(*argv);
    if Decimal128::from_str(&s).is_err() {
        ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "invalid Decimal128");
    }
    ruby_ffi::iv_set(self_val, "@value", ruby_ffi::utf8_str_new(&s));
    self_val
}

unsafe extern "C" fn rb_dec_from_string(argc: c_int, argv: *const Value, klass: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Decimal128.from_string expects (str)",
        );
    }
    ruby_ffi::funcallv(klass, "new", &[*argv])
}

unsafe extern "C" fn rb_dec_to_s(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_get(self_val, "@value")
}

unsafe extern "C" fn rb_dec_to_f(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    let s = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@value"));
    let f = s.parse::<f64>().unwrap_or(0.0);
    ruby_ffi::float_new(f)
}

pub fn register(railwork_mod: Value) {
    let obj = ruby_ffi::object_class();
    let bson_mod = ruby_ffi::define_module_under(railwork_mod, "BSON");
    unsafe { BSON_MOD = bson_mod };
    std::mem::forget(GcPinned::new(bson_mod));

    ruby_ffi::define_module_function(bson_mod, "serialize", rb_bson_serialize);
    ruby_ffi::define_module_function(bson_mod, "deserialize", rb_bson_deserialize);

    let oid = ruby_ffi::define_class_under(bson_mod, "ObjectId", obj);
    unsafe { OBJECT_ID_CLASS = oid };
    std::mem::forget(GcPinned::new(oid));
    ruby_ffi::define_method(oid, "initialize", rb_oid_init);
    ruby_ffi::define_singleton_method(oid, "from_string", rb_oid_from_string);
    ruby_ffi::define_singleton_method(oid, "from_bytes", rb_oid_from_bytes);
    ruby_ffi::define_method(oid, "to_s", rb_oid_to_s);
    ruby_ffi::define_method(oid, "as_json", rb_oid_to_s);
    ruby_ffi::define_method(oid, "bytes", rb_oid_bytes);
    ruby_ffi::define_method(oid, "==", rb_oid_eq);
    ruby_ffi::define_method(oid, "eql?", rb_oid_eq);
    ruby_ffi::define_method(oid, "hash", rb_oid_hash);
    ruby_ffi::define_method(oid, "generation_time", rb_oid_generation_time);

    let bin = ruby_ffi::define_class_under(bson_mod, "Binary", obj);
    unsafe { BINARY_CLASS = bin };
    std::mem::forget(GcPinned::new(bin));
    ruby_ffi::define_method(bin, "initialize", rb_bin_init);
    ruby_ffi::define_method(bin, "data", rb_bin_data);
    ruby_ffi::define_method(bin, "subtype", rb_bin_subtype);

    let dec = ruby_ffi::define_class_under(bson_mod, "Decimal128", obj);
    unsafe { DECIMAL128_CLASS = dec };
    std::mem::forget(GcPinned::new(dec));
    ruby_ffi::define_method(dec, "initialize", rb_dec_init);
    ruby_ffi::define_singleton_method(dec, "from_string", rb_dec_from_string);
    ruby_ffi::define_method(dec, "to_s", rb_dec_to_s);
    ruby_ffi::define_method(dec, "to_f", rb_dec_to_f);

    if !ruby_ffi::const_defined(obj, "BSON") {
        ruby_ffi::define_const(obj, "BSON", bson_mod);
    }
    ruby_ffi::provide("bson");
    ruby_ffi::provide("bson.rb");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bson_round_trip_all_types() {
        let mut doc = Document::new();
        let oid = ObjectId::new();
        doc.insert("_id", oid);
        doc.insert("title", "hello");
        doc.insert("count", 42i32);
        doc.insert("big", 9_000_000_000i64);
        doc.insert("score", 3.5f64);
        doc.insert("ok", true);
        doc.insert("empty", Bson::Null);
        doc.insert("tags", vec![Bson::String("a".into()), Bson::Int32(2)]);
        doc.insert("bin", Binary {
            subtype: bson::spec::BinarySubtype::Generic,
            bytes: vec![1, 2, 3, 4],
        });
        doc.insert("dec", Decimal128::from_str("123.45").unwrap());
        doc.insert("created_at", BsonDateTime::from_millis(1_700_000_000_123));

        let raw = serialize_document(&doc).unwrap();
        let decoded = deserialize_document(&raw).unwrap();
        assert_eq!(decoded, doc);
    }
}
