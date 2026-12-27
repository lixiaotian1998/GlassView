#[derive(Clone, Debug)]
pub struct UpdateManifest {
    pub version: String,
    pub notes: String,
    pub installer_url: String,
    pub mirrors: Vec<String>,
    pub sha256: String,
    pub size_bytes: u64,
    pub min_windows_build: u32,
    pub portable_url: Option<String>,
    pub portable_sha256: Option<String>,
    pub portable_size_bytes: Option<u64>,
}

impl UpdateManifest {
    /// Parses the generic HTTPS `latest.json` update manifest without pulling heavy JSON crates.
    pub fn parse_json(raw: &str) -> Result<Self, String> {
        let version =
            extract_str(raw, "version").ok_or_else(|| "更新清单缺少 version 字段".to_string())?;
        let notes = extract_str_unescaped(raw, "notes_zh")
            .or_else(|| extract_str_unescaped(raw, "notes"))
            .unwrap_or_else(|| "包含性能优化与体验改进。".to_string());
        let installer_url =
            extract_str(raw, "url").ok_or_else(|| "更新清单缺少 installer.url 字段".to_string())?;
        let sha256 = extract_str(raw, "sha256")
            .ok_or_else(|| "更新清单缺少 installer.sha256 校验值".to_string())?
            .to_ascii_lowercase();
        let size_bytes = extract_u64(raw, "size_bytes").unwrap_or(0);
        let mirrors = extract_str_array(raw, "mirrors");
        let min_windows_build = extract_u64(raw, "min_windows_build").unwrap_or(0) as u32;
        let portable_url = extract_str(raw, "portable_url");
        let portable_sha256 = extract_str(raw, "portable_sha256").map(|s| s.to_ascii_lowercase());
        let portable_size_bytes = extract_u64(raw, "portable_size_bytes");

        Ok(Self {
            version,
            notes,
            installer_url,
            mirrors,
            sha256,
            size_bytes,
            min_windows_build,
            portable_url,
            portable_sha256,
            portable_size_bytes,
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

    /// Returns a precise reason when the manifest cannot be used safely on this machine.
    pub fn validate(&self, current_build: u32) -> Result<(), String> {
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
    lower.starts_with("https://") && lower.len() > "https://".len()
}

/// Returns `true` if `candidate` is strictly newer than `current` (standard SemVer `major.minor.patch`).
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let parse = |s: &str| -> (u32, u32, u32) {
        let clean = s.trim().trim_start_matches(['v', 'V']);
        let main = clean.split('-').next().unwrap_or(clean);
        let mut parts = main.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        )
    };
    parse(candidate) > parse(current)
}

fn find_val<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let start = s.find(&pat)? + pat.len();
    Some(s[start..].trim_start().strip_prefix(':')?.trim_start())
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
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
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
    fn semver_comparison_and_manifest_parsing() {
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.1.0", "v1.0.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("1.2.0", "1.1.9"));

        let json = r#"{
          "version": "0.2.0",
          "notes_zh": "• 新增特性 A\n• 修复问题 B",
          "min_windows_build": 18362,
          "installer": {
            "url": "https://example.com/GlassViewSetup.exe",
            "mirrors": ["https://mirror.example.com/GlassViewSetup.exe"],
            "sha256": "ABCDEF0123456789",
            "size_bytes": 2450000
          },
          "portable_url": "https://example.com/GlassView-portable.zip",
          "portable_sha256": "0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef",
          "portable_size_bytes": 123456
        }"#;
        let m = UpdateManifest::parse_json(json).expect("manifest should parse");
        assert_eq!(m.version, "0.2.0");
        assert!(m.notes.contains("新增特性 A"));
        assert_eq!(m.sha256, "abcdef0123456789");
        assert_eq!(m.size_bytes, 2450000);
        assert_eq!(m.all_download_urls().len(), 2);
        assert_eq!(m.min_windows_build, 18362);
        assert_eq!(
            m.portable_url.as_deref(),
            Some("https://example.com/GlassView-portable.zip")
        );
        assert_eq!(m.portable_size_bytes, Some(123456));
    }

    #[test]
    fn manifest_validation_rejects_insecure_and_incomplete_entries() {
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
    }
}
