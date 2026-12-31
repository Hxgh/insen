#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetKind {
    MacAppTarGz,
    MacDmg,
    WindowsNsis,
    WindowsMsi,
}

pub fn candidate(current: [u64; 3], latest: [u64; 3], prerelease: bool, compatible: bool) -> bool {
    !prerelease && compatible && latest > current
}

#[allow(dead_code)]
pub fn install<E>(
    payload: &[u8],
    verify: impl FnOnce(&[u8]) -> Result<(), E>,
    apply: impl FnOnce(&[u8]) -> Result<(), E>,
) -> Result<(), E> {
    verify(payload)?;
    apply(payload)
}

pub fn parse_semver(raw: &str) -> Option<([u64; 3], bool)> {
    fn identifiers(text: &str, prerelease: bool) -> bool {
        text.split('.').all(|id| {
            !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !(prerelease
                    && id.len() > 1
                    && id.starts_with('0')
                    && id.bytes().all(|b| b.is_ascii_digit()))
        })
    }
    let trimmed = raw.trim();
    let version = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    let without_build = match version.split_once('+') {
        Some((v, build)) if identifiers(build, false) => v,
        Some(_) => return None,
        None => version,
    };
    let (core, prerelease) = match without_build.split_once('-') {
        Some((c, pre)) if identifiers(pre, true) => (c, true),
        Some(_) => return None,
        None => (without_build, false),
    };
    let mut parts = core.split('.');
    let mut number = || {
        let part = parts.next()?;
        if part.len() > 1 && part.starts_with('0') {
            return None;
        }
        part.parse::<u64>().ok()
    };
    let version = [number()?, number()?, number()?];
    if parts.next().is_some() {
        return None;
    }
    Some((version, prerelease))
}

pub fn parse_semver_triplet(raw: &str) -> Option<[u64; 3]> {
    parse_semver(raw).and_then(|(ver, pre)| (!pre).then_some(ver))
}

pub fn is_valid_sha256_hex(raw: &str) -> bool {
    let s = raw.trim();
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn parse_sha256_digest(digest: &str) -> Option<String> {
    let trimmed = digest.trim();
    let hex = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    is_valid_sha256_hex(hex).then(|| hex.to_ascii_lowercase())
}

pub fn parse_sha256_sums(text: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.trim();
    if target.is_empty() {
        return None;
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(rest) = parts.next() else {
            continue;
        };
        let file = rest.trim_start_matches('*');
        let file_base = file.rsplit(['/', '\\']).next().unwrap_or(file);
        if (file == target || file_base == target) && is_valid_sha256_hex(hash) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn is_allowed_github_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return false;
    }
    matches!(
        authority.to_ascii_lowercase().as_str(),
        "github.com"
            | "api.github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "github-releases.githubusercontent.com"
            | "codeload.github.com"
    )
}

pub fn url_origin(url: &str) -> Option<&str> {
    let scheme_end = url.find("://")?;
    let after_scheme = &url[scheme_end + 3..];
    if after_scheme.is_empty() || after_scheme.starts_with('/') {
        return None;
    }
    let auth_end = after_scheme
        .find(['/', '?', '#'])
        .map(|i| scheme_end + 3 + i)
        .unwrap_or(url.len());
    Some(&url[..auth_end])
}

pub fn classify_asset_name(name: &str) -> Option<AssetKind> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".app.tar.gz") {
        Some(AssetKind::MacAppTarGz)
    } else if lower.ends_with(".dmg") {
        Some(AssetKind::MacDmg)
    } else if lower.ends_with(".exe") {
        Some(AssetKind::WindowsNsis)
    } else if lower.ends_with(".msi") {
        Some(AssetKind::WindowsMsi)
    } else {
        None
    }
}

