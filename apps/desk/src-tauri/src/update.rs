//! Settings-only updater. Never accept download paths or URLs from the WebView.
use crate::kit::{update_verify, updater};
use minisign_verify::PublicKey;
use reqwest::{
    Client, StatusCode,
    header::{CONTENT_LENGTH, CONTENT_RANGE, ETAG, IF_RANGE, LOCATION, RANGE},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::{
    io::AsyncWriteExt,
    sync::{Mutex, watch},
};

pub const UPDATE_STATE_EVENT: &str = "kit-update-state";

const RELEASE: &str = "https://api.github.com/repos/Hxgh/insen/releases/latest";
const MANIFEST: &str = "https://github.com/Hxgh/insen/releases/latest/download/latest.json";
const HTML_LATEST: &str = "https://github.com/Hxgh/insen/releases/latest";
const REPO: &str = "Hxgh/insen";
const LIMIT: u64 = 128 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHECKSUMS_BYTES: usize = 256 * 1024;
const NOTES_TIMEOUT: Duration = Duration::from_secs(3);
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorStage {
    Check,
    Download,
    Install,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate {
        current: String,
        checked_at: u64,
    },
    Available {
        version: String,
        current: String,
        notes: String,
        pub_date: Option<String>,
        asset_name: String,
        total: Option<u64>,
        sha256: String,
        release_url: String,
    },
    Downloading {
        version: String,
        downloaded: u64,
        total: Option<u64>,
        speed_bps: u64,
    },
    Paused {
        version: String,
        downloaded: u64,
        total: Option<u64>,
        asset_name: String,
    },
    Ready {
        version: String,
        size: u64,
        notes: String,
        pub_date: Option<String>,
        asset_name: String,
        release_url: String,
    },
    Installing {
        version: String,
    },
    RestartRequired {
        version: String,
    },
    Error {
        stage: ErrorStage,
        message: String,
        version: Option<String>,
        downloaded: Option<u64>,
        total: Option<u64>,
        asset_name: Option<String>,
    },
}

#[derive(Deserialize)]
struct ManifestJson {
    version: String,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    platforms: BTreeMap<String, ManifestPlatform>,
}

#[derive(Deserialize)]
struct ManifestPlatform {
    url: String,
    signature: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    #[serde(default)]
    size: u64,
    digest: Option<String>,
    browser_download_url: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PartMeta {
    version: String,
    sha256: String,
    etag: Option<String>,
    total: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    version: String,
    asset_name: String,
    notes: String,
    pub_date: Option<String>,
    release_url: String,
    size: Option<u64>,
    hash: String,
    signature: String,
    url: String,
}

impl Update {
    fn name(&self) -> &str {
        &self.asset_name
    }

    fn verify_file(&self, path: &Path, key: &PublicKey) -> Option<u64> {
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > LIMIT {
            return None;
        }
        update_verify::verify_file_sync(
            path,
            update_verify::VerifySpec {
                expected_sha256: &self.hash,
                expected_size: self.size,
                pubkey: Some(key),
                signature: Some(&self.signature),
                expected_version: &self.version,
                expected_asset_name: self.name(),
            },
        )
        .ok()
        .filter(|&size| size <= LIMIT)
    }
}

fn update_key() -> &'static PublicKey {
    static KEY: OnceLock<PublicKey> = OnceLock::new();
    KEY.get_or_init(|| {
        update_verify::decode_minisign_pubkey(include_str!("../update.key.pub"))
            .expect("valid embedded update public key")
    })
}

fn checked_signature(
    key: &PublicKey,
    raw: Option<&str>,
    version: &str,
    name: &str,
) -> Result<String> {
    let raw = raw.ok_or("缺少安装包签名")?;
    if raw.len() > update_verify::MAX_SIGNATURE_BYTES {
        return Err("安装包签名过大");
    }
    update_verify::verify_signature_metadata(Some(key), Some(raw), version, name)
        .map_err(|_| "安装包签名无效")?;
    Ok(raw.trim().to_owned())
}

enum ParsedManifest {
    UpToDate,
    Candidate {
        update: Box<Update>,
        ver: [u64; 3],
        tag: String,
        needs_checksum_fallback: bool,
    },
}

struct ApiCandidate {
    update: Update,
    ver: [u64; 3],
    checksum_urls: Vec<String>,
}

fn current_version_string() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

fn current_triplet() -> [u64; 3] {
    updater::parse_semver_triplet(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION")
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn available_state(update: &Update) -> UpdateState {
    UpdateState::Available {
        version: update.version.clone(),
        current: current_version_string(),
        notes: update.notes.clone(),
        pub_date: update.pub_date.clone(),
        asset_name: update.name().to_owned(),
        total: update.size,
        sha256: update.hash.clone(),
        release_url: update.release_url.clone(),
    }
}

fn ready_state(update: &Update, size: u64) -> UpdateState {
    UpdateState::Ready {
        version: update.version.clone(),
        size,
        notes: update.notes.clone(),
        pub_date: update.pub_date.clone(),
        asset_name: update.name().to_owned(),
        release_url: update.release_url.clone(),
    }
}

fn is_protected_state(state: &UpdateState) -> bool {
    matches!(
        state,
        UpdateState::Downloading { .. }
            | UpdateState::Paused { .. }
            | UpdateState::Ready { .. }
            | UpdateState::Installing { .. }
            | UpdateState::RestartRequired { .. }
    )
}

fn platform_manifest_keys(prefer_signed: Option<bool>) -> &'static [&'static str] {
    if prefer_signed == Some(true) {
        &["darwin-aarch64-dmg", "macos-aarch64-dmg"]
    } else {
        &[
            "darwin-aarch64-unsigned-dmg",
            "macos-aarch64-unsigned-dmg",
            "darwin-aarch64-dmg",
            "macos-aarch64-dmg",
        ]
    }
}

fn expected_asset_names(version: &str, prefer_signed: Option<bool>) -> Vec<String> {
    let signed = format!("Insen-{version}-arm64.dmg");
    let unsigned = format!("Insen-{version}-arm64-unsigned.dmg");
    match prefer_signed {
        Some(true) => vec![signed],
        Some(false) => vec![unsigned, signed],
        None => vec![signed, unsigned],
    }
}

fn is_allowed_asset_name(name: &str, version: &str, prefer_signed: Option<bool>) -> bool {
    if prefer_signed == Some(true) && updater::is_unsigned_asset_name(name) {
        return false;
    }
    expected_asset_names(version, prefer_signed)
        .iter()
        .any(|candidate| candidate == name)
}

fn asset_name_from_url(url: &str) -> Option<String> {
    let clean = url.split(['?', '#']).next()?;
    let base = clean.rsplit('/').next()?;
    (!base.is_empty()).then(|| base.to_owned())
}

fn select_release_asset<'a>(
    assets: &'a [Asset],
    version: &str,
    prefer_signed: Option<bool>,
) -> Result<&'a Asset> {
    for expected in expected_asset_names(version, prefer_signed) {
        if let Some(asset) = assets
            .iter()
            .find(|a| a.name == expected && a.size <= LIMIT)
        {
            if prefer_signed == Some(true) && updater::is_unsigned_asset_name(&asset.name) {
                continue;
            }
            return Ok(asset);
        }
    }
    Err("缺少适用的安装包")
}

fn select_asset_link<'a>(
    links: &'a [(String, String)],
    version: &str,
    prefer_signed: Option<bool>,
) -> Result<(&'a str, &'a str)> {
    for expected in expected_asset_names(version, prefer_signed) {
        if let Some((name, url)) = links.iter().find(|(file, _)| file == &expected) {
            if prefer_signed == Some(true) && updater::is_unsigned_asset_name(name) {
                continue;
            }
            return Ok((name.as_str(), url.as_str()));
        }
    }
    Err("缺少适用的安装包")
}

