//! Windows default image-association integration.
//!
//! Windows protects `UserChoice` with a per-user hash, so applications are not
//! allowed to rewrite the default viewer directly.  This module intentionally
//! does not touch that key.  It sends the user to Windows' own Default Apps
//! page (the GlassView page on supported Windows 11 builds), then reads the
//! effective association back with `AssocQueryStringW`.  Reading is also used
//! by the installer to show live, per-extension state after the user returns
//! from Settings.

use std::path::Path;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::UI::Shell::{
    AssocQueryStringW, ASSOCF_NONE, ASSOCSTR_EXECUTABLE, ASSOCSTR_FRIENDLYAPPNAME,
};

pub const COMMON_IMAGE_EXTENSIONS: [&str; 4] = [".jpg", ".jpeg", ".png", ".webp"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssociationEntry {
    pub ext: &'static str,
    pub handler: String,
    pub matched: bool,
}

/// Locale-independent EDGE verdict.  The friendly application name comes from
/// the shell and is shown to the user, not used to decide whether the handler
/// is GlassView.
pub fn is_glassview_executable(path: &str) -> bool {
    let trimmed = path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return false;
    }
    Path::new(trimmed)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("glassview.exe"))
}

/// Current registered handler executable for one image extension.
/// Returns `None` when no handler is registered or the shell query fails.
pub fn current_handler_executable(extension: &str) -> Option<String> {
    query_assoc_string(extension, ASSOCSTR_EXECUTABLE)
}

/// Human-friendly registered application name for one image extension.
pub fn current_handler_friendly_name(extension: &str) -> Option<String> {
    query_assoc_string(extension, ASSOCSTR_FRIENDLYAPPNAME)
}

fn query_assoc_string(
    extension: &str,
    assoc_str: windows::Win32::UI::Shell::ASSOCSTR,
) -> Option<String> {
    let ext = if extension.starts_with('.') {
        extension.to_string()
    } else {
        format!(".{extension}")
    };
    let assoc = wide(&ext);
    let mut length: u32 = 0;
    let first = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            assoc_str,
            PCWSTR(assoc.as_ptr()),
            PCWSTR::null(),
            PWSTR::null(),
            &mut length,
        )
    };
    // S_FALSE (1) is the normal first result for a null output buffer.
    // HRESULT::is_ok() treats S_FALSE as success, so compare the raw value.
    if first.0 != 1 || length == 0 || length > 32_768 {
        return None;
    }
    let mut buffer = vec![0u16; length as usize];
    let second = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            assoc_str,
            PCWSTR(assoc.as_ptr()),
            PCWSTR::null(),
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    };
    if second.0 != 0 {
        return None;
    }
    let nul = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    String::from_utf16(&buffer[..nul])
        .ok()
        .filter(|s| !s.trim().is_empty())
}

/// Reads the live Windows handler state for the 4 common image formats shown in Settings
/// and Onboarding.
pub fn read_common_associations() -> Vec<AssociationEntry> {
    COMMON_IMAGE_EXTENSIONS
        .iter()
        .map(|&ext| {
            let exe = current_handler_executable(ext).unwrap_or_default();
            let matched = is_glassview_executable(&exe);
            let handler = if matched {
                "琉璃看图".to_string()
            } else {
                let friendly = current_handler_friendly_name(ext).unwrap_or_default();
                normalize_handler_label(&friendly, &exe)
            };
            AssociationEntry {
                ext,
                handler,
                matched,
            }
        })
        .collect()
}

fn normalize_handler_label(friendly: &str, exe: &str) -> String {
    let f = friendly.trim();
    if f.is_empty() || f == "选取应用" || f.eq_ignore_ascii_case("Pick an app") {
        return "尚未指定".to_string();
    }
    if Path::new(exe.trim().trim_matches('"'))
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("OpenWith.exe"))
    {
        return "尚未指定".to_string();
    }
    if f.contains("照片") || f.contains("Photos") {
        return "照片".to_string();
    }
    if f.contains("画图") || f.contains("Paint") {
        return "画图".to_string();
    }
    let chars: Vec<char> = f.chars().collect();
    if chars.len() > 12 {
        let mut s: String = chars[..11].iter().collect();
        s.push('…');
        s
    } else {
        f.to_string()
    }
}

/// Settings URI for the registered GlassView application.  The per-app page
/// is available on Windows 11 23H2+ and 21H2/22H2 with the 2023-04 update;
/// Windows 10 uses the general Default Apps page.
pub fn default_apps_uri() -> &'static str {
    if cfg!(windows) && crate::updater::windows_build_number() >= 22_621 {
        "ms-settings:defaultapps?registeredAppUser=GlassView"
    } else {
        "ms-settings:defaultapps"
    }
}

/// User-facing explanation after opening Windows Settings.  The OS owns the
/// actual choice, so this never promises that GlassView became the default.
pub fn settings_guidance() -> &'static str {
    if default_apps_uri().contains("registeredAppUser=") {
        "已打开系统的琉璃看图默认应用页，请在页面顶部「设为默认值」后返回查看结果"
    } else {
        "已打开系统默认应用页，请选择琉璃看图并逐个设置图片格式，返回后查看结果"
    }
}

pub fn settings_launch_failed() -> &'static str {
    "未能打开系统设置，请按 Win+I 打开 设置 → 应用 → 默认应用"
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glassview_handler_identity_is_an_executable_basename_check() {
        assert!(is_glassview_executable(
            r"C:\Users\me\AppData\Local\Programs\GlassView\GlassView.EXE"
        ));
        assert!(is_glassview_executable(
            r#""C:\Program Files\GlassView\glassview.exe""#
        ));
        assert!(!is_glassview_executable(
            r"C:\Windows\System32\OpenWith.exe"
        ));
        assert!(!is_glassview_executable(r"C:\Tools\glassview.exe.copy.exe"));
        assert!(!is_glassview_executable(""));
    }

    #[test]
    fn default_apps_uri_uses_application_page_only_on_modern_windows() {
        let uri = default_apps_uri();
        assert!(uri.starts_with("ms-settings:defaultapps"));
        #[cfg(windows)]
        if crate::updater::windows_build_number() >= 22_621 {
            assert_eq!(uri, "ms-settings:defaultapps?registeredAppUser=GlassView");
        }
        assert!(!settings_guidance().contains("已设为默认"));
    }

    #[test]
    fn handler_query_returns_an_executable_or_none_for_unknown_extension() {
        // The shell maps any unrecognised suffix to its OpenWith placeholder
        // on current Windows, so only shape/identity are stable contracts.
        if let Some(handler) = current_handler_executable(".glassview_none") {
            assert!(!is_glassview_executable(&handler));
            assert!(!handler.trim().is_empty());
        }
    }

    #[cfg(windows)]
    #[test]
    fn handler_query_reads_a_live_shell_association() {
        // Every supported Windows build has some effective handler for .png,
        // even when that handler is the shell's OpenWith placeholder.
        let handler = current_handler_executable(".png");
        assert!(
            handler.as_deref().is_some_and(|p| !p.trim().is_empty()),
            "AssocQueryStringW should return the live .png executable, got {handler:?}"
        );
    }
}
