pub mod apply;
pub mod manifest;
pub mod notes;
pub mod signature;
pub mod verify;
pub mod winhttp;

use std::path::PathBuf;

use crate::app::config::{AppConfig, UpdateChannel};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_PAGE_URL: &str = "https://github.com/lixiaotian1998/GlassView/releases";
pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/lixiaotian1998/GlassView/releases/latest/download/latest.json";
pub const DEFAULT_STABLE_V2_MANIFEST_URL: &str =
    "https://github.com/lixiaotian1998/GlassView/releases/latest/download/latest-v2.json";
pub const DEFAULT_BETA_MANIFEST_URL: &str =
    "https://github.com/lixiaotian1998/GlassView/releases/latest/download/beta.json";
pub const DEFAULT_BETA_V2_MANIFEST_URL: &str =
    "https://github.com/lixiaotian1998/GlassView/releases/latest/download/beta-v2.json";
const RETIRED_MANIFEST_PREFIX: &str = "https://github.com/glassview-app/glassview";

/// Older builds could persist an update source that no longer exists. Recognise it so a
/// stale config self-heals instead of failing with HTTP 404 on every check.
pub fn is_retired_manifest_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower == RETIRED_MANIFEST_PREFIX || lower.starts_with(&format!("{RETIRED_MANIFEST_PREFIX}/"))
}

/// Returns `true` when `url` points to one of GlassView's official GitHub channel feeds.
pub fn is_official_manifest_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.eq_ignore_ascii_case(DEFAULT_MANIFEST_URL)
        || trimmed.eq_ignore_ascii_case(DEFAULT_STABLE_V2_MANIFEST_URL)
        || trimmed.eq_ignore_ascii_case(DEFAULT_BETA_MANIFEST_URL)
        || trimmed.eq_ignore_ascii_case(DEFAULT_BETA_V2_MANIFEST_URL)
}

/// Returns the canonical update source. Blank, insecure or retired URLs self-heal to the
/// official channel; deliberate custom HTTPS sources are preserved.
pub fn normalize_manifest_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || !manifest::is_https_url(trimmed)
        || is_retired_manifest_url(trimmed)
        || trimmed.chars().any(char::is_whitespace)
    {
        DEFAULT_MANIFEST_URL.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Ordered official GitHub manifest URLs for the given channel: tries split `-v2.json`
/// first, then falls back to `.json` so older releases keep working seamlessly.
pub fn official_manifest_urls(channel: UpdateChannel) -> Vec<String> {
    match channel {
        UpdateChannel::Stable => vec![
            DEFAULT_STABLE_V2_MANIFEST_URL.to_string(),
            DEFAULT_MANIFEST_URL.to_string(),
        ],
        UpdateChannel::Beta => vec![
            DEFAULT_BETA_V2_MANIFEST_URL.to_string(),
            DEFAULT_BETA_MANIFEST_URL.to_string(),
        ],
    }
}

/// Persistent local cache directory for background-downloaded updates & `.part` resumes.
pub fn update_cache_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("GlassView").join("updates")
    } else {
        std::env::temp_dir().join("GlassViewUpdate")
    }
}

/// Directory storing `config.json` (used by Settings → About "打开配置目录").
pub fn app_data_dir() -> PathBuf {
    if let Some(dir) = AppConfig::portable_dir() {
        return dir;
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        PathBuf::from(appdata).join("GlassView")
    } else {
        std::env::temp_dir()
    }
}

/// Human-readable runtime edition label for Settings → Updates / About.
pub fn build_kind_label(version: &str, portable: bool) -> &'static str {
    if portable {
        "便携版"
    } else if manifest::is_prerelease(version) {
        "测试版"
    } else {
        "稳定版"
    }
}

/// OS build number from `ntdll!RtlGetVersion` (the only version API not subject to the
/// compatibility manifest). Returns 0 when unavailable.
pub fn windows_build_number() -> u32 {
    #[repr(C)]
    struct OsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
    }
    unsafe {
        let Ok(ntdll) =
            windows::Win32::System::LibraryLoader::GetModuleHandleW(windows::core::w!("ntdll.dll"))
        else {
            return 0;
        };
        let Some(proc) = windows::Win32::System::LibraryLoader::GetProcAddress(
            ntdll,
            windows::core::s!("RtlGetVersion"),
        ) else {
            return 0;
        };
        let rtl_get_version: unsafe extern "system" fn(*mut OsVersionInfoW) -> i32 =
            std::mem::transmute(proc);
        let mut info: OsVersionInfoW = std::mem::zeroed();
        info.size = std::mem::size_of::<OsVersionInfoW>() as u32;
        if rtl_get_version(&mut info) == 0 {
            info.build
        } else {
            0
        }
    }
}