fn parse_manifest_bytes(
    bytes: &[u8],
    current: [u64; 3],
    prefer_signed: Option<bool>,
    key: &PublicKey,
) -> Result<ParsedManifest> {
    let manifest: ManifestJson = serde_json::from_slice(bytes).map_err(|_| "发行信息无效")?;
    let Some((ver, pre)) = updater::parse_semver(&manifest.version) else {
        return Err("版本格式错误");
    };
    if !updater::candidate(current, ver, pre, true) {
        return Ok(ParsedManifest::UpToDate);
    }

    let version = format!("{}.{}.{}", ver[0], ver[1], ver[2]);
    let (entry, asset_name) = platform_manifest_keys(prefer_signed)
        .iter()
        .find_map(|key| {
            let entry = manifest.platforms.get(*key)?;
            let name = asset_name_from_url(&entry.url)?;
            if !is_allowed_asset_name(&name, &version, prefer_signed) {
                return None;
            }
            if !updater::is_allowed_github_url(&entry.url) {
                return None;
            }
            if entry.size.is_some_and(|size| size == 0 || size > LIMIT) {
                return None;
            }
            Some((entry, name))
        })
        .ok_or("缺少适用的安装包")?;

    let signature = checked_signature(key, entry.signature.as_deref(), &version, &asset_name)?;
    let (hash, needs_checksum_fallback) = match entry
        .sha256
        .as_deref()
        .and_then(updater::parse_sha256_digest)
    {
        Some(digest) => (digest, false),
        None => (String::new(), true),
    };
    let tag = manifest
        .tag
        .filter(|t| !t.trim().is_empty() && !t.chars().any(char::is_whitespace))
        .unwrap_or_else(|| format!("v{version}"));
    let release_url = manifest
        .url
        .filter(|u| updater::is_allowed_github_url(u))
        .unwrap_or_else(|| format!("https://github.com/{REPO}/releases/tag/{tag}"));

    Ok(ParsedManifest::Candidate {
        update: Box::new(Update {
            version,
            asset_name,
            notes: updater::clean_release_notes(manifest.notes.as_deref().unwrap_or("")),
            pub_date: manifest.pub_date,
            release_url,
            size: entry.size.filter(|&size| size > 0),
            hash,
            signature,
            url: entry.url.clone(),
        }),
        ver,
        tag,
        needs_checksum_fallback,
    })
}

fn checksum_urls_from_assets(assets: &[Asset], asset_name: &str) -> Vec<String> {
    let sidecar = format!("{asset_name}.sha256");
    let mut urls = Vec::new();
    for a in assets {
        if a.name.eq_ignore_ascii_case("SHA256SUMS.txt")
            && let Some(u) = a
                .browser_download_url
                .as_deref()
                .filter(|u| updater::is_allowed_github_url(u))
        {
            urls.push(u.to_owned());
        }
    }
    for a in assets {
        if a.name == sidecar
            && let Some(u) = a
                .browser_download_url
                .as_deref()
                .filter(|u| updater::is_allowed_github_url(u))
        {
            urls.push(u.to_owned());
        }
    }
    urls
}

fn checksum_urls_from_links(links: &[(String, String)], asset_name: &str) -> Vec<String> {
    let sidecar = format!("{asset_name}.sha256");
    let mut urls = Vec::new();
    for (file, url) in links {
        if file.eq_ignore_ascii_case("SHA256SUMS.txt") && updater::is_allowed_github_url(url) {
            urls.push(url.clone());
        }
    }
    for (file, url) in links {
        if file == &sidecar && updater::is_allowed_github_url(url) {
            urls.push(url.clone());
        }
    }
    urls
}

fn parse_api_release(
    release: Release,
    current: [u64; 3],
    prefer_signed: Option<bool>,
) -> Result<Option<ApiCandidate>> {
    let Some((ver, pre)) = updater::parse_semver(&release.tag_name) else {
        return Err("版本格式错误");
    };
    if release.draft || release.prerelease || !updater::candidate(current, ver, pre, true) {
        return Ok(None);
    }
    let version = format!("{}.{}.{}", ver[0], ver[1], ver[2]);
    let chosen = select_release_asset(&release.assets, &version, prefer_signed)?;
    let asset_name = chosen.name.clone();
    let (hash, checksum_urls) = match chosen
        .digest
        .as_deref()
        .and_then(updater::parse_sha256_digest)
    {
        Some(digest) => (digest, Vec::new()),
        None => {
            let urls = checksum_urls_from_assets(&release.assets, &asset_name);
            if urls.is_empty() {
                return Err("缺少安装包校验值");
            }
            (String::new(), urls)
        }
    };
    let url = chosen
        .browser_download_url
        .clone()
        .filter(|u| updater::is_allowed_github_url(u))
        .unwrap_or_else(|| {
            format!("https://github.com/{REPO}/releases/download/v{version}/{asset_name}")
        });
    let release_url = release
        .html_url
        .filter(|u| updater::is_allowed_github_url(u))
        .unwrap_or_else(|| format!("https://github.com/{REPO}/releases/tag/v{version}"));
    Ok(Some(ApiCandidate {
        update: Update {
            version,
            asset_name,
            notes: updater::clean_release_notes(release.body.as_deref().unwrap_or("")),
            pub_date: release.published_at,
            release_url,
            size: (chosen.size > 0).then_some(chosen.size),
            hash,
            signature: String::new(),
            url,
        },
        ver,
        checksum_urls,
    }))
}

fn find_enclosing_app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    app_dir
        .extension()
        .and_then(|s| s.to_str())
        .filter(|ext| *ext == "app")?;
    Some(app_dir.to_path_buf())
}

fn parse_codesign_signature(stderr: &str) -> (bool, Option<String>) {
    let mut is_adhoc = false;
    let mut team_id = None;
    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed == "Signature=adhoc" {
            is_adhoc = true;
        } else if let Some(team) = trimmed.strip_prefix("TeamIdentifier=") {
            let value = team.trim();
            if !value.is_empty() && value != "not set" {
                team_id = Some(value.to_owned());
            }
        }
    }
    if is_adhoc {
        return (false, None);
    }
    match team_id {
        Some(team) => (true, Some(team)),
        None => (false, None),
    }
}

fn read_codesign_signature(path: &Path) -> Option<(bool, Option<String>)> {
    let out = std::process::Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=4"])
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse_codesign_signature(&String::from_utf8_lossy(
        &out.stderr,
    )))
}

fn current_bundle_signature() -> (bool, Option<String>) {
    let Ok(raw_exe) = std::env::current_exe() else {
        return (false, None);
    };
    let exe = std::fs::canonicalize(&raw_exe).unwrap_or(raw_exe);
    let Some(app) = find_enclosing_app_bundle(&exe) else {
        return (false, None);
    };
    read_codesign_signature(&app).unwrap_or((false, None))
}

fn verify_dmg_signature(path: &Path, expected_team: &str) -> Result<()> {
    let verify = std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(path)
        .output()
        .map_err(|_| "安装包签名校验失败")?;
    if !verify.status.success() {
        return Err("安装包签名校验失败");
    }
    let (is_signed, team) = read_codesign_signature(path).ok_or("安装包签名校验失败")?;
    if !is_signed || team.as_deref() != Some(expected_team) {
        return Err("安装包签名团队不匹配");
    }
    Ok(())
}

fn client() -> Result<Client> {
    static CLIENT: OnceLock<std::result::Result<Client, &'static str>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .https_only(true)
                .user_agent(concat!("Insen/", env!("CARGO_PKG_VERSION")))
                .read_timeout(Duration::from_secs(25))
                .connect_timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| "网络初始化失败")
        })
        .clone()
}

fn resolve_redirect(base: &str, location: &str) -> Result<String> {
    if location.starts_with("https://") {
        return Ok(location.to_owned());
    }
    if location.starts_with('/') {
        let origin = updater::url_origin(base).ok_or("发行地址无效")?;
        return Ok(format!("{origin}{location}"));
    }
    Err("发行地址不受支持")
}

async fn get_allowed(
    client: &Client,
    start_url: &str,
    headers: &[(&str, &str)],
    timeout: Duration,
) -> Result<(reqwest::Response, String)> {
    let mut current = start_url.to_owned();
    for _ in 0..8 {
        if !updater::is_allowed_github_url(&current) {
            return Err("发行地址不受支持");
        }
        let mut req = client.get(&current).timeout(timeout);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let resp = req.send().await.map_err(|_| "无法连接 GitHub")?;
        if resp.status().is_redirection() {
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or("发行地址无效")?;
            current = resolve_redirect(&current, loc)?;
            continue;
        }
        return Ok((resp, current));
    }
    Err("暂时无法检查更新")
}

