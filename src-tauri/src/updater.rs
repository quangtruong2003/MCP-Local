//! GitHub Releases update checker and verified Windows installer launcher.
//!
//! Fetches app releases from the repository's GitHub Releases API, ignoring
//! non-app tags (such as immutable `runtime-*` rootfs releases), drafts, and
//! prereleases. Downloads are streamed to `<app_data_dir>/updates`, verified
//! with SHA-256 (when a `.sha256` or `SHA256SUMS.txt` asset is attached) and
//! PE magic bytes before launching the NSIS installer.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

pub const GITHUB_OWNER: &str = "quangtruong2003";
pub const GITHUB_REPO: &str = "MCP-Local";
pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/quangtruong2003/MCP-Local/releases?per_page=20";
pub const RELEASES_PAGE_URL: &str = "https://github.com/quangtruong2003/MCP-Local/releases";

const MAX_INSTALLER_BYTES: u64 = 250 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 64 * 1024;
const MAX_NOTES_CHARS: usize = 4000;
const MAX_REDIRECTS: usize = 5;

const TRUSTED_DOWNLOAD_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_tag: Option<String>,
    pub release_name: Option<String>,
    pub release_notes: Option<String>,
    pub release_url: Option<String>,
    pub published_at: Option<String>,
    pub installer_name: Option<String>,
    pub installer_size: Option<u64>,
    pub has_sha256: bool,
    pub can_install_in_app: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallUpdateResult {
    pub version: String,
    pub release_tag: String,
    pub installer_name: String,
    pub sha256: String,
    pub sha256_verified: bool,
    pub installer_launched: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GitHubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GitHubAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone)]
pub(crate) struct SelectedRelease {
    pub info: UpdateInfo,
    pub installer_url: Option<String>,
    pub sha256_url: Option<String>,
}

#[derive(Debug)]
pub struct UpdaterError {
    pub code: &'static str,
    pub message: String,
}

impl UpdaterError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn to_ipc_string(&self) -> String {
        serde_json::json!({
            "code": self.code,
            "message": self.message,
        })
        .to_string()
    }
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Parses a strict `MAJOR.MINOR.PATCH` version (with optional leading `v`/`V`).
/// Rejects prerelease suffixes and non-app tags like `runtime-*`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let mut parts = stripped.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    // Reject leading/trailing whitespace or signs inside components.
    if !stripped.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_semver(candidate), parse_semver(current)) {
        (Some(c), Some(cur)) => c > cur,
        _ => false,
    }
}

pub fn is_trusted_release_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    TRUSTED_DOWNLOAD_HOSTS.iter().any(|allowed| lower == *allowed)
}

pub fn sanitize_installer_filename(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 200
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return None;
    }
    if !trimmed.to_ascii_lowercase().ends_with(".exe") {
        return None;
    }
    Some(trimmed.to_string())
}

fn truncate_notes(body: Option<&str>) -> Option<String> {
    let raw = body?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.chars().count() <= MAX_NOTES_CHARS {
        return Some(raw.to_string());
    }
    let truncated: String = raw.chars().take(MAX_NOTES_CHARS).collect();
    Some(format!("{truncated}\n…"))
}

fn pick_installer_asset(assets: &[GitHubAsset]) -> Option<&GitHubAsset> {
    let mut candidates: Vec<&GitHubAsset> = assets
        .iter()
        .filter(|a| {
            sanitize_installer_filename(&a.name).is_some()
                && is_trusted_release_url(&a.browser_download_url)
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by_key(|a| {
        let lower = a.name.to_ascii_lowercase();
        let is_setup = lower.contains("setup");
        let is_x64 = lower.contains("x64") || lower.contains("x86_64");
        (!is_setup, !is_x64, lower)
    });
    candidates.into_iter().next()
}

fn pick_sha256_asset<'a>(
    assets: &'a [GitHubAsset],
    installer_name: &str,
) -> Option<&'a GitHubAsset> {
    let expected_exact = format!("{}.sha256", installer_name.to_ascii_lowercase());
    assets
        .iter()
        .find(|a| {
            a.name.to_ascii_lowercase() == expected_exact
                && is_trusted_release_url(&a.browser_download_url)
        })
        .or_else(|| {
            assets.iter().find(|a| {
                let lower = a.name.to_ascii_lowercase();
                (lower == "sha256sums.txt" || lower == "sha256sums" || lower.ends_with(".sha256"))
                    && is_trusted_release_url(&a.browser_download_url)
            })
        })
}

