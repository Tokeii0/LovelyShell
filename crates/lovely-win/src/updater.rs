//! GitHub Releases auto-updater for LovelyShell:
//! - Async latest-release version check via GitHub Releases API (`ureq` + `rustls`/`ring`)
//! - Streaming download with progress + cancellation + pure-Rust FIPS 180-4 SHA-256 verification
//! - Detached Windows PowerShell swap-and-relaunch helper (rollback-safe via `.old` backup)

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::error::{Result, WinError};

/// Official GitHub repository (`owner/name`) for LovelyShell releases.
pub const GITHUB_REPO: &str = "Tokeii0/LovelyShell";

/// Current compile-time application version.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Primary Windows x64 standalone executable release asset name.
pub const RELEASE_ASSET_NAME: &str = "lovelyshell-windows-x64.exe";

/// Release SHA-256 manifest asset name.
pub const CHECKSUM_ASSET_NAME: &str = "SHA256SUMS.txt";

const GITHUB_LATEST_API_URL: &str =
    "https://api.github.com/repos/Tokeii0/LovelyShell/releases/latest";
const USER_AGENT: &str = concat!("LovelyShell/", env!("CARGO_PKG_VERSION"));
const MAX_UPDATE_BYTES: u64 = 256 * 1024 * 1024;
const STREAM_CHUNK_SIZE: usize = 32 * 1024;
const PROGRESS_EMIT_BYTES: u64 = 64 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(80);

/// Wakeup callback invoked after posting an async updater event so the UI redraws immediately.
pub type UpdaterWakeup = Arc<dyn Fn() + Send + Sync>;

/// Metadata describing an available GitHub release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub html_url: String,
    pub download_url: String,
    pub download_size: u64,
    pub checksum_url: Option<String>,
}

/// Outcome emitted by [`check_latest_release_async`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate,
    Available(ReleaseInfo),
    Failed(String),
}

/// Progress and completion events emitted by [`download_and_verify_async`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateDownloadEvent {
    Progress { downloaded: u64, total: Option<u64> },
    Verifying,
    ReadyToInstall(PathBuf),
    Failed(String),
}

#[derive(Debug, Deserialize)]
struct GitHubReleasePayload {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAssetPayload>,
}

#[derive(Debug, Deserialize)]
struct GitHubAssetPayload {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

// ---------------------------------------------------------------------------
// Pure-Rust FIPS 180-4 SHA-256
// ---------------------------------------------------------------------------

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
    0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
    0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
    0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
    0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
    0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
    0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
    0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
    0xc671_78f2,
];

struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    block_len: usize,
    total_bytes: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: SHA256_INIT,
            block: [0u8; 64],
            block_len: 0,
            total_bytes: 0,
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(input.len() as u64);

        if self.block_len > 0 {
            let need = 64 - self.block_len;
            if input.len() < need {
                self.block[self.block_len..self.block_len + input.len()].copy_from_slice(input);
                self.block_len += input.len();
                return;
            }
            self.block[self.block_len..64].copy_from_slice(&input[..need]);
            let full_block = self.block;
            self.compress(&full_block);
            self.block_len = 0;
            input = &input[need..];
        }

        while input.len() >= 64 {
            let mut chunk = [0u8; 64];
            chunk.copy_from_slice(&input[..64]);
            self.compress(&chunk);
            input = &input[64..];
        }

        if !input.is_empty() {
            self.block[..input.len()].copy_from_slice(input);
            self.block_len = input.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    fn finalize_hex(mut self) -> String {
        let total_bits = self.total_bytes.wrapping_mul(8);
        self.block[self.block_len] = 0x80;
        self.block_len += 1;

        if self.block_len > 56 {
            self.block[self.block_len..64].fill(0);
            let full = self.block;
            self.compress(&full);
            self.block.fill(0);
        } else {
            self.block[self.block_len..56].fill(0);
        }

        self.block[56..64].copy_from_slice(&total_bits.to_be_bytes());
        let last = self.block;
        self.compress(&last);

        let mut hex = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write as _;
            let _ = write!(hex, "{word:08x}");
        }
        hex
    }
}

