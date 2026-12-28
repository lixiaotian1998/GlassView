//! Structured release-notes parsing and serialization.
//!
//! Supports three sources with a unified structured schema for the in-app release notes
//! reader (used for available-update modal, post-update "What's New" modal, and Settings ->
//! "查看本版本更新"):
//! 1. Signed split `release-notes.<locale>.json` (Argus-style `{ releaseNotes, signature }`)
//! 2. Embedded `CHANGELOG.md` (always available offline for current-version notes & fallback)
//! 3. Legacy inline `notes_zh` Markdown string from `latest.json`

use std::cmp::Ordering;

use super::manifest::compare_semver;

pub const EMBEDDED_CHANGELOG_MD: &str = include_str!("../../CHANGELOG.md");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseNoteItem {
    pub label: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseSection {
    /// Semantic kind: "breaking" | "upgrade" | "feature" | "fix" | "perf" | "other"
    pub kind: &'static str,
    pub title: String,
    pub items: Vec<ReleaseNoteItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionNotes {
    pub version: String,
    pub date: String,
    pub summary: String,
    pub sections: Vec<ReleaseSection>,
}

/// Extracted envelope from a split `release-notes.<locale>.json` file.
#[derive(Clone, Debug)]
pub struct SplitReleaseNotesEnvelope {
    /// Exact raw string signed by Ed25519 (the `releaseNotes` JSON field unescaped).
    pub signed_payload: String,
    pub signature: Option<String>,
    pub version: String,
    pub releases: Vec<VersionNotes>,
}

/// Parses a full `CHANGELOG.md` into newest-first structured `VersionNotes`.
pub fn parse_changelog_markdown(md: &str) -> Vec<VersionNotes> {
    let mut versions = Vec::new();
    let mut current_ver: Option<(String, String)> = None;
    let mut current_lines: Vec<&str> = Vec::new();

    for line in md.lines() {
        if let Some((ver, date)) = parse_version_heading(line) {
            if let Some((prev_ver, prev_date)) = current_ver.take() {
                versions.push(parse_single_version_markdown(
                    &prev_ver,
                    &prev_date,
                    &current_lines.join("\n"),
                ));
                current_lines.clear();
            }
            current_ver = Some((ver, date));
        } else if current_ver.is_some() {
            current_lines.push(line);
        }
    }
    if let Some((prev_ver, prev_date)) = current_ver {
        versions.push(parse_single_version_markdown(
            &prev_ver,
            &prev_date,
            &current_lines.join("\n"),
        ));
    }
    versions
}

/// Parses a single version's Markdown body (e.g. `### 新功能`, `- **标签**：正文`).
pub fn parse_single_version_markdown(version: &str, date: &str, body: &str) -> VersionNotes {
    let mut summary_lines: Vec<String> = Vec::new();
    let mut sections: Vec<ReleaseSection> = Vec::new();
    let mut current_section: Option<ReleaseSection> = None;

    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("### ") {
            if let Some(sec) = current_section.take() {
                if !sec.items.is_empty() {
                    sections.push(sec);
                }
            }
            let title = heading.trim().to_string();
            let kind = classify_section(&title);
            current_section = Some(ReleaseSection {
                kind,
                title,
                items: Vec::new(),
            });
            continue;
        }
        if let Some(bullet) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
        {
            let item = parse_bullet_item(bullet.trim());
            if let Some(sec) = current_section.as_mut() {
                sec.items.push(item);
            } else {
                let kind = infer_item_kind(&item);
                let title = default_section_title(kind).to_string();
                if let Some(last) = sections.last_mut().filter(|s| s.kind == kind) {
                    last.items.push(item);
                } else {
                    sections.push(ReleaseSection {
                        kind,
                        title,
                        items: vec![item],
                    });
                }
            }
            continue;
        }
        // Plain intro paragraph before the first heading/bullet becomes the version summary.
        if current_section.is_none() && sections.is_empty() && !trimmed.starts_with('#') {
            summary_lines.push(trimmed.to_string());
        }
    }
    if let Some(sec) = current_section {
        if !sec.items.is_empty() {
            sections.push(sec);
        }
    }

    VersionNotes {
        version: version.trim().trim_start_matches(['v', 'V']).to_string(),
        date: date.trim().to_string(),
        summary: summary_lines.join(" "),
        sections,
    }
}

/// Parses an Argus-compatible split `release-notes.<locale>.json` document:
/// `{ "releaseNotes": "{\"version\":\"...\",\"locale\":\"...\",\"releases\":[{\"version\":\"...\",\"date\":\"...\",\"notes\":\"...\"}]}", "signature": "..." }`
pub fn parse_split_release_notes_json(raw: &str) -> Result<SplitReleaseNotesEnvelope, String> {
    let signed_payload = extract_json_str_unescaped(raw, "releaseNotes")
        .ok_or_else(|| "更新说明文件缺少 releaseNotes 字段".to_string())?;
    let signature = extract_json_str_unescaped(raw, "signature")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let version = extract_json_str_unescaped(&signed_payload, "version").unwrap_or_default();
    let mut releases = Vec::new();
    if let Some(arr) = extract_array_slice(&signed_payload, "releases") {
        for obj in iter_json_objects(arr) {
            let Some(v) = extract_json_str_unescaped(obj, "version") else {
                continue;
            };
            let date = extract_json_str_unescaped(obj, "date").unwrap_or_default();
            let notes = extract_json_str_unescaped(obj, "notes").unwrap_or_default();
            releases.push(parse_single_version_markdown(&v, &date, &notes));
        }
    }
    if releases.is_empty() {
        return Err("更新说明文件未包含任何版本条目".to_string());
    }

    Ok(SplitReleaseNotesEnvelope {
        signed_payload,
        signature,
        version,
        releases,
    })
}

/// Filters versions strictly newer than `from_exclusive` and at most `to_inclusive`,
/// ordered newest first.
pub fn filter_version_range(
    all: &[VersionNotes],
    from_exclusive: Option<&str>,
    to_inclusive: &str,
) -> Vec<VersionNotes> {
    let mut out: Vec<VersionNotes> = all
        .iter()
        .filter(|v| {
            let le_to = matches!(
                compare_semver(&v.version, to_inclusive),
                Some(Ordering::Less | Ordering::Equal)
            );
            let gt_from = match from_exclusive {
                Some(from) if !from.is_empty() => {
                    matches!(compare_semver(&v.version, from), Some(Ordering::Greater))
                }
                _ => true,
            };
            le_to && gt_from
        })
        .cloned()
        .collect();
    out.sort_by(|a, b| {
        compare_semver(&b.version, &a.version).unwrap_or_else(|| b.version.cmp(&a.version))
    });
    out
}

/// Returns structured notes from the embedded `CHANGELOG.md` for `(from_exclusive, to_inclusive]`.
pub fn embedded_notes_for_range(
    from_exclusive: Option<&str>,
    to_inclusive: &str,
) -> Vec<VersionNotes> {
    let all = parse_changelog_markdown(EMBEDDED_CHANGELOG_MD);
    let filtered = filter_version_range(&all, from_exclusive, to_inclusive);
    if !filtered.is_empty() {
        return filtered;
    }
    embedded_notes_for_version(to_inclusive)
}

/// Returns the single matching version (or latest embedded entry) from `CHANGELOG.md`.
pub fn embedded_notes_for_version(version: &str) -> Vec<VersionNotes> {
    let all = parse_changelog_markdown(EMBEDDED_CHANGELOG_MD);
    let clean = version.trim().trim_start_matches(['v', 'V']);
    if let Some(found) = all.iter().find(|v| v.version == clean) {
        return vec![found.clone()];
    }
    all.into_iter().take(1).collect()
}

/// Serializes `VersionNotes` slice into compact JSON safe to embed inside a JS payload.
pub fn serialize_releases_json(releases: &[VersionNotes]) -> String {
    let mut out = String::from("[");
    for (ri, rel) in releases.iter().enumerate() {
        if ri > 0 {
            out.push(',');
        }
        out.push_str("{\"version\":\"");
        push_json_escaped(&mut out, &rel.version);
        out.push_str("\",\"date\":\"");
        push_json_escaped(&mut out, &rel.date);
        out.push_str("\",\"summary\":\"");
        push_json_escaped(&mut out, &rel.summary);
        out.push_str("\",\"sections\":[");
        for (si, sec) in rel.sections.iter().enumerate() {
            if si > 0 {
                out.push(',');
            }
            out.push_str("{\"kind\":\"");
            out.push_str(sec.kind);
            out.push_str("\",\"title\":\"");
            push_json_escaped(&mut out, &sec.title);
            out.push_str("\",\"items\":[");
            for (ii, item) in sec.items.iter().enumerate() {
                if ii > 0 {
                    out.push(',');
                }
                out.push_str("{\"label\":");
                match &item.label {
                    Some(lbl) => {
                        out.push('"');
                        push_json_escaped(&mut out, lbl);
                        out.push('"');
                    }
                    None => out.push_str("null"),
                }
                out.push_str(",\"text\":\"");
                push_json_escaped(&mut out, &item.text);
                out.push_str("\"}");
            }
            out.push_str("]}");
        }
        out.push_str("]}");
    }
    out.push(']');
    out
}

fn parse_version_heading(line: &str) -> Option<(String, String)> {
    let rest = line.trim().strip_prefix("## ")?.trim();
    if rest.is_empty() {
        return None;
    }
    let (ver_part, tail) = if let Some(inner) = rest.strip_prefix('[') {
        let close = inner.find(']')?;
        let ver = inner[..close].trim();
        let after = inner[close + 1..].trim();
        // Skip optional Markdown compare link `](https://...)`
        let after_link = if let Some(link_rest) = after.strip_prefix('(') {
            match link_rest.find(')') {
                Some(end) => link_rest[end + 1..].trim(),
                None => after,
            }
        } else {
            after
        };
        (ver, after_link)
    } else {
        let mut split = rest.splitn(2, char::is_whitespace);
        (
            split.next().unwrap_or(""),
            split.next().unwrap_or("").trim(),
        )
    };

    let clean_ver = ver_part.trim().trim_start_matches(['v', 'V']);
    super::manifest::compare_semver(clean_ver, clean_ver)?;
    let date = tail
        .trim_start_matches(['-', '–', '—', '·', ' '])
        .trim()
        .to_string();
    Some((clean_ver.to_string(), date))
}

fn parse_bullet_item(line: &str) -> ReleaseNoteItem {
    // Match `**Label**：text` or `**Label**: text`
    if let Some(rest) = line.strip_prefix("**") {
        if let Some(end_bold) = rest.find("**") {
            let label = rest[..end_bold].trim();
            let after = rest[end_bold + 2..].trim_start();
            if let Some(body) = after.strip_prefix('：').or_else(|| after.strip_prefix(':')) {
                let body = body.trim();
                if !label.is_empty() && !body.is_empty() {
                    return ReleaseNoteItem {
                        label: Some(label.to_string()),
                        text: strip_md_inline(body),
                    };
                }
            }
        }
    }
    // Also recognize plain `标签：正文` when label is short (<= 14 chars, no spaces/punctuation)
    if let Some((lhs, rhs)) = line.split_once('：') {
        let l = lhs.trim();
        let r = rhs.trim();
        let l_chars = l.chars().count();
        if (2..=14).contains(&l_chars)
            && !l.contains(' ')
            && !l.contains('，')
            && !l.contains('。')
            && !r.is_empty()
        {
            return ReleaseNoteItem {
                label: Some(strip_md_inline(l)),
                text: strip_md_inline(r),
            };
        }
    }
    ReleaseNoteItem {
        label: None,
        text: strip_md_inline(line),
    }
}

fn strip_md_inline(s: &str) -> String {
    // Keep readable plain text while stripping backticks and markdown link URLs `[text](url)` -> `text`
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(close_b) = chars[i + 1..].iter().position(|&c| c == ']') {
                let close_b = i + 1 + close_b;
                if close_b + 1 < chars.len() && chars[close_b + 1] == '(' {
                    if let Some(close_p) = chars[close_b + 2..].iter().position(|&c| c == ')') {
                        for &c in &chars[i + 1..close_b] {
                            if c != '`' {
                                out.push(c);
                            }
                        }
                        i = close_b + 2 + close_p + 1;
                        continue;
                    }
                }
            }
        }
        if chars[i] != '`' {
            out.push(chars[i]);
        }
        i += 1;
    }
    out
}

