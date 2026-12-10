//! Clean-room runtime downloader and local disk cache for part icons.
//!
//! The application bundles original offline fallback icons under
//! `assets/icons/parts/*.png`. On startup, [`prefetch_online_icons_async`]
//! spawns a low-priority background thread that attempts to fetch official
//! Studio part icons from public Roblox CDN endpoints into
//! `<cache_dir>/part_icons/<PartName>.png` using atomic temp-file renames.
//!
//! When rendering a part icon, [`load_part_icon_bytes`] checks the local cache
//! first and returns `Some(bytes)` if a valid cached PNG is present; callers
//! fall back to the bundled clean-room PNG bytes whenever `None` is returned.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

/// Subdirectory inside the cache root where downloaded part icons are stored.
const PART_ICONS_SUBDIR: &str = "part_icons";

/// Maximum accepted icon payload size (2 MiB).
const MAX_ICON_BYTES: usize = 2 * 1024 * 1024;

/// Minimum plausible PNG size (signature + IHDR + IDAT + IEND).
const MIN_ICON_BYTES: usize = 64;

/// Standard 8-byte PNG file signature.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Maximum permitted length for a sanitized icon name.
const MAX_NAME_LEN: usize = 64;

/// Global active cache root configured by [`prefetch_online_icons_async`].
static ACTIVE_CACHE_ROOT: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

/// Ensures background prefetch is spawned at most once per process.
static PREFETCH_STARTED: AtomicBool = AtomicBool::new(false);

/// Monotonic counter for unique atomic temp-file suffixes.
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Public Roblox CDN/documentation endpoints for official Studio part icons.
struct PartIconEndpoint {
    part_name: &'static str,
    urls: &'static [&'static str],
}

const PART_ICON_ENDPOINTS: &[PartIconEndpoint] = &[
    PartIconEndpoint {
        part_name: "CornerWedgePart",
        urls: &[
            "https://prod.docsiteassets.roblox.com/assets/studio/explorer/CornerWedgePart.png",
            "https://create.roblox.com/docs/assets/studio/explorer/CornerWedgePart.png",
        ],
    },
    PartIconEndpoint {
        part_name: "Cylinder",
        urls: &[
            "https://prod.docsiteassets.roblox.com/assets/studio/explorer/Cylinder.png",
            "https://create.roblox.com/docs/assets/studio/explorer/Cylinder.png",
        ],
    },
    PartIconEndpoint {
        part_name: "Sphere",
        urls: &[
            "https://prod.docsiteassets.roblox.com/assets/studio/explorer/Sphere.png",
            "https://create.roblox.com/docs/assets/studio/explorer/Sphere.png",
        ],
    },
    PartIconEndpoint {
        part_name: "TrussPart",
        urls: &[
            "https://prod.docsiteassets.roblox.com/assets/studio/explorer/TrussPart.png",
            "https://create.roblox.com/docs/assets/studio/explorer/TrussPart.png",
        ],
    },
    PartIconEndpoint {
        part_name: "WedgePart",
        urls: &[
            "https://prod.docsiteassets.roblox.com/assets/studio/explorer/WedgePart.png",
            "https://create.roblox.com/docs/assets/studio/explorer/WedgePart.png",
        ],
    },
];

/// Returns the default cache root used when [`prefetch_online_icons_async`] has
/// not yet configured one.
pub fn default_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("rustudio")
}

/// Validates and normalizes a part icon name to prevent path traversal.
///
/// Accepts only ASCII alphanumeric characters, `_`, and `-` (up to 64 bytes),
/// and maps short primitive aliases (`"Wedge"`, `"CornerWedge"`, `"Truss"`) to
/// their canonical part filenames (`"WedgePart"`, `"CornerWedgePart"`,
/// `"TrussPart"`).
pub fn sanitize_icon_name(name: &str) -> Option<String> {
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        return None;
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    let canonical = match name {
        "Wedge" => "WedgePart",
        "CornerWedge" => "CornerWedgePart",
        "Truss" => "TrussPart",
        other => other,
    };
    Some(canonical.to_string())
}

