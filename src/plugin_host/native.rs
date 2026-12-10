//! Modular native Rust plugin host, lifecycle manager, settings persistence,
//! and file-dialog callback plumbing.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use rbx_dom_weak::types::Ref;
use rustudio_core::doc::Document;
use rustudio_core::rustudio_settings::{BuiltinTool, BuiltinToolChoices};
use serde::{Deserialize, Serialize};

use super::builtin_suite::{BuiltinSuiteRegistry, BuiltinToolDescriptor, ToolCapabilities};
use super::PluginId;

/// Static metadata describing a modular native Rust plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativePluginMeta {
    pub id: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    pub builtin_tool: Option<BuiltinTool>,
    pub capabilities: ToolCapabilities,
}

impl From<&BuiltinToolDescriptor> for NativePluginMeta {
    fn from(desc: &BuiltinToolDescriptor) -> Self {
        Self {
            id: desc.id,
            display_name: desc.display_name,
            description: desc.description,
            builtin_tool: desc.builtin_tool,
            capabilities: desc.capabilities,
        }
    }
}

/// File extension filter passed to a native file-dialog callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDialogFilter {
    pub label: String,
    pub extensions: Vec<String>,
}

/// Request parameters for opening a file or directory dialog from a native plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDialogRequest {
    OpenFile {
        title: String,
        initial_dir: Option<PathBuf>,
        filters: Vec<FileDialogFilter>,
    },
    OpenFiles {
        title: String,
        initial_dir: Option<PathBuf>,
        filters: Vec<FileDialogFilter>,
    },
    SaveFile {
        title: String,
        initial_dir: Option<PathBuf>,
        default_name: Option<String>,
        filters: Vec<FileDialogFilter>,
    },
    PickFolder {
        title: String,
        initial_dir: Option<PathBuf>,
    },
}

/// Result returned by a file-dialog handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDialogResult {
    Selected(Vec<PathBuf>),
    Cancelled,
    Unavailable(String),
}

/// Callback abstraction for delegating native file dialogs out of the plugin host.
pub trait FileDialogProvider {
    fn run_dialog(&self, request: &FileDialogRequest) -> FileDialogResult;
}

impl<F> FileDialogProvider for F
where
    F: Fn(&FileDialogRequest) -> FileDialogResult,
{
    fn run_dialog(&self, request: &FileDialogRequest) -> FileDialogResult {
        (self)(request)
    }
}

/// Context passed into native plugin lifecycle callbacks.
pub struct NativeHostCtx<'a> {
    pub doc: Option<&'a mut Document>,
    pub prefs: Option<&'a mut SuitePrefs>,
    pub file_dialog: Option<&'a dyn FileDialogProvider>,
}

impl<'a> NativeHostCtx<'a> {
    pub fn empty() -> Self {
        Self {
            doc: None,
            prefs: None,
            file_dialog: None,
        }
    }

    pub fn with_doc(doc: &'a mut Document) -> Self {
        Self {
            doc: Some(doc),
            prefs: None,
            file_dialog: None,
        }
    }

    pub fn get_setting(&self, plugin_id: &str, key: &str) -> Option<&serde_json::Value> {
        self.prefs
            .as_ref()
            .and_then(|p| p.get_setting(plugin_id, key))
    }

    pub fn set_setting(&mut self, plugin_id: &str, key: impl Into<String>, value: serde_json::Value) {
        if let Some(prefs) = self.prefs.as_mut() {
            prefs.set_setting(plugin_id, key, value);
        }
    }

    pub fn open_file_dialog(&self, request: &FileDialogRequest) -> FileDialogResult {
        match self.file_dialog {
            Some(provider) => provider.run_dialog(request),
            None => FileDialogResult::Unavailable("no file dialog handler attached".into()),
        }
    }
}

