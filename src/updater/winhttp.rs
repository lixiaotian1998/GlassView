use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts, URL_COMPONENTS,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CONTENT_RANGE,
    WINHTTP_QUERY_ETAG, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const RESUME_OVERLAP_BYTES: usize = 16 * 1024;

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

/// Fetches small UTF-8 text (e.g. `latest.json` or `release-notes.zh-CN.json`) using native
/// Windows WinHTTP (0 external crates).
pub fn fetch_text(url: &str, timeout_ms: i32) -> Result<String, String> {
    let mut buf = Vec::new();
    stream_request(url, timeout_ms, &[], None, |ev| {
        if let StreamEvent::Chunk(chunk, _, _) = ev {
            buf.extend_from_slice(chunk);
        }
        Ok(())
    })?;
    String::from_utf8(buf).map_err(|e| format!("响应不是有效 UTF-8: {e}"))
}

/// Streams an installer binary to `dst_path` using native WinHTTP, invoking `on_progress(done, total)`.
#[allow(dead_code)]
pub fn download_file<F>(url: &str, dst_path: &Path, mut on_progress: F) -> Result<u64, String>
where
    F: FnMut(u64, u64),
{
    if !is_https_url(url) {
        return Err("下载地址必须使用 HTTPS".to_string());
    }
    if let Some(parent) = dst_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut file = File::create(dst_path).map_err(|e| format!("无法创建下载临时文件: {e}"))?;
    let mut total_written = 0u64;

    stream_request(url, 30_000, &[], None, |ev| {
        if let StreamEvent::Chunk(chunk, done, total) = ev {
            file.write_all(chunk)
                .map_err(|e| format!("写入下载文件失败: {e}"))?;
            total_written = done;
            on_progress(done, total);
        }
        Ok(())
    })?;

    file.flush().map_err(|e| format!("刷新下载文件失败: {e}"))?;
    Ok(total_written)
}