/// Computes the sanitized on-disk cache path `<cache_dir>/part_icons/<Name>.png`.
pub fn cached_icon_path(cache_dir: &Path, name: &str) -> Option<PathBuf> {
    let clean = sanitize_icon_name(name)?;
    Some(
        cache_dir
            .join(PART_ICONS_SUBDIR)
            .join(format!("{clean}.png")),
    )
}

/// Returns `true` when `bytes` has a valid PNG header and fits within size bounds.
fn is_valid_png(bytes: &[u8]) -> bool {
    bytes.len() >= MIN_ICON_BYTES
        && bytes.len() <= MAX_ICON_BYTES
        && bytes.starts_with(&PNG_SIGNATURE)
}

fn active_cache_dir() -> PathBuf {
    if let Some(lock) = ACTIVE_CACHE_ROOT.get() {
        if let Ok(guard) = lock.read() {
            if let Some(dir) = guard.as_ref() {
                return dir.clone();
            }
        }
    }
    default_cache_dir()
}

fn set_active_cache_dir(cache_dir: PathBuf) {
    let lock = ACTIVE_CACHE_ROOT.get_or_init(|| RwLock::new(None));
    if let Ok(mut guard) = lock.write() {
        *guard = Some(cache_dir);
    }
}

/// Loads cached online part icon PNG bytes from the active cache directory, if
/// present and valid. Returns `None` on cache miss, invalid name, or corrupt
/// data so the caller can fall back to the bundled offline icon.
pub fn load_part_icon_bytes(name: &str) -> Option<Vec<u8>> {
    let cache_dir = active_cache_dir();
    load_part_icon_bytes_from(&cache_dir, name)
}

/// Loads cached online part icon PNG bytes from an explicit `cache_dir`.
pub fn load_part_icon_bytes_from(cache_dir: &Path, name: &str) -> Option<Vec<u8>> {
    let path = cached_icon_path(cache_dir, name)?;
    let bytes = fs::read(&path).ok()?;
    if is_valid_png(&bytes) {
        Some(bytes)
    } else {
        None
    }
}

/// Spawns a background thread on app launch to download official Roblox Studio
/// part icons into `<cache_dir>/part_icons/<PartName>.png`.
///
/// Safe to call offline: all network, timeout, HTTP, and filesystem errors are
/// handled gracefully without panicking or blocking the caller.
pub fn prefetch_online_icons_async(cache_dir: PathBuf) {
    set_active_cache_dir(cache_dir.clone());

    if PREFETCH_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }

    let _ = std::thread::Builder::new()
        .name("part-icons-cdn".into())
        .spawn(move || {
            prefetch_online_icons_blocking(&cache_dir);
        });
}

fn build_http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(10)))
        .user_agent(concat!("rustudio/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn prefetch_online_icons_blocking(cache_dir: &Path) {
    let icons_dir = cache_dir.join(PART_ICONS_SUBDIR);
    if let Err(err) = fs::create_dir_all(&icons_dir) {
        log::debug!("part_icons_cdn: failed to create cache dir {}: {err}", icons_dir.display());
        return;
    }

    let agent = build_http_agent();
    for spec in PART_ICON_ENDPOINTS {
        if load_part_icon_bytes_from(cache_dir, spec.part_name).is_some() {
            continue;
        }

        for url in spec.urls {
            match fetch_png(&agent, url) {
                Ok(bytes) => {
                    match write_cached_icon_atomic(cache_dir, spec.part_name, &bytes) {
                        Ok(()) => {
                            log::debug!(
                                "part_icons_cdn: cached {} ({} bytes) from {url}",
                                spec.part_name,
                                bytes.len()
                            );
                        }
                        Err(err) => {
                            log::debug!(
                                "part_icons_cdn: failed to cache {}: {err}",
                                spec.part_name
                            );
                        }
                    }
                    break;
                }
                Err(err) => {
                    log::debug!(
                        "part_icons_cdn: fetch {} from {url} failed: {err}",
                        spec.part_name
                    );
                }
            }
        }
    }
}

fn fetch_png(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_ICON_BYTES as u64)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    if !is_valid_png(&bytes) {
        return Err("response payload is not a valid PNG".into());
    }
    Ok(bytes)
}

