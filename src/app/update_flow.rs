//! Update check/download orchestration.
//!
//! Network I/O and SHA-256 verification run on the shared bounded I/O lane. The UI
//! receives `UpdateEvent` messages through `update_tx` and decides whether a stale
//! result still belongs to the active job.

use std::path::PathBuf;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::app::workers::TaskScheduler;
use crate::updater::manifest::UpdateManifest;
use crate::updater::{self, APP_VERSION};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateJob {
    Check,
    Install,
}

pub enum UpdateEvent {
    CheckDone {
        silent: bool,
        result: Result<UpdateManifest, String>,
    },
    Progress {
        pct: u32,
        text: String,
    },
    ReadyToInstall(PathBuf),
    Failed(String),
}

pub fn spawn_check(
    scheduler: &TaskScheduler,
    tx: std::sync::mpsc::Sender<UpdateEvent>,
    hwnd: HWND,
    msg: u32,
    url: String,
    silent: bool,
) {
    let hwnd_raw = hwnd.0 as isize;
    scheduler.submit(move || {
        let result = updater::winhttp::fetch_text(&url, 6000)
            .and_then(|raw| UpdateManifest::parse_json(&raw))
            .and_then(|manifest| {
                manifest.validate(updater::windows_build_number())?;
                Ok(manifest)
            });
        let _ = tx.send(UpdateEvent::CheckDone { silent, result });
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), msg, WPARAM(0), LPARAM(0));
        }
    });
}

pub fn spawn_install(
    scheduler: &TaskScheduler,
    tx: std::sync::mpsc::Sender<UpdateEvent>,
    hwnd: HWND,
    msg: u32,
    manifest: UpdateManifest,
) {
    let hwnd_raw = hwnd.0 as isize;
    scheduler.submit(move || {
        let notify = || unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), msg, WPARAM(0), LPARAM(0));
        };

        let dst = std::env::temp_dir()
            .join("GlassViewUpdate")
            .join(format!("GlassViewSetup-{}-x64.exe", manifest.version));

        let mut last_err = String::from("无可用下载地址");
        let mut downloaded = false;
        for (idx, url) in manifest.all_download_urls().iter().enumerate() {
            if idx > 0 {
                let _ = tx.send(UpdateEvent::Progress {
                    pct: 5,
                    text: format!("主源失败，正在切换镜像源 #{idx}..."),
                });
                notify();
            }
            let mut last_pct = 0u32;
            let tx_p = tx.clone();
            let res = updater::winhttp::download_file(url, &dst, |done, total| {
                let denom = if total > 0 {
                    total
                } else {
                    manifest.size_bytes
                };
                let pct = if denom > 0 {
                    ((done * 90) / denom).min(90) as u32
                } else {
                    50
                };
                if pct >= last_pct + 3 || pct == 90 {
                    last_pct = pct;
                    let _ = tx_p.send(UpdateEvent::Progress {
                        pct,
                        text: format!(
                            "正在下载更新包 {:.1} MB...",
                            done as f64 / (1024.0 * 1024.0)
                        ),
                    });
                    notify();
                }
            });
            match res {
                Ok(_) => {
                    downloaded = true;
                    break;
                }
                Err(e) => last_err = e,
            }
        }

        if !downloaded {
            let _ = std::fs::remove_file(&dst);
            let _ = tx.send(UpdateEvent::Failed(format!("下载失败: {last_err}")));
            notify();
            return;
        }

        let _ = tx.send(UpdateEvent::Progress {
            pct: 94,
            text: "正在通过 BCrypt 校验 SHA-256 完整性...".to_string(),
        });
        notify();

        let actual_size = std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
        if actual_size != manifest.size_bytes {
            let _ = std::fs::remove_file(&dst);
            let _ = tx.send(UpdateEvent::Failed(format!(
                "安装包大小不匹配（期望 {} 字节，实际 {} 字节，已删除下载文件）",
                manifest.size_bytes, actual_size
            )));
            notify();
            return;
        }

        match updater::verify::sha256_file(&dst) {
            Ok(actual) if actual == manifest.sha256 => {
                let _ = tx.send(UpdateEvent::Progress {
                    pct: 100,
                    text: "校验通过，即将静默覆盖重启...".to_string(),
                });
                let _ = tx.send(UpdateEvent::ReadyToInstall(dst));
            }
            Ok(actual) => {
                let _ = std::fs::remove_file(&dst);
                let _ = tx.send(UpdateEvent::Failed(format!(
                    "SHA-256 校验不匹配（已删除受损安装包，期望 {}... 实际 {}...）",
                    manifest.sha256.chars().take(8).collect::<String>(),
                    actual.chars().take(8).collect::<String>()
                )));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&dst);
                let _ = tx.send(UpdateEvent::Failed(format!("哈希校验失败: {e}")));
            }
        }
        notify();
    });
}

/// Formats the status text for an available update without duplicating manifest state.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    crate::updater::manifest::is_newer_version(current, candidate)
}

pub fn current_version() -> &'static str {
    APP_VERSION
}
