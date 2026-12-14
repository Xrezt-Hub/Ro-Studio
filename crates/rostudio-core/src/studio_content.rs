//! On-demand downloader and local cache manager for Roblox Studio's built-in
//! content packages (default character/player scripts, fonts, textures, sounds,
//! terrain materials, BuiltInPlugins, and ReflectionMetadata.xml).

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// `(package_zip, target_subdir)` pairs unpacked under the Studio content root.
const PACKAGES: &[(&str, &str)] = &[
    ("content-avatar.zip", "content/avatar"),
    ("content-configs.zip", "content/configs"),
    ("content-fonts.zip", "content/fonts"),
    ("content-models.zip", "content/models"),
    ("content-sky.zip", "content/sky"),
    ("content-sounds.zip", "content/sounds"),
    ("content-textures2.zip", "content/textures"),
    ("content-textures3.zip", "PlatformContent/pc/textures"),
    ("content-terrain.zip", "PlatformContent/pc/terrain"),
    ("content-platform-fonts.zip", "PlatformContent/pc/fonts"),
    ("extracontent-scripts.zip", "ExtraContent/scripts"),
    ("extracontent-models.zip", "ExtraContent/models"),
    ("extracontent-textures.zip", "ExtraContent/textures"),
    ("BuiltInPlugins.zip", "BuiltInPlugins"),
];

/// Individual files extracted from large archives via HTTP `Range` requests.
const SINGLE_FILES: &[(&str, &str)] = &[("RobloxStudio.zip", "ReflectionMetadata.xml")];

const VERSION_URL: &str = "https://clientsettingscdn.roblox.com/v2/client-version/WindowsStudio64";
const CDN: &str = "https://setup.rbxcdn.com";
const MARKER: &str = ".rostudio-studio-version";
const CONTENT_REVISION: &str = "legacy-textures-1";

const CLASSIC_OOF_PKG: &str = "version-58ed123c874e44c1-content-sounds.zip";

const LUA_PACKAGE_REQUIRED_FILES: &[&str] = &[
    "Packages/_Index/BuilderIcons/BuilderIcons/BuilderIcons.json",
    "Packages/_Index/BuilderIcons/BuilderIcons/Font/BuilderIcons-Regular.ttf",
    "Packages/_Index/BuilderIcons/BuilderIcons/Font/BuilderIcons-Filled.ttf",
    "Packages/_Index/FoundationImages/FoundationImages/SpriteSheets/img_set_1x_4.png",
];

#[cfg(target_os = "android")]
const PARALLEL_PACKAGES: usize = 2;
#[cfg(not(target_os = "android"))]
const PARALLEL_PACKAGES: usize = 3;
const PARALLEL_LEGACY: usize = 2;

const MAX_ATTEMPTS: u32 = 5;
const IO_CHUNK_BYTES: usize = 64 * 1024;
const TIMEOUT_CONNECT: Duration = Duration::from_secs(20);
const TIMEOUT_RESPONSE: Duration = Duration::from_secs(45);
const TIMEOUT_STREAM_READ: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------------
// Paths & installation state
// ---------------------------------------------------------------------------

/// Target directory for downloaded Studio content.
pub fn install_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("ROSTUDIO_STUDIO_DOWNLOAD_DIR") {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    crate::paths::data().join("rostudio/studio")
}

/// Returns the downloaded Studio content root if a completed install marker exists.
pub fn installed() -> Option<PathBuf> {
    let root = install_dir();
    root.join(MARKER).is_file().then_some(root)
}

/// Path to the cached classic `uuhhh.wav` sound.
pub fn classic_oof() -> PathBuf {
    crate::paths::data().join("rostudio/sounds/uuhhh.wav")
}

/// True when the official `BuiltInPlugins` directory is present in the active Studio root.
pub fn builtin_plugins_installed() -> bool {
    crate::default_scripts::studio_dir()
        .map(|root| root.join("BuiltInPlugins").is_dir())
        .unwrap_or(false)
}

/// True when all required Studio packages, UI textures, ViewSelector, LuaPackages
/// assets, and single-file extracts are present locally.
pub fn is_fully_cached() -> bool {
    let Some(root) = crate::default_scripts::studio_dir() else {
        return false;
    };
    if root != install_dir() {
        return true;
    }
    root.join(MARKER).is_file()
        && missing_packages(&root).is_empty()
        && has_view_selector(&root)
        && has_lua_package_assets(&root)
        && has_studio_ui_textures(&root)
        && SINGLE_FILES.iter().all(|(_, f)| root.join(f).is_file())
}

// ---------------------------------------------------------------------------
// Live UI progress, generation tracking, and message queue
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadUiStatus {
    Idle,
    Downloading(String),
    Ready,
    OfflineError(String),
}

#[derive(Clone, Debug, Default)]
pub struct DownloadProgress {
    pub stage: String,
    pub packages_done: u32,
    pub packages_total: u32,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

static DOWNLOAD_STATUS: Mutex<DownloadUiStatus> = Mutex::new(DownloadUiStatus::Idle);
static INSTALL_GENERATION: AtomicU64 = AtomicU64::new(0);
static PACKAGES_DONE: AtomicU32 = AtomicU32::new(0);
static PACKAGES_TOTAL: AtomicU32 = AtomicU32::new(0);
static BYTES_DONE: AtomicU64 = AtomicU64::new(0);
static BYTES_TOTAL: AtomicU64 = AtomicU64::new(0);
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static MESSAGES: Mutex<Vec<(bool, String)>> = Mutex::new(Vec::new());

struct ActiveJobGuard;
impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        IN_FLIGHT.store(false, Ordering::Release);
    }
}

