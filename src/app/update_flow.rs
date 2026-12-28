//! Update check, background resumable download, signature verification, and cache
//! lifecycle orchestration.
//!
//! Network I/O, SHA-256 and Ed25519 verification run on the shared bounded I/O lane.
//! The UI receives `UpdateEvent` messages through `update_tx` and decides whether a stale
//! result still belongs to the active job.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::app::config::UpdateChannel;
use crate::app::workers::TaskScheduler;
use crate::updater;
use crate::updater::manifest::{is_newer_version, UpdateManifest};
use crate::updater::notes::{
    self, parse_single_version_markdown, parse_split_release_notes_json, VersionNotes,
};
use crate::updater::signature::{self, SignatureOutcome};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateJob {
    Check,
    BackgroundDownload,
    Install,
}

#[derive(Clone, Debug)]
pub struct VerifiedUpdateInfo {
    pub manifest: UpdateManifest,
    pub releases: Vec<VersionNotes>,
    pub notes_signature_ok: bool,
    pub cached_installer: Option<PathBuf>,
    pub installer_signature_verified: bool,
}

#[derive(Debug)]
pub struct CheckOutcome {
    pub result: Result<UpdateManifest, String>,
    pub used_fallback: bool,
    pub releases: Vec<VersionNotes>,
    pub notes_signature_ok: bool,
    pub cached_installer: Option<PathBuf>,
    pub installer_signature_verified: bool,
}

pub enum UpdateEvent {
    CheckDone {
        silent: bool,
        channel: UpdateChannel,
        outcome: Box<CheckOutcome>,
    },
    Progress {
        pct: u32,
        text: String,
        background: bool,
    },
    CachedReady {
        version: String,
        installer_path: PathBuf,
        signature_verified: bool,
    },
    ReadyToInstall {
        installer_path: PathBuf,
        signature_verified: bool,
    },
    Failed {
        message: String,
        background: bool,
    },
}

/// Builds the ordered list of manifest sources to try for the stable channel. Kept for
/// backwards compatibility with existing callers and tests.
#[allow(dead_code)]
pub fn candidate_manifest_urls(configured_url: &str) -> Vec<String> {
    let primary = updater::normalize_manifest_url(configured_url);
    if primary == updater::DEFAULT_MANIFEST_URL {
        vec![primary]
    } else {
        vec![primary, updater::DEFAULT_MANIFEST_URL.to_string()]
    }
}

/// Builds ordered manifest URLs for `channel`:
/// - Custom HTTPS URL (when non-official) is tried first, then falls back to official GitHub
///   channel feeds (`-v2.json` → `.json`).
/// - Official GitHub mode tries `-v2.json` first and falls back to `.json`.
pub fn candidate_manifest_urls_for_channel(
    configured_url: &str,
    channel: UpdateChannel,
) -> Vec<String> {
    let normalized = updater::normalize_manifest_url(configured_url);
    let mut urls = Vec::new();
    if !updater::is_official_manifest_url(&normalized) {
        urls.push(normalized);
    }
    for official in updater::official_manifest_urls(channel) {
        if !urls.contains(&official) {
            urls.push(official);
        }
    }
    urls
}

/// Fetches, parses and validates manifests in order, falling back to the official source
/// when a custom source fails. Kept generic so the fallback path is unit-testable without
/// touching the network.
#[allow(dead_code)]
pub fn check_manifest_from_urls<F>(urls: &[String], current_build: u32, fetch: F) -> CheckOutcome
where
    F: FnMut(&str) -> Result<String, String>,
{
    check_manifest_for_channel(urls, current_build, UpdateChannel::Stable, false, fetch)
}

