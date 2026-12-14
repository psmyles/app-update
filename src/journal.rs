//! `update-journal.txt`: what an update is doing, written before each step is taken, so a run cut
//! short (the updater killed, the computer switched off) can be finished or undone by the next.
//!
//! ```text
//! tag v0.8.1
//! copy <file>\t<file>.bak       the uninstaller, copied before Setup runs
//! rename <file>\t<file>.old     every other installed file, renamed out of Setup's way
//! setup                         every file is aside; Setup is about to start
//! pid 1234                      Setup's process
//! ok                            Setup succeeded: what's left is deleting .bak and .old files
//! ```
//!
//! `setup` comes before Setup starts, so from the moment Setup could write a file, the journal
//! says every installed file was already aside: undoing may then delete whatever is at an
//! installed file's name. Without `setup`, undoing only renames back.
//!
//! A tab separates the two paths: Windows file names can't contain one. The file exists only while
//! an update is in progress.

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::files;

pub struct Journal {
    file: File,
}

/// What a journal says happened.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub tag: String,
    pub copied: Vec<(PathBuf, PathBuf)>,
    pub renamed: Vec<(PathBuf, PathBuf)>,
    pub setup: bool,
    pub setup_pid: Option<u32>,
    pub ok: bool,
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join(files::JOURNAL)
}

impl Journal {
    /// Starts a journal for installing `tag`, replacing any earlier one.
    pub fn begin(dir: &Path, tag: &str) -> std::io::Result<Journal> {
        let mut journal = Journal {
            file: File::create(path(dir))?,
        };
        journal.note(&format!("tag {tag}"))?;
        Ok(journal)
    }

    /// One line, on disk before this returns.
    pub fn note(&mut self, line: &str) -> std::io::Result<()> {
        self.file.write_all(line.as_bytes())?;
        self.file.write_all(b"\n")?;
        self.file.sync_data()
    }

    pub fn copy(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.note(&format!("copy {}\t{}", from.display(), to.display()))
    }

    pub fn rename(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.note(&format!("rename {}\t{}", from.display(), to.display()))
    }
}

/// The journal in `dir`, if an update left one.
pub fn read(dir: &Path) -> std::io::Result<Option<Record>> {
    let text = match std::fs::read_to_string(path(dir)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut record = Record::default();
    for line in text.lines() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let pair = || {
            rest.split_once('\t')
                .map(|(from, to)| (PathBuf::from(from), PathBuf::from(to)))
        };
        match word {
            "tag" => record.tag = rest.to_owned(),
            "copy" => record.copied.extend(pair()),
            "rename" => record.renamed.extend(pair()),
            "setup" => record.setup = true,
            "pid" => record.setup_pid = rest.trim().parse().ok(),
            "ok" => record.ok = true,
            // A line cut short by a crash says nothing: the step it announced wasn't taken.
            _ => {}
        }
    }
    Ok(Some(record))
}

pub fn remove(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path(dir)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_journal_reads_back_as_written() {
        let dir = std::env::temp_dir().join(format!("app-update-journal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir).unwrap(), None);

        let mut journal = Journal::begin(&dir, "v0.8.1").unwrap();
        journal
            .copy(&dir.join("unins000.dat"), &dir.join("unins000.dat.bak"))
            .unwrap();
        journal
            .rename(&dir.join("my app.exe"), &dir.join("my app.exe.old"))
            .unwrap();
        journal.note("setup").unwrap();
        journal.note("pid 1234").unwrap();
        journal.note("ren").unwrap();
        drop(journal);

        let record = read(&dir).unwrap().unwrap();
        assert_eq!(record.tag, "v0.8.1");
        assert_eq!(
            record.copied,
            [(dir.join("unins000.dat"), dir.join("unins000.dat.bak"))]
        );
        assert_eq!(
            record.renamed,
            [(dir.join("my app.exe"), dir.join("my app.exe.old"))]
        );
        assert!(record.setup);
        assert_eq!(record.setup_pid, Some(1234));
        assert!(!record.ok);

        remove(&dir).unwrap();
        assert_eq!(read(&dir).unwrap(), None);
        remove(&dir).unwrap();
    }
}
