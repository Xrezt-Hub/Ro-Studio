//! Native Rust plugin runtime: lifecycle hosting, persisted Built-in Suite
//! preferences, and delegated OS file-dialog callbacks.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use rbx_dom_weak::types::Ref;
use rostudio_core::doc::Document;
use rostudio_core::rostudio_settings::{BuiltinTool, BuiltinToolChoices};
use serde::{Deserialize, Serialize};

use super::builtin_suite::{BuiltinSuiteRegistry, BuiltinToolDescriptor, ToolCapabilities};
use super::PluginId;

// ---------------------------------------------------------------------------
// Metadata & file-dialog delegation
// ---------------------------------------------------------------------------

/// Immutable descriptor attached to a modular native Rust plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativePluginMeta {
    pub id: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    pub builtin_tool: Option<BuiltinTool>,
    pub capabilities: ToolCapabilities,
}

impl From<&BuiltinToolDescriptor> for NativePluginMeta {
    fn from(descriptor: &BuiltinToolDescriptor) -> Self {
        Self {
            id: descriptor.id,
            display_name: descriptor.display_name,
            description: descriptor.description,
            builtin_tool: descriptor.builtin_tool,
            capabilities: descriptor.capabilities,
        }
    }
}

/// Extension filter entry supplied when requesting a native file dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDialogFilter {
    pub label: String,
    pub extensions: Vec<String>,
}

/// Parameters describing a file or directory picker dialog requested by a plugin.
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

/// Outcome returned by a [`FileDialogProvider`] invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDialogResult {
    Selected(Vec<PathBuf>),
    Cancelled,
    Unavailable(String),
}

/// Host-supplied bridge for presenting native file/folder dialogs to plugins.
pub trait FileDialogProvider {
    fn run_dialog(&self, request: &FileDialogRequest) -> FileDialogResult;
}

impl<F> FileDialogProvider for F
where
    F: Fn(&FileDialogRequest) -> FileDialogResult,
{
    fn run_dialog(&self, request: &FileDialogRequest) -> FileDialogResult {
        self(request)
    }
}

fn dispatch_file_dialog(
    provider: Option<&dyn FileDialogProvider>,
    request: &FileDialogRequest,
) -> FileDialogResult {
    match provider {
        Some(handler) => handler.run_dialog(request),
        None => FileDialogResult::Unavailable("no file dialog provider attached".to_owned()),
    }
}

// ---------------------------------------------------------------------------
// Plugin execution context & trait contract
// ---------------------------------------------------------------------------

/// Borrowed host services exposed to native plugin lifecycle callbacks.
pub struct NativeHostCtx<'a> {
    pub doc: Option<&'a mut Document>,
    pub prefs: Option<&'a mut SuitePrefs>,
    pub file_dialog: Option<&'a dyn FileDialogProvider>,
}

impl<'a> NativeHostCtx<'a> {
    /// Creates a detached context with no document, preferences, or dialog handler.
    pub fn empty() -> Self {
        Self {
            doc: None,
            prefs: None,
            file_dialog: None,
        }
    }

    /// Creates a context bound only to a mutable [`Document`].
    pub fn with_doc(doc: &'a mut Document) -> Self {
        Self {
            doc: Some(doc),
            prefs: None,
            file_dialog: None,
        }
    }

    /// Reads a saved JSON setting for `plugin_id` if preferences are attached.
    pub fn get_setting(&self, plugin_id: &str, key: &str) -> Option<&serde_json::Value> {
        self.prefs
            .as_deref()
            .and_then(|prefs| prefs.get_setting(plugin_id, key))
    }

    /// Writes a JSON setting for `plugin_id` if preferences are attached.
    pub fn set_setting(
        &mut self,
        plugin_id: &str,
        key: impl Into<String>,
        value: serde_json::Value,
    ) {
        if let Some(prefs) = self.prefs.as_deref_mut() {
            prefs.set_setting(plugin_id, key, value);
        }
    }

    /// Requests a file or folder dialog through the attached provider, if any.
    pub fn open_file_dialog(&self, request: &FileDialogRequest) -> FileDialogResult {
        dispatch_file_dialog(self.file_dialog, request)
    }
}

