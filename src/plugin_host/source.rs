//! Plugin sources: a file (.lua / .luau / .rbxm / .rbxmx), an installed
//! Creator Store plugin's model, or an in-memory instance tree, read into
//! the model the loader copies under the Plugin instance.
//!
//! Studio names (measured, 0.747): a local plugin file `X.rbxmx` loads as
//! Plugin `user_X.rbxmx`, a bare `X.lua` as `user_X.lua` holding one Script
//! named "Script", a .lua in a subfolder as `user_Sub/Deeper/X.lua`;
//! installed plugins are `cloud_<asset id>` (Studio's log: "Running plugin
//! cloud_701506235"). A Plugins folder: `.lua` files
//! (any case) at any depth, `.rbxmx` / `.rbxm` at the top level only,
//! `.luau` not at all; loaded as all .lua sorted case-insensitively by
//! path, then the .rbxmx, then the .rbxm (Studio reads them in parallel and
//! its order varies; this is its deterministic run). `--plugin X.luau`
//! still loads a .luau file given by name.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rbx_dom_weak::types::Ref;
use rbx_dom_weak::{InstanceBuilder, WeakDom};
use rostudio_core::core_scripts::Bytecode;

/// A decoded plugin model: its instance tree plus any ProtectedString Luau
/// bytecode extracted from `Source` properties (built-in plugins ship compiled
/// Luau bytecode v14).
#[derive(Clone)]
pub struct PluginModel {
    pub dom: Arc<WeakDom>,
    pub bytecode: Arc<HashMap<Ref, Bytecode>>,
}

/// Where a plugin comes from.
#[derive(Clone, Debug)]
pub enum PluginSource {
    /// A local plugin file in a Plugins folder (or given with --plugin).
    File(PathBuf),
    /// A .lua in a subfolder of a Plugins folder: `rel` is its path below
    /// the folder with '/' separators (Plugin.Name `user_<rel>`).
    Nested { path: PathBuf, rel: String },
    /// An installed (Creator Store) plugin: its model file on disk, as the
    /// store downloaded it.
    Cloud { asset_id: u64, path: PathBuf },
    /// A Roblox Studio built-in plugin from
    /// `<Studio>/BuiltInPlugins/Optimized_Embedded_Signature/<Name>.rbxm`.
    BuiltIn(PathBuf),
    /// A RoStudio-shipped Luau/Vide built-in plugin from `plugins/` (a single
    /// `.luau`/`.lua`/`.rbxm`/`.rbxmx` file or a plugin directory with
    /// `init.server.luau` / `init.luau` + `ModuleScript`s and shared `_packages/`).
    Bundled(PathBuf),
    /// A modular native Rust [`super::native::NativePlugin`] hosted inside
    /// `PluginHost`.
    Native(String),
    /// An instance tree already in memory: the root's children are the
    /// plugin's top-level items. `name` is the Plugin's Name as Studio
    /// would give it (`user_Name.rbxmx`, …).
    Tree { name: String, asset_id: Option<u64>, dom: Arc<WeakDom> },
}

impl PluginSource {
    /// Whether this is a built-in plugin (Roblox Studio's or RoStudio's own
    /// bundled suite: higher security identity 6, RobloxPluginGuiService
    /// widgets, not copied into Play DataModels).
    pub fn is_builtin(&self) -> bool {
        matches!(self, PluginSource::BuiltIn(_) | PluginSource::Bundled(_) | PluginSource::Native(_))
    }

    /// Whether this is a RoStudio-bundled Luau plugin.
    pub fn is_bundled(&self) -> bool {
        matches!(self, PluginSource::Bundled(_))
    }

    /// The Plugin instance's Name.
    pub fn plugin_name(&self) -> String {
        match self {
            PluginSource::File(p) => {
                format!("user_{}", p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default())
            }
            PluginSource::Nested { rel, .. } => format!("user_{rel}"),
            PluginSource::Cloud { asset_id, .. } => format!("cloud_{asset_id}"),
            PluginSource::BuiltIn(p) => {
                format!("builtin_{}", p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default())
            }
            PluginSource::Bundled(p) => {
                let stem = p
                    .file_stem()
                    .or_else(|| p.file_name())
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default();
                format!("rostudio_{stem}")
            }
            PluginSource::Native(id) => id.clone(),
            PluginSource::Tree { name, .. } => name.clone(),
        }
    }

