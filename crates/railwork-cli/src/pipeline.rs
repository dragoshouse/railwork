//! Build pipeline: cargo wasm32-wasip1 -> wasm-opt --asyncify -Oz -> wizer snapshot.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const MAX_WASM_BYTES: u64 = 25 * 1024 * 1024;

/// WAT module providing Contract Lock v2 `env.host_*` stubs for `wizer --preload`.
pub const HOST_STUBS_WAT: &str = r#"(module
  (func (export "host_crypto_op") (param i32 i32 i32 i32 i32 i32 i32) (result i64) (i64.const 0))
  (func (export "host_random_bytes") (param i32 i32) (result i32) (i32.const 0))
  (func (export "host_tcp_connect") (param i32 i32 i32 i32) (result i32) (i32.const -2))
  (func (export "host_tcp_start_tls") (param i32 i32 i32) (result i32) (i32.const -2))
  (func (export "host_tcp_write") (param i32 i32 i32) (result i32) (i32.const -2))
  (func (export "host_tcp_read") (param i32 i32) (result i64) (i64.const 0))
  (func (export "host_tcp_close") (param i32))
  (func (export "host_http_fetch") (param i32 i32) (result i64) (i64.const 0))
  (func (export "host_d1_exec") (param i32 i32) (result i64) (i64.const 0))
  (func (export "host_kv_get") (param i32 i32) (result i64) (i64.const 0))
  (func (export "host_kv_put") (param i32 i32 i32 i32 i32) (result i32) (i32.const 0))
  (func (export "host_queue_send") (param i32 i32 i32 i32) (result i32) (i32.const 0))
  (func (export "host_fd_write") (param i32 i32 i32) (result i32) (i32.const 0))
  (func (export "host_time_ns") (result i64) (i64.const 1700000000000000000))
  (func (export "host_proc_exit") (param i32) (unreachable))
)"#;

pub fn find_repo_root(start: &Path) -> PathBuf {
    let mut cur = start.to_path_buf();
    loop {
        if cur.join("crates/railwork-core/Cargo.toml").is_file() {
            return cur;
        }
        if !cur.pop() {
            return start.to_path_buf();
        }
    }
}

pub fn discover_tool(explicit: Option<&Path>, env_var: &str, name: &str, fallbacks: &[&str]) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    if let Ok(val) = env::var(env_var) {
        if !val.is_empty() {
            let p = PathBuf::from(val);
            if p.exists() {
                return p;
            }
        }
    }
    let exe_name = if cfg!(windows) && !name.ends_with(".exe") {
        format!("{}.exe", name)
    } else {
        name.to_string()
    };
    if let Ok(path_env) = env::var("PATH") {
        for dir in env::split_paths(&path_env) {
            let cand = dir.join(&exe_name);
            if cand.exists() {
                return cand;
            }
        }
    }
    for fb in fallbacks {
        let expanded = expand_env_vars(fb);
        let p = PathBuf::from(expanded);
        if p.exists() {
            return p;
        }
    }
    PathBuf::from(exe_name)
}

fn expand_env_vars(s: &str) -> String {
    let mut out = s.to_string();
    for key in ["LOCALAPPDATA", "USERPROFILE", "HOME"] {
        let token = format!("${}", key);
        if out.contains(&token) {
            if let Ok(val) = env::var(key) {
                out = out.replace(&token, &val);
            }
        }
    }
    out
}

pub fn discover_libruby_dir(repo_root: &Path) -> Option<PathBuf> {
    if let Ok(v) = env::var("RAILWORK_LIBRUBY_DIR") {
        let p = PathBuf::from(v);
        if p.join("libruby-static.a").exists() || p.join("libruby.a").exists() {
            return Some(p);
        }
    }
    let candidates = [
        repo_root.join("vendor/ruby-wasm/usr/local/lib"),
        PathBuf::from(expand_env_vars(
            "$LOCALAPPDATA/Temp/opencode/ruby-wasm/ruby-3.3-wasm32-unknown-wasip1-full/usr/local/lib",
        )),
    ];
    candidates
        .into_iter()
        .find(|p| p.join("libruby-static.a").exists() || p.join("libruby.a").exists())
}