/// Lifecycle interface implemented by modular native Rust plugins.
pub trait NativePlugin: Any + 'static {
    fn meta(&self) -> NativePluginMeta;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;

    fn on_load(&mut self, _ctx: &mut NativeHostCtx<'_>) {}
    fn on_unload(&mut self, _ctx: &mut NativeHostCtx<'_>) {}
    fn on_tick(&mut self, _dt: f64, _ctx: &mut NativeHostCtx<'_>) {}
    fn on_selection_changed(&mut self, _selection: &[Ref], _ctx: &mut NativeHostCtx<'_>) {}
}

/// Pairs static plugin metadata with a constructor closure.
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

// ---------------------------------------------------------------------------
// Persisted Built-in Suite preferences
// ---------------------------------------------------------------------------

/// On-disk preference store for disabled Built-in Suite entries and per-plugin JSON settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SuitePrefs {
    #[serde(default)]
    pub disabled: BTreeSet<String>,
    #[serde(default)]
    pub plugin_settings: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
}

impl SuitePrefs {
    /// Returns the default config path for Built-in Suite preferences.
    pub fn default_path() -> PathBuf {
        rostudio_core::paths::config()
            .join("rostudio")
            .join("builtin_suite_prefs.json")
    }

    /// Loads preferences from `path`, falling back to defaults when missing or malformed.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|contents| serde_json::from_str(&contents).ok())
            .unwrap_or_default()
    }

    /// Atomically writes preferences as pretty JSON, creating parent directories as needed.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create directory {}: {err}", parent.display()))?;
        }
        let payload = serde_json::to_string_pretty(self)
            .map_err(|err| format!("failed to serialize suite preferences: {err}"))?;

        let staging = path.with_extension("json.tmp");
        std::fs::write(&staging, payload.as_bytes())
            .map_err(|err| format!("failed to write staging file {}: {err}", staging.display()))?;

        if std::fs::rename(&staging, path).is_err() {
            let _ = std::fs::remove_file(&staging);
            std::fs::write(path, payload.as_bytes())
                .map_err(|err| format!("failed to write preferences {}: {err}", path.display()))?;
        }
        Ok(())
    }

    pub fn is_disabled(&self, id: &str) -> bool {
        self.disabled.contains(id)
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        if enabled {
            self.disabled.remove(id);
        } else {
            self.disabled.insert(id.to_owned());
        }
    }

    pub fn get_setting(&self, plugin_id: &str, key: &str) -> Option<&serde_json::Value> {
        self.plugin_settings
            .get(plugin_id)
            .and_then(|bucket| bucket.get(key))
    }

    pub fn set_setting(
        &mut self,
        plugin_id: &str,
        key: impl Into<String>,
        value: serde_json::Value,
    ) {
        self.plugin_settings
            .entry(plugin_id.to_owned())
            .or_default()
            .insert(key.into(), value);
    }
}

// ---------------------------------------------------------------------------
// Host runtime
// ---------------------------------------------------------------------------

struct RunningPlugin {
    plugin_id: PluginId,
    plugin: Box<dyn NativePlugin>,
}

/// Manages registration, lifecycle, preferences, and per-frame ticking for native Rust plugins.
#[derive(Default)]
pub struct NativePluginHost {
    entries: Vec<NativePluginEntry>,
    entry_index: HashMap<&'static str, usize>,
    active: HashMap<String, RunningPlugin>,
    prefs: SuitePrefs,
    prefs_path: Option<PathBuf>,
    file_dialog: Option<Box<dyn FileDialogProvider>>,
}

impl NativePluginHost {
    /// Binds a backing JSON file and immediately loads any saved suite preferences.
    pub fn attach_prefs_file(&mut self, path: PathBuf) {
        self.prefs = SuitePrefs::load(&path);
        self.prefs_path = Some(path);
    }

    /// Flushes preferences to disk when a backing file is attached.
    pub fn persist_prefs(&self) {
        if let Some(path) = self.prefs_path.as_deref() {
            let _ = self.prefs.save(path);
        }
    }

    /// Installs a file-dialog provider used by native plugins and direct host requests.
    pub fn set_file_dialog_provider(&mut self, provider: Box<dyn FileDialogProvider>) {
        self.file_dialog = Some(provider);
    }