fn classify_section(title: &str) -> &'static str {
    let lower = title.to_ascii_lowercase();
    if title.contains("破坏") || lower.contains("breaking") {
        "breaking"
    } else if title.contains("升级") || title.contains("迁移") || lower.contains("upgrade") {
        "upgrade"
    } else if title.contains("修复") || title.contains("缺陷") || lower.contains("fix") {
        "fix"
    } else if title.contains("性能") || title.contains("稳定") || lower.contains("perf") {
        "perf"
    } else if title.contains("其他")
        || title.contains("工程")
        || title.contains("发布")
        || lower.contains("other")
        || lower.contains("chore")
    {
        "other"
    } else {
        "feature"
    }
}

fn infer_item_kind(item: &ReleaseNoteItem) -> &'static str {
    let head = item.label.as_deref().unwrap_or(&item.text);
    if head.starts_with("修复") || head.contains("问题") || item.text.starts_with("修复") {
        "fix"
    } else if head.contains("性能") || head.contains("优化") {
        "perf"
    } else {
        "feature"
    }
}

fn default_section_title(kind: &str) -> &'static str {
    match kind {
        "breaking" => "破坏性变更",
        "upgrade" => "升级提示",
        "feature" => "新功能",
        "fix" => "修复",
        "perf" => "性能与稳定性",
        _ => "其他",
    }
}