pub fn arch_match_score(name: &str, target_arch: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    let has_arm64 = contains_arch_token(&lower, "aarch64") || contains_arch_token(&lower, "arm64");
    let has_x64 = contains_arch_token(&lower, "x86_64")
        || contains_arch_token(&lower, "x64")
        || contains_arch_token(&lower, "amd64");
    let has_x86_32 = contains_arch_token(&lower, "x86")
        || contains_arch_token(&lower, "i686")
        || contains_arch_token(&lower, "i386");
    let has_universal = contains_arch_token(&lower, "universal");

    match target_arch {
        "aarch64" => {
            if has_arm64 {
                Some(3)
            } else if has_universal {
                Some(2)
            } else if has_x64 || has_x86_32 {
                None
            } else {
                Some(1)
            }
        }
        "x86_64" => {
            if has_x64 {
                Some(3)
            } else if has_universal {
                Some(2)
            } else if has_arm64 || has_x86_32 {
                None
            } else {
                Some(1)
            }
        }
        _ => None,
    }
}

fn contains_arch_token(lower: &str, needle: &str) -> bool {
    if needle == "x86_64" && (lower.contains("x86_64") || lower.contains("x86-64")) {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok == needle)
}

fn atx_heading(trimmed: &str) -> Option<(usize, &str)> {
    let level = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    if rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_whitespace()) {
        Some((level, rest.trim()))
    } else {
        None
    }
}

fn is_notes_heading(trimmed: &str) -> bool {
    let Some((_, title)) = atx_heading(trimmed) else {
        return false;
    };
    let bare = title.to_ascii_lowercase();
    matches!(
        bare.as_str(),
        "what's changed" | "whats changed" | "更新内容" | "更新摘要"
    )
}

fn boilerplate_heading_level(trimmed: &str) -> Option<usize> {
    if let Some((level, title)) = atx_heading(trimmed) {
        let bare = title.to_ascii_lowercase();
        if matches!(
            bare.as_str(),
            "downloads" | "checksums" | "new contributors" | "new contributors:"
        ) {
            return Some(level);
        }
        return None;
    }
    let bare = trimmed.to_ascii_lowercase();
    if matches!(bare.as_str(), "new contributors" | "new contributors:") {
        return Some(usize::MAX);
    }
    None
}

fn truncate_chars(text: String, max_chars: usize) -> String {
    if text.chars().count() > max_chars {
        text.chars().take(max_chars).collect()
    } else {
        text
    }
}

fn strip_html_comments_outside_fences(normalized: &str) -> String {
    let mut stripped = String::with_capacity(normalized.len());
    let mut in_fence = false;
    let mut in_comment = false;
    for chunk in normalized.split_inclusive('\n') {
        let line = chunk.strip_suffix('\n').unwrap_or(chunk);
        let has_nl = chunk.ends_with('\n');
        if !in_comment && line.trim().starts_with("```") {
            in_fence = !in_fence;
            stripped.push_str(chunk);
            continue;
        }
        if in_fence {
            stripped.push_str(chunk);
            continue;
        }
        let mut rest = line;
        loop {
            if in_comment {
                if let Some(end) = rest.find("-->") {
                    rest = &rest[end + 3..];
                    in_comment = false;
                } else {
                    break;
                }
            } else if let Some(start) = rest.find("<!--") {
                stripped.push_str(&rest[..start]);
                let after = &rest[start + 4..];
                if let Some(end) = after.find("-->") {
                    rest = &after[end + 3..];
                } else {
                    in_comment = true;
                    break;
                }
            } else {
                stripped.push_str(rest);
                break;
            }
        }
        if has_nl && !in_comment {
            stripped.push('\n');
        }
    }
    stripped
}

