//! Data options. Backend parity remains incomplete: see checks/parity/data.md.
//! Pages (DataStore*Pages, MemoryStoreHashMapPages) go through the shared
//! Pages implementation (crates/rostudio-engine/src/domains/pages.rs).
use crate::runtime::World;
use mlua::thread::ThreadStatus;
use mlua::{Function, Lua, MultiValue, RegistryKey, Table, Thread, Value};
use rbx_dom_weak::types::Ref;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[path = "data_budget.rs"]
mod budget;
#[path = "data_config.rs"]
mod config;
#[path = "data_local.rs"]
mod local;
#[path = "data_memory.rs"]
mod memory;
#[path = "data_memory_backend.rs"]
mod memory_backend;
#[path = "data_messaging.rs"]
mod messaging;
#[path = "data_store.rs"]
mod store;
pub use store::bind_context;
pub static LUA_METHODS: std::sync::LazyLock<Vec<(&'static str, &'static str)>> =
    std::sync::LazyLock::new(|| {
        let mut methods = memory::LUA_METHODS.to_vec();
        methods.extend_from_slice(messaging::LUA_METHODS);
        methods.extend_from_slice(config::LUA_METHODS);
        methods.extend_from_slice(store::LUA_METHODS);
        methods
    });

pub const METHODS: &[(&str, &str)] = &[
    ("GetRequestBudgetForRequestType", "DataStoreService"),
    ("SetRateLimitForRequestType", "DataStoreService"),
    ("GetMetadata", "DataStoreSetOptions"),
    ("SetMetadata", "DataStoreSetOptions"),
    ("GetMetadata", "DataStoreIncrementOptions"),
    ("SetMetadata", "DataStoreIncrementOptions"),
    ("SetExperimentalFeatures", "DataStoreOptions"),
    ("BindToClose", "DataModel"),
];
pub const EVENTS: &[(&str, &str)] = &[("UpdateAvailable", "ConfigSnapshot")];
#[derive(Default)]
struct State {
    metadata: HashMap<Ref, Table>,
    properties: HashMap<Ref, Table>,
    bind_to_close: Vec<RegistryKey>,
}
fn err(s: impl Into<String>) -> mlua::Error {
    mlua::Error::RuntimeError(s.into())
}
fn class(lua: &Lua, r: Ref) -> Option<String> {
    lua.app_data_ref::<World>()?
        .d()
        .class_of(r)
        .map(|s| s.to_string())
}
fn copy_table(lua: &Lua, input: Table, depth: usize) -> mlua::Result<Table> {
    if depth > 64 {
        return Err(err("Tables cannot be cyclic"));
    }
    let out = lua.create_table()?;
    for pair in input.pairs::<Value, Value>() {
        let (k, v) = pair?;
        let v = match v {
            Value::Table(t) => Value::Table(copy_table(lua, t, depth + 1)?),
            v => v,
        };
        out.raw_set(k, v)?;
    }
    Ok(out)
}
fn dictionary(v: Option<&Value>) -> mlua::Result<Table> {
    match v {
        Some(Value::Table(t)) => {
            for pair in t.clone().pairs::<Value, Value>() {
                if !matches!(pair?.0, Value::String(_)) {
                    return Err(err("Unable to cast Array to Dictionary"));
                }
            }
            Ok(t.clone())
        }
        v => Err(err(format!(
            "Unable to cast {} to Dictionary",
            match v {
                Some(Value::Integer(_) | Value::Number(_)) => "double",
                Some(Value::Boolean(_)) => "bool",
                Some(Value::String(_)) => "string",
                _ => "nil",
            }
        ))),
    }
}
pub fn call(
    lua: &Lua,
    name: &str,
    this: Ref,
    args: &MultiValue,
) -> Option<mlua::Result<MultiValue>> {
    let c = class(lua, this)?;
    if name == "BindToClose" && rostudio_core::doc::is_a(&c, "DataModel") {
        return Some((|| {
            let func = match args.get(1) {
                Some(Value::Function(f)) => f.clone(),
                None | Some(Value::Nil) => return Err(err("Argument 1 missing or nil")),
                _ => return Err(err("Unable to cast value to function")),
            };
            let key = lua.create_registry_value(func)?;
            if let Some(mut state) = lua.app_data_mut::<State>() {
                state.bind_to_close.push(key);
            }
            Ok(MultiValue::new())
        })());
    }
    if c == "DataStoreService" {
        if let Some(r) = budget::call(lua, name, args) {
            return Some(r);
        }
    }
    let options = matches!(
        c.as_str(),
        "DataStoreSetOptions" | "DataStoreIncrementOptions"
    );
    if options && matches!(name, "GetMetadata" | "SetMetadata") {
        return Some((|| {
            if name == "SetMetadata" {
                let t = copy_table(lua, dictionary(args.get(1))?, 0)?;
                lua.app_data_mut::<State>()
                    .unwrap()
                    .metadata
                    .insert(this, t);
                Ok(MultiValue::new())
            } else {
                let t = lua
                    .app_data_ref::<State>()
                    .unwrap()
                    .metadata
                    .get(&this)
                    .cloned();
                Ok(MultiValue::from_vec(vec![Value::Table(match t {
                    Some(t) => copy_table(lua, t, 0)?,
                    None => lua.create_table()?,
                })]))
            }
        })());
    }
    if c == "DataStoreOptions" && name == "SetExperimentalFeatures" {
        return Some(dictionary(args.get(1)).map(|_| MultiValue::new()));
    }
    None
}