pub fn download_ui_status() -> DownloadUiStatus {
    DOWNLOAD_STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_ui_status(status: DownloadUiStatus) {
    *DOWNLOAD_STATUS.lock().unwrap_or_else(|e| e.into_inner()) = status;
}

/// Surfaces an explicit offline or connectivity error to the Studio Content UI.
pub fn set_offline_error(msg: impl Into<String>) {
    set_ui_status(DownloadUiStatus::OfflineError(msg.into()));
}

/// Returns a snapshot of live download progress for bootstrapper/splash UI.
pub fn download_progress() -> DownloadProgress {
    let stage = match download_ui_status() {
        DownloadUiStatus::Downloading(s) => s,
        DownloadUiStatus::Ready => "Studio assets ready".to_owned(),
        DownloadUiStatus::OfflineError(e) => e,
        DownloadUiStatus::Idle => String::new(),
    };
    DownloadProgress {
        stage,
        packages_done: PACKAGES_DONE.load(Ordering::Relaxed),
        packages_total: PACKAGES_TOTAL.load(Ordering::Relaxed),
        bytes_done: BYTES_DONE.load(Ordering::Relaxed),
        bytes_total: BYTES_TOTAL.load(Ordering::Relaxed),
    }
}

/// Monotonic counter incremented whenever Studio content completes an install or upgrade.
pub fn install_generation() -> u64 {
    INSTALL_GENERATION.load(Ordering::Acquire)
}

fn advance_install_generation() {
    INSTALL_GENERATION.fetch_add(1, Ordering::AcqRel);
}

fn reset_counters(total_packages: u32) {
    PACKAGES_DONE.store(0, Ordering::Relaxed);
    PACKAGES_TOTAL.store(total_packages, Ordering::Relaxed);
    BYTES_DONE.store(0, Ordering::Relaxed);
    BYTES_TOTAL.store(0, Ordering::Relaxed);
}

fn saturating_sub_atomic(counter: &AtomicU64, delta: u64) {
    if delta == 0 {
        return;
    }
    let _ = counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
        Some(cur.saturating_sub(delta))
    });
}

