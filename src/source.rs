//! Where updates come from: the app's GitHub releases, or a folder standing in for them.
//!
//! GitHub is asked through Windows' own `curl.exe` (in every Windows 10 since 1803), so the
//! updater links no HTTP or TLS stack, and the certificates it trusts are Windows' own, which is
//! what a studio's TLS-inspecting proxy installs into. A proxy is taken from `HTTPS_PROXY`, as
//! curl does; Windows' own proxy setting isn't read.
//!
//! The newest release is found without GitHub's API, which allows only 60 requests an hour from
//! one address (a studio behind one NAT would run out): `releases/latest` redirects to
//! `releases/tag/<tag>`, and the files come from `releases/download/<tag>/<name>`, by that exact
//! tag, so a release published between the check and the download can't mix versions. Drafts and
//! pre-releases are never `latest`.
//!
//! [`SOURCE_VAR`] names a folder to use instead, for testing an update before anything is
//! published: `latest.txt` there holds the tag, and `<tag>\<name>` the files.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

/// The environment variable naming a folder to take updates from instead of GitHub.
pub const SOURCE_VAR: &str = "APP_UPDATE_SOURCE";

/// How long asking for the latest release may take.
const CHECK_SECONDS: &str = "30";
/// How long one download may take.
const DOWNLOAD_SECONDS: &str = "900";

pub enum Source {
    GitHub { repo: String },
    Folder(PathBuf),
}

impl Source {
    /// The folder in [`SOURCE_VAR`] if it's set, otherwise the GitHub repository in `homepage`.
    pub fn for_app(homepage: &str) -> Result<Source, String> {
        if let Some(folder) = std::env::var_os(SOURCE_VAR).filter(|v| !v.is_empty()) {
            return Ok(Source::Folder(PathBuf::from(folder)));
        }
        repo_of(homepage)
            .map(|repo| Source::GitHub { repo })
            .ok_or_else(|| format!("{homepage} isn't a GitHub repository's address"))
    }

    pub fn describe(&self) -> String {
        match self {
            Source::GitHub { repo } => format!("https://github.com/{repo}/releases"),
            Source::Folder(folder) => format!("{} ({SOURCE_VAR})", folder.display()),
        }
    }

    /// The newest release's tag; `None` when there's no release.
    pub fn latest(&self) -> Result<Option<String>, String> {
        match self {
            Source::GitHub { repo } => {
                let url = format!("https://github.com/{repo}/releases/latest");
                let out = curl(&[
                    "--silent",
                    "--show-error",
                    "--head",
                    "--max-time",
                    CHECK_SECONDS,
                    "--output",
                    if cfg!(windows) { "NUL" } else { "/dev/null" },
                    "--write-out",
                    "%{http_code} %{redirect_url}",
                    &url,
                ])?;
                tag_from_redirect(&out, repo)
            }
            Source::Folder(folder) => {
                let file = folder.join("latest.txt");
                let text = std::fs::read_to_string(&file)
                    .map_err(|e| format!("can't read {}: {e}", file.display()))?;
                let tag = text.trim();
                Ok((!tag.is_empty()).then(|| tag.to_owned()))
            }
        }
    }

    /// Downloads release `tag`'s file `name` to `dest`.
    fn fetch(&self, tag: &str, name: &str, dest: &Path) -> Result<(), String> {
        match self {
            Source::GitHub { repo } => {
                let url = format!("https://github.com/{repo}/releases/download/{tag}/{name}");
                let dest = dest.to_string_lossy();
                curl(&[
                    "--fail",
                    "--silent",
                    "--show-error",
                    "--location",
                    "--retry",
                    "2",
                    "--max-time",
                    DOWNLOAD_SECONDS,
                    "--output",
                    &dest,
                    &url,
                ])
                .map(drop)
            }
            Source::Folder(folder) => {
                let from = folder.join(tag).join(name);
                std::fs::copy(&from, dest)
                    .map(drop)
                    .map_err(|e| format!("can't copy {}: {e}", from.display()))
            }
        }
    }

    /// Downloads release `tag`'s installer `asset` into `dir` and checks it against the
    /// `<asset>.sha256` published beside it. Returns the installer's path.
    pub fn download(&self, tag: &str, asset: &str, dir: &Path) -> Result<PathBuf, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        let installer = dir.join(asset);
        let sums = dir.join(format!("{asset}.sha256"));
        self.fetch(tag, &format!("{asset}.sha256"), &sums)?;
        self.fetch(tag, asset, &installer)?;
        let text = std::fs::read_to_string(&sums)
            .map_err(|e| format!("can't read {}: {e}", sums.display()))?;
        let expected =
            expected_sha256(&text).ok_or_else(|| format!("{asset}.sha256 holds no SHA-256"))?;
        let actual = sha256_of(&installer)?;
        if actual != expected {
            return Err(format!(
                "{asset} doesn't match its .sha256 (got {actual}, expected {expected})"
            ));
        }
        Ok(installer)
    }
}