    /// Dispatches a file-dialog request to the installed provider, if present.
    pub fn request_file_dialog(&self, request: &FileDialogRequest) -> FileDialogResult {
        dispatch_file_dialog(self.file_dialog.as_deref(), request)
    }

    /// Registers a native plugin factory, replacing any prior entry with the same id in place.
    pub fn register_factory(&mut self, entry: NativePluginEntry) {
        let id = entry.meta.id;
        if let Some(&idx) = self.entry_index.get(id) {
            self.entries[idx] = entry;
        } else {
            let idx = self.entries.len();
            self.entries.push(entry);
            self.entry_index.insert(id, idx);
        }
    }

    /// Returns metadata for all registered native plugins in registration order.
    pub fn registered(&self) -> Vec<&NativePluginMeta> {
        self.entries.iter().map(|entry| &entry.meta).collect()
    }

    /// Reports whether `native_id` currently has a live plugin instance.
    pub fn is_loaded(&self, native_id: &str) -> bool {
        self.active.contains_key(native_id)
    }

    /// Returns the assigned [`PluginId`] for a currently loaded native plugin.
    pub fn plugin_id(&self, native_id: &str) -> Option<PluginId> {
        self.active.get(native_id).map(|running| running.plugin_id)
    }

    /// Reports whether a Built-in Suite entry (native or bundled Luau) is disabled in prefs.
    pub fn is_suite_disabled(&self, id: &str) -> bool {
        self.prefs.is_disabled(id)
    }

    /// Toggles a Built-in Suite entry's enabled preference and persists the change.
    pub fn set_suite_enabled_pref(&mut self, id: &str, enabled: bool) {
        self.prefs.set_enabled(id, enabled);
        self.persist_prefs();
    }

    /// Reads a persisted setting for `plugin_id`.
    pub fn get_setting(&self, plugin_id: &str, key: &str) -> Option<&serde_json::Value> {
        self.prefs.get_setting(plugin_id, key)
    }

    /// Stores a setting for `plugin_id` and persists preferences to disk.
    pub fn set_setting(
        &mut self,
        plugin_id: &str,
        key: impl Into<String>,
        value: serde_json::Value,
    ) {
        self.prefs.set_setting(plugin_id, key, value);
        self.persist_prefs();
    }

    /// Instantiates and loads a registered native plugin, reusing its `PluginId` if already live.
    pub fn load<F>(&mut self, native_id: &str, alloc_id: F) -> Result<PluginId, String>
    where
        F: FnOnce() -> PluginId,
    {
        if let Some(running) = self.active.get(native_id) {
            return Ok(running.plugin_id);
        }

        let Some(&idx) = self.entry_index.get(native_id) else {
            return Err(format!("native plugin '{native_id}' is not registered"));
        };

        let mut plugin = (self.entries[idx].factory)();
        let mut ctx = NativeHostCtx {
            doc: None,
            prefs: Some(&mut self.prefs),
            file_dialog: self.file_dialog.as_deref(),
        };
        plugin.on_load(&mut ctx);

        let plugin_id = alloc_id();
        self.active.insert(
            native_id.to_owned(),
            RunningPlugin { plugin_id, plugin },
        );
        Ok(plugin_id)
    }

    /// Unloads a live native plugin by id, invoking `on_unload` before dropping it.
    pub fn unload(&mut self, native_id: &str, ctx: Option<&mut NativeHostCtx<'_>>) -> bool {
        let Some(mut running) = self.active.remove(native_id) else {
            return false;
        };

        match ctx {
            Some(provided) => running.plugin.on_unload(provided),
            None => {
                let mut local_ctx = NativeHostCtx {
                    doc: None,
                    prefs: Some(&mut self.prefs),
                    file_dialog: self.file_dialog.as_deref(),
                };
                running.plugin.on_unload(&mut local_ctx);
            }
        }
        true
    }

