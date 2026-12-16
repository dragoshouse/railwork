//! Shared filesystem policy for the CLI and the final Wasm embedder.

pub fn allow(rel: &str, directory: bool) -> Result<bool, String> {
    let path = rel.to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or("");
    if directory {
        return Ok(!matches!(
            name,
            "node_modules" | ".git" | ".github" | "tmp" | "log" | "dist" | "target"
                | ".bundle" | "coverage" | "__pycache__" | "test" | "spec" | ".vfs-staging"
                | ".wrangler"
        ));
    }
    let application_path = path.strip_prefix("app/").unwrap_or(&path);
    if application_path == "config/master.key"
        || (application_path.starts_with("config/credentials/") && name.ends_with(".key"))
        || (name.starts_with(".env.") && name != ".env.example")
    {
        return Ok(false);
    }
    if name == ".env" || name.ends_with(".key") {
        return Err(format!(
            "refusing to embed sensitive file {rel}; remove it from the build input and use runtime environment bindings"
        ));
    }
    Ok(true)
}