pub fn check_manifest_for_channel<F>(
    urls: &[String],
    current_build: u32,
    channel: UpdateChannel,
    has_custom_primary: bool,
    mut fetch: F,
) -> CheckOutcome
where
    F: FnMut(&str) -> Result<String, String>,
{
    let mut primary_error = None;
    let mut last_error = None;

    for (index, url) in urls.iter().enumerate() {
        let attempt = fetch(url)
            .and_then(|raw| UpdateManifest::parse_json(&raw))
            .and_then(|manifest| {
                manifest.validate_for_channel(current_build, channel)?;
                Ok(manifest)
            });
        match attempt {
            Ok(manifest) => {
                return CheckOutcome {
                    result: Ok(manifest),
                    used_fallback: has_custom_primary && index > 0,
                    releases: Vec::new(),
                    notes_signature_ok: false,
                    cached_installer: None,
                    installer_signature_verified: false,
                };
            }
            Err(err) => {
                if index == 0 {
                    primary_error = Some(err.clone());
                }
                last_error = Some(err);
            }
        }
    }

    if has_custom_primary || urls.len() > 1 {
        if has_custom_primary {
            if let Some(primary) = primary_error {
                let fallback = last_error.unwrap_or_else(|| "官方更新源不可用".to_string());
                return CheckOutcome {
                    result: Err(format!("自定义更新源：{primary}；官方更新源：{fallback}")),
                    used_fallback: true,
                    releases: Vec::new(),
                    notes_signature_ok: false,
                    cached_installer: None,
                    installer_signature_verified: false,
                };
            }
        } else if urls.len() > 1 && !updater::is_official_manifest_url(&urls[0]) {
            if let Some(primary) = primary_error {
                let fallback = last_error.unwrap_or_else(|| "官方更新源不可用".to_string());
                return CheckOutcome {
                    result: Err(format!("自定义更新源：{primary}；官方更新源：{fallback}")),
                    used_fallback: true,
                    releases: Vec::new(),
                    notes_signature_ok: false,
                    cached_installer: None,
                    installer_signature_verified: false,
                };
            }
        }
    }

    CheckOutcome {
        result: Err(last_error.unwrap_or_else(|| "没有可用的更新源".to_string())),
        used_fallback: false,
        releases: Vec::new(),
        notes_signature_ok: false,
        cached_installer: None,
        installer_signature_verified: false,
    }
}

pub fn cached_installer_path(version: &str) -> PathBuf {
    let clean = version.trim().trim_start_matches(['v', 'V']);
    updater::update_cache_dir().join(format!("GlassViewSetup-{clean}-x64.exe"))
}

pub fn download_fingerprint(manifest: &UpdateManifest, channel: UpdateChannel) -> String {
    format!(
        "x64|{}|{}|{}|{}",
        channel.as_str(),
        manifest.version,
        manifest.sha256,
        manifest.signature.as_deref().unwrap_or("")
    )
}

/// Verifies an already-downloaded installer on disk (size + BCrypt SHA-256 + Ed25519 Minisign).
pub fn verify_installer_file(path: &Path, manifest: &UpdateManifest) -> Result<bool, String> {
    let actual_size = fs::metadata(path)
        .map_err(|e| format!("无法读取已下载安装包: {e}"))?
        .len();
    if actual_size != manifest.size_bytes {
        return Err(format!(
            "安装包大小不匹配（期望 {} 字节，实际 {} 字节）",
            manifest.size_bytes, actual_size
        ));
    }
    let actual_sha = updater::verify::sha256_file(path)?;
    if actual_sha != manifest.sha256 {
        return Err(format!(
            "SHA-256 校验不匹配（期望 {}... 实际 {}...）",
            manifest.sha256.chars().take(8).collect::<String>(),
            actual_sha.chars().take(8).collect::<String>()
        ));
    }
    let sig_outcome = signature::verify_file_with_configured_key(
        path,
        manifest.signature.as_deref(),
        &manifest.version,
        "installer",
    )?;
    Ok(sig_outcome == SignatureOutcome::Verified)
}

