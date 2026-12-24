use super::*;
extern "C" {
    // --- interpreter lifecycle -------------------------------------------
    pub(crate) fn ruby_init();
    #[allow(dead_code)]
    pub(crate) fn ruby_init_loadpath();
    pub(crate) fn ruby_options(argc: c_int, argv: *mut *mut c_char) -> *mut c_void;
    pub(crate) fn ruby_cleanup(exitcode: c_int) -> c_int;

    // --- GC ---------------------------------------------------------------
    #[cfg(not(railwork_header_bindings))]
    pub(crate) fn rb_gc_register_address(addr: *mut Value);
    #[cfg(not(railwork_header_bindings))]
    pub(crate) fn rb_gc_unregister_address(addr: *mut Value);
    pub(crate) fn rb_gc_enable() -> Value;

    // --- dispatch & exceptions --------------------------------------------
    pub(crate) fn rb_protect(
        func: unsafe extern "C" fn(*mut c_void) -> Value,
        data: *mut c_void,
        state: *mut c_int,
    ) -> Value;
    pub(crate) fn rb_funcallv(recv: Value, mid: Id, argc: c_int, argv: *const Value) -> Value;
    pub(crate) fn rb_eval_string_protect(code: *const c_char, state: *mut c_int) -> Value;
    pub(crate) fn rb_require(fname: *const c_char) -> Value;
    #[allow(dead_code)]
    pub(crate) fn rb_provide(feature: *const c_char);
    pub(crate) fn rb_encdb_declare(name: *const c_char);
    pub(crate) fn rb_encdb_dummy(name: *const c_char) -> c_int;
    pub(crate) fn rb_encdb_alias(alias: *const c_char, orig: *const c_char) -> c_int;
    pub(crate) fn rb_errinfo() -> Value;
    pub(crate) fn rb_set_errinfo(err: Value);

    // --- definition & introspection ---------------------------------------
    pub(crate) fn rb_define_module(name: *const c_char) -> Value;
    pub(crate) fn rb_define_module_under(outer: Value, name: *const c_char) -> Value;
    pub(crate) fn rb_define_class(name: *const c_char, super_klass: Value) -> Value;
    pub(crate) fn rb_define_class_under(outer: Value, name: *const c_char, super_klass: Value) -> Value;
    pub(crate) fn rb_define_module_function(
        module: Value,
        name: *const c_char,
        func: RubyMethod,
        arity: c_int,
    );
    pub(crate) fn rb_define_method(klass: Value, name: *const c_char, func: RubyMethod, arity: c_int);
    pub(crate) fn rb_define_singleton_method(obj: Value, name: *const c_char, func: RubyMethod, arity: c_int);
    pub(crate) fn rb_define_const(module: Value, name: *const c_char, val: Value);
    pub(crate) fn rb_intern(name: *const c_char) -> Id;
    pub(crate) fn rb_const_get(klass: Value, id: Id) -> Value;
    pub(crate) fn rb_const_defined(klass: Value, id: Id) -> c_int;
    pub(crate) fn rb_iv_get(obj: Value, name: *const c_char) -> Value;
    pub(crate) fn rb_iv_set(obj: Value, name: *const c_char, val: Value) -> Value;
    pub(crate) fn rb_gv_get(name: *const c_char) -> Value;
    pub(crate) fn rb_obj_is_kind_of(obj: Value, klass: Value) -> Value;
    pub(crate) fn rb_raise(exc: Value, fmt: *const c_char, ...) -> !;

    // --- strings & symbols ------------------------------------------------
    pub(crate) fn rb_str_new(ptr: *const c_char, len: c_long) -> Value;
    pub(crate) fn rb_utf8_str_new(ptr: *const c_char, len: c_long) -> Value;
    pub(crate) fn rb_str_new_cstr(ptr: *const c_char) -> Value;
    pub(crate) fn rb_string_value_ptr(v: *mut Value) -> *const c_char;
    pub(crate) fn rb_str_bytesize(v: Value) -> Value;
    pub(crate) fn rb_obj_as_string(v: Value) -> Value;
    pub(crate) fn rb_sym2str(sym: Value) -> Value;
    pub(crate) fn rb_id2name(id: Id) -> *const c_char;

    // --- numbers & time ---------------------------------------------------
    pub(crate) fn rb_float_new(d: c_double) -> Value;
    pub(crate) fn rb_ll2inum(v: i64) -> Value;
    pub(crate) fn rb_num2ll(v: Value) -> i64;
    pub(crate) fn rb_num2dbl(v: Value) -> c_double;
    pub(crate) fn rb_time_nano_new(sec: i64, nsec: c_long) -> Value;

    // --- containers -------------------------------------------------------
    pub(crate) fn rb_ary_new() -> Value;
    pub(crate) fn rb_ary_new_capa(capa: c_long) -> Value;
    pub(crate) fn rb_ary_push(ary: Value, item: Value) -> Value;
    pub(crate) fn rb_ary_entry(ary: Value, offset: c_long) -> Value;
    pub(crate) fn rb_hash_new() -> Value;
    pub(crate) fn rb_hash_aref(hash: Value, key: Value) -> Value;
    pub(crate) fn rb_hash_aset(hash: Value, key: Value, val: Value) -> Value;
    pub(crate) fn rb_hash_foreach(hash: Value, func: HashForeachCb, farg: Value);

    // --- core classes & exceptions ----------------------------------------
    pub(crate) static rb_cObject: Value;
    pub(crate) static rb_cHash: Value;
    pub(crate) static rb_cArray: Value;
    pub(crate) static rb_cString: Value;
    pub(crate) static rb_cSymbol: Value;
    pub(crate) static rb_cInteger: Value;
    pub(crate) static rb_cFloat: Value;
    pub(crate) static rb_cTime: Value;
    pub(crate) static rb_eStandardError: Value;
    pub(crate) static rb_eArgError: Value;
    pub(crate) static rb_eRuntimeError: Value;
    pub(crate) static rb_eIOError: Value;
    pub(crate) static rb_eTypeError: Value;
    pub(crate) static rb_eRangeError: Value;
}
