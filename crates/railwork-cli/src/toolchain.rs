//! Resolve explicit dependencies or install pinned official artifacts into a per-user cache.
use sha2::{Digest, Sha256};
use std::{env, fs, io, path::{Path, PathBuf}, process::Command, time::{SystemTime, UNIX_EPOCH}};

const CACHE_VERSION: &str = "ruby-3.3.3_binaryen-132_wizer-11.0.3";
const RUBY: Asset = Asset {
    repo: "ruby/ruby.wasm/releases/download/2.8.1",
    file: std::borrow::Cow::Borrowed("ruby-3.3-wasm32-unknown-wasip1-full.tar.gz"),
    sha: "0a56d987a5d830558f797ded3b751332199f413dc9afdf8b272bd29b4a986f86",
    path: std::borrow::Cow::Borrowed("ruby-3.3-wasm32-unknown-wasip1-full/usr/local/lib/libruby-static.a"),
};

struct Asset { repo: &'static str, file: std::borrow::Cow<'static, str>, sha: &'static str, path: std::borrow::Cow<'static, str> }

fn binaries() -> Result<(Asset, Asset), String> {
    let (binaryen_arch, binaryen_sha, wizer_arch, wizer_sha, extension) = match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => ("x86_64-windows", "2089428ec98c899b45ee5d00636ddd6e2da8636cc473ef50b165cc25793ef7cb", "x86_64-windows", "5ddb3d3f3f3471b522b49cf88d106e94f33021b5d1d67343cae535246c455f8b", ".zip"),
        ("linux", "x86_64") => ("x86_64-linux", "195ddc94f9bc89f45abdabb0b9eea86023d727ba90eac8b35b80f2544fc30572", "x86_64-linux", "36016e7f846f38ad09f22eb4bafb99068f038c431eb9613ddf59e31ad8a21414", ".tar.xz"),
        ("linux", "aarch64") => ("aarch64-linux", "c58562417836c5d0493d89bdefc434933bdc097db641b483df86bcfa557a107f", "aarch64-linux", "73bffcbaf736ef24109a48cac431d070c43cb2ee8a14a840576f7aec0133d8d6", ".tar.xz"),
        ("macos", "x86_64") => ("x86_64-macos", "40c3de90bb3766bd0282a895e139a6f50253dba49b4f5bb89e66faca162d832e", "x86_64-macos", "325bcd4758e9509dd81849d7f4ab8cf69cbe084795e138a996c70f471b6f8b83", ".tar.xz"),
        ("macos", "aarch64") => ("arm64-macos", "98aad827847af7ef990ed7098d885725c8e5b5aae75073403635617ae4e259aa", "aarch64-macos", "7c54896b456b6ca024af6005ebc5538282dee7cd9f0c9c1155855d29b9c461b1", ".tar.xz"),
        _ => return Err("automatic toolchain unavailable for this platform; set WASM_OPT_BIN and WIZER_BIN".into()),
    };
    let binaryen_file = format!("binaryen-version_132-{binaryen_arch}.tar.gz");
    let wizer_dir = format!("wizer-v11.0.3-{wizer_arch}");
    let exe = env::consts::EXE_SUFFIX;
    let tool_paths = (format!("binaryen-version_132/bin/wasm-opt{exe}"), format!("{wizer_dir}/wizer{exe}"));
    Ok((
        Asset { repo: "WebAssembly/binaryen/releases/download/version_132", file: binaryen_file.into(), sha: binaryen_sha, path: tool_paths.0.into() },
        Asset { repo: "bytecodealliance/wizer/releases/download/v11.0.3", file: format!("{wizer_dir}{extension}").into(), sha: wizer_sha, path: tool_paths.1.into() },
    ))
}

