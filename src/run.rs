//! The updater's runs, and starting it from the app.
//!
//! ```text
//! <app>-update                 check and install now, saying what happens (a terminal, Asset Check)
//! <app>-update --check         only say whether a newer release is out (exit code 10 if so)
//! <app>-update --background    what the app starts: wait, then at most once a day
//! ```
//!
//! Exit codes: 0 up to date or updated, 1 failed, 2 a command line it doesn't know, 3 updates
//! are off here (`system.toml`, a dev build, or not Windows), 10 a newer release (`--check`).

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::install::{self, Recovery};
use crate::log::Log;
use crate::source::Source;
use crate::{App, files, system, version};

/// `CreateProcess` flags. A console program started with `CREATE_NO_WINDOW` gets no console
/// window.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// How long a background run waits before doing anything, so it never competes with the app
/// showing its first image or model.
const DELAY: Duration = Duration::from_secs(30);
/// How long after a successful check a background run checks again. Under a day, so someone who
/// opens the app at the same time every morning isn't skipped by a few seconds.
const ONCE_A_DAY: Duration = Duration::from_secs(20 * 60 * 60);
/// How long Setup may take before it's stopped and the update undone.
const SETUP_LIMIT: Duration = Duration::from_secs(10 * 60);
/// How long a run from a terminal or Asset Check waits for another run to finish.
const LOCK_WAIT: Duration = Duration::from_secs(10 * 60);

const OK: u8 = 0;
const FAILED: u8 = 1;
const USAGE: u8 = 2;
const OFF: u8 = 3;
const NEWER: u8 = 10;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Now,
    Check,
    Background,
}

/// The updater's `main`: `fn main() -> ExitCode { app_update::main(&APP) }`.
pub fn main(app: &App) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] | ["--now"] => Mode::Now,
        ["--check"] => Mode::Check,
        ["--background"] => Mode::Background,
        ["--help" | "-h" | "/?"] => {
            println!("{}", usage(app));
            return ExitCode::from(OK);
        }
        _ => {
            eprintln!("{}", usage(app));
            return ExitCode::from(USAGE);
        }
    };
    ExitCode::from(run(app, mode))
}

fn usage(app: &App) -> String {
    format!(
        "{updater}: updates {name} {version} from {home}/releases\n\
         \n\
         {updater}                 check, and install a newer release now\n\
         {updater} --check         only say whether a newer release is out (exit code 10)\n\
         {updater} --background    what {name} starts: wait, then check at most once a day\n\
         \n\
         system.toml, beside {name}, turns updates off: [update] enabled = false",
        updater = app.updater.trim_end_matches(".exe"),
        name = app.name,
        version = app.version,
        home = app.homepage.trim_end_matches('/'),
    )
}

fn run(app: &App, mode: Mode) -> u8 {
    if !cfg!(windows) {
        println!("{} updates itself only on Windows", app.name);
        return OFF;
    }
    let Some(dir) = exe_dir() else {
        eprintln!("can't tell which folder {} is in", app.name);
        return FAILED;
    };
    let echo = mode != Mode::Background;
    if !files::is_installed(&dir) {
        // A dev build: no log beside it either.
        if echo {
            println!(
                "{} isn't an installed copy (no uninstaller beside it): not updating it",
                dir.display()
            );
        }
        return OFF;
    }
    let log = Log::new(Some(dir.join(files::LOG)), echo);
    if mode == Mode::Check {
        return check(app, &log);
    }
    if mode == Mode::Background {
        std::thread::sleep(DELAY);
    }
    let Some(_lock) = lock(
        &dir,
        if mode == Mode::Background {
            Duration::ZERO
        } else {
            LOCK_WAIT
        },
    ) else {
        // Another run is updating; it does what this one would.
        if echo {
            log.line("another update of this copy is running");
        }
        return if echo { FAILED } else { OK };
    };
    update(app, &dir, mode, &log)
}

fn check(app: &App, log: &Log) -> u8 {
    let source = match Source::for_app(app.homepage) {
        Ok(source) => source,
        Err(error) => {
            log.line(&error);
            return FAILED;
        }
    };
    match source.latest() {
        Ok(Some(tag)) if version::is_newer(&tag, app.version) => {
            log.line(&format!("{} {tag} is out ({} here)", app.name, app.version));
            NEWER
        }
        Ok(latest) => {
            log.line(&format!(
                "{} {} is up to date (latest release: {})",
                app.name,
                app.version,
                latest.as_deref().unwrap_or("none")
            ));
            OK
        }
        Err(error) => {
            log.line(&format!("can't check {}: {error}", source.describe()));
            FAILED
        }
    }
}