    /// printidentity's asset id: the store id, -1 for built-ins, -2 for local plugins.
    pub fn asset_id(&self) -> i64 {
        match self {
            PluginSource::Cloud { asset_id, .. } => *asset_id as i64,
            PluginSource::BuiltIn(_) | PluginSource::Bundled(_) | PluginSource::Native(_) => -1,
            PluginSource::Tree { asset_id: Some(a), .. } => *a as i64,
            _ => -2,
        }
    }

    /// The settings file the plugin's GetSetting / SetSetting use: local and
    /// built-in plugins share InstalledPlugins/0, installed ones have their own.
    pub fn settings_key(&self) -> String {
        match self {
            PluginSource::Cloud { asset_id, .. } => asset_id.to_string(),
            PluginSource::Tree { asset_id: Some(a), .. } => a.to_string(),
            _ => "0".to_string(),
        }
    }

    /// The file it was read from, if any.
    pub fn path(&self) -> Option<&Path> {
        match self {
            PluginSource::File(p)
            | PluginSource::Nested { path: p, .. }
            | PluginSource::Cloud { path: p, .. }
            | PluginSource::BuiltIn(p)
            | PluginSource::Bundled(p) => Some(p),
            PluginSource::Native(_) | PluginSource::Tree { .. } => None,
        }
    }

    /// Reads the plugin's model (again, for a reload).
    pub fn read(&self) -> Result<PluginModel, String> {
        match self {
            PluginSource::BuiltIn(p) => read_builtin_file(p),
            PluginSource::Bundled(p) => {
                read_bundled_plugin(p).map(|dom| PluginModel { dom: Arc::new(dom), bytecode: Arc::new(HashMap::new()) })
            }
            PluginSource::Native(id) => Err(format!("Native plugin {id} is hosted directly in Rust")),
            PluginSource::File(p) | PluginSource::Nested { path: p, .. } | PluginSource::Cloud { path: p, .. } => {
                read_file_model(p)
            }
            PluginSource::Tree { dom, .. } => Ok(PluginModel { dom: dom.clone(), bytecode: Arc::new(HashMap::new()) }),
        }
    }
}

/// Decodes a Studio built-in plugin `.rbxm` (ProtectedString Luau bytecode
/// sources, embedded HASH / SIGN signature chunks stripped).
pub fn read_builtin_file(path: &Path) -> Result<PluginModel, String> {
    let patch = rostudio_core::core_scripts::read(path)?;
    Ok(PluginModel {
        dom: Arc::new(patch.dom),
        bytecode: Arc::new(patch.bytecode),
    })
}

/// Built-in `.rbxm` files in `dir`, sorted case-insensitively by filename.
/// When `filter` is `Some`, only entries whose stem or filename matches
/// (case-insensitively) are included.
pub fn builtin_dir_order(dir: &Path, filter: Option<&[String]>) -> Result<Vec<PluginSource>, String> {
    if !dir.is_dir() {
        return Err(format!("{}: not a folder", dir.display()));
    }
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let is_rbxm = p
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| x.eq_ignore_ascii_case("rbxm"));
        if !is_rbxm {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(wanted) = filter {
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let hit = wanted.iter().any(|w| {
                w.eq_ignore_ascii_case(&name)
                    || w.eq_ignore_ascii_case(&stem)
                    || w.strip_prefix("builtin_").is_some_and(|s| s.eq_ignore_ascii_case(&name) || s.eq_ignore_ascii_case(&stem))
            });
            if !hit {
                continue;
            }
        }
        files.push((name, p));
    }
    files.sort_by_key(|(n, _)| n.to_lowercase());
    Ok(files.into_iter().map(|(_, p)| PluginSource::BuiltIn(p)).collect())
}

/// Decodes a binary or XML plugin model, stripping `HASH`/`SIGN` chunks and
/// preserving any `ProtectedString` Luau bytecode in binary `.rbxm` files.
fn decode_model_parts(bytes: &[u8]) -> Result<(WeakDom, HashMap<Ref, Bytecode>), String> {
    let mut trimmed = bytes;
    if let Some(rest) = trimmed.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        trimmed = rest;
    }
    while let Some((&b, rest)) = trimmed.split_first() {
        if b.is_ascii_whitespace() {
            trimmed = rest;
        } else {
            break;
        }
    }
    if trimmed.starts_with(b"<roblox!") {
        if let Ok(patch) = rostudio_core::core_scripts::decode(trimmed) {
            return Ok((patch.dom, patch.bytecode));
        }
    }
    let dom = rostudio_core::doc::Document::decode(bytes)?;
    Ok((dom, HashMap::new()))
}

