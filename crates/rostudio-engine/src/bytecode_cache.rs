//! Compiled scripts kept by source: a Play session compiles every
//! ModuleScript the server and the client each require, and a place with
//! data modules of tens of megabytes (a large ported place: 150 MB of
//! Luau, one module 47 MB) spent seconds compiling the same text twice per
//! Play and again on every run. Bytecode of sources over MIN_MEMORY is kept
//! for the process; over MIN_DISK (on Android: 1 KB) also in
//! <cache>/bytecode/, keyed by the source and the compiler (settings and
//! its output for a probe). ROSTUDIO_NO_BYTECODE_CACHE=1 turns it off.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// (Android: 512 B, desktop: 1 KB — a Play compiles most ModuleScripts twice,
/// once a side; below this the hash costs what the compiler does.)
const MIN_MEMORY: usize = if cfg!(target_os = "android") { 512 } else { 1024 };
/// On a phone every launch is a cold process and the compiler is slower
/// (a fighting game's 685 scripts, 7 MB of Luau, compiled again each
/// launch otherwise): nearly everything the memory cache keeps goes to
/// disk too (a few MB, one file a script, in the app's cache directory).
const MIN_DISK: usize = if cfg!(target_os = "android") { 1024 } else { 256 * 1024 };
/// Bytecode held in memory at most (later sources compile as before).
const MEMORY_CAP: usize = if cfg!(target_os = "android") { 32 * 1024 * 1024 } else { 768 * 1024 * 1024 };

/// Unique counter appended to staged temp files so parallel writers never collide.
static STAGE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Monotonic epoch incremented on each `prewarm` invocation to cancel prior jobs.
static PREWARM_EPOCH: AtomicU64 = AtomicU64::new(0);

fn luau_opt_level() -> u8 {
    static OPT: OnceLock<u8> = OnceLock::new();
    *OPT.get_or_init(|| match std::env::var_os("ROSTUDIO_LUAU_O1") {
        Some(val) if val == "1" => 1,
        _ => 2,
    })
}

fn is_cacheable_source(src: &str) -> bool {
    src.len() >= MIN_MEMORY && src.as_bytes()[0] >= 0x09
}

/// Returns the standard Luau compiler configured for script execution.
/// Defaults to optimization level 2 unless `ROSTUDIO_LUAU_O1=1` is set.
pub fn compiler() -> mlua::chunk::Compiler {
    mlua::chunk::Compiler::new()
        .set_optimization_level(luau_opt_level())
        .set_debug_level(1)
        .set_vector_ctor("Vector3.new")
        .set_vector_type("Vector3")
        // (Roblox's list. Imports now resolve when a script loads (vendor
        // lvmload.cpp resolveImportSafe), so chains through these, which
        // scripts change, must stay run-time lookups: `_G.Config` set by
        // another script after this one loaded.)
        .set_mutable_globals(["Game", "Workspace", "_G", "game", "plugin", "script", "shared", "workspace"])
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ROSTUDIO_NO_BYTECODE_CACHE").is_none_or(|v| v == "0"))
}

/// What the bytecode depends on besides the source: the compiler settings
/// and the compiler itself, fingerprinted by its output for a probe chunk
/// (a Luau update that changes code generation or the bytecode version
/// changes it; rebuilding rostudio alone does not).
fn salt() -> &'static [u8] {
    static SALT: OnceLock<Vec<u8>> = OnceLock::new();
    SALT.get_or_init(|| {
        const PROBE: &str = r##"local t = {1, 2.5, "s", true, nil, x = {y = vector.create(1, 2, 3)}, [10] = -0.0}
local function f(a, ...) local s = `{a}:{select("#", ...)}` for i, v in ipairs(t) do s ..= tostring(v) end return s, #t end
local v = Vector3.new(1, 2, 3) local g = game:GetService("Workspace") workspace.Name = script.Name
return f(1, 2, 3), math.floor(v.X // 2) % 3, (if t[1] then 1 else 2) + bit32.band(7, 3), string.format("%d", 4)"##;
        let mut h = blake3::Hasher::new();
        let header = format!(
            "rostudio bytecode 3|O{} D1 Vector3.new Vector3 mutable globals _G|",
            luau_opt_level()
        );
        h.update(header.as_bytes());
        h.update(&compiler().compile(PROBE).unwrap_or_default());
        h.finalize().as_bytes().to_vec()
    })
}

struct Memory {
    map: HashMap<[u8; 32], Arc<Vec<u8>>>,
    bytes: usize,
}

fn memory() -> &'static Mutex<Memory> {
    static M: OnceLock<Mutex<Memory>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(Memory { map: HashMap::new(), bytes: 0 }))
}

