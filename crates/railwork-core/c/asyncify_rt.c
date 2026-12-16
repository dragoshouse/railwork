/*
 * Railwork standalone C Asyncify runtime matching CRuby 3.3 wasm/setjmp.c &
 * wasm/runtime.c symbols.
 *
 * When linking against ruby.wasm's `libruby-static.a`, CRuby already provides
 * compiled `runtime.o`, `setjmp.o`, `fiber.o`, and `machine.o`. This C runtime
 * mirrors those exact ABI definitions with `__attribute__((weak))` so it can
 * either serve as a standalone fallback when building with `WASI_SDK_PATH`
 * (`RAILWORK_COMPILE_ASYNCIFY_C=1`) or link cleanly alongside `libruby-static.a`.
 *
 * Post-processing with `wasm-opt --asyncify --pass-arg=asyncify-ignore-imports`
 * lowers all `asyncify::*` intrinsics into internal Wasm globals, leaving zero
 * host asyncify imports.
 */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifndef WASM_SETJMP_STACK_BUFFER_SIZE
#define WASM_SETJMP_STACK_BUFFER_SIZE 24576
#endif

__attribute__((import_module("asyncify"), import_name("start_unwind")))
void asyncify_start_unwind(void *buf);

__attribute__((import_module("asyncify"), import_name("stop_unwind")))
void asyncify_stop_unwind(void);

__attribute__((import_module("asyncify"), import_name("start_rewind")))
void asyncify_start_rewind(void *buf);

__attribute__((import_module("asyncify"), import_name("stop_rewind")))
void asyncify_stop_rewind(void);

struct railwork_asyncify_buf {
    void *top;
    void *end;
    uint8_t buffer[WASM_SETJMP_STACK_BUFFER_SIZE];
};

typedef struct {
    struct railwork_asyncify_buf setjmp_buf;
    struct railwork_asyncify_buf *longjmp_buf_ptr;
    void *dst_buf_top;
    int payload;
    int state;
} railwork_jmp_buf;

enum railwork_jmp_state {
    RW_JMP_INITIALIZED = 0,
    RW_JMP_CAPTURING = 1,
    RW_JMP_CAPTURED = 2,
    RW_JMP_RETURNING = 3,
};

__attribute__((weak))
void *rb_asyncify_unwind_buf = NULL;

static railwork_jmp_buf *rw_active_jmpbuf = NULL;
static struct railwork_asyncify_buf rw_tmp_longjmp_buf;

static void rw_buf_init(struct railwork_asyncify_buf *buf) {
    buf->top = &buf->buffer[0];
    buf->end = &buf->buffer[WASM_SETJMP_STACK_BUFFER_SIZE];
}

__attribute__((weak, noinline))
int _rb_wasm_setjmp_internal(railwork_jmp_buf *env) {
    switch (env->state) {
    case RW_JMP_INITIALIZED:
        env->state = RW_JMP_CAPTURING;
        env->payload = 0;
        env->longjmp_buf_ptr = NULL;
        rw_active_jmpbuf = env;
        rw_buf_init(&env->setjmp_buf);
        rb_asyncify_unwind_buf = &env->setjmp_buf;
        asyncify_start_unwind(&env->setjmp_buf);
        return -1;
    case RW_JMP_CAPTURING:
        asyncify_stop_rewind();
        env->state = RW_JMP_CAPTURED;
        rw_active_jmpbuf = NULL;
        return 0;
    case RW_JMP_RETURNING:
        asyncify_stop_rewind();
        env->state = RW_JMP_CAPTURED;
        rw_active_jmpbuf = NULL;
        return env->payload;
    default:
        __builtin_trap();
    }
    return 0;
}

__attribute__((weak))
void _rb_wasm_longjmp(railwork_jmp_buf *env, int value) {
    if (env->state != RW_JMP_CAPTURED || value == 0) {
        __builtin_trap();
    }
    env->state = RW_JMP_RETURNING;
    env->payload = value;
    env->longjmp_buf_ptr = &rw_tmp_longjmp_buf;
    rw_active_jmpbuf = env;
    rw_buf_init(env->longjmp_buf_ptr);
    rb_asyncify_unwind_buf = env->longjmp_buf_ptr;
    asyncify_start_unwind(env->longjmp_buf_ptr);
}

__attribute__((weak))
void *rb_wasm_handle_jmp_unwind(void) {
    if (!rw_active_jmpbuf) {
        return NULL;
    }
    if (rw_active_jmpbuf->state == RW_JMP_CAPTURING) {
        rw_active_jmpbuf->dst_buf_top = rw_active_jmpbuf->setjmp_buf.top;
    } else if (rw_active_jmpbuf->state == RW_JMP_RETURNING) {
        rw_active_jmpbuf->setjmp_buf.top = rw_active_jmpbuf->dst_buf_top;
    } else {
        __builtin_trap();
    }
    return &rw_active_jmpbuf->setjmp_buf;
}

__attribute__((weak))
void *rb_wasm_handle_scan_unwind(void) {
    return NULL;
}

__attribute__((weak))
void *rb_wasm_handle_fiber_unwind(void (**new_fiber_entry)(void *, void *),
                                  void **arg0, void **arg1, bool *is_new_fiber_started) {
    (void)new_fiber_entry;
    (void)arg0;
    (void)arg1;
    if (is_new_fiber_started) {
        *is_new_fiber_started = false;
    }
    return NULL;
}

__attribute__((weak))
int rb_wasm_rt_start(int (*main_fn)(int argc, char **argv), int argc, char **argv) {
    int result = 0;
    void *asyncify_buf = NULL;
    bool new_fiber_started = false;
    void *arg0 = NULL;
    void *arg1 = NULL;
    void (*fiber_entry_point)(void *, void *) = NULL;

    for (;;) {
        if (fiber_entry_point) {
            fiber_entry_point(arg0, arg1);
        } else {
            result = main_fn(argc, argv);
        }

        if (rb_asyncify_unwind_buf == NULL) {
            break;
        }

        rb_asyncify_unwind_buf = NULL;
        asyncify_stop_unwind();

        if ((asyncify_buf = rb_wasm_handle_jmp_unwind()) != NULL) {
            asyncify_start_rewind(asyncify_buf);
            continue;
        }
        if ((asyncify_buf = rb_wasm_handle_scan_unwind()) != NULL) {
            asyncify_start_rewind(asyncify_buf);
            continue;
        }

        asyncify_buf = rb_wasm_handle_fiber_unwind(&fiber_entry_point, &arg0, &arg1, &new_fiber_started);
        if (asyncify_buf) {
            asyncify_start_rewind(asyncify_buf);
            continue;
        } else if (new_fiber_started) {
            continue;
        }
        break;
    }
    return result;
}
