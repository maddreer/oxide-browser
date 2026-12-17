//! Updates from the GitHub releases of maddreer/oxide-browser.
//!
//! Oxide asks GitHub for the latest release, compares its version with its own, and (only when the user
//! says so) downloads the release's OxideBrowserSetup.exe, checks it against the SHA-256 fingerprint GitHub
//! publishes for it, and runs it with --update: the installer waits for Oxide to close, installs, and
//! starts Oxide again with the user's tabs.

use std::{io::Read, path::PathBuf, time::Duration};

use serde::Serialize;
use sha2::{Digest, Sha256};

pub const REPO: &str = "maddreer/oxide-browser";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const ASSET: &str = "OxideBrowserSetup.exe";

#[derive(Clone, Debug, Serialize)]
pub struct Release {
    pub version: String,
    /// The release page, for "What's new".
    pub page: String,
    pub notes: String,
    #[serde(skip)]
    pub download: String,
    #[serde(skip)]
    pub size: u64,
    /// SHA-256 of the installer, lowercase hex, as GitHub reports it.
    #[serde(skip)]
    pub sha256: String,
}

#[derive(Clone, Debug, Default)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    /// Downloading, with percent done.
    Downloading(Release, u8),
    /// The installer is about to run.
    Installing,
    Failed(String),
}

/// "1.10.2" → [1, 10, 2]; anything that isn't a number counts as 0.
fn parse(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
}

/// Is `latest` newer than `current`?
pub fn is_newer(latest: &str, current: &str) -> bool {
    let (mut a, mut b) = (parse(latest), parse(current));
    a.resize(3, 0);
    b.resize(3, 0);
    a > b
}

/// Asks GitHub for the latest release. Ok(None): Oxide is up to date (or the release has no installer yet).
pub fn check() -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let json: serde_json::Value = ureq::get(&url)
        .set("User-Agent", &format!("OxideBrowser/{CURRENT}"))
        .set("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(404, _) => "no releases have been published yet".to_string(),
            e => format!("couldn't reach GitHub ({e})"),
        })?
        .into_string()
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or("GitHub sent something unexpected")?;
    let tag = json["tag_name"].as_str().unwrap_or("");
    if tag.is_empty() || !is_newer(tag, CURRENT) || json["draft"].as_bool() == Some(true) || json["prerelease"].as_bool() == Some(true) {
        return Ok(None);
    }
    let Some(asset) = json["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"].as_str() == Some(ASSET))) else {
        return Ok(None); // published without the installer (yet)
    };
    let download = asset["browser_download_url"].as_str().unwrap_or("").to_string();
    if !download.starts_with(&format!("https://github.com/{REPO}/releases/download/")) {
        return Err("the update's download link isn't on Oxide's GitHub page, so it was ignored".into());
    }
    let sha256 = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).unwrap_or("").to_lowercase();
    Ok(Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        page: json["html_url"].as_str().unwrap_or("").to_string(),
        notes: json["body"].as_str().unwrap_or("").chars().take(4000).collect(),
        download,
        size: asset["size"].as_u64().unwrap_or(0),
        sha256,
    }))
}

/// Downloads the release's installer to the temp folder and checks its fingerprint. Calls `progress` with
/// the percent done. Blocking.
pub fn download(release: &Release, progress: impl Fn(u8)) -> Result<PathBuf, String> {
    if release.sha256.len() != 64 {
        return Err("GitHub didn't give a fingerprint for this update, so it can't be checked. Download it from the release page instead.".into());
    }
    let response = ureq::get(&release.download)
        .set("User-Agent", &format!("OxideBrowser/{CURRENT}"))
        .timeout(Duration::from_secs(600))
        .call()
        .map_err(|e| format!("download failed ({e})"))?;
    let mut reader = response.into_reader().take(300 * 1024 * 1024);
    let mut data = Vec::with_capacity(release.size as usize);
    let mut buf = [0u8; 64 * 1024];
    let mut last = 0u8;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("download failed ({e})"))?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if release.size > 0 {
            let pct = ((data.len() as u64 * 100) / release.size).min(100) as u8;
            if pct != last {
                last = pct;
                progress(pct);
            }
        }
    }
    if release.size > 0 && data.len() as u64 != release.size {
        return Err("the download was incomplete. Try again.".into());
    }
    let hash: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if hash != release.sha256 {
        return Err("the downloaded file doesn't match GitHub's fingerprint, so it wasn't run. Try again later.".into());
    }
    let path = std::env::temp_dir().join(format!("OxideBrowserSetup-{}.exe", release.version));
    std::fs::write(&path, &data).map_err(|e| format!("couldn't save the update ({e})"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(is_newer("v1.4.0", "1.3.0"));
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(is_newer("2.0", "1.9.9"));
        assert!(!is_newer("v1.3.0", "1.3.0"));
        assert!(!is_newer("1.2.9", "1.3.0"));
        assert!(!is_newer("garbage", "1.3.0"));
    }
}

#[cfg(test)]
mod live_tests {
    /// Downloads the real latest installer and checks its fingerprint. Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn downloads_and_verifies_latest() {
        let json: serde_json::Value = serde_json::from_str(
            &ureq::get(&format!("https://api.github.com/repos/{}/releases/latest", super::REPO))
                .set("User-Agent", "OxideBrowser-test")
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap();
        let a = &json["assets"][0];
        let mut r = super::Release {
            version: "test".into(),
            page: String::new(),
            notes: String::new(),
            download: a["browser_download_url"].as_str().unwrap().into(),
            size: a["size"].as_u64().unwrap(),
            sha256: a["digest"].as_str().unwrap().trim_start_matches("sha256:").into(),
        };
        let path = super::download(&r, |_| {}).expect("download and fingerprint should pass");
        assert!(path.exists());
        let _ = std::fs::remove_file(path);
        // A wrong fingerprint must be refused.
        r.sha256 = "0".repeat(64);
        assert!(super::download(&r, |_| {}).unwrap_err().contains("fingerprint"));
    }
}
