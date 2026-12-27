use std::fs::File;
use std::io::Write;
use std::path::Path;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts, URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};

struct WinHttpHandle(*mut core::ffi::c_void);
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

struct ParsedUrl {
    host: String,
    port: u16,
    path_and_query: String,
    is_https: bool,
}

fn crack_url(url: &str) -> Result<ParsedUrl, String> {
    let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let mut host_buf = vec![0u16; 256];
    let mut path_buf = vec![0u16; 2048];
    let mut extra_buf = vec![0u16; 1024];

    let mut comps = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: windows::core::PWSTR(host_buf.as_mut_ptr()),
        dwHostNameLength: host_buf.len() as u32,
        lpszUrlPath: windows::core::PWSTR(path_buf.as_mut_ptr()),
        dwUrlPathLength: path_buf.len() as u32,
        lpszExtraInfo: windows::core::PWSTR(extra_buf.as_mut_ptr()),
        dwExtraInfoLength: extra_buf.len() as u32,
        ..Default::default()
    };

    unsafe {
        WinHttpCrackUrl(&wide[..wide.len() - 1], 0, &mut comps)
            .map_err(|e| format!("无效的更新 URL ({url}): {e}"))?;
    }

    let host = String::from_utf16_lossy(&host_buf[..comps.dwHostNameLength as usize]);
    let mut path = String::from_utf16_lossy(&path_buf[..comps.dwUrlPathLength as usize]);
    let extra = String::from_utf16_lossy(&extra_buf[..comps.dwExtraInfoLength as usize]);
    if path.is_empty() {
        path.push('/');
    }
    path.push_str(&extra);

    Ok(ParsedUrl {
        host,
        port: comps.nPort,
        path_and_query: path,
        is_https: comps.nScheme.0 == 2, // INTERNET_SCHEME_HTTPS
    })
}

/// Updater URLs must be HTTPS before WinHTTP is even invoked.
pub fn is_https_url(url: &str) -> bool {
    super::manifest::is_https_url(url)
}

/// Fetches small UTF-8 text (e.g. `latest.json`) using native Windows WinHTTP (0 external crates).
pub fn fetch_text(url: &str, timeout_ms: i32) -> Result<String, String> {
    let mut buf = Vec::new();
    stream_request(url, timeout_ms, |chunk, _, _| {
        buf.extend_from_slice(chunk);
        Ok(())
    })?;
    String::from_utf8(buf).map_err(|e| format!("响应不是有效 UTF-8: {e}"))
}

/// Streams an installer binary to `dst_path` using native WinHTTP, invoking `on_progress(done, total)`.
pub fn download_file<F>(url: &str, dst_path: &Path, mut on_progress: F) -> Result<u64, String>
where
    F: FnMut(u64, u64),
{
    if !is_https_url(url) {
        return Err("下载地址必须使用 HTTPS".to_string());
    }
    if let Some(parent) = dst_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut file = File::create(dst_path).map_err(|e| format!("无法创建下载临时文件: {e}"))?;
    let mut total_written = 0u64;

    stream_request(url, 30_000, |chunk, done, total| {
        file.write_all(chunk)
            .map_err(|e| format!("写入下载文件失败: {e}"))?;
        total_written = done;
        on_progress(done, total);
        Ok(())
    })?;

    file.flush().map_err(|e| format!("刷新下载文件失败: {e}"))?;
    Ok(total_written)
}

fn stream_request<F>(url: &str, timeout_ms: i32, mut on_chunk: F) -> Result<(), String>
where
    F: FnMut(&[u8], u64, u64) -> Result<(), String>,
{
    if !is_https_url(url) {
        return Err("网络请求地址必须使用 HTTPS".to_string());
    }
    let parsed = crack_url(url)?;
    unsafe {
        let session = WinHttpOpen(
            w!("GlassView-Updater/1.0"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen 失败".to_string());
        }
        let _session_guard = WinHttpHandle(session);
        let _ = WinHttpSetTimeouts(session, timeout_ms, timeout_ms, timeout_ms, timeout_ms);

        let host_h = HSTRING::from(&parsed.host);
        let connect = WinHttpConnect(session, PCWSTR(host_h.as_ptr()), parsed.port, 0);
        if connect.is_null() {
            return Err(format!("无法连接更新主机 {}", parsed.host));
        }
        let _connect_guard = WinHttpHandle(connect);

        let path_h = HSTRING::from(&parsed.path_and_query);
        let flags = if parsed.is_https {
            WINHTTP_FLAG_SECURE
        } else {
            return Err("仅允许 HTTPS 更新请求".to_string());
        };
        let request = WinHttpOpenRequest(
            connect,
            w!("GET"),
            PCWSTR(path_h.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if request.is_null() {
            return Err("WinHttpOpenRequest 失败".to_string());
        }
        let _req_guard = WinHttpHandle(request);

        WinHttpSendRequest(request, None, None, 0, 0, 0)
            .map_err(|e| format!("网络请求发送失败: {e}"))?;
        WinHttpReceiveResponse(request, std::ptr::null_mut())
            .map_err(|e| format!("等待服务器响应失败: {e}"))?;

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut core::ffi::c_void),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("读取 HTTP 状态码失败: {e}"))?;

        if !(200..300).contains(&status) {
            return Err(format!("服务器返回 HTTP {status}"));
        }

        let mut content_len: u32 = 0;
        let mut cl_size = std::mem::size_of::<u32>() as u32;
        let total = if WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut content_len as *mut u32 as *mut core::ffi::c_void),
            &mut cl_size,
            std::ptr::null_mut(),
        )
        .is_ok()
        {
            content_len as u64
        } else {
            0
        };

        let mut downloaded = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut avail = 0u32;
            WinHttpQueryDataAvailable(request, &mut avail)
                .map_err(|e| format!("读取网络数据流失败: {e}"))?;
            if avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(buf.len()) as u32;
            let mut read = 0u32;
            WinHttpReadData(
                request,
                buf.as_mut_ptr() as *mut core::ffi::c_void,
                to_read,
                &mut read,
            )
            .map_err(|e| format!("WinHttpReadData 失败: {e}"))?;
            if read == 0 {
                break;
            }
            downloaded += read as u64;
            on_chunk(&buf[..read as usize], downloaded, total)?;
        }
    }
    Ok(())
}