/// `https://github.com/<owner>/<repo>` to `<owner>/<repo>`.
fn repo_of(homepage: &str) -> Option<String> {
    let repo = homepage
        .trim()
        .trim_end_matches('/')
        .strip_prefix("https://github.com/")?;
    let mut parts = repo.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (parts.next().is_none() && !owner.is_empty() && !name.is_empty()).then(|| repo.to_owned())
}

/// The tag out of curl's `<status> <redirect>` for `releases/latest`. A repository without
/// releases redirects to its releases page instead of a tag.
fn tag_from_redirect(out: &str, repo: &str) -> Result<Option<String>, String> {
    let (status, redirect) = out.trim().split_once(' ').unwrap_or((out.trim(), ""));
    if !matches!(status, "301" | "302" | "303" | "307" | "308") {
        return Err(format!(
            "GitHub answered HTTP {status} for {repo}'s latest release"
        ));
    }
    let marker = "/releases/tag/";
    Ok(redirect
        .find(marker)
        .map(|at| {
            redirect[at + marker.len()..]
                .trim_end_matches('/')
                .to_owned()
        })
        .filter(|tag| !tag.is_empty() && !tag.contains(['/', '?', '#', '%'])))
}

/// The first 64-hex-digit word of a `.sha256` file (`sha256sum` writes `<hex>  <name>`).
fn expected_sha256(text: &str) -> Option<String> {
    text.split_whitespace()
        .next()
        .filter(|word| word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
}

fn sha256_of(path: &Path) -> Result<String, String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("can't read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Runs curl, returning what it printed; its error output becomes the error.
fn curl(args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(curl_exe());
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(crate::run::CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|e| format!("can't run curl: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let said = String::from_utf8_lossy(&output.stderr);
        Err(format!("curl failed ({}): {}", output.status, said.trim()))
    }
}

/// Windows' own curl, by its full path: never one that happens to be first on PATH.
fn curl_exe() -> PathBuf {
    match std::env::var_os("SystemRoot") {
        Some(root) if cfg!(windows) => PathBuf::from(root).join("System32").join("curl.exe"),
        _ => PathBuf::from("curl"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repository_comes_from_the_homepage() {
        assert_eq!(
            repo_of("https://github.com/psmyles/fire").as_deref(),
            Some("psmyles/fire")
        );
        assert_eq!(
            repo_of("https://github.com/psmyles/fire/").as_deref(),
            Some("psmyles/fire")
        );
        assert_eq!(repo_of("https://example.com/psmyles/fire"), None);
        assert_eq!(repo_of("https://github.com/psmyles"), None);
        assert_eq!(repo_of("https://github.com/psmyles/fire/releases"), None);
    }

    #[test]
    fn the_tag_comes_from_the_latest_redirect() {
        let fire = "psmyles/fire";
        assert_eq!(
            tag_from_redirect(
                "302 https://github.com/psmyles/fire/releases/tag/v0.8.0",
                fire
            ),
            Ok(Some("v0.8.0".to_owned()))
        );
        assert_eq!(
            tag_from_redirect("302 https://github.com/psmyles/fire/releases", fire),
            Ok(None)
        );
        assert!(tag_from_redirect("404 ", fire).is_err());
        assert!(tag_from_redirect("200 ", fire).is_err());
    }

    #[test]
    fn a_sha256_file_is_read_as_sha256sum_writes_it() {
        let hex = "ab".repeat(32);
        assert_eq!(
            expected_sha256(&format!("{hex}  Fire-setup-windows-x64.exe\n")),
            Some(hex.clone())
        );
        assert_eq!(expected_sha256(&hex.to_uppercase()), Some(hex));
        assert_eq!(expected_sha256("not a hash"), None);
        assert_eq!(expected_sha256(""), None);
    }

    #[test]
    fn a_folder_stands_in_for_the_releases() {
        let root = std::env::temp_dir().join(format!("app-update-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let release = root.join("releases").join("v1.2.3");
        std::fs::create_dir_all(&release).unwrap();
        std::fs::write(root.join("releases").join("latest.txt"), "v1.2.3\n").unwrap();
        std::fs::write(release.join("App-setup.exe"), b"installer bytes").unwrap();
        let sum = sha256_of(&release.join("App-setup.exe")).unwrap();
        std::fs::write(
            release.join("App-setup.exe.sha256"),
            format!("{sum}  App-setup.exe\n"),
        )
        .unwrap();

        let source = Source::Folder(root.join("releases"));
        assert_eq!(source.latest(), Ok(Some("v1.2.3".to_owned())));
        let got = source
            .download("v1.2.3", "App-setup.exe", &root.join("dl"))
            .unwrap();
        assert_eq!(std::fs::read(got).unwrap(), b"installer bytes");

        std::fs::write(release.join("App-setup.exe.sha256"), "00".repeat(32)).unwrap();
        let wrong = source.download("v1.2.3", "App-setup.exe", &root.join("dl2"));
        assert!(wrong.unwrap_err().contains("doesn't match"));
    }
}