fn update(app: &App, dir: &Path, mode: Mode, log: &Log) -> u8 {
    match install::recover(dir, log) {
        Ok(Recovery::SetupRunning) => {
            log.line("Setup from an earlier run is still going; leaving it");
            return OK;
        }
        Ok(_) => {}
        Err(error) => {
            log.line(&error);
            return FAILED;
        }
    }
    match system::updates_enabled(dir) {
        Ok(true) => {}
        Ok(false) => {
            log.line(&format!(
                "updates are off on this computer ({})",
                system::FILE
            ));
            return OFF;
        }
        Err(error) => {
            log.line(&format!("{error}; updates stay off until it's fixed"));
            return OFF;
        }
    }
    let (deleted, kept) = files::remove_leftovers(dir);
    if deleted + kept > 0 {
        log.line(&format!(
            "files left by an earlier update: {deleted} deleted, {kept} still in use"
        ));
    }
    if mode == Mode::Background && checked_recently(dir) {
        return OK;
    }
    let source = match Source::for_app(app.homepage) {
        Ok(source) => source,
        Err(error) => {
            log.line(&error);
            return FAILED;
        }
    };
    let latest = match source.latest() {
        Ok(latest) => latest,
        Err(error) => {
            log.line(&format!("can't check {}: {error}", source.describe()));
            return FAILED;
        }
    };
    note_checked(dir);
    let tag = match latest {
        Some(tag) if version::is_newer(&tag, app.version) => tag,
        latest => {
            log.line(&format!(
                "{} {} is up to date (latest release: {})",
                app.name,
                app.version,
                latest.as_deref().unwrap_or("none")
            ));
            return OK;
        }
    };
    let work = std::env::temp_dir()
        .join("app-update")
        .join(format!("{}-{tag}", app.updater.trim_end_matches(".exe")));
    let _ = std::fs::remove_dir_all(&work);
    log.line(&format!(
        "{} {tag} is out ({} here); downloading it from {}",
        app.name,
        app.version,
        source.describe()
    ));
    let installer = match source.download(&tag, app.asset, &work) {
        Ok(installer) => installer,
        Err(error) => {
            log.line(&format!("download failed: {error}"));
            let _ = std::fs::remove_dir_all(&work);
            return FAILED;
        }
    };
    log.line(&format!("installing {tag} into {}", dir.display()));
    let setup_log = work.join("setup.log");
    let setup = install::setup_command(&installer, dir, &setup_log);
    match install::install(dir, &tag, setup, SETUP_LIMIT, log) {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&work);
            OK
        }
        Err(error) => {
            log.line(&format!(
                "{tag} wasn't installed: {error}. Setup's log: {}",
                setup_log.display()
            ));
            FAILED
        }
    }
}

/// The folder the running exe is in.
fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

/// Takes `update.lock` for this run, waiting up to `wait` for another run to let go. Held open
/// and shared with nobody, so Windows lets go of it when the process ends, however it ends.
fn lock(dir: &Path, wait: Duration) -> Option<std::fs::File> {
    let started = std::time::Instant::now();
    loop {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            options.share_mode(0);
        }
        if let Ok(file) = options.open(dir.join(files::LOCK)) {
            return Some(file);
        }
        if started.elapsed() >= wait {
            return None;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Whether a check succeeded less than [`ONCE_A_DAY`] ago.
fn checked_recently(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(files::STATE))
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .is_some_and(|then| now_secs().saturating_sub(then) < ONCE_A_DAY.as_secs())
}

fn note_checked(dir: &Path) {
    let _ = std::fs::write(dir.join(files::STATE), format!("{}\n", now_secs()));
}

/// [`crate::at_launch`]: off the app's thread, so nothing here delays its first frame.
pub fn at_launch(app: &'static App) {
    if !cfg!(windows) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("app-update".into())
        .spawn(move || launch(app));
}

fn launch(app: &App) {
    let Some(dir) = exe_dir() else {
        return;
    };
    if !files::is_installed(&dir) {
        return;
    }
    let log = Log::new(Some(dir.join(files::LOG)), false);
    if let Err(error) = system::ensure(&dir, app.name) {
        log.line(&format!(
            "can't write {}: {error}",
            system::path(&dir).display()
        ));
    }
    if system::updates_enabled(&dir) != Ok(true) {
        return;
    }
    let updater = dir.join(app.updater);
    if !updater.is_file() {
        log.line(&format!(
            "{} is missing, so {} can't update itself",
            updater.display(),
            app.name
        ));
        return;
    }
    if let Err(error) = start_background(&updater, &dir) {
        log.line(&format!("can't start {}: {error}", updater.display()));
    }
}

/// Starts the updater detached: no window, below-normal priority, outliving the app. Out of the
/// app's job if Windows allows it, so a job that ends with the app doesn't end the updater too.
fn start_background(updater: &Path, dir: &Path) -> std::io::Result<()> {
    let spawn = |flags: u32| {
        let mut command = Command::new(updater);
        command
            .arg("--background")
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(flags);
        }
        #[cfg(not(windows))]
        let _ = flags;
        command.spawn().map(drop)
    };
    let flags = CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS | CREATE_NEW_PROCESS_GROUP;
    spawn(flags | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| spawn(flags))
}
