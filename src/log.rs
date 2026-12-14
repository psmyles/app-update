//! `update.log`, beside the app: one line per event, so "why didn't it update?" has an answer.
//! It starts again when it passes [`MAX_BYTES`]. Run by hand, the updater also prints each line.

use std::io::Write as _;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// The size the log may reach before it starts again.
const MAX_BYTES: u64 = 256 * 1024;

pub struct Log {
    path: Option<PathBuf>,
    echo: bool,
}

impl Log {
    /// A log in `path` (none: print only); `echo` also prints each line.
    pub fn new(path: Option<PathBuf>, echo: bool) -> Self {
        if let Some(path) = &path
            && std::fs::metadata(path).is_ok_and(|meta| meta.len() > MAX_BYTES)
        {
            let _ = std::fs::remove_file(path);
        }
        Log { path, echo }
    }

    pub fn line(&self, text: &str) {
        if self.echo {
            println!("{text}");
        }
        let Some(path) = &self.path else {
            return;
        };
        let stamped = format!("{} [{}] {text}\n", utc_now(), std::process::id());
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = file.write_all(stamped.as_bytes());
        }
    }
}

/// Now as `YYYY-MM-DD HH:MM:SSZ`.
fn utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    utc(secs)
}

/// Unix seconds as `YYYY-MM-DD HH:MM:SSZ` (the proleptic Gregorian calendar; Howard Hinnant's
/// days-to-civil algorithm).
fn utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_utc_dates() {
        assert_eq!(utc(0), "1970-01-01 00:00:00Z");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00:00Z");
        assert_eq!(utc(1_797_248_399), "2026-12-14 11:39:59Z");
    }
}