/// Parses a 64-character lowercase hex SHA-256 digest from a `.sha256` file or
/// multi-line `SHA256SUMS.txt` (handling filenames with spaces and GitHub's
/// space-to-dot asset normalization).
pub fn parse_expected_sha256(content: &str, installer_name: &str) -> Option<String> {
    let normalize_name = |name: &str| {
        name.trim()
            .trim_start_matches('*')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(name)
            .to_ascii_lowercase()
            .replace(' ', ".")
    };
    let target = normalize_name(installer_name);
    let mut single_line_hash: Option<String> = None;
    let mut valid_line_count = 0usize;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (hash, rest) = match line.split_once(char::is_whitespace) {
            Some((h, r)) => (h, Some(r.trim())),
            None => (line, None),
        };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let normalized = hash.to_ascii_lowercase();
        valid_line_count += 1;

        if let Some(file_part) = rest.filter(|s| !s.is_empty()) {
            if normalize_name(file_part) == target {
                return Some(normalized);
            }
        } else if single_line_hash.is_none() {
            single_line_hash = Some(normalized);
        }
    }

    if valid_line_count == 1 {
        single_line_hash
    } else {
        None
    }
}

pub(crate) fn select_latest_release(
    releases: &[GitHubRelease],
    current: &str,
) -> SelectedRelease {
    let mut best: Option<((u64, u64, u64), &GitHubRelease)> = None;
    for release in releases {
        if release.draft || release.prerelease {
            continue;
        }
        let Some(ver) = parse_semver(&release.tag_name) else {
            continue;
        };
        if best.as_ref().is_none_or(|(best_ver, _)| ver > *best_ver) {
            best = Some((ver, release));
        }
    }

    let Some(((major, minor, patch), release)) = best else {
        return SelectedRelease {
            info: UpdateInfo {
                current_version: current.to_string(),
                latest_version: None,
                update_available: false,
                release_tag: None,
                release_name: None,
                release_notes: None,
                release_url: Some(RELEASES_PAGE_URL.to_string()),
                published_at: None,
                installer_name: None,
                installer_size: None,
                has_sha256: false,
                can_install_in_app: false,
            },
            installer_url: None,
            sha256_url: None,
        };
    };

    let latest_version = format!("{major}.{minor}.{patch}");
    let update_available = is_newer(&latest_version, current);
    let installer = pick_installer_asset(&release.assets);
    let sha256 = installer.and_then(|inst| pick_sha256_asset(&release.assets, &inst.name));
    let release_url = release
        .html_url
        .as_deref()
        .filter(|u| is_trusted_release_url(u))
        .map(str::to_owned)
        .or_else(|| Some(RELEASES_PAGE_URL.to_string()));

    SelectedRelease {
        info: UpdateInfo {
            current_version: current.to_string(),
            latest_version: Some(latest_version),
            update_available,
            release_tag: Some(release.tag_name.clone()),
            release_name: release
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| Some(release.tag_name.clone())),
            release_notes: truncate_notes(release.body.as_deref()),
            release_url,
            published_at: release.published_at.clone(),
            installer_name: installer.map(|a| a.name.clone()),
            installer_size: installer.and_then(|a| a.size),
            has_sha256: sha256.is_some(),
            can_install_in_app: cfg!(windows) && update_available && installer.is_some(),
        },
        installer_url: installer.map(|a| a.browser_download_url.clone()),
        sha256_url: sha256.map(|a| a.browser_download_url.clone()),
    }
}

fn build_client(timeout: Duration) -> Result<reqwest::Client, UpdaterError> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("too many redirects while fetching update");
        }
        if is_trusted_release_url(attempt.url().as_str()) {
            attempt.follow()
        } else {
            attempt.error("blocked redirect to untrusted update host")
        }
    });

    reqwest::Client::builder()
        .user_agent(format!(
            "Local-Workspace-MCP-Manager/{}",
            current_version()
        ))
        .timeout(timeout)
        .redirect(policy)
        .build()
        .map_err(|e| UpdaterError::new("HTTP_CLIENT_ERROR", format!("Failed to initialize updater HTTP client: {e}")))
}

