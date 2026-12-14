//! Installing a release under a running app, and undoing it when it fails.
//!
//! Every installed file is renamed to `*.old` and the uninstaller copied to `*.bak` (see the
//! crate's documentation for why), then Setup runs silently, told never to close a running app:
//! with nothing of the app's left at the names it writes, nothing is in use. On success the
//! `.bak` files go and so do the `.old` files nothing has open; the rest go on a later run. On a
//! failure, a time-out or a crash ([`recover`] on the next run), whatever Setup wrote is removed,
//! the renamed files go back and the uninstaller is copied back: the app is as it was, byte for
//! byte. The journal (`journal.rs`) is written before each step.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::files;
use crate::journal::{self, Journal, Record};
use crate::log::Log;

/// Setup's switches: silent, no questions, never close or restart a running app (it would find
/// none of its files in use anyway), into the folder the updater is in.
pub fn setup_command(installer: &Path, dir: &Path, setup_log: &Path) -> Command {
    let mut command = Command::new(installer);
    command.args([
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/NOCLOSEAPPLICATIONS",
        "/NORESTARTAPPLICATIONS",
    ]);
    command.arg(format!("/DIR={}", dir.display()));
    command.arg(format!("/LOG={}", setup_log.display()));
    command
}

/// What Inno Setup's exit code means.
fn setup_says(code: i32) -> &'static str {
    match code {
        0 => "installed",
        1 => "Setup couldn't start",
        2 => "Setup was cancelled before it installed anything",
        3 => "Setup hit an error before installing",
        4 => "Setup hit an error while installing",
        5 => "Setup stopped: a file couldn't be replaced, or it was cancelled",
        6 => "Setup was killed",
        7 => "Setup decided it couldn't go ahead",
        8 => "Setup decided it couldn't go ahead until Windows restarts",
        _ => "Setup failed",
    }
}

/// Installs with `setup` into `dir` (release `tag`), giving Setup `limit` to finish.
pub fn install(
    dir: &Path,
    tag: &str,
    mut setup: Command,
    limit: Duration,
    log: &Log,
) -> Result<(), String> {
    let mut journal =
        Journal::begin(dir, tag).map_err(|e| format!("can't write the journal: {e}"))?;
    if let Err(error) = move_aside(dir, &mut journal) {
        drop(journal);
        let undone = undo_from_journal(dir, log);
        return Err(format!("{error}; {undone}"));
    }
    let outcome = journal
        .note("setup")
        .map_err(|e| format!("can't write the journal: {e}"))
        .and_then(|()| run_setup(&mut setup, limit, &mut journal));
    match outcome {
        Ok(()) => {
            let _ = journal.note("ok");
            drop(journal);
            log.line(&format!("{tag} installed"));
            finish_from_journal(dir, log);
            Ok(())
        }
        Err(error) => {
            drop(journal);
            let undone = undo_from_journal(dir, log);
            Err(format!("{error}; {undone}"))
        }
    }
}

/// Copies the uninstaller to `.bak` and renames every other installed file to `.old`, each step
/// journalled first.
fn move_aside(dir: &Path, journal: &mut Journal) -> Result<(), String> {
    let all = files::all(dir).map_err(|e| format!("can't list {}: {e}", dir.display()))?;
    for file in all.iter().filter(|f| !files::is_own(f)) {
        if files::is_uninstaller(dir, file) {
            let bak = files::bak_name(file);
            journal
                .copy(file, &bak)
                .map_err(|e| format!("can't write the journal: {e}"))?;
            std::fs::copy(file, &bak).map_err(|e| format!("can't copy {}: {e}", file.display()))?;
        } else {
            let old = files::old_name(file);
            journal
                .rename(file, &old)
                .map_err(|e| format!("can't write the journal: {e}"))?;
            std::fs::rename(file, &old)
                .map_err(|e| format!("can't rename {}: {e}", file.display()))?;
        }
    }
    Ok(())
}