fn read_file_parts(path: &Path) -> Result<(WeakDom, HashMap<Ref, Bytecode>), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    match ext.as_str() {
        "lua" | "luau" => {
            let src = String::from_utf8_lossy(&bytes).into_owned();
            let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
            let root = dom.root_ref();
            dom.insert(root, InstanceBuilder::new("Script").with_name("Script").with_property("Source", src));
            Ok((dom, HashMap::new()))
        }
        "rbxm" | "rbxmx" => decode_model_parts(&bytes).map_err(|e| format!("{}: {e}", path.display())),
        _ => Err(format!("{}: not a plugin file (.lua, .luau, .rbxm or .rbxmx)", path.display())),
    }
}

/// Reads a local or cloud plugin file into a [`PluginModel`], preserving any
/// `ProtectedString` Luau bytecode from binary `.rbxm` files.
pub fn read_file_model(path: &Path) -> Result<PluginModel, String> {
    let (dom, bytecode) = read_file_parts(path)?;
    Ok(PluginModel {
        dom: Arc::new(dom),
        bytecode: Arc::new(bytecode),
    })
}

/// A plugin file as a model: a script file becomes one Script named
/// "Script" (measured), a model file its top-level items.
pub fn read_file(path: &Path) -> Result<WeakDom, String> {
    read_file_parts(path).map(|(dom, _)| dom)
}

/// Whether Studio would load this file as a local plugin.
pub fn is_plugin_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("lua" | "luau" | "rbxm" | "rbxmx")
    )
}

/// The plugins of a Plugins folder in Studio's load order (see the header).
pub fn dir_order(dir: &Path) -> Result<Vec<PluginSource>, String> {
    let ext = |p: &Path| p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    let mut lua: Vec<(String, PathBuf)> = Vec::new();
    let mut models: Vec<(u8, String, PathBuf)> = Vec::new();
    fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<(String, PathBuf)>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if p.is_dir() {
                if depth < 32 {
                    walk(&p, &r, depth + 1, out);
                }
            } else if p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("lua") || e.eq_ignore_ascii_case("luau"))
            {
                out.push((r, p));
            }
        }
    }
    if !dir.is_dir() {
        return Err(format!("{}: not a folder", dir.display()));
    }
    walk(dir, "", 0, &mut lua);
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        match ext(&p).as_str() {
            "rbxmx" => models.push((0, name, p)),
            "rbxm" => models.push((1, name, p)),
            _ => {}
        }
    }
    lua.sort_by_key(|(r, _)| r.to_lowercase());
    models.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    let mut out: Vec<PluginSource> = lua
        .into_iter()
        .map(|(rel, path)| if rel.contains('/') { PluginSource::Nested { path, rel } } else { PluginSource::File(path) })
        .collect();
    out.extend(models.into_iter().map(|(_, _, p)| PluginSource::File(p)));
    Ok(out)
}

const ENTRY_SCRIPT_CANDIDATES: &[&str] = &[
    "init.server.luau",
    "init.server.lua",
    "init.luau",
    "init.lua",
    "Main.server.luau",
    "Main.server.lua",
];

/// Resolves the on-disk directory containing RoStudio's bundled Luau plugin suite,
/// returning `None` gracefully when no suite directory is present.
pub fn rostudio_suite_plugins_dir() -> Option<PathBuf> {
    #[cfg(target_arch = "wasm32")]
    {
        return None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(override_dir) = std::env::var_os("ROSTUDIO_SUITE_PLUGINS_DIR") {
            let candidate = PathBuf::from(override_dir);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
        if let Ok(exe_path) = std::env::current_exe() {
            let resolved = exe_path.canonicalize().unwrap_or(exe_path);
            if let Some(exe_dir) = resolved.parent() {
                for rel in ["plugins", "../Resources/plugins", "../share/rostudio/plugins"] {
                    let candidate = exe_dir.join(rel);
                    if candidate.is_dir() {
                        return Some(candidate);
                    }
                }
            }
        }
        let user_data = rostudio_core::paths::data().join("rostudio").join("plugins");
        if user_data.is_dir() {
            return Some(user_data);
        }
        let workspace_plugins = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("plugins");
        if workspace_plugins.is_dir() {
            return Some(workspace_plugins);
        }
        None
    }
}

/// Scans `dir` for bundled Luau plugins (single plugin files or plugin folders
/// containing an entry script), ignoring hidden entries and `_packages`.
pub fn bundled_dir_order(dir: &Path) -> Result<Vec<PluginSource>, String> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = dir;
        return Ok(Vec::new());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let read_iter = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut discovered: Vec<(String, PathBuf)> = Vec::new();
        for entry in read_iter.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.starts_with('_') {
                continue;
            }
            let valid = if path.is_dir() {
                ENTRY_SCRIPT_CANDIDATES.iter().any(|f| path.join(f).is_file())
            } else {
                path.is_file() && is_plugin_file(&path)
            };
            if valid {
                discovered.push((name, path));
            }
        }
        discovered.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
        Ok(discovered
            .into_iter()
            .map(|(_, p)| PluginSource::Bundled(p))
            .collect())
    }
}