/// Drains queued Output panel status messages `(is_error, text)`.
pub fn take_messages() -> Vec<(bool, String)> {
    MESSAGES
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

fn push_message(is_error: bool, text: String) {
    if let Ok(mut q) = MESSAGES.lock() {
        q.push((is_error, text));
    }
}

/// Appends a startup diagnostic line to the Studio content Output queue.
pub fn note(err: bool, text: String) {
    push_message(err, text);
}

/// Re-triggers a background install/upgrade if no download job is currently active.
pub fn retry_background_install() {
    if IN_FLIGHT.load(Ordering::Acquire) {
        return;
    }
    set_ui_status(DownloadUiStatus::Downloading(
        "Checking Roblox Studio packages…".into(),
    ));
    spawn_background_install_if_missing();
}

// ---------------------------------------------------------------------------
// Background startup & incremental upgrade orchestration
// ---------------------------------------------------------------------------

pub fn fetch_classic_oof_once() {
    if std::env::var_os("ROSTUDIO_NO_STUDIO_FETCH").is_some() {
        return;
    }
    let dest = classic_oof();
    if dest.is_file() {
        return;
    }
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("classic-oof".into())
        .spawn(move || {
            let client = build_stream_agent();
            let url = format!("{CDN}/{CLASSIC_OOF_PKG}");
            if let Ok(bytes) = fetch_one(&client, &url, "uuhhh.wav") {
                if let Some(parent) = dest.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = write_bytes_atomic(&dest, &bytes);
            }
        });
}

/// Launches a background install or incremental package upgrade when Studio
/// content is absent or incomplete.
pub fn spawn_background_install_if_missing() {
    fetch_classic_oof_once();
    if std::env::var_os("ROSTUDIO_NO_STUDIO_FETCH").is_some() {
        return;
    }
    if IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    let guard = ActiveJobGuard;

    if let Some(root) = crate::default_scripts::studio_dir() {
        let managed = root == install_dir();
        let pending_pkgs = if managed { missing_packages(&root) } else { Vec::new() };
        let need_vs = !has_view_selector(&root);
        let need_lp = !has_lua_package_assets(&root);
        let need_ui = !has_studio_ui_textures(&root);
        let pending_singles: Vec<(&'static str, &'static str)> = SINGLE_FILES
            .iter()
            .copied()
            .filter(|(_, file)| !root.join(file).is_file())
            .collect();

        let needs_upgrade = managed
            && (need_vs
                || need_lp
                || need_ui
                || !pending_pkgs.is_empty()
                || !pending_singles.is_empty());

        if needs_upgrade {
            if let Some(version) = std::fs::read_to_string(root.join(MARKER))
                .ok()
                .and_then(|s| s.split_whitespace().next().and_then(parse_version_token).map(str::to_owned))
            {
                let _ = std::thread::Builder::new()
                    .name("studio-content-upgrade".into())
                    .spawn(move || {
                        let _guard = guard;
                        run_incremental_upgrade(
                            &version,
                            &root,
                            pending_pkgs,
                            need_ui,
                            need_vs,
                            need_lp,
                            pending_singles,
                        );
                    });
                return;
            }
        }
        advance_install_generation();
        set_ui_status(DownloadUiStatus::Ready);
        return;
    }

    let _ = std::thread::Builder::new()
        .name("studio-content".into())
        .spawn(move || {
            let _guard = guard;
            set_ui_status(DownloadUiStatus::Downloading("Connecting to Roblox CDN…".into()));
            push_message(
                false,
                "No Roblox Studio install found: downloading Studio's built-in content from Roblox's CDN…".into(),
            );
            let on_progress = |msg: &str| {
                let ui_line = if msg.starts_with("Retrying ") || msg.starts_with("Resuming ") {
                    msg.to_owned()
                } else {
                    format!("Studio content: {msg}")
                };
                set_ui_status(DownloadUiStatus::Downloading(ui_line));
                if msg.starts_with("downloading ")
                    || msg.starts_with("Retrying ")
                    || msg.starts_with("Resuming ")
                    || (msg.starts_with("fetching ") && !msg.starts_with("fetching legacy "))
                    || msg.starts_with("ready")
                    || msg.starts_with("couldn't ")
                {
                    push_message(false, format!("Studio content: {msg}"));
                }
            };

            const OUTER_RETRIES: u32 = 3;
            for attempt in 1..=OUTER_RETRIES {
                match install(&on_progress) {
                    Ok(ver) => {
                        advance_install_generation();
                        set_ui_status(DownloadUiStatus::Ready);
                        push_message(
                            false,
                            format!(
                                "Studio content {ver} installed in {}.",
                                install_dir().display()
                            ),
                        );
                        return;
                    }
                    Err(e) if attempt < OUTER_RETRIES => {
                        set_ui_status(DownloadUiStatus::Downloading(format!(
                            "Network error ({e}); retrying ({}/{OUTER_RETRIES})…",
                            attempt + 1
                        )));
                        push_message(false, format!("Studio content: {e}; trying again in 10 s"));
                        std::thread::sleep(Duration::from_secs(10));
                    }
                    Err(e) => {
                        set_ui_status(DownloadUiStatus::OfflineError(e.clone()));
                        push_message(
                            true,
                            format!("Couldn't download Studio's built-in content: {e}."),
                        );
                    }
                }
            }
        });
}

fn run_incremental_upgrade(
    version: &str,
    root: &Path,
    pending_pkgs: Vec<(&'static str, &'static str)>,
    need_ui: bool,
    need_vs: bool,
    need_lp: bool,
    pending_singles: Vec<(&'static str, &'static str)>,
) {
    let client = build_stream_agent();
    let mut first_err: Option<String> = None;
    let report = |msg: &str| {
        set_ui_status(DownloadUiStatus::Downloading(msg.to_owned()));
    };

    if !pending_pkgs.is_empty() {
        let names: Vec<&str> = pending_pkgs.iter().map(|(p, _)| *p).collect();
        report(&format!("Downloading {}…", names.join(", ")));
        push_message(false, format!("Studio content: downloading {}…", names.join(", ")));
        match install_missing_packages(&client, version, root, &report) {
            Ok(()) => push_message(false, "Studio content: downloaded".into()),
            Err(e) => {
                push_message(true, format!("Couldn't download Studio content: {e}"));
                first_err.get_or_insert(e);
            }
        }
    }
    if need_ui {
        report("Downloading Studio UI textures…");
        if let Err(e) = install_studio_ui_textures(&client, version, root, &report) {
            push_message(true, format!("Couldn't download Studio's UI textures: {e}"));
            first_err.get_or_insert(e);
        }
    }
    if need_vs {
        report("Downloading Studio View Selector…");
        if let Err(e) = install_view_selector(&client, version, root, &report) {
            push_message(true, format!("Couldn't download Studio's View Selector: {e}"));
            first_err.get_or_insert(e);
        }
    }
    if need_lp {
        report("Downloading Studio LuaPackages assets…");
        if let Err(e) = install_lua_package_assets(&client, version, root, &report) {
            push_message(true, format!("Couldn't download Studio's LuaPackages assets: {e}"));
            first_err.get_or_insert(e);
        }
    }
    for (zip_name, file) in pending_singles {
        let url = format!("{CDN}/{version}-{zip_name}");
        match fetch_one(&client, &url, file) {
            Ok(data) => {
                let _ = write_file(root, file, &data);
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }

    if let Some(err) = first_err {
        set_ui_status(DownloadUiStatus::OfflineError(err));
    } else {
        advance_install_generation();
        set_ui_status(DownloadUiStatus::Ready);
    }
}

// ---------------------------------------------------------------------------
// HTTP agents, backoff, and resumable Range streaming
// ---------------------------------------------------------------------------

fn build_stream_agent() -> ureq::Agent {
    let mut builder = ureq::Agent::config_builder()
        .timeout_connect(Some(TIMEOUT_CONNECT))
        .timeout_recv_response(Some(TIMEOUT_RESPONSE))
        .timeout_recv_body(Some(TIMEOUT_STREAM_READ));
    if let Some(proxy) = std::env::var("HTTPS_PROXY")
        .or_else(|_| std::env::var("https_proxy"))
        .or_else(|_| std::env::var("ALL_PROXY"))
        .ok()
        .and_then(|s| ureq::Proxy::new(&s).ok())
    {
        builder = builder.proxy(Some(proxy));
    }
    builder.build().into()
}

fn build_meta_agent() -> ureq::Agent {
    let mut builder = ureq::Agent::config_builder()
        .timeout_connect(Some(TIMEOUT_CONNECT))
        .timeout_global(Some(Duration::from_secs(30)));
    if let Some(proxy) = std::env::var("HTTPS_PROXY")
        .or_else(|_| std::env::var("https_proxy"))
        .or_else(|_| std::env::var("ALL_PROXY"))
        .ok()
        .and_then(|s| ureq::Proxy::new(&s).ok())
    {
        builder = builder.proxy(Some(proxy));
    }
    builder.build().into()
}

#[derive(Debug)]
struct FetchErr {
    message: String,
    retryable: bool,
}

impl FetchErr {
    fn transient(message: impl Into<String>) -> Self {
        Self { message: message.into(), retryable: true }
    }
    fn fatal(message: impl Into<String>) -> Self {
        Self { message: message.into(), retryable: false }
    }
}

fn is_retryable_http_status(status: u16) -> bool {
    status == 408 || status == 429 || (500..=599).contains(&status)
}

fn is_retryable_ureq(err: &ureq::Error) -> bool {
    match err {
        ureq::Error::StatusCode(code) => is_retryable_http_status(*code),
        ureq::Error::Io(_)
        | ureq::Error::Timeout(_)
        | ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::Protocol(_)
        | ureq::Error::BodyStalled => true,
        _ => false,
    }
}

fn backoff_duration(attempt: u32) -> Duration {
    // 1s, 2s, 4s, 8s capped at 16s with small deterministic jitter
    let exp_secs = 1u64.checked_shl(attempt.saturating_sub(1).min(4)).unwrap_or(16).min(16);
    let jitter_ms = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_millis() as u64)
        .unwrap_or(0))
        % 350;
    Duration::from_secs(exp_secs) + Duration::from_millis(jitter_ms)
}

/// Parses `Content-Range: bytes <start>-<end>/<total|*>`, returning
/// `Some(Some(total))` or `Some(None)` if the response starts at `expected_start`.
fn parse_content_range(header: &str, expected_start: u64) -> Option<Option<u64>> {
    let rest = header.trim().strip_prefix("bytes ")?;
    let (span, total_str) = rest.split_once('/')?;
    let (start_str, _end_str) = span.split_once('-')?;
    if start_str.trim().parse::<u64>().ok()? != expected_start {
        return None;
    }
    let total = if total_str.trim() == "*" {
        None
    } else {
        Some(total_str.trim().parse::<u64>().ok()?)
    };
    Some(total)
}

fn write_bytes_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("rostudio_tmp");
    std::fs::write(&tmp, data).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

/// Streams `url` into `part_path`, resuming from existing bytes via HTTP `Range`
/// when possible and updating global byte progress counters.
fn stream_to_part(
    agent: &ureq::Agent,
    url: &str,
    part_path: &Path,
    tracked_done: &mut u64,
    tracked_total: &mut Option<u64>,
) -> Result<(), FetchErr> {
    if let Some(parent) = part_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| FetchErr::fatal(format!("{}: {e}", parent.display())))?;
    }
    let mut existing = std::fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);

    // If we already know the full size and the file matches, skip network transfer.
    if let Some(total) = *tracked_total {
        if existing == total && total > 0 {
            return Ok(());
        }
        if existing > total {
            let _ = std::fs::remove_file(part_path);
            existing = 0;
        }
    }

    let mut req = agent.get(url);
    if existing > 0 {
        req = req.header("Range", &format!("bytes={existing}-"));
    }
    let resp = req.call().map_err(|e| {
        if let ureq::Error::StatusCode(416) = e {
            let _ = std::fs::remove_file(part_path);
            return FetchErr::transient(format!("{url}: HTTP 416 range reset"));
        }
        let retry = is_retryable_ureq(&e);
        let msg = format!("{url}: {e}");
        if retry { FetchErr::transient(msg) } else { FetchErr::fatal(msg) }
    })?;

    let status = resp.status().as_u16();
    let (resuming, expected_total) = if existing > 0 && status == 206 {
        let cr = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| parse_content_range(s, existing));
        match cr {
            Some(total_opt) => (true, total_opt),
            None => {
                let _ = std::fs::remove_file(part_path);
                return Err(FetchErr::transient(format!(
                    "{url}: mismatched Content-Range on resume"
                )));
            }
        }
    } else if status == 200 {
        let cl = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());
        (false, cl)
    } else {
        let msg = format!("{url}: unexpected HTTP {status}");
        return Err(if is_retryable_http_status(status) {
            FetchErr::transient(msg)
        } else {
            FetchErr::fatal(msg)
        });
    };

    if let Some(new_total) = expected_total {
        match *tracked_total {
            None => {
                BYTES_TOTAL.fetch_add(new_total, Ordering::Relaxed);
                *tracked_total = Some(new_total);
            }
            Some(prev) if prev != new_total => {
                saturating_sub_atomic(&BYTES_TOTAL, prev);
                BYTES_TOTAL.fetch_add(new_total, Ordering::Relaxed);
                *tracked_total = Some(new_total);
            }
            _ => {}
        }
    }

    let file = if resuming {
        if *tracked_done < existing {
            let delta = existing - *tracked_done;
            BYTES_DONE.fetch_add(delta, Ordering::Relaxed);
            *tracked_done = existing;
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(part_path)
            .map_err(|e| FetchErr::fatal(format!("{}: {e}", part_path.display())))?
    } else {
        if *tracked_done > 0 {
            saturating_sub_atomic(&BYTES_DONE, *tracked_done);
            *tracked_done = 0;
        }
        File::create(part_path)
            .map_err(|e| FetchErr::fatal(format!("{}: {e}", part_path.display())))?
    };

    let mut writer = BufWriter::with_capacity(IO_CHUNK_BYTES, file);
    let mut reader = resp.into_body().into_reader();
    let mut buf = vec![0u8; IO_CHUNK_BYTES];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| FetchErr::transient(format!("{url}: read error: {e}")))?;
        if n == 0 {
            break;
        }
        writer
            .write_all(&buf[..n])
            .map_err(|e| FetchErr::fatal(format!("{}: {e}", part_path.display())))?;
        *tracked_done += n as u64;
        BYTES_DONE.fetch_add(n as u64, Ordering::Relaxed);
    }
    writer
        .flush()
        .map_err(|e| FetchErr::fatal(format!("{}: {e}", part_path.display())))?;

    if let Some(total) = *tracked_total {
        let final_len = std::fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);
        if final_len < total {
            return Err(FetchErr::transient(format!(
                "{url}: truncated transfer ({final_len}/{total} bytes)"
            )));
        }
    }
    Ok(())
}

