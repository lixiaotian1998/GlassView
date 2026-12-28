use std::cmp::Ordering;

use crate::app::config::UpdateChannel;

#[derive(Clone, Debug)]
pub struct UpdateManifest {
    pub version: String,
    pub pub_date: String,
    pub notes: String,
    pub notes_locales: Vec<String>,
    pub notes_base_url: Option<String>,
    pub notes_signature: Option<String>,
    pub installer_url: String,
    pub mirrors: Vec<String>,
    pub sha256: String,
    pub size_bytes: u64,
    pub signature: Option<String>,
    pub min_windows_build: u32,
    pub portable_url: Option<String>,
    pub portable_sha256: Option<String>,
    pub portable_size_bytes: Option<u64>,
    #[allow(dead_code)]
    pub portable_signature: Option<String>,
}

impl UpdateManifest {
    /// Parses both legacy `latest.json` (inline `notes_zh`) and split `latest-v2.json`
    /// (`notes: ["zh-CN", ...]`, `signature`) without pulling heavy JSON crates.
    pub fn parse_json(raw: &str) -> Result<Self, String> {
        let version =
            extract_str(raw, "version").ok_or_else(|| "更新清单缺少 version 字段".to_string())?;
        if parse_semver(&version).is_none() {
            return Err(format!("更新清单的 version 格式无效: {version}"));
        }
        let pub_date = extract_str(raw, "pub_date").unwrap_or_default();
        let notes = extract_str_unescaped(raw, "notes_zh")
            .or_else(|| extract_str_unescaped(raw, "notes"))
            .unwrap_or_default();
        let notes_locales = extract_str_array(raw, "notes");
        let notes_base_url = extract_str(raw, "notes_base_url");
        let notes_signature = extract_str_unescaped(raw, "notes_signature");

        let installer_scope = extract_object_slice(raw, "installer")
            .or_else(|| extract_object_slice(raw, "windows-x86_64"))
            .unwrap_or(raw);

        let installer_url = extract_str(installer_scope, "url")
            .ok_or_else(|| "更新清单缺少 installer.url 字段".to_string())?;
        let sha256 = extract_str(installer_scope, "sha256")
            .ok_or_else(|| "更新清单缺少 installer.sha256 校验值".to_string())?
            .to_ascii_lowercase();
        let size_bytes = extract_u64(installer_scope, "size_bytes").unwrap_or(0);
        let mirrors = extract_str_array(installer_scope, "mirrors");
        let signature = extract_str_unescaped(installer_scope, "signature")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let min_windows_build = extract_u64(raw, "min_windows_build").unwrap_or(0) as u32;
        let portable_url = extract_str(raw, "portable_url");
        let portable_sha256 = extract_str(raw, "portable_sha256").map(|s| s.to_ascii_lowercase());
        let portable_size_bytes = extract_u64(raw, "portable_size_bytes");
        let portable_signature = extract_str_unescaped(raw, "portable_signature")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        Ok(Self {
            version,
            pub_date,
            notes,
            notes_locales,
            notes_base_url,
            notes_signature,
            installer_url,
            mirrors,
            sha256,
            size_bytes,
            signature,
            min_windows_build,
            portable_url,
            portable_sha256,
            portable_size_bytes,
            portable_signature,
        })
    }

    pub fn all_download_urls(&self) -> Vec<String> {
        let mut urls = vec![self.installer_url.clone()];
        for m in &self.mirrors {
            if !m.is_empty() && !urls.contains(m) {
                urls.push(m.clone());
            }
        }
        urls
    }

    /// Resolves the split `release-notes.<locale>.json` URL when `notes_locales` is populated.
    pub fn split_notes_url(&self, preferred_locale: &str) -> Option<String> {
        if self.notes_locales.is_empty() {
            return None;
        }
        let chosen = self
            .notes_locales
            .iter()
            .find(|l| l.eq_ignore_ascii_case(preferred_locale))
            .or_else(|| {
                self.notes_locales
                    .iter()
                    .find(|l| l.eq_ignore_ascii_case("zh-CN"))
            })
            .or_else(|| self.notes_locales.first())?;
        let base = if let Some(explicit) = self.notes_base_url.as_deref() {
            explicit.trim_end_matches('/').to_string()
        } else {
            let (dir, _) = self.installer_url.rsplit_once('/')?;
            dir.to_string()
        };
        let url = format!("{base}/release-notes.{chosen}.json");
        is_https_url(&url).then_some(url)
    }

    /// Returns a precise reason when the manifest cannot be used safely on this machine.
    #[cfg(test)]
    pub fn validate(&self, current_build: u32) -> Result<(), String> {
        self.validate_for_channel(current_build, UpdateChannel::Stable)
    }