pub fn prop_get(lua: &Lua, r: Ref, class: &str, key: &str) -> mlua::Result<Option<Value>> {
    let props = lua
        .app_data_ref::<State>()
        .and_then(|s| s.properties.get(&r).cloned());
    if let Some(props) = props {
        let value: Value = props.raw_get(key)?;
        if !matches!(value, Value::Nil) {
            return Ok(Some(value));
        }
    }
    if class == "ConfigSnapshot" && matches!(key, "Error" | "Outdated") {
        let props = lua
            .app_data_ref::<State>()
            .and_then(|s| s.properties.get(&r).cloned());
        if let Some(props) = props {
            return Ok(Some(props.get(key)?));
        }
    }
    Ok(None)
}
pub fn newindex(_: &Lua, _: Ref, _: &str, _: &str, _: &Value) -> mlua::Result<bool> {
    Ok(false)
}
pub fn write_acts(_: &str, _: &str) -> bool {
    false
}
/// Universe of the place being played (0 for a local file), set by Play
/// before its runtimes install this domain.
pub static PLAY_UNIVERSE: AtomicU64 = AtomicU64::new(0);

/// Per-place storage key for local DataStore JSON persistence, set by Play
/// before its runtimes install this domain.
static PLAY_STORAGE_KEY: Mutex<Option<String>> = Mutex::new(None);
static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Sets the per-place/project storage key used for local DataStore persistence.
pub fn set_play_storage_key(key: impl Into<String>) {
    if let Ok(mut guard) = PLAY_STORAGE_KEY.lock() {
        *guard = Some(key.into());
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn sanitize_key_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(32));
    for ch in raw.chars() {
        if out.len() >= 32 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "place".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Computes a stable, filesystem-safe storage key for a place/project.
pub fn storage_key_for_place(universe: u64, path: Option<&Path>, title: &str) -> String {
    if universe != 0 {
        return format!("universe_{universe}");
    }
    if let Some(p) = path {
        let full = p.to_string_lossy();
        let stem = p
            .file_stem()
            .and_then(|s| s.to_str())
            .map(sanitize_key_component)
            .unwrap_or_else(|| "place".to_string());
        return format!("place_{stem}_{:016x}", fnv1a_64(full.as_bytes()));
    }
    let clean = sanitize_key_component(title);
    format!("title_{clean}_{:016x}", fnv1a_64(title.as_bytes()))
}

/// Directory where local DataStore JSON files are stored.
pub fn datastore_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ROSTUDIO_DATASTORE_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    rostudio_core::paths::data().join("rostudio").join("datastores")
}

/// Full JSON file path for a given place storage key.
pub fn datastore_path_for_key(key: &str) -> PathBuf {
    datastore_dir().join(format!("{key}.json"))
}

fn current_local_datastore_path(universe: u64) -> PathBuf {
    let key = PLAY_STORAGE_KEY
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| {
            if universe != 0 {
                format!("universe_{universe}")
            } else {
                "default_local".to_string()
            }
        });
    datastore_path_for_key(&key)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LocalDataStoreFile {
    #[serde(default = "default_store_version")]
    pub version: u32,
    #[serde(default)]
    pub stores: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
}

fn default_store_version() -> u32 {
    1
}

impl Default for LocalDataStoreFile {
    fn default() -> Self {
        Self {
            version: 1,
            stores: BTreeMap::new(),
        }
    }
}

/// Loads a local DataStore JSON file, falling back safely to an empty store if
/// the file does not exist or cannot be read/parsed.
pub fn load_local_store_file(path: &Path) -> LocalDataStoreFile {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(_) => return LocalDataStoreFile::default(),
    };
    serde_json::from_str::<LocalDataStoreFile>(&raw).unwrap_or_default()
}

/// Atomically writes a local DataStore JSON file via sibling temp file + rename.
pub fn save_local_store_file(path: &Path, data: &LocalDataStoreFile) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing parent dir"))?;
    std::fs::create_dir_all(parent)?;
    let bytes = serde_json::to_vec_pretty(data)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("datastore.json");
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp_path)?;
        f.write_all(&bytes)?;
        let _ = f.sync_all();
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