/// Trait implemented by every modular native Rust plugin hosted in `NativePluginHost`.
pub trait NativePlugin: Any + 'static {
    fn meta(&self) -> NativePluginMeta;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;

    fn on_load(&mut self, _ctx: &mut NativeHostCtx<'_>) {}
    fn on_unload(&mut self, _ctx: &mut NativeHostCtx<'_>) {}
    fn on_tick(&mut self, _dt: f64, _ctx: &mut NativeHostCtx<'_>) {}
    fn on_selection_changed(&mut self, _selection: &[Ref], _ctx: &mut NativeHostCtx<'_>) {}
}

/// Registration record pairing plugin metadata with a factory closure.
pub struct NativePluginEntry {
    pub meta: NativePluginMeta,
    pub factory: Box<dyn Fn() -> Box<dyn NativePlugin>>,
}

impl NativePluginEntry {
    pub fn new<F>(meta: NativePluginMeta, factory: F) -> Self
    where
        F: Fn() -> Box<dyn NativePlugin> + 'static,
    {
        Self {
            meta,
            factory: Box::new(factory),
        }
    }
}

/// Persisted Built-in Suite preferences (disabled plugin IDs and per-plugin JSON settings).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SuitePrefs {
    #[serde(default)]
    pub disabled: BTreeSet<String>,
    #[serde(default)]
    pub plugin_settings: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
}

impl SuitePrefs {
    /// Default on-disk location for Built-in Suite preferences.
    pub fn default_path() -> PathBuf {
        rustudio_core::paths::config()
            .join("rustudio")
            .join("builtin_suite_prefs.json")
    }

    /// Loads preferences from `path`, returning defaults if missing or unreadable.
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    /// Writes preferences to `path`, creating parent directories as needed.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let encoded = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize suite prefs: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, encoded.as_bytes())
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path)
            .or_else(|_| std::fs::write(path, encoded.as_bytes()))
            .map_err(|e| format!("persist {}: {e}", path.display()))
    }

    pub fn is_disabled(&self, id: &str) -> bool {
        self.disabled.contains(id)
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        if enabled {
            self.disabled.remove(id);
        } else {
            self.disabled.insert(id.to_string());
        }
    }

    pub fn get_setting(&self, plugin_id: &str, key: &str) -> Option<&serde_json::Value> {
        self.plugin_settings
            .get(plugin_id)
            .and_then(|map| map.get(key))
    }

    pub fn set_setting(&mut self, plugin_id: &str, key: impl Into<String>, value: serde_json::Value) {
        self.plugin_settings
            .entry(plugin_id.to_string())
            .or_default()
            .insert(key.into(), value);
    }
}

struct LiveNativePlugin {
    plugin_id: PluginId,
    instance: Box<dyn NativePlugin>,
}

/// Lifecycle manager for modular native Rust plugins.
#[derive(Default)]
pub struct NativePluginHost {
    registry_order: Vec<&'static str>,
    factories: HashMap<&'static str, NativePluginEntry>,
    live: HashMap<String, LiveNativePlugin>,
    prefs: SuitePrefs,
    prefs_path: Option<PathBuf>,
    file_dialog: Option<Box<dyn FileDialogProvider>>,
}

impl NativePluginHost {
    /// Attaches a preferences JSON file, loading any saved state from disk.
    pub fn attach_prefs_file(&mut self, path: PathBuf) {
        self.prefs = SuitePrefs::load(&path);
        self.prefs_path = Some(path);
    }

    /// Persists current preferences if a backing file is attached.
    pub fn persist_prefs(&self) {
        if let Some(path) = self.prefs_path.as_deref() {
            let _ = self.prefs.save(path);
        }
    }

    /// Attaches a file-dialog callback handler for native plugins.
    pub fn set_file_dialog_provider(&mut self, provider: Box<dyn FileDialogProvider>) {
        self.file_dialog = Some(provider);
    }

    /// Invokes the attached file-dialog callback handler, if present.
    pub fn request_file_dialog(&self, request: &FileDialogRequest) -> FileDialogResult {
        match self.file_dialog.as_deref() {
            Some(provider) => provider.run_dialog(request),
            None => FileDialogResult::Unavailable("no file dialog handler attached".into()),
        }
    }

    /// Registers a native plugin factory. Replacing an existing id updates its factory
    /// while preserving registration order.
    pub fn register_factory(&mut self, entry: NativePluginEntry) {
        let id = entry.meta.id;
        if !self.factories.contains_key(id) {
            self.registry_order.push(id);
        }
        self.factories.insert(id, entry);
    }

    /// Iterates over all registered native plugin metadata in registration order.
    pub fn registered(&self) -> Vec<&NativePluginMeta> {
        self.registry_order
            .iter()
            .filter_map(|id| self.factories.get(id).map(|e| &e.meta))
            .collect()
    }