fn download_and_extract_resumable<F>(
    agent: &ureq::Agent,
    url: &str,
    label: &str,
    part_path: &Path,
    progress: &(dyn Fn(&str) + Sync),
    mut extract: F,
) -> Result<(), String>
where
    F: FnMut(&mut File) -> Result<(), String>,
{
    let mut tracked_done = 0u64;
    let mut tracked_total: Option<u64> = None;

    for attempt in 1..=MAX_ATTEMPTS {
        match stream_to_part(agent, url, part_path, &mut tracked_done, &mut tracked_total) {
            Ok(()) => {
                let mut file = File::open(part_path)
                    .map_err(|e| format!("{}: {e}", part_path.display()))?;
                match extract(&mut file) {
                    Ok(()) => return Ok(()),
                    Err(unpack_err) if attempt < MAX_ATTEMPTS => {
                        let _ = std::fs::remove_file(part_path);
                        saturating_sub_atomic(&BYTES_DONE, tracked_done);
                        tracked_done = 0;
                        progress(&format!(
                            "Retrying {label} (attempt {}/{MAX_ATTEMPTS})…",
                            attempt + 1
                        ));
                        std::thread::sleep(backoff_duration(attempt));
                        let _ = unpack_err;
                    }
                    Err(unpack_err) => {
                        let _ = std::fs::remove_file(part_path);
                        return Err(unpack_err);
                    }
                }
            }
            Err(err) if err.retryable && attempt < MAX_ATTEMPTS => {
                let partial_bytes = std::fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);
                if partial_bytes > 0 {
                    progress(&format!(
                        "Resuming {label} from {:.1} MB (attempt {}/{MAX_ATTEMPTS})…",
                        partial_bytes as f64 / (1024.0 * 1024.0),
                        attempt + 1
                    ));
                } else {
                    progress(&format!(
                        "Retrying {label} (attempt {}/{MAX_ATTEMPTS})…",
                        attempt + 1
                    ));
                }
                std::thread::sleep(backoff_duration(attempt));
            }
            Err(err) => return Err(err.message),
        }
    }
    Err(format!("{label}: exceeded maximum retry attempts"))
}

fn fetch_bytes_once(
    agent: &ureq::Agent,
    url: &str,
    range: Option<(u64, u64)>,
) -> Result<Vec<u8>, FetchErr> {
    let mut req = agent.get(url);
    if let Some((lo, hi)) = range {
        req = req.header("Range", &format!("bytes={lo}-{hi}"));
    }
    let resp = req.call().map_err(|e| {
        let retry = is_retryable_ureq(&e);
        let msg = format!("{url}: {e}");
        if retry { FetchErr::transient(msg) } else { FetchErr::fatal(msg) }
    })?;
    let mut out = Vec::new();
    resp.into_body()
        .into_reader()
        .read_to_end(&mut out)
        .map_err(|e| FetchErr::transient(format!("{url}: {e}")))?;
    Ok(out)
}