/// Compute lowercase hexadecimal FIPS 180-4 SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize_hex()
}

/// Compute lowercase hexadecimal FIPS 180-4 SHA-256 digest of a file by streaming 32 KiB chunks.
pub fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; STREAM_CHUNK_SIZE];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

// ---------------------------------------------------------------------------
// SemVer & SHA256SUMS helpers
// ---------------------------------------------------------------------------

/// Parse a SemVer tag or version string (e.g. `"v0.2.1"`, `"0.2.1"`, `"1.0.0-rc.1"`) into `(major, minor, patch)`.
pub fn parse_semver(tag: &str) -> Option<(u64, u64, u64)> {
    let trimmed = tag.trim();
    let no_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let core = no_v.split(['-', '+']).next()?.trim();
    if core.is_empty() {
        return None;
    }

    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = match parts.next() {
        Some(p) => p.parse::<u64>().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Return `true` when `candidate` parses to a strictly higher SemVer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Extract the lowercase 64-char SHA-256 hex digest for `filename` from a `SHA256SUMS.txt` manifest.
///
/// Supports both `hash  filename` and `hash *filename` (as well as relative paths like `dist/filename`).
pub fn parse_sha256sums(content: &str, filename: &str) -> Option<String> {
    let target = filename.trim();
    if target.is_empty() {
        return None;
    }

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut iter = line.splitn(2, |c: char| c.is_ascii_whitespace());
        let hash = iter.next()?.trim();
        let rest = iter.next()?.trim();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let entry_name = rest.trim_start_matches('*').trim();
        let entry_leaf = entry_name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(entry_name);
        if entry_name.eq_ignore_ascii_case(target) || entry_leaf.eq_ignore_ascii_case(target) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Async GitHub Release Check, Streaming Download & Detached Install
// ---------------------------------------------------------------------------

fn build_updater_agent(read_timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(read_timeout)
        .timeout_write(Duration::from_secs(15))
        .build()
}

/// Query GitHub Releases latest endpoint on a background thread and report whether a newer version exists.
pub fn check_latest_release_async(
    current_version: &str,
    api_url_override: Option<String>,
    wakeup: Option<UpdaterWakeup>,
) -> mpsc::Receiver<UpdateCheckOutcome> {
    let (tx, rx) = mpsc::channel();
    let current = current_version.to_string();
    let url = api_url_override.unwrap_or_else(|| GITHUB_LATEST_API_URL.to_string());

    let spawn = std::thread::Builder::new()
        .name("lovely-update-check".into())
        .spawn(move || {
            let outcome = check_latest_release_blocking(&current, &url);
            let _ = tx.send(outcome);
            if let Some(cb) = wakeup {
                cb();
            }
        });

    if let Err(err) = spawn {
        tracing::warn!(error = %err, "failed to spawn update check thread");
    }

    rx
}

fn check_latest_release_blocking(current_version: &str, api_url: &str) -> UpdateCheckOutcome {
    let agent = build_updater_agent(Duration::from_secs(15));
    let response = match agent
        .get(api_url)
        .set("User-Agent", USER_AGENT)
        .set("Accept", "application/vnd.github+json")
        .set("X-GitHub-Api-Version", "2022-11-28")
        .call()
    {
        Ok(resp) => resp,
        Err(ureq::Error::Status(403 | 429, _)) => {
            return UpdateCheckOutcome::Failed("请求受限".into());
        }
        Err(ureq::Error::Status(404, _)) => {
            return UpdateCheckOutcome::Failed("暂无安装包".into());
        }
        Err(ureq::Error::Status(status, _)) => {
            tracing::debug!(status, url = %api_url, "update check HTTP status");
            return UpdateCheckOutcome::Failed("检查失败".into());
        }
        Err(ureq::Error::Transport(err)) => {
            tracing::debug!(error = %err, url = %api_url, "update check transport error");
            return UpdateCheckOutcome::Failed("连接失败".into());
        }
    };

    let body = match response.into_string() {
        Ok(s) => s,
        Err(_) => return UpdateCheckOutcome::Failed("检查失败".into()),
    };

    let payload: GitHubReleasePayload = match serde_json::from_str(&body) {
        Ok(p) => p,
        Err(_) => return UpdateCheckOutcome::Failed("检查失败".into()),
    };

    let tag = payload.tag_name.trim().to_string();
    let version = tag
        .strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(&tag)
        .to_string();

    if !is_newer_version(current_version, &tag) {
        return UpdateCheckOutcome::UpToDate;
    }

    let exe_asset = payload
        .assets
        .iter()
        .find(|a| {
            a.name.eq_ignore_ascii_case(RELEASE_ASSET_NAME)
                && !a.browser_download_url.trim().is_empty()
        })
        .or_else(|| {
            payload.assets.iter().find(|a| {
                a.name.to_ascii_lowercase().ends_with(".exe")
                    && !a.browser_download_url.trim().is_empty()
            })
        });

    let Some(exe_asset) = exe_asset else {
        return UpdateCheckOutcome::Failed("暂无安装包".into());
    };

    let checksum_url = payload
        .assets
        .iter()
        .find(|a| {
            a.name.eq_ignore_ascii_case(CHECKSUM_ASSET_NAME)
                && !a.browser_download_url.trim().is_empty()
        })
        .map(|a| a.browser_download_url.clone());

    let html_url = if payload.html_url.trim().is_empty() {
        format!("https://github.com/{GITHUB_REPO}/releases/tag/{tag}")
    } else {
        payload.html_url
    };

    UpdateCheckOutcome::Available(ReleaseInfo {
        version,
        tag,
        notes: payload.body.unwrap_or_default().trim().to_string(),
        html_url,
        download_url: exe_asset.browser_download_url.clone(),
        download_size: exe_asset.size,
        checksum_url,
    })
}

/// Stream-download an update executable to `%TEMP%\lovelyshell-update\`, verify its SHA-256
/// against `SHA256SUMS.txt` when available, and emit progress/status events to the caller.
pub fn download_and_verify_async(
    info: ReleaseInfo,
    cancel: Arc<AtomicBool>,
    wakeup: Option<UpdaterWakeup>,
) -> mpsc::Receiver<UpdateDownloadEvent> {
    let (tx, rx) = mpsc::channel();

    let spawn = std::thread::Builder::new()
        .name("lovely-update-download".into())
        .spawn(move || {
            run_download_and_verify(info, cancel, &tx, &wakeup);
        });

    if let Err(err) = spawn {
        tracing::warn!(error = %err, "failed to spawn update download thread");
    }

    rx
}

fn emit_download(
    tx: &mpsc::Sender<UpdateDownloadEvent>,
    wakeup: &Option<UpdaterWakeup>,
    ev: UpdateDownloadEvent,
) -> bool {
    let ok = tx.send(ev).is_ok();
    if ok && let Some(cb) = wakeup {
        cb();
    }
    ok
}

fn sanitize_version_for_filename(version: &str) -> String {
    let cleaned: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(32)
        .collect();
    if cleaned.is_empty() {
        "latest".to_string()
    } else {
        cleaned
    }
}

fn url_asset_basename(url: &str) -> &str {
    let no_query = url.split(['?', '#']).next().unwrap_or(url);
    no_query
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(RELEASE_ASSET_NAME)
}

fn run_download_and_verify(
    info: ReleaseInfo,
    cancel: Arc<AtomicBool>,
    tx: &mpsc::Sender<UpdateDownloadEvent>,
    wakeup: &Option<UpdaterWakeup>,
) {
    if cancel.load(Ordering::SeqCst) {
        let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("已取消".into()));
        return;
    }

    let update_dir = std::env::temp_dir().join("lovelyshell-update");
    if fs::create_dir_all(&update_dir).is_err() {
        let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("下载失败".into()));
        return;
    }

    let safe_ver = sanitize_version_for_filename(&info.version);
    let part_path = update_dir.join(format!("lovelyshell-{safe_ver}.exe.part"));
    let final_path = update_dir.join(format!("lovelyshell-{safe_ver}.exe"));

    let agent = build_updater_agent(Duration::from_secs(60));
    let response = match agent
        .get(&info.download_url)
        .set("User-Agent", USER_AGENT)
        .call()
    {
        Ok(resp) => resp,
        Err(ureq::Error::Status(403 | 429, _)) => {
            let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("请求受限".into()));
            return;
        }
        Err(ureq::Error::Transport(_)) => {
            let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("连接失败".into()));
            return;
        }
        Err(_) => {
            let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("下载失败".into()));
            return;
        }
    };

    let header_len = response
        .header("Content-Length")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&n| n > 0);
    let total = header_len.or((info.download_size > 0).then_some(info.download_size));

    if let Some(t) = total
        && t > MAX_UPDATE_BYTES
    {
        let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("安装包过大".into()));
        return;
    }

    let mut file = match File::create(&part_path) {
        Ok(f) => f,
        Err(_) => {
            let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("写入失败".into()));
            return;
        }
    };

    let mut reader = response.into_reader();
    let mut hasher = Sha256::new();
    let mut buf = [0u8; STREAM_CHUNK_SIZE];
    let mut downloaded: u64 = 0;
    let mut last_emit_bytes: u64 = 0;
    let mut last_emit_time = Instant::now();

    let _ = emit_download(
        tx,
        wakeup,
        UpdateDownloadEvent::Progress { downloaded: 0, total },
    );

    loop {
        if cancel.load(Ordering::SeqCst) {
            drop(file);
            let _ = fs::remove_file(&part_path);
            let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("已取消".into()));
            return;
        }

        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                drop(file);
                let _ = fs::remove_file(&part_path);
                let msg = if cancel.load(Ordering::SeqCst) {
                    "已取消"
                } else {
                    "下载中断"
                };
                let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed(msg.into()));
                return;
            }
        };

        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > MAX_UPDATE_BYTES {
            drop(file);
            let _ = fs::remove_file(&part_path);
            let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("安装包过大".into()));
            return;
        }

        if file.write_all(&buf[..n]).is_err() {
            drop(file);
            let _ = fs::remove_file(&part_path);
            let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("写入失败".into()));
            return;
        }
        hasher.update(&buf[..n]);

        if downloaded.saturating_sub(last_emit_bytes) >= PROGRESS_EMIT_BYTES
            || last_emit_time.elapsed() >= PROGRESS_EMIT_INTERVAL
        {
            last_emit_bytes = downloaded;
            last_emit_time = Instant::now();
            if !emit_download(
                tx,
                wakeup,
                UpdateDownloadEvent::Progress { downloaded, total },
            ) {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return;
            }
        }
    }

    if file.flush().is_err() || downloaded == 0 {
        drop(file);
        let _ = fs::remove_file(&part_path);
        let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("下载失败".into()));
        return;
    }
    drop(file);

    if cancel.load(Ordering::SeqCst) {
        let _ = fs::remove_file(&part_path);
        let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("已取消".into()));
        return;
    }

    if downloaded > last_emit_bytes {
        let _ = emit_download(
            tx,
            wakeup,
            UpdateDownloadEvent::Progress { downloaded, total },
        );
    }

    let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Verifying);

    let computed_sha256 = hasher.finalize_hex();
    if let Some(ref checksum_url) = info.checksum_url {
        let sums_body = match agent
            .get(checksum_url)
            .set("User-Agent", USER_AGENT)
            .call()
            .ok()
            .and_then(|r| r.into_string().ok())
        {
            Some(s) => s,
            None => {
                let _ = fs::remove_file(&part_path);
                let _ =
                    emit_download(tx, wakeup, UpdateDownloadEvent::Failed("文件校验失败".into()));
                return;
            }
        };

        let asset_basename = url_asset_basename(&info.download_url);
        let expected = parse_sha256sums(&sums_body, RELEASE_ASSET_NAME)
            .or_else(|| parse_sha256sums(&sums_body, asset_basename));

        match expected {
            Some(expected_hex) if expected_hex.eq_ignore_ascii_case(&computed_sha256) => {}
            _ => {
                let _ = fs::remove_file(&part_path);
                let _ =
                    emit_download(tx, wakeup, UpdateDownloadEvent::Failed("文件校验失败".into()));
                return;
            }
        }
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    if fs::rename(&part_path, &final_path).is_err() {
        let _ = fs::remove_file(&part_path);
        let _ = emit_download(tx, wakeup, UpdateDownloadEvent::Failed("写入失败".into()));
        return;
    }

    let _ = emit_download(
        tx,
        wakeup,
        UpdateDownloadEvent::ReadyToInstall(final_path),
    );
}

fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Build the Windows PowerShell swap-and-relaunch script contents for replacing `target_exe`
/// with `staged_exe` once `parent_pid` exits.
pub fn build_apply_update_script(
    parent_pid: u32,
    target_exe: &Path,
    staged_exe: &Path,
    script_path: &Path,
) -> String {
    let target_q = ps_single_quote(&target_exe.to_string_lossy());
    let staged_q = ps_single_quote(&staged_exe.to_string_lossy());
    let backup_q = ps_single_quote(&format!("{}.old", target_exe.to_string_lossy()));
    let script_q = ps_single_quote(&script_path.to_string_lossy());

    format!(
        "$ErrorActionPreference = 'Stop'\r\n\
$parentPid = {parent_pid}\r\n\
$targetExe = {target_q}\r\n\
$stagedExe = {staged_q}\r\n\
$backupExe = {backup_q}\r\n\
$selfScript = {script_q}\r\n\
for ($i = 0; $i -lt 300; $i++) {{\r\n\
    if ($null -eq (Get-Process -Id $parentPid -ErrorAction SilentlyContinue)) {{ break }}\r\n\
    Start-Sleep -Milliseconds 50\r\n\
}}\r\n\
$swapped = $false\r\n\
for ($attempt = 0; $attempt -lt 20; $attempt++) {{\r\n\
    try {{\r\n\
        if (Test-Path -LiteralPath $backupExe) {{ Remove-Item -LiteralPath $backupExe -Force -ErrorAction SilentlyContinue }}\r\n\
        if (Test-Path -LiteralPath $targetExe) {{ Move-Item -LiteralPath $targetExe -Destination $backupExe -Force }}\r\n\
        try {{\r\n\
            Move-Item -LiteralPath $stagedExe -Destination $targetExe -Force\r\n\
            $swapped = $true\r\n\
            break\r\n\
        }} catch {{\r\n\
            if (Test-Path -LiteralPath $backupExe) {{\r\n\
                Move-Item -LiteralPath $backupExe -Destination $targetExe -Force -ErrorAction SilentlyContinue\r\n\
            }}\r\n\
            throw\r\n\
        }}\r\n\
    }} catch {{\r\n\
        Start-Sleep -Milliseconds 150\r\n\
    }}\r\n\
}}\r\n\
if ($swapped) {{\r\n\
    try {{ Start-Process -FilePath $targetExe }} catch {{}}\r\n\
    Start-Sleep -Milliseconds 300\r\n\
    Remove-Item -LiteralPath $backupExe -Force -ErrorAction SilentlyContinue\r\n\
}}\r\n\
Remove-Item -LiteralPath $selfScript -Force -ErrorAction SilentlyContinue\r\n"
    )
}

