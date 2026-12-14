# app-update

Silent background updates from GitHub Releases for Fire, 3D Review and Launcher, on Windows.

Each app starts its updater when it opens. The updater waits a little, so it never competes with
the app showing its first image or model, checks the app's latest GitHub release at most once a
day, and installs it while the app keeps running: every installed file is renamed to `*.old`
first, so the release's installer finds nothing in use and closes nothing. The next launch is the
new version. A failed, stopped or interrupted update is undone, and the app is left byte for byte
as it was. Nothing asks the user anything.

## What it is not

- **Not for macOS yet.** Off Windows, `at_launch` does nothing and the updater says it can't
  update.
- **Not a downgrade tool.** Updates only go forward: a build newer than the latest release (a
  pre-release someone is trying, a dev build) is never replaced. A bad release is fixed by a newer
  one.
- **No prompt and no notice.** The `update.log` beside the app says what happened and why.

## Using it from an app

The app's repository depends on a tagged release:

```toml
app-update = { git = "https://github.com/psmyles/app-update", tag = "v0.1.0" }
```

To build against unreleased changes, patch it for one command, as with fire-decode:

```text
cargo build --config "patch.'https://github.com/psmyles/app-update'.app-update.path='../app-update'"
```

Keep the resulting `Cargo.lock` change out of commits.

1. **An updater crate** in the app's workspace, e.g. `crates/fire-update`, building
   `fire-update.exe`. Its library holds the app's `app_update::App`, filled from `product.json` by
   its `build.rs`; its `main` is `fn main() -> ExitCode { app_update::main(&APP) }`. Cargo can't
   build a dependency's binary into another workspace, so each app has these few lines.
2. **The app calls `app_update::at_launch(&APP)`** when it opens a window (not from its console
   tool). It returns at once.
3. **`product.json` names the installer asset** every release carries, e.g.
   `Fire-setup-windows-x64.exe`, and the release uploads it with a `<asset>.sha256` beside it
   (`sha256sum` format).
4. **The installer** is per-user Inno Setup (no all-users option), ships the updater beside the
   app, has no `AppMutex` (Setup would refuse to run while the app is open), and removes the
   updater's files on uninstall:

   ```ini
   [UninstallDelete]
   Type: files; Name: "{app}\*.old"
   Type: files; Name: "{app}\*.bak"
   Type: files; Name: "{app}\system.toml"
   Type: files; Name: "{app}\update.log"
   Type: files; Name: "{app}\update-state.txt"
   Type: files; Name: "{app}\update-journal.txt"
   Type: files; Name: "{app}\update.lock"
   ```

## The updater

```text
fire-update                 check, and install a newer release now (a terminal, Asset Check)
fire-update --check         only say whether a newer release is out (exit code 10 if so)
fire-update --background    what Fire starts: wait 30 s, then check at most once a day
```

Exit codes: 0 up to date or updated, 1 failed, 2 unknown command line, 3 updates are off here
(`system.toml`, a dev build, or not Windows), 10 a newer release (`--check`).

A copy counts as installed only when Inno's uninstaller (`unins000.exe`) is beside it, so a dev
build in `target/release` is never updated.

### `system.toml`

Beside the app, written by the app on its first launch if it isn't there, and never rewritten:

```toml
[update]
enabled = true
```

`enabled = false` turns updates off on that computer (Asset Check honours it too). A file that
can't be parsed also turns them off, and the log says why: a mistyped `enabled = false` must not
update anyway. A setting a later version adds reads as its default when the file doesn't have it.

### Files beside the app

| File | What |
|---|---|
| `update.log` | One line per event; starts again past 256 KB |
| `update-state.txt` | When the last check succeeded |
| `update-journal.txt` | Only while an update runs: each step, written before it's taken |
| `update.lock` | Held open while a run works, so two runs never update one copy |
| `*.old`, `*.bak` | The previous version's files, until nothing has them open |

None of these is ever renamed by an update.

## How an update runs

1. Finish or undo what an earlier run left (the journal), unless its Setup is still running.
2. Stop if `system.toml` turns updates off; delete leftover `*.old` and `*.bak` files.
3. Ask GitHub for `releases/latest` (a redirect to the tag; no API call, so no rate limit), through
   Windows' own `curl.exe`. Stop if it isn't newer.
4. Download `<asset>` and `<asset>.sha256` from that exact tag into `%TEMP%\app-update`, and check
   the hash.
5. Copy `unins000.*` to `.bak` (Setup must find the uninstaller to keep one uninstall log) and
   rename every other installed file to `.old`.
6. Run Setup: `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCLOSEAPPLICATIONS
   /NORESTARTAPPLICATIONS /DIR=<this folder>`, stopped after 10 minutes.
7. Exit code 0: delete the `.bak` files, and the `.old` files nothing has open. Anything else:
   remove what Setup wrote, rename the `.old` files back, copy the `.bak` files back.

Windows lets a running exe or loaded DLL be renamed but not overwritten or deleted, which is what
step 5 relies on. A prototype checked every step in Windows Sandbox with the released Fire,
3D Review and Launcher installers on 2026-12-14: the apps kept running, a checker mid-check kept
running, Launcher's Asset Check window kept its exit code, a failure and a killed Setup were both
undone to identical files, and the next launch was the new version.

## Testing an update before publishing it

`APP_UPDATE_SOURCE` names a folder to use instead of GitHub:

```text
<folder>\latest.txt                         the tag, e.g. v0.9.0
<folder>\v0.9.0\Fire-setup-windows-x64.exe
<folder>\v0.9.0\Fire-setup-windows-x64.exe.sha256
```

```text
set APP_UPDATE_SOURCE=D:\updates
"%LOCALAPPDATA%\Programs\Fire\fire-update.exe"
```

## Checks

```text
cargo fmt --check
cargo clippy --all-targets
cargo test
```

Clippy's `all` group is denied in `Cargo.toml`, and `unsafe` is forbidden. The install tests run
real processes on Windows: a stand-in Setup (`cmd`), and a copy of `PING.EXE` as a running app.