fn cache() -> Result<PathBuf, String> {
    if let Some(home) = env::var_os("RAILWORK_HOME") {
        return Ok(PathBuf::from(home).join("toolchains").join(CACHE_VERSION));
    }
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|p| PathBuf::from(p).join(".railwork").join("toolchains").join(CACHE_VERSION))
        .ok_or_else(|| "cannot determine user home; set RAILWORK_HOME".into())
}

pub fn libruby_dir() -> Result<PathBuf, String> {
    if let Some(dir) = env::var_os("RAILWORK_LIBRUBY_DIR").map(PathBuf::from) {
        if ["libruby-static.a", "libruby.a"].iter().any(|file| dir.join(file).is_file()) {
            return Ok(dir);
        }
        return Err("RAILWORK_LIBRUBY_DIR has no static CRuby archive".into());
    }
    Ok(install(&RUBY)?.parent().ok_or("invalid Ruby archive layout")?.to_path_buf())
}

pub fn wasm_opt(arg: Option<&Path>) -> Result<PathBuf, String> { resolve(arg, "WASM_OPT_BIN", false) }
pub fn wizer(arg: Option<&Path>) -> Result<PathBuf, String> { resolve(arg, "WIZER_BIN", true) }

fn resolve(arg: Option<&Path>, key: &str, snapshot: bool) -> Result<PathBuf, String> {
    if let Some(path) = arg.map(Path::to_path_buf).or_else(|| env::var_os(key).map(PathBuf::from)) {
        return if path.is_file() {
            env::current_dir().map(|cwd| cwd.join(path)).map_err(|e| e.to_string())
        } else { Err(format!("{key} override does not name a file")) };
    }
    let (binaryen, wizer) = binaries()?;
    install(if snapshot { &wizer } else { &binaryen })
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn verify(file: &Path, expected: &str) -> Result<(), String> {
    let mut file = fs::File::open(file).map_err(|e| e.to_string())?;
    let mut digest = Sha256::new();
    io::copy(&mut file, &mut digest).map_err(|e| e.to_string())?;
    if format!("{:x}", digest.finalize()) != expected {
        return Err("toolchain archive SHA-256 mismatch; refusing extraction".into());
    }
    Ok(())
}

fn install(asset: &Asset) -> Result<PathBuf, String> {
    let cache = cache()?;
    let dir = cache.join(asset.sha);
    let result = dir.join(asset.path.as_ref());
    if result.is_file() { return Ok(result); }
    fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
    let tmp = cache.join(format!(".install-{}-{stamp}", std::process::id()));
    fs::create_dir(&tmp).map_err(|e| e.to_string())?;
    let scratch = Scratch(tmp);
    let archive = scratch.0.join(asset.file.as_ref());
    let stage = scratch.0.join("verified");
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let url = format!("https://github.com/{}/{}", asset.repo, asset.file);
    eprintln!("railwork: installing {}", asset.file);
    let fetch = Command::new("curl").args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "20", "--max-time", "300", "--output"])
        .arg(&archive).arg(url).status().map_err(|e| format!("invoke curl: {e}"))?;
    if !fetch.success() { return Err(format!("could not download {}", asset.file)); }
    verify(&archive, asset.sha)?;
    let unpack = Command::new("tar").arg("-xf").arg(&archive).arg("-C").arg(&stage)
        .status().map_err(|e| format!("invoke tar: {e}"))?;
    if !unpack.success() || !stage.join(asset.path.as_ref()).is_file() {
        return Err(format!("unexpected layout in verified archive {}", asset.file));
    }
    match fs::rename(stage, &dir) {
        Ok(()) => Ok(result),
        Err(_) if result.is_file() => Ok(result),
        Err(e) => Err(format!("publish verified cache: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_digest_is_checked_before_unpacking() {
        let file = env::temp_dir().join(format!("railwork-toolchain-test-{}", std::process::id()));
        fs::write(&file, b"abc").unwrap();
        let bad = verify(&file, "untrusted");
        let good = verify(&file, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        fs::remove_file(file).unwrap();
        assert!(bad.is_err());
        assert!(good.is_ok());
    }
}
