//! Silent background updates from GitHub Releases, for Fire, 3D Review and Launcher on Windows.
//!
//! Each app ships a small updater beside itself (`fire-update.exe`, `review3d-update.exe`,
//! `launcher-update.exe`): a binary of its own repository whose `main` is [`main`]. The app calls
//! [`at_launch`] when it starts, which starts the updater in the background. The updater waits a
//! little, so it never competes with the app showing its first image or model, checks the app's
//! latest GitHub release at most once a day, and when that is newer installs it:
//!
//! 1. every installed file is renamed to `*.old` (the uninstaller, `unins000.*`, is copied to
//!    `*.bak` instead: it is never in use, and Setup must find it to keep one uninstall log);
//! 2. the release's Inno Setup installer runs silently, told never to close a running app;
//! 3. on success the `.bak` files go, and the `.old` files go too once nothing has them open;
//!    on failure, a time-out or a crash, everything Setup wrote is removed and the renamed files
//!    are put back.
//!
//! Windows lets a running exe or a loaded DLL be renamed but not overwritten, so step 1 leaves
//! Setup nothing that is in use: a running app, a checker in the middle of a check and Explorer's
//! thumbnail host all keep running on the renamed files, and the next launch is the new version.
//! A prototype proved each step in Windows Sandbox with the released installers (2026-12-14).
//!
//! `system.toml`, beside the app, holds this computer's settings; `[update] enabled = false`
//! turns updates off. The app writes it on its first launch ([`at_launch`]) and nothing rewrites
//! it. The updater's own state (`update.log`, `update-state.txt`, `update-journal.txt`,
//! `update.lock`) sits beside it, and none of these files is ever renamed or removed by an update.
//!
//! Off Windows, [`at_launch`] does nothing and [`main`] says updates aren't supported.

mod files;
mod install;
mod journal;
mod log;
mod run;
mod source;
mod system;
mod version;

pub use run::main;
pub use system::template as system_toml_template;

/// What the updater needs to know about the app it updates. Every field comes from the app's
/// `product.json`, through its `build.rs`.
#[derive(Debug, Clone, Copy)]
pub struct App {
    /// The product's name, e.g. `Fire`: the log and `system.toml` say it.
    pub name: &'static str,
    /// This build's version, e.g. `0.8.1`.
    pub version: &'static str,
    /// The project's home, `https://github.com/<owner>/<repo>`: its releases are the updates.
    pub homepage: &'static str,
    /// The installer's file name in every release, e.g. `Fire-setup-windows-x64.exe`. A
    /// `<name>.sha256` beside it holds its SHA-256.
    pub asset: &'static str,
    /// The updater's file name, beside the app, e.g. `fire-update.exe`.
    pub updater: &'static str,
}

/// Called by the app when it starts: on an installed copy, writes `system.toml` if it isn't
/// there and starts the updater in the background. Returns at once; the work runs on a thread of
/// its own, and nothing it does can fail the app. Dev builds (no uninstaller beside the exe) are
/// left alone.
pub fn at_launch(app: &'static App) {
    run::at_launch(app);
}