async fn read_limited_bytes(response: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>> {
    read_limited_bytes_until(response, max_bytes, None).await
}

async fn read_limited_bytes_until(
    mut response: reqwest::Response,
    max_bytes: usize,
    deadline: Option<Instant>,
) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|len| len > max_bytes as u64)
    {
        return Err("发行信息过大");
    }
    if deadline.is_some_and(|limit| Instant::now() >= limit) {
        return Err("读取版本超时");
    }
    let mut data = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|_| "读取版本失败")? {
        if deadline.is_some_and(|limit| Instant::now() > limit) {
            return Err("读取版本超时");
        }
        if data.len().saturating_add(part.len()) > max_bytes {
            return Err("发行信息过大");
        }
        data.extend_from_slice(&part);
    }
    Ok(data)
}

async fn fetch_checksum_from_urls(
    client: &Client,
    urls: &[String],
    asset_name: &str,
) -> Result<String> {
    for url in urls {
        let Ok((resp, _)) = get_allowed(client, url, &[], Duration::from_secs(15)).await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(bytes) = read_limited_bytes(resp, MAX_CHECKSUMS_BYTES).await else {
            continue;
        };
        if let Some(hash) = updater::parse_sha256_sums(&String::from_utf8_lossy(&bytes), asset_name)
        {
            return Ok(hash);
        }
    }
    Err("缺少安装包校验值")
}

fn merge_notes_from_releases_json(
    bytes: &[u8],
    current: [u64; 3],
    latest: [u64; 3],
) -> Option<String> {
    let releases: Vec<Release> = serde_json::from_slice(bytes).ok()?;
    let mut saw_latest = false;
    let mut matching: Vec<([u64; 3], String, String)> = releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let (ver, pre) = updater::parse_semver(&r.tag_name)?;
            if pre || ver <= current || ver > latest {
                return None;
            }
            if ver == latest {
                saw_latest = true;
            }
            Some((ver, r.tag_name, r.body.unwrap_or_default()))
        })
        .collect();
    if !saw_latest || matching.is_empty() {
        return None;
    }
    matching.sort_by(|a, b| b.0.cmp(&a.0));
    let entries: Vec<(String, String)> = matching
        .into_iter()
        .map(|(_, tag, body)| (tag, body))
        .collect();
    let merged = updater::merge_release_notes(&entries);
    (!merged.is_empty()).then_some(merged)
}

async fn fetch_multi_version_notes(
    client: &Client,
    api_url: &str,
    current: [u64; 3],
    latest: [u64; 3],
) -> Option<String> {
    let base = api_url.strip_suffix("/releases/latest")?;
    let list_url = format!("{base}/releases?per_page=10");
    let deadline = Instant::now() + NOTES_TIMEOUT;
    let (resp, _) = get_allowed(
        client,
        &list_url,
        &[("Accept", "application/vnd.github+json")],
        NOTES_TIMEOUT,
    )
    .await
    .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_limited_bytes_until(resp, MAX_METADATA_BYTES, Some(deadline))
        .await
        .ok()?;
    merge_notes_from_releases_json(&bytes, current, latest)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Pause,
    Resume,
    Cancel,
}

struct Inner {
    state: UpdateState,
    state_rev: u64,
    candidate: Option<Update>,
    cached: Option<(PathBuf, Update, u64)>,
    control: Option<watch::Sender<Control>>,
    download_gen: u64,
}

pub struct Updater {
    inner: Arc<Mutex<Inner>>,
    op_lock: Arc<Mutex<()>>,
}

impl Default for Updater {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                state: UpdateState::Idle,
                state_rev: 0,
                candidate: None,
                cached: None,
                control: None,
                download_gen: 0,
            })),
            op_lock: Arc::new(Mutex::new(())),
        }
    }
}

fn emit_state(app: &AppHandle, state: &UpdateState) {
    let _ = app.emit(UPDATE_STATE_EVENT, state);
}

#[tauri::command]
pub async fn get_update_state(
    state: State<'_, Updater>,
) -> std::result::Result<UpdateState, String> {
    Ok(state.inner.lock().await.state.clone())
}

#[tauri::command]
pub async fn check_update(
    app: AppHandle,
    state: State<'_, Updater>,
    silent: bool,
) -> std::result::Result<UpdateState, String> {
    let _op = state.op_lock.lock().await;
    let expected_rev = {
        let mut guard = state.inner.lock().await;
        if matches!(guard.state, UpdateState::Checking) || is_protected_state(&guard.state) {
            return Ok(guard.state.clone());
        }
        if !silent {
            guard.state_rev = guard.state_rev.wrapping_add(1);
            guard.state = UpdateState::Checking;
            emit_state(&app, &guard.state);
        }
        guard.state_rev
    };

    let client = match client() {
        Ok(c) => c,
        Err(msg) => return Ok(finish_check_error(&app, &state, expected_rev, silent, msg).await),
    };
    let (is_signed, _) = current_bundle_signature();
    let prefer_signed = Some(is_signed);

    // Only fall back when the manifest is unavailable, never on invalid metadata.
    let resolved = match fetch_manifest(&client, MANIFEST).await {
        Ok(data) => resolve_manifest(&client, &data, prefer_signed).await,
        Err(_) => match resolve_api(&client, RELEASE, prefer_signed).await {
            Ok(result) => Ok(result),
            Err(api_err) => resolve_html(&client, HTML_LATEST, prefer_signed)
                .await
                .map_err(|_| api_err),
        },
    };

    let candidate = match resolved {
        Ok(Some(c)) => c,
        Ok(None) => {
            let next = UpdateState::UpToDate {
                current: current_version_string(),
                checked_at: now_unix_secs(),
            };
            let mut guard = state.inner.lock().await;
            if guard.state_rev != expected_rev || is_protected_state(&guard.state) {
                return Ok(guard.state.clone());
            }
            guard.candidate = None;
            guard.cached = None;
            guard.state_rev = guard.state_rev.wrapping_add(1);
            guard.state = next.clone();
            emit_state(&app, &next);
            return Ok(next);
        }
        Err(msg) => return Ok(finish_check_error(&app, &state, expected_rev, silent, msg).await),
    };

    if let Some(dir) = cache_dir(&app) {
        let path = dir.join(candidate.name());
        if let Some(size) = verify_cached_file(&path, &candidate).await {
            let ready = ready_state(&candidate, size);
            let mut guard = state.inner.lock().await;
            if guard.state_rev != expected_rev || is_protected_state(&guard.state) {
                return Ok(guard.state.clone());
            }
            guard.candidate = Some(candidate.clone());
            guard.cached = Some((path, candidate, size));
            guard.state_rev = guard.state_rev.wrapping_add(1);
            guard.state = ready.clone();
            emit_state(&app, &ready);
            return Ok(ready);
        }
    }

    let avail = available_state(&candidate);
    let mut guard = state.inner.lock().await;
    if guard.state_rev != expected_rev || is_protected_state(&guard.state) {
        return Ok(guard.state.clone());
    }
    guard.candidate = Some(candidate);
    guard.cached = None;
    guard.state_rev = guard.state_rev.wrapping_add(1);
    guard.state = avail.clone();
    emit_state(&app, &avail);
    Ok(avail)
}

async fn finish_check_error(
    app: &AppHandle,
    state: &Updater,
    expected_rev: u64,
    silent: bool,
    msg: &str,
) -> UpdateState {
    let mut guard = state.inner.lock().await;
    if guard.state_rev != expected_rev || is_protected_state(&guard.state) {
        return guard.state.clone();
    }
    if silent {
        if matches!(guard.state, UpdateState::Checking) {
            guard.state_rev = guard.state_rev.wrapping_add(1);
            guard.state = UpdateState::Idle;
        }
        return guard.state.clone();
    }
    let next = UpdateState::Error {
        stage: ErrorStage::Check,
        message: msg.to_owned(),
        version: None,
        downloaded: None,
        total: None,
        asset_name: None,
    };
    guard.state_rev = guard.state_rev.wrapping_add(1);
    guard.state = next.clone();
    emit_state(app, &next);
    next
}

async fn fetch_manifest(client: &Client, source: &str) -> Result<Vec<u8>> {
    let (response, _) = get_allowed(
        client,
        source,
        &[("Accept", "application/json")],
        Duration::from_secs(15),
    )
    .await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err("暂无可用的公开发行版");
    }
    if response.status() != StatusCode::OK {
        return Err("暂时无法检查更新");
    }
    read_limited_bytes(response, MAX_METADATA_BYTES).await
}

