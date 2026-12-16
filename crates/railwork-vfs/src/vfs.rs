//! In-memory read-only virtual filesystem.
//!
//! `build.rs` packs `$RAILWORK_VFS_DIR` (plus the workspace gem tree) into a
//! static `VFS_ENTRIES` table generated into `OUT_DIR/vfs_data.rs` and
//! compiled into `.rodata`. Ruby touches this tree through the
//! `Railwork::VFS` module registered in `ext::mod`; `require` / Zeitwerk
//! paths resolve against the same table.
//!
//! Paths are normalized to an absolute, `/-rooted`, forward-slash form with
//! `.` / `..` segments collapsed. Lookups never escape the VFS root.

include!(concat!(env!("OUT_DIR"), "/vfs_data.rs"));

/// Normalize a user-supplied path into canonical VFS form:
/// leading `/`, no duplicate slashes, `.`/`..` resolved, no trailing slash
/// (except the root itself).
pub fn normalize_path(input: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let replaced = input.replace('\\', "/");
    for seg in replaced.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// Look up a file by path; `None` if the VFS has no such entry.
pub fn read_file(path: &str) -> Option<&'static [u8]> {
    let normalized = normalize_path(path);
    VFS_ENTRIES
        .iter()
        .find(|(entry_path, _)| *entry_path == normalized)
        .map(|(_, bytes)| *bytes)
}

/// Whether `path` names a file in the VFS.
pub fn file_exists(path: &str) -> bool {
    read_file(path).is_some()
}

/// Whether `path` names a directory (an implicit prefix of some entry,
/// or the root).
pub fn dir_exists(path: &str) -> bool {
    let normalized = normalize_path(path);
    if normalized == "/" {
        return true;
    }
    let prefix = format!("{}/", normalized);
    VFS_ENTRIES.iter().any(|(entry_path, _)| entry_path.starts_with(&prefix))
}

/// List immediate child names (files and directories) of `dir`, sorted.
pub fn entries(dir: &str) -> Vec<String> {
    let normalized = normalize_path(dir);
    let prefix = if normalized == "/" {
        "/".to_string()
    } else {
        format!("{}/", normalized)
    };
    let mut out: Vec<String> = Vec::new();
    for (entry_path, _) in VFS_ENTRIES {
        if let Some(rest) = entry_path.strip_prefix(&prefix) {
            let head = rest.split('/').next().unwrap_or(rest);
            if !head.is_empty() && !out.iter().any(|n| n == head) {
                out.push(head.to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// All file paths in the VFS (sorted; the table is generated sorted).
pub fn all_paths() -> Vec<&'static str> {
    VFS_ENTRIES.iter().map(|(p, _)| *p).collect()
}

/// Number of files packed into the VFS.
pub fn file_count() -> usize {
    VFS_ENTRIES.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_collapses_dots_and_duplicate_slashes() {
        assert_eq!(normalize_path("/a//b/./c/../d"), "/a/b/d");
        assert_eq!(normalize_path("a/b"), "/a/b");
        assert_eq!(normalize_path("/"), "/");
        assert_eq!(normalize_path(""), "/");
        assert_eq!(normalize_path("/../etc/passwd"), "/etc/passwd");
    }

    #[test]
    fn gem_bridge_is_packed_by_default() {
        // build.rs always packs gems/railwork/lib, so this file must exist
        // in a workspace build.
        assert!(file_exists("/gems/railwork/lib/railwork.rb"));
        assert!(file_exists("/gems/railwork/lib/railwork/rack_bridge.rb"));
        assert!(dir_exists("/gems/railwork/lib"));
        assert!(entries("/gems/railwork/lib").iter().any(|n| n == "railwork.rb"));
    }

    #[test]
    fn missing_paths_are_absent() {
        assert!(read_file("/no/such/file.rb").is_none());
        assert!(!dir_exists("/no/such/dir"));
    }
}