pub fn clean_release_notes(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n");
    let stripped = strip_html_comments_outside_fences(&normalized);

    let mut out_lines: Vec<&str> = Vec::new();
    let mut blank_run = 0usize;
    let mut skip_level: Option<usize> = None;
    let mut in_fence = false;
    for line in stripped.lines() {
        let t = line.trim();
        let lower = t.to_ascii_lowercase();
        if t.starts_with("```") {
            in_fence = !in_fence;
            if skip_level.is_some() {
                continue;
            }
        }
        if let Some(level) = skip_level {
            if !in_fence {
                if let Some((h_level, _)) = atx_heading(t) {
                    if h_level <= level {
                        skip_level = None;
                    } else {
                        continue;
                    }
                } else {
                    continue;
                }
            } else {
                continue;
            }
        }
        if let Some(level) = (!in_fence).then(|| boilerplate_heading_level(t)).flatten() {
            skip_level = Some(level);
            continue;
        }
        if t.starts_with("**Full Changelog**:")
            || t.starts_with("Full Changelog:")
            || t.contains("Verify checksums against")
            || lower.starts_with("co-authored-by:")
            || is_notes_heading(t)
        {
            continue;
        }
        if t.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !out_lines.is_empty() {
                out_lines.push("");
            }
        } else {
            blank_run = 0;
            out_lines.push(line.trim_end());
        }
    }
    while out_lines.last() == Some(&"") {
        out_lines.pop();
    }
    truncate_chars(out_lines.join("\n").trim().to_owned(), 6000)
}

#[allow(dead_code)]
pub fn is_unsigned_asset_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("-unsigned") || lower.contains("_unsigned") || lower.contains(".unsigned.")
}

#[allow(dead_code)]
pub fn merge_release_notes(entries: &[(String, String)]) -> String {
    let cleaned: Vec<(&str, String)> = entries
        .iter()
        .filter_map(|(tag, raw)| {
            let body = clean_release_notes(raw);
            (!body.is_empty()).then_some((tag.as_str(), body))
        })
        .collect();
    if cleaned.is_empty() {
        return String::new();
    }
    if cleaned.len() == 1 {
        return cleaned
            .into_iter()
            .next()
            .map(|(_, b)| b)
            .unwrap_or_default();
    }
    let mut seen_bullets = std::collections::HashSet::<String>::new();
    let mut sections = Vec::new();
    for (tag, body) in cleaned.into_iter().take(6) {
        let mut kept = Vec::new();
        for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                if kept.last().is_some_and(|l: &&str| !l.is_empty()) {
                    kept.push("");
                }
                continue;
            }
            if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
                let norm = trimmed[2..].trim().to_owned();
                if !seen_bullets.insert(norm) {
                    continue;
                }
            }
            kept.push(line.trim_end());
        }
        while kept.last() == Some(&"") {
            kept.pop();
        }
        if !kept.is_empty() {
            sections.push((tag, kept.join("\n")));
        }
    }
    if sections.is_empty() {
        return String::new();
    }
    if sections.len() == 1 {
        return sections
            .into_iter()
            .next()
            .map(|(_, b)| b)
            .unwrap_or_default();
    }
    let merged = sections
        .into_iter()
        .map(|(tag, body)| format!("### {tag}\n{body}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    truncate_chars(merged, 6000)
}

#[allow(dead_code)]
pub fn extract_notes_from_release_html(html: &str) -> String {
    let Some(body) = extract_markdown_body_slice(html) else {
        return String::new();
    };
    let mut md = String::with_capacity(body.len());
    let mut i = 0usize;
    let bytes = body.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let Some(rel_end) = body[i..].find('>') else {
                break;
            };
            let tag = &body[i + 1..i + rel_end];
            let lower = tag.trim().to_ascii_lowercase();
            let name = lower
                .trim_start_matches('/')
                .split(|c: char| c.is_ascii_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            let is_close = lower.starts_with('/');
            if is_close {
                match name {
                    "code" => md.push('`'),
                    "p" | "div" | "ul" | "ol" | "pre" => md.push_str("\n\n"),
                    "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "tr" => {
                        if !md.ends_with('\n') {
                            md.push('\n');
                        }
                    }
                    _ => {}
                }
            } else {
                match name {
                    "br" => md.push('\n'),
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        if !md.is_empty() && !md.ends_with('\n') {
                            md.push('\n');
                        }
                        md.push_str("### ");
                    }
                    "li" => {
                        if !md.is_empty() && !md.ends_with('\n') {
                            md.push('\n');
                        }
                        md.push_str("- ");
                    }
                    "code" => md.push('`'),
                    _ => {}
                }
            }
            i += rel_end + 1;
        } else {
            let next = body[i..]
                .find('<')
                .map(|rel| i + rel)
                .unwrap_or(bytes.len());
            md.push_str(&unescape_html_entities(&body[i..next]));
            i = next;
        }
    }
    clean_release_notes(&md)
}