async fn resolve_manifest(
    client: &Client,
    data: &[u8],
    prefer_signed: Option<bool>,
) -> Result<Option<Update>> {
    let current = current_triplet();
    match parse_manifest_bytes(data, current, prefer_signed, update_key())? {
        ParsedManifest::UpToDate => Ok(None),
        ParsedManifest::Candidate {
            mut update,
            ver,
            tag,
            needs_checksum_fallback,
        } => {
            if needs_checksum_fallback {
                let sums_url =
                    format!("https://github.com/{REPO}/releases/download/{tag}/SHA256SUMS.txt");
                update.hash = fetch_checksum_from_urls(client, &[sums_url], update.name()).await?;
            }
            if let Some(merged) = fetch_multi_version_notes(client, RELEASE, current, ver).await {
                update.notes = merged;
            }
            Ok(Some(*update))
        }
    }
}

async fn resolve_api(
    client: &Client,
    source: &str,
    prefer_signed: Option<bool>,
) -> Result<Option<Update>> {
    let (response, _) = get_allowed(
        client,
        source,
        &[("Accept", "application/vnd.github+json")],
        Duration::from_secs(15),
    )
    .await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err("暂无可用的公开发行版");
    }
    if response.status() != StatusCode::OK {
        return Err("暂时无法检查更新");
    }
    let data = read_limited_bytes(response, MAX_METADATA_BYTES).await?;
    let release: Release = serde_json::from_slice(&data).map_err(|_| "发行信息无效")?;
    finalize_api_candidate(client, release, current_triplet(), prefer_signed).await
}

async fn fetch_signature(client: &Client, version: &str, name: &str) -> Result<String> {
    let url = format!("https://github.com/{REPO}/releases/download/v{version}/{name}.sig");
    let (resp, _) = get_allowed(client, &url, &[], Duration::from_secs(15)).await?;
    if resp.status() != StatusCode::OK {
        return Err("缺少安装包签名");
    }
    let bytes = read_limited_bytes(resp, update_verify::MAX_SIGNATURE_BYTES).await?;
    let raw = std::str::from_utf8(&bytes).map_err(|_| "安装包签名无效")?;
    checked_signature(update_key(), Some(raw), version, name)
}

async fn finalize_api_candidate(
    client: &Client,
    release: Release,
    current: [u64; 3],
    prefer_signed: Option<bool>,
) -> Result<Option<Update>> {
    let Some(mut candidate) = parse_api_release(release, current, prefer_signed)? else {
        return Ok(None);
    };
    candidate.update.signature =
        fetch_signature(client, &candidate.update.version, candidate.update.name()).await?;
    if !candidate.checksum_urls.is_empty() {
        candidate.update.hash =
            fetch_checksum_from_urls(client, &candidate.checksum_urls, candidate.update.name())
                .await?;
    }
    if let Some(merged) = fetch_multi_version_notes(client, RELEASE, current, candidate.ver).await {
        candidate.update.notes = merged;
    }
    Ok(Some(candidate.update))
}

fn extract_tag_from_url(url: &str) -> Option<String> {
    let idx = url.find("/releases/tag/")?;
    let rest = &url[idx + "/releases/tag/".len()..];
    let tag = rest.split(['/', '?', '#']).next()?.trim();
    (!tag.is_empty()).then(|| tag.to_owned())
}

fn extract_tag_from_html(html: &str) -> Option<String> {
    let idx = html.find("/releases/tag/")?;
    let rest = &html[idx + "/releases/tag/".len()..];
    let tag = rest.split(['"', '\'', '?', '#', '<', '/']).next()?.trim();
    (!tag.is_empty()).then(|| tag.to_owned())
}

fn extract_download_links(html: &str, origin: &str, tag: &str) -> Vec<(String, String)> {
    let needle = format!("/releases/download/{tag}/");
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("href=") {
        let after = &rest[pos + 5..];
        let quote = match after.as_bytes().first() {
            Some(b'"') => '"',
            Some(b'\'') => '\'',
            _ => {
                rest = after;
                continue;
            }
        };
        let inside = &after[1..];
        let Some(end) = inside.find(quote) else {
            break;
        };
        let href = &inside[..end];
        rest = &inside[end + 1..];
        if let Some(rel) = href.find(&needle) {
            let file = href[rel + needle.len()..]
                .split(['?', '#'])
                .next()
                .unwrap_or("");
            if !file.is_empty() && !file.contains('/') {
                let url = if href.starts_with("https://") {
                    href.to_owned()
                } else {
                    format!("{origin}{href}")
                };
                out.push((file.to_owned(), url));
            }
        }
    }
    out
}

async fn resolve_html(
    client: &Client,
    url: &str,
    prefer_signed: Option<bool>,
) -> Result<Option<Update>> {
    let (resp, final_url) = get_allowed(
        client,
        url,
        &[("Accept", "text/html")],
        Duration::from_secs(15),
    )
    .await?;
    if !resp.status().is_success() {
        return Err("暂时无法检查更新");
    }
    let html_bytes = read_limited_bytes(resp, MAX_METADATA_BYTES).await?;
    let html = String::from_utf8_lossy(&html_bytes);
    let tag = extract_tag_from_url(&final_url)
        .or_else(|| extract_tag_from_html(&html))
        .ok_or("发行信息无效")?;
    let Some((ver, pre)) = updater::parse_semver(&tag) else {
        return Err("版本格式错误");
    };
    if !updater::candidate(current_triplet(), ver, pre, true) {
        return Ok(None);
    }

    let version = format!("{}.{}.{}", ver[0], ver[1], ver[2]);
    let notes = updater::extract_notes_from_release_html(&html);
    let origin = updater::url_origin(&final_url).unwrap_or("https://github.com");
    let expanded_url = format!("{origin}/{REPO}/releases/expanded_assets/{tag}");
    let (eresp, _) = get_allowed(
        client,
        &expanded_url,
        &[("Accept", "text/html")],
        Duration::from_secs(15),
    )
    .await?;
    let assets_html = if eresp.status().is_success() {
        String::from_utf8_lossy(&read_limited_bytes(eresp, MAX_METADATA_BYTES).await?).into_owned()
    } else {
        html.into_owned()
    };

    let links = extract_download_links(&assets_html, origin, &tag);
    let (chosen_name, dmg_url) = select_asset_link(&links, &version, prefer_signed)?;
    let chosen_name = chosen_name.to_owned();
    let dmg_url = dmg_url.to_owned();
    if !updater::is_allowed_github_url(&dmg_url) {
        return Err("发行地址不受支持");
    }

    let signature = fetch_signature(client, &version, &chosen_name).await?;
    let checksum_urls = checksum_urls_from_links(&links, &chosen_name);
    if checksum_urls.is_empty() {
        return Err("缺少安装包校验值");
    }
    let hash = fetch_checksum_from_urls(client, &checksum_urls, &chosen_name).await?;
    let release_url = if updater::is_allowed_github_url(&final_url) {
        final_url
    } else {
        format!("https://github.com/{REPO}/releases/tag/{tag}")
    };

    Ok(Some(Update {
        version,
        asset_name: chosen_name,
        notes,
        pub_date: None,
        release_url,
        size: None,
        hash,
        signature,
        url: dmg_url,
    }))
}

