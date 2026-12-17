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
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let without_build = trimmed.split('+').next().unwrap_or("");
    let (core, prerelease) = match without_build.split_once('-') {
        Some((c, pre)) => (c, !pre.is_empty()),
        None => (without_build, false),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(([major, minor, patch], prerelease))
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
        || contains_arch_token(&lower, "amd64")
        || contains_arch_token(&lower, "x86");
    let has_universal = contains_arch_token(&lower, "universal");

    match target_arch {
        "aarch64" => {
            if has_arm64 {
                Some(3)
            } else if has_universal {
                Some(2)
            } else if has_x64 {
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
            } else if has_arm64 {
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

pub fn clean_release_notes(raw: &str) -> String {
    let mut stripped = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<!--") {
        stripped.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        if let Some(end) = after.find("-->") {
            rest = &after[end + 3..];
        } else {
            rest = "";
            break;
        }
    }
    stripped.push_str(rest);

    let mut out_lines: Vec<&str> = Vec::new();
    let mut blank_run = 0usize;
    for line in stripped.lines() {
        let t = line.trim();
        if t.starts_with("**Full Changelog**:") {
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
    out_lines.join("\n")
}