fn get(agent: &ureq::Agent, url: &str, range: Option<(u64, u64)>) -> Result<Vec<u8>, String> {
    for attempt in 1..=MAX_ATTEMPTS {
        match fetch_bytes_once(agent, url, range) {
            Ok(bytes) => return Ok(bytes),
            Err(e) if e.retryable && attempt < MAX_ATTEMPTS => {
                std::thread::sleep(backoff_duration(attempt));
            }
            Err(e) => return Err(e.message),
        }
    }
    Err(format!("{url}: failed after {MAX_ATTEMPTS} attempts"))
}

fn content_length(agent: &ureq::Agent, url: &str) -> Result<u64, String> {
    for attempt in 1..=MAX_ATTEMPTS {
        match agent.head(url).call() {
            Ok(resp) => {
                return resp
                    .headers()
                    .get("content-length")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .ok_or_else(|| format!("{url}: missing Content-Length header"));
            }
            Err(e) if is_retryable_ureq(&e) && attempt < MAX_ATTEMPTS => {
                std::thread::sleep(backoff_duration(attempt));
            }
            Err(e) => return Err(format!("{url}: {e}")),
        }
    }
    Err(format!("{url}: HEAD failed after {MAX_ATTEMPTS} attempts"))
}

// ---------------------------------------------------------------------------
// Package installers & version helpers
// ---------------------------------------------------------------------------

fn parse_version_token(raw: &str) -> Option<&str> {
    let valid = raw.starts_with("version-")
        && raw.len() > "version-".len()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    valid.then_some(raw)
}

fn missing_packages(root: &Path) -> Vec<(&'static str, &'static str)> {
    PACKAGES
        .iter()
        .copied()
        .filter(|(_, subdir)| !root.join(subdir).is_dir())
        .collect()
}