/// Resumable installer download using a non-executable `.part` checkpoint + `.part.meta`
/// sidecar keyed by `fingerprint`. Supports `Range` / `If-Range` with 16 KiB overlap
/// verification and automatically falls back to a full download when the server does not
/// support partial ranges or the overlap bytes differ.
pub fn download_file_resumable<F>(
    url: &str,
    dst_path: &Path,
    fingerprint: &str,
    expected_size: u64,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<u64, String>
where
    F: FnMut(u64, u64),
{
    if !is_https_url(url) {
        return Err("下载地址必须使用 HTTPS".to_string());
    }
    if let Some(parent) = dst_path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let part_path = part_path_for(dst_path);
    let meta_path = meta_path_for(&part_path);

    let mut resume_state = load_resume_state(&part_path, &meta_path, fingerprint, expected_size);
    let mut tried_resume = false;

    loop {
        let mut extra_headers: Vec<String> = Vec::new();
        let mut expected_overlap: Vec<u8> = Vec::new();
        let mut resume_offset = 0u64;
        let mut existing_len = 0u64;

        if let Some((len, ref etag)) = resume_state {
            if len > 0 && !tried_resume {
                tried_resume = true;
                let overlap_len = (len as usize).min(RESUME_OVERLAP_BYTES);
                resume_offset = len - overlap_len as u64;
                existing_len = len;
                if let Ok(mut f) = File::open(&part_path) {
                    if f.seek(SeekFrom::Start(resume_offset)).is_ok() {
                        let mut tail = vec![0u8; overlap_len];
                        if f.read_exact(&mut tail).is_ok() {
                            expected_overlap = tail;
                            extra_headers.push(format!("Range: bytes={resume_offset}-"));
                            if let Some(tag) = etag.as_deref().filter(|t| is_valid_etag(t)) {
                                extra_headers.push(format!("If-Range: {tag}"));
                            }
                        }
                    }
                }
            }
        }

        let mut writer: Option<File> = None;
        let mut active_partial = false;
        let mut overlap_buf: Vec<u8> = Vec::new();
        let mut overlap_verified = expected_overlap.is_empty();
        let mut written_total = 0u64;
        let mut reported_total = expected_size;
        let mut overlap_mismatch = false;

        let req_res = stream_request(url, 30_000, &extra_headers, cancel_flag, |ev| match ev {
            StreamEvent::Meta(meta) => {
                let partial_ok = meta.status == 206
                    && !extra_headers.is_empty()
                    && content_range_matches(meta.content_range.as_deref(), resume_offset);

                if partial_ok {
                    active_partial = true;
                    written_total = existing_len;
                    if let Some(total) = parse_content_range_total(meta.content_range.as_deref()) {
                        reported_total = total;
                    } else if meta.content_length > 0 {
                        reported_total = resume_offset.saturating_add(meta.content_length);
                    }
                    let mut f = OpenOptions::new()
                        .write(true)
                        .open(&part_path)
                        .map_err(|e| format!("无法打开续传临时文件: {e}"))?;
                    f.seek(SeekFrom::Start(existing_len))
                        .map_err(|e| format!("定位续传偏移失败: {e}"))?;
                    writer = Some(f);
                    save_part_meta(&meta_path, fingerprint, meta.etag.as_deref());
                    on_progress(written_total, reported_total);
                } else {
                    active_partial = false;
                    overlap_verified = true;
                    written_total = 0;
                    if meta.content_length > 0 {
                        reported_total = meta.content_length;
                    }
                    let f = File::create(&part_path)
                        .map_err(|e| format!("无法创建下载临时文件: {e}"))?;
                    writer = Some(f);
                    save_part_meta(&meta_path, fingerprint, meta.etag.as_deref());
                }
                Ok(())
            }
            StreamEvent::Chunk(chunk, _, _) => {
                let Some(f) = writer.as_mut() else {
                    return Err("下载文件句柄未初始化".to_string());
                };
                if active_partial && !overlap_verified {
                    let need = expected_overlap.len().saturating_sub(overlap_buf.len());
                    let take = chunk.len().min(need);
                    overlap_buf.extend_from_slice(&chunk[..take]);
                    if overlap_buf.len() == expected_overlap.len() {
                        if overlap_buf != expected_overlap {
                            overlap_mismatch = true;
                            return Err("续传分段校验不一致".to_string());
                        }
                        overlap_verified = true;
                        let remainder = &chunk[take..];
                        if !remainder.is_empty() {
                            f.write_all(remainder)
                                .map_err(|e| format!("写入续传数据失败: {e}"))?;
                            written_total += remainder.len() as u64;
                            on_progress(written_total, reported_total);
                        }
                    }
                    return Ok(());
                }
                f.write_all(chunk)
                    .map_err(|e| format!("写入下载文件失败: {e}"))?;
                written_total += chunk.len() as u64;
                on_progress(written_total, reported_total);
                Ok(())
            }
        });

        if let Some(mut f) = writer {
            let _ = f.flush();
        }

        match req_res {
            Ok(()) => {
                let _ = fs::remove_file(&meta_path);
                let _ = fs::remove_file(dst_path);
                fs::rename(&part_path, dst_path).map_err(|e| format!("落盘更新安装包失败: {e}"))?;
                return Ok(written_total);
            }
            Err(_) if overlap_mismatch => {
                // Server content changed mid-resume; clear partial checkpoint and retry full GET once.
                let _ = fs::remove_file(&part_path);
                let _ = fs::remove_file(&meta_path);
                resume_state = None;
                continue;
            }
            Err(e) => return Err(e),
        }
    }
}

pub fn part_path_for(dst_path: &Path) -> PathBuf {
    let mut name = dst_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "update-download".into());
    name.push(".part");
    dst_path.with_file_name(name)
}

pub fn meta_path_for(part_path: &Path) -> PathBuf {
    let mut name = part_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "update-download.part".into());
    name.push(".meta");
    part_path.with_file_name(name)
}

fn load_resume_state(
    part_path: &Path,
    meta_path: &Path,
    expected_fingerprint: &str,
    expected_size: u64,
) -> Option<(u64, Option<String>)> {
    let meta_text = fs::read_to_string(meta_path).ok()?;
    let mut lines = meta_text.lines();
    let stored_fp = lines.next()?.trim();
    if stored_fp != expected_fingerprint {
        let _ = fs::remove_file(part_path);
        let _ = fs::remove_file(meta_path);
        return None;
    }
    let etag = lines
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let len = fs::metadata(part_path).ok()?.len();
    if len == 0 || (expected_size > 0 && len >= expected_size) {
        let _ = fs::remove_file(part_path);
        let _ = fs::remove_file(meta_path);
        return None;
    }
    Some((len, etag))
}

