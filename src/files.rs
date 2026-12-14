//! The install folder: which files an update renames, and which belong to the updater and are
//! never touched.

use std::path::{Path, PathBuf};

/// The updater's own files, beside the app. An update never renames or removes them, and the
/// app's uninstaller deletes them (`[UninstallDelete]`).
pub const LOG: &str = "update.log";
pub const STATE: &str = "update-state.txt";
pub const JOURNAL: &str = "update-journal.txt";
pub const LOCK: &str = "update.lock";

/// Renamed files end in this; leftovers from an earlier update still in use get `.1.old`, ...
pub const OLD: &str = ".old";
/// The uninstaller's copy while an update runs.
pub const BAK: &str = ".bak";

fn lower_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// A file no update renames: the updater's own, `system.toml`, and what an earlier update left.
pub fn is_own(path: &Path) -> bool {
    let name = lower_name(path);
    [LOG, STATE, JOURNAL, LOCK, crate::system::FILE].contains(&name.as_str())
        || name.ends_with(OLD)
        || name.ends_with(BAK)
}

/// Inno Setup's uninstaller (`unins000.exe` and its log `unins000.dat`), in the top folder.
pub fn is_uninstaller(dir: &Path, path: &Path) -> bool {
    path.parent() == Some(dir) && lower_name(path).starts_with("unins")
}

/// Whether `dir` is an installed copy: Inno's uninstaller is beside the app. A dev build
/// (`target/release`) has none, and is never updated.
pub fn is_installed(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            name.starts_with("unins") && name.ends_with(".exe")
        })
    })
}

/// Every file under `dir`, sorted, subfolders included.
pub fn all(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                out.push(entry.path());
            }
        }
    }
    out.sort();
    Ok(out)
}

/// A free name for `path` renamed out of the way: `<name>.old`, else `<name>.1.old`, ...
pub fn old_name(path: &Path) -> PathBuf {
    let base = path.as_os_str().to_owned();
    let mut candidate = PathBuf::from({
        let mut name = base.clone();
        name.push(OLD);
        name
    });
    let mut n = 1;
    while candidate.exists() {
        let mut name = base.clone();
        name.push(format!(".{n}{OLD}"));
        candidate = PathBuf::from(name);
        n += 1;
    }
    candidate
}

/// The `.bak` beside `path`.
pub fn bak_name(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(BAK);
    PathBuf::from(name)
}

/// Deletes what earlier updates left (`*.old`, `*.bak`). One still in use stays for a later run.
/// Returns how many were deleted and how many stay.
pub fn remove_leftovers(dir: &Path) -> (usize, usize) {
    let Ok(files) = all(dir) else {
        return (0, 0);
    };
    let (mut deleted, mut kept) = (0, 0);
    for file in files {
        let name = lower_name(&file);
        if name.ends_with(OLD) || name.ends_with(BAK) {
            if std::fs::remove_file(&file).is_ok() {
                deleted += 1;
            } else {
                kept += 1;
            }
        }
    }
    (deleted, kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("app-update-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn own_files_are_recognised_whatever_their_case() {
        for name in [
            "update.log",
            "Update-State.txt",
            "update-journal.txt",
            "update.lock",
            "system.toml",
            "fire.exe.old",
            "fire.exe.2.old",
            "unins000.dat.bak",
        ] {
            assert!(is_own(Path::new(name)), "{name}");
        }
        for name in ["fire.exe", "LICENSE.txt", "older.txt", "unins000.exe"] {
            assert!(!is_own(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn only_a_folder_with_an_uninstaller_is_installed() {
        let d = dir("installed");
        std::fs::write(d.join("fire.exe"), "").unwrap();
        assert!(!is_installed(&d));
        std::fs::write(d.join("unins000.exe"), "").unwrap();
        assert!(is_installed(&d));
    }

    #[test]
    fn old_names_never_collide() {
        let d = dir("old");
        let exe = d.join("fire.exe");
        assert_eq!(old_name(&exe), d.join("fire.exe.old"));
        std::fs::write(d.join("fire.exe.old"), "").unwrap();
        assert_eq!(old_name(&exe), d.join("fire.exe.1.old"));
        std::fs::write(d.join("fire.exe.1.old"), "").unwrap();
        assert_eq!(old_name(&exe), d.join("fire.exe.2.old"));
    }

    #[test]
    fn leftovers_go_and_nothing_else_does() {
        let d = dir("leftovers");
        std::fs::create_dir_all(d.join("licenses")).unwrap();
        for name in [
            "fire.exe",
            "fire.exe.old",
            "licenses/a.txt.old",
            "unins000.dat.bak",
            "system.toml",
        ] {
            std::fs::write(d.join(name), "").unwrap();
        }
        assert_eq!(remove_leftovers(&d), (3, 0));
        let left: Vec<_> = all(&d)
            .unwrap()
            .into_iter()
            .map(|p| p.strip_prefix(&d).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            left,
            [PathBuf::from("fire.exe"), PathBuf::from("system.toml")]
        );
    }
}