/// Loads a bundled Luau plugin from a standalone file or a plugin directory,
/// mounting any sibling `_packages/` directory under a `Packages` folder.
pub fn read_bundled_plugin(path: &Path) -> Result<WeakDom, String> {
    #[cfg(target_arch = "wasm32")]
    {
        return Err(format!("{}: bundled disk plugins unavailable on wasm32", path.display()));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let sibling_packages = path
            .parent()
            .map(|p| p.join("_packages"))
            .filter(|p| p.is_dir());

        if path.is_file() {
            let mut dom = read_file(path)?;
            if let Some(pkg_dir) = sibling_packages {
                let root = dom.root_ref();
                let pkg_folder = dom.insert(root, InstanceBuilder::new("Folder").with_name("Packages"));
                mount_luau_tree(&mut dom, pkg_folder, &pkg_dir, false)?;
            }
            return Ok(dom);
        }
        if !path.is_dir() {
            return Err(format!("{}: not a file or plugin directory", path.display()));
        }
        let folder_name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Plugin".to_string());
        let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
        let root = dom.root_ref();
        let container = dom.insert(root, InstanceBuilder::new("Folder").with_name(folder_name));
        mount_luau_tree(&mut dom, container, path, true)?;
        if let Some(pkg_dir) = sibling_packages {
            let pkg_folder = dom.insert(container, InstanceBuilder::new("Folder").with_name("Packages"));
            mount_luau_tree(&mut dom, pkg_folder, &pkg_dir, false)?;
        }
        Ok(dom)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn mount_luau_tree(dom: &mut WeakDom, parent: Ref, dir: &Path, is_root: bool) -> Result<(), String> {
    let mut entries: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(name, _)| !name.starts_with('.'))
        .collect();
    entries.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));

    for (name, path) in entries {
        if path.is_dir() {
            let init_module = ["init.luau", "init.lua"]
                .iter()
                .map(|f| path.join(f))
                .find(|f| f.is_file());
            let child = if let Some(init_file) = init_module {
                let source = std::fs::read_to_string(&init_file)
                    .map_err(|e| format!("{}: {e}", init_file.display()))?;
                dom.insert(
                    parent,
                    InstanceBuilder::new("ModuleScript")
                        .with_name(name)
                        .with_property("Source", source),
                )
            } else {
                dom.insert(parent, InstanceBuilder::new("Folder").with_name(name))
            };
            mount_luau_tree(dom, child, &path, false)?;
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if !(lower.ends_with(".luau") || lower.ends_with(".lua")) {
            continue;
        }
        if !is_root && matches!(lower.as_str(), "init.luau" | "init.lua") {
            continue;
        }
        let source = std::fs::read_to_string(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let is_entry = is_root
            && ENTRY_SCRIPT_CANDIDATES
                .iter()
                .any(|cand| cand.eq_ignore_ascii_case(&name));
        let is_script = is_entry || lower.ends_with(".server.luau") || lower.ends_with(".server.lua");
        let class_name = if is_script { "Script" } else { "ModuleScript" };
        let inst_name = strip_script_extension(&name);
        dom.insert(
            parent,
            InstanceBuilder::new(class_name)
                .with_name(inst_name)
                .with_property("Source", source),
        );
    }
    Ok(())
}

fn strip_script_extension(filename: &str) -> String {
    const SUFFIXES: &[&str] = &[
        ".server.luau",
        ".server.lua",
        ".client.luau",
        ".client.lua",
        ".luau",
        ".lua",
    ];
    for suffix in SUFFIXES {
        if filename.len() > suffix.len()
            && filename[filename.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        {
            return filename[..filename.len() - suffix.len()].to_string();
        }
    }
    filename.to_string()
}
