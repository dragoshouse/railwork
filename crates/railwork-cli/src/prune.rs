//! Stdlib & Rails railtie pruning + VFS staging.

use std::fs;
use std::path::Path;

use railwork_vfs::policy as vfs_policy;

const PRUNED_STDLIB_SEGMENTS: &[&str] = &[
    "irb",
    "rdoc",
    "ripper",
    "reline",
    "rinda",
    "drb",
    "mkmf",
    "debug",
    "test",
    "spec",
    "tests",
    "sample",
    "samples",
    "doc",
    "docs",
    "benchmark",
    "benchmarks",
    "ri",
    "bundler",
    "json",
    "openssl",
    "digest",
    "psych",
    "yaml",
    "gems",
    "rubygems",
    "prism",
    "ruby_vm",
    "syntax_suggest",
    "did_you_mean",
    "error_highlight",
];

const PRUNED_STDLIB_FILES: &[&str] = &[
    "irb.rb",
    "rdoc.rb",
    "ripper.rb",
    "reline.rb",
    "drb.rb",
    "mkmf.rb",
    "bundler.rb",
    "json.rb",
    "openssl.rb",
    "digest.rb",
    "psych.rb",
    "yaml.rb",
    "socket.rb",
    "pathname.rb",
    "monitor.rb",
    "stringio.rb",
    "strscan.rb",
    "rubygems.rb",
    "prism.rb",
    "syntax_suggest.rb",
    "did_you_mean.rb",
    "error_highlight.rb",
];

const PRUNED_RAILTIES: &[&str] = &[
    "actionmailbox",
    "actiontext",
    "sprockets",
    "sprockets-rails",
    "actioncable",
    "actionmailer",
    "activestorage",
    "importmap-rails",
    "turbo-rails",
    "stimulus-rails",
];

pub fn should_keep_stdlib_entry(rel_path: &str, is_dir: bool) -> bool {
    let norm = rel_path.replace('\\', "/");
    let segments: Vec<&str> = norm.split('/').collect();
    if segments.iter().any(|s| PRUNED_STDLIB_SEGMENTS.contains(s)) {
        return false;
    }
    if norm == "net/http.rb"
        || norm.ends_with("/net/http.rb")
        || norm.starts_with("net/http/")
        || norm.contains("/net/http/")
        || norm == "cgi/escape.rb"
        || norm.ends_with("/cgi/escape.rb")
    {
        return false;
    }
    if !is_dir {
        if let Some(name) = segments.last() {
            if PRUNED_STDLIB_FILES.contains(name) {
                return false;
            }
            if name.ends_with(".so") || name.ends_with(".bundle") || name.ends_with(".dll") {
                return false;
            }
            if segments.contains(&"enc") {
                return *name == "utf_8.rb" || *name == "ascii_8bit.rb";
            }
            return name.ends_with(".rb");
        }
        return false;
    }
    true
}

pub fn should_keep_gem_dir(gem_dir_name: &str) -> bool {
    !PRUNED_RAILTIES
        .iter()
        .any(|prefix| gem_dir_name == *prefix || gem_dir_name.starts_with(&format!("{}-", prefix)))
}

pub fn copy_filtered_tree(
    src: &Path,
    dest: &Path,
    filter: &dyn Fn(&str, bool) -> bool,
) -> Result<usize, String> {
    if !src.exists() {
        return Ok(0);
    }
    copy_walk(src, src, dest, filter)
}

