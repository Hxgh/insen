//! Settings-only updater. Never accept download paths or URLs from the WebView.
use crate::kit::updater;
use reqwest::{
    Client, StatusCode,
    header::{CONTENT_LENGTH, CONTENT_RANGE, ETAG, IF_RANGE, LOCATION, RANGE},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tauri::{Emitter, Manager, State};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::watch,
};

const RELEASE: &str = "https://api.github.com/repos/Hxgh/insen/releases/latest";
const MANIFEST: &str = "https://github.com/Hxgh/insen/releases/latest/download/latest.json";
const HTML_LATEST: &str = "https://github.com/Hxgh/insen/releases/latest";
const REPO: &str = "Hxgh/insen";
const LIMIT: u64 = 128 * 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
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

#[derive(Clone, Serialize)]
pub struct Update {
    version: String,
    notes: String,
    size: Option<u64>,
    ready: bool,
    #[serde(skip)]
    hash: String,
    #[serde(skip)]
    url: String,
}

impl Update {
    fn name(&self) -> String {
        format!("Insen-{}-arm64.dmg", self.version)
    }

    fn verified(&self, size: u64, digest: Sha256) -> bool {
        size > 0
            && size <= LIMIT
            && self.size.is_none_or(|expected| size == expected)
            && format!("{:x}", digest.finalize()) == self.hash
    }
}

fn current_triplet() -> [u64; 3] {
    updater::parse_semver_triplet(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION")
}

fn release_to_update(release: Release) -> Result<Option<Update>> {
    let Some((ver, pre)) = updater::parse_semver(&release.tag_name) else {
        return Err("版本格式错误");
    };
    if release.draft || release.prerelease || !updater::candidate(current_triplet(), ver, pre, true)
    {
        return Ok(None);
    }
    let version = format!("{}.{}.{}", ver[0], ver[1], ver[2]);
    let name = format!("Insen-{version}-arm64.dmg");
    let asset = release
        .assets
        .into_iter()
        .find(|a| a.name == name && a.size <= LIMIT)
        .ok_or("缺少适用的安装包")?;
    let hash = asset
        .digest
        .as_deref()
        .and_then(updater::parse_sha256_digest)
        .ok_or("缺少安装包校验值")?;
    let url = asset
        .browser_download_url
        .filter(|u| updater::is_allowed_github_url(u))
        .unwrap_or_else(|| {
            format!("https://github.com/{REPO}/releases/download/v{version}/{name}")
        });
    Ok(Some(Update {
        version,
        notes: updater::clean_release_notes(release.body.as_deref().unwrap_or("")),
        size: (asset.size > 0).then_some(asset.size),
        ready: false,
        hash,
        url,
    }))
}

fn client() -> Result<Client> {
    Client::builder()
        .https_only(true)
        .user_agent(concat!("Insen/", env!("CARGO_PKG_VERSION")))
        .read_timeout(Duration::from_secs(25))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "网络初始化失败")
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

async fn read_limited_bytes(mut response: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|_| "读取版本失败")? {
        if data.len() + part.len() > max_bytes {
            return Err("发行信息过大");
        }
        data.extend_from_slice(&part);
    }
    Ok(data)
}

#[derive(Default)]
pub struct Updater {
    update: Mutex<Option<Update>>,
    control: Mutex<Option<watch::Sender<Control>>>,
    ready: Mutex<Option<(PathBuf, Update)>>,
}

#[tauri::command]
pub async fn check_update(
    app: tauri::AppHandle,
    state: State<'_, Updater>,
) -> Result<Option<Update>> {
    let client = client()?;
    let update = match resolve_json(&client, MANIFEST).await {
        Ok(result) => result,
        Err(_) => match resolve_json(&client, RELEASE).await {
            Ok(result) => result,
            Err(api_err) => resolve_html(&client, HTML_LATEST)
                .await
                .map_err(|_| api_err)?,
        },
    };

    let mut ready_entry = None;
    let update = match update {
        Some(mut cand) => {
            if let Some(dir) = cache_dir(&app) {
                let path = dir.join(cand.name());
                if let Some(size) = verify_cached_file(&path, &cand).await {
                    cand.ready = true;
                    cand.size = Some(size);
                    ready_entry = Some((path, cand.clone()));
                }
            }
            Some(cand)
        }
        None => None,
    };

    *state.ready.lock().unwrap() = ready_entry;
    *state.update.lock().unwrap() = update.clone();
    Ok(update)
}

