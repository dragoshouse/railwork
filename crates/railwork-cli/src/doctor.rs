use serde_json::{json, Value};
use std::{fs, io::ErrorKind, path::{Path, PathBuf}};
use crate::pipeline::MAX_WASM_BYTES;

const NATIVE: &[&str] = &["pg", "sqlite3", "nokogiri", "grpc", "vips", "ruby-vips", "puma"];
const NATIVE_DB: &[&str] = &["sqlite3", "mysql2", "trilogy"];

fn add(findings: &mut Vec<Value>, level: &str, code: &str, path: &Path, message: &str) {
    findings.push(json!({"level": level, "code": code, "path": path, "message": message}));
}

fn text(path: &Path, findings: &mut Vec<Value>, required: bool) -> String {
    match fs::read_to_string(path) {
        Ok(v) => v,
        Err(e) => {
            if required || e.kind() != ErrorKind::NotFound {
                add(findings, "error", "unreadable", path, "Required project input is missing or unreadable");
            }
            String::new()
        }
    }
}

fn audit_secrets(root: &Path, sub: &Path, findings: &mut Vec<Value>) {
    let entries = match fs::read_dir(sub) {
        Ok(entries) => entries,
        Err(_) => { add(findings, "error", "unreadable", sub, "Directory could not be audited"); return; }
    };
    for entry in entries {
        let Ok(entry) = entry else { add(findings, "error", "unreadable", sub, "Directory entry could not be audited"); continue; };
        let Ok(kind) = entry.file_type() else { add(findings, "error", "unreadable", sub, "Directory entry type could not be audited"); continue; };
        if kind.is_symlink() { continue; }
        let p = entry.path();
        let relative = p.strip_prefix(root).unwrap_or(&p);
        let normalized = relative.to_string_lossy().replace('\\', "/");
        let policy = railwork_vfs::policy::allow(&normalized, kind.is_dir());
        if kind.is_dir() && policy == Ok(true) {
            audit_secrets(root, &p, findings);
        } else if kind.is_file() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name == ".env" || name.ends_with(".key") || (name.starts_with(".env.") && name != ".env.example") {
                let level = if policy.is_err() { "error" } else { "warning" };
                add(findings, level, "secret_file", relative, "Sensitive filename detected; use runtime environment bindings");
            }
        }
    }
}

fn native_gems(gemfile: &str, lock: &str) -> Vec<&'static str> {
    NATIVE.iter().copied().filter(|name| {
        gemfile.lines().any(|line| {
            let Some(raw) = line.trim_start().strip_prefix("gem ") else { return false };
            let v = raw.trim_start();
            v.starts_with(&format!("\"{name}\"")) || v.starts_with(&format!("'{name}'"))
        }) || lock.lines().any(|line| line.strip_prefix("    ").and_then(|s| s.split_once(" (")).is_some_and(|(s, _)| s == *name))
    }).collect()
}

pub fn run(app: &Path, wasm: Option<PathBuf>, json_mode: bool) -> Result<(), String> {
    let mut findings = Vec::new();
    let gemfile = text(&app.join("Gemfile"), &mut findings, true);
    let lock = text(&app.join("Gemfile.lock"), &mut findings, false);
    for name in native_gems(&gemfile, &lock) {
        const EMPTY: &str = "";
        let direct = native_gems(&gemfile, EMPTY).contains(&name);
        add(&mut findings, if direct { "error" } else { "warning" }, "native_gem", Path::new("Gemfile / Gemfile.lock"), &format!("Native gem cannot run in Wasm: {name}; do not stage or load it"));
    }
    if lock.is_empty() {
        add(&mut findings, "warning", "missing_lock", Path::new("Gemfile.lock"), "No adapter gems will be bundled without a lockfile");
    }
    let database = app.join("config/database.yml");
    for line in text(&database, &mut findings, false).lines() {
        let Some(adapter) = line.trim().strip_prefix("adapter:") else { continue };
        let value = adapter.split('#').next().unwrap_or("").trim().trim_matches(['\'', '"']);
        if NATIVE_DB.contains(&value) {
            add(&mut findings, "error", "unsupported_adapter", Path::new("config/database.yml"), "Use a Railwork-compatible database adapter");
        } else if value.contains("<%") {
            add(&mut findings, "warning", "dynamic_adapter", Path::new("config/database.yml"), "Dynamic adapter was not evaluated");
        }
    }
    if app.is_dir() { audit_secrets(app, app, &mut findings); }
    let wasm = wasm.unwrap_or_else(|| {
        let default = PathBuf::from("dist/railwork.wasm");
        if default.is_file() && app == Path::new(".") { default } else {
            Path::new("dist").join(app.file_name().unwrap_or_default()).join("railwork.wasm")
        }
    });
    let size = match fs::metadata(&wasm) {
        Ok(meta) if meta.is_file() => {
            if meta.len() >= MAX_WASM_BYTES { add(&mut findings, "error", "wasm_budget", &wasm, "Wasm meets or exceeds the 25 MiB ceiling"); }
            Some(meta.len())
        }
        Ok(_) => {
            add(&mut findings, "error", "unreadable", &wasm, "Expected a Wasm file");
            None
        }
        Err(e) => {
            add(&mut findings, if e.kind() == ErrorKind::NotFound { "warning" } else { "error" },
                "wasm_unmeasured", &wasm, "Wasm size not measured; build or pass --wasm");
            None
        }
    };
    let ok = !findings.iter().any(|f| f["level"] == "error");
    let report = json!({"ok": ok, "app": app, "wasm_bytes": size, "wasm_limit_bytes": MAX_WASM_BYTES, "findings": findings});
    if json_mode { println!("{}", serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?); }
    else {
        for item in &findings { println!("{} {}: {}", item["level"], item["path"], item["message"]); }
        println!("railwork doctor: {}", if ok { "no blockers" } else { "blockers found" });
    }
    if ok { Ok(()) } else { Err("doctor detected blockers".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_native_dependencies_without_matching_adapter_names() {
        let gemfile = "gem 'railwork-pg'\n# gem 'pg'\n  gem \"puma\", '~> 6'\n";
        let lock = "    railwork-d1 (0.2.0)\n    nokogiri (1.0)\n";
        assert_eq!(native_gems(gemfile, lock), ["nokogiri", "puma"]);
    }
}
