//! Build script for railwork-core.
//!
//! Responsibilities:
//!  1. Link prebuilt static CRuby (`libruby.a` / `libruby-static.a`) for
//!     `wasm32-wasip1` using direct `rust-lld` arguments.
//!  2. Optionally compile `c/asyncify_rt.c` when `RAILWORK_COMPILE_ASYNCIFY_C=1`
//!     and `WASI_SDK_PATH` are provided.
//!  3. Pack `$RAILWORK_VFS_DIR` + workspace `gems/railwork/lib` into
//!     `OUT_DIR/vfs_data.rs` compiled into `.rodata`.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../vfs_policy.rs"]
mod vfs_policy;

fn main() {
    println!("cargo:rerun-if-env-changed=RAILWORK_LIBRUBY_DIR");
    println!("cargo:rerun-if-env-changed=RAILWORK_VFS_DIR");
    println!("cargo:rerun-if-env-changed=RAILWORK_WASI_SYSROOT");
    println!("cargo:rerun-if-env-changed=RAILWORK_STACK_SIZE");
    println!("cargo:rerun-if-env-changed=RAILWORK_COMPILE_ASYNCIFY_C");
    println!("cargo:rerun-if-env-changed=WASI_SDK_PATH");
    println!("cargo:rerun-if-changed=c/asyncify_rt.c");
    println!("cargo:rerun-if-changed=../vfs_policy.rs");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set by cargo"));
    let target = env::var("TARGET").unwrap_or_default();

    maybe_compile_asyncify_c(&out_dir, &target);
    link_libruby(&target);
    let entries = collect_vfs_entries();
    write_vfs_table(&out_dir, &entries);
}