/// Evicts all cached bytecode from RAM and zeroes the tracked memory total.
pub fn clear_memory() {
    let mut cache = memory().lock().unwrap_or_else(|e| e.into_inner());
    cache.map.clear();
    cache.map.shrink_to_fit();
    cache.bytes = 0;
}

fn write_bytecode_atomic(dest: &std::path::Path, bytes: &[u8]) {
    let _ = std::fs::create_dir_all(dir());
    let nonce = STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let staging = dest.with_extension(format!("tmp.{}.{nonce}", std::process::id()));
    if std::fs::write(&staging, bytes).is_ok() && std::fs::rename(&staging, dest).is_err() {
        let _ = std::fs::remove_file(&staging);
    }
}

fn dir() -> PathBuf {
    rostudio_core::assets::cache_dir().join("bytecode")
}

/// Bytecode for a script's source, compiled once per process (and kept on
/// disk for big sources). None: compile it the usual way (small, a syntax
/// error, or the cache is off).
pub fn get(source: &str) -> Option<Arc<Vec<u8>>> {
    // (A Source holding bytecode already is loaded as such by mlua.)
    if !enabled() || source.len() < MIN_MEMORY || source.as_bytes()[0] < 0x09 {
        return None;
    }
    let mut h = blake3::Hasher::new();
    h.update(salt());
    h.update(source.as_bytes());
    let key: [u8; 32] = *h.finalize().as_bytes();
    if let Some(b) = memory().lock().ok()?.map.get(&key) {
        return Some(b.clone());
    }
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let file = dir().join(format!("{hex}.luauc"));
    let disk = source.len() >= MIN_DISK;
    let from_disk = disk.then(|| std::fs::read(&file).ok()).flatten().filter(|b| b.first().is_some_and(|v| *v != 0));
    let bytes = match from_disk {
        Some(b) => b,
        None => {
            // A failed compile (or Luau's error bytecode, first byte 0) goes
            // the usual way, for the usual message.
            let b = compiler().compile(source).ok().filter(|b| b.first().is_some_and(|v| *v != 0))?;
            if disk {
                write_bytecode_atomic(&file, &b);
            }
            b
        }
    };
    let b = Arc::new(bytes);
    if let Ok(mut m) = memory().lock() {
        if m.bytes + b.len() <= MEMORY_CAP {
            m.bytes += b.len();
            m.map.insert(key, b.clone());
        }
    }
    Some(b)
}

fn lower_worker_priority() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
}

/// Gathers script sources from `doc` that qualify for bytecode caching.
pub fn collect_script_sources(doc: &rostudio_core::doc::Document) -> Vec<String> {
    if !enabled() {
        return Vec::new();
    }
    let prop_source = rbx_dom_weak::ustr("Source");
    doc.dom
        .descendants()
        .filter(|inst| matches!(inst.class.as_str(), "Script" | "LocalScript" | "ModuleScript"))
        .filter_map(|inst| match inst.properties.get(&prop_source) {
            Some(rbx_dom_weak::types::Variant::String(text)) if is_cacheable_source(text) => {
                Some(text.clone())
            }
            _ => None,
        })
        .collect()
}

/// Compiles `sources` asynchronously on up to two background worker threads,
/// deduplicated by content hash and ordered largest-first. Starting a new
/// prewarm supersedes any earlier in-flight run.
pub fn prewarm(sources: Vec<String>) {
    let epoch = PREWARM_EPOCH.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    if !enabled() || sources.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("luau-prewarm-coord".into())
        .spawn(move || {
            lower_worker_priority();
            if PREWARM_EPOCH.load(Ordering::Acquire) != epoch {
                return;
            }
            let mut unique_hashes = rustc_hash::FxHashSet::default();
            let mut batch: Vec<String> = sources
                .into_iter()
                .filter(|src| is_cacheable_source(src))
                .filter(|src| unique_hashes.insert(*blake3::hash(src.as_bytes()).as_bytes()))
                .collect();
            if batch.is_empty() || PREWARM_EPOCH.load(Ordering::Acquire) != epoch {
                return;
            }
            batch.sort_unstable_by_key(|src| std::cmp::Reverse(src.len()));

            let cores = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2);
            let workers = cores.saturating_sub(1).clamp(1, 2).min(batch.len());
            let shared_batch = Arc::new(batch);
            let next_idx = Arc::new(AtomicUsize::new(0));

            for worker_id in 0..workers {
                let items = Arc::clone(&shared_batch);
                let index = Arc::clone(&next_idx);
                let _ = std::thread::Builder::new()
                    .name(format!("luau-prewarm-w{worker_id}"))
                    .spawn(move || {
                        lower_worker_priority();
                        while PREWARM_EPOCH.load(Ordering::Acquire) == epoch {
                            let i = index.fetch_add(1, Ordering::Relaxed);
                            let Some(src) = items.get(i) else { break };
                            let _ = get(src);
                        }
                    });
            }
        });
}