fn copy_walk(
    root: &Path,
    cur: &Path,
    dest: &Path,
    filter: &dyn Fn(&str, bool) -> bool,
) -> Result<usize, String> {
    let mut entries: Vec<_> = fs::read_dir(cur)
        .and_then(|entries| entries.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("read_dir {}: {}", cur.display(), e))?;
    entries.sort_by_key(|entry| entry.file_name());

    let mut count = 0usize;
    for entry in entries {
        let p = entry.path();
        let kind = entry.file_type().map_err(|e| format!("inspect {}: {e}", p.display()))?;
        let rel = p.strip_prefix(root).map_err(|e| e.to_string())?
            .to_string_lossy().replace('\\', "/");
        if kind.is_symlink() || !vfs_policy::allow(&rel, kind.is_dir())? {
            continue;
        }
        if kind.is_dir() {
            if !filter(&rel, true) {
                continue;
            }
            fs::create_dir_all(dest.join(&rel))
                .map_err(|e| format!("mkdir {}: {}", dest.join(&rel).display(), e))?;
            count += copy_walk(root, &p, dest, filter)?;
        } else if kind.is_file() {
            if !filter(&rel, false) {
                continue;
            }
            let target = dest.join(&rel);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
            }
            fs::copy(&p, &target)
                .map_err(|e| format!("copy {} -> {}: {}", p.display(), target.display(), e))?;
            count += 1;
        }
    }
    Ok(count)
}

pub const ADAPTERS: &[&str] = &["railwork-d1", "railwork-pg", "railwork-mongo", "railwork-firebase"];

pub fn locked_adapters(lock: &str) -> impl Iterator<Item = &'static str> + '_ {
    ADAPTERS.iter().copied().filter(move |name| {
        let mut specs = false;
        lock.lines().any(|line| {
            if !line.is_empty() && !line.starts_with(' ') { specs = false; }
            if line == "  specs:" { specs = true; }
            specs && line.strip_prefix("    ").is_some_and(|s| {
                s.split_once(" (").is_some_and(|(candidate, _)| candidate == *name)
            })
        })
    })
}

