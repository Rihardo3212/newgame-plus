//! In-app updates from GitHub Releases (PLAN.md 5.10).
//!
//! The check never blocks startup: callers run it on a worker thread and
//! every network error just means "no update". A new exe is only used after
//! its SHA-256 matches the `.sha256` file published with the release.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::settings::Settings;

/// `owner/name` of the GitHub repository.
pub const REPO: &str = "Rihardo3212/newgame-plus";
pub const RELEASES_PAGE: &str = "https://github.com/Rihardo3212/newgame-plus/releases";
const EXE_ASSET: &str = "ngplus.exe";
const SUM_ASSET: &str = "ngplus.exe.sha256";
/// Checks at most this often unless asked.
const CHECK_EVERY: chrono::Duration = chrono::Duration::hours(20);
/// The exe is ~20 MB; anything far bigger is not ours.
const MAX_EXE_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn version(&self) -> Option<Version> {
        version_of(&self.tag_name)
    }

    pub fn notes(&self) -> &str {
        self.body.as_deref().unwrap_or("").trim()
    }

    fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
    }

    /// Has the exe and its checksum.
    pub fn installable(&self) -> bool {
        self.asset(EXE_ASSET).is_some() && self.asset(SUM_ASSET).is_some()
    }
}

/// `v0.8.0` → 0.8.0.
pub fn version_of(tag: &str) -> Option<Version> {
    Version::parse(tag.trim().trim_start_matches(['v', 'V'])).ok()
}

pub fn current_version() -> Version {
    Version::parse(crate::VERSION).expect("the crate version is semver")
}

/// The newest release that is newer than `current` and has the files the
/// updater needs. Drafts are never offered; pre-releases only when asked.
pub fn pick(releases: &[Release], current: &Version, prereleases: bool) -> Option<Release> {
    releases
        .iter()
        .filter(|r| !r.draft && (prereleases || !r.prerelease) && r.installable())
        .filter_map(|r| r.version().map(|v| (v, r)))
        .filter(|(v, _)| v > current)
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, r)| r.clone())
}

/// Whether the daily check is due.
pub fn due(last_check: Option<&str>, now: chrono::DateTime<chrono::FixedOffset>) -> bool {
    match last_check.and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()) {
        Some(last) => now - last >= CHECK_EVERY || last > now,
        None => true,
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(timeout))
        .user_agent(format!("NewGamePlus-updater/{}", crate::VERSION))
        .build()
        .new_agent()
}

fn net_error(e: ureq::Error) -> Error {
    Error::msg(format!("couldn't reach GitHub: {e}"))
}

/// The newest releases from GitHub, newest first.
pub fn fetch_releases() -> Result<Vec<Release>> {
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=20");
    let mut response = agent(Duration::from_secs(20))
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(net_error)?;
    let text = response
        .body_mut()
        .with_config()
        .limit(5 * 1024 * 1024)
        .read_to_string()
        .map_err(net_error)?;
    serde_json::from_str(&text).map_err(|e| Error::parse("GitHub releases", e))
}

/// Looks for a newer version. With `force` the once-a-day limit and the
/// "check automatically" setting are ignored (the "Check now" button).
/// Saves the time of the check.
pub fn check(settings: &mut Settings, force: bool) -> Result<Option<Release>> {
    let now = chrono::Local::now().fixed_offset();
    if !force && (!settings.check_for_updates || !due(settings.last_update_check.as_deref(), now)) {
        return Ok(None);
    }
    let releases = fetch_releases()?;
    settings.last_update_check = Some(now.to_rfc3339());
    if let Err(e) = settings.save() {
        tracing::warn!(%e, "could not save the update check time");
    }
    Ok(pick(
        &releases,
        &current_version(),
        settings.wants_prereleases(),
    ))
}

/// `"<hash>  ngplus.exe"` → the hash, lower case. A file with just the hash
/// is fine too.
pub fn parse_checksum(text: &str, file: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next().map(|n| n.trim_start_matches('*'));
        let ok_name = name.is_none_or(|n| n.eq_ignore_ascii_case(file));
        (ok_name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

pub fn sha256_hex(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path).map_err(|e| Error::io("read", path, e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| Error::io("read", path, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Checks a downloaded file against the expected hash. A file that doesn't
/// match is deleted (it is our own download, never a user file).
pub fn verify(path: &Path, expected: &str) -> Result<()> {
    let actual = sha256_hex(path)?;
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        let _ = std::fs::remove_file(path);
        Err(Error::msg(format!(
            "the download is damaged (checksum {actual} instead of {expected}); nothing was changed"
        )))
    }
}

/// Downloads the release's exe into `dir` and checks it. Returns the path of
/// the checked exe. `progress` gets (bytes so far, total).
pub fn download(
    release: &Release,
    dir: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<PathBuf> {
    let exe = release
        .asset(EXE_ASSET)
        .ok_or_else(|| Error::msg("the release has no ngplus.exe"))?;
    let sum = release
        .asset(SUM_ASSET)
        .ok_or_else(|| Error::msg("the release has no checksum"))?;
    let agent = agent(Duration::from_secs(15 * 60));

    let text = agent
        .get(&sum.browser_download_url)
        .call()
        .map_err(net_error)?
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()
        .map_err(net_error)?;
    let expected = parse_checksum(&text, EXE_ASSET)
        .ok_or_else(|| Error::msg("the checksum file is not readable"))?;

    crate::error::create_dir_all(dir)?;
    let target = dir.join(format!(
        "ngplus-{}.exe",
        release.tag_name.trim_start_matches('v')
    ));
    let mut response = agent
        .get(&exe.browser_download_url)
        .call()
        .map_err(net_error)?;
    let total = exe.size;
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(MAX_EXE_BYTES)
        .reader();
    let mut file = std::fs::File::create(&target).map_err(|e| Error::io("create", &target, e))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&target);
                return Err(Error::msg(format!("the download stopped: {e}")));
            }
        };
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut file, &buf[..n])
            .map_err(|e| Error::io("write", &target, e))?;
        done += n as u64;
        progress(done, total);
    }
    drop(file);
    verify(&target, &expected)?;
    Ok(target)
}