async fn fetch_releases_from(client: &reqwest::Client, api_url: &str) -> Result<Vec<GitHubRelease>, UpdaterError> {
    let response = client
        .get(api_url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|e| {
            UpdaterError::new(
                "UPDATE_CHECK_FAILED",
                format!("Could not reach GitHub Releases: {e}"),
            )
        })?;

    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::TOO_MANY_REQUESTS
    {
        return Err(UpdaterError::new(
            "RATE_LIMITED",
            "GitHub API rate limit reached while checking for updates. Try again in a few minutes or open the Releases page.",
        ));
    }
    if !status.is_success() {
        return Err(UpdaterError::new(
            "UPDATE_CHECK_FAILED",
            format!("GitHub Releases returned HTTP {}.", status.as_u16()),
        ));
    }

    let bytes = response.bytes().await.map_err(|e| {
        UpdaterError::new(
            "UPDATE_CHECK_FAILED",
            format!("Failed reading GitHub Releases response: {e}"),
        )
    })?;

    serde_json::from_slice::<Vec<GitHubRelease>>(&bytes).map_err(|e| {
        UpdaterError::new(
            "UPDATE_CHECK_FAILED",
            format!("Failed parsing GitHub Releases metadata: {e}"),
        )
    })
}

pub async fn check_for_update() -> Result<UpdateInfo, UpdaterError> {
    let client = build_client(Duration::from_secs(15))?;
    let releases = fetch_releases_from(&client, RELEASES_API_URL).await?;
    Ok(select_latest_release(&releases, current_version()).info)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Downloads an installer into `updates_dir`, validates PE header + optional
/// SHA-256 checksum, and returns `(final_path, computed_sha256, sha256_verified)`.
pub(crate) async fn download_and_verify_installer<F>(
    client: &reqwest::Client,
    installer_url: &str,
    installer_name: &str,
    sha256_url: Option<&str>,
    updates_dir: &Path,
    mut on_progress: F,
) -> Result<(PathBuf, String, bool), UpdaterError>
where
    F: FnMut(UpdateProgress),
{
    let safe_name = sanitize_installer_filename(installer_name).ok_or_else(|| {
        UpdaterError::new(
            "INVALID_INSTALLER",
            "Release installer filename is not a valid Windows .exe asset.",
        )
    })?;

    std::fs::create_dir_all(updates_dir).map_err(|e| {
        UpdaterError::new(
            "IO_ERROR",
            format!("Could not prepare updates directory: {e}"),
        )
    })?;

    let expected_sha256 = if let Some(hash_url) = sha256_url {
        let resp = client.get(hash_url).send().await.map_err(|e| {
            UpdaterError::new(
                "CHECKSUM_FETCH_FAILED",
                format!("Could not download release checksum file: {e}"),
            )
        })?;
        if !resp.status().is_success() {
            return Err(UpdaterError::new(
                "CHECKSUM_FETCH_FAILED",
                format!(
                    "Release checksum download failed with HTTP {}.",
                    resp.status().as_u16()
                ),
            ));
        }
        let raw = resp.bytes().await.map_err(|e| {
            UpdaterError::new(
                "CHECKSUM_FETCH_FAILED",
                format!("Could not read release checksum file: {e}"),
            )
        })?;
        if raw.len() > MAX_CHECKSUM_BYTES {
            return Err(UpdaterError::new(
                "CHECKSUM_INVALID",
                "Release checksum file exceeded maximum allowed size.",
            ));
        }
        let text = String::from_utf8_lossy(&raw);
        let parsed = parse_expected_sha256(&text, &safe_name).ok_or_else(|| {
            UpdaterError::new(
                "CHECKSUM_INVALID",
                format!("Release checksum file did not contain a valid SHA-256 for {safe_name}."),
            )
        })?;
        Some(parsed)
    } else {
        None
    };

    let part_path = updates_dir.join(format!("{safe_name}.part"));
    let final_path = updates_dir.join(&safe_name);
    let _ = std::fs::remove_file(&part_path);

    let mut response = client.get(installer_url).send().await.map_err(|e| {
        UpdaterError::new(
            "DOWNLOAD_FAILED",
            format!("Could not download release installer: {e}"),
        )
    })?;
    if !response.status().is_success() {
        return Err(UpdaterError::new(
            "DOWNLOAD_FAILED",
            format!(
                "Release installer download failed with HTTP {}.",
                response.status().as_u16()
            ),
        ));
    }

    let total_bytes = response.content_length();
    if let Some(total) = total_bytes {
        if total > MAX_INSTALLER_BYTES {
            return Err(UpdaterError::new(
                "INSTALLER_TOO_LARGE",
                "Release installer exceeds the 250 MiB safety limit.",
            ));
        }
    }

    on_progress(UpdateProgress {
        stage: "downloading".into(),
        downloaded_bytes: 0,
        total_bytes,
    });

    let mut file = tokio::fs::File::create(&part_path).await.map_err(|e| {
        UpdaterError::new(
            "IO_ERROR",
            format!("Could not create temporary installer file: {e}"),
        )
    })?;

    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut header_magic = Vec::with_capacity(2);
    let mut last_emit = Instant::now();

    let download_result: Result<(), UpdaterError> = async {
        while let Some(chunk) = response.chunk().await.map_err(|e| {
            UpdaterError::new("DOWNLOAD_FAILED", format!("Download interrupted: {e}"))
        })? {
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_INSTALLER_BYTES {
                return Err(UpdaterError::new(
                    "INSTALLER_TOO_LARGE",
                    "Release installer exceeded the 250 MiB safety limit during download.",
                ));
            }
            if header_magic.len() < 2 {
                let need = 2 - header_magic.len();
                header_magic.extend_from_slice(&chunk[..chunk.len().min(need)]);
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await.map_err(|e| {
                UpdaterError::new("IO_ERROR", format!("Failed writing installer file: {e}"))
            })?;
            if last_emit.elapsed() >= Duration::from_millis(120) {
                last_emit = Instant::now();
                on_progress(UpdateProgress {
                    stage: "downloading".into(),
                    downloaded_bytes: downloaded,
                    total_bytes,
                });
            }
        }
        file.flush().await.map_err(|e| {
            UpdaterError::new("IO_ERROR", format!("Failed flushing installer file: {e}"))
        })?;
        Ok(())
    }
    .await;

    drop(file);

    if let Err(err) = download_result {
        let _ = std::fs::remove_file(&part_path);
        return Err(err);
    }

    on_progress(UpdateProgress {
        stage: "verifying".into(),
        downloaded_bytes: downloaded,
        total_bytes: total_bytes.or(Some(downloaded)),
    });

    if header_magic.as_slice() != b"MZ" {
        let _ = std::fs::remove_file(&part_path);
        return Err(UpdaterError::new(
            "INVALID_INSTALLER",
            "Downloaded file is not a valid Windows installer executable.",
        ));
    }

    let computed_sha256 = hex_encode(&hasher.finalize());
    let sha256_verified = if let Some(expected) = expected_sha256 {
        if computed_sha256 != expected {
            let _ = std::fs::remove_file(&part_path);
            return Err(UpdaterError::new(
                "SHA256_MISMATCH",
                "Downloaded installer failed SHA-256 verification and was discarded.",
            ));
        }
        true
    } else {
        false
    };

    let _ = std::fs::remove_file(&final_path);
    std::fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = std::fs::remove_file(&part_path);
        UpdaterError::new(
            "IO_ERROR",
            format!("Could not finalize downloaded installer: {e}"),
        )
    })?;

    Ok((final_path, computed_sha256, sha256_verified))
}