pub fn stage_vfs(
    app_dir: &Path,
    stdlib_dir: Option<&Path>,
    gem_lib_src: &Path,
    extra_gems_dir: Option<&Path>,
    staging_dir: &Path,
) -> Result<(usize, usize, usize), String> {
    if staging_dir.exists() {
        fs::remove_dir_all(staging_dir)
            .map_err(|e| format!("clean staging {}: {}", staging_dir.display(), e))?;
    }
    fs::create_dir_all(staging_dir)
        .map_err(|e| format!("create staging {}: {}", staging_dir.display(), e))?;

    let app_count = copy_filtered_tree(app_dir, &staging_dir.join("app"), &|_, _| true)?;

    let stdlib_count = if let Some(sdir) = stdlib_dir {
        copy_filtered_tree(sdir, &staging_dir.join("stdlib"), &should_keep_stdlib_entry)?
    } else {
        0
    };

    let mut gem_count = copy_filtered_tree(
        gem_lib_src,
        &staging_dir.join("gems").join("railwork").join("lib"),
        &|_, _| true,
    )?;

    let lock = match fs::read_to_string(app_dir.join("Gemfile.lock")) {
        Ok(lock) => lock,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("read Gemfile.lock: {err}")),
    };
    let gems = gem_lib_src.parent().and_then(Path::parent).ok_or("cannot find workspace gems")?;
    for adapter in locked_adapters(&lock) {
        let src = gems.join(adapter).join("lib");
        if !src.is_dir() { return Err(format!("missing local adapter gem {adapter}")); }
        gem_count += copy_filtered_tree(&src, &staging_dir.join("gems").join(adapter).join("lib"), &|_, _| true)?;
    }

    if let Some(gdir) = extra_gems_dir {
        if gdir.is_dir() {
            let entries = fs::read_dir(gdir).map_err(|e| e.to_string())?;
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                if !should_keep_gem_dir(&name) || ADAPTERS.iter().any(|adapter| name == *adapter || name.starts_with(&format!("{adapter}-"))) {
                    continue;
                }
                let lib_sub = p.join("lib");
                if lib_sub.is_dir() {
                    let dest = staging_dir.join("gems").join(&name).join("lib");
                    gem_count += copy_filtered_tree(&lib_sub, &dest, &|rel, is_dir| {
                        is_dir || rel.ends_with(".rb")
                    })?;
                }
            }
        }
    }

    Ok((app_count, stdlib_count, gem_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prunes_bloated_stdlib_and_native_so_files() {
        assert!(!should_keep_stdlib_entry("3.3.0/irb/init.rb", false));
        assert!(!should_keep_stdlib_entry("3.3.0/rdoc/parser.rb", false));
        assert!(!should_keep_stdlib_entry("3.3.0/ripper/core.rb", false));
        assert!(!should_keep_stdlib_entry("3.3.0/wasm32-wasi/openssl.so", false));
        assert!(!should_keep_stdlib_entry("3.3.0/enc/shift_jis.rb", false));
        assert!(should_keep_stdlib_entry("3.3.0/enc/utf_8.rb", false));
        assert!(should_keep_stdlib_entry("3.3.0/enc/ascii_8bit.rb", false));
        assert!(should_keep_stdlib_entry("3.3.0/uri/http.rb", false));
    }

    #[test]
    fn bundles_only_exact_locked_adapter_specs() {
        let lock = "PATH\n  specs:\n    railwork-d1 (0.2.0)\n      railwork-pg (0.2.0)\n    railwork-firebase-extension (0.2.0)\n\nDEPENDENCIES\n  railwork-mongo!\n";
        assert_eq!(locked_adapters(lock).collect::<Vec<_>>(), vec!["railwork-d1"]);
        assert!(locked_adapters("").next().is_none());
    }

    #[test]
    fn stages_d1_without_unlocked_adapters() {
        let temp = std::env::temp_dir().join(format!("railwork-lock-test-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let app = temp.join("app");
        let local = temp.join("workspace-gems");
        let external = temp.join("external");
        let stage = temp.join("stage");
        for adapter in ["railwork", "railwork-d1", "railwork-pg", "railwork-mongo", "railwork-firebase"] {
            let dir = local.join(adapter).join("lib");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("fixture.rb"), "# fixture").unwrap();
        }
        fs::create_dir(&app).unwrap();
        fs::write(app.join("Gemfile.lock"), "PATH\n  specs:\n    railwork-d1 (0.2.0)\n").unwrap();
        fs::create_dir_all(external.join("railwork-pg-0.2.0/lib")).unwrap();
        fs::write(external.join("railwork-pg-0.2.0/lib/fixture.rb"), "# not bundled").unwrap();
        let result = stage_vfs(&app, None, &local.join("railwork/lib"), Some(&external), &stage);
        let kept = ["railwork", "railwork-d1"].into_iter().all(|name| stage.join("gems").join(name).join("lib/fixture.rb").is_file());
        let pruned = ["railwork-pg", "railwork-pg-0.2.0", "railwork-mongo", "railwork-firebase"].into_iter().all(|name| !stage.join("gems").join(name).exists());
        fs::remove_dir_all(temp).unwrap();
        assert!(result.is_ok() && kept && pruned);
    }

    #[test]
    fn prunes_unused_rails_railties() {
        assert!(!should_keep_gem_dir("actionmailbox-8.0.5.1"));
        assert!(!should_keep_gem_dir("actiontext-8.0.5.1"));
        assert!(!should_keep_gem_dir("sprockets-4.2.2"));
        assert!(should_keep_gem_dir("activerecord-8.0.5.1"));
        assert!(should_keep_gem_dir("activesupport-8.0.5.1"));
        assert!(should_keep_gem_dir("actionpack-8.0.5.1"));
    }
}


#[cfg(test)]
mod hygiene_tests {
    use super::*;

    #[test]
    fn vfs_excludes_private_and_non_runtime_files() {
        for path in ["config/master.key", "config/credentials/production.key", ".env.local"] {
            assert_eq!(vfs_policy::allow(path, false), Ok(false), "{path}");
        }
        for path in [".git", "tmp", "log", "node_modules", "test", "spec", ".github"] {
            assert_eq!(vfs_policy::allow(path, true), Ok(false), "{path}");
        }
        for path in [".env", "config/elsewhere.key", "nested/.ENV"] {
            assert!(vfs_policy::allow(path, false).expect_err(path).contains("refusing to embed sensitive file"));
        }
        assert_eq!(vfs_policy::allow(".env.example", false), Ok(true));
        assert_eq!(vfs_policy::allow("config/credentials.yml.enc", false), Ok(true));
    }
}
