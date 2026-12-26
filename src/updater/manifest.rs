#[derive(Clone, Debug)]
pub struct UpdateManifest {
    pub version: String,
    pub notes: String,
    pub installer_url: String,
    pub mirrors: Vec<String>,
    pub sha256: String,
    pub size_bytes: u64,
}

impl UpdateManifest {
    /// Parses the generic HTTPS `latest.json` update manifest without pulling heavy JSON crates.
    pub fn parse_json(raw: &str) -> Result<Self, String> {
        let version = extract_str(raw, "version")
            .ok_or_else(|| "更新清单缺少 version 字段".to_string())?;
        let notes = extract_str_unescaped(raw, "notes_zh")
            .or_else(|| extract_str_unescaped(raw, "notes"))
            .unwrap_or_else(|| "包含性能优化与体验改进。".to_string());
        let installer_url = extract_str(raw, "url")
            .ok_or_else(|| "更新清单缺少 installer.url 字段".to_string())?;
        let sha256 = extract_str(raw, "sha256")
            .ok_or_else(|| "更新清单缺少 installer.sha256 校验值".to_string())?
            .to_ascii_lowercase();
        let size_bytes = extract_u64(raw, "size_bytes").unwrap_or(0);
        let mirrors = extract_str_array(raw, "mirrors");

        Ok(Self {
            version,
            notes,
            installer_url,
            mirrors,
            sha256,
            size_bytes,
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
          "installer": {
            "url": "https://example.com/GlassViewSetup.exe",
            "mirrors": ["https://mirror.example.com/GlassViewSetup.exe"],
            "sha256": "ABCDEF0123456789",
            "size_bytes": 2450000
          }
        }"#;
        let m = UpdateManifest::parse_json(json).expect("manifest should parse");
        assert_eq!(m.version, "0.2.0");
        assert!(m.notes.contains("新增特性 A"));
        assert_eq!(m.sha256, "abcdef0123456789");
        assert_eq!(m.size_bytes, 2450000);
        assert_eq!(m.all_download_urls().len(), 2);
    }
}