    /// Returns whether the native plugin with `native_id` is currently loaded.
    pub fn is_loaded(&self, native_id: &str) -> bool {
        self.live.contains_key(native_id)
    }

    /// Returns the host `PluginId` assigned to a currently loaded native plugin.
    pub fn plugin_id(&self, native_id: &str) -> Option<PluginId> {
        self.live.get(native_id).map(|p| p.plugin_id)
    }

    /// Returns whether a Built-in Suite entry (native or bundled Luau) is disabled in prefs.
    pub fn is_suite_disabled(&self, id: &str) -> bool {
        self.prefs.is_disabled(id)
    }

    /// Updates a Built-in Suite enable/disable toggle and persists it to disk.
    pub fn set_suite_enabled_pref(&mut self, id: &str, enabled: bool) {
        self.prefs.set_enabled(id, enabled);
        self.persist_prefs();
    }

    /// Reads a persisted setting for a native plugin.
    pub fn get_setting(&self, plugin_id: &str, key: &str) -> Option<&serde_json::Value> {
        self.prefs.get_setting(plugin_id, key)
    }

    /// Writes a persisted setting for a native plugin and flushes to disk.
    pub fn set_setting(&mut self, plugin_id: &str, key: impl Into<String>, value: serde_json::Value) {
        self.prefs.set_setting(plugin_id, key, value);
        self.persist_prefs();
    }

    /// Loads a registered native plugin by id, allocating a `PluginId` if not already live.
    pub fn load<F>(&mut self, native_id: &str, alloc_id: F) -> Result<PluginId, String>
    where
        F: FnOnce() -> PluginId,
    {
        if let Some(existing) = self.live.get(native_id) {
            return Ok(existing.plugin_id);
        }
        let entry = self
            .factories
            .get(native_id)
            .ok_or_else(|| format!("native plugin '{native_id}' is not registered"))?;
        let mut instance = (entry.factory)();
        let mut ctx = NativeHostCtx {
            doc: None,
            prefs: Some(&mut self.prefs),
            file_dialog: self.file_dialog.as_deref(),
        };
        instance.on_load(&mut ctx);
        let plugin_id = alloc_id();
        self.live.insert(
            native_id.to_string(),
            LiveNativePlugin { plugin_id, instance },
        );
        Ok(plugin_id)
    }

    /// Unloads a running native plugin by id, invoking its `on_unload` hook.
    pub fn unload(&mut self, native_id: &str, ctx: Option<&mut NativeHostCtx<'_>>) -> bool {
        let Some(mut live) = self.live.remove(native_id) else {
            return false;
        };
        if let Some(ctx) = ctx {
            live.instance.on_unload(ctx);
        } else {
            let mut fallback = NativeHostCtx {
                doc: None,
                prefs: Some(&mut self.prefs),
                file_dialog: self.file_dialog.as_deref(),
            };
            live.instance.on_unload(&mut fallback);
        }
        true
    }