fn write_ps1_with_utf8_bom(path: &Path, script: &str) -> std::io::Result<()> {
    let mut bytes = Vec::with_capacity(3 + script.len());
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(script.as_bytes());
    fs::write(path, bytes)
}

/// Stage `%TEMP%\lovelyshell-update\apply-update.ps1` and spawn a hidden detached PowerShell
/// helper that waits for this process to exit, swaps the executable safely with `.old` rollback,
/// and relaunches the updated `lovelyshell.exe`.
pub fn apply_staged_update_and_relaunch(staged_exe: &Path) -> Result<()> {
    if !staged_exe.is_file() {
        return Err(WinError::OpenFailed("更新文件不存在".into()));
    }

    let current_exe = std::env::current_exe()?;
    let update_dir = std::env::temp_dir().join("lovelyshell-update");
    fs::create_dir_all(&update_dir)?;
    let script_path = update_dir.join("apply-update.ps1");

    let script = build_apply_update_script(
        std::process::id(),
        &current_exe,
        staged_exe,
        &script_path,
    );
    write_ps1_with_utf8_bom(&script_path, &script)?;

    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(&script_path);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd.spawn()
        .map_err(|e| WinError::OpenFailed(format!("启动更新程序失败: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn read_http_req_line(stream: &mut std::net::TcpStream) -> (String, String) {
        let mut reader = BufReader::new(stream.try_clone().expect("clone tcp"));
        let mut req_line = String::new();
        reader.read_line(&mut req_line).expect("req line");
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).expect("header");
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            headers.push_str(&line);
        }
        (req_line, headers)
    }

    #[test]
    fn sha256_matches_standard_nist_fips_180_4_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 448-bit (56-byte) boundary spans two compression blocks
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // Multi-block streaming file verification (1,000,000 'a' bytes)
        let dir = std::env::temp_dir().join(format!("lovelyshell-sha-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("million_a.bin");
        fs::write(&file_path, vec![b'a'; 1_000_000]).unwrap();
        assert_eq!(
            sha256_file_hex(&file_path).unwrap(),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn semver_parsing_and_comparison_work_cleanly() {
        assert_eq!(parse_semver("v0.1.0"), Some((0, 1, 0)));
        assert_eq!(parse_semver("V1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_semver("2.4"), Some((2, 4, 0)));
        assert_eq!(parse_semver("0.2.0-beta.1+build"), Some((0, 2, 0)));
        assert_eq!(parse_semver("invalid"), None);
        assert_eq!(parse_semver("1.2.3.4"), None);

        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.9.9", "v1.0.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("0.1.0", "not-a-version"));
    }

    #[test]
    fn parse_sha256sums_supports_spaces_asterisk_and_subpaths() {
        let hash1 = "a".repeat(64);
        let hash2 = "B".repeat(64);
        let manifest = format!(
            "# release checksums\n\
             {hash1}  {RELEASE_ASSET_NAME}\r\n\
             {hash2} *dist/lovelyshell-windows-x64.zip\n\
             badhash  {RELEASE_ASSET_NAME}\n"
        );

        assert_eq!(
            parse_sha256sums(&manifest, RELEASE_ASSET_NAME).as_deref(),
            Some(hash1.as_str())
        );
        assert_eq!(
            parse_sha256sums(&manifest, "lovelyshell-windows-x64.zip").as_deref(),
            Some("b".repeat(64).as_str())
        );
        assert_eq!(parse_sha256sums(&manifest, "missing.exe"), None);
    }

    #[test]
    fn check_latest_release_handles_available_up_to_date_and_rate_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock github");
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            // 1) Available v0.2.0 release
            let (mut s1, _) = listener.accept().expect("accept 1");
            let (req1, headers1) = read_http_req_line(&mut s1);
            assert!(req1.starts_with("GET /releases/latest "));
            assert!(headers1.to_ascii_lowercase().contains("user-agent: lovelyshell/"));
            let body1 = format!(
                r#"{{"tag_name":"v0.2.0","body":"- 新增自动更新","html_url":"https://github.com/Tokeii0/LovelyShell/releases/tag/v0.2.0","assets":[{{"name":"{RELEASE_ASSET_NAME}","browser_download_url":"http://{addr}/dl.exe","size":4096}},{{"name":"{CHECKSUM_ASSET_NAME}","browser_download_url":"http://{addr}/SHA256SUMS.txt","size":120}}]}}"#
            );
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body1.len(),
                body1
            );
            s1.write_all(resp1.as_bytes()).ok();
            drop(s1);

            // 2) UpToDate (v0.1.0)
            let (mut s2, _) = listener.accept().expect("accept 2");
            let _ = read_http_req_line(&mut s2);
            let body2 = r#"{"tag_name":"v0.1.0","body":"","html_url":"","assets":[]}"#;
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body2.len(),
                body2
            );
            s2.write_all(resp2.as_bytes()).ok();
            drop(s2);

            // 3) 403 rate limit
            let (mut s3, _) = listener.accept().expect("accept 3");
            let _ = read_http_req_line(&mut s3);
            let resp3 = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            s3.write_all(resp3.as_bytes()).ok();
        });

        let api_url = format!("http://{addr}/releases/latest");
        let r1 = check_latest_release_async("0.1.0", Some(api_url.clone()), None)
            .recv_timeout(Duration::from_secs(5))
            .expect("recv 1");
        match r1 {
            UpdateCheckOutcome::Available(info) => {
                assert_eq!(info.version, "0.2.0");
                assert_eq!(info.tag, "v0.2.0");
                assert_eq!(info.notes, "- 新增自动更新");
                assert_eq!(info.download_size, 4096);
                assert!(info.checksum_url.is_some());
            }
            other => panic!("expected Available, got {other:?}"),
        }

        let r2 = check_latest_release_async("0.1.0", Some(api_url.clone()), None)
            .recv_timeout(Duration::from_secs(5))
            .expect("recv 2");
        assert_eq!(r2, UpdateCheckOutcome::UpToDate);

        let r3 = check_latest_release_async("0.1.0", Some(api_url), None)
            .recv_timeout(Duration::from_secs(5))
            .expect("recv 3");
        assert_eq!(r3, UpdateCheckOutcome::Failed("请求受限".into()));

        server.join().unwrap();
    }

    #[test]
    fn download_and_verify_passes_valid_sha256_and_rejects_tampered() {
        let payload: Vec<u8> = (0..100_000).map(|i| (i % 251) as u8).collect();
        let valid_hash = sha256_hex(&payload);
        let bad_hash = "0".repeat(64);
        let payload_clone = payload.clone();

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock dl");
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            // Pass 1: exe + valid SHA256SUMS.txt
            let (mut s1, _) = listener.accept().expect("dl 1");
            let _ = read_http_req_line(&mut s1);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload_clone.len()
            );
            s1.write_all(head.as_bytes()).ok();
            s1.write_all(&payload_clone).ok();
            drop(s1);

            let (mut s2, _) = listener.accept().expect("sums 1");
            let _ = read_http_req_line(&mut s2);
            let sums = format!("{valid_hash}  {RELEASE_ASSET_NAME}\n");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sums.len(),
                sums
            );
            s2.write_all(resp.as_bytes()).ok();
            drop(s2);

            // Pass 2: exe + tampered SHA256SUMS.txt
            let (mut s3, _) = listener.accept().expect("dl 2");
            let _ = read_http_req_line(&mut s3);
            let head2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload_clone.len()
            );
            s3.write_all(head2.as_bytes()).ok();
            s3.write_all(&payload_clone).ok();
            drop(s3);

            let (mut s4, _) = listener.accept().expect("sums 2");
            let _ = read_http_req_line(&mut s4);
            let bad_sums = format!("{bad_hash}  {RELEASE_ASSET_NAME}\n");
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                bad_sums.len(),
                bad_sums
            );
            s4.write_all(resp2.as_bytes()).ok();
        });

        // 1) Valid SHA-256 download succeeds
        let info_ok = ReleaseInfo {
            version: format!("9.9.1-test-{}", std::process::id()),
            tag: "v9.9.1".into(),
            notes: String::new(),
            html_url: String::new(),
            download_url: format!("http://{addr}/{RELEASE_ASSET_NAME}"),
            download_size: payload.len() as u64,
            checksum_url: Some(format!("http://{addr}/{CHECKSUM_ASSET_NAME}")),
        };
        let rx_ok = download_and_verify_async(info_ok, Arc::new(AtomicBool::new(false)), None);
        let mut saw_progress = false;
        let mut saw_verifying = false;
        let mut staged_path = None;
        for ev in rx_ok {
            match ev {
                UpdateDownloadEvent::Progress { .. } => saw_progress = true,
                UpdateDownloadEvent::Verifying => saw_verifying = true,
                UpdateDownloadEvent::ReadyToInstall(p) => {
                    staged_path = Some(p);
                    break;
                }
                UpdateDownloadEvent::Failed(e) => panic!("unexpected failure: {e}"),
            }
        }
        assert!(saw_progress && saw_verifying);
        let staged = staged_path.expect("staged exe path");
        assert_eq!(fs::read(&staged).unwrap(), payload);
        let _ = fs::remove_file(&staged);

        // 2) Tampered SHA-256 fails cleanly with `文件校验失败`
        let info_bad = ReleaseInfo {
            version: format!("9.9.2-test-{}", std::process::id()),
            tag: "v9.9.2".into(),
            notes: String::new(),
            html_url: String::new(),
            download_url: format!("http://{addr}/{RELEASE_ASSET_NAME}"),
            download_size: payload.len() as u64,
            checksum_url: Some(format!("http://{addr}/{CHECKSUM_ASSET_NAME}")),
        };
        let rx_bad = download_and_verify_async(info_bad, Arc::new(AtomicBool::new(false)), None);
        let mut got_err = None;
        for ev in rx_bad {
            if let UpdateDownloadEvent::Failed(e) = ev {
                got_err = Some(e);
                break;
            }
        }
        assert_eq!(got_err.as_deref(), Some("文件校验失败"));
        server.join().unwrap();
    }

    #[test]
    fn apply_update_script_escapes_paths_and_includes_rollback() {
        let script = build_apply_update_script(
            4242,
            Path::new(r"E:\User's Apps\LovelyShell\lovelyshell.exe"),
            Path::new(r"C:\Temp\lovelyshell-0.2.0.exe"),
            Path::new(r"C:\Temp\apply-update.ps1"),
        );
        assert!(script.contains("$parentPid = 4242"));
        assert!(script.contains("'E:\\User''s Apps\\LovelyShell\\lovelyshell.exe'"));
        assert!(script.contains("$backupExe"));
        assert!(script.contains("Start-Process -FilePath $targetExe"));
    }

    #[test]
    fn apply_update_script_writes_utf8_bom_and_preserves_chinese_paths() {
        let target = Path::new(r"C:\Users\中文用户\桌面\LovelyShell\lovelyshell.exe");
        let staged = Path::new(r"C:\Users\中文用户\AppData\Local\Temp\lovelyshell-0.2.0.exe");
        let tmp_script = std::env::temp_dir().join(format!(
            "lovelyshell-bom-test-{}.ps1",
            std::process::id()
        ));

        let script = build_apply_update_script(9988, target, staged, &tmp_script);
        write_ps1_with_utf8_bom(&tmp_script, &script).expect("write ps1 with UTF-8 BOM");

        let raw = fs::read(&tmp_script).expect("read ps1 bytes");
        let _ = fs::remove_file(&tmp_script);

        assert!(
            raw.starts_with(&[0xEF, 0xBB, 0xBF]),
            "PowerShell 5.1 .ps1 script must start with 3-byte UTF-8 BOM"
        );
        let decoded = std::str::from_utf8(&raw[3..]).expect("valid UTF-8 body after BOM");
        assert_eq!(decoded, script);
        assert!(decoded.contains(r"C:\Users\中文用户\桌面\LovelyShell\lovelyshell.exe"));
        assert!(decoded.contains(r"C:\Users\中文用户\AppData\Local\Temp\lovelyshell-0.2.0.exe"));
    }

    #[test]
    fn download_cancel_emits_cancelled_event() {
        let info = ReleaseInfo {
            version: "9.9.9".into(),
            tag: "v9.9.9".into(),
            notes: String::new(),
            html_url: String::new(),
            download_url: "http://127.0.0.1:1/never-reached.exe".into(),
            download_size: 1024,
            checksum_url: None,
        };
        let cancel = Arc::new(AtomicBool::new(true));
        let rx = download_and_verify_async(info, cancel, None);
        let ev = rx.recv_timeout(Duration::from_secs(3)).expect("cancelled event");
        assert_eq!(ev, UpdateDownloadEvent::Failed("已取消".into()));
    }
}