fn push_json_escaped(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
}

fn find_json_val<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let mut from = 0usize;
    while let Some(pos) = s[from..].find(&pat) {
        let abs = from + pos + pat.len();
        let after = s[abs..].trim_start();
        if let Some(val) = after.strip_prefix(':') {
            return Some(val.trim_start());
        }
        from = abs;
    }
    None
}

fn extract_json_str_unescaped(s: &str, key: &str) -> Option<String> {
    let rest = find_json_val(s, key)?.strip_prefix('"')?;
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
    None
}

fn extract_array_slice<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let rest = find_json_val(s, key)?.strip_prefix('[')?;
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
            b'[' => depth += 1,
            b']' => {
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

fn iter_json_objects(arr: &str) -> Vec<&str> {
    let mut objs = Vec::new();
    let bytes = arr.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;
    let mut depth = 0usize;
    let mut start = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => {
                if depth == 0 {
                    start = i + 1;
                }
                depth += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    objs.push(&arr[start..i]);
                }
            }
            _ => {}
        }
        i += 1;
    }
    objs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_embedded_changelog_and_filters_version_ranges() {
        let parsed = parse_changelog_markdown(EMBEDDED_CHANGELOG_MD);
        assert!(parsed.len() >= 4, "CHANGELOG.md should contain releases");
        assert!(parsed.iter().any(|v| v.version == "0.3.1"));
        assert!(parsed.iter().any(|v| v.version == "0.3.0"));

        let span = filter_version_range(&parsed, Some("0.2.1"), "0.3.1");
        let vers: Vec<&str> = span.iter().map(|v| v.version.as_str()).collect();
        assert_eq!(vers, vec!["0.3.1", "0.3.0", "0.2.2"]);
    }

    #[test]
    fn parses_argus_style_heading_categories_and_labels() {
        let md = "\
## [0.4.0](https://github.com/lixiaotian1998/GlassView/compare/v0.3.1...v0.4.0) - 2026-12-28

本版本升级了更新体验与双栏设置页。

### 破坏性变更

- **配置格式**：旧字段自动迁移。

### 新功能

- **双通道更新**：支持稳定版与测试版切换。

### 修复

- 修复首次保存画布残留问题。
";
        let list = parse_changelog_markdown(md);
        assert_eq!(list.len(), 1);
        let r = &list[0];
        assert_eq!(r.version, "0.4.0");
        assert_eq!(r.date, "2026-12-28");
        assert!(r.summary.contains("双栏设置页"));
        assert_eq!(r.sections.len(), 3);
        assert_eq!(r.sections[0].kind, "breaking");
        assert_eq!(r.sections[0].items[0].label.as_deref(), Some("配置格式"));
        assert_eq!(r.sections[1].kind, "feature");
        assert_eq!(r.sections[1].items[0].label.as_deref(), Some("双通道更新"));
        assert_eq!(r.sections[2].kind, "fix");
        assert_eq!(r.sections[2].items[0].label, None);
    }

    #[test]
    fn parses_split_release_notes_envelope_and_serializes_json() {
        let raw = r####"{"releaseNotes":"{\"version\":\"0.4.0\",\"locale\":\"zh-CN\",\"releases\":[{\"version\":\"0.4.0\",\"date\":\"2026-12-28\",\"notes\":\"### 新功能\\n- **双栏设置页**：全新布局。\"}]}","signature":"dW50cnVzdGVk"}"####;
        let env = parse_split_release_notes_json(raw).expect("envelope parses");
        assert_eq!(env.version, "0.4.0");
        assert_eq!(env.signature.as_deref(), Some("dW50cnVzdGVk"));
        assert_eq!(env.releases.len(), 1);
        assert_eq!(
            env.releases[0].sections[0].items[0].label.as_deref(),
            Some("双栏设置页")
        );

        let js = serialize_releases_json(&env.releases);
        assert!(js.contains("\"version\":\"0.4.0\""));
        assert!(js.contains("\"kind\":\"feature\""));
        assert!(js.contains("\"label\":\"双栏设置页\""));
    }
}