async fn resolve_json(client: &Client, source: &str) -> Result<Option<Update>> {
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
    let data = read_limited_bytes(response, 512 * 1024).await?;
    release_to_update(serde_json::from_slice(&data).map_err(|_| "发行信息无效")?)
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

async fn resolve_html(client: &Client, url: &str) -> Result<Option<Update>> {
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
    let html_bytes = read_limited_bytes(resp, 1024 * 1024).await?;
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
    let name = format!("Insen-{version}-arm64.dmg");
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
        String::from_utf8_lossy(&read_limited_bytes(eresp, 1024 * 1024).await?).into_owned()
    } else {
        html.into_owned()
    };

    let links = extract_download_links(&assets_html, origin, &tag);
    let (_, dmg_url) = links
        .iter()
        .find(|(file, _)| file == &name)
        .ok_or("缺少适用的安装包")?;

    let sidecar_name = format!("{name}.sha256");
    let (_, checksum_url) = links
        .iter()
        .find(|(file, _)| file == &sidecar_name || file.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .ok_or("缺少安装包校验值")?;
    let (cresp, _) = get_allowed(client, checksum_url, &[], Duration::from_secs(15)).await?;
    if !cresp.status().is_success() {
        return Err("缺少安装包校验值");
    }
    let checksum_bytes = read_limited_bytes(cresp, 128 * 1024).await?;
    let hash = updater::parse_sha256_sums(&String::from_utf8_lossy(&checksum_bytes), &name)
        .ok_or("缺少安装包校验值")?;

    Ok(Some(Update {
        version,
        notes: String::new(),
        size: None,
        ready: false,
        hash,
        url: dmg_url.clone(),
    }))
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Control {
    Pause,
    Resume,
    Cancel,
}

#[tauri::command]
pub fn control_update(state: State<'_, Updater>, action: Control) {
    if let Some(sender) = state.control.lock().unwrap().as_ref() {
        let _ = sender.send(action);
    }
}

#[tauri::command]
pub async fn download_update(app: tauri::AppHandle, state: State<'_, Updater>) -> Result<()> {
    let update = state.update.lock().unwrap().clone().ok_or("请先检查更新")?;
    if let Some(dir) = cache_dir(&app) {
        let final_path = dir.join(update.name());
        if let Some(size) = verify_cached_file(&final_path, &update).await {
            let mut ready_update = update.clone();
            ready_update.ready = true;
            ready_update.size = Some(size);
            *state.ready.lock().unwrap() = Some((final_path, ready_update));
            let _ = app.emit("update-progress", 100);
            return Ok(());
        }
    }

    let (tx, rx) = watch::channel(Control::Resume);
    {
        let mut slot = state.control.lock().unwrap();
        if slot.is_some() {
            return Err("下载中");
        }
        *slot = Some(tx);
    }
    let result = download(&app, &update, rx).await;
    state.control.lock().unwrap().take();
    let path = result?;
    let mut ready_update = update;
    ready_update.ready = true;
    *state.ready.lock().unwrap() = Some((path, ready_update));
    Ok(())
}

fn cache_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path().app_cache_dir().ok().map(|d| d.join("updates"))
}

async fn verify_cached_file(path: &Path, update: &Update) -> Option<u64> {
    let mut file = tokio::fs::File::open(path).await.ok()?;
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await.ok()?;
        if n == 0 {
            break;
        }
        size = size.saturating_add(n as u64);
        if size > LIMIT {
            return None;
        }
        hash.update(&buf[..n]);
    }
    update.verified(size, hash).then_some(size)
}