/// Removes stale cached installers and partial downloads, optionally preserving one active version.
pub fn cleanup_update_cache(keep_version: Option<&str>) {
    let dir = updater::update_cache_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let keep_prefix = keep_version.map(|v| {
        format!(
            "GlassViewSetup-{}-x64.exe",
            v.trim().trim_start_matches(['v', 'V'])
        )
    });
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let should_keep = keep_prefix.as_deref().is_some_and(|prefix| {
            name.eq_ignore_ascii_case(prefix)
                || name.eq_ignore_ascii_case(&format!("{prefix}.part"))
                || name.eq_ignore_ascii_case(&format!("{prefix}.part.meta"))
        });
        if !should_keep {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Resolves structured release notes for `manifest`:
/// 1. Attempts split `release-notes.zh-CN.json` when advertised by `latest-v2.json`,
///    verifying its Ed25519 signature independently (an invalid signature hides remote notes
///    without blocking a verified installer).
/// 2. Falls back to inline `manifest.notes` parsed into structured sections.
fn resolve_release_notes(manifest: &UpdateManifest) -> (Vec<VersionNotes>, bool) {
    if let Some(notes_url) = manifest.split_notes_url("zh-CN") {
        if let Ok(raw) = updater::winhttp::fetch_text(&notes_url, 6000) {
            if let Ok(env) = parse_split_release_notes_json(&raw) {
                if !env.version.is_empty() && env.version != manifest.version {
                    return (Vec::new(), false);
                }
                match signature::verify_bytes_with_configured_key(
                    env.signed_payload.as_bytes(),
                    env.signature.as_deref(),
                    &manifest.version,
                    "notes",
                ) {
                    Ok(outcome) => {
                        let filtered = notes::filter_version_range(
                            &env.releases,
                            Some(updater::APP_VERSION),
                            &manifest.version,
                        );
                        let list = if filtered.is_empty() {
                            env.releases
                        } else {
                            filtered
                        };
                        return (list, outcome == SignatureOutcome::Verified);
                    }
                    Err(_) => {
                        // Notes signature failed: never show unverified notes, but keep installer usable.
                        return (Vec::new(), false);
                    }
                }
            }
        }
    }

    if !manifest.notes.trim().is_empty() {
        if let Some(sig) = manifest.notes_signature.as_deref() {
            if signature::verify_bytes_with_configured_key(
                manifest.notes.as_bytes(),
                Some(sig),
                &manifest.version,
                "notes",
            )
            .is_err()
            {
                return (Vec::new(), false);
            }
        }
        let date = manifest
            .pub_date
            .split('T')
            .next()
            .unwrap_or("")
            .to_string();
        let single = parse_single_version_markdown(&manifest.version, &date, &manifest.notes);
        let sig_ok =
            manifest.notes_signature.is_some() && signature::configured_public_key().is_some();
        return (vec![single], sig_ok);
    }

    (Vec::new(), false)
}

pub fn spawn_check(
    scheduler: &TaskScheduler,
    tx: std::sync::mpsc::Sender<UpdateEvent>,
    hwnd: HWND,
    msg: u32,
    configured_url: String,
    channel: UpdateChannel,
    silent: bool,
) {
    let hwnd_raw = hwnd.0 as isize;
    scheduler.submit(move || {
        let normalized = updater::normalize_manifest_url(&configured_url);
        let has_custom = !updater::is_official_manifest_url(&normalized);
        let urls = candidate_manifest_urls_for_channel(&configured_url, channel);
        let mut outcome = check_manifest_for_channel(
            &urls,
            updater::windows_build_number(),
            channel,
            has_custom,
            |u| updater::winhttp::fetch_text(u, 8000),
        );

        if let Ok(manifest) = &outcome.result {
            if is_newer_version(updater::APP_VERSION, &manifest.version) {
                let (releases, notes_sig_ok) = resolve_release_notes(manifest);
                outcome.releases = releases;
                outcome.notes_signature_ok = notes_sig_ok;

                // Clean up stale caches from other/withdrawn versions, and check if this
                // exact version is already cached and verified on disk.
                cleanup_update_cache(Some(&manifest.version));
                let cached = cached_installer_path(&manifest.version);
                if cached.is_file() {
                    match verify_installer_file(&cached, manifest) {
                        Ok(sig_verified) => {
                            outcome.cached_installer = Some(cached);
                            outcome.installer_signature_verified = sig_verified;
                        }
                        Err(_) => {
                            let _ = fs::remove_file(&cached);
                        }
                    }
                }
            } else {
                // Withdrawn or already up-to-date: remove any cached higher version so a
                // pulled release never remains installable.
                cleanup_update_cache(None);
            }
        }

        let _ = tx.send(UpdateEvent::CheckDone {
            silent,
            channel,
            outcome: Box::new(outcome),
        });
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), msg, WPARAM(0), LPARAM(0));
        }
    });
}

