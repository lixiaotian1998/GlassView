use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject, INFINITE};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, PostMessageW, SendMessageTimeoutW,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_APP,
};

const UPDATE_SHUTDOWN_EVENT: windows::core::PCWSTR = w!(r"Local\GlassView_GracefulUpdate_v1");
const WINDOW_CLASS: &str = "GlassViewWindowClass";
pub const WM_APP_UPDATE_PROBE: u32 = WM_APP + 13;

/// The window may be closed by a sibling's overwrite update only when there is no
/// unsaved document edit and no prompt still waiting for the user.
pub fn update_probe_safe(dirty: bool, pending_prompt: bool) -> bool {
    !dirty && !pending_prompt
}

struct ProbeContext {
    own_pid: u32,
    timeout_ms: u32,
    all_safe: bool,
}

unsafe extern "system" fn enum_probe_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut ProbeContext) };
    let mut class_buf = [0u16; 64];
    let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
    if class_len <= 0 || String::from_utf16_lossy(&class_buf[..class_len as usize]) != WINDOW_CLASS
    {
        return BOOL(1);
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == ctx.own_pid {
        return BOOL(1);
    }
    let mut reply = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_APP_UPDATE_PROBE,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            ctx.timeout_ms,
            Some(&mut reply),
        )
    };
    if sent.0 == 0 || reply != 1 {
        ctx.all_safe = false;
        return BOOL(0);
    }
    BOOL(1)
}

/// Probes every other GlassView window before an overwrite update. Each sibling must
/// answer WM_APP_UPDATE_PROBE with 1 (clean / safe to close); an unresponsive window or
/// one with unsaved edits answers 0, and the caller aborts the update.
pub fn probe_sibling_instances(timeout_ms: u32) -> bool {
    let mut ctx = ProbeContext {
        own_pid: std::process::id(),
        timeout_ms,
        all_safe: true,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_probe_proc),
            LPARAM((&mut ctx as *mut ProbeContext) as isize),
        );
    }
    ctx.all_safe
}

unsafe extern "system" fn enum_sibling_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut ProbeContext) };
    let mut class_buf = [0u16; 64];
    let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
    if class_len <= 0 || String::from_utf16_lossy(&class_buf[..class_len as usize]) != WINDOW_CLASS
    {
        return BOOL(1);
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid != ctx.own_pid {
        ctx.all_safe = false;
        return BOOL(0);
    }
    BOOL(1)
}

fn wait_for_siblings_to_close(timeout_ms: u64) -> bool {
    let started = Instant::now();
    loop {
        let mut ctx = ProbeContext {
            own_pid: std::process::id(),
            timeout_ms: 0,
            all_safe: true,
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_sibling_proc),
                LPARAM((&mut ctx as *mut ProbeContext) as isize),
            );
        }
        if ctx.all_safe {
            return true;
        }
        if started.elapsed() >= Duration::from_millis(timeout_ms) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Listens on the shared graceful-update event so any sibling GlassView instance releases
/// file locks before an in-place overwrite install proceeds.
pub fn spawn_graceful_shutdown_listener(hwnd: HWND, msg_id: u32) {
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || unsafe {
        let Ok(ev) = CreateEventW(None, true, false, UPDATE_SHUTDOWN_EVENT) else {
            return;
        };
        if WaitForSingleObject(ev, INFINITE) == WAIT_OBJECT_0 {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), msg_id, WPARAM(0), LPARAM(0));
        }
        let _ = CloseHandle(ev);
    });
}

/// Signals all running GlassView instances to exit gracefully and launches the verified
/// Per-User Inno Setup installer in silent overwrite mode, restoring `restore_image` on relaunch.
pub fn launch_silent_overwrite(
    installer_path: &Path,
    restore_image: Option<&Path>,
) -> Result<(), String> {
    if !probe_sibling_instances(1500) {
        return Err("检测到其他窗口有未保存修改或未响应，已中止更新".to_string());
    }
    unsafe {
        let Ok(ev) = CreateEventW(None, true, false, UPDATE_SHUTDOWN_EVENT) else {
            return Err("无法创建更新关闭事件".to_string());
        };
        let _ = SetEvent(ev);
        let siblings_closed = wait_for_siblings_to_close(4000);
        // Keep the shutdown event signalled through the installer launch. If an
        // instance starts between the sibling wait and the installer's own window
        // enumeration, its listener still receives the event and exits cleanly.
        let _ = CloseHandle(ev);
        if !siblings_closed {
            return Err("其他窗口未能安全关闭，已中止更新".to_string());
        }
    }

    let mut cmd = Command::new(installer_path);
    cmd.args([
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/CLOSEAPPLICATIONS",
    ]);
    if let Some(img) = restore_image {
        cmd.arg(format!("/RESTORE_IMAGE={}", img.display()));
    }

    cmd.spawn()
        .map_err(|e| format!("拉起静默覆盖安装包失败: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_probe_rejects_dirty_or_prompting_windows() {
        assert!(update_probe_safe(false, false));
        assert!(
            !update_probe_safe(true, false),
            "unsaved edits block overwrite"
        );
        assert!(
            !update_probe_safe(false, true),
            "pending prompts block overwrite"
        );
        assert!(!update_probe_safe(true, true));
    }
}