fn save_part_meta(meta_path: &Path, fingerprint: &str, etag: Option<&str>) {
    let content = format!("{fingerprint}\n{}\n", etag.unwrap_or(""));
    let _ = fs::write(meta_path, content);
}

fn is_valid_etag(value: &str) -> bool {
    let v = value.trim();
    v.len() >= 2 && v.len() <= 256 && v.starts_with('"') && v.ends_with('"')
}

fn content_range_matches(header: Option<&str>, expected_start: u64) -> bool {
    let Some(h) = header else {
        return false;
    };
    let rest = match h.trim().strip_prefix("bytes ") {
        Some(r) => r.trim(),
        None => return false,
    };
    let Some((start_str, _)) = rest.split_once('-') else {
        return false;
    };
    start_str.trim().parse::<u64>().ok() == Some(expected_start)
}

fn parse_content_range_total(header: Option<&str>) -> Option<u64> {
    let (_, total_str) = header?.trim().split_once('/')?;
    total_str.trim().parse::<u64>().ok()
}

struct ResponseMeta {
    status: u32,
    content_length: u64,
    etag: Option<String>,
    content_range: Option<String>,
}

fn query_header_string(request: *mut core::ffi::c_void, query_flag: u32) -> Option<String> {
    let mut buf = vec![0u16; 512];
    let mut byte_len = (buf.len() * 2) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            query_flag,
            PCWSTR::null(),
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            &mut byte_len,
            std::ptr::null_mut(),
        )
        .is_ok()
    };
    if !ok || byte_len == 0 {
        return None;
    }
    let u16_len = (byte_len as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..u16_len]);
    let trimmed = s.trim_end_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

enum StreamEvent<'a> {
    Meta(&'a ResponseMeta),
    Chunk(&'a [u8], u64, u64),
}

fn stream_request<F>(
    url: &str,
    timeout_ms: i32,
    extra_headers: &[String],
    cancel_flag: Option<&AtomicBool>,
    mut on_event: F,
) -> Result<(), String>
where
    F: FnMut(StreamEvent<'_>) -> Result<(), String>,
{
    if !is_https_url(url) {
        return Err("网络请求地址必须使用 HTTPS".to_string());
    }
    let parsed = crack_url(url)?;
    unsafe {
        let session = WinHttpOpen(
            w!("GlassView-Updater/2.0"),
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

        for hdr in extra_headers {
            let wide: Vec<u16> = hdr.encode_utf16().collect();
            let _ = WinHttpAddRequestHeaders(
                request,
                &wide,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
        }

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

        let content_length = query_header_string(request, WINHTTP_QUERY_CONTENT_LENGTH)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let etag = query_header_string(request, WINHTTP_QUERY_ETAG);
        let content_range = query_header_string(request, WINHTTP_QUERY_CONTENT_RANGE);

        let meta = ResponseMeta {
            status,
            content_length,
            etag,
            content_range,
        };
        on_event(StreamEvent::Meta(&meta))?;

        let mut downloaded = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            if cancel_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
                return Err("已取消更新下载".to_string());
            }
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
            on_event(StreamEvent::Chunk(
                &buf[..read as usize],
                downloaded,
                content_length,
            ))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_range_and_etag_helpers_validate_strictly() {
        assert!(content_range_matches(
            Some("bytes 16384-99999/100000"),
            16384
        ));
        assert!(!content_range_matches(Some("bytes 0-99999/100000"), 16384));
        assert!(!content_range_matches(None, 0));
        assert_eq!(
            parse_content_range_total(Some("bytes 16384-99999/100000")),
            Some(100000)
        );
        assert!(is_valid_etag("\"abc123\""));
        assert!(!is_valid_etag("W/\"weak\""));
        assert!(!is_valid_etag("bare"));
    }
}
