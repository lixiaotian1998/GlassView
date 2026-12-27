//! P2-1: Shell integration for the "移入回收站" action and "在资源管理器中显示".
//!
//! Deleting always goes through the system Recycle Bin — `FOF_ALLOWUNDO` is set
//! unconditionally, so there is no code path that permanently removes a user file.
//! The app shows its own glass confirmation dialog first, which is why the system
//! confirmation/error UI is suppressed here.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SHFileOperationW, SHOpenFolderAndSelectItems, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
};

/// Double-NUL-terminated UTF-16 list for `SHFILEOPSTRUCTW.pFrom` / `pTo`.
/// An empty list still yields a lone NUL terminator.
pub fn build_path_list(paths: &[&Path]) -> Vec<u16> {
    let mut out = Vec::new();
    for p in paths {
        out.extend(p.as_os_str().encode_wide());
        out.push(0);
    }
    out.push(0);
    out
}

/// Flags used for Recycle Bin deletes: undoable, silent (our own glass dialog already
/// asked), no extra error dialogs.
pub fn recycle_flags() -> u16 {
    (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16
}

/// Moves `path` to the system Recycle Bin. Returns `Err` with a user-facing message when
/// the shell reports a failure or the user aborted (never silently deletes).
pub fn move_to_recycle_bin(hwnd: HWND, path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err("文件不存在或已被移除".to_string());
    }
    let wide = build_path_list(&[path]);
    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: recycle_flags(),
        ..Default::default()
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 {
        return Err(format!("系统回收站操作失败 (0x{rc:X})"));
    }
    if op.fAnyOperationsAborted.as_bool() {
        return Err("操作已取消".to_string());
    }
    Ok(())
}

/// Opens Explorer at the file's folder with the file selected.
pub fn reveal_in_explorer(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("文件不存在".to_string());
    }
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
        if pidl.is_null() {
            return Err("无法定位文件".to_string());
        }
        let res = SHOpenFolderAndSelectItems(pidl as *const ITEMIDLIST, None, 0);
        ILFree(Some(pidl as *const ITEMIDLIST));
        res.map_err(|e| format!("打开资源管理器失败 ({e})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_list_is_double_nul_terminated_utf16() {
        let list = build_path_list(&[Path::new("C:\\pics\\a.png")]);
        let expected: Vec<u16> = "C:\\pics\\a.png"
            .encode_utf16()
            .chain([0u16, 0u16])
            .collect();
        assert_eq!(list, expected);
        assert!(list.ends_with(&[0, 0]));
        // Two paths → NUL between them and double NUL at the end.
        let two = build_path_list(&[Path::new("C:\\a.png"), Path::new("C:\\b.png")]);
        assert_eq!(two.iter().filter(|c| **c == 0).count(), 3);
        assert!(two.ends_with(&[0, 0]));
        // Empty list still carries the list terminator.
        assert_eq!(build_path_list(&[]), vec![0u16]);
    }

    #[test]
    fn recycle_flags_always_allow_undo() {
        let flags = recycle_flags();
        assert_ne!(
            flags & FOF_ALLOWUNDO.0 as u16,
            0,
            "FOF_ALLOWUNDO must always be set"
        );
        assert_ne!(flags & FOF_NOCONFIRMATION.0 as u16, 0);
        assert_ne!(flags & FOF_SILENT.0 as u16, 0);
    }

    #[test]
    fn missing_file_is_rejected_before_calling_the_shell() {
        let missing = std::env::temp_dir().join("glassview-recycle-missing-file-xyz.png");
        let _ = std::fs::remove_file(&missing);
        assert!(move_to_recycle_bin(HWND::default(), &missing).is_err());
        assert!(reveal_in_explorer(&missing).is_err());
    }
}