fn maybe_compile_asyncify_c(out_dir: &Path, target: &str) {
    if !target.starts_with("wasm32") {
        return;
    }
    if env::var("RAILWORK_COMPILE_ASYNCIFY_C").ok().as_deref() != Some("1") {
        return;
    }
    let sdk = match env::var("WASI_SDK_PATH") {
        Ok(p) if !p.is_empty() => PathBuf::from(p),
        _ => return,
    };
    let clang = sdk.join("bin").join(if cfg!(windows) { "clang.exe" } else { "clang" });
    let ar = sdk.join("bin").join(if cfg!(windows) { "llvm-ar.exe" } else { "llvm-ar" });
    if !clang.exists() || !ar.exists() {
        return;
    }
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let src = manifest_dir.join("c/asyncify_rt.c");
    let obj = out_dir.join("asyncify_rt.o");
    let lib = out_dir.join("librailwork_asyncify_rt.a");

    let status = Command::new(&clang)
        .args(["--target=wasm32-wasip1", "-O2", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .status()
        .expect("invoke wasi-sdk clang");
    assert!(status.success(), "wasi-sdk clang failed on asyncify_rt.c");

    let status = Command::new(&ar)
        .arg("rcs")
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("invoke llvm-ar");
    assert!(status.success(), "llvm-ar failed on asyncify_rt.o");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=railwork_asyncify_rt");
}

fn link_libruby(target: &str) {
    if !target.starts_with("wasm32") {
        return;
    }
    let lib_dir = env::var("RAILWORK_LIBRUBY_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
                .join("../../vendor/ruby-wasm/usr/local/lib")
        });

    let candidates = ["libruby.a", "libruby-static.a"];
    let found = candidates.iter().find_map(|name| {
        let p = lib_dir.join(name);
        if p.exists() {
            Some(name.to_string())
        } else {
            None
        }
    });

    if let Some(archive) = found {
        let stem = archive.trim_end_matches(".a");
        println!("cargo:rustc-link-search=native={}", lib_dir.display());
        println!(
            "cargo:rustc-link-lib=static={}",
            stem.trim_start_matches("lib")
        );

        for sym in EXPORTED_SYMBOLS {
            println!("cargo:rustc-link-arg=--export={}", sym);
        }

        // Reserve compact linear-memory C stack for CRuby + Asyncify unwind/rewind.
        let stack_size = env::var("RAILWORK_STACK_SIZE").unwrap_or_else(|_| "524288".to_string());
        println!("cargo:rustc-link-arg=--stack-first");
        println!("cargo:rustc-link-arg=-z");
        println!("cargo:rustc-link-arg=stack-size={}", stack_size);

        // Contract Lock v2 host imports: tell wasm-ld to turn these symbols into imports.
        let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
        let undefined_file = out_dir.join("host-undefined-symbols.txt");
        fs::write(
            &undefined_file,
            [
                "host_crypto_op",
                "host_random_bytes",
                "host_tcp_connect",
                "host_tcp_start_tls",
                "host_tcp_write",
                "host_tcp_read",
                "host_tcp_close",
                "host_http_fetch",
                "host_d1_exec",
                "host_kv_get",
                "host_kv_put",
                "host_queue_send",
                "host_fd_write",
                "host_time_ns",
                "host_proc_exit",
            ]
            .join("\n")
                + "\n",
        )
        .expect("write host undefined symbols file");
        println!(
            "cargo:rustc-link-arg=--allow-undefined-file={}",
            undefined_file.display()
        );

        for sym in WASI_WRAP_SYMBOLS {
            println!("cargo:rustc-link-arg=--wrap={}", sym);
        }

        // Strip unreachable CRuby object sections so V8 compilation & binary size stay small.
        println!("cargo:rustc-link-arg=--gc-sections");
    } else {
        panic!(
            "railwork-core: no libruby.a / libruby-static.a found in {}. \
             Set RAILWORK_LIBRUBY_DIR to the `usr/local/lib` directory of a \
             ruby.wasm wasm32-wasip1 release archive.",
            lib_dir.display()
        );
    }
}

const WASI_WRAP_SYMBOLS: &[&str] = &[
    "__wasi_args_get",
    "__wasi_args_sizes_get",
    "__wasi_clock_res_get",
    "__wasi_clock_time_get",
    "__wasi_environ_get",
    "__wasi_environ_sizes_get",
    "__wasi_fd_advise",
    "__wasi_fd_close",
    "__wasi_fd_datasync",
    "__wasi_fd_fdstat_get",
    "__wasi_fd_fdstat_set_flags",
    "__wasi_fd_filestat_get",
    "__wasi_fd_filestat_set_size",
    "__wasi_fd_pread",
    "__wasi_fd_prestat_dir_name",
    "__wasi_fd_prestat_get",
    "__wasi_fd_pwrite",
    "__wasi_fd_read",
    "__wasi_fd_readdir",
    "__wasi_fd_renumber",
    "__wasi_fd_seek",
    "__wasi_fd_sync",
    "__wasi_fd_tell",
    "__wasi_fd_write",
    "__wasi_path_create_directory",
    "__wasi_path_filestat_get",
    "__wasi_path_filestat_set_times",
    "__wasi_path_link",
    "__wasi_path_open",
    "__wasi_path_readlink",
    "__wasi_path_remove_directory",
    "__wasi_path_rename",
    "__wasi_path_symlink",
    "__wasi_path_unlink_file",
    "__wasi_poll_oneoff",
    "__wasi_proc_exit",
    "__wasi_random_get",
    "__wasi_sched_yield",
];

const EXPORTED_SYMBOLS: &[&str] = &[
    "__wasm_call_ctors",
    "rb_wasm_rt_start",
    "rb_wasm_handle_jmp_unwind",
    "rb_wasm_handle_scan_unwind",
    "rb_wasm_handle_fiber_unwind",
    "rb_asyncify_unwind_buf",
];

fn collect_vfs_entries() -> BTreeMap<String, PathBuf> {
    let mut map: BTreeMap<String, PathBuf> = BTreeMap::new();

    if let Ok(dir) = env::var("RAILWORK_VFS_DIR") {
        let root = PathBuf::from(&dir);
        if root.is_dir() {
            println!("cargo:rerun-if-changed={}", root.display());
            walk(&root, &root, "/", &mut map);
        } else {
            println!(
                "cargo:warning=RAILWORK_VFS_DIR={} is not a directory; VFS will only contain the gem tree",
                dir
            );
        }
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let gem_lib = manifest_dir.join("../../gems/railwork/lib");
    if gem_lib.is_dir() {
        println!("cargo:rerun-if-changed={}", gem_lib.display());
        walk(&gem_lib, &gem_lib, "/gems/railwork/lib/", &mut map);
    }

    map
}

fn walk(root: &Path, dir: &Path, mount: &str, out: &mut BTreeMap<String, PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .and_then(|entries| entries.collect::<Result<Vec<_>, _>>())
        .unwrap_or_else(|e| panic!("cannot inspect VFS directory {}: {e}", dir.display()));
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type().expect("inspect VFS entry");
        let rel = path.strip_prefix(root).expect("VFS entry under mount");
        let rel_fwd = rel.to_string_lossy().replace('\\', "/");
        let vfs_path = format!("{}{}", mount, rel_fwd);
        if kind.is_symlink()
            || !vfs_policy::allow(vfs_path.trim_start_matches('/'), kind.is_dir())
                .unwrap_or_else(|e| panic!("{e}"))
        {
            continue;
        }
        if kind.is_dir() {
            walk(root, &path, mount, out);
        } else if kind.is_file() {
            out.insert(vfs_path, path);
        }
    }
}

fn write_vfs_table(out_dir: &Path, entries: &BTreeMap<String, PathBuf>) {
    let mut code = String::from(
        "// @generated by build.rs — do not edit. Regenerated from RAILWORK_VFS_DIR.\n",
    );
    code.push_str("pub static VFS_ENTRIES: &[(&str, &[u8])] = &[\n");
    for (vfs_path, src) in entries {
        let bytes = fs::read(src).unwrap_or_else(|e| {
            panic!(
                "railwork-core build: cannot read {} for VFS ({}): {}",
                src.display(),
                vfs_path,
                e
            )
        });
        code.push_str(&format!("    ({:?}, &[", vfs_path));
        for (i, b) in bytes.iter().enumerate() {
            if i % 16 == 0 {
                code.push('\n');
                code.push_str("        ");
            }
            code.push_str(&format!("{:>4},", b));
        }
        code.push_str("\n    ]),\n");
    }
    code.push_str("];\n");
    let dest = out_dir.join("vfs_data.rs");
    fs::write(&dest, code).expect("write vfs_data.rs");
}