    /// Validates manifest fields and channel eligibility (Stable strictly rejects prereleases).
    pub fn validate_for_channel(
        &self,
        current_build: u32,
        channel: UpdateChannel,
    ) -> Result<(), String> {
        if parse_semver(&self.version).is_none() {
            return Err("更新清单版本号格式无效".to_string());
        }
        if channel == UpdateChannel::Stable && is_prerelease(&self.version) {
            return Err(format!("稳定版通道不接受预发布版本 ({})", self.version));
        }
        if !is_https_url(&self.installer_url) {
            return Err("更新清单的安装包地址必须使用 HTTPS".to_string());
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("更新清单的 SHA-256 校验值格式无效".to_string());
        }
        if self.size_bytes == 0 {
            return Err("更新清单缺少有效的安装包大小".to_string());
        }
        if self.min_windows_build > 0 && current_build > 0 && current_build < self.min_windows_build
        {
            return Err(format!(
                "当前 Windows build {} 低于此版本要求的最低 build {}",
                current_build, self.min_windows_build
            ));
        }
        for mirror in &self.mirrors {
            if !mirror.is_empty() && !is_https_url(mirror) {
                return Err("更新镜像地址必须使用 HTTPS".to_string());
            }
        }
        if let Some(base) = &self.notes_base_url {
            if !is_https_url(base) {
                return Err("更新说明地址必须使用 HTTPS".to_string());
            }
        }
        if let Some(url) = &self.portable_url {
            if !is_https_url(url) {
                return Err("便携包下载地址必须使用 HTTPS".to_string());
            }
            let hash_ok = self
                .portable_sha256
                .as_deref()
                .map(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                .unwrap_or(false);
            if !hash_ok || self.portable_size_bytes.unwrap_or(0) == 0 {
                return Err("更新清单的便携包校验信息不完整".to_string());
            }
        } else if self.portable_sha256.is_some() || self.portable_size_bytes.is_some() {
            return Err("更新清单缺少便携包下载地址".to_string());
        }
        Ok(())
    }
}

pub fn is_https_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    if lower.chars().any(char::is_whitespace) {
        return false;
    }
    let Some(rest) = lower.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<PreId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PreId {
    Numeric(u64),
    AlphaNum(String),
}

impl Ord for PreId {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (PreId::Numeric(a), PreId::Numeric(b)) => a.cmp(b),
            (PreId::Numeric(_), PreId::AlphaNum(_)) => Ordering::Less,
            (PreId::AlphaNum(_), PreId::Numeric(_)) => Ordering::Greater,
            (PreId::AlphaNum(a), PreId::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                        let ord = a.cmp(b);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver(raw: &str) -> Option<SemVer> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    if clean.is_empty() {
        return None;
    }
    let without_build = clean.split('+').next().unwrap_or(clean);
    let (core_str, pre_str) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core_str.split('.');
    let major = parse_core_num(parts.next()?)?;
    let minor = parse_core_num(parts.next()?)?;
    let patch = parse_core_num(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    let mut pre = Vec::new();
    if let Some(pre_raw) = pre_str {
        if pre_raw.is_empty() {
            return None;
        }
        for seg in pre_raw.split('.') {
            if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return None;
            }
            if seg.bytes().all(|b| b.is_ascii_digit()) {
                if seg.len() > 1 && seg.starts_with('0') {
                    return None;
                }
                pre.push(PreId::Numeric(seg.parse::<u64>().ok()?));
            } else {
                pre.push(PreId::AlphaNum(seg.to_string()));
            }
        }
    }
    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

fn parse_core_num(seg: &str) -> Option<u64> {
    if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if seg.len() > 1 && seg.starts_with('0') {
        return None;
    }
    seg.parse::<u64>().ok()
}

pub fn is_prerelease(version: &str) -> bool {
    parse_semver(version).is_some_and(|v| !v.pre.is_empty())
}

pub fn compare_semver(left: &str, right: &str) -> Option<Ordering> {
    Some(parse_semver(left)?.cmp(&parse_semver(right)?))
}

/// Returns `true` if `candidate` is strictly newer than `current` using full SemVer 2.0
/// precedence (including prerelease identifiers such as `0.4.0-beta.2 > 0.4.0-beta.1` and
/// `0.4.0 > 0.4.0-beta.2`).
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    matches!(compare_semver(candidate, current), Some(Ordering::Greater))
}

fn extract_object_slice<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let rest = find_val(s, key)?.strip_prefix('{')?;
    let bytes = rest.as_bytes();
    let mut depth = 1usize;
    let mut in_str = false;
    let mut escaped = false;
    for (idx, &b) in bytes.iter().enumerate() {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&rest[..idx]);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_val<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let mut search_from = 0usize;
    while let Some(pos) = s[search_from..].find(&pat) {
        let abs = search_from + pos + pat.len();
        let after = s[abs..].trim_start();
        if let Some(val) = after.strip_prefix(':') {
            return Some(val.trim_start());
        }
        search_from = abs;
    }
    None
}

fn extract_str(s: &str, key: &str) -> Option<String> {
    let rest = find_val(s, key)?.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn extract_str_unescaped(s: &str, key: &str) -> Option<String> {
    let rest = find_val(s, key)?.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    Some(out)
}

fn extract_u64(s: &str, key: &str) -> Option<u64> {
    let rest = find_val(s, key)?;
    let rest = rest.trim_start_matches('-');
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse::<u64>().ok()
}

fn extract_str_array(s: &str, key: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(rest) = find_val(s, key).and_then(|r| r.strip_prefix('[')) else {
        return out;
    };
    let Some(end) = rest.find(']') else {
        return out;
    };
    let slice = &rest[..end];
    let mut pos = 0;
    while let Some(q1) = slice[pos..].find('"') {
        let start = pos + q1 + 1;
        let Some(q2) = slice[start..].find('"') else {
            break;
        };
        out.push(slice[start..start + q2].to_string());
        pos = start + q2 + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_supports_prereleases_and_manifest_parsing() {
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.1.0", "v1.0.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("1.2.0", "1.1.9"));
        // Prerelease precedence
        assert!(is_newer_version("0.3.1", "0.4.0-beta.1"));
        assert!(is_newer_version("0.4.0-beta.1", "0.4.0-beta.2"));
        assert!(is_newer_version("0.4.0-beta.2", "0.4.0-beta.10"));
        assert!(is_newer_version("0.4.0-beta.10", "0.4.0"));
        assert!(!is_newer_version("0.4.0", "0.4.0-beta.1"));
        assert!(is_prerelease("0.4.0-beta.1"));
        assert!(!is_prerelease("0.4.0"));

        let json = r#"{
          "version": "0.4.0",
          "pub_date": "2026-12-28T06:00:00Z",
          "notes_zh": "• 新增特性 A\n• 修复问题 B",
          "notes": ["zh-CN", "en-US"],
          "min_windows_build": 18362,
          "installer": {
            "url": "https://github.com/lixiaotian1998/GlassView/releases/download/v0.4.0/GlassViewSetup-0.4.0-x64.exe",
            "mirrors": ["https://mirror.example.com/GlassViewSetup.exe"],
            "sha256": "0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef",
            "size_bytes": 2450000,
            "signature": "dW50cnVzdGVk"
          },
          "portable_url": "https://example.com/GlassView-portable.zip",
          "portable_sha256": "0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef",
          "portable_size_bytes": 123456,
          "portable_signature": "cG9ydGFibGU="
        }"#;
        let m = UpdateManifest::parse_json(json).expect("manifest should parse");
        assert_eq!(m.version, "0.4.0");
        assert_eq!(m.pub_date, "2026-12-28T06:00:00Z");
        assert!(m.notes.contains("新增特性 A"));
        assert_eq!(m.notes_locales, vec!["zh-CN", "en-US"]);
        assert_eq!(
            m.split_notes_url("zh-CN").as_deref(),
            Some("https://github.com/lixiaotian1998/GlassView/releases/download/v0.4.0/release-notes.zh-CN.json")
        );
        assert_eq!(m.signature.as_deref(), Some("dW50cnVzdGVk"));
        assert_eq!(m.portable_signature.as_deref(), Some("cG9ydGFibGU="));
        assert_eq!(m.size_bytes, 2450000);
        assert_eq!(m.all_download_urls().len(), 2);
        assert_eq!(m.min_windows_build, 18362);
    }

    #[test]
    fn manifest_validation_rejects_insecure_incomplete_and_wrong_channel() {
        let valid = r#"{
          "version": "0.3.0",
          "min_windows_build": 18362,
          "installer": {
            "url": "https://example.com/GlassViewSetup.exe",
            "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "size_bytes": 100
          }
        }"#;
        let m = UpdateManifest::parse_json(valid).expect("manifest should parse");
        assert!(m.validate(19045).is_ok());
        assert!(
            m.validate(17763).is_err(),
            "old Windows build must be rejected"
        );

        let beta = valid.replace("0.3.0", "0.4.0-beta.1");
        let bm = UpdateManifest::parse_json(&beta).expect("beta manifest should parse");
        assert!(
            bm.validate_for_channel(19045, UpdateChannel::Stable)
                .is_err(),
            "stable channel must reject prereleases"
        );
        assert!(
            bm.validate_for_channel(19045, UpdateChannel::Beta).is_ok(),
            "beta channel accepts prereleases"
        );

        let insecure = valid.replace("https://example.com", "http://example.com");
        let m = UpdateManifest::parse_json(&insecure).expect("manifest should parse");
        assert!(
            m.validate(19045).is_err(),
            "HTTP download URLs are rejected"
        );

        let bad_hash = valid.replace(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "not-a-hash",
        );
        let m = UpdateManifest::parse_json(&bad_hash).expect("manifest should parse");
        assert!(m.validate(19045).is_err(), "malformed hash is rejected");

        assert!(is_https_url("https://example.com/latest.json"));
        assert!(!is_https_url("http://example.com/latest.json"));
        assert!(!is_https_url("https://"));
        assert!(!is_https_url("https:///latest.json"));
        assert!(!is_https_url("https://example.com/latest json"));
    }
}