struct LocalStorePersistence {
    path: Option<PathBuf>,
    data: LocalDataStoreFile,
    dirty: bool,
}

impl LocalStorePersistence {
    fn open(path: Option<PathBuf>) -> Self {
        let data = path
            .as_deref()
            .map(load_local_store_file)
            .unwrap_or_default();
        Self {
            path,
            data,
            dirty: false,
        }
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        if let Some(ref path) = self.path {
            if save_local_store_file(path, &self.data).is_err() {
                return;
            }
        }
        self.dirty = false;
    }
}

fn lua_to_json(val: &Value, depth: usize) -> Option<serde_json::Value> {
    if depth > 32 {
        return None;
    }
    match val {
        Value::Nil => None,
        Value::Boolean(b) => Some(serde_json::Value::Bool(*b)),
        Value::Integer(i) => Some(serde_json::Value::Number((*i).into())),
        Value::Number(n) => serde_json::Number::from_f64(*n).map(serde_json::Value::Number),
        Value::String(s) => s.to_str().ok().map(|s| serde_json::Value::String(s.to_string())),
        Value::Table(t) => {
            let mut entries: Vec<(Value, Value)> = Vec::new();
            for pair in t.clone().pairs::<Value, Value>() {
                if let Ok((k, v)) = pair {
                    entries.push((k, v));
                }
            }
            if entries.is_empty() {
                return Some(serde_json::Value::Object(serde_json::Map::new()));
            }
            let mut is_array = true;
            let mut max_idx: i64 = 0;
            for (k, _) in &entries {
                match k {
                    Value::Integer(i) if *i >= 1 => {
                        let iv = i64::from(*i);
                        if iv > max_idx {
                            max_idx = iv;
                        }
                    }
                    Value::Number(n) if *n >= 1.0 && n.fract() == 0.0 && *n <= i64::MAX as f64 => {
                        let i = *n as i64;
                        if i > max_idx {
                            max_idx = i;
                        }
                    }
                    _ => {
                        is_array = false;
                        break;
                    }
                }
            }
            if is_array && max_idx as usize == entries.len() {
                let mut arr = vec![serde_json::Value::Null; entries.len()];
                for (k, v) in entries {
                    let idx = match k {
                        Value::Integer(i) => (i - 1) as usize,
                        Value::Number(n) => (n as i64 - 1) as usize,
                        _ => continue,
                    };
                    if let Some(jv) = lua_to_json(&v, depth + 1) {
                        arr[idx] = jv;
                    }
                }
                return Some(serde_json::Value::Array(arr));
            }
            let mut map = serde_json::Map::new();
            for (k, v) in entries {
                let key = match k {
                    Value::String(s) => match s.to_str() {
                        Ok(s) => s.to_string(),
                        Err(_) => continue,
                    },
                    Value::Integer(i) => i.to_string(),
                    Value::Number(n) => n.to_string(),
                    _ => continue,
                };
                if let Some(jv) = lua_to_json(&v, depth + 1) {
                    map.insert(key, jv);
                }
            }
            Some(serde_json::Value::Object(map))
        }
        _ => None,
    }
}

fn json_to_lua(lua: &Lua, val: &serde_json::Value) -> mlua::Result<Value> {
    match val {
        serde_json::Value::Null => Ok(Value::Nil),
        serde_json::Value::Bool(b) => Ok(Value::Boolean(*b)),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64().and_then(|v| mlua::Integer::try_from(v).ok()) {
                Ok(Value::Integer(i))
            } else if let Some(f) = n.as_f64() {
                Ok(Value::Number(f))
            } else {
                Ok(Value::Nil)
            }
        }
        serde_json::Value::String(s) => Ok(Value::String(lua.create_string(s)?)),
        serde_json::Value::Array(arr) => {
            let t = lua.create_table_with_capacity(arr.len(), 0)?;
            for (i, item) in arr.iter().enumerate() {
                t.raw_set(i + 1, json_to_lua(lua, item)?)?;
            }
            Ok(Value::Table(t))
        }
        serde_json::Value::Object(map) => {
            let t = lua.create_table_with_capacity(0, map.len())?;
            for (k, v) in map {
                t.raw_set(k.as_str(), json_to_lua(lua, v)?)?;
            }
            Ok(Value::Table(t))
        }
    }
}

/// Flushes any pending local DataStore writes to disk cleanly.
pub fn flush_local_datastores(lua: &Lua) {
    if let Some(mut persist) = lua.app_data_mut::<LocalStorePersistence>() {
        persist.flush();
    }
}

/// Summary of `DataModel:BindToClose` callback execution during shutdown.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BindToCloseReport {
    pub total: usize,
    pub completed: usize,
    pub timed_out: usize,
}