/// Downloads (resuming `.part` if present) and verifies the installer. When `background` is
/// `true`, sends `UpdateEvent::CachedReady` instead of immediately triggering restart.
#[allow(clippy::too_many_arguments)]
pub fn spawn_download(
    scheduler: &TaskScheduler,
    tx: std::sync::mpsc::Sender<UpdateEvent>,
    hwnd: HWND,
    msg: u32,
    manifest: UpdateManifest,
    channel: UpdateChannel,
    background: bool,
    cancel_flag: Arc<AtomicBool>,
) {
    let hwnd_raw = hwnd.0 as isize;
    scheduler.submit(move || {
        let notify = || unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), msg, WPARAM(0), LPARAM(0));
        };

        let dst = cached_installer_path(&manifest.version);

        // Reuse an already-cached, freshly re-verified installer immediately.
        if dst.is_file() {
            match verify_installer_file(&dst, &manifest) {
                Ok(sig_verified) => {
                    if background {
                        let _ = tx.send(UpdateEvent::CachedReady {
                            version: manifest.version.clone(),
                            installer_path: dst,
                            signature_verified: sig_verified,
                        });
                    } else {
                        let _ = tx.send(UpdateEvent::Progress {
                            pct: 100,
                            text: "已命中本地校验缓存，即将覆盖更新...".to_string(),
                            background: false,
                        });
                        let _ = tx.send(UpdateEvent::ReadyToInstall {
                            installer_path: dst,
                            signature_verified: sig_verified,
                        });
                    }
                    notify();
                    return;
                }
                Err(_) => {
                    let _ = fs::remove_file(&dst);
                }
            }
        }

        let fp = download_fingerprint(&manifest, channel);
        let mut last_err = String::from("无可用下载地址");
        let mut downloaded = false;

        for (idx, url) in manifest.all_download_urls().iter().enumerate() {
            if idx > 0 {
                let _ = tx.send(UpdateEvent::Progress {
                    pct: 5,
                    text: format!("主源失败，正在切换备用源 #{idx}..."),
                    background,
                });
                notify();
            }
            let mut last_pct = 0u32;
            let tx_p = tx.clone();
            let res = updater::winhttp::download_file_resumable(
                url,
                &dst,
                &fp,
                manifest.size_bytes,
                Some(cancel_flag.as_ref()),
                |done, total| {
                    let denom = if total > 0 {
                        total
                    } else {
                        manifest.size_bytes
                    };
                    let pct = (done * 92)
                        .checked_div(denom)
                        .map(|v| v.min(92) as u32)
                        .unwrap_or(50);
                    if pct >= last_pct + 2 || pct == 92 {
                        last_pct = pct;
                        let total_mb = denom as f64 / (1024.0 * 1024.0);
                        let done_mb = done as f64 / (1024.0 * 1024.0);
                        let _ = tx_p.send(UpdateEvent::Progress {
                            pct,
                            text: if denom > 0 {
                                format!("正在下载更新包 {done_mb:.1} / {total_mb:.1} MB...")
                            } else {
                                format!("正在下载更新包 {done_mb:.1} MB...")
                            },
                            background,
                        });
                        notify();
                    }
                },
            );
            match res {
                Ok(_) => {
                    downloaded = true;
                    break;
                }
                Err(e) => {
                    last_err = e;
                    if cancel_flag.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                }
            }
        }

        if !downloaded {
            // Note: keep `.part` intact on transient network failure so the next attempt resumes!
            let _ = tx.send(UpdateEvent::Failed {
                message: format!("下载失败: {last_err}"),
                background,
            });
            notify();
            return;
        }

        let _ = tx.send(UpdateEvent::Progress {
            pct: 95,
            text: "正在校验 SHA-256 与 Ed25519 更新签名...".to_string(),
            background,
        });
        notify();

        match verify_installer_file(&dst, &manifest) {
            Ok(sig_verified) => {
                if background {
                    let _ = tx.send(UpdateEvent::CachedReady {
                        version: manifest.version.clone(),
                        installer_path: dst,
                        signature_verified: sig_verified,
                    });
                } else {
                    let _ = tx.send(UpdateEvent::Progress {
                        pct: 100,
                        text: "校验通过，即将打开更新进度窗...".to_string(),
                        background: false,
                    });
                    let _ = tx.send(UpdateEvent::ReadyToInstall {
                        installer_path: dst,
                        signature_verified: sig_verified,
                    });
                }
            }
            Err(e) => {
                let _ = fs::remove_file(&dst);
                let _ = tx.send(UpdateEvent::Failed {
                    message: format!("更新包安全校验失败（已删除文件）: {e}"),
                    background,
                });
            }
        }
        notify();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_manifest(version: &str) -> String {
        format!(
            r#"{{
              "version": "{version}",
              "installer": {{
                "url": "https://example.com/GlassViewSetup.exe",
                "sha256": "{}",
                "size_bytes": 100
              }}
            }}"#,
            "a".repeat(64)
        )
    }

    #[test]
    fn candidate_sources_preserve_custom_and_skip_retired_urls() {
        let custom = "https://cdn.example.com/latest.json";
        assert_eq!(
            candidate_manifest_urls(updater::DEFAULT_MANIFEST_URL),
            vec![updater::DEFAULT_MANIFEST_URL.to_string()]
        );
        assert_eq!(
            candidate_manifest_urls(custom),
            vec![
                custom.to_string(),
                updater::DEFAULT_MANIFEST_URL.to_string()
            ]
        );
        assert_eq!(
            candidate_manifest_urls("http://cdn.example.com/latest.json"),
            vec![updater::DEFAULT_MANIFEST_URL.to_string()]
        );
        assert_eq!(
            candidate_manifest_urls(
                "https://github.com/glassview-app/GlassView/releases/latest/download/latest.json"
            ),
            vec![updater::DEFAULT_MANIFEST_URL.to_string()]
        );

        assert_eq!(
            candidate_manifest_urls_for_channel(
                updater::DEFAULT_MANIFEST_URL,
                UpdateChannel::Stable
            ),
            vec![
                updater::DEFAULT_STABLE_V2_MANIFEST_URL.to_string(),
                updater::DEFAULT_MANIFEST_URL.to_string()
            ]
        );
        assert_eq!(
            candidate_manifest_urls_for_channel(updater::DEFAULT_MANIFEST_URL, UpdateChannel::Beta),
            vec![
                updater::DEFAULT_BETA_V2_MANIFEST_URL.to_string(),
                updater::DEFAULT_BETA_MANIFEST_URL.to_string()
            ]
        );
        assert_eq!(
            candidate_manifest_urls_for_channel(custom, UpdateChannel::Beta),
            vec![
                custom.to_string(),
                updater::DEFAULT_BETA_V2_MANIFEST_URL.to_string(),
                updater::DEFAULT_BETA_MANIFEST_URL.to_string()
            ]
        );
    }

    #[test]
    fn primary_source_success_does_not_fetch_fallback() {
        let custom = "https://cdn.example.com/latest.json";
        let urls = candidate_manifest_urls(custom);
        let mut calls = Vec::new();
        let outcome = check_manifest_from_urls(&urls, 19045, |url| {
            calls.push(url.to_string());
            Ok(valid_manifest("0.3.1"))
        });

        assert_eq!(calls, vec![custom.to_string()]);
        assert!(outcome.result.is_ok());
        assert!(!outcome.used_fallback);
    }

    #[test]
    fn custom_source_failure_falls_back_to_official_source() {
        let custom = "https://cdn.example.com/latest.json";
        let urls = candidate_manifest_urls(custom);
        let mut calls = Vec::new();
        let outcome =
            check_manifest_for_channel(&urls, 19045, UpdateChannel::Stable, true, |url| {
                calls.push(url.to_string());
                if url == custom {
                    Err("服务器返回 HTTP 404".to_string())
                } else {
                    Ok(valid_manifest("0.3.1"))
                }
            });

        assert_eq!(
            calls,
            vec![
                custom.to_string(),
                updater::DEFAULT_MANIFEST_URL.to_string()
            ]
        );
        assert_eq!(outcome.result.expect("fallback manifest").version, "0.3.1");
        assert!(outcome.used_fallback);
    }

    #[test]
    fn malformed_custom_manifest_also_triggers_fallback() {
        let custom = "https://cdn.example.com/latest.json";
        let urls = candidate_manifest_urls(custom);
        let outcome =
            check_manifest_for_channel(&urls, 19045, UpdateChannel::Stable, true, |url| {
                if url == custom {
                    Ok("<html>not a manifest</html>".to_string())
                } else {
                    Ok(valid_manifest("0.3.1"))
                }
            });

        assert!(outcome.result.is_ok());
        assert!(outcome.used_fallback);
    }

    #[test]
    fn both_sources_failing_reports_both_reasons() {
        let custom = "https://cdn.example.com/latest.json";
        let urls = candidate_manifest_urls(custom);
        let outcome =
            check_manifest_for_channel(&urls, 19045, UpdateChannel::Stable, true, |url| {
                if url == custom {
                    Err("服务器返回 HTTP 404".to_string())
                } else {
                    Err("服务器返回 HTTP 503".to_string())
                }
            });

        let err = outcome.result.expect_err("both sources failed");
        assert!(err.contains("自定义更新源"));
        assert!(err.contains("HTTP 404"));
        assert!(err.contains("官方更新源"));
        assert!(err.contains("HTTP 503"));
        assert!(outcome.used_fallback);
    }

    #[test]
    fn stable_channel_rejects_prerelease_and_v2_404_falls_back_to_v1() {
        let urls = candidate_manifest_urls_for_channel(
            updater::DEFAULT_MANIFEST_URL,
            UpdateChannel::Stable,
        );
        let outcome =
            check_manifest_for_channel(&urls, 19045, UpdateChannel::Stable, false, |url| {
                if url.ends_with("latest-v2.json") {
                    Err("服务器返回 HTTP 404".to_string())
                } else {
                    Ok(valid_manifest("0.4.0"))
                }
            });
        assert_eq!(outcome.result.expect("v1 fallback").version, "0.4.0");
        assert!(!outcome.used_fallback);

        let beta_rejected =
            check_manifest_for_channel(&urls, 19045, UpdateChannel::Stable, false, |_| {
                Ok(valid_manifest("0.4.0-beta.1"))
            });
        assert!(beta_rejected.result.is_err());

        let beta_urls =
            candidate_manifest_urls_for_channel(updater::DEFAULT_MANIFEST_URL, UpdateChannel::Beta);
        let beta_accepted =
            check_manifest_for_channel(&beta_urls, 19045, UpdateChannel::Beta, false, |_| {
                Ok(valid_manifest("0.4.0-beta.1"))
            });
        assert_eq!(
            beta_accepted.result.expect("beta manifest").version,
            "0.4.0-beta.1"
        );
    }

    #[test]
    fn official_source_failure_is_not_retried_or_relabelled() {
        let urls = candidate_manifest_urls(updater::DEFAULT_MANIFEST_URL);
        let mut calls = 0;
        let outcome = check_manifest_from_urls(&urls, 19045, |_| {
            calls += 1;
            Err("服务器返回 HTTP 500".to_string())
        });

        assert_eq!(calls, 1);
        assert!(!outcome.used_fallback);
        assert_eq!(
            outcome.result.expect_err("official source failed"),
            "服务器返回 HTTP 500"
        );
    }
}
