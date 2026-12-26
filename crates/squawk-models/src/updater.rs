//! Opt-in manual update checker for GitHub Releases and the `nightly` channel.
//!
//! Privacy invariants:
//! - No background check; only called when the user explicitly clicks "Check for updates".
//! - No telemetry; no repository/user data is sent beyond the public GitHub API URL.
//! - `ureq` lives only in `squawk-models`; hard offline mode short-circuits here.
//! - We only report the new version, URL and checksum; downloading/installing
//!   remains an explicit user action.

use std::io::Read;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Hosts allowed for the opt-in update check.
pub const UPDATE_HOSTS: &[&str] = &["api.github.com", "github.com"];

/// Update channel selected by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    /// Latest stable `v*` GitHub Release.
    Stable,
    /// The `nightly` pre-release.
    Nightly,
}

/// A release asset offered for download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    /// Asset filename.
    pub name: String,
    /// Browser download URL.
    pub url: String,
    /// Size in bytes, if reported by GitHub.
    pub size: u64,
}

/// Information about an available release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    /// Git tag (e.g. `v0.2.0` or `nightly`).
    pub tag: String,
    /// Human-readable release name.
    pub name: String,
    /// Release page URL.
    pub url: String,
    /// Whether this is a pre-release.
    pub prerelease: bool,
    /// Published timestamp, if reported.
    pub published_at: Option<String>,
    /// Downloadable assets.
    pub assets: Vec<ReleaseAsset>,
}

/// Check GitHub Releases for a newer version on `channel`.
///
/// Returns `None` when no matching release exists (or, for `Stable`, when the
/// latest stable release matches `current_version`).
pub fn check_latest_release(
    repo: &str,
    channel: UpdateChannel,
    current_version: &str,
    offline_mode: bool,
) -> Result<Option<ReleaseInfo>> {
    if offline_mode {
        return Err(Error::Offline);
    }
    validate_repo(repo)?;
    let url = match channel {
        UpdateChannel::Stable => format!("https://api.github.com/repos/{repo}/releases/latest"),
        UpdateChannel::Nightly => {
            format!("https://api.github.com/repos/{repo}/releases/tags/nightly")
        }
    };
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .build(),
    );
    let mut response = agent
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "squawk-updater")
        .call()
        .map_err(|e| Error::Model(format!("update check failed: {e}")))?;
    if response.status().as_u16() == 404 {
        return Ok(None);
    }
    if response.status().as_u16() != 200 {
        return Err(Error::Model(format!(
            "update check returned HTTP {}",
            response.status().as_u16()
        )));
    }
    let mut body = String::new();
    response.body_mut().as_reader().read_to_string(&mut body)?;
    let release = parse_release(&body)?;
    let current = current_version.trim_start_matches('v');
    let tag = release.tag.trim_start_matches('v');
    let same = match channel {
        UpdateChannel::Nightly => tag == "nightly" && current == "nightly",
        UpdateChannel::Stable => tag == current,
    };
    Ok((!same).then_some(release))
}

/// Reject anything that is not an `owner/repo` GitHub path.
fn validate_repo(repo: &str) -> Result<()> {
    let mut parts = repo.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Error::Model(
            "invalid GitHub repository (expected owner/repo)".into(),
        ));
    };
    if owner.is_empty()
        || name.is_empty()
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
    {
        return Err(Error::Model("invalid GitHub repository".into()));
    }
    Ok(())
}

/// Parse a GitHub release JSON response.
pub fn parse_release(body: &str) -> Result<ReleaseInfo> {
    #[derive(Deserialize)]
    struct RawAsset {
        name: String,
        browser_download_url: String,
        #[serde(default)]
        size: u64,
    }
    #[derive(Deserialize)]
    struct RawRelease {
        tag_name: String,
        #[serde(default)]
        name: String,
        html_url: String,
        #[serde(default)]
        prerelease: bool,
        #[serde(default)]
        published_at: Option<String>,
        #[serde(default)]
        assets: Vec<RawAsset>,
    }
    let raw: RawRelease = serde_json::from_str(body)
        .map_err(|e| Error::Model(format!("invalid release JSON: {e}")))?;
    Ok(ReleaseInfo {
        tag: raw.tag_name,
        name: raw.name,
        url: raw.html_url,
        prerelease: raw.prerelease,
        published_at: raw.published_at,
        assets: raw
            .assets
            .into_iter()
            .map(|a| ReleaseAsset {
                name: a.name,
                url: a.browser_download_url,
                size: a.size,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_release_and_rejects_invalid_repo() {
        let json = r#"{
          "tag_name": "v0.2.0", "name": "Squawk 0.2.0",
          "html_url": "https://github.com/HuntedRaven7/Squawk/releases/tag/v0.2.0",
          "prerelease": false, "assets": [{"name": "Squawk-x86_64.AppImage",
          "browser_download_url": "https://github.com/HuntedRaven7/Squawk/releases/download/v0.2.0/Squawk-x86_64.AppImage",
          "size": 1234}]
        }"#;
        let info = parse_release(json).unwrap();
        assert_eq!(info.tag, "v0.2.0");
        assert_eq!(info.assets.len(), 1);
        assert!(validate_repo("HuntedRaven7/Squawk").is_ok());
        assert!(validate_repo("../evil").is_err());
    }

    #[test]
    fn offline_mode_blocks_update_check() {
        assert!(matches!(
            check_latest_release("HuntedRaven7/Squawk", UpdateChannel::Stable, "0.1.0", true),
            Err(Error::Offline)
        ));
    }
}