fn has_class_token(tag_inner: &str, wanted: &str) -> bool {
    let lower = tag_inner.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(pos) = rest.find("class") {
        let before_ok = pos == 0 || rest.as_bytes()[pos - 1].is_ascii_whitespace();
        rest = &rest[pos + 5..];
        if !before_ok {
            continue;
        }
        let after = rest.trim_start();
        let Some(after_eq) = after.strip_prefix('=') else {
            continue;
        };
        let val = after_eq.trim_start();
        let (quoted, _) = if let Some(stripped) = val.strip_prefix('"') {
            (stripped.split('"').next().unwrap_or(""), true)
        } else if let Some(stripped) = val.strip_prefix('\'') {
            (stripped.split('\'').next().unwrap_or(""), true)
        } else {
            (val.split_whitespace().next().unwrap_or(""), false)
        };
        if quoted.split_whitespace().any(|tok| tok == wanted) {
            return true;
        }
    }
    false
}

fn is_div_open(lower: &str) -> bool {
    lower.starts_with("div")
        && (lower.len() == 3
            || lower
                .as_bytes()
                .get(3)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'/'))
}

fn is_div_close(lower: &str) -> bool {
    lower.starts_with("/div")
        && (lower.len() == 4
            || lower
                .as_bytes()
                .get(4)
                .is_some_and(|b| b.is_ascii_whitespace()))
}

fn extract_markdown_body_slice(html: &str) -> Option<&str> {
    let mut pos = 0usize;
    let mut open_end: Option<usize> = None;
    let mut depth = 0usize;
    while pos < html.len() {
        let Some(rel) = html[pos..].find('<') else {
            break;
        };
        let tag_pos = pos + rel;
        let rest = &html[tag_pos..];
        if let Some(after_comment) = rest.strip_prefix("<!--") {
            let Some(end_rel) = after_comment.find("-->") else {
                break;
            };
            pos = tag_pos + 4 + end_rel + 3;
            continue;
        }
        let Some(gt_rel) = rest.find('>') else {
            break;
        };
        let tag_inner = &rest[1..gt_rel];
        let lower = tag_inner.trim_start().to_ascii_lowercase();
        let next_pos = tag_pos + gt_rel + 1;
        if open_end.is_none() {
            if lower.starts_with("script")
                && (lower.len() == 6
                    || lower
                        .as_bytes()
                        .get(6)
                        .is_some_and(|b| b.is_ascii_whitespace()))
            {
                let lower_tail = html[next_pos..].to_ascii_lowercase();
                if let Some(skip_to) = lower_tail.find("</script").and_then(|r| {
                    html[next_pos + r..]
                        .find('>')
                        .map(|gt| next_pos + r + gt + 1)
                }) {
                    pos = skip_to;
                    continue;
                }
                break;
            }
            if lower.starts_with("style")
                && (lower.len() == 5
                    || lower
                        .as_bytes()
                        .get(5)
                        .is_some_and(|b| b.is_ascii_whitespace()))
            {
                let lower_tail = html[next_pos..].to_ascii_lowercase();
                if let Some(skip_to) = lower_tail.find("</style").and_then(|r| {
                    html[next_pos + r..]
                        .find('>')
                        .map(|gt| next_pos + r + gt + 1)
                }) {
                    pos = skip_to;
                    continue;
                }
                break;
            }
            if is_div_open(&lower) && has_class_token(tag_inner, "markdown-body") {
                open_end = Some(next_pos);
                depth = 1;
            }
        } else if is_div_open(&lower) {
            depth += 1;
        } else if is_div_close(&lower) {
            depth -= 1;
            if depth == 0 {
                return open_end.map(|start| &html[start..tag_pos]);
            }
        }
        pos = next_pos;
    }
    None
}

fn unescape_html_entities(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        if semi > 12 {
            out.push('&');
            rest = after;
            continue;
        }
        let ent = &after[..semi];
        let decoded = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => {
                if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(dec) = ent.strip_prefix('#') {
                    dec.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    None
                }
            }
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}
