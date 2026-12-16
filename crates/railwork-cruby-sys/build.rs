use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-env-changed=RAILWORK_LIBRUBY_HEADERS");
    println!("cargo:rerun-if-env-changed=RAILWORK_BINDGEN_BIN");
    println!("cargo:rerun-if-changed=abi_check.h");
    println!("cargo:rustc-check-cfg=cfg(railwork_header_bindings)");
    let Some(headers) = env::var_os("RAILWORK_LIBRUBY_HEADERS") else { return; };
    let target = env::var("TARGET").expect("Cargo TARGET");
    if target != "wasm32-wasip1" { return; }
    let headers = PathBuf::from(headers);
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("header_bindings.rs");
    let bin = env::var_os("RAILWORK_BINDGEN_BIN").unwrap_or_else(|| "bindgen".into());
    let mut command = Command::new(bin);
    command.args(["abi_check.h", "--allowlist-type", "railwork_.*", "--allowlist-function", "rb_gc_(un)?register_address", "--no-layout-tests", "--output"])
        .arg(&output).args(["--", "--target=wasm32-wasip1"])
        .arg("-I").arg(&headers);
    if let Some(arch_headers) = env::var_os("RAILWORK_LIBRUBY_ARCH_HEADERS") {
        command.arg("-I").arg(arch_headers);
    }
    println!("cargo:rerun-if-env-changed=RAILWORK_LIBRUBY_ARCH_HEADERS");
    println!("cargo:rerun-if-changed={}", headers.display());
    let status = command.status().expect("RAILWORK_LIBRUBY_HEADERS requires bindgen-cli and libclang");
    assert!(status.success(), "bindgen failed against the supplied CRuby headers");
    println!("cargo:rustc-cfg=railwork_header_bindings");
}
