use std::fs::{self, File};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::Command;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Storage::FileSystem::{
    GetFinalPathNameByHandleW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_NAME_NORMALIZED, GETFINALPATHNAMEBYHANDLE_FLAGS, VOLUME_NAME_DOS,
};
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

/// Holds an open read handle on the verified installer and confirms that neither the file
/// nor any ancestor directory is a reparse point / symlink (Argus `held.rs` defense against
/// TOCTOU path swaps between verification and execution).
pub struct HeldInstaller {
    _handle: File,
    pub launch_path: PathBuf,
}

impl HeldInstaller {
    pub fn open_verified(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("无法打开已校验的安装包: {e}"))?;
        let real = final_path(&file)?;
        if is_reparse_point(&file)? {
            return Err("更新安装包路径包含符号链接或重解析点，已拒绝执行".to_string());
        }
        ensure_no_reparse_ancestors(&real)?;
        let expected_name = path
            .file_name()
            .ok_or_else(|| "更新安装包文件名无效".to_string())?;
        let launch_path = strip_verbatim_prefix(&real, expected_name)
            .ok_or_else(|| "更新安装包真实路径解析失败".to_string())?;
        // Double check immediately before handing back.
        if final_path(&file)? != real || is_reparse_point(&file)? {
            return Err("更新安装包在校验期间路径发生变化，已中止更新".to_string());
        }
        Ok(Self {
            _handle: file,
            launch_path,
        })
    }
}

fn final_path(file: &File) -> Result<PathBuf, String> {
    let mut buffer = vec![0u16; 512];
    loop {
        let len = unsafe {
            GetFinalPathNameByHandleW(
                HANDLE(file.as_raw_handle()),
                &mut buffer,
                GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0),
            )
        } as usize;
        if len == 0 {
            return Err("无法解析安装包真实路径".to_string());
        }
        if len < buffer.len() {
            buffer.truncate(len);
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer)));
        }
        buffer.resize(len + 1, 0);
    }
}

fn is_reparse_point(file: &File) -> Result<bool, String> {
    let meta = file
        .metadata()
        .map_err(|e| format!("读取安装包文件属性失败: {e}"))?;
    Ok(meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
}

fn ensure_no_reparse_ancestors(real: &Path) -> Result<(), String> {
    for dir in real.ancestors().skip(1) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(dir) else {
            continue;
        };
        let attrs = meta.file_attributes();
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 || attrs & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
            return Err("更新缓存目录包含符号链接或重解析点，已拒绝执行".to_string());
        }
    }
    Ok(())
}

fn strip_verbatim_prefix(real: &Path, expected_name: &std::ffi::OsStr) -> Option<PathBuf> {
    let mut parts = real.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    let mut path = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", char::from(drive))),
        Prefix::VerbatimUNC(server, share) => {
            let mut unc = std::ffi::OsString::from(r"\\");
            unc.push(server);
            unc.push(r"\");
            unc.push(share);
            PathBuf::from(unc)
        }
        _ => return None,
    };
    path.extend(parts);
    let named = path
        .file_name()
        .is_some_and(|own| own.eq_ignore_ascii_case(expected_name));
    named.then_some(path)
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
/// installer in passive Liquid Glass progress mode (`/PASSIVE_UPDATE`), restoring
/// `restore_image` on relaunch and showing file-lock retry prompts if needed.
pub fn launch_silent_overwrite(
    installer_path: &Path,
    restore_image: Option<&Path>,
) -> Result<(), String> {
    let held = HeldInstaller::open_verified(installer_path)?;

    if !probe_sibling_instances(1500) {
        return Err("检测到其他窗口有未保存修改或未响应，已中止更新".to_string());
    }
    unsafe {
        let Ok(ev) = CreateEventW(None, true, false, UPDATE_SHUTDOWN_EVENT) else {
            return Err("无法创建更新关闭事件".to_string());
        };
        let _ = SetEvent(ev);
        let siblings_closed = wait_for_siblings_to_close(4000);
        let _ = CloseHandle(ev);
        if !siblings_closed {
            return Err("其他窗口未能安全关闭，已中止更新".to_string());
        }
    }

    let mut cmd = Command::new(&held.launch_path);
    cmd.args([
        "/PASSIVE_UPDATE",
        &format!("/FROM_VERSION={}", super::APP_VERSION),
    ]);
    if let Some(img) = restore_image {
        cmd.arg(format!("/RESTORE_IMAGE={}", img.display()));
    }

    cmd.spawn()
        .map_err(|e| format!("拉起覆盖更新程序失败: {e}"))?;
    drop(held);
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
