//! Versions: `v0.8.1` (a release tag) or `0.8.1` (a build's own version), compared numerically on
//! `major.minor.patch`.
//!
//! Only a release whose tag reads as a plain version, and is newer than this build, is installed:
//! updates never go back, so a build newer than the latest release (a pre-release someone is
//! trying, or a dev build) is never replaced by it. Anything after a `-` or `+` makes a tag a
//! pre-release, which is never offered; on this build's own version it is ignored, so `0.9.0-rc1`
//! stays until a release newer than `0.9.0` comes out.

/// `major.minor.patch`; missing parts read as zero.
pub type Version = (u64, u64, u64);

/// `v0.4.1` / `0.4.1` to `(0, 4, 1)`; `None` for anything else.
fn numbers(core: &str) -> Option<Version> {
    let mut parts = core.split('.').map(|part| part.parse::<u64>());
    let major = parts.next()?.ok()?;
    let minor = parts.next().unwrap_or(Ok(0)).ok()?;
    let patch = parts.next().unwrap_or(Ok(0)).ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// A release tag as a version; `None` for a pre-release or a tag that isn't a version.
pub fn of_tag(tag: &str) -> Option<Version> {
    let text = tag.trim().trim_start_matches(['v', 'V']);
    if text.contains(['-', '+']) {
        return None;
    }
    numbers(text)
}

/// This build's own version; a pre-release suffix is ignored.
pub fn of_build(version: &str) -> Option<Version> {
    let text = version.trim().trim_start_matches(['v', 'V']);
    numbers(text.split(['-', '+']).next()?)
}

/// Whether release `tag` should replace the build at `current`.
pub fn is_newer(tag: &str, current: &str) -> bool {
    match (of_tag(tag), of_build(current)) {
        (Some(tag), Some(current)) => tag > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically_not_as_text() {
        assert!(is_newer("v0.4.2", "0.4.1"));
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("V1.0.0", "0.9.9"));
        assert!(!is_newer("v0.4.1", "0.4.1"));
        assert!(!is_newer("v0.4.0", "0.4.1"));
    }

    #[test]
    fn a_pre_release_tag_is_never_offered() {
        assert!(!is_newer("v0.5.0-beta", "0.4.1"));
        assert!(!is_newer("v0.5.0+build7", "0.4.1"));
    }

    #[test]
    fn a_pre_release_build_keeps_its_version_until_something_newer_ships() {
        assert!(!is_newer("v0.9.0", "0.9.0-rc1"));
        assert!(is_newer("v0.9.1", "0.9.0-rc1"));
    }

    #[test]
    fn a_tag_that_is_not_a_version_is_never_offered() {
        for tag in ["nightly", "", "v", "v1.2.3.4", "v1.x"] {
            assert!(!is_newer(tag, "0.1.0"), "{tag:?}");
        }
        assert!(!is_newer("v9.9.9", "not a version"));
    }
}