    /// Reconciles active native plugins with `choices` and persisted suite preferences.
    pub fn sync_builtin_choices<F>(
        &mut self,
        choices: BuiltinToolChoices,
        mut alloc_id: F,
        mut ctx: Option<&mut NativeHostCtx<'_>>,
    ) where
        F: FnMut() -> PluginId,
    {
        let plan: Vec<(&'static str, bool)> = self
            .entries
            .iter()
            .map(|entry| (entry.meta.id, self.should_be_active(&entry.meta, choices)))
            .collect();

        for (id, want_active) in plan {
            match (want_active, self.is_loaded(id)) {
                (true, false) => {
                    let _ = self.load(id, &mut alloc_id);
                }
                (false, true) => {
                    self.unload(id, ctx.as_deref_mut());
                }
                _ => {}
            }
        }
    }

    /// Invokes `on_tick` on every currently active plugin in registration order.
    pub fn tick_all(&mut self, dt: f64, doc: Option<&mut Document>) {
        let mut ctx = NativeHostCtx {
            doc,
            prefs: Some(&mut self.prefs),
            file_dialog: self.file_dialog.as_deref(),
        };
        for entry in &self.entries {
            if let Some(running) = self.active.get_mut(entry.meta.id) {
                running.plugin.on_tick(dt, &mut ctx);
            }
        }
    }

    /// Returns a typed immutable reference to a loaded native plugin instance.
    pub fn get<T: NativePlugin>(&self, native_id: &str) -> Option<&T> {
        self.active
            .get(native_id)
            .and_then(|running| running.plugin.as_any().downcast_ref::<T>())
    }

    /// Returns a typed mutable reference to a loaded native plugin instance.
    pub fn get_mut<T: NativePlugin>(&mut self, native_id: &str) -> Option<&mut T> {
        self.active
            .get_mut(native_id)
            .and_then(|running| running.plugin.as_any_mut().downcast_mut::<T>())
    }

    fn should_be_active(&self, meta: &NativePluginMeta, choices: BuiltinToolChoices) -> bool {
        if self.prefs.is_disabled(meta.id) {
            return false;
        }
        match meta.builtin_tool {
            Some(tool) => BuiltinSuiteRegistry::is_native_active(tool, choices),
            None => true,
        }
    }
}

// ---------------------------------------------------------------------------
// Default built-in tool adapter & suite registration
// ---------------------------------------------------------------------------

/// Lightweight native plugin adapter tracking activation state for a built-in Studio tool.
pub struct BuiltinToolNativePlugin {
    meta: NativePluginMeta,
    active: bool,
}

impl BuiltinToolNativePlugin {
    pub fn new(meta: NativePluginMeta) -> Self {
        Self {
            meta,
            active: false,
        }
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

/// Registers every native Rust tool from [`BuiltinSuiteRegistry`] onto `host`.
pub fn register_default_suite(host: &mut NativePluginHost) {
    for descriptor in BuiltinSuiteRegistry::all_native() {
        let meta = NativePluginMeta::from(descriptor);
        host.register_factory(NativePluginEntry::new(meta, move || {
            Box::new(BuiltinToolNativePlugin::new(meta))
        }));
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use rostudio_core::rostudio_settings::ToolImpl;

    struct CounterPlugin {
        meta: NativePluginMeta,
        loads: Rc<Cell<u32>>,
        unloads: Rc<Cell<u32>>,
        ticks: u32,
        accum_dt: f64,
    }

    impl NativePlugin for CounterPlugin {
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
            self.loads.set(self.loads.get() + 1);
        }
        fn on_unload(&mut self, _ctx: &mut NativeHostCtx<'_>) {
            self.unloads.set(self.unloads.get() + 1);
        }
        fn on_tick(&mut self, dt: f64, _ctx: &mut NativeHostCtx<'_>) {
            self.ticks += 1;
            self.accum_dt += dt;
        }
    }

    fn id_allocator() -> impl FnMut() -> PluginId {
        let mut next = 100u32;
        move || {
            let id = PluginId(next);
            next += 1;
            id
        }
    }

    #[test]
    fn default_suite_syncs_with_choices_and_suite_prefs() {
        let mut host = NativePluginHost::default();
        register_default_suite(&mut host);
        assert_eq!(host.registered().len(), BuiltinTool::ALL.len());

        let mut alloc = id_allocator();
        let mut choices = BuiltinToolChoices::default();
        host.sync_builtin_choices(choices, &mut alloc, None);

        assert!(host.is_loaded("rostudio_native_ui_editor"));
        assert!(
            host.get::<BuiltinToolNativePlugin>("rostudio_native_ui_editor")
                .expect("ui editor loaded")
                .is_active()
        );

        // Switching UI Editor to Roblox's plugin unloads the native adapter.
        choices.plugins_enabled = true;
        choices.ui_editor = ToolImpl::Roblox;
        host.sync_builtin_choices(choices, &mut alloc, None);
        assert!(!host.is_loaded("rostudio_native_ui_editor"));
        assert!(host.is_loaded("rostudio_native_toolbox"));

        // Disabling a native tool via suite prefs unloads it even when choices allow native.
        host.set_suite_enabled_pref("rostudio_native_toolbox", false);
        host.sync_builtin_choices(choices, &mut alloc, None);
        assert!(!host.is_loaded("rostudio_native_toolbox"));
    }

    #[test]
    fn custom_plugin_lifecycle_tick_and_downcast() {
        let loads = Rc::new(Cell::new(0));
        let unloads = Rc::new(Cell::new(0));
        let meta = NativePluginMeta {
            id: "rostudio_test_counter",
            display_name: "Counter",
            description: "Counts lifecycle calls",
            builtin_tool: None,
            capabilities: ToolCapabilities::empty(),
        };

        let mut host = NativePluginHost::default();
        let loads_c = Rc::clone(&loads);
        let unloads_c = Rc::clone(&unloads);
        host.register_factory(NativePluginEntry::new(meta, move || {
            Box::new(CounterPlugin {
                meta,
                loads: Rc::clone(&loads_c),
                unloads: Rc::clone(&unloads_c),
                ticks: 0,
                accum_dt: 0.0,
            })
        }));

        let mut alloc = id_allocator();
        let pid = host.load("rostudio_test_counter", &mut alloc).unwrap();
        assert_eq!(host.plugin_id("rostudio_test_counter"), Some(pid));
        // Repeated load is idempotent and returns the same PluginId.
        assert_eq!(host.load("rostudio_test_counter", &mut alloc).unwrap(), pid);
        assert_eq!(loads.get(), 1);

        host.tick_all(0.016, None);
        host.tick_all(0.016, None);
        {
            let plugin = host.get::<CounterPlugin>("rostudio_test_counter").unwrap();
            assert_eq!(plugin.ticks, 2);
            assert!((plugin.accum_dt - 0.032).abs() < 1e-9);
        }

        assert!(host.unload("rostudio_test_counter", None));
        assert!(!host.unload("rostudio_test_counter", None));
        assert_eq!(unloads.get(), 1);
    }

    #[test]
    fn prefs_round_trip_and_file_dialog_dispatch() {
        let dir = std::env::temp_dir().join(format!(
            "rostudio_native_host_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let prefs_path = dir.join("suite_prefs.json");

        let mut host = NativePluginHost::default();
        // Without a provider attached, dialog requests report Unavailable.
        let req = FileDialogRequest::PickFolder {
            title: "Select workspace".into(),
            initial_dir: None,
        };
        assert!(matches!(
            host.request_file_dialog(&req),
            FileDialogResult::Unavailable(_)
        ));

        host.attach_prefs_file(prefs_path.clone());
        host.set_suite_enabled_pref("rostudio_TagEditor", false);
        host.set_setting("rostudio_native_ui_editor", "grid_px", serde_json::json!(8));

        let mut reloaded = NativePluginHost::default();
        reloaded.attach_prefs_file(prefs_path);
        assert!(reloaded.is_suite_disabled("rostudio_TagEditor"));
        assert_eq!(
            reloaded.get_setting("rostudio_native_ui_editor", "grid_px"),
            Some(&serde_json::json!(8))
        );

        reloaded.set_file_dialog_provider(Box::new(|request: &FileDialogRequest| match request {
            FileDialogRequest::PickFolder { .. } => {
                FileDialogResult::Selected(vec![PathBuf::from("/tmp/export")])
            }
            _ => FileDialogResult::Cancelled,
        }));
        assert_eq!(
            reloaded.request_file_dialog(&req),
            FileDialogResult::Selected(vec![PathBuf::from("/tmp/export")])
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
