use std::path::Path;
use std::process::Command;

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject, INFINITE};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const UPDATE_SHUTDOWN_EVENT: windows::core::PCWSTR = w!(r"Local\GlassView_GracefulUpdate_v1");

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
    unsafe {
        if let Ok(ev) = CreateEventW(None, true, false, UPDATE_SHUTDOWN_EVENT) {
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }

    let mut cmd = Command::new(installer_path);
    cmd.args([
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/CLOSEAPPLICATIONS",
        "/FORCECLOSEAPPLICATIONS",
    ]);
    if let Some(img) = restore_image {
        cmd.arg(format!("/RESTORE_IMAGE={}", img.display()));
    }

    cmd.spawn()
        .map_err(|e| format!("拉起静默覆盖安装包失败: {e}"))?;
    Ok(())
}