    /// Reconciles loaded native built-in plugins against `choices` and user suite preferences.
    pub fn sync_builtin_choices<F>(
        &mut self,
        choices: BuiltinToolChoices,
        mut alloc_id: F,
        mut ctx: Option<&mut NativeHostCtx<'_>>,
    ) where
        F: FnMut() -> PluginId,
    {
        let targets: Vec<(&'static str, bool)> = self
            .registry_order
            .iter()
            .filter_map(|id| {
                let entry = self.factories.get(id)?;
                let allowed_by_choices = entry
                    .meta
                    .builtin_tool
                    .map_or(true, |tool| BuiltinSuiteRegistry::is_native_active(tool, choices));
                let want_loaded = allowed_by_choices && !self.prefs.is_disabled(id);
                Some((*id, want_loaded))
            })
            .collect();

        for (id, want_loaded) in targets {
            if want_loaded {
                if !self.is_loaded(id) {
                    let _ = self.load(id, &mut alloc_id);
                }
            } else if self.is_loaded(id) {
                self.unload(id, ctx.as_mut().map(|c| &mut **c));
            }
        }
    }

    /// Ticks all currently loaded native plugins.
    pub fn tick_all(&mut self, dt: f64, doc: Option<&mut Document>) {
        let mut ctx = NativeHostCtx {
            doc,
            prefs: Some(&mut self.prefs),
            file_dialog: self.file_dialog.as_deref(),
        };
        for id in &self.registry_order {
            if let Some(live) = self.live.get_mut(*id) {
                live.instance.on_tick(dt, &mut ctx);
            }
        }
    }

    /// Typed read access to a loaded native plugin instance.
    pub fn get<T: NativePlugin>(&self, native_id: &str) -> Option<&T> {
        self.live
            .get(native_id)
            .and_then(|live| live.instance.as_any().downcast_ref::<T>())
    }

    /// Typed mutable access to a loaded native plugin instance.
    pub fn get_mut<T: NativePlugin>(&mut self, native_id: &str) -> Option<&mut T> {
        self.live
            .get_mut(native_id)
            .and_then(|live| live.instance.as_any_mut().downcast_mut::<T>())
    }
}

/// Default lightweight native plugin adapter representing a built-in Studio tool.
pub struct BuiltinToolNativePlugin {
    meta: NativePluginMeta,
    active: bool,
}

impl BuiltinToolNativePlugin {
    pub fn new(meta: NativePluginMeta) -> Self {
        Self { meta, active: false }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }
}

impl NativePlugin for BuiltinToolNativePlugin {
    fn meta(&self) -> NativePluginMeta {
        self.meta
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn on_load(&mut self, _ctx: &mut NativeHostCtx<'_>) {
        self.active = true;
    }

    fn on_unload(&mut self, _ctx: &mut NativeHostCtx<'_>) {
        self.active = false;
    }
}

/// Registers Rustudio's default suite of modular native Rust built-in tools.
pub fn register_default_suite(host: &mut NativePluginHost) {
    for desc in BuiltinSuiteRegistry::all_native() {
        let meta = NativePluginMeta::from(desc);
        host.register_factory(NativePluginEntry::new(meta, move || {
            Box::new(BuiltinToolNativePlugin::new(meta))
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustudio_core::rustudio_settings::ToolImpl;

    #[test]
    fn default_suite_registers_and_syncs_builtin_choices() {
        let mut host = NativePluginHost::default();
        register_default_suite(&mut host);
        assert_eq!(host.registered().len(), BuiltinTool::ALL.len());

        let mut next = 1u32;
        let mut alloc = || {
            let id = PluginId(next);
            next += 1;
            id
        };

        let mut choices = BuiltinToolChoices::default();
        host.sync_builtin_choices(choices, &mut alloc, None);
        assert!(host.is_loaded("rustudio_native_ui_editor"));
        assert!(host.get::<BuiltinToolNativePlugin>("rustudio_native_ui_editor").unwrap().is_active());

        // Switching UIEditor to Roblox's plugin unloads the native UI editor adapter.
        choices.plugins_enabled = true;
        choices.ui_editor = ToolImpl::Roblox;
        host.sync_builtin_choices(choices, &mut alloc, None);
        assert!(!host.is_loaded("rustudio_native_ui_editor"));
        assert!(host.is_loaded("rustudio_native_toolbox"));
    }

    #[test]
    fn prefs_persistence_and_file_dialog_callback_work() {
        let dir = std::env::temp_dir().join(format!("rustudio_native_prefs_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let prefs_file = dir.join("prefs.json");

        let mut host = NativePluginHost::default();
        host.attach_prefs_file(prefs_file.clone());
        host.set_suite_enabled_pref("rustudio_TagEditor", false);
        host.set_setting("rustudio_native_ui_editor", "snap_px", serde_json::json!(4));

        let mut reloaded = NativePluginHost::default();
        reloaded.attach_prefs_file(prefs_file);
        assert!(reloaded.is_suite_disabled("rustudio_TagEditor"));
        assert_eq!(
            reloaded.get_setting("rustudio_native_ui_editor", "snap_px"),
            Some(&serde_json::json!(4))
        );

        reloaded.set_file_dialog_provider(Box::new(|req: &FileDialogRequest| match req {
            FileDialogRequest::PickFolder { .. } => FileDialogResult::Selected(vec![PathBuf::from("/tmp/out")]),
            _ => FileDialogResult::Cancelled,
        }));
        let res = reloaded.request_file_dialog(&FileDialogRequest::PickFolder {
            title: "Choose folder".into(),
            initial_dir: None,
        });
        assert_eq!(res, FileDialogResult::Selected(vec![PathBuf::from("/tmp/out")]));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