/// Runs Setup, waiting at most `limit`; a Setup that overruns is killed with everything it
/// started (Inno's worker is a child process).
fn run_setup(setup: &mut Command, limit: Duration, journal: &mut Journal) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        setup.creation_flags(crate::run::CREATE_NO_WINDOW);
    }
    let mut child = setup
        .spawn()
        .map_err(|e| format!("can't start Setup: {e}"))?;
    let _ = journal.note(&format!("pid {}", child.id()));
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let code = status.code().unwrap_or(-1);
                return if code == 0 {
                    Ok(())
                } else {
                    Err(format!("{} (exit code {code})", setup_says(code)))
                };
            }
            Ok(None) if started.elapsed() >= limit => {
                kill_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "Setup didn't finish in {} s and was stopped",
                    limit.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(250)),
            Err(error) => return Err(format!("can't wait for Setup: {error}")),
        }
    }
}

fn kill_tree(pid: u32) {
    let mut command = Command::new("taskkill");
    command.args(["/T", "/F", "/PID", &pid.to_string()]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(crate::run::CREATE_NO_WINDOW);
    }
    let _ = command.output();
}

/// Whether process `pid` is still running.
fn is_running(pid: u32) -> bool {
    let mut command = Command::new("tasklist");
    command.args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(crate::run::CREATE_NO_WINDOW);
    }
    command
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\"")))
}

/// What the next run does with a journal an earlier run left.
#[derive(Debug, PartialEq, Eq)]
pub enum Recovery {
    /// No journal: no update was cut short.
    Nothing,
    /// Setup had succeeded; its leftovers are cleaned up.
    Finished,
    /// The update was undone: the app is as it was.
    Undone(String),
    /// Setup from the earlier run is still going; leave everything until it ends.
    SetupRunning,
}

/// Finishes or undoes an update an earlier run left in `dir`.
pub fn recover(dir: &Path, log: &Log) -> Result<Recovery, String> {
    let Some(record) = journal::read(dir).map_err(|e| format!("can't read the journal: {e}"))?
    else {
        return Ok(Recovery::Nothing);
    };
    if record.ok {
        log.line(&format!(
            "an earlier run installed {} and stopped before cleaning up; cleaning up",
            record.tag
        ));
        finish(dir, &record, log);
        return Ok(Recovery::Finished);
    }
    if record.setup_pid.is_some_and(is_running) {
        return Ok(Recovery::SetupRunning);
    }
    log.line(&format!(
        "an earlier run's update to {} didn't finish; undoing it",
        record.tag
    ));
    Ok(Recovery::Undone(undo(dir, &record, log)?))
}

fn finish_from_journal(dir: &Path, log: &Log) {
    match journal::read(dir) {
        Ok(Some(record)) => finish(dir, &record, log),
        _ => log.line("can't read the journal back; leftovers go on a later run"),
    }
}

/// After a successful Setup: the `.bak` copies go, the journal goes, then every `.old` file
/// nothing has open. The rest go on a later run.
fn finish(dir: &Path, record: &Record, log: &Log) {
    for (_, bak) in &record.copied {
        let _ = std::fs::remove_file(bak);
    }
    if let Err(error) = journal::remove(dir) {
        log.line(&format!("can't remove the journal: {error}"));
    }
    let (deleted, kept) = files::remove_leftovers(dir);
    if kept > 0 {
        log.line(&format!(
            "{deleted} old files deleted; {kept} still in use, for a later run"
        ));
    }
}

fn undo_from_journal(dir: &Path, log: &Log) -> String {
    match journal::read(dir) {
        Ok(Some(record)) => match undo(dir, &record, log) {
            Ok(done) => done,
            Err(error) => error,
        },
        _ => "can't read the journal to undo the update".to_owned(),
    }
}