fn part_paths(dir: &Path, name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let final_path = dir.join(name);
    let part_path = dir.join(format!("{name}.part"));
    let meta_path = dir.join(format!("{name}.part.json"));
    (final_path, part_path, meta_path)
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

async fn download(
    app: &tauri::AppHandle,
    update: &Update,
    mut rx: watch::Receiver<Control>,
) -> Result<PathBuf> {
    let dir = cache_dir(app).ok_or("缓存目录不可用")?;
    let io = "无法写入更新文件";
    let network = "下载失败，请重试";
    tokio::fs::create_dir_all(&dir).await.map_err(|_| io)?;
    let (final_path, part_path, meta_path) = part_paths(&dir, &update.name());

    if verify_cached_file(&final_path, update).await.is_some() {
        let _ = tokio::fs::remove_file(&part_path).await;
        let _ = tokio::fs::remove_file(&meta_path).await;
        return Ok(final_path);
    }

    let meta_opt = read_part_meta(&meta_path).await;
    let mut downloaded = if let Some(meta) = &meta_opt {
        if meta.version == update.version && meta.sha256 == update.hash {
            tokio::fs::metadata(&part_path)
                .await
                .map(|m| m.len())
                .unwrap_or(0)
        } else {
            let _ = tokio::fs::remove_file(&part_path).await;
            let _ = tokio::fs::remove_file(&meta_path).await;
            0
        }
    } else {
        let _ = tokio::fs::remove_file(&part_path).await;
        0
    };
    let mut etag = meta_opt.and_then(|m| m.etag);
    let mut expected_total = update.size;
    let http = client()?;
    let mut percent = 0u64;

    loop {
        let action = *rx.borrow_and_update();
        match action {
            Control::Cancel => {
                let _ = tokio::fs::remove_file(&part_path).await;
                let _ = tokio::fs::remove_file(&meta_path).await;
                return Err("已取消");
            }
            Control::Pause => {
                if rx.changed().await.is_err() {
                    return Err(network);
                }
                continue;
            }
            Control::Resume => {}
        }

        let mut response =
            open_download_stream(&http, &update.url, downloaded, etag.as_deref()).await?;

        if response.status() == StatusCode::RANGE_NOT_SATISFIABLE && downloaded > 0 {
            if verify_cached_file(&part_path, update).await.is_some() {
                tokio::fs::rename(&part_path, &final_path)
                    .await
                    .map_err(|_| io)?;
                let _ = tokio::fs::remove_file(&meta_path).await;
                let _ = app.emit("update-progress", 100);
                return Ok(final_path);
            }
            let _ = tokio::fs::remove_file(&part_path).await;
            let _ = tokio::fs::remove_file(&meta_path).await;
            downloaded = 0;
            etag = None;
            response = open_download_stream(&http, &update.url, 0, None).await?;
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
            return Err(network);
        }

        if let Some(tag) = response.headers().get(ETAG).and_then(|v| v.to_str().ok()) {
            etag = Some(tag.to_owned());
        }
        write_part_meta(
            &meta_path,
            &PartMeta {
                version: update.version.clone(),
                sha256: update.hash.clone(),
                etag: etag.clone(),
                total: expected_total,
            },
        )
        .await?;

        let mut file = if status == StatusCode::PARTIAL_CONTENT && downloaded > 0 {
            tokio::fs::OpenOptions::new()
                .write(true)
                .append(true)
                .open(&part_path)
                .await
                .map_err(|_| io)?
        } else {
            tokio::fs::File::create(&part_path).await.map_err(|_| io)?
        };

        let mut paused = false;
        let mut completed = false;
        loop {
            let inner_action = *rx.borrow_and_update();
            match inner_action {
                Control::Cancel => {
                    drop(file);
                    let _ = tokio::fs::remove_file(&part_path).await;
                    let _ = tokio::fs::remove_file(&meta_path).await;
                    return Err("已取消");
                }
                Control::Pause => {
                    let _ = file.flush().await;
                    let _ = file.sync_all().await;
                    paused = true;
                    break;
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
                chunk_res?
            };

            let Some(bytes) = next_chunk else {
                completed = true;
                break;
            };
            downloaded = downloaded.saturating_add(bytes.len() as u64);
            if downloaded > expected_total.unwrap_or(LIMIT).min(LIMIT) {
                return Err("安装包大小异常");
            }
            file.write_all(&bytes).await.map_err(|_| io)?;
            if let Some(total) = expected_total.filter(|&t| t > 0) {
                let next = (downloaded * 100 / total).min(100);
                if next != percent {
                    percent = next;
                    let _ = app.emit("update-progress", percent);
                }
            }
        }

        if completed {
            file.flush().await.map_err(|_| io)?;
            file.sync_all().await.map_err(|_| io)?;
            drop(file);
            break;
        }
        if paused {
            continue;
        }
    }

    if verify_cached_file(&part_path, update).await.is_none() {
        let _ = tokio::fs::remove_file(&part_path).await;
        let _ = tokio::fs::remove_file(&meta_path).await;
        return Err("安装包校验失败");
    }
    tokio::fs::rename(&part_path, &final_path)
        .await
        .map_err(|_| io)?;
    let _ = tokio::fs::remove_file(&meta_path).await;
    let _ = app.emit("update-progress", 100);
    Ok(final_path)
}

pub async fn cleanup_cache(app: tauri::AppHandle) {
    let Some(dir) = cache_dir(&app) else {
        return;
    };
    let current = current_triplet();
    let Ok(mut rd) = tokio::fs::read_dir(&dir).await else {
        return;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let name = entry.file_name();
        let raw = name.to_string_lossy();
        if raw.ends_with(".tmp") {
            let _ = tokio::fs::remove_file(entry.path()).await;
            continue;
        }
        let keep = raw
            .strip_prefix("Insen-")
            .and_then(|rest| rest.split('-').next())
            .and_then(updater::parse_semver_triplet)
            .is_some_and(|ver| ver > current);
        if !keep {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

#[tauri::command]
pub async fn open_update(state: State<'_, Updater>) -> Result<()> {
    let (path, update) = state.ready.lock().unwrap().clone().ok_or("请先下载更新")?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut file = std::fs::File::open(&path).map_err(|_| "安装包已移除")?;
        let mut hash = Sha256::new();
        let size = std::io::copy(&mut file, &mut hash).map_err(|_| "无法读取安装包")?;
        if !update.verified(size, hash) {
            return Err("安装包校验失败");
        }
        if std::process::Command::new("/usr/bin/open")
            .arg(path)
            .status()
            .is_ok_and(|s| s.success())
        {
            Ok(())
        } else {
            Err("无法打开安装包")
        }
    })
    .await
    .map_err(|_| "无法打开安装包")?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            body: Some("<!-- auto -->\n\n## 修复\n\n**Full Changelog**: https://github.com/Hxgh/insen/compare/v0.3.2...v99.1.0\n".into()),
            assets: vec![Asset {
                name: "Insen-99.1.0-arm64.dmg".into(),
                size: 3,
                digest: Some(format!("sha256:{:x}", Sha256::digest(b"abc"))),
                browser_download_url: None,
            }],
        }
    }

    #[test]
    fn only_new_stable_release_with_expected_asset() {
        assert!(release_to_update(release("v0.0.1")).unwrap().is_none());
        assert!(
            release_to_update(release("v99.1.0-beta.1"))
                .unwrap()
                .is_none()
        );
        assert!(release_to_update(release("v99.1.1")).is_err());
        let mut bad = release("v99.1.0");
        bad.assets[0].digest = None;
        assert!(release_to_update(bad).is_err());
        let update = release_to_update(release("v99.1.0")).unwrap().unwrap();
        assert_eq!(update.notes, "## 修复");
        assert!(update.verified(3, Sha256::new_with_prefix(b"abc")));
        assert!(!update.verified(3, Sha256::new_with_prefix(b"abd")));
    }

    #[test]
    fn extracts_html_links_and_sha256() {
        let html = r#"<a href="/Hxgh/insen/releases/download/v99.1.0/Insen-99.1.0-arm64.dmg">dmg</a>
            <a href="/Hxgh/insen/releases/download/v99.1.0/Insen-99.1.0-arm64.dmg.sha256">sha</a>"#;
        let links = extract_download_links(html, "https://github.com", "v99.1.0");
        assert_eq!(links.len(), 2);
        let hex = format!("{:x}", Sha256::digest(b"dmg-payload"));
        let sums = format!("{hex}  Insen-99.1.0-arm64.dmg\n");
        assert_eq!(
            updater::parse_sha256_sums(&sums, "Insen-99.1.0-arm64.dmg").as_deref(),
            Some(hex.as_str())
        );
        assert!(updater::is_allowed_github_url(&links[0].1));
        assert!(!updater::is_allowed_github_url(
            "https://evil.example/file.dmg"
        ));
    }
}