/// Atomically writes `bytes` to `<cache_dir>/part_icons/<Name>.png` via a
/// same-directory temporary file followed by rename.
pub fn write_cached_icon_atomic(cache_dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let final_path = cached_icon_path(cache_dir, name).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid part icon name")
    })?;
    if !is_valid_png(bytes) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "payload is not a valid PNG",
        ));
    }

    let parent = final_path
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::Other, "missing parent dir"))?;
    fs::create_dir_all(parent)?;

    let pid = std::process::id();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let clean = sanitize_icon_name(name).unwrap_or_else(|| "icon".into());
    let tmp_path = parent.join(format!(".{clean}.png.tmp.{pid}.{seq}"));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, &final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_temp_cache_dir(label: &str) -> PathBuf {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rustudio_part_icons_cdn_test_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    fn fake_valid_png_bytes() -> Vec<u8> {
        let mut data = Vec::with_capacity(96);
        data.extend_from_slice(&PNG_SIGNATURE);
        data.resize(96, 0x42);
        data
    }

    #[test]
    fn sanitize_accepts_valid_names_and_canonicalizes_aliases() {
        assert_eq!(sanitize_icon_name("WedgePart").as_deref(), Some("WedgePart"));
        assert_eq!(sanitize_icon_name("Wedge").as_deref(), Some("WedgePart"));
        assert_eq!(
            sanitize_icon_name("CornerWedge").as_deref(),
            Some("CornerWedgePart")
        );
        assert_eq!(sanitize_icon_name("Truss").as_deref(), Some("TrussPart"));
        assert_eq!(sanitize_icon_name("Sphere").as_deref(), Some("Sphere"));
        assert_eq!(sanitize_icon_name("Cylinder").as_deref(), Some("Cylinder"));
        assert_eq!(
            sanitize_icon_name("Custom_Part-2").as_deref(),
            Some("Custom_Part-2")
        );
    }

    #[test]
    fn sanitize_rejects_path_traversal_and_illegal_names() {
        for bad in [
            "",
            ".",
            "..",
            "../etc/passwd",
            "..\\windows\\system32",
            "subdir/WedgePart",
            "subdir\\WedgePart",
            "WedgePart.png",
            "Wedge Part",
            "Wedge\0Part",
            "/abs/path",
        ] {
            assert_eq!(
                sanitize_icon_name(bad),
                None,
                "expected invalid name to be rejected: {bad:?}"
            );
        }
        let too_long = "A".repeat(MAX_NAME_LEN + 1);
        assert_eq!(sanitize_icon_name(&too_long), None);
    }

    #[test]
    fn cache_miss_and_hit_and_atomic_write() {
        let dir = make_temp_cache_dir("hit_miss");

        // Cache miss before writing
        assert_eq!(load_part_icon_bytes_from(&dir, "WedgePart"), None);
        assert_eq!(load_part_icon_bytes_from(&dir, "Wedge"), None);

        // Atomic write succeeds and leaves no stray temp files
        let png = fake_valid_png_bytes();
        write_cached_icon_atomic(&dir, "WedgePart", &png).expect("atomic cache write");

        // Cache hit by canonical name and short alias
        assert_eq!(
            load_part_icon_bytes_from(&dir, "WedgePart").as_deref(),
            Some(png.as_slice())
        );
        assert_eq!(
            load_part_icon_bytes_from(&dir, "Wedge").as_deref(),
            Some(png.as_slice())
        );

        // Ensure no leftover .tmp files exist
        let entries: Vec<_> = fs::read_dir(dir.join(PART_ICONS_SUBDIR))
            .expect("read part_icons dir")
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["WedgePart.png".to_string()]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_cached_file_is_ignored() {
        let dir = make_temp_cache_dir("corrupt");
        let path = cached_icon_path(&dir, "Sphere").expect("valid path");
        fs::create_dir_all(path.parent().unwrap()).expect("create parent");
        fs::write(&path, b"<html>not a png</html>").expect("write junk");

        assert_eq!(load_part_icon_bytes_from(&dir, "Sphere"), None);

        let _ = fs::remove_dir_all(&dir);
    }
}