/// Puts `dir` back as it was before the update `record` describes. Once Setup may have run,
/// every file of the app's was aside, so whatever is at an installed file's name (or anywhere
/// else, outside the updater's own files) is Setup's, and goes first.
fn undo(dir: &Path, record: &Record, log: &Log) -> Result<String, String> {
    let mut problems = Vec::new();
    let mut removed = 0;
    if record.setup {
        let uninstaller: HashSet<&PathBuf> = record.copied.iter().map(|(file, _)| file).collect();
        let all = files::all(dir).map_err(|e| format!("can't list {}: {e}", dir.display()))?;
        for file in all
            .iter()
            .filter(|f| !files::is_own(f) && !uninstaller.contains(f))
        {
            match std::fs::remove_file(file) {
                Ok(()) => removed += 1,
                Err(error) => problems.push(format!("can't remove {}: {error}", file.display())),
            }
        }
    }
    let mut restored = 0;
    for (file, old) in &record.renamed {
        if !old.exists() {
            // Never renamed: the run stopped between journalling the step and taking it.
            continue;
        }
        match std::fs::rename(old, file) {
            Ok(()) => restored += 1,
            Err(error) => problems.push(format!("can't rename {} back: {error}", old.display())),
        }
    }
    for (file, bak) in &record.copied {
        if bak.exists() {
            match std::fs::copy(bak, file) {
                Ok(_) => {
                    let _ = std::fs::remove_file(bak);
                }
                Err(error) => problems.push(format!("can't copy {} back: {error}", bak.display())),
            }
        }
    }
    if problems.is_empty() {
        journal::remove(dir).map_err(|e| format!("can't remove the journal: {e}"))?;
        let done = format!("undone: {removed} files Setup wrote removed, {restored} put back");
        log.line(&done);
        Ok(done)
    } else {
        // The journal stays, so the next run tries again.
        for problem in &problems {
            log.line(problem);
        }
        Err(format!(
            "couldn't undo everything ({} problems; the next run tries again)",
            problems.len()
        ))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("app-update-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("licenses")).unwrap();
        for (file, text) in [
            ("app.exe", "old app"),
            ("app-cli.exe", "old cli"),
            ("licenses/a.txt", "old licence"),
            ("unins000.exe", "uninstaller"),
            ("unins000.dat", "uninstall log v1"),
            ("system.toml", "[update]\nenabled = true\n"),
        ] {
            std::fs::write(dir.join(file), text).unwrap();
        }
        dir
    }

    fn read(dir: &Path, file: &str) -> String {
        std::fs::read_to_string(dir.join(file)).unwrap_or_else(|_| "<missing>".to_owned())
    }

    fn names(dir: &Path) -> Vec<String> {
        files::all(dir)
            .unwrap()
            .iter()
            .map(|p| {
                p.strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    /// A stand-in for Setup: a `cmd` line run in the install folder.
    fn setup(dir: &Path, script: &str) -> Command {
        let mut command = Command::new("cmd");
        command.args(["/d", "/c", script]).current_dir(dir);
        command
    }

    const SETUP_OK: &str = "(echo new app)>app.exe&(echo new cli)>app-cli.exe&(echo new licence)>licenses\\a.txt&(echo new file)>added.txt&(echo uninstall log v2)>unins000.dat&exit 0";

    #[test]
    fn a_successful_setup_leaves_the_new_files_and_no_leftovers() {
        let dir = folder("ok");
        let log = Log::new(None, false);
        install(
            &dir,
            "v2.0.0",
            setup(&dir, SETUP_OK),
            Duration::from_secs(30),
            &log,
        )
        .unwrap();
        assert_eq!(read(&dir, "app.exe").trim(), "new app");
        assert_eq!(read(&dir, "unins000.dat").trim(), "uninstall log v2");
        assert_eq!(read(&dir, "system.toml"), "[update]\nenabled = true\n");
        assert_eq!(
            names(&dir),
            [
                "added.txt",
                "app-cli.exe",
                "app.exe",
                "licenses/a.txt",
                "system.toml",
                "unins000.dat",
                "unins000.exe"
            ]
        );
    }

    #[test]
    fn a_failed_setup_is_undone_byte_for_byte() {
        let dir = folder("fail");
        let before: Vec<_> = names(&dir)
            .iter()
            .map(|n| (n.clone(), read(&dir, n)))
            .collect();
        let log = Log::new(None, false);
        let script = "(echo new app)>app.exe&(echo junk)>added.txt&(echo half)>unins000.dat&exit 5";
        let error = install(
            &dir,
            "v2.0.0",
            setup(&dir, script),
            Duration::from_secs(30),
            &log,
        )
        .unwrap_err();
        assert!(error.contains("exit code 5"), "{error}");
        assert!(error.contains("undone"), "{error}");
        let after: Vec<_> = names(&dir)
            .iter()
            .map(|n| (n.clone(), read(&dir, n)))
            .collect();
        assert_eq!(after, before);
    }

    #[test]
    fn a_setup_that_overruns_is_stopped_and_undone() {
        let dir = folder("slow");
        let log = Log::new(None, false);
        let script = "(echo new app)>app.exe&ping -n 30 127.0.0.1 >nul&exit 0";
        let error = install(
            &dir,
            "v2.0.0",
            setup(&dir, script),
            Duration::from_secs(2),
            &log,
        )
        .unwrap_err();
        assert!(error.contains("didn't finish"), "{error}");
        assert_eq!(read(&dir, "app.exe"), "old app");
        assert!(!journal::path(&dir).exists());
    }

    #[test]
    fn a_running_exe_is_replaced_while_it_keeps_running() {
        let dir = folder("busy");
        // A real running image: Windows' ping, copied in as the app and left pinging.
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        std::fs::copy(system.join("PING.EXE"), dir.join("app.exe")).unwrap();
        let mut running = Command::new(dir.join("app.exe"))
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            std::fs::write(dir.join("app.exe"), "x").is_err(),
            "a running exe can't be written"
        );

        let log = Log::new(None, false);
        install(
            &dir,
            "v2.0.0",
            setup(&dir, SETUP_OK),
            Duration::from_secs(30),
            &log,
        )
        .unwrap();
        assert_eq!(read(&dir, "app.exe").trim(), "new app");
        assert!(
            running.try_wait().unwrap().is_none(),
            "the old copy keeps running"
        );
        assert!(
            dir.join("app.exe.old").exists(),
            "still running, so it stays for a later run"
        );

        running.kill().unwrap();
        running.wait().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(files::remove_leftovers(&dir), (1, 0));
    }

    #[test]
    fn a_run_cut_short_during_setup_is_undone_by_the_next() {
        let dir = folder("crash");
        let mut journal = Journal::begin(&dir, "v2.0.0").unwrap();
        move_aside(&dir, &mut journal).unwrap();
        journal.note("setup").unwrap();
        drop(journal);
        std::fs::write(dir.join("app.exe"), "half-written").unwrap();
        std::fs::write(dir.join("is-ABC.tmp"), "").unwrap();

        let log = Log::new(None, false);
        assert!(matches!(recover(&dir, &log), Ok(Recovery::Undone(_))));
        assert_eq!(read(&dir, "app.exe"), "old app");
        assert_eq!(read(&dir, "unins000.dat"), "uninstall log v1");
        assert_eq!(
            names(&dir),
            [
                "app-cli.exe",
                "app.exe",
                "licenses/a.txt",
                "system.toml",
                "unins000.dat",
                "unins000.exe"
            ]
        );
        assert_eq!(recover(&dir, &log), Ok(Recovery::Nothing));
    }

    #[test]
    fn a_run_cut_short_while_moving_files_aside_only_renames_back() {
        let dir = folder("early");
        let mut journal = Journal::begin(&dir, "v2.0.0").unwrap();
        journal
            .rename(&dir.join("app.exe"), &dir.join("app.exe.old"))
            .unwrap();
        std::fs::rename(dir.join("app.exe"), dir.join("app.exe.old")).unwrap();
        // Journalled but never taken:
        journal
            .rename(&dir.join("app-cli.exe"), &dir.join("app-cli.exe.old"))
            .unwrap();
        drop(journal);

        let log = Log::new(None, false);
        assert!(matches!(recover(&dir, &log), Ok(Recovery::Undone(_))));
        assert_eq!(read(&dir, "app.exe"), "old app");
        assert_eq!(read(&dir, "app-cli.exe"), "old cli");
        assert_eq!(read(&dir, "licenses/a.txt"), "old licence");
    }

    #[test]
    fn a_run_cut_short_after_a_successful_setup_is_finished_by_the_next() {
        let dir = folder("cleanup");
        let mut journal = Journal::begin(&dir, "v2.0.0").unwrap();
        move_aside(&dir, &mut journal).unwrap();
        journal.note("setup").unwrap();
        std::fs::write(dir.join("app.exe"), "new app").unwrap();
        journal.note("ok").unwrap();
        drop(journal);

        let log = Log::new(None, false);
        assert_eq!(recover(&dir, &log), Ok(Recovery::Finished));
        assert_eq!(read(&dir, "app.exe"), "new app");
        assert!(
            names(&dir)
                .iter()
                .all(|n| !n.ends_with(".old") && !n.ends_with(".bak"))
        );
        assert!(!journal::path(&dir).exists());
    }
}