/// Runs all registered `game:BindToClose` callbacks concurrently up to `timeout`
/// before tearing down the playtest Luau VM, then flushes persisted local DataStores.
pub fn run_bind_to_close(rt: &crate::runtime::Runtime, timeout: Duration) -> BindToCloseReport {
    let lua = &rt.lua;
    let keys: Vec<RegistryKey> = lua
        .app_data_mut::<State>()
        .map(|mut s| std::mem::take(&mut s.bind_to_close))
        .unwrap_or_default();
    if keys.is_empty() {
        flush_local_datastores(lua);
        return BindToCloseReport::default();
    }
    let total = keys.len();
    let started = Instant::now();
    let task_spawn: Option<Function> = lua
        .globals()
        .get::<Table>("task")
        .ok()
        .and_then(|t| t.get::<Function>("spawn").ok());
    let mut threads: Vec<Thread> = Vec::with_capacity(total);
    let mut direct_done = 0usize;
    for key in keys {
        let func = lua.registry_value::<Function>(&key);
        let _ = lua.remove_registry_value(key);
        let Ok(func) = func else {
            direct_done += 1;
            continue;
        };
        if let Some(ref spawn) = task_spawn {
            match spawn.call::<Thread>(func) {
                Ok(th) => threads.push(th),
                Err(e) => {
                    if let Some(mut w) = lua.app_data_mut::<World>() {
                        w.output.push((
                            rostudio_core::log::Level::Error,
                            format!("BindToClose error: {e}"),
                        ));
                    }
                    direct_done += 1;
                }
            }
        } else {
            if let Err(e) = func.call::<()>(()) {
                if let Some(mut w) = lua.app_data_mut::<World>() {
                    w.output.push((
                        rostudio_core::log::Level::Error,
                        format!("BindToClose error: {e}"),
                    ));
                }
            }
            direct_done += 1;
        }
    }
    while started.elapsed() < timeout {
        if threads
            .iter()
            .all(|th| th.status() != ThreadStatus::Resumable)
        {
            break;
        }
        rt.step(1.0 / 60.0);
        if threads
            .iter()
            .any(|th| th.status() == ThreadStatus::Resumable)
            && started.elapsed() < timeout
        {
            let remaining = timeout.saturating_sub(started.elapsed());
            std::thread::sleep(remaining.min(Duration::from_millis(5)));
        }
    }
    let completed = direct_done
        + threads
            .iter()
            .filter(|th| th.status() != ThreadStatus::Resumable)
            .count();
    let timed_out = total.saturating_sub(completed);
    if timed_out > 0 {
        if let Some(mut w) = lua.app_data_mut::<World>() {
            w.output.push((
                rostudio_core::log::Level::Warn,
                format!(
                    "BindToClose: {timed_out} of {total} callback(s) timed out after {:.2}s",
                    timeout.as_secs_f64()
                ),
            ));
        }
    }
    flush_local_datastores(lua);
    BindToCloseReport {
        total,
        completed,
        timed_out,
    }
}