/// Where downloads go: `%LOCALAPPDATA%\NewGamePlus\updates`.
pub fn download_dir() -> Result<PathBuf> {
    crate::paths::local_data_dir()
        .map(|d| d.join("updates"))
        .map_err(|e| Error::msg(e.to_string()))
}

/// Replaces the running exe with the checked download. The old exe keeps
/// running until the app restarts.
pub fn install(new_exe: &Path) -> Result<()> {
    self_replace::self_replace(new_exe)
        .map_err(|e| Error::msg(format!("couldn't replace ngplus.exe: {e}")))?;
    let _ = std::fs::remove_file(new_exe);
    Ok(())
}

/// Starts the (new) exe with `args`. The caller exits right after.
pub fn restart(args: &[String]) -> Result<()> {
    let exe = std::env::current_exe().map_err(|e| Error::msg(e.to_string()))?;
    std::process::Command::new(exe)
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(|e| Error::msg(format!("couldn't start the new version: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, pre: bool, files: bool) -> Release {
        let assets = if files {
            vec![
                Asset {
                    name: "ngplus.exe".into(),
                    browser_download_url: "https://example.invalid/ngplus.exe".into(),
                    size: 10,
                },
                Asset {
                    name: "ngplus.exe.sha256".into(),
                    browser_download_url: "https://example.invalid/ngplus.exe.sha256".into(),
                    size: 1,
                },
            ]
        } else {
            Vec::new()
        };
        Release {
            tag_name: tag.into(),
            name: None,
            body: Some("notes".into()),
            prerelease: pre,
            draft: false,
            html_url: String::new(),
            assets,
        }
    }

    #[test]
    fn picks_the_newest_installable_release() {
        let current = Version::parse("0.7.0").unwrap();
        let list = [
            release("v0.6.0", true, true),
            release("v0.9.0", true, false),
            release("v0.8.1", true, true),
            release("v0.8.0", true, true),
            release("nonsense", false, true),
        ];
        assert_eq!(pick(&list, &current, true).unwrap().tag_name, "v0.8.1");
        assert_eq!(pick(&list, &current, false), None, "all are pre-releases");
        let mut draft = release("v1.0.0", false, true);
        draft.draft = true;
        assert_eq!(pick(&[draft], &current, true), None);
        assert_eq!(
            pick(&[release("v1.0.0", false, true)], &current, false)
                .unwrap()
                .tag_name,
            "v1.0.0"
        );
        assert_eq!(
            pick(&[release("v0.7.0", false, true)], &current, true),
            None
        );
    }

    #[test]
    fn parses_github_json() {
        let json = r#"[{"tag_name":"v0.8.0","name":"NewGame+ v0.8.0","body":"x","prerelease":true,
            "draft":false,"html_url":"https://example.invalid","assets":[
            {"name":"ngplus.exe","browser_download_url":"https://example.invalid/a","size":5,"extra":1}]}]"#;
        let list: Vec<Release> = serde_json::from_str(json).unwrap();
        assert_eq!(list[0].version(), Some(Version::new(0, 8, 0)));
        assert!(!list[0].installable(), "no checksum file");
    }

    #[test]
    fn daily_check() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-29T12:00:00+00:00").unwrap();
        assert!(due(None, now));
        assert!(due(Some("garbage"), now));
        assert!(!due(Some("2026-11-29T08:00:00+00:00"), now));
        assert!(due(Some("2026-11-28T08:00:00+00:00"), now));
        assert!(
            due(Some("2030-01-01T00:00:00+00:00"), now),
            "clock went back"
        );
    }

    #[test]
    fn checksums() {
        let hash = "a".repeat(64);
        assert_eq!(
            parse_checksum(&format!("{hash}  ngplus.exe"), "ngplus.exe"),
            Some(hash.clone())
        );
        assert_eq!(
            parse_checksum(
                &format!("{}  *NGPLUS.EXE\n", hash.to_uppercase()),
                "ngplus.exe"
            ),
            Some(hash.clone())
        );
        assert_eq!(parse_checksum(&hash, "ngplus.exe"), Some(hash.clone()));
        assert_eq!(
            parse_checksum(&format!("{hash}  other.exe"), "ngplus.exe"),
            None
        );
        assert_eq!(parse_checksum("abc  ngplus.exe", "ngplus.exe"), None);

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.exe");
        std::fs::write(&file, b"abc").unwrap();
        let good = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_hex(&file).unwrap(), good);
        verify(&file, good).unwrap();
        assert!(file.exists());
        assert!(verify(&file, &hash).is_err());
        assert!(!file.exists(), "a bad download is not kept");
    }

    #[test]
    fn version_tags() {
        assert_eq!(version_of("v1.2.3"), Some(Version::new(1, 2, 3)));
        assert_eq!(version_of("1.2.3"), Some(Version::new(1, 2, 3)));
        assert_eq!(version_of("latest"), None);
        assert!(current_version() >= Version::new(0, 7, 0));
    }
}