pub fn discover_stdlib_dir(explicit: Option<&Path>, libruby_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        if p.is_dir() {
            return Some(p.to_path_buf());
        }
    }
    if let Ok(v) = env::var("RAILWORK_STDLIB_DIR") {
        let p = PathBuf::from(v);
        if p.is_dir() {
            return Some(p);
        }
    }
    if let Some(ldir) = libruby_dir {
        let sibling = ldir.join("ruby");
        if sibling.is_dir() {
            return Some(sibling);
        }
    }
    None
}

pub fn run_cargo_build(
    repo_root: &Path,
    staging_dir: &Path,
    libruby_dir: Option<&Path>,
    host_stubs: bool,
    debug: bool,
) -> Result<PathBuf, String> {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(repo_root)
        .args(["build", "--target", "wasm32-wasip1", "-p", "railwork-core"]);
    if !debug {
        cmd.arg("--release");
    }
    if host_stubs {
        cmd.args(["--features", "host-stubs"]);
    }
    cmd.env("RAILWORK_VFS_DIR", staging_dir);
    if let Some(ldir) = libruby_dir {
        cmd.env("RAILWORK_LIBRUBY_DIR", ldir);
    }

    let status = cmd
        .status()
        .map_err(|e| format!("failed to run cargo: {}", e))?;
    if !status.success() {
        return Err(format!("cargo build exited with {}", status));
    }
    let profile = if debug { "debug" } else { "release" };
    let wasm = repo_root
        .join("target")
        .join("wasm32-wasip1")
        .join(profile)
        .join("railwork_core.wasm");
    if !wasm.exists() {
        return Err(format!("missing build artifact {}", wasm.display()));
    }
    Ok(wasm)
}

pub fn run_wasm_opt_asyncify(
    wasm_opt: &Path,
    input: &Path,
    output: &Path,
) -> Result<(), String> {
    let status = Command::new(wasm_opt)
        .args([
            "--asyncify",
            "--pass-arg=asyncify-ignore-imports",
            "--enable-bulk-memory",
            "--enable-sign-ext",
            "--enable-mutable-globals",
            "--enable-nontrapping-float-to-int",
            "--enable-multivalue",
            "--enable-reference-types",
            "-Oz",
        ])
        .arg(input)
        .arg("-o")
        .arg(output)
        .status()
        .map_err(|e| format!("failed to run wasm-opt ({}): {}", wasm_opt.display(), e))?;
    if !status.success() {
        return Err(format!("wasm-opt --asyncify exited with {}", status));
    }
    Ok(())
}

pub fn run_wizer(
    wizer: &Path,
    input: &Path,
    output: &Path,
    preload_env: bool,
    scratch_dir: &Path,
) -> Result<(), String> {
    let mut cmd = Command::new(wizer);
    cmd.arg("--allow-wasi");
    let wat_path = scratch_dir.join("host_stubs.wat");
    if preload_env {
        fs::write(&wat_path, HOST_STUBS_WAT)
            .map_err(|e| format!("write host_stubs.wat: {}", e))?;
        cmd.arg("--preload")
            .arg(format!("env={}", wat_path.display()));
    }
    cmd.arg(input).arg("-o").arg(output);
    let status = cmd
        .status()
        .map_err(|e| format!("failed to run wizer ({}): {}", wizer.display(), e))?;
    if !status.success() {
        return Err(format!("wizer exited with {}", status));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_stubs_wat_declares_all_contract_lock_v2_imports() {
        for sym in [
            "host_crypto_op",
            "host_random_bytes",
            "host_tcp_connect",
            "host_tcp_start_tls",
            "host_tcp_write",
            "host_tcp_read",
            "host_tcp_close",
            "host_http_fetch",
            "host_kv_get",
            "host_kv_put",
            "host_queue_send",
            "host_fd_write",
            "host_time_ns",
            "host_proc_exit",
        ] {
            assert!(HOST_STUBS_WAT.contains(sym), "missing {}", sym);
        }
    }
}