/// A scratch experience of your own where Play may write cloud data:
/// `ROSTUDIO_SCRATCH_UNIVERSE=<universe id>` (unset or 0: none).
pub fn scratch_universe() -> u64 {
    std::env::var("ROSTUDIO_SCRATCH_UNIVERSE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0)
}


/// Whether this Play keeps DataStores, MemoryStores and Messaging local.
/// A published place other than the scratch experience does, unless the
/// user opts in (ROSTUDIO_LIVE_DATA=1 or Studio Settings > rostudio > Use
/// live DataStores, crates/rostudio-core/src/rostudio_settings.rs; latched at Play start). ROSTUDIO_LOCAL_DATASTORE=1
/// (a test aid) keeps everything local regardless: a Play of a live game must never
/// read-modify-write real players' saves (the local player's own save
/// included) or publish to its live servers.
pub fn local_mode_for(universe: u64) -> bool {
    if std::env::var("ROSTUDIO_LOCAL_DATASTORE").as_deref() == Ok("1") {
        return true;
    }
    universe != 0
        && universe != scratch_universe()
        && !rostudio_core::rostudio_settings::live_data()
}

pub fn install(lua: &Lua) -> mlua::Result<()> {
    let universe = PLAY_UNIVERSE.load(Ordering::Relaxed);
    let local_mode = local_mode_for(universe);
    let persist_path = local_mode.then(|| current_local_datastore_path(universe));
    install_mode_with_path(lua, local_mode, persist_path)
}
fn install_mode(lua: &Lua, local_mode: bool) -> mlua::Result<()> {
    install_mode_with_path(lua, local_mode, None)
}
fn install_mode_with_path(
    lua: &Lua,
    local_mode: bool,
    persist_path: Option<PathBuf>,
) -> mlua::Result<()> {
    lua.set_app_data(State::default());
    lua.set_app_data(budget::Budget::default());
    lua.set_app_data(LocalStorePersistence::open(persist_path.clone()));
    let create = lua.create_function(|lua, class: String| {
        let r = crate::runtime::ext::create_any(lua, &class)?;
        crate::runtime::inst_value(lua, r)
    })?;
    let key_props = lua.create_function(|lua, (obj, props): (crate::runtime::LInst, Table)| {
        lua.app_data_mut::<State>().unwrap().properties.insert(obj.0, props);
        Ok(())
    })?;
    let persist_arg: Value = if persist_path.is_some() {
        let p = lua.create_table()?;
        p.set(
            "load_store",
            lua.create_function(|lua, store_key: String| {
                let out = lua.create_table()?;
                let entries: Vec<(String, serde_json::Value)> = lua
                    .app_data_ref::<LocalStorePersistence>()
                    .map(|p| {
                        p.data
                            .stores
                            .get(&store_key)
                            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                            .unwrap_or_default()
                    })
                    .unwrap_or_default();
                for (k, v) in entries {
                    out.raw_set(k, json_to_lua(lua, &v)?)?;
                }
                Ok(out)
            })?,
        )?;
        p.set(
            "set",
            lua.create_function(|lua, (store_key, key, value): (String, String, Value)| {
                let converted = lua_to_json(&value, 0);
                if let Some(mut persist) = lua.app_data_mut::<LocalStorePersistence>() {
                    match converted {
                        Some(jv) => {
                            persist
                                .data
                                .stores
                                .entry(store_key)
                                .or_default()
                                .insert(key, jv);
                        }
                        None => {
                            if let Some(store) = persist.data.stores.get_mut(&store_key) {
                                store.remove(&key);
                                if store.is_empty() {
                                    persist.data.stores.remove(&store_key);
                                }
                            }
                        }
                    }
                    persist.dirty = true;
                    persist.flush();
                }
                Ok(())
            })?,
        )?;
        p.set(
            "flush",
            lua.create_function(|lua, ()| {
                flush_local_datastores(lua);
                Ok(())
            })?,
        )?;
        Value::Table(p)
    } else {
        Value::Nil
    };
    lua.load(local::SOURCE)
        .set_name("=rostudio.data.local")
        .call::<()>((local_mode, create.clone(), key_props, persist_arg))?;
    let register =
        lua.create_function(
            |lua,
             (obj, pages, on_advance): (
                crate::runtime::LInst,
                Vec<Table>,
                Option<mlua::Function>,
            )| {
                super::pages::register_list(lua, obj.0, pages, on_advance)
            },
        )?;
    let now = lua.create_function(|lua, ()| {
        Ok(lua.app_data_ref::<World>().map(|w| w.time).unwrap_or(0.0))
    })?;
    let encode = lua
        .load("return function(v) return game:GetService('HttpService'):JSONEncode(v) end")
        .eval::<mlua::Function>()?;
    lua.load(memory::SOURCE)
        .set_name("=rostudio.data.memory")
        .call::<()>((local_mode, create.clone(), register, now, encode.clone()))?;
    let server = lua.load("return function() local r=game:GetService('RunService'); return r:IsServer() and r:IsRunning() end").eval::<mlua::Function>()?;
    let remote = lua.create_table()?;
    lua.set_named_registry_value("rostudio_messaging_remote", remote.clone())?;
    let messaging_local = local_mode || PLAY_UNIVERSE.load(std::sync::atomic::Ordering::Relaxed) == 0;
    lua.load(messaging::SOURCE)
        .set_name("=rostudio.data.messaging")
        .call::<()>((messaging_local, create.clone(), encode, server.clone(), remote))?;
    let properties = lua.create_function(|lua, (obj, props): (crate::runtime::LInst, Table)| {
        lua.app_data_mut::<State>()
            .unwrap()
            .properties
            .insert(obj.0, props);
        Ok(())
    })?;
    let fire = lua.create_function(
        |lua, (obj, event, args): (crate::runtime::LInst, String, Table)| {
            let args = args
                .sequence_values::<Value>()
                .collect::<mlua::Result<Vec<_>>>()?;
            lua.app_data_mut::<World>()
                .ok_or_else(|| err("the play session has ended"))?
                .fire(obj.0, &event, args);
            Ok(())
        },
    )?;
    let report = lua.create_function(|lua, error: String| {
        if let Some(mut world) = lua.app_data_mut::<World>() {
            world.output.push((rostudio_core::log::Level::Error, error));
        }
        Ok(())
    })?;
    let none = lua
        .load(
            "return Enum and Enum.ConfigSnapshotErrorState and Enum.ConfigSnapshotErrorState.None",
        )
        .eval::<Value>()?;
    lua.load(config::SOURCE)
        .set_name("=rostudio.data.config")
        .call::<()>((local_mode, create, properties, fire, report, server, none))?;
    store::install(lua, local_mode)?;
    memory_backend::install(lua, local_mode)?;
    messaging::install_backend(lua, messaging_local)?;
    Ok(())
}
pub fn step(_: &Lua, _: f64) -> mlua::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn data_runtime_integration() {
        use rostudio_core::doc::Document;
        use crate::runtime::{RunMode, Runtime};
        use rbx_dom_weak::InstanceBuilder;
        let mut d = Document::new_place();
        let parent = d
            .find_child(d.dom.root_ref(), "ServerScriptService")
            .unwrap();
        let script = d.dom.insert(parent, InstanceBuilder::new("Script").with_name("DataIntegration").with_property("Source", r#"
local o=Instance.new('DataStoreSetOptions');o:SetMetadata({a={b=1}});local m=o:GetMetadata();m.a.b=2;assert(o:GetMetadata().a.b==1)
local ms=game:GetService('MemoryStoreService');local h=ms:GetHashMap('integration');h:SetAsync('a',1,100);h:SetAsync('b',2,100);assert(h:GetAsync('a')==1)
local p=h:ListItemsAsync(1);assert(typeof(p)=='Instance' and p:GetCurrentPage()[1].key=='a' and not p.IsFinished);p:AdvanceToNextPageAsync();assert(p.IsFinished and p:GetCurrentPage()[1].key=='b')
local q=ms:GetQueue('integration');q:AddAsync('item',100,1);local values,id=q:ReadAsync(1,false,0);assert(values[1]=='item');q:RemoveAsync(id);assert(q:GetSizeAsync()==0)
local cs=game:GetService('ConfigService');cs:SetTestingValue('a',1);local s=cs:GetConfigAsync();assert(s:GetValue('a')==1 and s.Error==Enum.ConfigSnapshotErrorState.None and not s.Outdated)
local updates,changes=0,0;s.UpdateAvailable:Connect(function()updates+=1 end);s:GetValueChangedSignal('a'):Connect(function(v)assert(v==2);changes+=1 end)
cs:SetTestingValue('a',2);task.wait();assert(updates==1 and changes==0 and s.Outdated);s:Refresh();task.wait();assert(changes==1 and s:GetValue('a')==2 and not s.Outdated)
local messaging=game:GetService('MessagingService');local received=0;local connection=messaging:SubscribeAsync('integration',function(m)assert(m.Data.value==3 and type(m.Sent)=='number');received+=1 end)
messaging:PublishAsync('integration',{value=3});task.wait();assert(received==1);connection:Disconnect();messaging:PublishAsync('integration',{value=3});task.wait();assert(received==1)
shared.__data_integration_done=true
"#.to_string()));
        let rt = Runtime::new().unwrap();
        rt.enter(World::new(d, RunMode::Run));
        rt.bind_globals().unwrap();
        install_mode(&rt.lua, true).unwrap();
        rt.run_script(script);
        for _ in 0..300 {
            rt.step(0.1);
        }
        let done = rt
            .lua
            .globals()
            .get::<Table>("shared")
            .unwrap()
            .get::<bool>("__data_integration_done")
            .unwrap_or(false);
        let out = rt.world_mut().unwrap().output.clone();
        assert!(done, "integration did not finish: {out:?}");
    }
    #[test]
    fn messaging_uses_local_mode_when_unpublished() {
        use rostudio_core::doc::Document;
        use crate::runtime::{RunMode, Runtime};
        use rbx_dom_weak::InstanceBuilder;
        PLAY_UNIVERSE.store(0, std::sync::atomic::Ordering::Relaxed);
        let mut d = Document::new_place();
        let parent = d.find_child(d.dom.root_ref(), "ServerScriptService").unwrap();
        let script = d.dom.insert(parent, InstanceBuilder::new("Script").with_name("MsgLocal").with_property("Source", r#"
local m = game:GetService('MessagingService')
local got = 0
local c = m:SubscribeAsync('t', function(msg) if msg.Data == 'hi' then got += 1 end end)
m:PublishAsync('t', 'hi')
task.wait()
c:Disconnect()
shared.__msg_local_got = got
"#.to_string()));
        let rt = Runtime::new().unwrap();
        rt.enter(World::new(d, RunMode::Run));
        rt.bind_globals().unwrap();
        install_mode(&rt.lua, false).unwrap();
        rt.run_script(script);
        for _ in 0..10 {
            rt.step(0.05);
        }
        let got = rt.lua.globals().get::<Table>("shared").unwrap().get::<i64>("__msg_local_got").unwrap_or(0);
        let out = rt.world_mut().unwrap().output.clone();
        assert_eq!(got, 1, "unpublished MessagingService should deliver locally: {out:?}");
    }
    #[test]
    fn metadata_is_deep_copied() {
        let lua = Lua::new();
        let t: Table = lua.load("return {x={a=1}}").eval().unwrap();
        let c = copy_table(&lua, t.clone(), 0).unwrap();
        t.get::<Table>("x").unwrap().set("a", 2).unwrap();
        assert_eq!(c.get::<Table>("x").unwrap().get::<i32>("a").unwrap(), 1);
        assert!(dictionary(Some(&Value::Integer(1))).is_err());
        let array = lua.load("return {1,2}").eval::<Table>().unwrap();
        assert!(dictionary(Some(&Value::Table(array))).is_err());
    }
    #[test]
    fn local_writes_and_unpublished_errors() {
        let lua = Lua::new();
        lua.load("__rs_lua_methods={}; game={PlaceId=0}; function warn(...) end")
            .exec()
            .unwrap();
        lua.load(local::SOURCE).call::<()>(false).unwrap();
        let e = lua
            .load("return __rs_lua_methods.GetDataStore(game,'x')")
            .eval::<Value>()
            .unwrap_err();
        assert!(e
            .to_string()
            .contains("You must publish this place to the web to access DataStore."));
        lua.load(local::SOURCE).call::<()>(true).unwrap();
        lua.load("local d=__rs_lua_methods.GetDataStore(game,'x'); d:SetAsync('k',{n=2}); local v=d:GetAsync('k');v.n=3;assert(d:GetAsync('k').n==2); assert(d:RemoveAsync('k').n==2);assert(d:GetAsync('k')==nil)").exec().unwrap();
        lua.load("game.PlaceId=123").exec().unwrap();
        lua.load(local::SOURCE).call::<()>(false).unwrap();
        let e = lua
            .load("return __rs_lua_methods.GetDataStore(game,'x')")
            .eval::<Value>()
            .unwrap_err();
        assert!(e.to_string().contains("backend is not implemented"));
    }

    #[test]
    fn local_datastore_round_trip_persistence() {
        use rostudio_core::doc::Document;
        use crate::runtime::{RunMode, Runtime};
        use rbx_dom_weak::InstanceBuilder;

        let dir = std::env::temp_dir().join(format!(
            "rostudio_ds_test_{}_{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let path = dir.join("place_roundtrip.json");

        // Session 1: write to DataStore, GlobalDataStore, and OrderedDataStore.
        {
            let mut d = Document::new_place();
            let parent = d
                .find_child(d.dom.root_ref(), "ServerScriptService")
                .unwrap();
            let script = d.dom.insert(
                parent,
                InstanceBuilder::new("Script")
                    .with_name("SaveData")
                    .with_property(
                        "Source",
                        r#"
local dss = game:GetService("DataStoreService")
local ds = dss:GetDataStore("PlayerData")
ds:SetAsync("hero", { coins = 250, bag = { "sword", "potion" } })
ds:SetAsync("temp", "remove_me")
ds:RemoveAsync("temp")
ds:UpdateAsync("hero", function(old)
    old.coins = old.coins + 50
    return old
end)

local gds = dss:GetGlobalDataStore()
gds:IncrementAsync("visits", 7)

local ods = dss:GetOrderedDataStore("Scores")
ods:SetAsync("alice", 100)
ods:SetAsync("bob", 300)
shared.__save_done = true
"#
                        .to_string(),
                    ),
            );
            let rt = Runtime::new().unwrap();
            rt.enter(World::new(d, RunMode::Run));
            rt.bind_globals().unwrap();
            install_mode_with_path(&rt.lua, true, Some(path.clone())).unwrap();
            rt.run_script(script);
            for _ in 0..20 {
                rt.step(0.05);
            }
            flush_local_datastores(&rt.lua);
            let done = rt
                .lua
                .globals()
                .get::<Table>("shared")
                .unwrap()
                .get::<bool>("__save_done")
                .unwrap_or(false);
            let out = rt.world_mut().unwrap().output.clone();
            assert!(done, "session 1 did not finish: {out:?}");
        }

        assert!(path.exists(), "persisted DataStore JSON file was not created");

        // Session 2: brand new VM reloads persisted DataStore values from disk.
        {
            let mut d = Document::new_place();
            let parent = d
                .find_child(d.dom.root_ref(), "ServerScriptService")
                .unwrap();
            let script = d.dom.insert(
                parent,
                InstanceBuilder::new("Script")
                    .with_name("LoadData")
                    .with_property(
                        "Source",
                        r#"
local dss = game:GetService("DataStoreService")
local ds = dss:GetDataStore("PlayerData")
local hero = ds:GetAsync("hero")
assert(type(hero) == "table", "hero missing")
assert(hero.coins == 300, "expected 300 coins, got " .. tostring(hero.coins))
assert(hero.bag[1] == "sword" and hero.bag[2] == "potion", "bag mismatch")
assert(ds:GetAsync("temp") == nil, "removed key should stay nil")

local gds = dss:GetGlobalDataStore()
assert(gds:GetAsync("visits") == 7, "global store visits mismatch")

local ods = dss:GetOrderedDataStore("Scores")
local page = ods:GetSortedAsync(false, 10):GetCurrentPage()
assert(#page == 2, "expected 2 sorted rows")
assert(page[1].key == "bob" and page[1].value == 300, "top score mismatch")
assert(page[2].key == "alice" and page[2].value == 100, "second score mismatch")
shared.__load_done = true
"#
                        .to_string(),
                    ),
            );
            let rt = Runtime::new().unwrap();
            rt.enter(World::new(d, RunMode::Run));
            rt.bind_globals().unwrap();
            install_mode_with_path(&rt.lua, true, Some(path.clone())).unwrap();
            rt.run_script(script);
            for _ in 0..20 {
                rt.step(0.05);
            }
            let done = rt
                .lua
                .globals()
                .get::<Table>("shared")
                .unwrap()
                .get::<bool>("__load_done")
                .unwrap_or(false);
            let out = rt.world_mut().unwrap().output.clone();
            assert!(done, "session 2 did not verify persisted data: {out:?}");
        }

        // Verify safe error handling (no panic) when writing to an invalid target (directory).
        let err = save_local_store_file(&dir, &LocalDataStoreFile::default());
        assert!(err.is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bind_to_close_runs_and_flushes_datastore() {
        use rostudio_core::doc::Document;
        use crate::runtime::{RunMode, Runtime};
        use rbx_dom_weak::InstanceBuilder;

        let dir = std::env::temp_dir().join(format!(
            "rostudio_btc_test_{}_{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let path = dir.join("btc_place.json");

        {
            let mut d = Document::new_place();
            let parent = d
                .find_child(d.dom.root_ref(), "ServerScriptService")
                .unwrap();
            let script = d.dom.insert(
                parent,
                InstanceBuilder::new("Script")
                    .with_name("BindClose")
                    .with_property(
                        "Source",
                        r#"
local ds = game:GetService("DataStoreService"):GetDataStore("CloseStore")
game:BindToClose(function()
    ds:SetAsync("sync_key", "saved")
end)
game:BindToClose(function()
    task.wait(0.02)
    ds:SetAsync("async_key", 42)
end)
shared.__bound = true
"#
                        .to_string(),
                    ),
            );
            let rt = Runtime::new().unwrap();
            rt.enter(World::new(d, RunMode::Run));
            rt.bind_globals().unwrap();
            install_mode_with_path(&rt.lua, true, Some(path.clone())).unwrap();
            rt.run_script(script);
            for _ in 0..10 {
                rt.step(0.02);
            }
            let bound = rt
                .lua
                .globals()
                .get::<Table>("shared")
                .unwrap()
                .get::<bool>("__bound")
                .unwrap_or(false);
            assert!(bound, "script did not register BindToClose");

            let report = run_bind_to_close(&rt, Duration::from_secs(2));
            assert_eq!(report.total, 2);
            assert_eq!(report.completed, 2);
            assert_eq!(report.timed_out, 0);
        }

        let loaded = load_local_store_file(&path);
        let store = loaded.stores.get("CloseStore/global").expect("CloseStore missing");
        assert_eq!(store.get("sync_key"), Some(&serde_json::json!("saved")));
        assert_eq!(store.get("async_key"), Some(&serde_json::json!(42)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bind_to_close_respects_timeout_budget() {
        use rostudio_core::doc::Document;
        use crate::runtime::{RunMode, Runtime};
        use rbx_dom_weak::InstanceBuilder;

        let mut d = Document::new_place();
        let parent = d
            .find_child(d.dom.root_ref(), "ServerScriptService")
            .unwrap();
        let script = d.dom.insert(
            parent,
            InstanceBuilder::new("Script")
                .with_name("BindCloseHang")
                .with_property(
                    "Source",
                    r#"
game:BindToClose(function()
    shared.__fast_ran = true
end)
game:BindToClose(function()
    while true do
        task.wait(0.02)
    end
end)
"#
                    .to_string(),
                ),
        );
        let rt = Runtime::new().unwrap();
        rt.enter(World::new(d, RunMode::Run));
        rt.bind_globals().unwrap();
        install_mode_with_path(&rt.lua, true, None).unwrap();
        rt.run_script(script);
        for _ in 0..5 {
            rt.step(0.02);
        }

        let started = Instant::now();
        let report = run_bind_to_close(&rt, Duration::from_millis(120));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "BindToClose hung past timeout budget"
        );
        assert_eq!(report.total, 2);
        assert_eq!(report.completed, 1);
        assert_eq!(report.timed_out, 1);
        let fast_ran = rt
            .lua
            .globals()
            .get::<Table>("shared")
            .unwrap()
            .get::<bool>("__fast_ran")
            .unwrap_or(false);
        assert!(fast_ran);
    }
}
