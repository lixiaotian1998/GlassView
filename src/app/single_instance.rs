use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, OPEN_EXISTING,
    PIPE_ACCESS_INBOUND,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const PIPE_NAME: windows::core::PCWSTR = w!(r"\\.\pipe\GlassView_SingleInstance_v1");

/// Attempts to forward a file path to an already running GlassView instance (< 2ms).
/// Returns `true` if successfully handed off and this process should exit immediately.
pub fn try_forward_to_existing(path: Option<&Path>) -> bool {
    unsafe {
        let handle = match CreateFileW(
            PIPE_NAME,
            GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        ) {
            Ok(h) if h != INVALID_HANDLE_VALUE => h,
            _ => return false,
        };

        let payload = path
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "__FOCUS__".to_string());
        let bytes = payload.as_bytes();
        let mut written = 0u32;
        let ok = WriteFile(handle, Some(bytes), Some(&mut written), None).is_ok();
        let _ = CloseHandle(handle);
        ok
    }
}

/// Spawns a lightweight background listener thread for single-instance handoff requests.
pub fn spawn_pipe_listener(hwnd: HWND, tx: Sender<Option<PathBuf>>, msg_id: u32) {
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || loop {
        unsafe {
            let pipe = CreateNamedPipeW(
                PIPE_NAME,
                PIPE_ACCESS_INBOUND,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                4,
                4096,
                4096,
                0,
                None,
            );
            if pipe == INVALID_HANDLE_VALUE {
                std::thread::sleep(std::time::Duration::from_millis(500));
                continue;
            }

            let connected = ConnectNamedPipe(pipe, None).is_ok();
            if connected {
                let mut buf = vec![0u8; 4096];
                let mut read = 0u32;
                if ReadFile(pipe, Some(&mut buf), Some(&mut read), None).is_ok() && read > 0 {
                    let text = String::from_utf8_lossy(&buf[..read as usize])
                        .trim()
                        .to_string();
                    let opt = if text.is_empty() || text == "__FOCUS__" {
                        None
                    } else {
                        Some(PathBuf::from(text))
                    };
                    let _ = tx.send(opt);
                    let _ = PostMessageW(HWND(hwnd_raw as *mut _), msg_id, WPARAM(0), LPARAM(0));
                }
                let _ = DisconnectNamedPipe(pipe);
            }
            let _ = CloseHandle(pipe);
        }
    });
}