#[tauri::command]
pub async fn download_update(
    app: AppHandle,
    state: State<'_, Updater>,
) -> std::result::Result<UpdateState, String> {
    let dir = cache_dir(&app).ok_or_else(|| "缓存目录不可用".to_owned())?;
    let (update, rx, dl_gen, initial_state) = {
        let mut guard = state.inner.lock().await;
        match &guard.state {
            UpdateState::Downloading { .. }
            | UpdateState::Ready { .. }
            | UpdateState::Installing { .. }
            | UpdateState::RestartRequired { .. }
            | UpdateState::Checking => return Ok(guard.state.clone()),
            _ => {}
        }
        let update = guard
            .candidate
            .clone()
            .ok_or_else(|| "请先检查更新".to_owned())?;

        let (final_path, part_path, meta_path) = part_paths(&dir, update.name());
        if let Some(size) = verify_cached_file(&final_path, &update).await {
            let _ = tokio::fs::remove_file(&part_path).await;
            let _ = tokio::fs::remove_file(&meta_path).await;
            let ready = ready_state(&update, size);
            guard.cached = Some((final_path, update, size));
            guard.state_rev = guard.state_rev.wrapping_add(1);
            guard.state = ready.clone();
            emit_state(&app, &ready);
            return Ok(ready);
        }

        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|_| "无法写入更新文件".to_owned())?;

        let meta_opt = read_part_meta(&meta_path).await;
        let initial_downloaded = if let Some(meta) = &meta_opt
            && meta.version == update.version
            && meta.sha256 == update.hash
        {
            tokio::fs::metadata(&part_path)
                .await
                .map(|m| m.len())
                .unwrap_or(0)
        } else {
            let _ = tokio::fs::remove_file(&part_path).await;
            let _ = tokio::fs::remove_file(&meta_path).await;
            0
        };

        let (tx, rx) = watch::channel(Control::Resume);
        guard.download_gen = guard.download_gen.wrapping_add(1);
        let dl_gen = guard.download_gen;
        guard.control = Some(tx);
        guard.state_rev = guard.state_rev.wrapping_add(1);
        guard.state = UpdateState::Downloading {
            version: update.version.clone(),
            downloaded: initial_downloaded,
            total: update.size,
            speed_bps: 0,
        };
        emit_state(&app, &guard.state);
        (update, rx, dl_gen, guard.state.clone())
    };

    let inner = Arc::clone(&state.inner);
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        run_download_task(app_clone, inner, dir, update, rx, dl_gen).await;
    });
    Ok(initial_state)
}

#[tauri::command]
pub async fn pause_update(state: State<'_, Updater>) -> std::result::Result<UpdateState, String> {
    let guard = state.inner.lock().await;
    if matches!(guard.state, UpdateState::Downloading { .. })
        && let Some(sender) = &guard.control
    {
        let _ = sender.send(Control::Pause);
    }
    Ok(guard.state.clone())
}

#[tauri::command]
pub async fn cancel_update(
    app: AppHandle,
    state: State<'_, Updater>,
) -> std::result::Result<UpdateState, String> {
    let mut guard = state.inner.lock().await;
    if matches!(guard.state, UpdateState::Downloading { .. }) {
        if let Some(sender) = &guard.control {
            let _ = sender.send(Control::Cancel);
        }
        return Ok(guard.state.clone());
    }
    if matches!(
        guard.state,
        UpdateState::Paused { .. }
            | UpdateState::Error {
                stage: ErrorStage::Download,
                ..
            }
    ) && let Some(cand) = guard.candidate.clone()
    {
        if let Some(dir) = cache_dir(&app) {
            let (_, part_path, meta_path) = part_paths(&dir, cand.name());
            let _ = tokio::fs::remove_file(&part_path).await;
            let _ = tokio::fs::remove_file(&meta_path).await;
        }
        let next = available_state(&cand);
        guard.state_rev = guard.state_rev.wrapping_add(1);
        guard.state = next.clone();
        emit_state(&app, &next);
        return Ok(next);
    }
    Ok(guard.state.clone())
}

fn cache_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_cache_dir().ok().map(|d| d.join("updates"))
}

async fn verify_cached_file(path: &Path, update: &Update) -> Option<u64> {
    let path = path.to_owned();
    let update = update.clone();
    tauri::async_runtime::spawn_blocking(move || update.verify_file(&path, update_key()))
        .await
        .ok()
        .flatten()
}

fn part_paths(dir: &Path, name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let safe_name = Path::new(name)
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("update.dmg"));
    let final_path = dir.join(safe_name);
    let mut part_os = safe_name.to_os_string();
    part_os.push(".part");
    let mut meta_os = safe_name.to_os_string();
    meta_os.push(".part.json");
    (final_path, dir.join(part_os), dir.join(meta_os))
}

fn parse_content_range_total(header: Option<&reqwest::header::HeaderValue>) -> Option<u64> {
    let raw = header?.to_str().ok()?;
    let slash = raw.rsplit('/').next()?.trim();
    (slash != "*").then(|| slash.parse::<u64>().ok()).flatten()
}

