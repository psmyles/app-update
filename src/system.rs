//! `system.toml`: this computer's settings for one app, in the folder the app is installed in.
//!
//! The app writes it on its first launch, if it isn't there, and nothing ever rewrites it: a
//! technical artist edits it by hand. The installer doesn't ship it, so an update keeps it; the
//! uninstaller removes it. A setting a later version adds is read with its default when the file
//! doesn't have it, so the file is never regenerated.
//!
//! A missing file means the defaults. A file that can't be read or parsed turns updates off: the
//! likeliest cause is someone mistyping `enabled = false`, and updating anyway would do the
//! opposite of what they meant. The updater logs why.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The file's name, beside the app.
pub const FILE: &str = "system.toml";

/// What `system.toml` starts as for the app called `name`.
pub fn template(name: &str) -> String {
    format!(
        "# {name}: settings for this computer, read from the folder {name} is installed in.\n\
         # {name} wrote this file when it first started and never changes it: edit it by hand.\n\
         # Updates keep it; uninstalling {name} removes it.\n\
         \n\
         [update]\n\
         # {name} updates itself from its GitHub releases, in the background, a little while after\n\
         # it starts and at most once a day. false turns that off on this computer, and stops\n\
         # Asset Check installing {name} updates here too.\n\
         enabled = true\n"
    )
}

#[derive(Debug, Deserialize)]
struct File {
    #[serde(default)]
    update: Update,
}

#[derive(Debug, Deserialize)]
struct Update {
    #[serde(default = "yes")]
    enabled: bool,
}

impl Default for Update {
    fn default() -> Self {
        Update { enabled: yes() }
    }
}

fn yes() -> bool {
    true
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// Writes the template if there's no `system.toml` yet. Never touches one that exists.
pub fn ensure(dir: &Path, name: &str) -> std::io::Result<()> {
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path(dir))
    {
        Ok(mut file) => file.write_all(template(name).as_bytes()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Whether updates are on: `Ok(true)` without a file, `Err` (updates off) for a file that can't
/// be read or parsed, with the reason.
pub fn updates_enabled(dir: &Path) -> Result<bool, String> {
    let file = path(dir);
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(format!("can't read {}: {error}", file.display())),
    };
    toml::from_str::<File>(&text)
        .map(|parsed| parsed.update.enabled)
        .map_err(|error| format!("can't read {}: {error}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("app-update-system-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_template_parses_and_says_updates_are_on() {
        let parsed: File = toml::from_str(&template("Fire")).unwrap();
        assert!(parsed.update.enabled);
        assert!(template("Fire").contains("Fire wrote this file"));
    }

    #[test]
    fn no_file_means_updates_on() {
        assert_eq!(updates_enabled(&dir("none")), Ok(true));
    }

    #[test]
    fn enabled_false_turns_updates_off() {
        let d = dir("off");
        std::fs::write(path(&d), "[update]\nenabled = false\n").unwrap();
        assert_eq!(updates_enabled(&d), Ok(false));
    }

    #[test]
    fn missing_settings_and_unknown_ones_read_as_defaults() {
        let d = dir("partial");
        std::fs::write(path(&d), "# nothing yet\n[later]\nsomething = 1\n").unwrap();
        assert_eq!(updates_enabled(&d), Ok(true));
    }

    #[test]
    fn a_file_that_does_not_parse_turns_updates_off() {
        let d = dir("typo");
        std::fs::write(path(&d), "[update]\nenabled = flase\n").unwrap();
        assert!(updates_enabled(&d).is_err());
    }

    #[test]
    fn ensure_writes_once_and_never_overwrites() {
        let d = dir("ensure");
        ensure(&d, "Fire").unwrap();
        assert_eq!(std::fs::read_to_string(path(&d)).unwrap(), template("Fire"));
        std::fs::write(path(&d), "[update]\nenabled = false\n").unwrap();
        ensure(&d, "Fire").unwrap();
        assert_eq!(
            std::fs::read_to_string(path(&d)).unwrap(),
            "[update]\nenabled = false\n"
        );
    }
}