fn install_missing_packages(
    agent: &ureq::Agent,
    version: &str,
    root: &Path,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<(), String> {
    let missing = missing_packages(root);
    let total = missing.len();
    if total > 0 && PACKAGES_TOTAL.load(Ordering::Relaxed) == 0 {
        reset_counters(total as u32);
    }
    for (idx, (pkg, sub)) in missing.into_iter().enumerate() {
        progress(&format!("downloading {pkg} ({}/{total})", idx + 1));
        let done_flag = root.join(format!(".done-{pkg}"));
        install_package(agent, version, pkg, &root.join(sub), &done_flag, progress)?;
        let _ = std::fs::remove_file(done_flag);
        PACKAGES_DONE.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

fn has_view_selector(root: &Path) -> bool {
    root.join("StudioContent/models/ViewSelector/body.mesh").is_file()
        && ["front", "back", "left", "right", "top", "bottom"].iter().all(|face| {
            ["", "_hover"].iter().all(|suffix| {
                root.join(format!("StudioContent/textures/ViewSelector/{face}{suffix}.png"))
                    .is_file()
            })
        })
}

fn install_view_selector(
    agent: &ureq::Agent,
    version: &str,
    root: &Path,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<(), String> {
    let textures_present = ["front", "back", "left", "right", "top", "bottom"].iter().all(|face| {
        ["", "_hover"].iter().all(|suffix| {
            root.join(format!("StudioContent/textures/ViewSelector/{face}{suffix}.png"))
                .is_file()
        })
    });
    for kind in ["textures", "models"] {
        if kind == "textures" && textures_present {
            continue;
        }
        let pkg = format!("studiocontent-{kind}.zip");
        let url = format!("{CDN}/{version}-{pkg}");
        let part_path = root.join(format!(".part-{pkg}"));
        let dest = root.join("StudioContent").join(kind);
        download_and_extract_resumable(agent, &url, &pkg, &part_path, progress, |file| {
            let archive = Zip::parse_file(file).map_err(|e| format!("{url}: {e}"))?;
            for entry in &archive.entries {
                let Some((dir, leaf)) = entry.name.split_once(['\\', '/']) else {
                    continue;
                };
                if dir != "ViewSelector" || leaf.is_empty() || leaf.contains(['\\', '/']) {
                    continue;
                }
                let data = Zip::read_entry_file(file, entry)
                    .map_err(|e| format!("{url} {}: {e}", entry.name))?;
                write_file(&dest, &entry.name, &data)?;
            }
            Ok(())
        })?;
        let _ = std::fs::remove_file(&part_path);
    }
    has_view_selector(root)
        .then_some(())
        .ok_or_else(|| "Studio packages are missing View Selector files".into())
}

fn is_lua_package_asset(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".ttf")
        || lower.ends_with(".otf")
        || lower.ends_with(".dds")
        || lower.ends_with(".webp")
        || lower.ends_with("buildericons.json")
}

fn has_lua_package_assets(root: &Path) -> bool {
    LUA_PACKAGE_REQUIRED_FILES
        .iter()
        .all(|rel| root.join("ExtraContent/LuaPackages").join(rel).is_file())
}

fn install_lua_package_assets(
    agent: &ureq::Agent,
    version: &str,
    root: &Path,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<(), String> {
    let pkg = "extracontent-luapackages.zip";
    let url = format!("{CDN}/{version}-{pkg}");
    let part_path = root.join(format!(".part-{pkg}"));
    let dest = root.join("ExtraContent/LuaPackages");
    download_and_extract_resumable(agent, &url, pkg, &part_path, progress, |file| {
        let archive = Zip::parse_file(file).map_err(|e| format!("{url}: {e}"))?;
        for entry in &archive.entries {
            if entry.name.ends_with(['/', '\\']) || !is_lua_package_asset(&entry.name) {
                continue;
            }
            let data = Zip::read_entry_file(file, entry)
                .map_err(|e| format!("{url} {}: {e}", entry.name))?;
            write_file(&dest, &entry.name, &data)?;
        }
        Ok(())
    })?;
    let _ = std::fs::remove_file(&part_path);
    has_lua_package_assets(root)
        .then_some(())
        .ok_or_else(|| "Studio packages are missing LuaPackages UI assets".into())
}

fn has_studio_ui_textures(root: &Path) -> bool {
    root.join("content/studio_svg_textures/Shared/Utility/Dark/Standard/RadioOn.png").is_file()
        && root.join("StudioContent/textures/StudioToolbox/RoundedBackground.png").is_file()
}

fn install_studio_ui_textures(
    agent: &ureq::Agent,
    version: &str,
    root: &Path,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<(), String> {
    for (pkg, subdir) in [
        ("content-studio_svg_textures.zip", "content/studio_svg_textures"),
        ("studiocontent-textures.zip", "StudioContent/textures"),
    ] {
        let url = format!("{CDN}/{version}-{pkg}");
        let part_path = root.join(format!(".part-{pkg}"));
        let dest = root.join(subdir);
        download_and_extract_resumable(agent, &url, pkg, &part_path, progress, |file| {
            let archive = Zip::parse_file(file).map_err(|e| format!("{url}: {e}"))?;
            for entry in &archive.entries {
                if entry.name.ends_with(['/', '\\']) {
                    continue;
                }
                let data = Zip::read_entry_file(file, entry)
                    .map_err(|e| format!("{url} {}: {e}", entry.name))?;
                write_file(&dest, &entry.name, &data)?;
            }
            Ok(())
        })?;
        let _ = std::fs::remove_file(&part_path);
    }
    has_studio_ui_textures(root)
        .then_some(())
        .ok_or_else(|| "Studio packages are missing Studio UI textures".into())
}

/// Checks if `.studio-partial` already holds completed packages for a valid
/// version stamp so an interrupted multi-package install can resume cleanly.
fn find_pinned_partial_version(partial: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(partial.join(".version")).ok()?;
    let mut tokens = text.split_whitespace();
    let ver = tokens.next().and_then(parse_version_token)?;
    if let Some(rev) = tokens.next() {
        if rev != CONTENT_REVISION {
            return None;
        }
    }
    let any_done = std::fs::read_dir(partial)
        .ok()?
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().starts_with(".done-"));
    any_done.then(|| (ver.to_owned(), format!("{ver} {CONTENT_REVISION}")))
}

/// Downloads and installs Roblox Studio's built-in content packages into `install_dir()`.
pub fn install(progress: &(dyn Fn(&str) + Sync)) -> Result<String, String> {
    let client = build_stream_agent();
    let meta = build_meta_agent();
    let dest = install_dir();
    let parent = dest.parent().ok_or("invalid Studio install directory")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let partial = parent.join(".studio-partial");

    let (version, stamp, resuming) =
        if let Some((ver, st)) = find_pinned_partial_version(&partial) {
            progress(&format!("Resuming Studio ({ver})"));
            (ver, st, true)
        } else {
            let meta_bytes = get(&meta, VERSION_URL, None)?;
            let json: serde_json::Value =
                serde_json::from_slice(&meta_bytes).map_err(|e| format!("version JSON: {e}"))?;
            let version = json["clientVersionUpload"]
                .as_str()
                .and_then(parse_version_token)
                .ok_or("version metadata missing clientVersionUpload")?
                .to_owned();
            progress(&format!(
                "Studio {} ({version})",
                json["version"].as_str().unwrap_or("?")
            ));

            let stamp = format!("{version} {CONTENT_REVISION}");
            if std::fs::read_to_string(dest.join(MARKER)).is_ok_and(|s| s.trim() == stamp) {
                install_missing_packages(&client, &version, &dest, progress)?;
                if !has_view_selector(&dest) {
                    progress("downloading Studio View Selector");
                    install_view_selector(&client, &version, &dest, progress)?;
                }
                if !has_lua_package_assets(&dest) {
                    progress("downloading Studio LuaPackages UI assets");
                    install_lua_package_assets(&client, &version, &dest, progress)?;
                }
                if !has_studio_ui_textures(&dest) {
                    progress("downloading Studio UI textures");
                    install_studio_ui_textures(&client, &version, &dest, progress)?;
                }
                progress("already installed");
                return Ok(version);
            }

            let matching_partial = std::fs::read_to_string(partial.join(".version"))
                .is_ok_and(|s| s.trim() == stamp);
            if !matching_partial {
                let _ = std::fs::remove_dir_all(&partial);
            }
            (version, stamp, matching_partial)
        };

    std::fs::create_dir_all(&partial).map_err(|e| e.to_string())?;
    write_bytes_atomic(&partial.join(".version"), format!("{stamp}\n").as_bytes())?;

    let stage_result = (|| -> Result<(), String> {
        let total = PACKAGES.len();
        if resuming {
            PACKAGES_DONE.store(0, Ordering::Relaxed);
            PACKAGES_TOTAL.store(total as u32, Ordering::Relaxed);
        } else {
            reset_counters(total as u32);
        }

        let cursor = AtomicUsize::new(0);
        let first_err: Mutex<Option<String>> = Mutex::new(None);
        std::thread::scope(|scope| {
            for _ in 0..PARALLEL_PACKAGES.min(total) {
                scope.spawn(|| loop {
                    let idx = cursor.fetch_add(1, Ordering::SeqCst);
                    let Some(&(pkg, subdir)) = PACKAGES.get(idx) else {
                        return;
                    };
                    if first_err.lock().map(|g| g.is_some()).unwrap_or(true) {
                        return;
                    }
                    let done_flag = partial.join(format!(".done-{pkg}"));
                    if done_flag.is_file() {
                        PACKAGES_DONE.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    progress(&format!("downloading {pkg} ({}/{total})", idx + 1));
                    if let Err(err) = install_package(
                        &client,
                        &version,
                        pkg,
                        &partial.join(subdir),
                        &done_flag,
                        progress,
                    ) {
                        if let Ok(mut g) = first_err.lock() {
                            g.get_or_insert(err);
                        }
                        return;
                    }
                    PACKAGES_DONE.fetch_add(1, Ordering::Relaxed);
                });
            }
        });
        if let Some(err) = first_err.lock().ok().and_then(|mut g| g.take()) {
            return Err(err);
        }

        if !has_lua_package_assets(&partial) {
            progress("downloading Studio LuaPackages UI assets");
            install_lua_package_assets(&client, &version, &partial, progress)?;
        }
        if !has_studio_ui_textures(&partial) {
            progress("downloading Studio UI textures");
            install_studio_ui_textures(&client, &version, &partial, progress)?;
        }
        for (pkg, file) in SINGLE_FILES {
            if partial.join(file).is_file() {
                continue;
            }
            progress(&format!("fetching {file} from {pkg}"));
            let url = format!("{CDN}/{version}-{pkg}");
            let data = fetch_one(&client, &url, file)?;
            write_file(&partial, file, &data)?;
        }
        write_bytes_atomic(&partial.join(MARKER), format!("{stamp}\n").as_bytes())
    })();

    stage_result?;

    // Clean temporary bookkeeping markers before atomically publishing `.studio-partial` -> `dest`.
    if let Ok(entries) = std::fs::read_dir(&partial) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s == ".version" || s.starts_with(".done-") || s.starts_with(".part-") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&partial, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    progress(&format!("installed in {}", dest.display()));
    progress("ready: Studio core content installed; fetching extras in background");
    install_extras(&client, &version, &dest, progress);
    Ok(version)
}

fn install_package(
    agent: &ureq::Agent,
    version: &str,
    pkg: &str,
    into: &Path,
    done_flag: &Path,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<(), String> {
    let url = format!("{CDN}/{version}-{pkg}");
    let part_path = done_flag.parent().unwrap_or(into).join(format!(".part-{pkg}"));
    download_and_extract_resumable(agent, &url, pkg, &part_path, progress, |file| {
        let archive = Zip::parse_file(file).map_err(|e| format!("{pkg}: {e}"))?;
        for entry in &archive.entries {
            if entry.name.ends_with(['/', '\\']) {
                continue;
            }
            let data = Zip::read_entry_file(file, entry)
                .map_err(|e| format!("{pkg} {}: {e}", entry.name))?;
            write_file(into, &entry.name, &data)?;
        }
        Ok(())
    })?;
    write_bytes_atomic(done_flag, b"")?;
    let _ = std::fs::remove_file(&part_path);
    Ok(())
}

fn install_extras(
    agent: &ureq::Agent,
    version: &str,
    root: &Path,
    progress: &(dyn Fn(&str) + Sync),
) {
    let legacy: Vec<(&str, &str)> = include_str!("../../../assets/legacy-content.tsv")
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(rel, _)| rel.starts_with("textures/") && !root.join("content").join(rel).is_file())
        .collect();

    if !legacy.is_empty() {
        progress(&format!("fetching {} retired textures", legacy.len()));
        let cursor = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..PARALLEL_LEGACY.min(legacy.len()) {
                scope.spawn(|| loop {
                    let idx = cursor.fetch_add(1, Ordering::SeqCst);
                    let Some(&(rel, raw_id)) = legacy.get(idx) else {
                        return;
                    };
                    progress(&format!("fetching legacy {rel}"));
                    let Ok(id) = raw_id.trim().parse::<u64>() else {
                        progress(&format!("legacy texture {rel}: invalid id"));
                        continue;
                    };
                    match crate::assets::remote_cached(id) {
                        Ok(bytes) => {
                            if let Err(e) = write_file(&root.join("content"), rel, &bytes) {
                                progress(&format!("legacy {rel}: {e}"));
                            }
                        }
                        Err(e) => progress(&format!("legacy {rel} unavailable: {e}")),
                    }
                });
            }
        });
    }

    if !has_view_selector(root) {
        progress("downloading Studio View Selector");
        if let Err(e) = install_view_selector(agent, version, root, progress) {
            progress(&format!("couldn't download Studio's View Selector ({e})"));
        }
    }
}

/// Writes `name` inside `root` atomically while rejecting path traversal or drive prefixes.
fn write_file(root: &Path, name: &str, data: &[u8]) -> Result<(), String> {
    let mut target = root.to_path_buf();
    for segment in name.split(['\\', '/']) {
        match segment {
            "" | "." => {}
            ".." => return Err(format!("unsafe path in package: {name}")),
            s if s.contains(':') => return Err(format!("unsafe path in package: {name}")),
            s => target.push(s),
        }
    }
    if target == root {
        return Ok(());
    }
    write_bytes_atomic(&target, data)
}

// ---------------------------------------------------------------------------
// Remote single-file extraction & streaming file-backed ZIP reader
// ---------------------------------------------------------------------------

fn fetch_one(agent: &ureq::Agent, url: &str, file: &str) -> Result<Vec<u8>, String> {
    let mut items = fetch_many(agent, url, &[file])?;
    Ok(items.remove(0).1)
}

fn fetch_many<'a>(
    agent: &ureq::Agent,
    url: &str,
    files: &[&'a str],
) -> Result<Vec<(&'a str, Vec<u8>)>, String> {
    let total_size = content_length(&build_meta_agent(), url)?;
    let tail_bytes = total_size.min(65_536 + 22);
    let tail = get(agent, url, Some((total_size - tail_bytes, total_size - 1)))?;
    let (cd_off, cd_len) = Zip::end_record(&tail).map_err(|e| format!("{url}: {e}"))?;
    let cd = get(agent, url, Some((cd_off, cd_off + cd_len - 1)))?;
    let entries = Zip::central(&cd).map_err(|e| format!("{url}: {e}"))?;

    let mut results = Vec::with_capacity(files.len());
    for &wanted in files {
        let norm_want = wanted.trim_start_matches(['\\', '/']).replace('\\', "/");
        let entry = entries
            .iter()
            .find(|e| {
                e.name
                    .trim_start_matches(['\\', '/'])
                    .replace('\\', "/")
                    .eq_ignore_ascii_case(&norm_want)
            })
            .ok_or_else(|| format!("{wanted} not in {url}"))?;
        let window = 30 + 1024 + entry.comp_size;
        let end = (entry.offset + window).min(total_size) - 1;
        let slice = get(agent, url, Some((entry.offset, end)))?;
        let mut local = entry.clone();
        local.offset = 0;
        results.push((wanted, Zip::read_entry(&slice, &local)?));
    }
    Ok(results)
}

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    method: u16,
    crc: u32,
    comp_size: u64,
    size: u64,
    offset: u64,
}

struct Zip {
    entries: Vec<Entry>,
}

fn read_u16_le(buf: &[u8], off: usize) -> Result<u16, String> {
    let s = buf.get(off..off + 2).ok_or("truncated zip")?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Result<u32, String> {
    let s = buf.get(off..off + 4).ok_or("truncated zip")?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

impl Zip {
    #[allow(dead_code)]
    fn parse(bytes: &[u8]) -> Result<Zip, String> {
        let (off, len) = Self::end_record(bytes)?;
        let cd = bytes
            .get(off as usize..(off + len) as usize)
            .ok_or("central directory out of range")?;
        Ok(Zip { entries: Self::central(cd)? })
    }

    fn parse_file(file: &mut File) -> Result<Zip, String> {
        let len = file.seek(SeekFrom::End(0)).map_err(|e| format!("seek zip: {e}"))?;
        let tail_len = len.min(65_536 + 22);
        file.seek(SeekFrom::Start(len - tail_len))
            .map_err(|e| format!("seek zip tail: {e}"))?;
        let mut tail = vec![0u8; tail_len as usize];
        file.read_exact(&mut tail).map_err(|e| format!("read zip tail: {e}"))?;
        let (cd_off, cd_len) = Self::end_record(&tail)?;
        if cd_off.checked_add(cd_len).is_none_or(|end| end > len) {
            return Err("central directory out of range".into());
        }
        file.seek(SeekFrom::Start(cd_off))
            .map_err(|e| format!("seek central dir: {e}"))?;
        let mut cd = vec![0u8; cd_len as usize];
        file.read_exact(&mut cd).map_err(|e| format!("read central dir: {e}"))?;
        Ok(Zip { entries: Self::central(&cd)? })
    }

    fn end_record(tail: &[u8]) -> Result<(u64, u64), String> {
        let pos = tail
            .windows(4)
            .rposition(|w| w == b"PK\x05\x06")
            .ok_or("missing ZIP EOCD record")?;
        let cd_len = read_u32_le(tail, pos + 12)? as u64;
        let cd_off = read_u32_le(tail, pos + 16)? as u64;
        if cd_len == u32::MAX as u64 || cd_off == u32::MAX as u64 {
            return Err("zip64 archives are not supported".into());
        }
        Ok((cd_off, cd_len))
    }

    fn central(cd: &[u8]) -> Result<Vec<Entry>, String> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos + 46 <= cd.len() && &cd[pos..pos + 4] == b"PK\x01\x02" {
            let method = read_u16_le(cd, pos + 10)?;
            let crc = read_u32_le(cd, pos + 16)?;
            let comp_size = read_u32_le(cd, pos + 20)? as u64;
            let size = read_u32_le(cd, pos + 24)? as u64;
            let name_len = read_u16_le(cd, pos + 28)? as usize;
            let extra_len = read_u16_le(cd, pos + 30)? as usize;
            let comment_len = read_u16_le(cd, pos + 32)? as usize;
            let offset = read_u32_le(cd, pos + 42)? as u64;
            let raw_name = cd.get(pos + 46..pos + 46 + name_len).ok_or("truncated zip")?;
            out.push(Entry {
                name: String::from_utf8_lossy(raw_name).into_owned(),
                method,
                crc,
                comp_size,
                size,
                offset,
            });
            pos += 46 + name_len + extra_len + comment_len;
        }
        Ok(out)
    }

    fn read_entry_file(file: &mut File, entry: &Entry) -> Result<Vec<u8>, String> {
        file.seek(SeekFrom::Start(entry.offset))
            .map_err(|e| format!("seek local header: {e}"))?;
        let mut hdr = [0u8; 30];
        file.read_exact(&mut hdr)
            .map_err(|e| format!("read local header: {e}"))?;
        if &hdr[..4] != b"PK\x03\x04" {
            return Err("invalid ZIP local file header".into());
        }
        let name_len = read_u16_le(&hdr, 26)? as u64;
        let extra_len = read_u16_le(&hdr, 28)? as u64;
        let payload_off = entry
            .offset
            .checked_add(30)
            .and_then(|v| v.checked_add(name_len))
            .and_then(|v| v.checked_add(extra_len))
            .ok_or("ZIP entry offset overflow")?;
        file.seek(SeekFrom::Start(payload_off))
            .map_err(|e| format!("seek entry payload: {e}"))?;
        let mut stream = Read::take(file, entry.comp_size);
        let cap = (entry.size as usize).min(64 * 1024 * 1024);
        let data = match entry.method {
            0 => {
                let mut buf = Vec::with_capacity(cap);
                stream.read_to_end(&mut buf).map_err(|e| format!("read stored: {e}"))?;
                if buf.len() as u64 != entry.comp_size {
                    return Err("truncated stored ZIP entry".into());
                }
                buf
            }
            8 => {
                let mut buf = Vec::with_capacity(cap);
                flate2::read::DeflateDecoder::new(stream)
                    .read_to_end(&mut buf)
                    .map_err(|e| format!("deflate error: {e}"))?;
                buf
            }
            m => return Err(format!("unsupported ZIP compression method {m}")),
        };
        let mut crc = flate2::Crc::new();
        crc.update(&data);
        if data.len() as u64 != entry.size || crc.sum() != entry.crc {
            return Err("ZIP entry CRC/size mismatch".into());
        }
        Ok(data)
    }

    fn read_entry(bytes: &[u8], entry: &Entry) -> Result<Vec<u8>, String> {
        let base = entry.offset as usize;
        if bytes.get(base..base + 4) != Some(b"PK\x03\x04") {
            return Err("invalid ZIP local file header".into());
        }
        let name_len = read_u16_le(bytes, base + 26)? as usize;
        let extra_len = read_u16_le(bytes, base + 28)? as usize;
        let start = base + 30 + name_len + extra_len;
        let payload = bytes
            .get(start..start + entry.comp_size as usize)
            .ok_or("ZIP entry out of range")?;
        let data = match entry.method {
            0 => payload.to_vec(),
            8 => {
                let mut buf = Vec::with_capacity(entry.size as usize);
                flate2::read::DeflateDecoder::new(payload)
                    .read_to_end(&mut buf)
                    .map_err(|e| format!("deflate error: {e}"))?;
                buf
            }
            m => return Err(format!("unsupported ZIP compression method {m}")),
        };
        let mut crc = flate2::Crc::new();
        crc.update(&data);
        if data.len() as u64 != entry.size || crc.sum() != entry.crc {
            return Err("ZIP entry CRC/size mismatch".into());
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_escaping_paths() {
        let root = std::env::temp_dir().join("rostudio_zip_escape_test");
        assert!(write_file(&root, "../evil.txt", b"x").is_err());
        assert!(write_file(&root, "a/../../evil.txt", b"x").is_err());
        assert!(write_file(&root, "C:\\evil.txt", b"x").is_err());
    }

    #[test]
    fn parses_content_range_headers() {
        assert_eq!(parse_content_range("bytes 100-199/500", 100), Some(Some(500)));
        assert_eq!(parse_content_range("bytes 0-9/*", 0), Some(None));
        assert_eq!(parse_content_range("bytes 50-99/500", 100), None);
        assert_eq!(parse_content_range("invalid", 0), None);
    }

    #[test]
    fn parses_version_tokens() {
        assert_eq!(parse_version_token("version-1234abcd"), Some("version-1234abcd"));
        assert_eq!(parse_version_token("version-"), None);
        assert_eq!(parse_version_token("../bad"), None);
    }
}