async fn read_part_meta(path: &Path) -> Option<PartMeta> {
    let bytes = tokio::fs::read(path).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn write_part_meta(path: &Path, meta: &PartMeta) -> Result<()> {
    let bytes = serde_json::to_vec(meta).map_err(|_| "无法写入更新文件")?;
    let tmp = path.with_extension("json.tmp");
    tokio::fs::write(&tmp, &bytes)
        .await
        .map_err(|_| "无法写入更新文件")?;
    tokio::fs::rename(&tmp, path)
        .await
        .map_err(|_| "无法写入更新文件")
}

async fn open_download_stream(
    client: &Client,
    url: &str,
    offset: u64,
    etag: Option<&str>,
) -> Result<reqwest::Response> {
    let mut current = url.to_owned();
    for _ in 0..8 {
        if !updater::is_allowed_github_url(&current) {
            return Err("发行地址不受支持");
        }
        let mut req = client.get(&current).timeout(Duration::from_secs(900));
        if offset > 0 {
            req = req.header(RANGE, format!("bytes={offset}-"));
            if let Some(tag) = etag {
                req = req.header(IF_RANGE, tag);
            }
        }
        let resp = req.send().await.map_err(|_| "下载失败，请重试")?;
        if resp.status().is_redirection() {
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or("发行地址无效")?;
            current = resolve_redirect(&current, loc)?;
            continue;
        }
        return Ok(resp);
    }
    Err("下载失败，请重试")
}

async fn run_download_task(
    app: AppHandle,
    inner: Arc<Mutex<Inner>>,
    dir: PathBuf,
    update: Update,
    mut rx: watch::Receiver<Control>,
    dl_gen: u64,
) {
    let asset_name = update.name().to_owned();
    let (final_path, part_path, meta_path) = part_paths(&dir, &asset_name);

    let result = download_loop(
        &app,
        &inner,
        &final_path,
        &part_path,
        &meta_path,
        &update,
        &mut rx,
        dl_gen,
    )
    .await;

    match result {
        Ok(DownloadOutcome::Ready(size)) => {
            let ready = ready_state(&update, size);
            let mut guard = inner.lock().await;
            if guard.download_gen != dl_gen {
                return;
            }
            guard.control = None;
            guard.candidate = Some(update.clone());
            guard.cached = Some((final_path, update, size));
            guard.state_rev = guard.state_rev.wrapping_add(1);
            guard.state = ready.clone();
            emit_state(&app, &ready);
        }
        Ok(DownloadOutcome::Paused { downloaded, total }) => {
            let paused = UpdateState::Paused {
                version: update.version.clone(),
                downloaded,
                total,
                asset_name,
            };
            let mut guard = inner.lock().await;
            if guard.download_gen != dl_gen {
                return;
            }
            guard.control = None;
            guard.state_rev = guard.state_rev.wrapping_add(1);
            guard.state = paused.clone();
            emit_state(&app, &paused);
        }
        Ok(DownloadOutcome::Cancelled) => {
            let avail = available_state(&update);
            let mut guard = inner.lock().await;
            if guard.download_gen != dl_gen {
                return;
            }
            guard.control = None;
            guard.state_rev = guard.state_rev.wrapping_add(1);
            guard.state = avail.clone();
            emit_state(&app, &avail);
        }
        Err((msg, downloaded, total)) => {
            let err = UpdateState::Error {
                stage: ErrorStage::Download,
                message: msg.to_owned(),
                version: Some(update.version.clone()),
                downloaded: Some(downloaded),
                total,
                asset_name: Some(asset_name),
            };
            let mut guard = inner.lock().await;
            if guard.download_gen != dl_gen {
                return;
            }
            guard.control = None;
            guard.state_rev = guard.state_rev.wrapping_add(1);
            guard.state = err.clone();
            emit_state(&app, &err);
        }
    }
}

enum DownloadOutcome {
    Ready(u64),
    Paused { downloaded: u64, total: Option<u64> },
    Cancelled,
}

#[allow(clippy::too_many_arguments)]
async fn download_loop(
    app: &AppHandle,
    inner: &Arc<Mutex<Inner>>,
    final_path: &Path,
    part_path: &Path,
    meta_path: &Path,
    update: &Update,
    rx: &mut watch::Receiver<Control>,
    dl_gen: u64,
) -> std::result::Result<DownloadOutcome, (&'static str, u64, Option<u64>)> {
    let io = "无法写入更新文件";
    let network = "下载失败，请重试";
    let mut expected_total = update.size;
    let meta_opt = read_part_meta(meta_path).await;
    let mut downloaded = if let Some(meta) = &meta_opt
        && meta.version == update.version
        && meta.sha256 == update.hash
    {
        tokio::fs::metadata(part_path)
            .await
            .map(|m| m.len())
            .unwrap_or(0)
    } else {
        0
    };
    let mut etag = meta_opt.and_then(|m| m.etag);
    let http = client().map_err(|e| (e, downloaded, expected_total))?;

    let action = *rx.borrow_and_update();
    match action {
        Control::Cancel => {
            let _ = tokio::fs::remove_file(part_path).await;
            let _ = tokio::fs::remove_file(meta_path).await;
            return Ok(DownloadOutcome::Cancelled);
        }
        Control::Pause => {
            return Ok(DownloadOutcome::Paused {
                downloaded,
                total: expected_total,
            });
        }
        Control::Resume => {}
    }

    let mut response = open_download_stream(&http, &update.url, downloaded, etag.as_deref())
        .await
        .map_err(|e| (e, downloaded, expected_total))?;

    if response.status() == StatusCode::RANGE_NOT_SATISFIABLE && downloaded > 0 {
        if let Some(size) = verify_cached_file(part_path, update).await {
            tokio::fs::rename(part_path, final_path)
                .await
                .map_err(|_| (io, downloaded, expected_total))?;
            let _ = tokio::fs::remove_file(meta_path).await;
            return Ok(DownloadOutcome::Ready(size));
        }
        let _ = tokio::fs::remove_file(part_path).await;
        let _ = tokio::fs::remove_file(meta_path).await;
        downloaded = 0;
        etag = None;
        response = open_download_stream(&http, &update.url, 0, None)
            .await
            .map_err(|e| (e, 0, expected_total))?;
    }

    let status = response.status();
    if status == StatusCode::OK {
        downloaded = 0;
        if let Some(len) = response
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
        {
            expected_total = expected_total.or(Some(len));
        }
    } else if status == StatusCode::PARTIAL_CONTENT {
        if let Some(total) = parse_content_range_total(response.headers().get(CONTENT_RANGE)) {
            expected_total = expected_total.or(Some(total));
        }
    } else {
        return Err((network, downloaded, expected_total));
    }

    if let Some(tag) = response.headers().get(ETAG).and_then(|v| v.to_str().ok()) {
        etag = Some(tag.to_owned());
    }
    write_part_meta(
        meta_path,
        &PartMeta {
            version: update.version.clone(),
            sha256: update.hash.clone(),
            etag,
            total: expected_total,
        },
    )
    .await
    .map_err(|e| (e, downloaded, expected_total))?;

    let mut file = if status == StatusCode::PARTIAL_CONTENT && downloaded > 0 {
        tokio::fs::OpenOptions::new()
            .write(true)
            .append(true)
            .open(part_path)
            .await
            .map_err(|_| (io, downloaded, expected_total))?
    } else {
        tokio::fs::File::create(part_path)
            .await
            .map_err(|_| (io, downloaded, expected_total))?
    };

    let started = Instant::now();
    let initial_bytes = downloaded;
    let mut last_emit = Instant::now();

    loop {
        let action = *rx.borrow_and_update();
        match action {
            Control::Cancel => {
                drop(file);
                let _ = tokio::fs::remove_file(part_path).await;
                let _ = tokio::fs::remove_file(meta_path).await;
                return Ok(DownloadOutcome::Cancelled);
            }
            Control::Pause => {
                let _ = file.flush().await;
                let _ = file.sync_all().await;
                return Ok(DownloadOutcome::Paused {
                    downloaded,
                    total: expected_total,
                });
            }
            Control::Resume => {}
        }

        let next_chunk = {
            use std::future::Future as _;
            let mut chunk_fut = std::pin::pin!(response.chunk());
            let mut ctrl_fut = std::pin::pin!(rx.changed());
            let stepped = std::future::poll_fn(|cx| {
                if ctrl_fut.as_mut().poll(cx).is_ready() {
                    return std::task::Poll::Ready(None);
                }
                chunk_fut
                    .as_mut()
                    .poll(cx)
                    .map(|res| Some(res.map_err(|_| network)))
            })
            .await;
            let Some(chunk_res) = stepped else {
                continue;
            };
            chunk_res.map_err(|e| (e, downloaded, expected_total))?
        };

        let Some(bytes) = next_chunk else {
            break;
        };
        downloaded = downloaded.saturating_add(bytes.len() as u64);
        if downloaded > expected_total.unwrap_or(LIMIT).min(LIMIT) {
            return Err(("安装包大小异常", downloaded, expected_total));
        }
        file.write_all(&bytes)
            .await
            .map_err(|_| (io, downloaded, expected_total))?;
        if last_emit.elapsed() >= Duration::from_millis(140) {
            last_emit = Instant::now();
            let elapsed = started.elapsed().as_secs_f64().max(0.05);
            let speed_bps = ((downloaded - initial_bytes) as f64 / elapsed) as u64;
            let mut guard = inner.lock().await;
            if guard.download_gen == dl_gen
                && matches!(guard.state, UpdateState::Downloading { .. })
            {
                guard.state = UpdateState::Downloading {
                    version: update.version.clone(),
                    downloaded,
                    total: expected_total,
                    speed_bps,
                };
                emit_state(app, &guard.state);
            }
        }
    }

    file.flush()
        .await
        .map_err(|_| (io, downloaded, expected_total))?;
    file.sync_all()
        .await
        .map_err(|_| (io, downloaded, expected_total))?;
    drop(file);

    let Some(size) = verify_cached_file(part_path, update).await else {
        let _ = tokio::fs::remove_file(part_path).await;
        let _ = tokio::fs::remove_file(meta_path).await;
        return Err(("安装包校验失败", 0, expected_total));
    };
    tokio::fs::rename(part_path, final_path)
        .await
        .map_err(|_| (io, downloaded, expected_total))?;
    let _ = tokio::fs::remove_file(meta_path).await;
    Ok(DownloadOutcome::Ready(size))
}

fn should_keep_cache_file(name: &str, current: [u64; 3]) -> bool {
    let base = name
        .strip_suffix(".part.json")
        .or_else(|| name.strip_suffix(".part"))
        .unwrap_or(name);
    let Some(rest) = base.strip_prefix("Insen-") else {
        return false;
    };
    let Some(ver_str) = rest
        .strip_suffix("-arm64-unsigned.dmg")
        .or_else(|| rest.strip_suffix("-arm64.dmg"))
    else {
        return false;
    };
    updater::parse_semver_triplet(ver_str).is_some_and(|ver| ver > current)
}

pub async fn cleanup_cache(app: AppHandle) {
    let Some(dir) = cache_dir(&app) else {
        return;
    };
    let current = current_triplet();
    let Ok(mut rd) = tokio::fs::read_dir(&dir).await else {
        return;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let path = entry.path();
        let name = entry.file_name();
        let raw = name.to_string_lossy();
        if path.is_dir()
            && (raw.starts_with("stage-") || raw.starts_with("staging-") || raw.starts_with(".bak"))
        {
            let _ = tokio::fs::remove_dir_all(&path).await;
            continue;
        }
        if raw.ends_with(".tmp") {
            let _ = tokio::fs::remove_file(&path).await;
            continue;
        }
        if !should_keep_cache_file(&raw, current) {
            let _ = tokio::fs::remove_file(&path).await;
        }
    }
}

#[tauri::command]
pub async fn open_update(
    app: AppHandle,
    state: State<'_, Updater>,
) -> std::result::Result<UpdateState, String> {
    let _op = state.op_lock.lock().await;
    let (path, update, size) = {
        let mut guard = state.inner.lock().await;
        match &guard.state {
            UpdateState::Ready { .. }
            | UpdateState::Error {
                stage: ErrorStage::Install,
                ..
            } => {}
            _ => return Err("请先下载更新".to_owned()),
        }
        let cached = guard
            .cached
            .clone()
            .ok_or_else(|| "请先下载更新".to_owned())?;
        guard.state_rev = guard.state_rev.wrapping_add(1);
        guard.state = UpdateState::Installing {
            version: cached.1.version.clone(),
        };
        emit_state(&app, &guard.state);
        cached
    };

    let verification = if verify_cached_file(&path, &update).await != Some(size) {
        Err("安装包校验失败，请重新下载")
    } else if let (_, Some(team)) = current_bundle_signature() {
        let sig_path = path.clone();
        tauri::async_runtime::spawn_blocking(move || verify_dmg_signature(&sig_path, &team))
            .await
            .unwrap_or(Err("安装包签名校验失败"))
    } else {
        Ok(())
    };
    if let Err(msg) = verification {
        let _ = tokio::fs::remove_file(&path).await;
        let mut guard = state.inner.lock().await;
        guard.cached = None;
        guard.state_rev = guard.state_rev.wrapping_add(1);
        guard.state = UpdateState::Error {
            stage: ErrorStage::Download,
            message: msg.to_owned(),
            version: Some(update.version.clone()),
            downloaded: Some(0),
            total: update.size,
            asset_name: Some(update.name().to_owned()),
        };
        emit_state(&app, &guard.state);
        return Err(msg.to_owned());
    }

    let open_path = path.clone();
    let opened = tauri::async_runtime::spawn_blocking(move || {
        std::process::Command::new("/usr/bin/open")
            .arg(open_path)
            .status()
            .is_ok_and(|s| s.success())
    })
    .await
    .unwrap_or(false);

    if !opened {
        let msg = "无法打开安装包";
        let err = UpdateState::Error {
            stage: ErrorStage::Install,
            message: msg.to_owned(),
            version: Some(update.version.clone()),
            downloaded: None,
            total: None,
            asset_name: Some(update.name().to_owned()),
        };
        let mut guard = state.inner.lock().await;
        guard.state_rev = guard.state_rev.wrapping_add(1);
        guard.state = err.clone();
        emit_state(&app, &err);
        return Err(msg.to_owned());
    }

    // Opening the disk image does not replace the running app.
    let ready = ready_state(&update, size);
    let mut guard = state.inner.lock().await;
    guard.state_rev = guard.state_rev.wrapping_add(1);
    guard.state = ready.clone();
    emit_state(&app, &ready);
    Ok(ready)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    // Disposable test key; both fixtures sign the three bytes b"dmg".
    const TEST_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IFRlc3Qga2V5ClJXVHdUa0dLSVJYRFgrQ1V0UXluWkVKMEU5S09JZ2FQa1VOdWMvVnJlZ2JFYTM2SVpTNjRXL3FnCg==";
    const SIGNED: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IFRlc3Qgc2lnbmF0dXJlClJVVHdUa0dLSVJYRFh6WWRMV2dNS2FBM0ZxM3U1L2hsZEoxOEJaYnI3a3pkbzZZWjBCKzJRYVNkNHBiTVV5T29NaXo0cjlhcW15dHZObFkzeXVTMm51YzJvU2RQMGFKamZnWT0KdHJ1c3RlZCBjb21tZW50OiB0aW1lc3RhbXA6MQlmaWxlOkluc2VuLTk5LjEuMC1hcm02NC5kbWcJdmVyc2lvbjo5OS4xLjAKMWh4U1kvODJwcmh6RUJmbVZ0cE42VDVKUUpTK1FwYW9hVXdlZEF0bTB2RGg0bGxheGkramF1V0ZIS2hTMGtqSTBHZG5qMUF0OWttSGVybVk4OW1sQ1E9PQo=";
    const ADHOC: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IFRlc3Qgc2lnbmF0dXJlClJVVHdUa0dLSVJYRFh6WWRMV2dNS2FBM0ZxM3U1L2hsZEoxOEJaYnI3a3pkbzZZWjBCKzJRYVNkNHBiTVV5T29NaXo0cjlhcW15dHZObFkzeXVTMm51YzJvU2RQMGFKamZnWT0KdHJ1c3RlZCBjb21tZW50OiB0aW1lc3RhbXA6MQlmaWxlOkluc2VuLTk5LjEuMC1hcm02NC11bnNpZ25lZC5kbWcJdmVyc2lvbjo5OS4xLjAKOUxCUThtaVBkdzErbDl6NGhBSCtVOHlJZUYxd0JiaGp3bmNrbFJObUNTY1E2alVtM3AwT1hKTXZrTkVIa01oVzcwbHZqd3R5bExnSzMrMklYeFMrQ3c9PQo=";

    fn sha256_hex(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            published_at: None,
            html_url: None,
            body: Some("<!-- auto -->\n\n## 修复\n\n**Full Changelog**: https://github.com/Hxgh/insen/compare/v0.3.2...v99.1.0\n".into()),
            assets: vec![Asset {
                name: "Insen-99.1.0-arm64.dmg".into(),
                size: 3,
                digest: Some(format!("sha256:{}", sha256_hex(b"abc"))),
                browser_download_url: None,
            }],
        }
    }

    #[test]
    fn only_new_stable_release_with_expected_asset() {
        assert!(
            parse_api_release(release("v0.0.1"), [0, 3, 3], Some(true))
                .unwrap()
                .is_none()
        );
        assert!(
            parse_api_release(release("v99.1.0-beta.1"), [0, 3, 3], Some(true))
                .unwrap()
                .is_none()
        );
        assert!(parse_api_release(release("v99.1.1"), [0, 3, 3], Some(true)).is_err());
        let mut bad = release("v99.1.0");
        bad.assets[0].digest = None;
        assert!(parse_api_release(bad, [0, 3, 3], Some(true)).is_err());
        let cand = parse_api_release(release("v99.1.0"), [0, 3, 3], Some(true))
            .unwrap()
            .unwrap();
        assert_eq!(cand.update.notes, "## 修复");
        assert_eq!(cand.update.name(), "Insen-99.1.0-arm64.dmg");
        assert_eq!(cand.update.hash, sha256_hex(b"abc"));
        assert!(cand.update.signature.is_empty());
    }

    #[test]
    fn manifest_requires_bound_signatures_for_both_apple_flavors() {
        let key = update_verify::decode_minisign_pubkey(TEST_KEY).unwrap();
        let parse = |data: &serde_json::Value, signed| {
            parse_manifest_bytes(
                &serde_json::to_vec(data).unwrap(),
                [0, 3, 3],
                Some(signed),
                &key,
            )
        };
        let mut manifest = serde_json::json!({
            "version": "99.1.0",
            "platforms": {
                "darwin-aarch64-unsigned-dmg": {
                    "url": "https://github.com/Hxgh/insen/releases/download/v99.1.0/Insen-99.1.0-arm64-unsigned.dmg",
                    "sha256": sha256_hex(b"dmg"), "size": 3, "signature": ADHOC
                }
            }
        });
        assert!(parse(&manifest, true).is_err());
        let ParsedManifest::Candidate {
            update,
            tag,
            needs_checksum_fallback,
            ..
        } = parse(&manifest, false).unwrap()
        else {
            panic!()
        };
        assert_eq!(tag, "v99.1.0");
        assert!(!needs_checksum_fallback);
        assert_eq!(update.name(), "Insen-99.1.0-arm64-unsigned.dmg");
        assert_eq!(update.size, Some(3));
        assert_eq!(update.hash, sha256_hex(b"dmg"));
        assert_eq!(update.signature, ADHOC);
        assert!(
            checked_signature(update_key(), Some(ADHOC), &update.version, update.name()).is_err()
        );

        manifest["platforms"]["darwin-aarch64-dmg"] = serde_json::json!({
            "url": "https://github.com/Hxgh/insen/releases/download/v99.1.0/Insen-99.1.0-arm64.dmg"
        });
        assert!(parse(&manifest, true).is_err());
        for invalid in [
            "",
            "!",
            ADHOC,
            &"a".repeat(update_verify::MAX_SIGNATURE_BYTES + 1),
        ] {
            manifest["platforms"]["darwin-aarch64-dmg"]["signature"] = invalid.into();
            assert!(parse(&manifest, true).is_err());
        }
        manifest["platforms"]["darwin-aarch64-dmg"]["signature"] = SIGNED.into();
        let ParsedManifest::Candidate {
            update,
            needs_checksum_fallback,
            ..
        } = parse(&manifest, true).unwrap()
        else {
            panic!()
        };
        assert_eq!(update.name(), "Insen-99.1.0-arm64.dmg");
        assert!(needs_checksum_fallback);
        assert!(checked_signature(&key, Some(SIGNED), "99.1.1", update.name()).is_err());
        manifest["platforms"]["darwin-aarch64-dmg"]["url"] =
            manifest["platforms"]["darwin-aarch64-unsigned-dmg"]["url"].clone();
        assert!(parse(&manifest, true).is_err());
        manifest["version"] = "0.3.3".into();
        assert!(matches!(
            parse(&manifest, true),
            Ok(ParsedManifest::UpToDate)
        ));
        assert!(
            parse_manifest_bytes(
                br#"{"tag_name":"v99.1.0","assets":[]}"#,
                [0, 3, 3],
                Some(true),
                &key
            )
            .is_err()
        );
    }

    #[test]
    fn cached_dmg_requires_signature_even_when_hash_matches() {
        let key = update_verify::decode_minisign_pubkey(TEST_KEY).unwrap();
        let mut update = parse_api_release(release("v99.1.0"), [0, 3, 3], Some(true))
            .unwrap()
            .unwrap()
            .update;
        let path = std::env::temp_dir().join(format!("insen-{}.dmg.part", std::process::id()));
        std::fs::write(&path, b"dmg").unwrap();
        update.hash = sha256_hex(b"dmg");
        assert_eq!(update.verify_file(&path, &key), None);
        update.signature = SIGNED.into();
        assert_eq!(update.verify_file(&path, &key), Some(3));
        assert_eq!(update.verify_file(&path, update_key()), None);
        update.version = "99.1.1".into();
        assert_eq!(update.verify_file(&path, &key), None);
        update.version = "99.1.0".into();
        update.asset_name = "other.dmg".into();
        assert_eq!(update.verify_file(&path, &key), None);
        update.asset_name = "Insen-99.1.0-arm64.dmg".into();
        std::fs::write(&path, b"bad").unwrap();
        update.hash = sha256_hex(b"bad");
        assert_eq!(update.verify_file(&path, &key), None);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn api_release_supports_sha256sums_fallback_and_unsigned_policy() {
        let rel = Release {
            tag_name: "v99.1.0".into(),
            draft: false,
            prerelease: false,
            published_at: None,
            html_url: None,
            body: None,
            assets: vec![
                Asset {
                    name: "Insen-99.1.0-arm64-unsigned.dmg".into(),
                    size: 100,
                    digest: None,
                    browser_download_url: Some(
                        "https://github.com/Hxgh/insen/releases/download/v99.1.0/Insen-99.1.0-arm64-unsigned.dmg".into(),
                    ),
                },
                Asset {
                    name: "SHA256SUMS.txt".into(),
                    size: 90,
                    digest: None,
                    browser_download_url: Some(
                        "https://github.com/Hxgh/insen/releases/download/v99.1.0/SHA256SUMS.txt".into(),
                    ),
                },
            ],
        };
        assert!(parse_api_release(
            Release {
                tag_name: rel.tag_name.clone(),
                draft: false,
                prerelease: false,
                published_at: None,
                html_url: None,
                body: None,
                assets: vec![Asset {
                    name: "Insen-99.1.0-arm64-unsigned.dmg".into(),
                    size: 100,
                    digest: None,
                    browser_download_url: Some(
                        "https://github.com/Hxgh/insen/releases/download/v99.1.0/Insen-99.1.0-arm64-unsigned.dmg".into(),
                    ),
                }],
            },
            [0, 3, 3],
            Some(true)
        )
        .is_err());

        let cand = parse_api_release(rel, [0, 3, 3], Some(false))
            .unwrap()
            .unwrap();
        assert_eq!(cand.update.name(), "Insen-99.1.0-arm64-unsigned.dmg");
        assert_eq!(
            cand.checksum_urls,
            vec!["https://github.com/Hxgh/insen/releases/download/v99.1.0/SHA256SUMS.txt"]
        );
    }

    #[test]
    fn extracts_html_links_filters_unsigned_and_parses_sha256() {
        let html = r#"<a href="/Hxgh/insen/releases/download/v99.1.0/Insen-99.1.0-arm64-unsigned.dmg">dmg</a>
            <a href="/Hxgh/insen/releases/download/v99.1.0/Insen-99.1.0-arm64-unsigned.dmg.sha256">sha</a>
            <a href="/Hxgh/insen/releases/download/v99.1.0/SHA256SUMS.txt">sums</a>"#;
        let links = extract_download_links(html, "https://github.com", "v99.1.0");
        assert_eq!(links.len(), 3);
        assert!(select_asset_link(&links, "99.1.0", Some(true)).is_err());
        let (name, url) = select_asset_link(&links, "99.1.0", Some(false)).unwrap();
        assert_eq!(name, "Insen-99.1.0-arm64-unsigned.dmg");
        assert!(updater::is_allowed_github_url(url));
        assert!(!updater::is_allowed_github_url(
            "https://evil.example/file.dmg"
        ));
        let checksum_urls = checksum_urls_from_links(&links, name);
        assert_eq!(checksum_urls.len(), 2);
        assert!(checksum_urls[0].ends_with("/SHA256SUMS.txt"));
        let hex = sha256_hex(b"dmg-payload");
        let sums = format!("{hex}  Insen-99.1.0-arm64-unsigned.dmg\n");
        assert_eq!(
            updater::parse_sha256_sums(&sums, "Insen-99.1.0-arm64-unsigned.dmg").as_deref(),
            Some(hex.as_str())
        );
    }

    #[test]
    fn multi_version_notes_require_latest_and_deduplicate() {
        let missing_latest = r#"[
            {"tag_name":"v0.3.4","draft":false,"prerelease":false,"body":"- 旧修复","assets":[]}
        ]"#;
        assert!(
            merge_notes_from_releases_json(missing_latest.as_bytes(), [0, 3, 3], [0, 3, 5])
                .is_none()
        );

        let complete = r#"[
            {"tag_name":"v0.3.3","draft":false,"prerelease":false,"body":"- 当前版本","assets":[]},
            {"tag_name":"v0.3.4","draft":false,"prerelease":false,"body":"- 共享优化\n- 修复 A","assets":[]},
            {"tag_name":"v0.3.5-beta.1","draft":false,"prerelease":true,"body":"- 测试版","assets":[]},
            {"tag_name":"v0.3.5","draft":false,"prerelease":false,"body":"- 共享优化\n- 修复 B","assets":[]}
        ]"#;
        let merged =
            merge_notes_from_releases_json(complete.as_bytes(), [0, 3, 3], [0, 3, 5]).unwrap();
        assert!(merged.contains("### v0.3.5"));
        assert!(merged.contains("### v0.3.4"));
        assert!(merged.contains("- 修复 B"));
        assert!(merged.contains("- 修复 A"));
        assert!(!merged.contains("- 测试版"));
        assert!(!merged.contains("- 当前版本"));
        assert_eq!(merged.matches("- 共享优化").count(), 1);
    }

    #[test]
    fn codesign_parser_distinguishes_real_team_id_from_adhoc() {
        let signed = "Executable=/Applications/Insen.app/Contents/MacOS/insen-core\nSignature size=8912\nTeamIdentifier=ABCD123456\n";
        assert_eq!(
            parse_codesign_signature(signed),
            (true, Some("ABCD123456".to_owned()))
        );

        let adhoc = "Executable=/tmp/Insen.app/Contents/MacOS/insen-core\nSignature=adhoc\nTeamIdentifier=not set\n";
        assert_eq!(parse_codesign_signature(adhoc), (false, None));

        let adhoc_with_team = "Signature=adhoc\nTeamIdentifier=ABCD123456\n";
        assert_eq!(parse_codesign_signature(adhoc_with_team), (false, None));
    }

    #[test]
    fn cache_cleanup_recognizes_signed_and_unsigned_dmgs() {
        assert!(should_keep_cache_file("Insen-99.1.0-arm64.dmg", [0, 3, 3]));
        assert!(should_keep_cache_file(
            "Insen-99.1.0-arm64-unsigned.dmg",
            [0, 3, 3]
        ));
        assert!(should_keep_cache_file(
            "Insen-99.1.0-arm64-unsigned.dmg.part",
            [0, 3, 3]
        ));
        assert!(should_keep_cache_file(
            "Insen-99.1.0-arm64.dmg.part.json",
            [0, 3, 3]
        ));
        assert!(!should_keep_cache_file("Insen-0.3.3-arm64.dmg", [0, 3, 3]));
        assert!(!should_keep_cache_file(
            "Insen-0.3.3-arm64-unsigned.dmg",
            [0, 3, 3]
        ));
        assert!(!should_keep_cache_file("Insen-99.1.0-other.dmg", [0, 3, 3]));
        assert!(!should_keep_cache_file("notes.txt", [0, 3, 3]));
    }
}