#[cfg(windows)]
fn spawn_detached_installer(installer_path: &Path) -> Result<(), UpdaterError> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    std::process::Command::new(installer_path)
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            UpdaterError::new(
                "LAUNCH_FAILED",
                format!("Downloaded installer could not be launched: {e}"),
            )
        })
}

#[cfg(not(windows))]
fn spawn_detached_installer(_installer_path: &Path) -> Result<(), UpdaterError> {
    Err(UpdaterError::new(
        "UNSUPPORTED_PLATFORM",
        "In-app NSIS installation is only supported on Windows. Open the GitHub Release page instead.",
    ))
}

/// Re-fetches the authoritative GitHub Release, downloads & verifies the
/// installer, launches it detached, and schedules a clean app exit so NSIS can
/// replace the running binary.
pub async fn download_and_install_update<F>(
    expected_tag: Option<String>,
    updates_dir: &Path,
    mut on_progress: F,
) -> Result<InstallUpdateResult, UpdaterError>
where
    F: FnMut(UpdateProgress),
{
    if !cfg!(windows) {
        return Err(UpdaterError::new(
            "UNSUPPORTED_PLATFORM",
            "In-app installer updates are only supported on Windows.",
        ));
    }

    on_progress(UpdateProgress {
        stage: "checking".into(),
        downloaded_bytes: 0,
        total_bytes: None,
    });

    let api_client = build_client(Duration::from_secs(15))?;
    let releases = fetch_releases_from(&api_client, RELEASES_API_URL).await?;
    let selected = select_latest_release(&releases, current_version());

    if !selected.info.update_available {
        return Err(UpdaterError::new(
            "NO_UPDATE_AVAILABLE",
            format!("Version {} is already up to date.", selected.info.current_version),
        ));
    }

    let release_tag = selected.info.release_tag.clone().ok_or_else(|| {
        UpdaterError::new("NO_UPDATE_AVAILABLE", "No newer release tag found.")
    })?;
    if let Some(requested) = expected_tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if requested != release_tag {
            return Err(UpdaterError::new(
                "RELEASE_CHANGED",
                format!(
                    "Latest release changed from {requested} to {release_tag}. Check for updates again."
                ),
            ));
        }
    }

    let installer_url = selected.installer_url.as_deref().ok_or_else(|| {
        UpdaterError::new(
            "NO_INSTALLER_ASSET",
            "The latest GitHub Release does not include a Windows .exe installer asset. Open the release page instead.",
        )
    })?;
    let installer_name = selected.info.installer_name.as_deref().ok_or_else(|| {
        UpdaterError::new(
            "NO_INSTALLER_ASSET",
            "The latest GitHub Release does not include a Windows .exe installer asset.",
        )
    })?;
    if !is_trusted_release_url(installer_url) {
        return Err(UpdaterError::new(
            "UNTRUSTED_URL",
            "Refused to download update from an untrusted host.",
        ));
    }

    let download_client = build_client(Duration::from_secs(300))?;
    let (final_path, sha256, sha256_verified) = download_and_verify_installer(
        &download_client,
        installer_url,
        installer_name,
        selected.sha256_url.as_deref(),
        updates_dir,
        &mut on_progress,
    )
    .await?;

    on_progress(UpdateProgress {
        stage: "launching".into(),
        downloaded_bytes: selected.info.installer_size.unwrap_or(0),
        total_bytes: selected.info.installer_size,
    });

    spawn_detached_installer(&final_path)?;

    on_progress(UpdateProgress {
        stage: "done".into(),
        downloaded_bytes: selected.info.installer_size.unwrap_or(0),
        total_bytes: selected.info.installer_size,
    });

    Ok(InstallUpdateResult {
        version: selected
            .info
            .latest_version
            .unwrap_or_else(|| release_tag.clone()),
        release_tag,
        installer_name: installer_name.to_string(),
        sha256,
        sha256_verified,
        installer_launched: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Router};

    #[test]
    fn parse_semver_accepts_app_versions_and_rejects_runtime_and_prerelease_tags() {
        assert_eq!(parse_semver("v0.2.3"), Some((0, 2, 3)));
        assert_eq!(parse_semver("0.10.1"), Some((0, 10, 1)));
        assert_eq!(parse_semver("V1.2.0"), Some((1, 2, 0)));
        assert_eq!(parse_semver("runtime-lwsl-ubuntu-noble-minbase-v1"), None);
        assert_eq!(parse_semver("v0.3.0-rc.1"), None);
        assert_eq!(parse_semver("v1.2"), None);
        assert_eq!(parse_semver(""), None);
    }

    #[test]
    fn is_newer_compares_numeric_semver_components() {
        assert!(is_newer("0.10.0", "0.2.2"));
        assert!(is_newer("v0.2.3", "0.2.2"));
        assert!(!is_newer("0.2.2", "0.2.2"));
        assert!(!is_newer("0.2.1", "0.2.2"));
        assert!(!is_newer("runtime-v9", "0.2.2"));
    }

    #[test]
    fn trusted_release_url_enforces_https_and_github_hosts() {
        assert!(is_trusted_release_url(
            "https://github.com/quangtruong2003/MCP-Local/releases/download/v0.2.3/app_setup.exe"
        ));
        assert!(is_trusted_release_url(
            "https://objects.githubusercontent.com/github-production-release-asset/foo"
        ));
        assert!(!is_trusted_release_url(
            "http://github.com/quangtruong2003/MCP-Local/releases/download/v0.2.3/app.exe"
        ));
        assert!(!is_trusted_release_url("https://evilgithub.com/app.exe"));
        assert!(!is_trusted_release_url("https://example.com/app.exe"));
        assert!(!is_trusted_release_url("file:///C:/setup.exe"));
    }

    #[test]
    fn sanitize_installer_filename_rejects_traversal_and_non_exe() {
        assert_eq!(
            sanitize_installer_filename("Local Workspace MCP Manager_0.2.3_x64-setup.exe"),
            Some("Local Workspace MCP Manager_0.2.3_x64-setup.exe".into())
        );
        assert_eq!(sanitize_installer_filename("../evil.exe"), None);
        assert_eq!(sanitize_installer_filename("dir/app.exe"), None);
        assert_eq!(sanitize_installer_filename("dir\\app.exe"), None);
        assert_eq!(sanitize_installer_filename("app.msi"), None);
        assert_eq!(sanitize_installer_filename(""), None);
    }

    #[test]
    fn parse_expected_sha256_handles_single_and_multi_line_checksums() {
        let hash_a = "a".repeat(64);
        let hash_b = "b".repeat(64);
        assert_eq!(
            parse_expected_sha256(&format!("{hash_a}\n"), "App_0.3.0_x64-setup.exe"),
            Some(hash_a.clone())
        );
        assert_eq!(
            parse_expected_sha256(
                &format!("{hash_a}  other.zip\n{hash_b} *dist/App_0.3.0_x64-setup.exe\n"),
                "App_0.3.0_x64-setup.exe"
            ),
            Some(hash_b)
        );
        assert_eq!(
            parse_expected_sha256(
                &format!("{hash_a}  Local Workspace MCP Manager_0.2.2_x64-setup.exe\n"),
                "Local.Workspace.MCP.Manager_0.2.2_x64-setup.exe"
            ),
            Some(hash_a.clone())
        );
        assert_eq!(
            parse_expected_sha256("not-a-hash  App_0.3.0_x64-setup.exe", "App_0.3.0_x64-setup.exe"),
            None
        );
    }

    #[test]
    fn select_latest_release_ignores_runtime_drafts_prereleases_and_picks_highest_semver() {
        let releases = vec![
            GitHubRelease {
                tag_name: "runtime-lwsl-ubuntu-noble-minbase-v1".into(),
                name: Some("Lightpanda rootfs".into()),
                body: None,
                html_url: Some("https://github.com/quangtruong2003/MCP-Local/releases/tag/runtime-lwsl-ubuntu-noble-minbase-v1".into()),
                published_at: None,
                draft: false,
                prerelease: false,
                assets: vec![],
            },
            GitHubRelease {
                tag_name: "v0.4.0".into(),
                name: Some("Draft 0.4.0".into()),
                body: None,
                html_url: None,
                published_at: None,
                draft: true,
                prerelease: false,
                assets: vec![],
            },
            GitHubRelease {
                tag_name: "v0.3.1".into(),
                name: Some("Release 0.3.1".into()),
                body: Some("Bug fixes and updater.".into()),
                html_url: Some("https://github.com/quangtruong2003/MCP-Local/releases/tag/v0.3.1".into()),
                published_at: Some("2026-12-08T10:00:00Z".into()),
                draft: false,
                prerelease: false,
                assets: vec![
                    GitHubAsset {
                        name: "Local Workspace MCP Manager_0.3.1_x64-setup.exe".into(),
                        browser_download_url: "https://github.com/quangtruong2003/MCP-Local/releases/download/v0.3.1/Local.Workspace.MCP.Manager_0.3.1_x64-setup.exe".into(),
                        size: Some(12_345_678),
                    },
                    GitHubAsset {
                        name: "Local Workspace MCP Manager_0.3.1_x64-setup.exe.sha256".into(),
                        browser_download_url: "https://github.com/quangtruong2003/MCP-Local/releases/download/v0.3.1/Local.Workspace.MCP.Manager_0.3.1_x64-setup.exe.sha256".into(),
                        size: Some(120),
                    },
                ],
            },
            GitHubRelease {
                tag_name: "v0.2.9".into(),
                name: Some("Older".into()),
                body: None,
                html_url: None,
                published_at: None,
                draft: false,
                prerelease: false,
                assets: vec![],
            },
        ];

        let selected = select_latest_release(&releases, "0.2.2");
        assert!(selected.info.update_available);
        assert_eq!(selected.info.latest_version.as_deref(), Some("0.3.1"));
        assert_eq!(selected.info.release_tag.as_deref(), Some("v0.3.1"));
        assert!(selected.info.has_sha256);
        assert_eq!(selected.info.can_install_in_app, cfg!(windows));
        assert!(selected.installer_url.is_some());
        assert!(selected.sha256_url.is_some());
    }

    #[test]
    fn select_latest_release_handles_only_runtime_releases_gracefully() {
        let releases = vec![GitHubRelease {
            tag_name: "runtime-lwsl-ubuntu-noble-minbase-v1".into(),
            name: Some("Rootfs".into()),
            body: None,
            html_url: None,
            published_at: None,
            draft: false,
            prerelease: false,
            assets: vec![],
        }];
        let selected = select_latest_release(&releases, "0.2.2");
        assert!(!selected.info.update_available);
        assert_eq!(selected.info.latest_version, None);
        assert!(!selected.info.can_install_in_app);
    }

    #[tokio::test]
    async fn download_and_verify_installer_verifies_sha256_and_discards_mismatch() {
        let pe_payload = b"MZ\x90\x00fake-nsis-installer-payload".to_vec();
        let good_sha = hex_encode(&Sha256::digest(&pe_payload));
        let bad_sha = "0".repeat(64);
        let name = "TestApp_0.3.0_x64-setup.exe";

        let payload_good = pe_payload.clone();
        let sha_good_body = format!("{good_sha}  {name}\n");
        let sha_bad_body = format!("{bad_sha}  {name}\n");

        let app = Router::new()
            .route(
                "/good.exe",
                get(move || {
                    let body = payload_good.clone();
                    async move { body }
                }),
            )
            .route(
                "/bad-magic.exe",
                get(|| async { b"<html>not an exe</html>".to_vec() }),
            )
            .route(
                "/good.sha256",
                get(move || {
                    let body = sha_good_body.clone();
                    async move { body }
                }),
            )
            .route(
                "/bad.sha256",
                get(move || {
                    let body = sha_bad_body.clone();
                    async move { body }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::tempdir().unwrap();
        let client = reqwest::Client::new();
        let mut stages = Vec::new();

        // Valid PE + valid SHA-256 succeeds.
        let (path, sha, verified) = download_and_verify_installer(
            &client,
            &format!("http://{addr}/good.exe"),
            name,
            Some(&format!("http://{addr}/good.sha256")),
            dir.path(),
            |p| stages.push(p.stage),
        )
        .await
        .unwrap();
        assert!(path.is_file());
        assert_eq!(sha, good_sha);
        assert!(verified);
        assert!(stages.contains(&"downloading".to_string()));
        assert!(stages.contains(&"verifying".to_string()));

        // Mismatched SHA-256 fails closed and cleans up `.part`.
        let err = download_and_verify_installer(
            &client,
            &format!("http://{addr}/good.exe"),
            "Mismatch_0.3.0_x64-setup.exe",
            Some(&format!("http://{addr}/bad.sha256")),
            dir.path(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "CHECKSUM_INVALID");

        let err_mismatch = download_and_verify_installer(
            &client,
            &format!("http://{addr}/good.exe"),
            name,
            Some(&format!("http://{addr}/bad.sha256")),
            dir.path(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err_mismatch.code, "SHA256_MISMATCH");
        assert!(!dir.path().join(format!("{name}.part")).exists());

        // Non-PE payload fails closed even without a checksum file.
        let err_magic = download_and_verify_installer(
            &client,
            &format!("http://{addr}/bad-magic.exe"),
            "BadMagic_0.3.0_x64-setup.exe",
            None,
            dir.path(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err_magic.code, "INVALID_INSTALLER");
        assert!(!dir.path().join("BadMagic_0.3.0_x64-setup.exe.part").exists());
    }
}
