//! The editor: state shared by every panel, menus, toolbar, shortcuts and
//! the docked layout.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use egui::{Key, KeyboardShortcut, Modifiers, RichText};
use egui_dock::{DockArea, DockState, TabViewer};
use glam::Vec3;
use rbx_dom_weak::types::Ref;
use rbx_dom_weak::InstanceBuilder;

use rostudio_core::doc::{self, DocKind, Document};
use crate::explorer::ExplorerState;
use rostudio_core::mech;
use crate::properties::PropertiesState;
use rostudio_render::render::MeshKind;
use crate::selftest::SelfTest;
use crate::studio_ui::theme;
use crate::viewport::GizmoDrag;

pub use rostudio_core::log::{Level, LogLine, tee_log};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    None,
    Transform,
    Select,
    Move,
    Scale,
    Rotate,
}

impl Tool {
    pub fn toggle(self, requested: Self) -> Self {
        if self == requested { Self::None } else { requested }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::None => "None",
            Tool::Transform => "Transform",
            Tool::Select => "Select",
            Tool::Move => "Move",
            Tool::Scale => "Scale",
            Tool::Rotate => "Rotate",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Viewport,
    Explorer,
    Properties,
    Output,
    /// Studio's Avatar Settings (File > Avatar Settings).
    AvatarSettings,
    /// Studio's Terrain Editor (Home / View > Terrain Editor).
    TerrainEditor,
    /// Built-in dockable Animation Editor (Clip Editor & Graph Editor).
    AnimEditor,
    /// Studio's Toolbox (Home / View > Toolbox): src/toolbox.
    Toolbox,
    /// Studio's Asset Manager (Home > Assets, Window > Asset Manager): src/asset_manager.
    AssetManager,
    /// Built-in dockable AI Assistant panel (src/assistant).
    Assistant,
    /// File Sync (src/file_sync): the project attached to the place.
    FileSync,
    /// View > MicroProfiler (Ctrl+F6): the profiler window
    /// (crates/rostudio-profiler-ui), its own OS window by default.
    Profiler,
    /// A script open in the code editor.
    Script(Ref),
    /// A subplace open in the center viewport tab strip (place ID).
    Subplace(u64),
    /// A plugin's DockWidgetPluginGui (src/plugin_host/widgets_ui.rs: the
    /// slot number of its `edit_<plugin>_<id>` key).
    Plugin(u32),
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::Viewport => "Viewport",
            Tab::Explorer => "Explorer",
            Tab::Properties => "Properties",
            Tab::Output => "Output",
            Tab::AvatarSettings => "Avatar Settings",
            Tab::TerrainEditor => "Terrain Editor",
            Tab::AnimEditor => "RuANIMATOR",
            Tab::Toolbox => "Toolbox",
            Tab::AssetManager => "Asset Manager",
            Tab::Assistant => "Assistant",
            Tab::FileSync => "File Sync",
            Tab::Profiler => "MicroProfiler",
            Tab::Script(_) => "Script",
            Tab::Subplace(_) => "Place",
            Tab::Plugin(_) => "Plugin",
        }
    }
}

/// Counters the self-test reads to know each panel was actually drawn.
#[derive(Default, Debug, Clone)]
pub struct HudStats {
    pub explorer_rows: usize,
    pub property_rows: usize,
    pub output_lines: usize,
    pub viewport_drawn: bool,
    pub toolbar_buttons: usize,
    pub status_drawn: bool,
}

pub struct Harness {
    pub run: RunHarness,
    pub selftest: Option<SelfTest>,
    /// `--ui-shots DIR`: pictures of the chrome (src/ui_shots.rs).
    pub ui_shots: Option<crate::ui_shots::UiShots>,
    /// `--open-roblox ID|URL`: open that place from Roblox once the session
    /// is checked.
    pub open_roblox: Option<(u64, bool)>,
    pub team_create: Option<(u64, u64)>,
    /// `--roblox-picker TAB`: show File > Open from Roblox on that tab.
    pub roblox_picker: Option<crate::cloud_ui::PickerTab>,
    pub roblox_settings: bool,
    /// `--action NAME@S` menu actions now due (run where the egui context is).
    pub ui_due: Vec<String>,
    /// `--overlays`: with --no-ui, keep the editor's view overlays (grid,
    /// selection, gizmos, hover, view cube, readouts) in Edit state.
    pub overlays: bool,
    /// `--plugin FILE` (repeatable) / `--plugins-dir DIR`: plugins loaded
    /// once the place is open; `--no-plugins`: none at all.
    pub plugin_files: Vec<PathBuf>,
    /// --installed-plugin ASSETID:FILE (loaded as cloud_<id>).
    pub installed_plugins: Vec<(u64, PathBuf)>,
    pub plugin_dirs: Vec<PathBuf>,
    pub no_plugins: bool,
    pub plugins_started: bool,
}

use crate::game::Game;
use crate::run_harness::{RunHarness, frame_grid};
pub use crate::run_harness::{EXIT_CODE, HarnessAction, save_png};
use rostudio_render::{camera::Camera, scene::Scene};

impl Harness {
    /// Constructs an interactive session harness with automation, capture, and
    /// benchmark hooks disabled.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn interactive() -> Self {
        let run = RunHarness {
            started: rostudio_core::sim_clock::now(),
            input: Default::default(),
            no_ui: false,
            no_render: false,
            start_play: false,
            from_play: false,
            screenshot_requested: false,
            fail_on_error: false,
            run_playing: false,
            finished: false,
            shot_next: 0,
            held: 0.0,
            shot_after: None,
            log_out: None,
            screenshot: None,
            bench: None,
            profile: None,
            camera: None,
            play_started: None,
            play_game_time: None,
            last_frame: None,
            end_after: None,
            result: None,
            end_value: None,
            run_last: None,
            shots: Vec::new(),
            shot_lines: Vec::new(),
            frame_ms: Vec::new(),
            run_frames: Vec::new(),
        };
        Self {
            run,
            selftest: None,
            ui_shots: None,
            open_roblox: None,
            team_create: None,
            roblox_picker: None,
            roblox_settings: false,
            overlays: false,
            no_plugins: false,
            plugins_started: false,
            ui_due: Vec::new(),
            plugin_files: Vec::new(),
            installed_plugins: Vec::new(),
            plugin_dirs: Vec::new(),
        }
    }
}

/// Metadata tracked for each place tab in the center viewport strip while only
/// a single active place document remains resident in memory.
#[derive(Debug, Clone)]
pub struct PlaceTabEntry {
    pub place_id: u64,
    pub universe_id: Option<u64>,
    pub title: String,
    pub cache_path: PathBuf,
    pub saved_cam: Option<Camera>,
    pub is_start_place: bool,
    pub cloud_origin: Option<rostudio_account::CloudOrigin>,
    pub is_team_create: bool,
}



pub struct Editor {
    pub game: Game,
    pub tool: Tool,
    /// Model tab Collisions: handle moves / scales stop where parts would
    /// overlap (TransformHandlesImplementation._safelyTransformParts).
    pub collisions: bool,
    /// Model tab Join Surfaces: drops weld touching faces (JointPairs).
    pub join_surfaces: bool,
    /// Dragger modes: Physical (DraggerMovementMode.Physical) drags in the
    /// camera plane like Studio's IK dragger; Geometric rests on surfaces.
    pub physical_drag: bool,
    /// Snap to Parts (DraggerService.PartSnapEnabled): free drags snap the
    /// selection's edges / centre to the target face's (soft snaps).
    pub part_snap: bool,
    /// Use Bounding Boxes (DraggerService.UseBoundingBoxes): the part under
    /// the mouse is treated as its box when building the drop surface.
    pub use_bounding_boxes: bool,
    /// Align Dragged Objects (StudioService.AlignDraggedObjects): dropped
    /// selections turn to the nearest axis alignment of the target surface.
    pub align_dragged: bool,
    pub show_grid: bool,
    /// The scene alone in the 3D view, without the editor's own drawing (the
    /// ground grid, selection and hover boxes, handles, the drag box, the
    /// tool readout and axis compass): comparison captures (src/control.rs).
    pub clean_view: bool,
    pub clipboard: Option<Vec<u8>>,
    pub hover: Option<Ref>,
    pub(crate) hover_pick: crate::viewport::HoverPick,
    pub drag: Option<GizmoDrag>,
    pub marquee: Option<egui::Pos2>,
    /// The selection when the box started (Shift / Ctrl add to it).
    pub marquee_base: Vec<Ref>,
    pub(crate) marquee_centres: crate::viewport::MarqueeCentres,
    /// The Output panel's toolbar choices (src/output_panel.rs).
    pub output_view: crate::output_panel::OutputState,
    /// Dragging parts with the Select / Move tool (src/part_drag.rs).
    pub part_drag: Option<crate::part_drag::PartDrag>,
    pub explorer: ExplorerState,
    pub props: PropertiesState,
    pub(crate) panel_cache: crate::panel_cache::Panels,
    /// The character builder window (Home / Avatar → Character).
    pub chars: crate::char_builder::CharBuilder,
    /// Places stored on Roblox: File > Open from Roblox, Save to Roblox.
    pub cloud: crate::cloud_ui::CloudUi,
    pub(crate) account_destination: Option<crate::account_ui::Picker>,
    /// Scripts to open (or focus) as editor tabs at the end of the frame.
    pub open_script: Vec<Ref>,
    /// Script tabs a plugin closed (ScriptDocument:CloseAsync).
    pub close_script: Vec<Ref>,
    /// Lightweight place tabs open above the 3D viewport (zero extra scenes/renderers).
    pub open_places: Vec<PlaceTabEntry>,
    /// Place ID currently loaded in `self.game.doc` when subplace tabs are active.
    pub active_place_tab: Option<u64>,
    /// Deferred place ID to switch to (auto-saving the outgoing place first).
    pub pending_place_tab_switch: Option<u64>,
    /// Subplace tabs queued to be docked/focused in the center leaf.
    pub open_subplace_tabs: Vec<u64>,
    /// Focus `Tab::Viewport` (Start Place) at the end of the frame.
    pub focus_viewport_tab: bool,
    /// Remove all `Tab::Subplace(_)` tabs from the dock (e.g., on Close Place).
    close_all_subplace_tabs: bool,
    document_tabs_reset: bool,
    pub scripts: crate::script_editor::ScriptTabs,
    /// Studio plugins in the edit DataModel (src/plugin_host).
    pub plugins: crate::plugin_host::PluginHost,
    /// Latched built-in plugin toggle and per-tool native/Roblox choices.
    pub builtin_tools: rostudio_core::rostudio_settings::BuiltinToolChoices,
    /// Plugin toolbars / menus / shortcuts as the editor draws them
    /// (src/plugin_host/ui_ribbon.rs).
    pub plugin_bar: crate::plugin_host::ui_ribbon::PluginUi,
    /// Plugin dock widgets' panels, CoreGui over the edit viewport, and the
    /// edit-mode input plugins hear (src/plugin_host/widgets_ui.rs).
    pub plugin_ui: crate::plugin_host::widgets_ui::PluginUi,
    /// ROSTUDIO_CONTROL: the comparison-capture socket (src/control.rs).
    #[cfg(unix)]
    pub control: Option<crate::control::Control>,
    /// The built-in MCP server and its panel (src/mcp).
    pub mcp: crate::mcp::Mcp,
    /// Built-in dockable AI Assistant panel (src/assistant).
    pub assistant: crate::assistant::AssistantState,
    /// File Sync: a project folder attached to the open place (src/file_sync).
    pub file_sync: crate::file_sync::FileSync,
    /// The Terrain Editor's tools and settings.
    pub terrain_ed: crate::terrain_editor::TerrainEditor,
    /// The Toolbox panel's state (src/toolbox), kept while it is hidden.
    pub toolbox: crate::toolbox::Toolbox,
    /// The Asset Manager panel's state (src/asset_manager), kept while hidden.
    pub asset_manager: crate::asset_manager::AssetManager,
    /// Roblox Studio-style Asset ID Picker / Upload / ID Browser modal (src/asset_picker.rs).
    pub asset_picker: crate::asset_picker::AssetPicker,
    /// The MicroProfiler window while its tab is open (recording runs while
    /// it exists; dropping it stops recording).
    pub profiler: Option<rostudio_profiler_ui::ProfilerWindow>,
    /// This frame's Toolbox preview ViewportFrames (drawn with the GUI's).
    pub toolbox_vf: std::collections::HashMap<rbx_dom_weak::types::Ref, rostudio_render::render::vf::Request>,
    /// Physical key positions held (movement keys; src/keys.rs).
    /// Seconds the fly keys have been held / released (speed ramp).
    pub fly_held: f32,
    pub fly_idle: f32,
    /// Last wheel zoom: (cursor ray direction, hit distance) for the self-test.
    pub last_zoom: Option<(Vec3, Option<f32>)>,
    pub hud: HudStats,
    pub ui_rects: HashMap<&'static str, egui::Rect>,
    /// Screen positions of gizmo handles last frame (axis, sign) -> point.
    pub gizmo_points: Vec<(crate::viewport::Handle, egui::Pos2)>,
    /// Selection / hover outlines kept while nothing they depend on changes.
    pub outline_cache: std::cell::RefCell<crate::viewport::OutlineCache>,
    /// The selected parts and what the ribbon asks of them, for one
    /// document state and selection (SelectionInfo).
    pub selection_info: std::cell::RefCell<SelectionInfo>,
    /// The view selector's meshes for the current view.
    pub selector_cache: crate::viewport::SelectorCache,
    /// The hovered instance's outline parts, for (hover, journal end).
    pub hover_outline_refs: (Option<(rbx_dom_weak::types::Ref, u64, u64)>, Vec<rbx_dom_weak::types::Ref>),
    /// Android: the points of the window's bottom the soft keyboard lies
    /// over while a game TextBox is typed into (`RoStudioApp::frame`; the
    /// panels are not laid out above it then: `Editor::keyboard_pan`).
    /// 0 otherwise, and on a desktop.
    pub keyboard_cover: f32,
    /// How far the 3D view, its GUIs with it, is slid up to show the
    /// TextBox typed into above the soft keyboard (`keyboard_pan`).
    pub view_pan: f32,
    pub harness: Harness,
    pub last_frame: Instant,
    pub fps: f32,
    pub confirm_discard: Option<PendingAction>,
    /// Visible error modal for failed place/model/3D imports (title, message).
    pub import_error: Option<(String, String)>,
    /// Selection as of the last Explorer sync.
    pub last_selection: Vec<Ref>,
    /// The first frame picks the UI zoom from the screen (Android, a fresh
    /// layout: android::touch::auto_zoom).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub auto_zoom: bool,
    /// CPU time of the last frame's update + draw submission (ms).
    pub last_work_ms: f32,
    /// Editor virtual joystick configuration (persisted in layout.json).
    pub joystick_config: crate::editor_joystick::JoystickConfig,
    /// Floating left-side virtual joystick for Edit-mode camera navigation.
    pub editor_joystick: crate::editor_joystick::EditorJoystick,
    /// Right-side touch-drag camera rotation controller for Edit mode.
    pub touch_look: crate::editor_joystick::TouchLookController,
    /// Draggable on-screen virtual mouse touchpad overlay.
    pub virtual_mouse: crate::virtual_mouse::VirtualMousePad,
    /// Screen rects occupied by in-viewport floating mobile windows this frame.
    pub mobile_window_rects: Vec<egui::Rect>,
    pub mobile_drag_rects: Vec<egui::Rect>,
    /// Real-time performance metrics & HUD overlay (FPS, 1% low, CPU/GPU ms, memory).
    pub perf_overlay: crate::perf_overlay::PerfOverlay,
    /// Play Fills the Screen's Stop button is pressed (`play_stop_button`:
    /// the release over it stops the game, however long the press).
    pub stop_pressed: bool,
    /// … and its Studio button (`play_full_button`).
    pub full_pressed: bool,
    /// View > Play Fills the Screen is on, but this Play's game was put
    /// back in the dock's 3D view by the Studio button at its top right
    /// (Output, Explorer, plugins and the ribbon's Stop around it); the
    /// view's Fill the Screen button undoes it. Not saved: the next Play
    /// fills the screen again.
    pub play_full_exit: bool,
    /// Fullscreen Plugin Mode: hides Studio chrome and built-in panels so the
    /// 3D viewport, plugin CoreGui UI, and plugin dock widgets get the whole screen.
    pub plugin_mode: bool,
    /// Press memory for the floating "Exit Plugin Mode" pill button.
    pub plugin_mode_exit_pressed: bool,
    /// Screen rect of the floating "Exit Plugin Mode" pill bar (for touch blocking).
    pub plugin_mode_exit_rect: Option<egui::Rect>,
    /// Optional per-session override for showing/hiding RuANIMATOR inside Fullscreen Plugin Mode.
    pub plugin_mode_ruanim_open: Option<bool>,
    /// Screen rect of the RuANIMATOR bottom panel while in Fullscreen Plugin Mode.
    pub plugin_mode_ruanim_rect: Option<egui::Rect>,
    /// The open project folder (files are the truth; src/project_sync.rs).
    pub project: Option<crate::project_sync::ProjectState>,
    /// A folder with several project files: (folder, the files) to choose from.
    pub project_choice: Option<(PathBuf, Vec<PathBuf>)>,
    /// File > Save as Project Folder… / Project Settings… (src/project_ui.rs).
    pub project_export: Option<crate::project_ui::ExportDialog>,
    pub project_settings: Option<crate::project_ui::SettingsDialog>,
    /// Studio plugins: the local / installed store, Manage Plugins, and the
    /// runtime they're handed to (src/plugin_store).
    pub plugin_store: crate::plugin_store::manager::PluginManager,
    /// Open / save file dialogs, run off the UI thread (src/file_dialog.rs).
    pub dialogs: crate::file_dialog::Dialogs,
    /// Studio's chrome: ribbon tab, run type, panel toggles, popups (src/studio_ui.rs).
    pub ui: crate::studio_ui::UiState,
    /// View > Screenshot waiting for the frame.
    pub pending_user_shot: Option<PathBuf>,
    /// The Start Page (src/start_page.rs): shown when nothing is open.
    pub start: crate::start_page::StartPage,
    /// Requests switching to the main viewport tab.
    pub switch_to_viewport: bool,
    /// File > Beta Features window.
    pub beta_features_open: bool,
    pub beta_features_changed: bool,
    /// File > Open Configs in-app viewer (Android, or Desktop fallback).
    pub configs_window_open: bool,
    /// Per-place background auto-save and crash-recovery prompt state.
    pub autosave: crate::autosave::AutoSaveState,
    pub import_3d_settings: crate::import_studio::Import3DSettings,
    pub local_load: LocalLoadState,
}

/// In-flight background task loading a local place file off the UI thread.
pub struct ActiveLocalLoad {
    pub gen: u64,
    pub label: String,
    pub path: PathBuf,
    pub started: Instant,
    pub harness: bool,
    pub rx: std::sync::mpsc::Receiver<Result<(Document, usize, u64), String>>,
}

/// Generation-guarded state for background local place loads.
#[derive(Default)]
pub struct LocalLoadState {
    pub active: Option<ActiveLocalLoad>,
    pub next_gen: u64,
}

impl LocalLoadState {
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn cancel(&mut self) {
        self.active = None;
        self.next_gen = self.next_gen.wrapping_add(1);
    }
}

#[derive(Debug, Clone)]
pub enum PendingAction {
    New,
    Open(Option<PathBuf>),
    OpenFolder,
    /// A place from Roblox: place id, a version (else the latest), and
    /// whether to take a local copy of a Team Create place.
    OpenCloud(u64, Option<u64>, bool),
    /// File > Close Place: back to the Start Page.
    Close,
    Quit,
    /// File > Restart rostudio: a fresh process on the same place.
    Restart,
}

pub struct RoStudioApp {
    watchdog: crate::frame_watchdog::Watchdog,
    updater: crate::update::Updater,
    changelog_screen: crate::changelog_screen::ChangelogScreen,
    crash_dialog: crate::crash_dialog::CrashDialogState,
    pub(crate) last_ui_frame: Option<Instant>,
    last_plugin_tick: Instant,
    plugins_ticked_between_frames: bool,
    last_plugin_input: Option<Instant>,
    any_plugin_widget_open: bool,
    plugin_widget_hovered_or_focused: bool,
    /// The window's egui context, for the ticks run between frames.
    egui_ctx: Option<egui::Context>,
    last_hidden_tick: Instant,
    pub dock: DockState<Tab>,
    pub ed: Editor,
    /// Keeps the dock, window and view settings (src/layout_store.rs).
    layout: Option<crate::layout_store::Saver>,
    /// Panels popped out into their own windows, and where each panel was
    /// last docked (src/panels.rs).
    pub panels: crate::panels::Panels,
    /// Touch-friendly in-viewport draggable/resizable/collapsible floating windows.
    pub mobile_windows: crate::mobile_windows::MobileWindowManager,
    /// Roblox Studio-style pre-launch bootstrapper (update + first-launch asset setup).
    #[cfg(target_os = "android")]
    bootstrapper: crate::android::bootstrapper::Bootstrapper,
    /// Room for the soft keyboard (src/android/keyboard.rs).
    #[cfg(target_os = "android")]
    keyboard: crate::android::keyboard::Keyboard,
    /// The text fields' long-press menu (src/android/text_menu.rs).
    #[cfg(target_os = "android")]
    text_menu: crate::android::text_menu::TextMenu,
    /// Cut / Copy / Paste / Select all above the soft keyboard
    /// (src/android/text_bar.rs).
    #[cfg(target_os = "android")]
    text_bar: crate::android::text_bar::TextBar,
    /// Cached Android window insets (`[left, top, right, bottom]` in logical
    /// egui points), last poll timestamp, and last viewport size.
    #[cfg(target_os = "android")]
    android_insets: ([f32; 4], Option<Instant>, egui::Vec2),
    /// Last applied Android display cutout mode ("safe_pad" | "avoid" | "fullscreen_ignore").
    #[cfg(target_os = "android")]
    last_cutout_mode: &'static str,
    #[cfg(target_os = "android")]
    ribbon_focused_id: Option<egui::Id>,
    #[cfg(target_os = "android")]
    last_memory_doing: (u64, bool, String),
    /// Last applied theme generation from `theme::generation()` for live switching.
    last_theme_gen: u64,
    /// The display's refresh rate in Hz (0 unknown): the frame budget the
    /// CPU governor is told (src/android/perf_hint.rs).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    refresh_hz: f32,
    /// eframe's CPU time of the frame before (`eframe::Frame::info`, the
    /// wait for the display left out), kept by `ui` for `frame`: the
    /// governor's hint. None offscreen (src/offscreen.rs) and before the
    /// first frame.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    cpu_usage: Option<f32>,
    /// Animated Obsidian splash/loading screen fade-out state.
    splash: crate::obsidian_chrome::SplashAnimState,
    /// Whether the left telemetry text in the bottom status bar is collapsed.
    status_info_collapsed: bool,
    /// Last applied Android portrait orientation state (unified across Script Editor & Assistant).
    last_applied_portrait: Option<bool>,
}

/// Studio's starting layout, from the placement table (src/panels.rs):
/// Explorer right, Properties under it, Output under the 3D view.
pub fn default_dock() -> DockState<Tab> {
    default_dock_for(rostudio_core::rostudio_settings::BuiltinToolChoices::default())
}

pub fn default_dock_for(choices: rostudio_core::rostudio_settings::BuiltinToolChoices) -> DockState<Tab> {
    let mut dock = DockState::new(vec![Tab::Viewport]);
    let none = HashMap::new();
    crate::panels::place(&mut dock, Tab::Explorer, &none);
    if choices.use_native(rostudio_core::rostudio_settings::BuiltinTool::Toolbox) {
        crate::panels::place(&mut dock, Tab::Toolbox, &none);
    }
    for t in [Tab::Properties, Tab::Output] {
        crate::panels::place(&mut dock, t, &none);
    }
    if let Some(at) = dock.find_tab(&Tab::Explorer) {
        let _ = dock.set_active_tab(at);
    }
    dock
}

fn native_tab_enabled(tab: Tab, choices: rostudio_core::rostudio_settings::BuiltinToolChoices) -> bool {
    use rostudio_core::rostudio_settings::BuiltinTool;
    match tab {
        Tab::Toolbox => choices.use_native(BuiltinTool::Toolbox),
        Tab::TerrainEditor => choices.use_native(BuiltinTool::TerrainEditor),
        _ => true,
    }
}

fn strip_disabled_native_tabs(
    dock: &mut DockState<Tab>,
    panels: &mut crate::panels::Panels,
    choices: rostudio_core::rostudio_settings::BuiltinToolChoices,
) {
    for tab in [Tab::Toolbox, Tab::TerrainEditor] {
        if !native_tab_enabled(tab, choices) {
            panels.take(dock, &tab);
        }
    }
}

impl RoStudioApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        open: Option<PathBuf>,
        harness: Harness,
        demo: bool,
    ) -> Self {
        // (whether the cursor can truly lock: mouse_lock::platform_locks)
        use eframe::egui_wgpu::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
        let wayland = cc.window_handle().ok().map(|h| matches!(h.as_raw(), RawWindowHandle::Wayland(_)));
        let mut app = Self::new_in(&cc.egui_ctx, cc.wgpu_render_state.clone(), wayland, open, harness, demo);
        app.ed.plugins.set_repaint_context(cc.egui_ctx.clone());
        rostudio_core::load_trace::mark("app created");
        app
    }

    /// The app on an egui context and (optional) wgpu device of its own:
    /// eframe's window (`new`) or the offscreen runner (src/offscreen.rs,
    /// `--headless`, no window; `--no-render`, no GPU).
    pub fn new_in(
        egui_ctx: &egui::Context,
        render_state: Option<egui_wgpu::RenderState>,
        wayland: Option<bool>,
        open: Option<PathBuf>,
        harness: Harness,
        demo: bool,
    ) -> Self {
        crate::studio_hooks::install();
        rostudio_engine::ti::install(egui_ctx);
        theme::init_from_settings();
        theme::apply_to_egui(egui_ctx);
        crate::part_icons_cdn::prefetch_online_icons_async(rostudio_core::assets::cache_dir());
        rostudio_engine::mouse_lock::note_window(wayland);
        let builtin_tools = rostudio_core::rostudio_settings::BuiltinToolChoices::from_settings();
        let initial_tool = if builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::Draggers) {
            Tool::None
        } else {
            Tool::Select
        };
        let mut ed = Editor {
            game: Game::new(render_state),
            dialogs: crate::file_dialog::Dialogs::new(egui_ctx.clone()),
            tool: initial_tool,
            collisions: mech::COLLISIONS_ON_BY_DEFAULT,
            join_surfaces: mech::JOIN_SURFACES_ON_BY_DEFAULT,
            physical_drag: mech::PHYSICAL_DRAG_BY_DEFAULT,
            part_snap: mech::PART_SNAP_ON_BY_DEFAULT,
            use_bounding_boxes: mech::USE_BOUNDING_BOXES_BY_DEFAULT,
            align_dragged: mech::ALIGN_DRAGGED_BY_DEFAULT,
            show_grid: true,
            clean_view: false,
            clipboard: None,
            hover: None,
            hover_pick: Default::default(),
            drag: None,
            marquee: None,
            marquee_base: Vec::new(),
            marquee_centres: Default::default(),
            output_view: Default::default(),
            part_drag: None,
            explorer: ExplorerState::default(),
            props: PropertiesState::default(),
            panel_cache: Default::default(),
            chars: Default::default(),
            cloud: crate::cloud_ui::CloudUi::new(),
            account_destination: None,
            open_script: Vec::new(),
            close_script: Vec::new(),
            open_places: Vec::new(),
            active_place_tab: None,
            pending_place_tab_switch: None,
            open_subplace_tabs: Vec::new(),
            focus_viewport_tab: false,
            close_all_subplace_tabs: false,
            document_tabs_reset: false,
            scripts: Default::default(),
            plugins: Default::default(),
            builtin_tools,
            plugin_ui: Default::default(),
            plugin_bar: Default::default(),
            #[cfg(unix)]
            control: None,
            mcp: Default::default(),
            assistant: crate::assistant::AssistantState::default(),
            file_sync: Default::default(),
            terrain_ed: Default::default(),
            toolbox: Default::default(),
            asset_manager: Default::default(),
            asset_picker: crate::asset_picker::AssetPicker::new(),
            profiler: None,
            toolbox_vf: Default::default(),
            fly_held: 0.0,
            fly_idle: 0.0,
            last_zoom: None,
            hud: HudStats::default(),
            ui_rects: HashMap::new(),
            gizmo_points: Vec::new(),
            outline_cache: Default::default(),
            hover_outline_refs: (None, Vec::new()),
            selector_cache: Default::default(),
            selection_info: Default::default(),
            keyboard_cover: 0.0,
            view_pan: 0.0,
            harness,
            last_frame: Instant::now(),
            fps: 0.0,
            confirm_discard: None,
            import_error: None,
            last_selection: Vec::new(),
            auto_zoom: false,
            last_work_ms: 0.0,
            joystick_config: crate::editor_joystick::JoystickConfig::default(),
            editor_joystick: crate::editor_joystick::EditorJoystick::new(),
            touch_look: crate::editor_joystick::TouchLookController::new(),
            virtual_mouse: crate::virtual_mouse::VirtualMousePad::new(),
            mobile_window_rects: Vec::new(),
            mobile_drag_rects: Vec::new(),
            perf_overlay: crate::perf_overlay::PerfOverlay::default(),
            stop_pressed: false,
            full_pressed: false,
            play_full_exit: false,
            plugin_mode: false,
            plugin_mode_exit_pressed: false,
            plugin_mode_exit_rect: None,
            plugin_mode_ruanim_open: None,
            plugin_mode_ruanim_rect: None,
            project: None,
            project_choice: None,
            project_export: None,
            project_settings: None,
            plugin_store: crate::plugin_store::manager::PluginManager::new(
                crate::plugin_store::Store::open(crate::plugin_store::default_root(), crate::plugin_store::default_plugins_dir(), crate::plugin_store::current_user_id()),
                Box::new(crate::plugin_store::runtime::HostBridge::default()),
            ),
            ui: crate::studio_ui::UiState::default(),
            pending_user_shot: None,
            start: Default::default(),
            switch_to_viewport: false,
            beta_features_open: false,
            beta_features_changed: false,
            configs_window_open: false,
            autosave: crate::autosave::AutoSaveState::new(),
            import_3d_settings: crate::import_studio::Import3DSettings::default(),
            local_load: LocalLoadState::default(),
        };
        ed.info(format!(
            "rostudio {} ready. Reflection database has {} classes.",
            env!("CARGO_PKG_VERSION"),
            doc::db().classes.len()
        ));
        for line in rostudio_core::crash::unseen_reports() {
            // (and in logcat, where a device run is read)
            #[cfg(target_os = "android")]
            log::error!("{line}");
            ed.error(line);
        }
        // A place the activity was started for but left alone (the last
        // start ended while opening it: android/storage.rs).
        #[cfg(target_os = "android")]
        for line in crate::android::storage::take_notices() {
            ed.error(line);
        }
        if ed.game.renderer.is_none() && !ed.harness.run.no_render {
            ed.error("No wgpu renderer available; the 3D viewport is disabled.");
        }
        let open_none = open.is_none();
        if let Some(path) = open {
            ed.open_path(path);
        } else if demo {
            ed.build_demo();
        }
        if !ed.harness.run.no_ui {
            ed.explorer.expand_defaults(&ed.game.doc);
        }
        // No UI: the scene alone (the comparison captures' clean view)
        // unless --overlays keeps the editor's overlays.
        if ed.harness.run.no_ui && !ed.harness.overlays {
            ed.clean_view = true;
        }
        if ed.harness.selftest.is_some() {
            // Deterministic play-session timing for the scripted test.
            ed.game.fixed_dt = Some(1.0 / 60.0);
        }
        // ROSTUDIO_FIXED_DT=HZ (tests only): Play steps 1/HZ s a frame however
        // long frames take (with ROSTUDIO_GAME_CLOCK, probes timed by os.clock
        // see an unloaded machine).
        if let Some(hz) = std::env::var("ROSTUDIO_FIXED_DT").ok().and_then(|v| v.parse::<f32>().ok()).filter(|h| *h > 0.0) {
            ed.game.fixed_dt = Some(1.0 / hz);
        }
        // --fixed-dt (crates/rostudio-core/src/sim_clock.rs): the same fixed step, every clock on it.
        if let Some(dt) = rostudio_core::sim_clock::dt() {
            ed.game.fixed_dt = Some(dt);
        }
        if ((ed.harness.selftest.is_none() && ed.harness.run.bench.is_none())
            || std::env::var_os("ROSTUDIO_SESSION").is_some())
            && std::env::var_os("ROSTUDIO_NO_SESSION").is_none()
        {
            // The session (login keyring) is checked in the background, for
            // real playthroughs too (--screenshot): asset downloads and the
            // avatar. LoadAsset at Play start waits for the check. The
            // self-test and --bench opt in with ROSTUDIO_SESSION=1;
            // ROSTUDIO_NO_SESSION=1 keeps any run signed out.
            ed.game.account.restore();
        }
        if let Some((u, p)) = ed.harness.team_create { ed.open_team_create(u, p); }
        ed.cloud.open_when_ready = ed.harness.open_roblox.map(|(p, copy)| (p, None, copy));
        ed.cloud.picker_when_ready = ed.harness.roblox_picker;
        ed.cloud.settings_open = ed.harness.roblox_settings;
        #[cfg(unix)]
        if let Ok(path) = std::env::var("ROSTUDIO_CONTROL") {
            match crate::control::Control::listen(&path) {
                Ok(c) => {
                    ed.control = Some(c);
                    ed.clean_view = true;
                }
                Err(e) => eprintln!("[control] can't listen on {path}: {e}"),
            }
        }
        if let Some([x, y, z, yaw, pitch]) = ed.harness.run.camera {
            ed.game.cam.pos = Vec3::new(x, y, z);
            ed.game.cam.yaw = yaw.to_radians();
            ed.game.cam.pitch = pitch.to_radians();
            ed.game.cam.focus = ed.game.cam.pos + ed.game.cam.forward() * 50.0;
        } else if ed.harness.run.bench.as_ref().is_some_and(|b| !b.play) {
            // Worst case for drawing: the whole place in view.
            ed.frame_all();
        }
        // Nothing to open: the Start Page, as Studio starts. Test and harness
        // runs (and ROSTUDIO_NO_START_PAGE=1) go straight to the editor.
        let plain = ed.harness.plain();
        // ROSTUDIO_START_PAGE=1 forces it (screenshots of the page itself).
        let forced = std::env::var_os("ROSTUDIO_START_PAGE").is_some();
        if !ed.harness.run.no_ui && (forced || (open_none && !demo && plain && std::env::var_os("ROSTUDIO_NO_START_PAGE").is_none())) {
            ed.show_start_page();
            let page = std::env::var("ROSTUDIO_START_PAGE").unwrap_or_default();
            ed.start.open_page(&page);
        }
        // The last session's layout and view settings (plain runs only).
        ed.init_native_plugin_suite();
        let mut dock = default_dock_for(ed.builtin_tools);
        let mut layout = None;
        let mut panels = crate::panels::Panels::default();
        let mut mobile_windows = crate::mobile_windows::MobileWindowManager::new().with_touch_mode(
            cfg!(target_os = "android") || rostudio_core::rostudio_settings::mobile_floating_windows(),
        );
        if !ed.harness.run.no_ui && crate::layout_store::enabled(&ed.harness) {
            let saved = crate::layout_store::load();
            if let Some(l) = &saved {
                l.apply(&mut ed);
                if let Some(d) = l.dock() {
                    dock = d;
                }
                panels = l.panels(&dock);
                if !l.floating_windows.is_empty() {
                    mobile_windows = crate::mobile_windows::MobileWindowManager::from_saved(&l.floating_windows);
                    mobile_windows.set_touch_mode(
                        cfg!(target_os = "android") || rostudio_core::rostudio_settings::mobile_floating_windows(),
                    );
                }
            }
            layout = Some(crate::layout_store::Saver::new(saved.as_ref()));
            // (plugin widgets' restore state beside layout.json)
            crate::plugin_host::widgets_ui::set_persist_dir(Some(rostudio_core::paths::config().join("rostudio")));
        }
        strip_disabled_native_tabs(&mut dock, &mut panels, ed.builtin_tools);
        if let Some(rs) = ed.game.render_state.as_ref() {
            let adapter_info = rs.adapter.get_info();
            ed.perf_overlay.set_gpu_info_from_wgpu(&adapter_info);
            crate::crash::set_gpu_info(format!(
                "{} ({:?}, {}, {})",
                adapter_info.name, adapter_info.backend, adapter_info.driver, adapter_info.driver_info
            ));
        }
        // (a GPU validation error is a logcat line, not the end of the
        // process: src/android/mod.rs install_gpu_error_handler. Set after
        // Game::new, so it replaces gpu_health::watch's handlers — the
        // Output warning and the lost-device panic a desktop gets.)
        #[cfg(target_os = "android")]
        if let Some(rs) = ed.game.render_state.as_ref() {
            crate::android::install_gpu_error_handler(&rs.device);
        }
        // Comparison captures (src/control.rs) want the 3D view as big as the
        // other program's: the view alone, no Explorer / Properties / Output.
        #[cfg(unix)]
        if ed.control.is_some() && layout.is_none() {
            dock = DockState::new(vec![Tab::Viewport]);
        }
        // (--no-ui never shows the dock.)
        if ed.harness.run.no_ui {
            dock = DockState::new(vec![Tab::Viewport]);
        }
        let initial_splash = if ed.harness.run.screenshot.is_some()
            || ed.harness.selftest.is_some()
            || ed.harness.run.bench.is_some()
            || ed.harness.ui_shots.is_some()
            || ed.harness.run.no_ui
        {
            crate::obsidian_chrome::SplashAnimState::hidden()
        } else {
            crate::obsidian_chrome::SplashAnimState::new()
        };
        // `--play` starts once the 3D view has its size (Camera.ViewportSize).
        RoStudioApp {
            watchdog: crate::frame_watchdog::Watchdog::new(egui_ctx.clone()),
            updater: crate::update::Updater::start(),
            changelog_screen: {
                let current_ver = env!("CARGO_PKG_VERSION");
                let last_seen = rostudio_core::rostudio_settings::last_seen_version();
                let has_prior = crate::changelog_screen::has_existing_user_data();
                if !crate::changelog_screen::should_show_post_update_changelog(
                    last_seen.as_deref(),
                    current_ver,
                    has_prior,
                ) {
                    if last_seen.is_none() {
                        rostudio_core::rostudio_settings::set_last_seen_version(current_ver);
                    }
                    crate::changelog_screen::ChangelogScreen::hidden()
                } else {
                    crate::changelog_screen::ChangelogScreen::start(
                        last_seen.as_deref(),
                        current_ver,
                        has_prior,
                    )
                }
            },
            crash_dialog: crate::crash_dialog::CrashDialogState::from_pending_crash(),
            last_ui_frame: None,
            last_plugin_tick: Instant::now(),
            plugins_ticked_between_frames: false,
            last_plugin_input: None,
            any_plugin_widget_open: false,
            plugin_widget_hovered_or_focused: false,
            egui_ctx: None,
            last_hidden_tick: Instant::now(),
            dock,
            ed,
            layout,
            panels,
            mobile_windows,
            #[cfg(target_os = "android")]
            bootstrapper: crate::android::bootstrapper::Bootstrapper::new(),
            #[cfg(target_os = "android")]
            keyboard: Default::default(),
            #[cfg(target_os = "android")]
            text_menu: Default::default(),
            #[cfg(target_os = "android")]
            text_bar: Default::default(),
            #[cfg(target_os = "android")]
            android_insets: ([0.0; 4], None, egui::Vec2::ZERO),
            #[cfg(target_os = "android")]
            last_cutout_mode: "",
            #[cfg(target_os = "android")]
            ribbon_focused_id: None,
            #[cfg(target_os = "android")]
            last_memory_doing: (0, false, String::new()),
            last_theme_gen: theme::generation(),
            refresh_hz: display_refresh_hz(),
            cpu_usage: None,
            splash: initial_splash,
            status_info_collapsed: false,
            last_applied_portrait: None,
        }
    }
}

#[cfg(target_os = "android")]
impl RoStudioApp {
    /// Periodically refreshes Android system bar and cutout insets from JNI
    /// and forwards logical point values to the engine GUI safe-area state.
    fn poll_android_insets(&mut self, ctx: &egui::Context) {
        const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
        let viewport_size = ctx.viewport_rect().size();
        let resized = self.android_insets.2 != viewport_size;
        let expired = self.android_insets.1.map_or(true, |prev| prev.elapsed() >= POLL_INTERVAL);
        if !resized && !expired {
            return;
        }
        self.android_insets.1 = Some(Instant::now());
        self.android_insets.2 = viewport_size;
        if let Ok(raw) = crate::android::jni::window_insets() {
            let scale = ctx.pixels_per_point().max(0.5);
            let logical = [
                raw.left.max(0) as f32 / scale,
                raw.top.max(0) as f32 / scale,
                raw.right.max(0) as f32 / scale,
                raw.bottom.max(0) as f32 / scale,
            ];
            self.android_insets.0 = logical;
            rostudio_engine::runtime::domains::gui_input::set_device_safe_insets(
                logical[0],
                logical[1],
                logical[2],
                logical[3],
            );
        }
    }
}

/// Queries the active display refresh rate in Hz (returns `0.0` when unavailable).
fn display_refresh_hz() -> f32 {
    #[cfg(target_os = "android")]
    {
        match crate::android::jni::display_refresh_rate() {
            Ok(rate) if rate > 1.0 => {
                log::info!("display refresh rate: {rate:.0} Hz");
                rate
            }
            Ok(_) => 0.0,
            Err(err) => {
                log::info!("could not query display refresh rate: {err}");
                0.0
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        0.0
    }
}

// ------------------------------------------------------------------ logging

impl Editor {
    pub fn push_log(&mut self, level: Level, text: impl Into<String>) {
        let text = text.into();
        match level {
            Level::Info => log::info!(target: "rostudio::editor", "{text}"),
            Level::Warn => log::warn!(target: "rostudio::editor", "{text}"),
            Level::Error => log::error!(target: "rostudio::editor", "{text}"),
        }
        self.game.push_log(level, text);
        self.flush_output_changes();
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.push_log(Level::Info, text);
    }

    pub(crate) fn flush_output_changes(&mut self) {
        if std::mem::take(&mut self.game.log_cleared) {
            self.output_view.log_cleared();
        }
        let drained = std::mem::take(&mut self.game.log_drained);
        if drained != 0 {
            self.output_view.log_drained(drained);
        }
    }

    /// The plugin store's frame: startup loads, folder watching, Roblox jobs;
    /// its lines go to Output.
    pub fn plugins_tick(&mut self) {
        let client = self.game.account.shared_client();
        let host_on = self.plugins.enabled();
        if let Some(b) = self.plugin_store.runtime.bridge() {
            b.host_enabled = host_on;
        }
        let can_execute_plugins = !self.on_start_page() && !self.place_loading();
        self.plugin_store.tick(client, self.game.frame_no, can_execute_plugins);
        // The store's loads / unloads / reloads, applied to the host.
        let cmds = self.plugin_store.runtime.bridge().map(|b| std::mem::take(&mut b.cmds)).unwrap_or_default();
        for cmd in cmds {
            use crate::plugin_store::runtime::{host_source, RtCmd};
            match cmd {
                RtCmd::Load(src) | RtCmd::Reload(src) => {
                    let known = self.plugin_store.runtime.bridge().and_then(|b| b.ids.get(&src.id).copied());
                    let host_path = |h: &crate::plugin_host::PluginHost, pid| {
                        h.loaded().into_iter().find(|i| i.id == pid).and_then(|i| i.source.path().map(|p| p.to_path_buf()))
                    };
                    let r = match known {
                        // Same file (an edit): the host reads it again. (A
                        // subfolder .lua is an in-memory tree: no path, so
                        // it is loaded anew below.)
                        Some(pid) if host_path(&self.plugins, pid).as_deref() == Some(src.path.as_path()) => {
                            self.plugins.reload(pid);
                            Ok(pid)
                        }
                        // Another file (an update) or an in-memory tree: unload, load anew.
                        Some(pid) => {
                            self.plugins.unload(pid);
                            host_source(&src).and_then(|h| self.plugins.load(h))
                        }
                        None => host_source(&src).and_then(|h| self.plugins.load(h)),
                    };
                    let Some(b) = self.plugin_store.runtime.bridge() else { continue; };
                    match r {
                        Ok(pid) => {
                            b.ids.insert(src.id.clone(), pid);
                        }
                        Err(e) => {
                            b.ids.remove(&src.id);
                            b.loaded.retain(|l| *l != src.id);
                            self.plugin_store.record_host_load_error(&src.name, e.clone());
                            self.push_log(Level::Error, format!("Plugin {} failed to load: {e}", src.id));
                        }
                    }
                }
                RtCmd::Unload(id) => {
                    if let Some(pid) = self.plugin_store.runtime.bridge().and_then(|b| b.ids.remove(&id)) {
                        self.plugins.unload(pid);
                    }
                }
            }
        }
        for l in std::mem::take(&mut self.plugin_store.lines) {
            let level = match l.level {
                crate::plugin_store::watcher::Level::Info => Level::Info,
                crate::plugin_store::watcher::Level::Warn => Level::Warn,
                crate::plugin_store::watcher::Level::Error => Level::Error,
            };
            self.push_log(level, l.text);
        }
    }

    /// Renders Manage Plugins, native builtin-suite controls, permission prompts, and Publish as Plugin.
    pub fn plugins_ui(&mut self, ctx: &egui::Context) {
        let client = self.game.account.shared_client();
        let (suite_root, suite_entries) = if self.plugin_store.ui.open {
            (
                crate::plugin_host::source::rostudio_suite_plugins_dir(),
                self.suite_items(),
            )
        } else {
            (None, Vec::new())
        };
        let pending_suite_actions = crate::plugin_store::ui::show(
            ctx,
            &mut self.plugin_store,
            client,
            suite_root.as_deref(),
            &suite_entries,
        );
        if !pending_suite_actions.is_empty() {
            self.apply_suite_actions(pending_suite_actions);
        }
        if std::mem::take(&mut self.plugin_store.ui.request_import_file) {
            self.open_local_plugin_file_picker();
        }
        self.plugin_popups(ctx);
        self.customize_shortcuts_window(ctx);
        self.plugin_shortcut_keys(ctx);
        crate::plugin_host::prompts::ui(ctx, &self.game.doc);
        let show_loading = !self.on_start_page()
            && !self.place_loading()
            && !self.harness.run.no_ui
            && self.harness.run.screenshot.is_none()
            && self.harness.selftest.is_none();
        if show_loading {
            crate::plugin_store::ui::show_loading_dialog(ctx, &mut self.plugin_store);
        }
    }
    pub fn warn(&mut self, t: impl Into<String>) {
        self.push_log(Level::Warn, t)
    }
    pub fn error(&mut self, t: impl Into<String>) {
        self.push_log(Level::Error, t)
    }
}

// ------------------------------------------------------------------ actions

impl Editor {
    /// Returns true when a runtime or plugin TextBox currently holds text focus
    /// so the Android soft keyboard can be displayed.
    #[cfg(target_os = "android")]
    pub fn textbox_focused(&self) -> bool {
        if self.plugin_ui.has_text_focus() {
            return true;
        }
        let in_play = self.game.play.is_some();
        in_play && (self.game.gui.focus.is_some() || rostudio_engine::gui::share().focus.is_some())
    }

    pub fn set_document(&mut self, doc: Document) {
        self.reset_cloud_save_dialogs();
        self.unlock_camera();
        self.ui.anim.clear_transient_caches();

        self.autosave.pending_recovery = None;
        // Another document closes the open project (open_project sets it again).
        self.project = None;
        crate::project_config::set_active(None);
        self.document_tabs_reset = true;
        self.ui.insert_popup = None;
        self.last_selection.clear();
        self.marquee_base.clear();
        self.ui.dock_moves.clear();
        self.ui.panel_requests.retain(|(tab, _)| !matches!(tab, Tab::Script(_)));
        self.ui.minimized_tabs.retain(|tab| !matches!(tab, Tab::Script(_)));
        self.ui.minimize_requests.retain(|tab| !matches!(tab, Tab::Script(_)));
        self.ui.restore_requests.retain(|tab| !matches!(tab, Tab::Script(_)));
        self.ui.expand_toggle_requests.retain(|tab| !matches!(tab, Tab::Script(_)));
        self.ui.anim = Default::default();
        self.game.reset_place_resources();
        self.toolbox.thumbs.clear_mem();
        self.plugin_ui.clear_textures();
        self.plugin_bar.clear_textures();
        self.game.doc = doc;
        rostudio_engine::bytecode_cache::prewarm(
            rostudio_engine::bytecode_cache::collect_script_sources(&self.game.doc),
        );
        self.game.edit_audio.reset();
        self.game.gui.on_document_changed();
        self.game.scene = Scene::default();
        self.drag = None;
        self.hover = None;
        self.open_script.clear();
        self.scripts = Default::default();
        self.explorer = ExplorerState::default();
        self.explorer.expand_defaults(&self.game.doc);
        if !self.game.use_saved_camera() {
            self.frame_all();
        }
        // Rebind plugins and native builtin suite to the newly opened place.
        self.plugin_store.on_place_opened();
        self.reconcile_builtin_suite_on_open();
    }


    /// Synchronizes active built-in tool selections and plugin host registrations
    /// whenever a new place document becomes active.
    fn reconcile_builtin_suite_on_open(&mut self) {
        use rostudio_core::rostudio_settings::{BuiltinTool, BuiltinToolChoices};
        let cfg = BuiltinToolChoices::from_settings();
        self.builtin_tools = cfg;

        let using_rbx_draggers = cfg.use_roblox(BuiltinTool::Draggers);
        match self.tool {
            Tool::Select | Tool::Move | Tool::Scale | Tool::Rotate if using_rbx_draggers => {
                self.tool = Tool::None;
            }
            Tool::None if !using_rbx_draggers => {
                self.tool = Tool::Select;
            }
            _ => {}
        }

        if !cfg.use_native(BuiltinTool::RigBuilder) {
            self.chars.open = false;
        }
        if !cfg.use_native(BuiltinTool::TerrainEditor) {
            self.terrain_ed.tool = None;
        }

        let host_ready = self.harness.plugins_started
            && !self.harness.no_plugins
            && !self.plugin_store.safe_mode;
        if host_ready {
            self.plugins.replace_builtins(cfg);
            self.sync_native_builtins();
            if cfg.use_roblox(BuiltinTool::ViewSelector) {
                self.plugins.wake_plugin_by_name("ViewSelector");
            }
        }
    }

    pub fn open_path(&mut self, path: PathBuf) {
        // (the start counts as settled 20 s after this: android/storage.rs)
        #[cfg(target_os = "android")]
        crate::android::storage::opening(&path);
        // File > Recent remembers what a person opens (not test runs).
        let harness = self.harness.run.screenshot.is_some()
            || self.harness.selftest.is_some()
            || self.harness.run.bench.is_some()
            || self.harness.ui_shots.is_some();
        if !harness && path.exists() {
            crate::studio_ui::remember_recent(&mut self.ui, &path);
        }
        // A copy downloaded from Roblox (places/<id>/origin.json beside it):
        // assets are asked for in that place's context, as when opened from
        // Roblox. ROSTUDIO_PLACE_CONTEXT (harness) wins.
        if path.is_dir() {
            return self.open_folder(path, false);
        }
        if crate::project::name_of(&path).ends_with(".project.json") {
            return self.open_project(&path);
        }
        let sync_mode = harness || self.harness.run.no_ui;
        if sync_mode {
            if std::env::var_os("ROSTUDIO_PLACE_CONTEXT").is_none() {
                let origin = path.parent().map(|d| d.join("origin.json"));
                let place = origin
                    .and_then(|o| std::fs::read_to_string(o).ok())
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                    .and_then(|v| v.get("place_id")?.as_u64())
                    .unwrap_or(0);
                rostudio_account::session::set_place_context(place);
            }
            match Document::open(&path) {
                Ok(d) => {
                    let n = d.dom.descendants().count();
                    rostudio_core::load_trace::mark("document built");
                    self.set_document(d);
                    if !harness {
                        self.autosave.check_local_recovery(&path);
                    }
                    rostudio_core::load_trace::mark(&format!("opened ({n} instances)"));
                    self.info(format!("Opened {} ({n} instances)", path.display()));
                }
                Err(e) => self.show_import_error("Could Not Open File", format!("Could not open {}: {e}", path.display())),
            }
            return;
        }
        self.local_load.next_gen = self.local_load.next_gen.wrapping_add(1);
        let gen = self.local_load.next_gen;
        let label = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Place")
            .to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker_path = path.clone();
        let read_origin = std::env::var_os("ROSTUDIO_PLACE_CONTEXT").is_none();
        let _ = std::thread::Builder::new()
            .name("local-place-open".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let place = if read_origin {
                    worker_path
                        .parent()
                        .map(|d| d.join("origin.json"))
                        .and_then(|o| std::fs::read_to_string(o).ok())
                        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                        .and_then(|v| v.get("place_id")?.as_u64())
                        .unwrap_or(0)
                } else {
                    0
                };
                let res = Document::open(&worker_path).map(|d| {
                    let n = d.dom.descendants().count();
                    (d, n, place)
                });
                let _ = tx.send(res);
            });
        self.local_load.active = Some(ActiveLocalLoad {
            gen,
            label,
            path,
            started: Instant::now(),
            harness,
            rx,
        });
    }

    /// A project folder: its project file (asks which one when there are
    /// several and `ask`, else default.project.json or the first).
    pub fn open_folder(&mut self, dir: PathBuf, ask: bool) {
        let files = crate::project::project_files(&dir);
        match files.len() {
            0 => self.error(format!("{} has no *.project.json", dir.display())),
            1 => self.open_project(&files[0].clone()),
            _ if ask => self.project_choice = Some((dir, files)),
            _ => self.open_project(&files[0].clone()),
        }
    }

    pub fn open_project(&mut self, file: &std::path::Path) {
        match crate::project_sync::open(file) {
            Ok((doc, mut st)) => {
                let n = doc.dom.descendants().count();
                let warnings = std::mem::take(&mut st.warnings);
                let place = st
                    .place
                    .as_ref()
                    .map(|p| format!(", place {}", p.display()))
                    .unwrap_or_else(|| ", no place file (an empty DataModel under it)".into());
                let synced = st.map.len();
                self.set_document(doc);
                crate::project_config::set_active(Some(st.config.clone()));
                self.project = Some(st);
                self.info(format!(
                    "Opened project \"{}\" from {} ({n} instances, {synced} from files{place})",
                    self.project.as_ref().map(|p| p.name.as_str()).unwrap_or(""),
                    file.display()
                ));
                for w in warnings.iter().take(20) {
                    self.warn(format!("Project: {w}"));
                }
                if warnings.len() > 20 {
                    self.warn(format!("Project: {} more warnings", warnings.len() - 20));
                }
            }
            Err(e) => self.error(format!("Could not open project {}: {e}", file.display())),
        }
    }

    /// Once a frame: edits to synced instances go to their files, and files
    /// changed on disk come into the place (in edit mode; during Play they
    /// wait until Play stops).
    pub fn project_tick(&mut self) {
        let Some(mut st) = self.project.take() else { return };
        let playing = self.game.play.is_some();
        if !playing && self.game.doc.id == st.doc_id {
            st.write_back(&mut self.game.doc);
        }
        if let Some(changed) = st.poll_disk() {
            if playing {
                st.reapply_after_play = true;
            } else if self.game.doc.id == st.doc_id {
                let n = st.reconcile(&mut self.game.doc);
                if n > 0 {
                    st.sourcemap_dirty = true;
                    let mut names: Vec<String> = changed
                        .iter()
                        .filter_map(|p| p.strip_prefix(&st.root).ok().map(|x| x.display().to_string()))
                        .collect();
                    names.sort();
                    names.truncate(4);
                    self.info(format!("Project: {n} instance(s) updated from disk ({})", names.join(", ")));
                }
            }
        }
        if !playing && st.reapply_after_play && self.game.doc.id == st.doc_id {
            st.reapply_after_play = false;
            let n = st.reconcile(&mut self.game.doc);
            self.info(format!("Project: {n} instance(s) updated from files changed during Play"));
        }
        if !st.log.is_empty() {
            st.sourcemap_dirty = true;
        }
        if st.sourcemap_dirty && !playing && self.game.doc.id == st.doc_id {
            st.update_sourcemap(&self.game.doc);
        }
        for l in std::mem::take(&mut st.log) {
            self.info(format!("Project: {l}"));
        }
        for w in std::mem::take(&mut st.warnings) {
            self.warn(format!("Project: {w}"));
        }
        self.project = Some(st);
    }

    /// Ctrl+S with a project: synced instances are already in their files;
    /// the place file is written only when something outside the mapped
    /// paths changed (so an untouched project saves nothing).
    pub(crate) fn save_project(&mut self) {
        let Some(mut st) = self.project.take() else { return };
        if self.game.play.is_none() {
            st.write_back(&mut self.game.doc);
        }
        let dirty = st.place_dirty;
        let place = st.place.clone();
        self.project = Some(st);
        match (dirty, place) {
            (false, _) => {
                self.game.doc.mark_saved_at(self.game.doc.revision);
                self.info("Saved: every synced file is up to date; nothing outside them changed");
            }
            (true, Some(p)) => {
                self.save_to(p);
                if let Some(st) = self.project.as_mut() {
                    st.place_dirty = false;
                }
            }
            (true, None) => self.save_as(),
        }
    }

    pub fn open_folder_dialog(&mut self) {
        use crate::file_dialog::{Kind, Purpose};
        self.dialogs.start(Purpose::OpenFolder, crate::file_dialog::Request::new(), Kind::PickFolder);
    }

    /// A file dialog closed: act on its answer.
    pub fn poll_file_dialogs(&mut self) {
        use crate::file_dialog::Purpose;
        if let Some((purpose, paths)) = self.dialogs.poll_multi() {
            if !paths.is_empty() {
                match purpose {
                    Purpose::AssetManagerImport => self.asset_manager_import_files(paths),
                    Purpose::ImportLocalPlugin => self.import_local_plugins_from(paths),
                    _ => {}
                }
            }
        }
        let Some((purpose, path)) = self.dialogs.poll() else {
            return;
        };
        let Some(path) = path else {
            return;
        };
        match purpose {
            Purpose::OpenPlace => {
                if Self::is_model_file(&path) {
                    self.insert_model_file_into(path, Some(self.game.doc.default_parent()));
                } else {
                    self.open_path(path);
                }
            }
            Purpose::OpenFolder => self.open_folder(path, true),
            Purpose::SaveAs => self.save_to(path),
            Purpose::InsertModel(parent) => self.insert_model_file_into(path, parent),
            Purpose::SaveSelection(sel) => match self.game.doc.save_selection_to(&sel, &path) {
                Ok(()) => self.info(format!("Saved selection to {}", path.display())),
                Err(e) => self.error(format!("Save failed: {e}")),
            },
            Purpose::SaveLocalPlugin(sel) => {
                self.game.doc.selection = sel;
                self.save_local_plugin_to(path);
            }
            Purpose::TerrainImage { height } => self.load_import_image(path, height),
            Purpose::FileSyncProject => self.file_sync.pick = path.display().to_string(),
            Purpose::ProjectParent => {
                if let Some(d) = self.project_export.as_mut() {
                    d.parent = path.display().to_string();
                }
            }
            Purpose::AssetManagerImport => self.asset_manager_import_files(vec![path]),
            Purpose::TemplateAdd | Purpose::TemplateThumb(_) | Purpose::TemplateReplace(_) => self.start_template_file(&purpose, path),
            Purpose::ImportLocalPlugin => self.import_local_plugins_from(vec![path]),
            Purpose::Import3D => {
                let fmt = Self::sniff_model_format(&path);
                if matches!(fmt, "rbxm" | "rbxmx" | "rbxl" | "rbxlx") {
                    self.insert_model_file_into(path, None);
                } else {
                    self.import_3d_settings.pending_path = Some(path);
                }
            }
            Purpose::ImportAnimation => self.import_animation_file(path),
            Purpose::ImportImage => self.import_image_file(path),
            Purpose::ImportAudio => self.import_audio_file(path),
            Purpose::ImportScript => self.import_script_file(path),
            Purpose::ExportObj(sel) => {
                let parts = crate::export_3d::collect_parts(&self.game.doc, &self.game.scene, &sel);
                if parts.is_empty() {
                    self.warn("Nothing to export (no parts in selection)");
                } else {
                    match crate::export_3d::write_obj(&path, &parts) {
                        Ok(()) => self.info(format!("Exported {} part(s) to {}", parts.len(), path.display())),
                        Err(e) => self.error(format!("OBJ export failed: {e}")),
                    }
                }
            }
            Purpose::ExportGltf(sel) => {
                let parts = crate::export_3d::collect_parts(&self.game.doc, &self.game.scene, &sel);
                if parts.is_empty() {
                    self.warn("Nothing to export (no parts in selection)");
                } else {
                    match crate::export_3d::write_gltf(&path, &parts) {
                        Ok(()) => self.info(format!("Exported {} part(s) to {}", parts.len(), path.display())),
                        Err(e) => self.error(format!("glTF export failed: {e}")),
                    }
                }
            }
            Purpose::ImportXmlTheme => match theme::import_xml_theme_from_path(&path) {
                Ok(imported) => {
                    theme::set_active(&imported.id);
                    if let Some(ctx) = &self.dialogs.ctx {
                        theme::apply_to_egui(ctx);
                        ctx.request_repaint();
                    }
                    let msg = format!("Imported and applied theme \"{}\"", imported.name);
                    crate::studio_settings::set_theme_status(&msg, false);
                    self.info(msg);
                }
                Err(e) => {
                    let msg = format!("Failed to import XML theme: {e}");
                    crate::studio_settings::set_theme_status(&msg, true);
                    self.error(msg);
                }
            },
            Purpose::ExportXmlThemeDocs => match theme::export_xml_documentation_to_path(&path) {
                Ok(()) => {
                    let msg = format!("Exported XML theme guide to {}", path.display());
                    crate::studio_settings::set_theme_status(&msg, false);
                    self.info(msg);
                }
                Err(e) => {
                    let msg = format!("Failed to export XML theme guide: {e}");
                    crate::studio_settings::set_theme_status(&msg, true);
                    self.error(msg);
                }
            },
        }
    }

    /// Displays the asset picker dialog when active and writes back any selected URI.
    pub fn asset_picker_ui(&mut self, ctx: &egui::Context) {
        if !self.asset_picker.open {
            return;
        }
        let downloader = self.game.account.shared_client().and_then(|shared| {
            let guard = shared.try_lock().ok()?;
            guard.as_ref().map(|client| client.session.downloader())
        });
        if let Some(selection) = self.asset_picker.show(ctx, downloader) {
            self.apply_asset_picker(selection);
        }
    }

    /// Writes an asset URI chosen in the Asset Picker to all target instances,
    /// keeping paired legacy `ContentId` and modern `Content` properties aligned.
    pub fn apply_asset_picker(&mut self, apply: crate::asset_picker::PickerApply) {
        use rbx_dom_weak::types::{Content, Variant};
        use rbx_dom_weak::ustr;

        let crate::asset_picker::PickerApply { target, uri } = apply;
        let prop = target.prop_name;
        let as_content = Variant::Content(Content::from(uri.clone()));
        let as_id = Variant::ContentId(uri.clone().into());

        let mut edits = Vec::new();
        for &inst_ref in &target.targets {
            let Some(class_sym) = self.game.doc.class_of(inst_ref) else {
                continue;
            };
            let class_name = class_sym.as_str();
            let is_audio_prop = matches!(prop.as_str(), "AudioContent" | "SoundId" | "Asset");
            if is_audio_prop && matches!(class_name, "Sound" | "AudioPlayer") {
                edits.push((inst_ref, ustr("AudioContent"), as_content.clone()));
                let legacy_prop = if class_name == "Sound" { "SoundId" } else { "Asset" };
                edits.push((inst_ref, ustr(legacy_prop), as_id.clone()));
            } else if matches!(prop.as_str(), "MeshContent" | "MeshId") {
                if crate::properties::has_prop(class_name, "MeshContent") {
                    edits.push((inst_ref, ustr("MeshContent"), as_content.clone()));
                }
                if crate::properties::has_prop(class_name, "MeshId") {
                    edits.push((inst_ref, ustr("MeshId"), as_id.clone()));
                }
            } else if crate::properties::has_prop(class_name, &prop) {
                let value = if target.is_content_variant {
                    as_content.clone()
                } else {
                    as_id.clone()
                };
                edits.push((inst_ref, ustr(&prop), value));
            }
        }

        if edits.is_empty() {
            return;
        }
        self.game.doc.set_props(&format!("Set {prop}"), edits, None);
        if uri.is_empty() {
            self.info(format!("Cleared {prop}"));
        } else {
            self.info(format!("Set {prop} to {uri}"));
        }
    }

    /// File > New / Ctrl+N: Studio's Baseplate template as Studio opens it
    /// (start_page/templates.rs), its editor camera at the template's saved
    /// Camera.
    pub fn new_place(&mut self) {
        self.set_document(crate::start_page::templates::baseplate());
        self.info("New place created");
    }

    pub fn open_dialog(&mut self) {
        use crate::file_dialog::{Kind, Purpose};
        let d = crate::file_dialog::Request::new().add_filter("Roblox place or model", &["rbxl", "rbxlx", "rbxm", "rbxmx"]);
        self.dialogs.start(Purpose::OpenPlace, d, Kind::PickFile);
    }

    pub fn save(&mut self) {
        if self.game.play.is_some() {
            if let Some(r) = self.active_script_tab() {
                self.save_playtest_script_to_edit(r);
                return;
            }
        }
        if self.project.is_some() {
            return self.save_project();
        }
        // A local copy of a Team Create place saves to a file.
        if self.game.doc.cloud.as_ref().is_some_and(|o| o.local_copy) {
            return match self.game.doc.path.clone() {
                Some(p) => self.save_to(p),
                None => self.save_as(),
            };
        }
        // A place opened from Roblox: Ctrl+S is Save to Roblox, as in Studio.
        if self.game.doc.cloud.is_some() || self.live_team_create_ids().is_some() {
            return self.save_cloud(rostudio_account::VersionType::Saved, false);
        }
        match self.game.doc.path.clone() {
            Some(p) => self.save_to(p),
            None => self.save_as(),
        }
    }

    pub fn save_as(&mut self) {
        let (name, exts): (&str, &[&str]) = match self.game.doc.kind {
            DocKind::Place => ("Roblox place", &["rbxl", "rbxlx"]),
            DocKind::Model => ("Roblox model", &["rbxm", "rbxmx"]),
        };
        let default = match self.game.doc.kind {
            DocKind::Place => "place.rbxl",
            DocKind::Model => "model.rbxm",
        };
        use crate::file_dialog::{Kind, Purpose};
        let d = crate::file_dialog::Request::new().add_filter(name, exts).set_file_name(default);
        self.dialogs.start(Purpose::SaveAs, d, Kind::SaveFile);
    }

    pub fn save_to(&mut self, p: PathBuf) {
        let prev_key = crate::autosave::RecoveryKey::for_doc(&self.game.doc);
        match self.game.doc.save_to(&p) {
            Ok(()) => {
                crate::autosave::clear_recovery(&prev_key);
                crate::autosave::clear_for_doc(&self.game.doc);
                self.autosave.note_saved(self.game.doc.id, self.game.doc.revision);
                crate::studio_ui::remember_recent(&mut self.ui, &p);
                self.info(format!("Saved {}", p.display()));
            }
            Err(e) => {
                let msg = format!("Save failed ({}): {e}", p.display());
                self.error(msg.clone());
                self.cloud.save_error = Some(msg);
            }
        }
    }

    /// Probes the leading bytes of `path` to classify its model or 3D mesh format,
    /// falling back to the filename extension when magic headers are absent.
    pub(crate) fn sniff_model_format(path: &std::path::Path) -> &'static str {
        use std::io::Read;
        let mut header = [0u8; 4096];
        let read_len = std::fs::File::open(path)
            .and_then(|mut file| file.read(&mut header))
            .unwrap_or(0);
        Self::detect_model_format(path, &header[..read_len])
    }

    /// Returns true if `path` refers to an insertable model or 3D asset rather than a full place.
    pub(crate) fn is_model_file(path: &std::path::Path) -> bool {
        if let Some((kind, _)) = Document::kind_for(path) {
            return kind == DocKind::Model;
        }
        use std::io::Read;
        let mut header = [0u8; 4096];
        let read_len = std::fs::File::open(path)
            .and_then(|mut file| file.read(&mut header))
            .unwrap_or(0);
        let prefix = &header[..read_len];
        let fmt = Self::detect_model_format(path, prefix);
        match fmt {
            "glb" | "gltf" | "obj" | "fbx" | "stl" | "ply" | "mesh" | "zip" => true,
            "rbxm" | "rbxmx" => {
                if prefix.starts_with(b"<roblox!") {
                    if let Ok(raw) = std::fs::read(path) {
                        if let Ok(dom) = Document::decode(&raw) {
                            let has_workspace = dom.root().children().iter().any(|&child| {
                                dom.get_by_ref(child)
                                    .is_some_and(|inst| inst.class.as_str() == "Workspace")
                            });
                            return !has_workspace;
                        }
                    }
                    return true;
                }
                !prefix.windows(17).any(|win| win == br#"class="Workspace""#)
            }
            _ => false,
        }
    }

    /// Logs an import failure and queues the error dialog for display.
    pub(crate) fn show_import_error(&mut self, title: impl Into<String>, msg: impl Into<String>) {
        let detail = msg.into();
        self.error(detail.clone());
        self.import_error = Some((title.into(), detail));
    }

    pub(crate) fn resolved_tab_title(&self, tab: &Tab) -> String {
        match tab {
            Tab::Plugin(n) => self.plugin_widget_title(*n),
            _ => tab.title().to_string(),
        }
    }

    pub fn insert_from_file(&mut self) {
        self.insert_from_file_into(None);
    }

    /// Identifies a model or 3D file format by inspecting binary/text signatures first,
    /// then checking the filename extension and structural probes (binary STL / Roblox mesh).
    pub(crate) fn detect_model_format(path: &std::path::Path, bytes: &[u8]) -> &'static str {
        if bytes.starts_with(b"glTF") {
            return "glb";
        }
        if bytes.starts_with(b"PK\x03\x04") {
            return "zip";
        }
        if bytes.starts_with(b"<roblox") {
            return "rbxm";
        }
        if rostudio_core::fbx::is_fbx(bytes) {
            return "fbx";
        }
        if bytes.len() >= 10
            && bytes.starts_with(b"version ")
            && matches!(bytes[8], b'1'..=b'7')
            && bytes[9] == b'.'
        {
            return "mesh";
        }

        let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        let trimmed = match stripped.iter().position(|b| !b.is_ascii_whitespace()) {
            Some(idx) => &stripped[idx..],
            None => &[],
        };
        if trimmed.starts_with(b"<roblox") {
            return "rbxm";
        }
        if trimmed.starts_with(b"<?xml")
            && trimmed[..trimmed.len().min(512)]
                .windows(7)
                .any(|w| w == b"<roblox")
        {
            return "rbxm";
        }
        if trimmed.starts_with(b"{") && trimmed.windows(7).any(|w| w == b"\"asset\"") {
            return "gltf";
        }
        if trimmed.starts_with(b"ply\n") || trimmed.starts_with(b"ply\r\n") {
            return "ply";
        }
        if trimmed.starts_with(b"solid")
            && trimmed.get(5).is_some_and(u8::is_ascii_whitespace)
            && trimmed[..trimmed.len().min(4096)]
                .windows(12)
                .any(|w| w.eq_ignore_ascii_case(b"facet normal"))
        {
            return "stl";
        }

        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            const KNOWN_EXTS: &[&str] = &[
                "glb", "gltf", "obj", "fbx", "stl", "ply", "mesh", "rbxm", "rbxmx", "rbxl", "rbxlx",
            ];
            for &candidate in KNOWN_EXTS {
                if ext.eq_ignore_ascii_case(candidate) {
                    return candidate;
                }
            }
        }

        if bytes.len() >= 84 {
            let tri_count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
            let expected_len = tri_count.checked_mul(50).and_then(|n| n.checked_add(84));
            if tri_count > 0 && expected_len == Some(bytes.len()) {
                return "stl";
            }
        }
        if rostudio_core::mesh::parse(bytes).is_ok() {
            return "mesh";
        }
        ""
    }

    pub fn insert_from_file_into(&mut self, parent: Option<Ref>) {
        use crate::file_dialog::{Kind, Purpose, Request};
        let req = Request::new()
            .set_title("Insert from File")
            .add_filter(
                "Models & 3D files",
                &[
                    "rbxm", "rbxmx", "rbxl", "rbxlx", "glb", "gltf", "obj", "fbx", "stl", "ply",
                    "mesh", "zip",
                ],
            );
        self.dialogs.start(Purpose::InsertModel(parent), req, Kind::PickFile);
    }

    pub(crate) fn insert_model_file(&mut self, path: PathBuf) {
        self.insert_model_file_into(path, None);
    }

    /// Loads a model file (or delegates 3D mesh formats to `import_3d_file`),
    /// inserts its root instances under `explicit_parent` (or Workspace), and
    /// repositions distant or underground parts in front of the editor camera.
    pub(crate) fn insert_model_file_into(&mut self, path: PathBuf, explicit_parent: Option<Ref>) {
        let raw_bytes = match std::fs::read(&path) {
            Ok(data) => data,
            Err(err) => {
                self.show_import_error("Model Import Failed", format!("{}: {err}", path.display()));
                return;
            }
        };

        let fmt = Self::detect_model_format(&path, &raw_bytes);
        if matches!(fmt, "glb" | "gltf" | "obj" | "fbx" | "stl" | "ply" | "mesh" | "zip") {
            self.import_3d_file(path);
            return;
        }

        let target_parent = explicit_parent
            .filter(|&r| self.game.doc.exists(r))
            .map(|r| {
                if r == self.game.doc.dom.root_ref() {
                    self.game.doc.default_parent()
                } else {
                    r
                }
            })
            .unwrap_or_else(|| self.game.doc.default_parent());

        let decoded_dom = match Document::decode(&raw_bytes) {
            Ok(dom) => dom,
            Err(err) => {
                self.show_import_error(
                    "Model Import Failed",
                    format!("Could not decode Roblox model {}: {err}", path.display()),
                );
                return;
            }
        };

        let root_children = decoded_dom.root().children().to_vec();
        let inserted = self.game.doc.paste_dom_groups(
            decoded_dom,
            vec![(root_children, target_parent)],
            "Insert from file",
        );
        if inserted.is_empty() {
            self.show_import_error(
                "Model Import Failed",
                format!("Model {} contained no insertable objects", path.display()),
            );
            return;
        }

        self.start.visible = false;
        self.reposition_inserted_parts(&inserted);

        let (first_clip, clip_count) = self.find_inserted_animation_clips(&inserted);
        if let Some(clip_ref) = first_clip {
            self.select_imported_clip(clip_ref);
        }
        self.explorer.expanded.insert(target_parent);
        if clip_count > 0 {
            self.info(format!(
                "Inserted {} object(s) ({} animation clip(s)) from {}",
                inserted.len(),
                clip_count,
                path.display()
            ));
        } else {
            self.info(format!(
                "Inserted {} object(s) from {}",
                inserted.len(),
                path.display()
            ));
        }
        self.select(inserted);
    }

    fn reposition_inserted_parts(&mut self, roots: &[Ref]) {
        use rbx_dom_weak::types::{CFrame, Variant, Vector3};
        let mut parts: Vec<(Ref, CFrame)> = Vec::new();
        let mut bounds_min = Vec3::splat(f32::MAX);
        let mut bounds_max = Vec3::splat(f32::MIN);
        let mut worklist = roots.to_vec();
        while let Some(node_ref) = worklist.pop() {
            let Some(inst) = self.game.doc.dom.get_by_ref(node_ref) else {
                continue;
            };
            worklist.extend_from_slice(inst.children());
            if !doc::is_a(&inst.class, "BasePart") {
                continue;
            }
            let Some(Variant::CFrame(cf)) = inst.properties.get(&rbx_dom_weak::ustr("CFrame")) else {
                continue;
            };
            let pos = Vec3::new(cf.position.x, cf.position.y, cf.position.z);
            if !pos.is_finite() {
                continue;
            }
            let half_extents = match inst.properties.get(&rbx_dom_weak::ustr("Size")) {
                Some(Variant::Vector3(sz)) if sz.x.is_finite() && sz.y.is_finite() && sz.z.is_finite() => {
                    Vec3::new(sz.x.abs(), sz.y.abs(), sz.z.abs()) * 0.5
                }
                _ => Vec3::ONE,
            };
            bounds_min = bounds_min.min(pos - half_extents);
            bounds_max = bounds_max.max(pos + half_extents);
            parts.push((node_ref, *cf));
        }

        if parts.is_empty() || !bounds_min.is_finite() || !bounds_max.is_finite() {
            return;
        }
        let center = (bounds_min + bounds_max) * 0.5;
        let cam_pos = self.game.cam.pos;
        if center.distance(cam_pos) <= 128.0 && center.y >= 0.0 {
            return;
        }

        let extent = (bounds_max - bounds_min).max(Vec3::splat(0.5));
        let dist = (extent.length() * 0.5).max(1.0) * 2.5;
        let target_raw = cam_pos + self.game.cam.forward() * dist.clamp(8.0, 64.0);
        let floor_y = extent.y * 0.5 + 0.5;
        let delta = Vec3::new(target_raw.x, target_raw.y.max(floor_y), target_raw.z) - center;

        let edits: Vec<_> = parts
            .into_iter()
            .map(|(r, cf)| {
                let shifted = CFrame::new(
                    Vector3::new(
                        cf.position.x + delta.x,
                        cf.position.y + delta.y,
                        cf.position.z + delta.z,
                    ),
                    cf.orientation,
                );
                (r, rbx_dom_weak::ustr("CFrame"), Variant::CFrame(shifted))
            })
            .collect();
        self.game.doc.set_props("Place inserted model", edits, None);
    }

    fn find_inserted_animation_clips(&self, roots: &[Ref]) -> (Option<Ref>, usize) {
        let mut first = None;
        let mut count = 0usize;
        let mut stack = roots.to_vec();
        while let Some(r) = stack.pop() {
            let Some(inst) = self.game.doc.dom.get_by_ref(r) else {
                continue;
            };
            if matches!(inst.class.as_str(), "KeyframeSequence" | "CurveAnimation") {
                if first.is_none() {
                    first = Some(r);
                }
                count += 1;
            } else {
                stack.extend_from_slice(inst.children());
            }
        }
        (first, count)
    }

    pub fn save_selection(&mut self) {
        self.save_selection_as(false);
    }

    pub fn save_selection_as_lua(&mut self) {
        self.save_selection_as(true);
    }

    fn save_selection_as(&mut self, prefer_lua: bool) {
        if self.game.doc.selection.is_empty() {
            self.warn("Select something to save as a model");
            return;
        }
        use crate::file_dialog::{Kind, Purpose, Request};
        let top_refs = self.game.doc.top_level(&self.game.doc.selection);
        let script_name = (top_refs.len() == 1).then(|| top_refs[0]).and_then(|r| {
            let inst = self.game.doc.dom.get_by_ref(r)?;
            matches!(inst.class.as_str(), "Script" | "LocalScript" | "ModuleScript")
                .then(|| inst.name.clone())
        });

        let request = match script_name {
            Some(name) => {
                let cleaned: String = name
                    .chars()
                    .map(|ch| {
                        if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                            ch
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let stem = if cleaned.is_empty() { "script" } else { cleaned.as_str() };
                if prefer_lua {
                    Request::new()
                        .add_filter("Luau script", &["luau", "lua"])
                        .add_filter("Roblox model", &["rbxm", "rbxmx"])
                        .set_file_name(&format!("{stem}.luau"))
                } else {
                    Request::new()
                        .add_filter("Roblox model", &["rbxm", "rbxmx"])
                        .add_filter("Luau script", &["luau", "lua"])
                        .set_file_name(&format!("{stem}.rbxm"))
                }
            }
            None => Request::new()
                .add_filter("Roblox model", &["rbxm", "rbxmx"])
                .set_file_name("model.rbxm"),
        };

        self.dialogs.start(
            Purpose::SaveSelection(self.game.doc.selection.clone()),
            request,
            Kind::SaveFile,
        );
    }

    pub fn import_3d_dialog(&mut self) {
        use crate::file_dialog::{Kind, Purpose, Request};
        let req = Request::new()
            .set_title("Import 3D Model")
            .add_filter(
                "3D & Roblox Models",
                &[
                    "glb", "gltf", "obj", "fbx", "stl", "ply", "mesh", "zip", "rbxm", "rbxmx",
                    "rbxl", "rbxlx",
                ],
            );
        self.dialogs.start(Purpose::Import3D, req, Kind::PickFile);
    }

    pub fn export_obj_dialog(&mut self) {
        use crate::file_dialog::{Kind, Purpose, Request};
        let title = self.game.doc.title.trim();
        let suggested = if title.is_empty() {
            "scene.obj".to_string()
        } else {
            format!("{title}.obj")
        };
        let req = Request::new()
            .set_title("Export as .obj")
            .add_filter("Wavefront OBJ", &["obj"])
            .set_file_name(&suggested);
        self.dialogs.start(
            Purpose::ExportObj(self.game.doc.selection.clone()),
            req,
            Kind::SaveFile,
        );
    }

    pub fn export_gltf_dialog(&mut self) {
        use crate::file_dialog::{Kind, Purpose, Request};
        let title = self.game.doc.title.trim();
        let suggested = if title.is_empty() {
            "scene.glb".to_string()
        } else {
            format!("{title}.glb")
        };
        let req = Request::new()
            .set_title("Export as glTF")
            .add_filter("glTF Binary / JSON", &["glb", "gltf"])
            .set_file_name(&suggested);
        self.dialogs.start(
            Purpose::ExportGltf(self.game.doc.selection.clone()),
            req,
            Kind::SaveFile,
        );
    }

    /// Imports an external 3D asset (OBJ, Roblox `.mesh`, FBX, glTF/GLB, ZIP, STL, or PLY)
    /// into the active place, synthesizing `MeshPart`, `SurfaceAppearance`, `Bone` rigs,
    /// and embedded animations as applicable.
    pub(crate) fn import_3d_file(&mut self, path: PathBuf) {
        use rbx_dom_weak::types::{CFrame, Color3, Color3uint8, Content, Matrix3, Variant, Vector3};
        use std::sync::atomic::{AtomicU64, Ordering};
        static IMPORT_COUNTER: AtomicU64 = AtomicU64::new(1);

        let raw_bytes = match std::fs::read(&path) {
            Ok(data) => data,
            Err(err) => {
                self.show_import_error(
                    "3D Import Failed",
                    format!("Could not read {}: {err}", path.display()),
                );
                return;
            }
        };
        let fmt = Self::detect_model_format(&path, &raw_bytes);
        if matches!(fmt, "rbxm" | "rbxmx" | "rbxl" | "rbxlx") {
            self.insert_model_file_into(path, None);
            return;
        }

        let asset_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("ImportedMesh")
            .to_string();
        let parent = self.game.doc.default_parent();
        let import_id = IMPORT_COUNTER.fetch_add(1, Ordering::Relaxed);

        let base_scale = self.import_3d_settings.scale.clamp(0.001, 100.0);
        let anchored = self.import_3d_settings.anchored;
        let import_pbr = self.import_3d_settings.import_pbr;
        let place_at_cam = self.import_3d_settings.insert_at_camera;
        let cam_pos = self.game.cam.pos;
        let cam_fwd = self.game.cam.forward();

        let compute_offset = |lo: Vec3, hi: Vec3, scale: f32| -> Vec3 {
            if !place_at_cam {
                return Vec3::ZERO;
            }
            let extent = ((hi - lo) * scale).max(Vec3::splat(0.001));
            let radius = (extent.length() * 0.5).max(0.5);
            let dist = (radius * 3.0).clamp(6.0, 60.0);
            let aim = cam_pos + cam_fwd * dist;
            let target_y = aim.y.max(extent.y * 0.5 + 0.5);
            Vec3::new(aim.x, target_y, aim.z) - ((lo + hi) * 0.5 * scale)
        };

        let to_color3u8 = |rgb: [f32; 3]| -> Color3uint8 {
            Color3uint8::new(
                (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
            )
        };

        let mat3_to_rbx = |m: glam::Mat3| -> Matrix3 {
            Matrix3::new(
                Vector3::new(m.x_axis.x, m.y_axis.x, m.z_axis.x),
                Vector3::new(m.x_axis.y, m.y_axis.y, m.z_axis.y),
                Vector3::new(m.x_axis.z, m.y_axis.z, m.z_axis.z),
            )
        };

        let mut tex_cache: HashMap<[u8; 32], String> = HashMap::new();
        let mut register_texture = |tag: &str, data: &[u8]| -> String {
            let digest = *blake3::hash(data).as_bytes();
            tex_cache
                .entry(digest)
                .or_insert_with(|| {
                    let mut short_hex = String::with_capacity(16);
                    for byte in &digest[..8] {
                        use std::fmt::Write;
                        let _ = write!(&mut short_hex, "{byte:02x}");
                    }
                    let uri = format!("rbxtemp://rostudio/import/{tag}/{import_id}/{short_hex}");
                    let png_sig = data.starts_with(b"\x89PNG\r\n\x1a\n");
                    let jpg_sig = data.len() >= 3 && data[0] == 0xFF && data[1] == 0xD8 && data[2] == 0xFF;
                    let encoded = if png_sig || jpg_sig {
                        data.to_vec()
                    } else {
                        crate::import_studio::normalize_image_bytes(
                            std::path::Path::new("tex"),
                            data.to_vec(),
                        )
                        .map(|(_, out)| out)
                        .unwrap_or_else(|_| data.to_vec())
                    };
                    rostudio_core::assets::register_generated(&uri, encoded);
                    uri
                })
                .clone()
        };

        let mut split_mr_cache: HashMap<([u8; 32], u32, u32), Option<(String, String)>> =
            HashMap::new();

        // Shared helper: inserts a Bone hierarchy under `host_part` in topological order.
        let spawn_bone_tree = |doc: &mut Document,
                               host_part: Ref,
                               centre: Vec3,
                               scale_vec: Vec3,
                               bones: &[(String, Option<usize>, glam::Mat3, Vec3)]| {
            let count = bones.len();
            let mut created: Vec<Option<Ref>> = vec![None; count];
            let mut pending: Vec<usize> = (0..count).collect();
            while !pending.is_empty() {
                let mut any_placed = false;
                let mut deferred = Vec::new();
                for idx in pending {
                    let (ref name, parent_opt, rot, pos) = bones[idx];
                    let valid_parent = parent_opt.filter(|&pi| pi < count && pi != idx);
                    if let Some(pi) = valid_parent {
                        if created[pi].is_none() {
                            deferred.push(idx);
                            continue;
                        }
                    }
                    any_placed = true;
                    let (parent_ref, local_rot, local_pos) = match valid_parent {
                        Some(pi) => {
                            let (_, _, p_rot, p_pos) = bones[pi];
                            let inv_rot = p_rot.transpose();
                            (
                                created[pi].unwrap_or(host_part),
                                inv_rot * rot,
                                inv_rot * ((pos - p_pos) * scale_vec),
                            )
                        }
                        None => (host_part, rot, (pos - centre) * scale_vec),
                    };
                    let cf = CFrame::new(
                        Vector3::new(local_pos.x, local_pos.y, local_pos.z),
                        mat3_to_rbx(local_rot),
                    );
                    let bone_ref = doc.insert(
                        parent_ref,
                        InstanceBuilder::new("Bone")
                            .with_name(name.clone())
                            .with_property("CFrame", cf),
                    );
                    created[idx] = Some(bone_ref);
                }
                if !any_placed {
                    for idx in deferred {
                        let (ref name, _, rot, pos) = bones[idx];
                        let local_pos = (pos - centre) * scale_vec;
                        let cf = CFrame::new(
                            Vector3::new(local_pos.x, local_pos.y, local_pos.z),
                            mat3_to_rbx(rot),
                        );
                        let bone_ref = doc.insert(
                            host_part,
                            InstanceBuilder::new("Bone")
                                .with_name(name.clone())
                                .with_property("CFrame", cf),
                        );
                        created[idx] = Some(bone_ref);
                    }
                    break;
                }
                pending = deferred;
            }
        };

        let bones_match_map = |bones: &[(String, Option<usize>, glam::Mat3, Vec3)],
                               map: &HashMap<String, (Vec3, glam::Mat3)>|
         -> bool {
            bones.iter().all(|(name, _, rot, pos)| {
                map.get(name).is_some_and(|(m_pos, m_rot)| {
                    (*m_pos - *pos).length_squared() < 1e-4
                        && m_rot.x_axis.dot(rot.x_axis) > 0.999
                        && m_rot.y_axis.dot(rot.y_axis) > 0.999
                        && m_rot.z_axis.dot(rot.z_axis) > 0.999
                })
            })
        };

        match fmt {
            "obj" => match rostudio_core::mesh::parse_obj_scene(&raw_bytes, path.parent()) {
                Ok(parts) if !parts.is_empty() => {
                    let (mut lo_all, mut hi_all) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                    for part in &parts {
                        if part.mesh.min.is_finite() && part.mesh.max.is_finite() {
                            lo_all = lo_all.min(part.mesh.min);
                            hi_all = hi_all.max(part.mesh.max);
                        }
                    }
                    let offset = if lo_all.is_finite() && hi_all.is_finite() {
                        compute_offset(lo_all, hi_all, base_scale)
                    } else {
                        Vec3::ZERO
                    };
                    let container = (parts.len() > 1).then(|| {
                        self.game
                            .doc
                            .insert(parent, InstanceBuilder::new("Model").with_name(asset_stem.clone()))
                    });
                    let dest_parent = container.unwrap_or(parent);
                    let mut created_parts = Vec::new();
                    for (idx, part) in parts.iter().enumerate() {
                        if part.mesh.positions.len() < 3 {
                            continue;
                        }
                        let size = ((part.mesh.max - part.mesh.min) * base_scale).max(Vec3::splat(0.001));
                        let centre = (part.mesh.max + part.mesh.min) * 0.5;
                        let world_pos = centre * base_scale + offset;
                        let local_verts: Vec<Vec3> = part
                            .mesh
                            .positions
                            .iter()
                            .map(|pt| (*pt - centre) * base_scale)
                            .collect();
                        let vert_colors: Vec<[u8; 4]> = part
                            .mesh
                            .colors
                            .iter()
                            .map(|c| {
                                [
                                    (c.x.clamp(0.0, 1.0) * 255.0).round() as u8,
                                    (c.y.clamp(0.0, 1.0) * 255.0).round() as u8,
                                    (c.z.clamp(0.0, 1.0) * 255.0).round() as u8,
                                    (c.w.clamp(0.0, 1.0) * 255.0).round() as u8,
                                ]
                            })
                            .collect();
                        let mesh_uri = format!("rbxtemp://rostudio/import/obj/{import_id}/{idx}");
                        let mesh_blob = crate::export_3d::mesh_data_to_v2_colored(
                            &local_verts,
                            &part.mesh.normals,
                            &part.mesh.uvs,
                            &vert_colors,
                        );
                        rostudio_core::assets::register_generated(&mesh_uri, mesh_blob);

                        let fallback_rgb = if part.diffuse_texture.is_some() || !part.mesh.colors.is_empty() {
                            [1.0, 1.0, 1.0]
                        } else {
                            [163.0 / 255.0, 162.0 / 255.0, 165.0 / 255.0]
                        };
                        let name = if parts.len() == 1 {
                            asset_stem.clone()
                        } else {
                            part.name.clone()
                        };
                        let mut builder = InstanceBuilder::new("MeshPart")
                            .with_name(name)
                            .with_property("MeshId", Variant::ContentId(mesh_uri.clone().into()))
                            .with_property("MeshContent", Variant::Content(Content::from_uri(mesh_uri)))
                            .with_property("Size", Vector3::new(size.x, size.y, size.z))
                            .with_property("InitialSize", Vector3::new(size.x, size.y, size.z))
                            .with_property("MeshSize", Vector3::new(size.x, size.y, size.z))
                            .with_property(
                                "CFrame",
                                CFrame::new(
                                    Vector3::new(world_pos.x, world_pos.y, world_pos.z),
                                    Matrix3::identity(),
                                ),
                            )
                            .with_property("Color", to_color3u8(part.color.unwrap_or(fallback_rgb)))
                            .with_property("Anchored", anchored);
                        if part.transparency > 0.001 {
                            builder = builder.with_property("Transparency", part.transparency.clamp(0.0, 1.0));
                        }
                        let mut diffuse_uri = None;
                        if let Some(tex) = &part.diffuse_texture {
                            let uri = register_texture("obj", tex);
                            diffuse_uri = Some(uri.clone());
                            builder = builder
                                .with_property("TextureID", Variant::ContentId(uri.clone().into()))
                                .with_property("TextureContent", Variant::Content(Content::from_uri(uri)));
                        }
                        let part_ref = self.game.doc.insert(dest_parent, builder);
                        let has_pbr_maps = part.normal_texture.is_some()
                            || part.roughness_texture.is_some()
                            || part.metalness_texture.is_some()
                            || part.emissive_texture.is_some();
                        if import_pbr && has_pbr_maps {
                            let mut sa = InstanceBuilder::new("SurfaceAppearance").with_name("SurfaceAppearance");
                            if let Some(cid) = &diffuse_uri {
                                sa = sa
                                    .with_property("ColorMap", Variant::ContentId(cid.clone().into()))
                                    .with_property("ColorMapContent", Variant::Content(Content::from_uri(cid.clone())));
                            }
                            if let Some(rgb) = part.color {
                                sa = sa.with_property("Color", Color3::new(rgb[0], rgb[1], rgb[2]));
                            }
                            if let Some(norm) = &part.normal_texture {
                                let uri = register_texture("obj_n", norm);
                                sa = sa
                                    .with_property("NormalMap", Variant::ContentId(uri.clone().into()))
                                    .with_property("NormalMapContent", Variant::Content(Content::from_uri(uri)));
                            }
                            if let Some(rough) = &part.roughness_texture {
                                let uri = register_texture("obj_r", rough);
                                sa = sa
                                    .with_property("RoughnessMap", Variant::ContentId(uri.clone().into()))
                                    .with_property("RoughnessMapContent", Variant::Content(Content::from_uri(uri)));
                            }
                            if let Some(metal) = &part.metalness_texture {
                                let uri = register_texture("obj_m", metal);
                                sa = sa
                                    .with_property("MetalnessMap", Variant::ContentId(uri.clone().into()))
                                    .with_property("MetalnessMapContent", Variant::Content(Content::from_uri(uri)));
                            }
                            if let Some(em) = &part.emissive_texture {
                                let uri = register_texture("obj_e", em);
                                sa = sa
                                    .with_property("EmissiveMaskContent", Variant::Content(Content::from_uri(uri)))
                                    .with_property("EmissiveTint", Variant::Color3(Color3::new(1.0, 1.0, 1.0)))
                                    .with_property("EmissiveStrength", Variant::Float32(1.0));
                            }
                            let _ = self.game.doc.insert(part_ref, sa);
                        }
                        created_parts.push(part_ref);
                    }
                    rostudio_core::assets::bump_mesh_generation();
                    self.explorer.expanded.insert(parent);
                    if let Some(c) = container {
                        self.explorer.expanded.insert(c);
                        self.select(vec![c]);
                    } else if !created_parts.is_empty() {
                        self.select(created_parts.clone());
                    }
                    self.start.visible = false;
                    self.info(format!(
                        "Imported {} OBJ mesh(es) from {}",
                        created_parts.len(),
                        path.display()
                    ));
                }
                Ok(_) => self.show_import_error(
                    "OBJ Import Failed",
                    format!("OBJ file {} contains no triangles", path.display()),
                ),
                Err(err) => self.show_import_error(
                    "OBJ Import Failed",
                    format!("Could not import OBJ {}: {err}", path.display()),
                ),
            },

            "mesh" => match rostudio_core::mesh::parse(&raw_bytes) {
                Ok(parsed) if parsed.positions.len() >= 3 => {
                    let raw_size = (parsed.max - parsed.min).max(Vec3::splat(0.001));
                    let scaled_size = (raw_size * base_scale).max(Vec3::splat(0.001));
                    let centre = (parsed.max + parsed.min) * 0.5;
                    let world_pos = centre * base_scale + compute_offset(parsed.min, parsed.max, base_scale);
                    let mesh_uri = format!("rbxtemp://rostudio/import/mesh/{import_id}");
                    rostudio_core::assets::register_generated(&mesh_uri, raw_bytes);
                    rostudio_core::assets::bump_mesh_generation();

                    let has_skin = parsed.skin.as_ref().is_some_and(|s| !s.bones.is_empty());
                    let container = has_skin.then(|| {
                        self.game
                            .doc
                            .insert(parent, InstanceBuilder::new("Model").with_name(asset_stem.clone()))
                    });
                    let dest_parent = container.unwrap_or(parent);
                    let part_ref = self.game.doc.insert(
                        dest_parent,
                        InstanceBuilder::new("MeshPart")
                            .with_name(asset_stem)
                            .with_property("MeshId", Variant::ContentId(mesh_uri.clone().into()))
                            .with_property("MeshContent", Variant::Content(Content::from_uri(mesh_uri)))
                            .with_property("Size", Vector3::new(scaled_size.x, scaled_size.y, scaled_size.z))
                            .with_property("InitialSize", Vector3::new(raw_size.x, raw_size.y, raw_size.z))
                            .with_property("MeshSize", Vector3::new(raw_size.x, raw_size.y, raw_size.z))
                            .with_property(
                                "CFrame",
                                CFrame::new(
                                    Vector3::new(world_pos.x, world_pos.y, world_pos.z),
                                    Matrix3::identity(),
                                ),
                            )
                            .with_property("Anchored", anchored),
                    );
                    if let Some(skin) = &parsed.skin {
                        if !skin.bones.is_empty() {
                            let bone_list: Vec<_> = skin
                                .bones
                                .iter()
                                .map(|b| (b.name.clone(), b.parent, b.rot, b.pos))
                                .collect();
                            spawn_bone_tree(&mut self.game.doc, part_ref, centre, scaled_size / raw_size, &bone_list);
                            if let Some(model_ref) = container {
                                let ac = self.game.doc.insert(
                                    model_ref,
                                    InstanceBuilder::new("AnimationController").with_name("AnimationController"),
                                );
                                let _ = self.game.doc.insert(ac, InstanceBuilder::new("Animator").with_name("Animator"));
                            }
                        }
                    }
                    self.explorer.expanded.insert(parent);
                    if let Some(model_ref) = container {
                        self.explorer.expanded.insert(model_ref);
                        self.select(vec![model_ref]);
                        self.info(format!("Imported skinned Roblox mesh rig from {}", path.display()));
                    } else {
                        self.select(vec![part_ref]);
                        self.info(format!("Imported Roblox mesh from {}", path.display()));
                    }
                    self.start.visible = false;
                }
                Ok(_) => self.show_import_error(
                    "Mesh Import Failed",
                    format!("Mesh file {} contains no triangles", path.display()),
                ),
                Err(err) => self.show_import_error(
                    "Mesh Import Failed",
                    format!("Could not import mesh {}: {err}", path.display()),
                ),
            },

            "fbx" => match rostudio_core::fbx::import_with_base_dir(&raw_bytes, path.parent()) {
                Ok(nodes) => {
                    let (mut lo_all, mut hi_all) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                    let mut any_skinned = false;
                    let mut mesh_count = 0usize;
                    for node in &nodes {
                        let Some(geom) = &node.mesh else { continue };
                        if geom.positions.len() < 3 {
                            continue;
                        }
                        let mut finite_seen = false;
                        for pt in &geom.positions {
                            if pt.is_finite() {
                                lo_all = lo_all.min(*pt);
                                hi_all = hi_all.max(*pt);
                                finite_seen = true;
                            }
                        }
                        if finite_seen {
                            mesh_count += 1;
                            any_skinned |= node.skin.is_some();
                        }
                    }
                    if mesh_count == 0 || !lo_all.is_finite() || !hi_all.is_finite() || lo_all.x > hi_all.x {
                        self.show_import_error(
                            "FBX Import Failed",
                            format!("FBX file {} contains no visible geometry", path.display()),
                        );
                        return;
                    }

                    let offset = compute_offset(lo_all, hi_all, base_scale);
                    let root_model = self
                        .game
                        .doc
                        .insert(parent, InstanceBuilder::new("Model").with_name(asset_stem.clone()));

                    let mut subtree_has_mesh = vec![false; nodes.len()];
                    let mut subtree_has_bone = vec![false; nodes.len()];
                    for i in (0..nodes.len()).rev() {
                        subtree_has_mesh[i] |= nodes[i].mesh.as_ref().is_some_and(|g| g.positions.len() >= 3);
                        subtree_has_bone[i] |= nodes[i].is_bone;
                        if let Some(pi) = nodes[i].parent.filter(|&p| p < nodes.len()) {
                            subtree_has_mesh[pi] |= subtree_has_mesh[i];
                            subtree_has_bone[pi] |= subtree_has_bone[i];
                        }
                    }

                    let mut rig_roots: Vec<(Ref, Ref, HashMap<String, (Vec3, glam::Mat3)>)> = Vec::new();
                    let mut node_refs: Vec<Option<Ref>> = Vec::with_capacity(nodes.len());

                    for (idx, node) in nodes.iter().enumerate() {
                        let mut parent_ref = root_model;
                        let mut cur = node.parent;
                        for _ in 0..nodes.len() {
                            let Some(pi) = cur else { break };
                            if let Some(Some(r)) = node_refs.get(pi) {
                                parent_ref = *r;
                                break;
                            }
                            cur = nodes.get(pi).and_then(|pn| pn.parent);
                        }

                        let inserted_ref = match &node.mesh {
                            Some(geom) if geom.positions.len() >= 3 => {
                                let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                                for pt in &geom.positions {
                                    if pt.is_finite() {
                                        lo = lo.min(*pt);
                                        hi = hi.max(*pt);
                                    }
                                }
                                if !lo.is_finite() || !hi.is_finite() || lo.x > hi.x {
                                    node_refs.push(None);
                                    continue;
                                }
                                let size = ((hi - lo) * base_scale).max(Vec3::splat(0.001));
                                let centre = (hi + lo) * 0.5;
                                let world_pos = centre * base_scale + offset;
                                let local_geom = rostudio_core::fbx::Geometry {
                                    positions: geom
                                        .positions
                                        .iter()
                                        .map(|pt| if pt.is_finite() { (*pt - centre) * base_scale } else { Vec3::ZERO })
                                        .collect(),
                                    normals: geom
                                        .normals
                                        .iter()
                                        .map(|n| {
                                            if n.is_finite() && n.length_squared() > 1e-12 {
                                                n.normalize()
                                            } else {
                                                Vec3::Y
                                            }
                                        })
                                        .collect(),
                                    uvs: geom.uvs.clone(),
                                };
                                let mesh_uri = format!("rbxtemp://rostudio/import/fbx/{import_id}/{idx}");
                                let mesh_blob = if let Some(skin) = &node.skin {
                                    let scaled = rostudio_core::fbx::FbxSkin {
                                        bones: skin
                                            .bones
                                            .iter()
                                            .map(|b| rostudio_core::fbx::FbxBone {
                                                name: b.name.clone(),
                                                parent: b.parent,
                                                rot: b.rot,
                                                pos: (b.pos - centre) * base_scale,
                                            })
                                            .collect(),
                                        corner_bones: skin.corner_bones.clone(),
                                        corner_weights: skin.corner_weights.clone(),
                                    };
                                    rostudio_core::fbx::mesh_v4_skinned(&local_geom, &scaled)
                                } else {
                                    rostudio_core::fbx::mesh_v2(&local_geom)
                                };
                                rostudio_core::assets::register_generated(&mesh_uri, mesh_blob);

                                let fallback_rgb = if node.texture.is_some() {
                                    [1.0, 1.0, 1.0]
                                } else {
                                    [163.0 / 255.0, 162.0 / 255.0, 165.0 / 255.0]
                                };
                                let mut builder = InstanceBuilder::new("MeshPart")
                                    .with_name(node.name.clone())
                                    .with_property("MeshId", Variant::ContentId(mesh_uri.clone().into()))
                                    .with_property("MeshContent", Variant::Content(Content::from_uri(mesh_uri)))
                                    .with_property("Size", Vector3::new(size.x, size.y, size.z))
                                    .with_property("InitialSize", Vector3::new(size.x, size.y, size.z))
                                    .with_property("MeshSize", Vector3::new(size.x, size.y, size.z))
                                    .with_property(
                                        "CFrame",
                                        CFrame::new(
                                            Vector3::new(world_pos.x, world_pos.y, world_pos.z),
                                            Matrix3::identity(),
                                        ),
                                    )
                                    .with_property("Color", to_color3u8(node.color.unwrap_or(fallback_rgb)))
                                    .with_property("Anchored", anchored);
                                let mut diffuse_uri = None;
                                if let Some((_, tex_data)) = &node.texture {
                                    let uri = register_texture("fbx", tex_data);
                                    diffuse_uri = Some(uri.clone());
                                    builder = builder
                                        .with_property("TextureID", Variant::ContentId(uri.clone().into()))
                                        .with_property("TextureContent", Variant::Content(Content::from_uri(uri)));
                                }
                                let part_ref = self.game.doc.insert(parent_ref, builder);

                                let has_pbr_maps = node.normal_texture.is_some()
                                    || node.roughness_texture.is_some()
                                    || node.metalness_texture.is_some()
                                    || node.emissive_texture.is_some();
                                if import_pbr && has_pbr_maps {
                                    let mut sa = InstanceBuilder::new("SurfaceAppearance").with_name("SurfaceAppearance");
                                    if let Some(cid) = &diffuse_uri {
                                        sa = sa
                                            .with_property("ColorMap", Variant::ContentId(cid.clone().into()))
                                            .with_property("ColorMapContent", Variant::Content(Content::from_uri(cid.clone())));
                                    }
                                    if let Some(rgb) = node.color {
                                        sa = sa.with_property("Color", Color3::new(rgb[0], rgb[1], rgb[2]));
                                    }
                                    if let Some((_, norm)) = &node.normal_texture {
                                        let uri = register_texture("fbx_n", norm);
                                        sa = sa
                                            .with_property("NormalMap", Variant::ContentId(uri.clone().into()))
                                            .with_property("NormalMapContent", Variant::Content(Content::from_uri(uri)));
                                    }
                                    if let Some((_, rough)) = &node.roughness_texture {
                                        let uri = register_texture("fbx_r", rough);
                                        sa = sa
                                            .with_property("RoughnessMap", Variant::ContentId(uri.clone().into()))
                                            .with_property("RoughnessMapContent", Variant::Content(Content::from_uri(uri)));
                                    }
                                    if let Some((_, metal)) = &node.metalness_texture {
                                        let uri = register_texture("fbx_m", metal);
                                        sa = sa
                                            .with_property("MetalnessMap", Variant::ContentId(uri.clone().into()))
                                            .with_property("MetalnessMapContent", Variant::Content(Content::from_uri(uri)));
                                    }
                                    if let Some((_, em)) = &node.emissive_texture {
                                        let uri = register_texture("fbx_e", em);
                                        sa = sa
                                            .with_property("EmissiveMaskContent", Variant::Content(Content::from_uri(uri)))
                                            .with_property("EmissiveTint", Variant::Color3(Color3::new(1.0, 1.0, 1.0)))
                                            .with_property("EmissiveStrength", Variant::Float32(1.0));
                                    }
                                    let _ = self.game.doc.insert(part_ref, sa);
                                }

                                if let Some(skin) = &node.skin {
                                    let bone_list: Vec<_> = skin
                                        .bones
                                        .iter()
                                        .map(|b| (b.name.clone(), b.parent, b.rot, b.pos))
                                        .collect();
                                    let shared_root = (!bone_list.is_empty()).then(|| {
                                        rig_roots.iter().find_map(|(pm, rp, map)| {
                                            (*pm == parent_ref && bones_match_map(&bone_list, map)).then_some(*rp)
                                        })
                                    }).flatten();
                                    if let Some(root_part) = shared_root {
                                        let _ = self.game.doc.insert(
                                            part_ref,
                                            InstanceBuilder::new("WeldConstraint")
                                                .with_name("RigWeld")
                                                .with_property("Part0", Variant::Ref(root_part))
                                                .with_property("Part1", Variant::Ref(part_ref))
                                                .with_property("Enabled", Variant::Bool(true)),
                                        );
                                    } else {
                                        spawn_bone_tree(
                                            &mut self.game.doc,
                                            part_ref,
                                            centre,
                                            Vec3::splat(base_scale),
                                            &bone_list,
                                        );
                                        if !bone_list.is_empty() {
                                            let mut bone_map = HashMap::with_capacity(bone_list.len());
                                            for (bname, _, brot, bpos) in &bone_list {
                                                bone_map.entry(bname.clone()).or_insert((*bpos, *brot));
                                            }
                                            rig_roots.push((parent_ref, part_ref, bone_map));
                                        }
                                    }
                                }
                                Some(part_ref)
                            }
                            _ if node.is_bone || (!subtree_has_mesh[idx] && subtree_has_bone[idx]) => None,
                            _ => Some(
                                self.game
                                    .doc
                                    .insert(parent_ref, InstanceBuilder::new("Model").with_name(node.name.clone())),
                            ),
                        };
                        node_refs.push(inserted_ref);
                    }

                    rostudio_core::assets::bump_mesh_generation();
                    let mut anim_count = 0usize;
                    if any_skinned {
                        let ac = self.game.doc.insert(
                            root_model,
                            InstanceBuilder::new("AnimationController").with_name("AnimationController"),
                        );
                        let _ = self.game.doc.insert(ac, InstanceBuilder::new("Animator").with_name("Animator"));
                        anim_count = self.import_embedded_animations_into(
                            root_model,
                            &raw_bytes,
                            path.parent(),
                            "fbx",
                            &asset_stem,
                        );
                    }
                    self.explorer.expanded.insert(parent);
                    self.explorer.expanded.insert(root_model);
                    self.select(vec![root_model]);
                    let kind = if any_skinned { "FBX rig" } else { "FBX" };
                    if anim_count > 0 {
                        self.info(format!(
                            "Imported {kind} ({mesh_count} mesh(es), {anim_count} animation(s)) from {}",
                            path.display()
                        ));
                    } else {
                        self.info(format!(
                            "Imported {kind} ({mesh_count} mesh(es)) from {}",
                            path.display()
                        ));
                    }
                    self.start.visible = false;
                }
                Err(err) => self.show_import_error(
                    "FBX Import Failed",
                    format!("Could not import FBX {}: {err}", path.display()),
                ),
            },

            "glb" | "gltf" | "zip" | "stl" | "ply" => {
                let (fmt_label, uri_prefix) = match fmt {
                    "stl" => ("STL", "stl"),
                    "ply" => ("PLY", "ply"),
                    _ => ("glTF", "gltf"),
                };
                let parsed = match fmt {
                    "zip" => crate::export_3d::parse_zip_gltf(&raw_bytes),
                    "stl" => crate::export_3d::parse_stl(&path, &raw_bytes),
                    "ply" => crate::export_3d::parse_ply(&path, &raw_bytes),
                    _ => crate::export_3d::parse_gltf(&path, &raw_bytes),
                };
                match parsed {
                    Ok(meshes) => {
                        let (mut lo_all, mut hi_all) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                        let mut any_skinned = false;
                        for mesh in &meshes {
                            any_skinned |= mesh.skin.is_some();
                            for pt in &mesh.positions {
                                if pt.is_finite() {
                                    lo_all = lo_all.min(*pt);
                                    hi_all = hi_all.max(*pt);
                                }
                            }
                        }
                        if !lo_all.is_finite() || !hi_all.is_finite() || lo_all.x > hi_all.x {
                            self.show_import_error(
                                format!("{fmt_label} Import Failed"),
                                format!(
                                    "{fmt_label} file {} contains no finite triangle geometry",
                                    path.display()
                                ),
                            );
                            return;
                        }

                        // Normalize centimeter-baked microscopic models when importing at 1.0 scale.
                        let max_dim = (hi_all - lo_all).max_element();
                        let effective_scale = if (base_scale - 1.0).abs() < 1e-4 && max_dim > 1e-6 && max_dim < 0.25 {
                            (6.0 / max_dim).clamp(1.0, 200.0)
                        } else {
                            base_scale
                        };
                        let offset = compute_offset(lo_all, hi_all, effective_scale);

                        let container = (meshes.len() > 1 || any_skinned).then(|| {
                            self.game
                                .doc
                                .insert(parent, InstanceBuilder::new("Model").with_name(&asset_stem))
                        });
                        let dest_parent = container.unwrap_or(parent);
                        let can_share_rig = container.is_some();
                        let mut rig_roots: Vec<(Ref, HashMap<String, (Vec3, glam::Mat3)>)> = Vec::new();
                        let mut created_parts = Vec::new();

                        for (idx, mesh) in meshes.iter().enumerate() {
                            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                            for pt in &mesh.positions {
                                if pt.is_finite() {
                                    lo = lo.min(*pt);
                                    hi = hi.max(*pt);
                                }
                            }
                            if !lo.is_finite() || !hi.is_finite() || lo.x > hi.x {
                                continue;
                            }
                            let size = ((hi - lo) * effective_scale).max(Vec3::splat(0.001));
                            let centre = (hi + lo) * 0.5;
                            let world_pos = centre * effective_scale + offset;
                            let local_verts: Vec<Vec3> = mesh
                                .positions
                                .iter()
                                .map(|pt| (*pt - centre) * effective_scale)
                                .collect();
                            let mesh_uri = format!("rbxtemp://rostudio/import/{uri_prefix}/{import_id}/{idx}");
                            let mesh_blob = if let Some(skin) = &mesh.skin {
                                let scaled = crate::export_3d::ImportedSkin {
                                    bones: skin
                                        .bones
                                        .iter()
                                        .map(|b| crate::export_3d::ImportedBone {
                                            name: b.name.clone(),
                                            parent: b.parent,
                                            rot: b.rot,
                                            pos: (b.pos - centre) * effective_scale,
                                            local_rot: b.local_rot,
                                            local_pos: b.local_pos * effective_scale,
                                        })
                                        .collect(),
                                    corner_bones: skin.corner_bones.clone(),
                                    corner_weights: skin.corner_weights.clone(),
                                };
                                crate::export_3d::mesh_data_to_v4_skinned(
                                    &local_verts,
                                    &mesh.normals,
                                    &mesh.uvs,
                                    &mesh.colors,
                                    &scaled,
                                )
                            } else {
                                crate::export_3d::mesh_data_to_v2_colored(
                                    &local_verts,
                                    &mesh.normals,
                                    &mesh.uvs,
                                    &mesh.colors,
                                )
                            };
                            rostudio_core::assets::register_generated(&mesh_uri, mesh_blob);

                            let fallback_rgb = if mesh.texture.is_some() || !mesh.colors.is_empty() {
                                [1.0, 1.0, 1.0]
                            } else {
                                [163.0 / 255.0, 162.0 / 255.0, 165.0 / 255.0]
                            };
                            let mut builder = InstanceBuilder::new("MeshPart")
                                .with_name(mesh.name.clone())
                                .with_property("MeshId", Variant::ContentId(mesh_uri.clone().into()))
                                .with_property("MeshContent", Variant::Content(Content::from_uri(mesh_uri)))
                                .with_property("Size", Vector3::new(size.x, size.y, size.z))
                                .with_property("InitialSize", Vector3::new(size.x, size.y, size.z))
                                .with_property("MeshSize", Vector3::new(size.x, size.y, size.z))
                                .with_property(
                                    "CFrame",
                                    CFrame::new(
                                        Vector3::new(world_pos.x, world_pos.y, world_pos.z),
                                        Matrix3::identity(),
                                    ),
                                )
                                .with_property("Color", to_color3u8(mesh.color.unwrap_or(fallback_rgb)))
                                .with_property("Anchored", anchored);
                            if mesh.double_sided {
                                builder = builder.with_property("DoubleSided", Variant::Bool(true));
                            }
                            if mesh.alpha < 0.999 {
                                builder = builder.with_property("Transparency", (1.0 - mesh.alpha).clamp(0.0, 1.0));
                            }
                            let mut diffuse_uri = None;
                            if let Some(tex) = &mesh.texture {
                                let uri = register_texture("gltf", tex);
                                diffuse_uri = Some(uri.clone());
                                builder = builder
                                    .with_property("TextureID", Variant::ContentId(uri.clone().into()))
                                    .with_property("TextureContent", Variant::Content(Content::from_uri(uri)));
                            }
                            let part_ref = self.game.doc.insert(dest_parent, builder);

                            if let Some(skin) = &mesh.skin {
                                let bone_list: Vec<_> = skin
                                    .bones
                                    .iter()
                                    .map(|b| (b.name.clone(), b.parent, b.rot, b.pos))
                                    .collect();
                                let shared_root = (can_share_rig && !bone_list.is_empty()).then(|| {
                                    rig_roots.iter().find_map(|(rp, map)| {
                                        bones_match_map(&bone_list, map).then_some(*rp)
                                    })
                                }).flatten();
                                if let Some(root_part) = shared_root {
                                    let _ = self.game.doc.insert(
                                        part_ref,
                                        InstanceBuilder::new("WeldConstraint")
                                            .with_name("RigWeld")
                                            .with_property("Part0", Variant::Ref(root_part))
                                            .with_property("Part1", Variant::Ref(part_ref))
                                            .with_property("Enabled", Variant::Bool(true)),
                                    );
                                } else {
                                    spawn_bone_tree(
                                        &mut self.game.doc,
                                        part_ref,
                                        centre,
                                        Vec3::splat(effective_scale),
                                        &bone_list,
                                    );
                                    if can_share_rig && !bone_list.is_empty() {
                                        let mut bone_map = HashMap::with_capacity(bone_list.len());
                                        for (bname, _, brot, bpos) in &bone_list {
                                            bone_map.entry(bname.clone()).or_insert((*bpos, *brot));
                                        }
                                        rig_roots.push((part_ref, bone_map));
                                    }
                                }
                            }

                            let non_opaque = !matches!(mesh.alpha_mode, crate::export_3d::GltfAlphaMode::Opaque);
                            let needs_surface = mesh.normal_texture.is_some()
                                || mesh.metallic_roughness_texture.is_some()
                                || mesh.emissive_texture.is_some()
                                || (non_opaque && diffuse_uri.is_some());
                            if import_pbr && needs_surface {
                                let mut sa = InstanceBuilder::new("SurfaceAppearance")
                                    .with_name("SurfaceAppearance")
                                    .with_property(
                                        "AlphaMode",
                                        Variant::Enum(rbx_types::Enum::from_u32(u32::from(non_opaque))),
                                    );
                                if let Some(cid) = &diffuse_uri {
                                    sa = sa
                                        .with_property("ColorMap", Variant::ContentId(cid.clone().into()))
                                        .with_property("ColorMapContent", Variant::Content(Content::from_uri(cid.clone())));
                                }
                                if let Some(rgb) = mesh.color {
                                    sa = sa.with_property("Color", Color3::new(rgb[0], rgb[1], rgb[2]));
                                }
                                if let Some(norm) = &mesh.normal_texture {
                                    let uri = register_texture("gltf_n", norm);
                                    sa = sa
                                        .with_property("NormalMap", Variant::ContentId(uri.clone().into()))
                                        .with_property("NormalMapContent", Variant::Content(Content::from_uri(uri)));
                                }
                                if let Some(mr_bytes) = &mesh.metallic_roughness_texture {
                                    let key = (
                                        *blake3::hash(mr_bytes).as_bytes(),
                                        mesh.metallic_factor.to_bits(),
                                        mesh.roughness_factor.to_bits(),
                                    );
                                    let split = split_mr_cache.entry(key).or_insert_with(|| {
                                        crate::import_studio::split_gltf_metallic_roughness_with_factors(
                                            mr_bytes,
                                            mesh.metallic_factor,
                                            mesh.roughness_factor,
                                        )
                                        .map(|(r_png, m_png)| {
                                            (
                                                register_texture("gltf_r", &r_png),
                                                register_texture("gltf_m", &m_png),
                                            )
                                        })
                                    });
                                    if let Some((r_uri, m_uri)) = split.clone() {
                                        sa = sa
                                            .with_property("RoughnessMap", Variant::ContentId(r_uri.clone().into()))
                                            .with_property("RoughnessMapContent", Variant::Content(Content::from_uri(r_uri)))
                                            .with_property("MetalnessMap", Variant::ContentId(m_uri.clone().into()))
                                            .with_property("MetalnessMapContent", Variant::Content(Content::from_uri(m_uri)));
                                    }
                                }
                                if let Some(em) = &mesh.emissive_texture {
                                    let uri = register_texture("gltf_e", em);
                                    sa = sa
                                        .with_property("EmissiveMaskContent", Variant::Content(Content::from_uri(uri)))
                                        .with_property(
                                            "EmissiveTint",
                                            Color3::new(
                                                mesh.emissive_factor[0],
                                                mesh.emissive_factor[1],
                                                mesh.emissive_factor[2],
                                            ),
                                        )
                                        .with_property("EmissiveStrength", mesh.emissive_strength.max(0.0));
                                }
                                let _ = self.game.doc.insert(part_ref, sa);
                            }
                            created_parts.push(part_ref);
                        }

                        let mut anim_count = 0usize;
                        if any_skinned {
                            if let Some(model_ref) = container {
                                let ac = self.game.doc.insert(
                                    model_ref,
                                    InstanceBuilder::new("AnimationController").with_name("AnimationController"),
                                );
                                let _ = self.game.doc.insert(ac, InstanceBuilder::new("Animator").with_name("Animator"));
                                anim_count = self.import_embedded_animations_into(
                                    model_ref,
                                    &raw_bytes,
                                    path.parent(),
                                    fmt,
                                    &asset_stem,
                                );
                            }
                        }

                        rostudio_core::assets::bump_mesh_generation();
                        self.explorer.expanded.insert(parent);
                        let part_count = created_parts.len();
                        if let Some(model_ref) = container {
                            self.explorer.expanded.insert(model_ref);
                            self.select(vec![model_ref]);
                        } else {
                            self.select(created_parts);
                        }
                        let kind = if any_skinned {
                            format!("{fmt_label} rig")
                        } else {
                            fmt_label.to_string()
                        };
                        if anim_count > 0 {
                            self.info(format!(
                                "Imported {part_count} {kind} mesh(es) and {anim_count} animation(s) from {}",
                                path.display()
                            ));
                        } else {
                            self.info(format!(
                                "Imported {part_count} {kind} mesh(es) from {}",
                                path.display()
                            ));
                        }
                        self.start.visible = false;
                    }
                    Err(err) => self.show_import_error(
                        format!("{fmt_label} Import Failed"),
                        format!("Could not import {fmt_label} {}: {err}", path.display()),
                    ),
                }
            }

            _ => self.show_import_error(
                "3D Import Failed",
                format!("Unsupported 3D model format: {}", path.display()),
            ),
        }
    }

    /// Opens the RoStudio configuration folder in the system file manager,
    /// falling back to the built-in viewer on Android or when spawning fails.
    pub fn open_configs_action(&mut self) {
        let config_dir = rostudio_core::paths::config().join("rostudio");
        let _ = std::fs::create_dir_all(&config_dir);
        #[cfg(target_os = "android")]
        {
            self.configs_window_open = true;
        }
        #[cfg(not(target_os = "android"))]
        {
            if std::env::var_os("ROSTUDIO_NO_OPEN").is_some() {
                self.configs_window_open = true;
                return;
            }
            let cmd = if cfg!(windows) {
                "explorer"
            } else if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            if std::process::Command::new(cmd).arg(&config_dir).spawn().is_err() {
                self.configs_window_open = true;
            }
        }
    }

    /// In-app configuration directory viewer (File > Open Configs).
    pub fn configs_window_ui(&mut self, ctx: &egui::Context) {
        if !self.configs_window_open {
            return;
        }
        let config_dir = rostudio_core::paths::config().join("rostudio");
        let bounds = ctx.content_rect();
        let size = egui::vec2(
            (bounds.width() - 32.0).clamp(300.0, 500.0),
            (bounds.height() - 28.0).clamp(220.0, 420.0),
        );
        let pal = theme::current();
        let mut keep_open = true;
        let mut dismissed = false;

        egui::Window::new("Config Files")
            .order(egui::Order::Foreground)
            .open(&mut keep_open)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .resizable(false)
            .constrain_to(bounds.shrink(8.0))
            .fixed_size(size)
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(pal.chrome)
                    .stroke(egui::Stroke::new(1.0, pal.divider))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(12)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().interact_size.y = ui.spacing().interact_size.y.max(26.0);
                let body_h = (ui.available_height() - 44.0).max(100.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(body_h)
                    .show(ui, |ui| {
                        let card_frame = egui::Frame::new()
                            .fill(pal.canvas)
                            .stroke(egui::Stroke::new(1.0, pal.divider))
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::same(8));
                        card_frame.show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Folder:").strong());
                                let path_str = config_dir.display().to_string();
                                ui.label(RichText::new(&path_str).color(pal.text_dim));
                                if ui
                                    .add(egui::Button::new("Copy Path").min_size(egui::vec2(68.0, 24.0)))
                                    .clicked()
                                {
                                    ctx.copy_text(path_str);
                                }
                            });
                        });

                        ui.add_space(8.0);
                        let mut rows: Vec<(String, u64, bool)> = std::fs::read_dir(&config_dir)
                            .into_iter()
                            .flatten()
                            .flatten()
                            .map(|entry| {
                                let name = entry.file_name().to_string_lossy().into_owned();
                                let meta = entry.metadata().ok();
                                let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
                                let bytes = meta.map_or(0, |m| m.len());
                                (name, bytes, is_dir)
                            })
                            .collect();
                        rows.sort_by(|a, b| a.0.cmp(&b.0));

                        if rows.is_empty() {
                            ui.label(RichText::new("No config files created yet.").color(pal.text_dim));
                        } else {
                            card_frame.show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                egui::Grid::new("configs_list")
                                    .num_columns(2)
                                    .spacing([16.0, 6.0])
                                    .striped(true)
                                    .show(ui, |ui| {
                                        ui.strong("Name");
                                        ui.strong("Size");
                                        ui.end_row();
                                        for (name, bytes, is_dir) in rows {
                                            ui.label(if is_dir { format!("{name}/") } else { name });
                                            let size_text = if is_dir {
                                                "folder".to_string()
                                            } else if bytes >= 1024 {
                                                format!("{:.1} KB", bytes as f64 / 1024.0)
                                            } else {
                                                format!("{bytes} B")
                                            };
                                            ui.label(RichText::new(size_text).color(pal.text_dim));
                                            ui.end_row();
                                        }
                                    });
                            });
                        }
                    });

                ui.separator();
                ui.add_space(4.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let done_btn = egui::Button::new(
                        RichText::new("Done").strong().color(pal.text_on_accent),
                    )
                    .fill(pal.accent)
                    .min_size(egui::vec2(76.0, 28.0));
                    if ui.add(done_btn).clicked()
                        || ui.add(egui::Button::new("Close").min_size(egui::vec2(72.0, 28.0))).clicked()
                    {
                        dismissed = true;
                    }
                });
            });

        self.configs_window_open = keep_open && !dismissed;
    }

    /// Experimental and platform feature toggles dialog (File > Beta Features).
    pub fn beta_features_ui(&mut self, ctx: &egui::Context) {
        if !self.beta_features_open {
            return;
        }
        use rostudio_core::rostudio_settings as settings;
        let bounds = ctx.content_rect();
        let size = egui::vec2(
            (bounds.width() - 32.0).clamp(300.0, 520.0),
            (bounds.height() - 28.0).clamp(220.0, 460.0),
        );
        let pal = theme::current();
        let mut keep_open = true;
        let mut dismissed = false;
        let mut restart_requested = false;

        egui::Window::new("Beta Features")
            .order(egui::Order::Foreground)
            .open(&mut keep_open)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .resizable(false)
            .constrain_to(bounds.shrink(8.0))
            .fixed_size(size)
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(pal.chrome)
                    .stroke(egui::Stroke::new(1.0, pal.divider))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(12)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().interact_size.y = ui.spacing().interact_size.y.max(26.0);
                let body_h = (ui.available_height() - 44.0).max(100.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(body_h)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "Opt-in experimental and platform features. Changes are saved automatically.",
                            )
                            .color(pal.text_dim)
                            .small(),
                        );
                        ui.add_space(8.0);

                        let toggle_row =
                            |ui: &mut egui::Ui, value: &mut bool, heading: &str, summary: &str| -> bool {
                                let mut toggled = false;
                                egui::Frame::new()
                                    .fill(pal.canvas)
                                    .stroke(egui::Stroke::new(1.0, pal.divider))
                                    .corner_radius(5.0)
                                    .inner_margin(egui::Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        toggled = ui
                                            .checkbox(value, RichText::new(heading).strong())
                                            .changed();
                                        ui.label(RichText::new(summary).small().color(pal.text_dim));
                                    });
                                ui.add_space(6.0);
                                toggled
                            };

                        let mut builtin = settings::builtin_plugins();
                        if toggle_row(
                            ui,
                            &mut builtin,
                            "Built-in Roblox Plugins (experimental)",
                            "Loads Roblox Studio's built-in plugins in Edit mode when installed. Requires restart.",
                        ) {
                            settings::set_bool("builtin_plugins", builtin);
                            self.beta_features_changed = true;
                        }

                        let mut core_scripts = settings::core_scripts();
                        if toggle_row(
                            ui,
                            &mut core_scripts,
                            "Roblox's CoreScripts",
                            "Runs Roblox's own CoreScripts (in-game chat, top bar, player list, escape menu) during Play.",
                        ) {
                            settings::set_bool("core_scripts", core_scripts);
                            self.beta_features_changed = true;
                        }

                        let mut floating = settings::mobile_floating_windows();
                        if toggle_row(
                            ui,
                            &mut floating,
                            "Mobile Floating Windows",
                            "Opens Explorer, Properties, Toolbox, and other panels as draggable floating windows over the viewport.",
                        ) {
                            settings::set_mobile_floating_windows(floating);
                            self.beta_features_changed = true;
                        }

                        let mut joystick = settings::joystick_enabled();
                        if toggle_row(
                            ui,
                            &mut joystick,
                            "On-Screen Movement Joystick",
                            "Shows a touch thumbstick in the viewport for camera and character movement.",
                        ) {
                            settings::set_joystick_enabled(joystick);
                            self.beta_features_changed = true;
                        }

                        let mut perf = settings::perf_overlay_enabled();
                        if toggle_row(
                            ui,
                            &mut perf,
                            "Performance Overlay",
                            "Shows a compact FPS, frame-time, 3D resolution scale, GPU, and memory HUD in the viewport.",
                        ) {
                            settings::set_perf_overlay_enabled(perf);
                            self.beta_features_changed = true;
                        }

                        let mut vsync = matches!(settings::performance_value("present"), "fifo" | "vsync");
                        if toggle_row(
                            ui,
                            &mut vsync,
                            "VSync",
                            "Synchronizes frame presentation to display refresh (AutoVsync) to prevent tearing. Turn off for uncapped AutoNoVsync / Immediate FPS.",
                        ) {
                            let default_mode = if cfg!(target_os = "android") {
                                "novsync"
                            } else {
                                "mailbox"
                            };
                            settings::set_choice(
                                "present",
                                if vsync { "fifo" } else { "novsync" },
                                default_mode,
                            );
                            eframe::egui_wgpu::winit::set_runtime_present_mode(
                                crate::offscreen::present_mode(false),
                            );
                            self.beta_features_changed = true;
                        }

                        let mut live_data = settings::live_data_now();
                        if toggle_row(
                            ui,
                            &mut live_data,
                            "Use Live DataStores",
                            "Reads and writes the place's real DataStores, MemoryStores, and Messaging during Play.",
                        ) {
                            settings::set_bool("live_data", live_data);
                            self.beta_features_changed = true;
                        }

                        if self.beta_features_changed {
                            egui::Frame::new()
                                .fill(pal.warning.gamma_multiply(0.18))
                                .stroke(egui::Stroke::new(1.0, pal.warning.gamma_multiply(0.65)))
                                .corner_radius(5.0)
                                .inner_margin(egui::Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal_wrapped(|ui| {
                                        ui.colored_label(
                                            pal.warning,
                                            "Restart rostudio for all beta feature changes to take effect.",
                                        );
                                        if ui
                                            .add(egui::Button::new("Restart Now").min_size(egui::vec2(88.0, 26.0)))
                                            .clicked()
                                        {
                                            restart_requested = true;
                                        }
                                    });
                                });
                        }
                    });

                ui.separator();
                ui.add_space(4.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save_btn = egui::Button::new(
                        RichText::new("Save").strong().color(pal.text_on_accent),
                    )
                    .fill(pal.accent)
                    .min_size(egui::vec2(76.0, 28.0));
                    if ui.add(save_btn).clicked()
                        || ui.add(egui::Button::new("Cancel").min_size(egui::vec2(72.0, 28.0))).clicked()
                    {
                        dismissed = true;
                    }
                });
            });

        self.beta_features_open = keep_open && !dismissed;
        if restart_requested {
            self.request(PendingAction::Restart);
        }
    }

    pub fn select(&mut self, refs: Vec<Ref>) {
        self.game.doc.selection = refs;
    }

    /// Whenever the selection changes (viewport click, undo/redo, paste,
    /// Explorer…), expand the ancestors of every selected object and scroll
    /// the newest one into view.
    fn sync_explorer_to_selection(&mut self) {
        if self.game.doc.selection == self.last_selection {
            return;
        }
        if std::env::var_os("ROSTUDIO_PICK_TRACE").is_some() {
            eprintln!("[pick selection] {:?}", self.game.doc.selection.iter().map(|r| self.game.doc.dom.get_by_ref(*r).map(|i| (&i.name, &i.class))).collect::<Vec<_>>());
        }
        let last_added = self.game.doc.selection.iter().rev().find(|r| !self.last_selection.contains(r));
        for &r in &self.game.doc.selection {
            self.explorer.expand_ancestors(&self.game.doc, r);
        }
        if let Some(&r) = last_added.or(self.game.doc.selection.last()) {
            self.explorer.scroll_to = Some(r);
        }
        self.last_selection = self.game.doc.selection.clone();
    }

    pub fn undo(&mut self) {
        match self.game.doc.undo() {
            Some(l) => self.info(format!("Undo: {l}")),
            None => self.warn("Nothing to undo"),
        }
    }

    pub fn redo(&mut self) {
        match self.game.doc.redo() {
            Some(l) => self.info(format!("Redo: {l}")),
            None => self.warn("Nothing to redo"),
        }
    }

    pub fn copy(&mut self) -> bool {
        match self.game.doc.copy(&self.game.doc.selection.clone()) {
            Some(bytes) => {
                self.clipboard = Some(bytes);
                true
            }
            None => false,
        }
    }

    pub fn cut(&mut self) {
        if self.copy() {
            let sel = self.game.doc.selection.clone();
            self.game.doc.remove(&sel);
        }
    }

    /// Paste goes next to the selection (or into it with `into`), else Workspace.
    fn paste_target(&self, into: bool) -> Ref {
        match self.game.doc.selection.first() {
            Some(&r) if into => r,
            Some(&r) => self.game
                .doc
                .dom
                .get_by_ref(r)
                .map(|i| i.parent())
                .filter(|p| p.is_some())
                .unwrap_or(self.game.doc.default_parent()),
            None => self.game.doc.default_parent(),
        }
    }

    pub fn paste(&mut self, into: bool) {
        let Some(bytes) = self.clipboard.clone() else {
            self.warn("Clipboard is empty");
            return;
        };
        let parent = self.paste_target(into);
        let refs = self.game.doc.paste(&bytes, parent, "Paste");
        self.select(refs);
    }

    pub fn duplicate(&mut self) {
        let sel = self.game.doc.selection.clone();
        // Commit the motion so far before Duplicate's own undo step. Keep the
        // pointer geometry, but transfer the active targets to the copies.
        let free = self.part_drag.clone();
        let handle = self.drag.clone();
        self.finish_part_drag();
        self.finish_drag();
        self.finish_gui_2d_drag();
        let roots: Vec<_> = self.game.doc.top_level(&sel).into_iter()
            .filter(|r| self.game.doc.can_edit_structure(*r)).collect();
        let refs = self.game.doc.duplicate(&sel);
        self.part_drag = free;
        self.drag = handle;
        if !refs.is_empty() {
            let mut map = std::collections::HashMap::new();
            let mut pending: Vec<_> = roots.into_iter().zip(refs.iter().copied()).collect();
            while let Some((old, new)) = pending.pop() {
                map.insert(old, new);
                if let (Some(a), Some(b)) = (self.game.doc.dom.get_by_ref(old), self.game.doc.dom.get_by_ref(new)) {
                    pending.extend(a.children().iter().copied().zip(b.children().iter().copied()));
                }
            }
            self.duplicate_part_drag(&map);
            self.duplicate_handle_drag(&map);
            self.select(refs);
        }
    }

    pub fn delete(&mut self) {
        let sel = self.game.doc.selection.clone();
        let mut cleared_terrain = false;
        for &r in &sel {
            if self.game.doc.class_of(r).as_deref() == Some("Terrain") {
                let before = self.game.doc.prop(r, "SmoothGrid");
                let empty = rbx_types::Variant::BinaryString(
                    rbx_types::BinaryString::from(rostudio_core::terrain::Voxels::empty().encode()),
                );
                if let Some(inst) = self.game.doc.dom.get_by_ref_mut(r) {
                    inst.properties.insert(rbx_dom_weak::ustr("SmoothGrid"), empty.clone());
                }
                self.game.doc.record_props(
                    "Clear Terrain",
                    vec![(r, rbx_dom_weak::ustr("SmoothGrid"), before, empty)],
                );
                self.game.terrain_brushed = None;
                self.game.terrain_drawn = None;
                self.game.scene.terrain_dirty = true;
                cleared_terrain = true;
            }
        }
        let n = self.game.doc.remove(&sel);
        if cleared_terrain {
            self.info("Cleared Terrain voxels (Terrain itself is a locked Workspace singleton)");
        } else if n == 0 && !sel.is_empty() {
            self.warn("Services and the root cannot be deleted");
        }
    }

    pub fn group(&mut self) {
        let sel = self.game.doc.selection.clone();
        if let Some(m) = self.game.doc.group(&sel) {
            self.select(vec![m]);
        }
    }

    pub fn ungroup(&mut self) {
        let sel = self.game.doc.selection.clone();
        let refs = self.game.doc.ungroup(&sel);
        if !refs.is_empty() {
            self.select(refs);
        }
    }

    /// Inserts a new part in front of the camera, on top of whatever is there.
    pub fn insert_part(&mut self, mesh: MeshKind) {
        let (class, shape) = match mesh {
            MeshKind::Block => ("Part", 1),
            MeshKind::Ball => ("Part", 0),
            MeshKind::Cylinder => ("Part", 2),
            MeshKind::Wedge => ("WedgePart", 1),
            MeshKind::CornerWedge => ("CornerWedgePart", 1),
        };
        let mut size = Vec3::from(mech::NEW_PART_SIZE);
        if mesh == MeshKind::Ball {
            size = Vec3::splat(2.0);
        } else if mesh == MeshKind::Cylinder {
            size = Vec3::new(2.0, 2.0, 2.0);
        }
        let pos = self.spawn_point(size);
        let mut b = doc::new_part(
            if class == "Part" { "Part" } else { class },
            shape,
            pos,
            size,
            mech::NEW_PART_COLOR,
        );
        if class != "Part" {
            b = b.with_class(class);
        }
        let parent = self.game.doc.default_parent();
        let r = self.game.doc.insert(parent, b);
        self.select(vec![r]);
    }

    /// Where a new part lands: the point under the screen centre, snapped.
    pub(crate) fn spawn_point(&mut self, size: Vec3) -> Vec3 {
        self.game.scene.sync(&mut self.game.doc);
        let rect = if self.game.viewport_rect.is_positive() {
            self.game.viewport_rect
        } else {
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))
        };
        let ray = self.game.cam.ray(rect, rect.center());
        let mut best: Option<f32> = None;
        for p in &self.game.scene.parts {
            if let Some(t) = ray.hit_obb(&p.xf, p.size) {
                if best.is_none_or(|b| t < b) {
                    best = Some(t);
                }
            }
        }
        let hit = match best {
            Some(t) if t < 500.0 => ray.at(t),
            _ => ray
                .hit_plane(Vec3::ZERO, Vec3::Y)
                .filter(|t| *t < 500.0)
                .map(|t| ray.at(t))
                .unwrap_or(self.game.cam.pos + self.game.cam.forward() * 20.0),
        };
        let snap = |v: f32| rostudio_core::math::snap(v, if self.game.snap_move { self.game.move_inc } else { 0.0 });
        Vec3::new(snap(hit.x), hit.y + size.y / 2.0, snap(hit.z))
    }

    pub fn insert_class(&mut self, class: &str, mut parent: Ref) {
        // Clouds only render when parented under Workspace.Terrain (Roblox Studio behavior).
        if class == "Clouds" {
            let pclass = self.game.doc.class_of(parent);
            if matches!(pclass.as_deref(), Some("Lighting" | "Workspace" | "DataModel")) {
                let root = self.game.doc.dom.root_ref();
                if let Some(ws) = self.game.doc.find_child(root, "Workspace") {
                    if let Some(terrain) = self.game.doc.find_child(ws, "Terrain") {
                        parent = terrain;
                        self.info("Inserted Clouds under Workspace.Terrain (required for rendering)");
                    }
                }
            }
        }
        // PointLight / SpotLight / SurfaceLight only emit light when parented
        // under a BasePart or Attachment. If inserted elsewhere, create a small
        // anchored host Part at the spawn point and parent the light inside it.
        if matches!(class, "PointLight" | "SpotLight" | "SurfaceLight") {
            let pclass = self.game.doc.class_of(parent);
            let valid_parent = pclass
                .as_deref()
                .is_some_and(|c| doc::is_a(c, "BasePart") || c == "Attachment");
            if !valid_parent {
                let ws = self.game.doc.default_parent();
                let mut in_workspace = parent == ws;
                if !in_workspace {
                    let mut cur = parent;
                    while let Some(inst) = self.game.doc.dom.get_by_ref(cur) {
                        let p = inst.parent();
                        if p == ws {
                            in_workspace = true;
                            break;
                        }
                        if p.is_none() || p == self.game.doc.dom.root_ref() {
                            break;
                        }
                        cur = p;
                    }
                }
                let host_parent = if in_workspace { parent } else { ws };
                let host_size = Vec3::splat(2.0);
                let host_pos = self.spawn_point(host_size);
                let host_part = InstanceBuilder::new("Part")
                    .with_name(format!("{class}Part"))
                    .with_property("Anchored", true)
                    .with_property(
                        "Size",
                        rbx_dom_weak::types::Vector3::new(host_size.x, host_size.y, host_size.z),
                    )
                    .with_property(
                        "CFrame",
                        rbx_dom_weak::types::CFrame::new(
                            rostudio_core::math::rv3(host_pos),
                            rbx_dom_weak::types::Matrix3::identity(),
                        ),
                    );
                let host_ref = self.game.doc.insert(host_parent, host_part);
                self.explorer.expanded.insert(host_parent);
                self.explorer.expanded.insert(host_ref);
                parent = host_ref;
                self.info(format!(
                    "Inserted {class} inside a new Part (lights require a Part or Attachment parent)"
                ));
            }
        }
        if class == "Part" {
            self.insert_part(MeshKind::Block);
            if parent != self.game.doc.default_parent() {
                let sel = self.game.doc.selection.clone();
                self.game.doc.reparent(&sel, parent);
            }
            return;
        }
        // Studio's Insert Object names it as its constructor does (a
        // SpecialMesh "Mesh", a StringValue "Value").
        let mut b = InstanceBuilder::new(class).with_name(doc::default_instance_name(class));
        if doc::is_a(class, "BasePart") {
            let size = Vec3::from(mech::NEW_PART_SIZE);
            let pos = self.spawn_point(size);
            b = b
                .with_property("Anchored", true)
                .with_property(
                    "Size",
                    rbx_dom_weak::types::Vector3::new(size.x, size.y, size.z),
                )
                .with_property(
                    "CFrame",
                    rbx_dom_weak::types::CFrame::new(
                        rostudio_core::math::rv3(pos),
                        rbx_dom_weak::types::Matrix3::identity(),
                    ),
                );
        }
        if matches!(class, "Script" | "LocalScript" | "ModuleScript") {
            let src = if class == "ModuleScript" {
                "local module = {}\n\nreturn module\n"
            } else {
                "print(\"Hello world!\")\n"
            };
            b = b
                .with_property("Source", src.to_string())
                .with_property("ScriptGuid", rostudio_core::doc::new_script_guid());
        }
        match class {
            "ScreenGui" => {
                b = b.with_property("ZIndexBehavior", rbx_dom_weak::types::Enum::from_u32(1));
            }
            "BillboardGui" => {
                use rbx_dom_weak::types::{Enum, UDim, UDim2};
                b = b
                    .with_property("LightInfluence", 0.0f32)
                    .with_property("Brightness", 1.0f32)
                    .with_property("ZIndexBehavior", Enum::from_u32(1))
                    .with_property("ClipsDescendants", false)
                    .with_property("Enabled", true)
                    .with_property("Size", UDim2::new(UDim::new(0.0, 200), UDim::new(0.0, 50)));
            }
            "SurfaceGui" => {
                use rbx_dom_weak::types::{Enum, Vector2};
                b = b
                    .with_property("SizingMode", Enum::from_u32(1))
                    .with_property("PixelsPerStud", 50.0f32)
                    .with_property("Face", Enum::from_u32(5))
                    .with_property("CanvasSize", Vector2::new(800.0, 600.0))
                    .with_property("ClipsDescendants", true)
                    .with_property("LightInfluence", 1.0f32)
                    .with_property("Brightness", 1.0f32)
                    .with_property("ZIndexBehavior", Enum::from_u32(1));
            }
            "TextLabel" | "TextButton" | "TextBox" => {
                use rbx_dom_weak::types::{Color3, UDim, UDim2};
                let label = match class {
                    "TextLabel" => "Label",
                    "TextButton" => "Button",
                    _ => "",
                };
                b = b
                    .with_property("Size", UDim2::new(UDim::new(0.0, 200), UDim::new(0.0, 50)))
                    .with_property("BorderSizePixel", 0i32)
                    .with_property("BackgroundColor3", Color3::new(1.0, 1.0, 1.0))
                    .with_property("TextColor3", Color3::new(0.0, 0.0, 0.0))
                    .with_property("TextSize", 14.0f32)
                    .with_property("Text", label.to_string());
            }
            "Frame" | "ImageLabel" | "ImageButton" | "ScrollingFrame" | "ViewportFrame" | "CanvasGroup" | "VideoFrame" => {
                use rbx_dom_weak::types::{Color3, UDim, UDim2};
                b = b
                    .with_property("Size", UDim2::new(UDim::new(0.0, 100), UDim::new(0.0, 100)))
                    .with_property("BorderSizePixel", 0i32)
                    .with_property("BackgroundColor3", Color3::new(1.0, 1.0, 1.0));
            }
            "UIShadow" => {
                use rbx_dom_weak::types::{UDim, UDim2};
                b = b
                    .with_property("Enabled", true)
                    .with_property("ShowBehindParent", true)
                    .with_property("BlurRadius", UDim::new(0.0, 8))
                    .with_property("Offset", UDim2::new(UDim::new(0.0, 0), UDim::new(0.0, 4)))
                    .with_property("Transparency", 0.5f32);
            }
            "UIStroke" => {
                b = b
                    .with_property("Enabled", true)
                    .with_property("Thickness", 1.0f32);
            }
            "UICorner" => {
                b = b.with_property("CornerRadius", rbx_dom_weak::types::UDim::new(0.0, 8));
            }
            "UIBlur" => {
                use rbx_dom_weak::types::{Color3, Enum};
                b = b
                    .with_property("Enabled", true)
                    .with_property("Strength", Enum::from_u32(2))
                    .with_property("Color", Color3::new(1.0, 1.0, 1.0))
                    .with_property("Transparency", 0.0f32);
            }
            "UIDragDetector" => {
                b = b.with_property("Enabled", true);
            }
            "Path2D" => {
                b = b
                    .with_property("Visible", true)
                    .with_property("Thickness", 1.0f32);
            }
            "PointLight" => {
                use rbx_dom_weak::types::Color3;
                b = b
                    .with_property("Enabled", true)
                    .with_property("Brightness", 1.0f32)
                    .with_property("Range", 16.0f32)
                    .with_property("Color", Color3::new(1.0, 1.0, 1.0));
            }
            "SpotLight" => {
                use rbx_dom_weak::types::{Color3, Enum};
                b = b
                    .with_property("Enabled", true)
                    .with_property("Brightness", 1.0f32)
                    .with_property("Range", 16.0f32)
                    .with_property("Angle", 90.0f32)
                    .with_property("Face", Enum::from_u32(5))
                    .with_property("Color", Color3::new(1.0, 1.0, 1.0));
            }
            "SurfaceLight" => {
                use rbx_dom_weak::types::{Color3, Enum};
                b = b
                    .with_property("Enabled", true)
                    .with_property("Brightness", 1.0f32)
                    .with_property("Range", 16.0f32)
                    .with_property("Angle", 90.0f32)
                    .with_property("Face", Enum::from_u32(5))
                    .with_property("Color", Color3::new(1.0, 1.0, 1.0));
            }
            _ => {}
        }
        let r = self.game.doc.insert(parent, b);
        self.select(vec![r]);
    }

    pub(crate) fn has_selected_parts(&self) -> bool {
        !self.selected_parts_shared().is_empty()
    }

    /// The selection info, brought up to date with the document, the scene
    /// and the selection first.
    fn selection_info_mut(&self) -> std::cell::RefMut<'_, SelectionInfo> {
        let doc = &self.game.doc;
        let scene = (doc.id, self.game.scene.doc_id, self.game.scene.parts.len());
        let journal = doc.journal_end();
        let mut info = self.selection_info.borrow_mut();
        let same_parts = info.scene == Some(scene)
            && info.tree_rev == doc.tree_revision
            && info.selection == doc.selection;
        if !same_parts {
            *info = SelectionInfo {
                scene: Some(scene),
                tree_rev: doc.tree_revision,
                selection: doc.selection.clone(),
                parts: std::rc::Rc::new(self.walk_selected_parts()),
                ..Default::default()
            };
        } else if info.journal != journal && !self.only_camera_motion_since(info.journal) {
            info.all_true.clear();
            info.material = None;
        }
        info.journal = journal;
        info
    }

    /// View-only edits leave selection membership, ribbon values and outline
    /// geometry intact. An expired journal falls back to re-reading the scene.
    pub(crate) fn only_camera_motion_since(&self, journal: u64) -> bool {
        let doc = &self.game.doc;
        doc.marks_since(journal).is_some_and(|marks| {
            marks.iter().all(|mark| match mark {
                doc::Mark::Prop(r, name) if matches!(name.as_str(), "CFrame" | "Focus" | "FieldOfView") => {
                    doc.dom.get_by_ref(*r).is_some_and(|camera| camera.class == "Camera")
                }
                _ => false,
            })
        })
    }

    /// The selected parts (selected_parts) without copying them: the menu,
    /// ribbon and outline ask several times a frame, and walking a big
    /// selection's descendants each time cost ~60M instructions a frame on
    /// a select-all of 5 000 parts.
    pub(crate) fn selected_parts_shared(&self) -> std::rc::Rc<Vec<Ref>> {
        self.selection_info_mut().parts.clone()
    }

    /// Whether every selected part has `prop` true (Lock / Anchor's checks).
    pub(crate) fn selected_parts_all(&self, prop: &'static str) -> bool {
        let mut info = self.selection_info_mut();
        if let Some(&(_, v)) = info.all_true.iter().find(|(p, _)| *p == prop) {
            return v;
        }
        let v = info.parts.iter().all(|r| matches!(self.game.doc.prop(*r, prop), Some(rbx_dom_weak::types::Variant::Bool(true))));
        info.all_true.push((prop, v));
        v
    }

    /// The selection's material when every selected part shares one.
    pub(crate) fn selected_parts_material(&self) -> Option<u32> {
        let mut info = self.selection_info_mut();
        if let Some(m) = info.material {
            return m;
        }
        let mut out = None;
        for r in info.parts.iter() {
            let m = match self.game.doc.prop(*r, "Material") {
                Some(rbx_dom_weak::types::Variant::Enum(e)) => e.to_u32(),
                _ => 256,
            };
            if out.is_some_and(|o| o != m) {
                out = None;
                break;
            }
            out = Some(m);
        }
        info.material = Some(out);
        out
    }

    pub fn selected_parts(&self) -> Vec<Ref> {
        (*self.selected_parts_shared()).clone()
    }

    fn walk_selected_parts(&self) -> Vec<Ref> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for &r in &self.game.doc.selection {
            if self.game.doc.dom.get_by_ref(r).is_none() {
                continue;
            }
            if self.game.scene.get(r).is_some() && seen.insert(r) {
                out.push(r);
            }
            for d in self.game.doc.dom.descendants_of(r) {
                let dr = d.referent();
                if dr != r && self.game.scene.get(dr).is_some() && seen.insert(dr) {
                    out.push(dr);
                }
            }
        }
        out
    }

    /// Bounding box (min, max) of the selected parts.
    pub fn selection_bounds(&self) -> Option<(Vec3, Vec3)> {
        let parts = self.selected_parts();
        let mut it = parts.iter().filter_map(|r| self.game.scene.get(*r));
        let first = it.next()?;
        let mut b = crate::viewport::part_aabb(first);
        for p in it {
            let (mn, mx) = crate::viewport::part_aabb(p);
            b = (b.0.min(mn), b.1.max(mx));
        }
        Some(b)
    }

    fn part_live_aabb(&self, r: Ref) -> Option<(Vec3, Vec3)> {
        let inst = self.game.doc.dom.get_by_ref(r)?;
        if !rostudio_core::doc::is_a(&inst.class, "BasePart") && self.game.scene.get(r).is_none() {
            return None;
        }
        let xf = match self.game.doc.prop(r, "CFrame") {
            Some(rbx_dom_weak::types::Variant::CFrame(cf)) => {
                rostudio_core::math::Xform::from_cframe(&cf)
            }
            _ => self.game.scene.get(r)?.xf,
        };
        let size = match self.game.doc.prop(r, "Size") {
            Some(rbx_dom_weak::types::Variant::Vector3(v)) => Vec3::new(v.x, v.y, v.z),
            _ => self.game.scene.get(r).map(|sp| sp.size).unwrap_or(Vec3::ONE),
        };
        if !xf.pos.is_finite() || !size.is_finite() {
            return None;
        }
        let h = size.abs() * 0.5;
        let rot = xf.rot;
        let ext = Vec3::new(
            rot.x_axis.x.abs() * h.x + rot.y_axis.x.abs() * h.y + rot.z_axis.x.abs() * h.z,
            rot.x_axis.y.abs() * h.x + rot.y_axis.y.abs() * h.y + rot.z_axis.y.abs() * h.z,
            rot.x_axis.z.abs() * h.x + rot.y_axis.z.abs() * h.y + rot.z_axis.z.abs() * h.z,
        );
        if !ext.is_finite() {
            return None;
        }
        Some((xf.pos - ext, xf.pos + ext))
    }

    fn instance_world_aabb(&self, r: Ref) -> Option<(Vec3, Vec3)> {
        let inst = self.game.doc.dom.get_by_ref(r)?;
        if inst.class == "Attachment" {
            let parent_r = inst.parent();
            let parent_xf = match self.game.doc.prop(parent_r, "CFrame") {
                Some(rbx_dom_weak::types::Variant::CFrame(cf)) => {
                    rostudio_core::math::Xform::from_cframe(&cf)
                }
                _ => self.game.scene.get(parent_r)?.xf,
            };
            let local_xf = match self.game.doc.prop(r, "CFrame") {
                Some(rbx_dom_weak::types::Variant::CFrame(cf)) => {
                    rostudio_core::math::Xform::from_cframe(&cf)
                }
                _ => rostudio_core::math::Xform {
                    pos: Vec3::ZERO,
                    rot: glam::Mat3::IDENTITY,
                },
            };
            let world = rostudio_core::math::cf_mul(&parent_xf, &local_xf);
            if !world.pos.is_finite() {
                return None;
            }
            let ext = Vec3::splat(0.75);
            return Some((world.pos - ext, world.pos + ext));
        }

        let mut bounds = self.part_live_aabb(r);
        for d in self.game.doc.dom.descendants_of(r) {
            if let Some((mn, mx)) = self.part_live_aabb(d.referent()) {
                bounds = Some(match bounds {
                    Some((bmn, bmx)) => (bmn.min(mn), bmx.max(mx)),
                    None => (mn, mx),
                });
            }
        }
        if bounds.is_some() {
            return bounds;
        }
        if inst.class == "Model" {
            if let Some(rbx_dom_weak::types::Variant::OptionalCFrame(Some(cf))) =
                self.game.doc.prop(r, "WorldPivotData")
            {
                let pos = rostudio_core::math::Xform::from_cframe(&cf).pos;
                if pos.is_finite() {
                    let ext = Vec3::splat(1.0);
                    return Some((pos - ext, pos + ext));
                }
            }
        }
        None
    }

    fn instance_world_bounds(&self, r: Ref) -> Option<(Vec3, f32)> {
        let (mn, mx) = self.instance_world_aabb(r)?;
        let center = (mn + mx) * 0.5;
        let radius = ((mx - mn).length() * 0.5).max(0.5);
        (center.is_finite() && radius.is_finite()).then_some((center, radius))
    }

    fn preferred_camera_target_ref(&self) -> Option<Ref> {
        self.game
            .doc
            .selection
            .iter()
            .copied()
            .find(|&r| self.instance_world_aabb(r).is_some())
            .or_else(|| {
                if self.ui.anim.anim_open {
                    self.ui
                        .anim
                        .active_rig_ref()
                        .filter(|&r| self.instance_world_aabb(r).is_some())
                } else {
                    None
                }
            })
    }

    pub fn focus_camera_on_selection(&mut self) {
        self.game.scene.sync(&mut self.game.doc);
        let mut combined: Option<(Vec3, Vec3)> = None;
        for &r in &self.game.doc.selection {
            if let Some((mn, mx)) = self.instance_world_aabb(r) {
                combined = Some(match combined {
                    Some((bmn, bmx)) => (bmn.min(mn), bmx.max(mx)),
                    None => (mn, mx),
                });
            }
        }
        let target_ref = self.preferred_camera_target_ref();
        let bounds = combined
            .map(|(mn, mx)| ((mn + mx) * 0.5, ((mx - mn).length() * 0.5).max(0.5)))
            .or_else(|| target_ref.and_then(|r| self.instance_world_bounds(r)));
        if let Some((center, radius)) = bounds {
            if self.is_camera_locked() {
                if let Some(r) = target_ref {
                    self.ui.camera_lock_target = Some(r);
                }
                self.game.cam.frame(center, radius);
                self.game.cam.mode = rostudio_render::camera::CameraMode::Orbit;
                self.game.cam.locked = true;
            } else {
                self.game.cam.frame(center, radius);
                self.game.cam.mode = rostudio_render::camera::CameraMode::Orbit;
            }
        } else {
            self.warn("Select a part to focus on");
        }
    }

    pub fn toggle_camera_lock(&mut self) {
        if self.is_camera_locked() {
            self.unlock_camera();
            return;
        }
        self.game.scene.sync(&mut self.game.doc);
        let Some(r) = self.preferred_camera_target_ref() else {
            self.warn("Select a part or model to lock camera onto");
            return;
        };
        if let Some((center, radius)) = self.instance_world_bounds(r) {
            self.game.cam.frame(center, radius);
            self.game.cam.mode = rostudio_render::camera::CameraMode::Orbit;
            self.game.cam.locked = true;
            self.ui.camera_lock_target = Some(r);
            self.ui.anim.orbit_mode = true;
        }
    }

    pub fn unlock_camera(&mut self) {
        self.ui.camera_lock_target = None;
        self.game.cam.locked = false;
        self.game.cam.focus_transition = None;
        self.game.cam.mode = rostudio_render::camera::CameraMode::Fly;
        self.ui.anim.orbit_mode = false;
    }

    pub fn is_camera_locked(&self) -> bool {
        self.game.cam.locked && self.ui.camera_lock_target.is_some()
    }

    pub fn can_focus_or_lock_camera(&self) -> bool {
        self.preferred_camera_target_ref().is_some()
    }

    pub fn sync_locked_camera(&mut self) {
        if !self.game.cam.locked {
            if self.ui.camera_lock_target.is_some() {
                self.ui.camera_lock_target = None;
            }
            return;
        }
        let Some(current_target) = self.ui.camera_lock_target else {
            self.unlock_camera();
            return;
        };
        if self.ui.anim.anim_open
            && self.ui.anim.cam_track_preview
            && !self.ui.anim.cam_keyframes.is_empty()
        {
            return;
        }

        // Keep the lock bound to the active selection (or Animation Editor rig).
        // When the user unselects the object (selection becomes empty), immediately
        // release the lock and restore free Fly camera movement without requiring
        // a manual toggle click. When a different object is selected, smoothly retarget.
        let target = if self.game.doc.selection.contains(&current_target)
            && self.game.doc.dom.get_by_ref(current_target).is_some()
            && self.instance_world_aabb(current_target).is_some()
        {
            current_target
        } else if let Some(next_target) = self.preferred_camera_target_ref() {
            if next_target != current_target {
                self.ui.camera_lock_target = Some(next_target);
            }
            next_target
        } else {
            self.unlock_camera();
            return;
        };

        if self.game.doc.dom.get_by_ref(target).is_none() {
            self.unlock_camera();
            return;
        }
        if let Some((center, _)) = self.instance_world_bounds(target) {
            self.game.cam.set_lock_target_pos(center);
        } else {
            self.unlock_camera();
        }
    }

    pub fn focus_selection(&mut self) {
        self.focus_camera_on_selection();
    }

    /// Frames everything except huge baseplates.
    /// Frames where most of the parts are: the 10th–90th percentile box of
    /// part centres, so a few stray far-away parts don't throw it off.
    pub fn frame_all(&mut self) {
        self.game.frame_all();
    }

    /// The sample scene used for screenshots and `--demo`.
    pub fn build_demo(&mut self) {
        let last = build_demo_parts(&mut self.game.doc);
        self.game.doc.selection = vec![last];
        if self.builtin_tools.use_native(rostudio_core::rostudio_settings::BuiltinTool::Draggers) {
            self.tool = Tool::Move;
        }
        self.game.cam = Camera::default();
        self.game.cam.pos = Vec3::new(14.0, 22.0, 34.0);
        self.game.cam.yaw = 0.32;
        self.game.cam.pitch = -0.5;
        self.game.cam.focus = self.game.cam.pos + self.game.cam.forward() * 40.0;
        // Demo edits should not show up as undoable history.
        self.game.doc.clear_history();
        self.info("Loaded the sample scene");
    }
}

// ----------------------------------------------------------------- shortcuts

impl Editor {
    fn shortcuts(&mut self, ctx: &egui::Context) {
        // Test controls work even while typing in a script.
        let (stop, play, run) = ctx.input_mut(|i| {
            let stop = i.consume_shortcut(&KeyboardShortcut::new(Modifiers::SHIFT, Key::F5));
            let play = i.consume_shortcut(&KeyboardShortcut::new(Modifiers::NONE, Key::F5));
            let run = i.consume_shortcut(&KeyboardShortcut::new(Modifiers::NONE, Key::F8));
            (stop, play, run)
        });
        if stop {
            self.stop_play();
        } else if play {
            self.start_run(crate::studio_ui::RunType::Test);
        } else if run {
            self.start_run(crate::studio_ui::RunType::Run);
        }
        if ctx.egui_wants_keyboard_input() || self.props.color_dialog.is_some() || self.props.brick_popup.is_some() || self.props.ribbon_brick.is_some() || self.props.color_seq_dialog.is_some() || self.props.number_seq_dialog.is_some() {
            return;
        }
        // While playing, WASD/Space/etc. belong to the game.
        self.game_keys(ctx);
        // When a Play-mode TextBox has keyboard focus, don't let Studio editor
        // shortcuts (Ctrl+C/X/V/A, Delete, etc.) steal its editing events.
        if self.game.play_game_input() && self.game.gui.focus.is_some() {
            return;
        }
        // Studio's menu accelerators (Ctrl+Shift+V, Ctrl+Alt+G, Alt+A, F11…).
        for a in self.menu_shortcut_actions(ctx) {
            self.ui_action(ctx, a);
        }
        for a in std::mem::take(&mut self.harness.ui_due) {
            self.ui_action(ctx, &a);
        }
        let sc = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let mut actions: Vec<&str> = Vec::new();
        let textbox = (self.game.play.is_some() && self.game.gui.focus.is_some()) || self.plugin_ui.has_text_focus();
        let script_editor_active = self.scripts.maximized.is_some()
            || self.scripts.bufs.keys().any(|&r| {
                ctx.memory(|m| {
                    m.has_focus(egui::Id::new(("script_text", r)))
                        || m.has_focus(egui::Id::new(("script_find_input", r)))
                        || m.has_focus(egui::Id::new(("script_replace_input", r)))
                        || m.has_focus(egui::Id::new(("script_goto_input", r)))
                })
            });
        ctx.input_mut(|i| {
            let mut check = |s: KeyboardShortcut, name: &'static str| {
                if i.consume_shortcut(&s) {
                    actions.push(name);
                }
            };
            check(sc(cs, Key::P), "focus_props_filter");
            check(sc(cs, Key::Z), "redo");
            check(sc(cs, Key::S), "save_as");
            check(sc(cs, Key::V), "paste_into");
            check(sc(Modifiers::COMMAND, Key::Z), "undo");
            check(sc(Modifiers::COMMAND, Key::Y), "redo");
            check(sc(Modifiers::COMMAND, Key::D), "duplicate");
            if !script_editor_active {
                check(sc(Modifiers::COMMAND, Key::G), "group");
            }
            check(sc(Modifiers::COMMAND, Key::U), "ungroup");
            check(sc(Modifiers::COMMAND, Key::S), "save");
            check(sc(Modifiers::COMMAND, Key::O), "open");
            check(sc(Modifiers::COMMAND, Key::N), "new");
            check(sc(Modifiers::COMMAND, Key::I), "insert_object");
            check(sc(Modifiers::COMMAND, Key::L), "toggle_space");
            check(sc(Modifiers::COMMAND, Key::R), "rotate_selection");
            check(sc(Modifiers::COMMAND, Key::T), "tilt_selection");
            check(sc(Modifiers::NONE, Key::Num1), "tool_select");
            check(sc(Modifiers::NONE, Key::Num2), "tool_move");
            check(sc(Modifiers::NONE, Key::Num3), "tool_scale");
            check(sc(Modifiers::NONE, Key::Num4), "tool_rotate");
            check(sc(Modifiers::COMMAND, Key::Num1), "tool_select");
            check(sc(Modifiers::COMMAND, Key::Num2), "tool_move");
            check(sc(Modifiers::COMMAND, Key::Num3), "tool_scale");
            check(sc(Modifiers::COMMAND, Key::Num4), "tool_rotate");
            check(sc(Modifiers::NONE, Key::Delete), "delete");
            // A Mac keyboard's delete key is Backspace (Studio for Mac
            // deletes with it too).
            if cfg!(target_os = "macos") {
                check(sc(Modifiers::NONE, Key::Backspace), "delete");
            }
            check(sc(Modifiers::NONE, Key::F2), "rename");
            check(sc(Modifiers::NONE, Key::F), "focus");
            // egui turns Ctrl+C/X/V into clipboard events — a Roblox
            // TextBox's while one has the keyboard (gui_input.rs
            // `Gui::keyboard` copies its text and types a paste in).
            if !textbox {
                for ev in &i.events {
                    match ev {
                        egui::Event::Copy => actions.push("copy"),
                        egui::Event::Cut => actions.push("cut"),
                        // egui-winit sends Ctrl+V and Ctrl+Shift+V as Paste (only
                        // when the system clipboard holds text: copy puts a note
                        // there); Shift held means Paste Into.
                        egui::Event::Paste(_) if i.modifiers.shift => actions.push("paste_into"),
                        egui::Event::Paste(_) => actions.push("paste"),
                        _ => {}
                    }
                }
            }
        });
        if actions.contains(&"focus_props_filter") {
            ctx.memory_mut(|m| m.request_focus(egui::Id::new(crate::properties::PROPS_FILTER_ID)));
        }
        let copied = actions.iter().any(|a| matches!(*a, "copy" | "cut"));
        for a in actions {
            self.run_action(a);
        }
        if copied {
            self.note_os_clipboard(ctx);
        }
    }

    pub(crate) fn game_keys(&mut self, ctx: &egui::Context) {
        self.game.game_keys(ctx, self.harness.run.no_ui);
    }

    /// Puts a line on the system clipboard after a copy: egui-winit only
    /// delivers Ctrl+V when the system clipboard holds text.
    pub fn note_os_clipboard(&self, ctx: &egui::Context) {
        if self.builtin_tools.use_native(rostudio_core::rostudio_settings::BuiltinTool::TerrainEditor)
            && self.terrain_ed.tool.is_some_and(crate::terrain_editor::Tool::is_region)
        {
            if self.terrain_ed.clipboard.is_some() && self.harness.selftest.is_none() {
                ctx.copy_text("rostudio: terrain region copied".to_string());
            }
            return;
        }
        if self.clipboard.is_some() && self.harness.selftest.is_none() {
            ctx.copy_text(format!("rostudio: {} object(s) copied", self.game.doc.selection.len()));
        }
    }

    pub fn run_action(&mut self, a: &str) {
        // A Terrain Editor Region tool has Copy, Cut, Paste, Duplicate and Delete.
        if self.builtin_tools.use_native(rostudio_core::rostudio_settings::BuiltinTool::TerrainEditor)
            && self.terrain_ed.tool.is_some_and(crate::terrain_editor::Tool::is_region)
            && matches!(a, "copy" | "cut" | "paste" | "duplicate" | "delete")
            && self.terrain_region_action(a)
        {
            return;
        }
        match a {
            "undo" => self.undo(),
            "redo" => self.redo(),
            "copy" => {
                self.copy();
            }
            "cut" => self.cut(),
            "paste" => self.paste(false),
            "paste_into" => self.paste(true),
            "duplicate" => self.duplicate(),
            "delete" => self.delete(),
            "group" => self.group(),
            "ungroup" => self.ungroup(),
            "save" => self.save(),
            "save_as" => self.save_as(),
            "open" => self.request(PendingAction::Open(None)),
            "new" => self.request(PendingAction::New),
            "insert_object" => {
                let parent = self.insert_parent();
                let at = self.game.viewport_rect.center() - egui::vec2(120.0, 200.0);
                self.open_insert_popup(parent, at);
            }
            "toggle_space" => self.game.local_space = !self.game.local_space,
            "rotate_selection" => self.rotate_selection(false),
            "tilt_selection" => self.rotate_selection(true),
            "tool_select" => self.trigger_dragger_or_native(Tool::Select, "SelectDragger"),
            "tool_move" => self.trigger_dragger_or_native(Tool::Move, "MoveDragger"),
            "tool_scale" => self.trigger_dragger_or_native(Tool::Scale, "ScaleDragger"),
            "tool_rotate" => self.trigger_dragger_or_native(Tool::Rotate, "RotateDragger"),
            "rename" => {
                if let Some(&r) = self.game.doc.selection.first() {
                    let name = self.game
                        .doc
                        .dom
                        .get_by_ref(r)
                        .map(|i| i.name.clone())
                        .unwrap_or_default();
                    self.explorer.renaming = Some((r, name));
                }
            }
            "focus" => self.focus_camera_on_selection(),
            "focus_props_filter" => self.ui.panel_requests.push((Tab::Properties, Some(true))),
            "audio_preview" => {
                if self.game.play.is_none() && self.game.doc.selection.len() == 1 {
                    let r = self.game.doc.selection[0];
                    if matches!(self.game.doc.class_of(r).as_deref(), Some("Sound" | "AudioPlayer")) {
                        self.game.edit_audio_preview_toggle(r);
                    }
                }
            }
            _ => {}
        }
    }

    /// Asks before throwing away unsaved changes.
    pub fn request(&mut self, action: PendingAction) {
        // A live Team Create document asks only for what the server lacks.
        if self.leave_check() != crate::cloud_ui::live_status::Leave::Free && self.harness.selftest.is_none() {
            self.confirm_discard = Some(action);
        } else {
            self.perform(action);
        }
    }

    fn perform(&mut self, action: PendingAction) {
        match action {
            PendingAction::New => self.new_place(),
            PendingAction::Open(None) => self.open_dialog(),
            PendingAction::Open(Some(p)) => self.open_path(p),
            PendingAction::OpenFolder => self.open_folder_dialog(),
            PendingAction::OpenCloud(p, v, copy) => self.perform_open_cloud(p, v, copy),
            PendingAction::Close => {
                if self.game.play.is_some() {
                    self.stop_play();
                }
                self.open_places.clear();
                self.active_place_tab = None;
                self.pending_place_tab_switch = None;
                self.open_subplace_tabs.clear();
                self.focus_viewport_tab = false;
                self.close_all_subplace_tabs = true;
                self.new_place();
                self.show_start_page();
            }
            PendingAction::Quit => {
                crate::studio_settings::flush();
                rostudio_core::rostudio_settings::flush();
                #[cfg(target_os = "android")]
                {
                    crate::crash::begin_shutdown();
                    rostudio_core::crash::begin_shutdown();
                    crate::android::jni::exit_app();
                    return;
                }
                #[cfg(not(target_os = "android"))]
                std::process::exit(0)
            }
            PendingAction::Restart => self.restart(),
        }
    }

    /// Starts a new rostudio on what's open now (the live Team Create
    /// session, the file or project folder, or a Roblox place's local copy)
    /// and exits this one.
    fn restart(&mut self) {
        crate::studio_settings::flush();
        rostudio_core::rostudio_settings::flush();
        #[cfg(target_os = "android")]
        {
            crate::android::jni::restart_app();
            return;
        }
        #[cfg(not(target_os = "android"))]
        {
            let mut args: Vec<String> = Vec::new();
            if let Some((universe, place)) = self.live_team_create_ids() {
                args = vec!["--team-create".into(), universe.to_string(), place.to_string()];
            } else if let Some(path) = &self.game.doc.path {
                args.push(path.display().to_string());
            } else if let Some(origin) = &self.game.doc.cloud {
                args = vec!["--open-roblox".into(), origin.place_id.to_string(), "--local-copy".into()];
            }
            // After an update the running file was renamed: start the new one.
            let exe = crate::update::installed_exe()
                .or_else(|| std::env::current_exe().ok())
                .unwrap_or_else(|| PathBuf::from("rostudio"));
            match std::process::Command::new(&exe).args(&args).spawn() {
                Ok(_) => std::process::exit(0),
                Err(e) => self.error(format!("Restart failed: couldn't start {}: {e}", exe.display())),
            }
        }
    }
}

// --------------------------------------------------------------- menus & bars

enum StatusMinimizedItem {
    Docked { tab: Tab, label: String, icon: &'static str },
    Floating { id: String, label: String, icon: &'static str },
}

fn status_bar_divider(ui: &mut egui::Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(5.0, 14.0), egui::Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), egui::Stroke::new(1.0, color));
}

impl Editor {
    fn status_bar(
        &mut self,
        ui: &mut egui::Ui,
        info_collapsed: &mut bool,
        minimized_items: &[StatusMinimizedItem],
        restore_floating_ids: &mut Vec<String>,
    ) {
        self.hud.status_drawn = true;
        let pal = theme::current();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;

            // 1. Collapsible Telemetry Section (Left)
            let (tog_rect, tog_resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
            let tog_resp = tog_resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(if *info_collapsed {
                    "Show status telemetry"
                } else {
                    "Hide status telemetry"
                });
            let tog_bg = if tog_resp.is_pointer_button_down_on() {
                pal.tab_active
            } else if tog_resp.hovered() {
                pal.pill_hover
            } else {
                pal.pill_bg
            };
            ui.painter().rect_filled(tog_rect, egui::CornerRadius::same(6), tog_bg);
            ui.painter().rect_stroke(
                tog_rect,
                egui::CornerRadius::same(6),
                egui::Stroke::new(1.0, if tog_resp.hovered() { pal.accent } else { pal.border_subtle }),
                egui::StrokeKind::Inside,
            );
            let tog_icon = if *info_collapsed { "chevron-right" } else { "chevron-left" };
            rostudio_engine::ti::paint(
                ui.painter(),
                egui::Rect::from_center_size(tog_rect.center(), egui::Vec2::splat(13.0)),
                tog_icon,
                if tog_resp.hovered() { pal.text } else { pal.text_muted },
            );
            if tog_resp.clicked() {
                *info_collapsed = !*info_collapsed;
            }

            if !*info_collapsed {
                self.live_status_ui(ui);
                let sel = self.game.doc.selection.len();
                if let Some(s) = self.game.play_status() {
                    ui.label(RichText::new(format!("● {s}")).size(11.5).color(pal.danger).strong());
                    status_bar_divider(ui, pal.divider);
                }
                let tool_label = if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::Draggers)
                    && self.tool == Tool::None
                {
                    self.active_roblox_dragger_label().unwrap_or(self.tool.label())
                } else {
                    self.tool.label()
                };
                ui.label(RichText::new(format!("{tool_label} tool")).size(11.5).color(pal.accent));
                status_bar_divider(ui, pal.divider);
                ui.label(RichText::new(format!("{sel} selected")).size(11.5).color(pal.text_muted));
                status_bar_divider(ui, pal.divider);
                ui.label(RichText::new(format!("{} parts", self.game.scene.parts.len())).size(11.5).color(pal.text_muted));
                status_bar_divider(ui, pal.divider);
                let p = self.game.cam.pos;
                ui.label(
                    RichText::new(format!("Camera {:.1}, {:.1}, {:.1}", p.x, p.y, p.z))
                        .size(11.5)
                        .color(pal.text_muted),
                );
                status_bar_divider(ui, pal.divider);
                ui.label(
                    RichText::new(if self.game.snap_move {
                        format!("Snap {} st / {}°", self.game.move_inc, self.game.rotate_inc)
                    } else {
                        "Snap off".into()
                    })
                    .size(11.5)
                    .color(pal.text_muted),
                );
            }

            // 3. Right Section (FPS + Crisp VSync Pill) & 2. Middle Swipeable Minimized Icons
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 5.0;

                // FPS readout
                ui.label(
                    RichText::new(if self.fps >= 0.5 { format!("{:.0} fps", self.fps) } else { "idle".into() })
                        .size(11.5)
                        .color(pal.text_muted),
                );
                status_bar_divider(ui, pal.divider);

                // Crisp VSync pill toggle button
                let vsync = matches!(rostudio_core::rostudio_settings::performance_value("present"), "fifo" | "vsync");
                let vsync_font = egui::FontId::proportional(11.5);
                let vsync_galley = ui.painter().layout_no_wrap(
                    "VSync".to_string(),
                    vsync_font,
                    if vsync { pal.text } else { pal.text_muted },
                );
                let dot_space = if vsync { 10.0 } else { 0.0 };
                let pill_w = 8.0 + dot_space + vsync_galley.size().x + 8.0;
                let (vrect, vresp) = ui.allocate_exact_size(egui::vec2(pill_w, 22.0), egui::Sense::click());
                let vresp = vresp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(if vsync {
                        "VSync: On (AutoVsync / FIFO). Click to switch to uncapped AutoNoVsync."
                    } else {
                        "VSync: Off (AutoNoVsync / Uncapped). Click to enable AutoVsync."
                    });
                let vbg = if vresp.is_pointer_button_down_on() {
                    pal.selection
                } else if vsync {
                    if vresp.hovered() { pal.pill_hover } else { pal.tab_active }
                } else if vresp.hovered() {
                    pal.pill_hover
                } else {
                    pal.pill_bg
                };
                let vstroke = if vresp.hovered() {
                    pal.accent
                } else if vsync {
                    pal.border
                } else {
                    pal.border_subtle
                };
                ui.painter().rect_filled(vrect, egui::CornerRadius::same(6), vbg);
                ui.painter().rect_stroke(
                    vrect,
                    egui::CornerRadius::same(6),
                    egui::Stroke::new(1.0, vstroke),
                    egui::StrokeKind::Inside,
                );
                let mut text_x = vrect.min.x + 8.0;
                if vsync {
                    ui.painter().circle_filled(
                        egui::pos2(text_x + 3.0, vrect.center().y),
                        3.0,
                        pal.success,
                    );
                    text_x += dot_space;
                }
                ui.painter().galley(
                    egui::pos2(text_x, vrect.center().y - vsync_galley.size().y * 0.5),
                    vsync_galley,
                    if vsync { pal.text } else { pal.text_muted },
                );
                if vresp.clicked() {
                    let next_vsync = !vsync;
                    rostudio_core::rostudio_settings::set_choice(
                        "present",
                        if next_vsync { "fifo" } else { "novsync" },
                        if cfg!(target_os = "android") { "novsync" } else { "mailbox" },
                    );
                    eframe::egui_wgpu::winit::set_runtime_present_mode(crate::offscreen::present_mode(false));
                    self.info(if next_vsync {
                        "VSync enabled (AutoVsync)."
                    } else {
                        "VSync disabled (AutoNoVsync / Uncapped)."
                    });
                }

                // 2. Dedicated Horizontally-Swipeable Minimized Panels Icon Section (Middle)
                if !minimized_items.is_empty() {
                    status_bar_divider(ui, pal.divider);
                    let scroll_w = ui.available_width().max(24.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(scroll_w, 24.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.spacing_mut().scroll = egui::style::ScrollStyle::floating();
                            egui::ScrollArea::horizontal()
                                .id_salt("status_minimized_scroll")
                                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.horizontal_centered(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        let now = ui.input(|i| i.time);
                                        let screen = ui.ctx().viewport_rect();
                                        for (idx, item) in minimized_items.iter().enumerate() {
                                            let (label, icon) = match item {
                                                StatusMinimizedItem::Docked { label, icon, .. }
                                                | StatusMinimizedItem::Floating { label, icon, .. } => (label.as_str(), *icon),
                                            };
                                            let icon_id = ui.make_persistent_id(("status_min_icon", idx, label));
                                            let hold_start_id = icon_id.with("hold_start");
                                            let long_pressed_id = icon_id.with("long_pressed");
                                            let (r, resp) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                                            let resp = resp
                                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                .on_hover_text(label);

                                            let mut show_hold_tooltip = false;
                                            if resp.is_pointer_button_down_on() {
                                                let start = ui.ctx().data_mut(|d| {
                                                    if let Some(t) = d.get_temp::<f64>(hold_start_id) {
                                                        t
                                                    } else {
                                                        d.insert_temp(hold_start_id, now);
                                                        d.insert_temp(long_pressed_id, false);
                                                        now
                                                    }
                                                });
                                                ui.ctx().request_repaint();
                                                if (now - start) >= 1.5 {
                                                    ui.ctx().data_mut(|d| d.insert_temp(long_pressed_id, true));
                                                    show_hold_tooltip = true;
                                                }
                                            } else {
                                                ui.ctx().data_mut(|d| d.remove_temp::<f64>(hold_start_id));
                                            }

                                            let bg = if resp.is_pointer_button_down_on() {
                                                pal.tab_active
                                            } else if resp.hovered() {
                                                pal.pill_hover
                                            } else {
                                                pal.pill_bg
                                            };
                                            let stroke_col = if resp.hovered() || show_hold_tooltip {
                                                pal.accent
                                            } else {
                                                pal.border_subtle
                                            };
                                            let p = ui.painter();
                                            p.rect_filled(r, egui::CornerRadius::same(6), bg);
                                            p.rect_stroke(
                                                r,
                                                egui::CornerRadius::same(6),
                                                egui::Stroke::new(1.0, stroke_col),
                                                egui::StrokeKind::Inside,
                                            );
                                            let icon_rect = egui::Rect::from_center_size(r.center(), egui::Vec2::splat(15.0));
                                            rostudio_engine::ti::paint(
                                                p,
                                                icon_rect,
                                                icon,
                                                if resp.hovered() || show_hold_tooltip { pal.accent } else { pal.text_muted },
                                            );

                                            if show_hold_tooltip {
                                                let tip_painter = ui.ctx().layer_painter(egui::LayerId::new(
                                                    egui::Order::Tooltip,
                                                    icon_id.with("tooltip"),
                                                ));
                                                let tip_text_col = egui::Color32::from_rgb(0xF4, 0xF5, 0xF8);
                                                let tip_galley = tip_painter.layout_no_wrap(
                                                    label.to_string(),
                                                    egui::FontId::proportional(12.0),
                                                    tip_text_col,
                                                );
                                                let tip_sz = tip_galley.size() + egui::vec2(16.0, 8.0);
                                                let min_cx = screen.min.x + tip_sz.x * 0.5 + 4.0;
                                                let max_cx = (screen.max.x - tip_sz.x * 0.5 - 4.0).max(min_cx);
                                                let cx = r.center().x.clamp(min_cx, max_cx);
                                                let tip_rect = egui::Rect::from_min_size(
                                                    egui::pos2(cx - tip_sz.x * 0.5, r.min.y - tip_sz.y - 6.0),
                                                    tip_sz,
                                                );
                                                tip_painter.rect_filled(
                                                    tip_rect,
                                                    egui::CornerRadius::same(6),
                                                    egui::Color32::from_rgb(0x16, 0x18, 0x20),
                                                );
                                                tip_painter.rect_stroke(
                                                    tip_rect,
                                                    egui::CornerRadius::same(6),
                                                    egui::Stroke::new(1.0, egui::Color32::from_rgb(0x36, 0x3A, 0x4C)),
                                                    egui::StrokeKind::Inside,
                                                );
                                                tip_painter.galley(
                                                    tip_rect.center() - tip_galley.size() * 0.5,
                                                    tip_galley,
                                                    tip_text_col,
                                                );
                                            }

                                            if resp.clicked() {
                                                let was_long_press = ui.ctx().data_mut(|d| {
                                                    let v = d.get_temp::<bool>(long_pressed_id).unwrap_or(false);
                                                    d.remove_temp::<bool>(long_pressed_id);
                                                    v
                                                });
                                                if !was_long_press {
                                                    match item {
                                                        StatusMinimizedItem::Docked { tab, .. } => {
                                                            self.ui.restore_requests.push(*tab);
                                                        }
                                                        StatusMinimizedItem::Floating { id, .. } => {
                                                            restore_floating_ids.push(id.clone());
                                                        }
                                                    }
                                                }
                                            } else if !resp.is_pointer_button_down_on()
                                                && !ui.input(|i| i.pointer.any_down())
                                            {
                                                ui.ctx().data_mut(|d| d.remove_temp::<bool>(long_pressed_id));
                                            }
                                        }
                                    });
                                });
                        },
                    );
                }
            });
        });
    }

    /// Opens requested scripts as tabs next to the viewport (or focuses
    /// them, in a panel window too).
    fn open_script_tabs(&mut self, dock: &mut DockState<Tab>, panels: &mut crate::panels::Panels) {
        // Open In Editor: File Sync's scripts go to the OS editor instead.
        self.file_sync_open_external();
        // Tabs plugins closed, then the open script tabs as
        // ScriptEditorService documents (a tab the person closed closes its
        // document; the front one is StudioService.ActiveScript).
        for r in std::mem::take(&mut self.close_script) {
            let tab = Tab::Script(r);
            if let Some(at) = dock.find_tab(&tab) {
                dock.remove_tab(at);
            }
            for w in panels.popped.iter_mut() {
                if let Some(at) = w.dock.find_tab(&tab) {
                    w.dock.remove_tab(at);
                }
            }
        }
        let mut tabs: Vec<Ref> = dock.iter_all_tabs().filter_map(|(_, t)| match t { Tab::Script(r) => Some(*r), _ => None }).collect();
        for w in panels.popped.iter() {
            tabs.extend(w.dock.iter_all_tabs().filter_map(|(_, t)| match t { Tab::Script(r) => Some(*r), _ => None }));
        }
        tabs.extend(self.open_script.iter().copied());
        crate::plugin_host::script_docs::sync_tabs(&tabs);
        if let Some((_, Tab::Script(r))) = dock.find_active_focused() {
            crate::plugin_host::script_docs::set_active(Some(*r));
        }
        for r in std::mem::take(&mut self.open_script) {
            if self.game.doc.dom.get_by_ref(r).is_none() {
                continue;
            }
            let tab = Tab::Script(r);
            if let Some(w) = panels.popped.iter_mut().find(|w| w.dock.find_tab(&tab).is_some()) {
                if let Some(at) = w.dock.find_tab(&tab) {
                    let _ = w.dock.set_active_tab(at);
                }
                w.focus = true;
                continue;
            }
            let tree = dock.main_surface_mut();
            if let Some((node, tab)) = tree.find_tab(&tab) {
                let _ = tree.set_active_tab(node, tab);
                tree.set_focused_node(node);
                continue;
            }
            crate::panels::place(dock, tab, &panels.homes);
        }
    }

    /// Returns the on-disk `.rbxl` cache path used to snapshot a subplace tab.
    pub fn subplace_cache_path(place_id: u64) -> PathBuf {
        rostudio_core::paths::data()
            .join("subplace_tabs")
            .join(format!("{place_id}.rbxl"))
    }

    /// Registers a subplace tab (seeding the active place as the Start Place when
    /// needed) and queues focusing or switching to it.
    pub fn open_subplace_tab(&mut self, place_id: u64, title: String, universe_id: Option<u64>) {
        if self.open_places.is_empty() {
            let start_pid = self
                .live_team_create_place()
                .or_else(|| self.game.doc.cloud.as_ref().map(|c| c.place_id))
                .unwrap_or(0);
            let start_uid = self
                .live_team_create_ids()
                .map(|(uid, _)| uid)
                .or_else(|| self.game.doc.cloud.as_ref().map(|c| c.universe_id).filter(|&u| u > 0))
                .or(universe_id);
            let start_title = if !self.game.doc.title.is_empty() {
                self.game.doc.title.clone()
            } else if start_pid > 0 {
                format!("Place {start_pid}")
            } else {
                "Start Place".to_string()
            };
            let start_tc = self.live_team_create_ids().is_some()
                || self
                    .game
                    .doc
                    .cloud
                    .as_ref()
                    .is_some_and(|c| c.team_create == Some(true) && !c.local_copy);
            self.open_places.push(PlaceTabEntry {
                place_id: start_pid,
                universe_id: start_uid,
                title: start_title,
                cache_path: Self::subplace_cache_path(start_pid),
                saved_cam: Some(self.game.cam.clone()),
                is_start_place: true,
                cloud_origin: self.game.doc.cloud.clone(),
                is_team_create: start_tc,
            });
            self.active_place_tab = Some(start_pid);
        }

        if let Some(tab) = self.open_places.iter_mut().find(|entry| entry.place_id == place_id) {
            if !title.is_empty() && tab.title.starts_with("Place ") {
                tab.title = title;
            }
            if tab.universe_id.is_none() {
                tab.universe_id = universe_id;
            }
            if tab.is_start_place {
                self.focus_viewport_tab = true;
            } else if !self.open_subplace_tabs.contains(&place_id) {
                self.open_subplace_tabs.push(place_id);
            }
        } else {
            let resolved_title = if title.is_empty() {
                format!("Place {place_id}")
            } else {
                title
            };
            self.open_places.push(PlaceTabEntry {
                place_id,
                universe_id,
                title: resolved_title,
                cache_path: Self::subplace_cache_path(place_id),
                saved_cam: None,
                is_start_place: false,
                cloud_origin: None,
                is_team_create: false,
            });
            if !self.open_subplace_tabs.contains(&place_id) {
                self.open_subplace_tabs.push(place_id);
            }
        }

        if self.active_place_tab != Some(place_id) {
            self.pending_place_tab_switch = Some(place_id);
        }
    }

    /// Snapshots the currently loaded place tab into its binary cache file and
    /// stores camera/cloud metadata prior to switching tabs.
    fn auto_save_active_place_tab(&mut self, target_title: &str) {
        let Some(active_id) = self.active_place_tab else {
            return;
        };
        let current_loaded_id = self
            .live_team_create_ids()
            .map(|(_, pid)| pid)
            .or_else(|| self.game.doc.cloud.as_ref().map(|c| c.place_id))
            .unwrap_or(0);
        if current_loaded_id != active_id {
            return;
        }

        let live_tc = self.live_team_create_ids().is_some();
        let (snapshot_path, outgoing_title) = {
            let Some(entry) = self.open_places.iter_mut().find(|p| p.place_id == active_id) else {
                return;
            };
            entry.saved_cam = Some(self.game.cam.clone());
            if let Some(origin) = self.game.doc.cloud.clone() {
                if origin.universe_id > 0 {
                    entry.universe_id = Some(origin.universe_id);
                }
                entry.cloud_origin = Some(origin);
            }
            if live_tc {
                entry.is_team_create = true;
            }
            if !self.game.doc.title.is_empty() {
                entry.title = self.game.doc.title.clone();
            }
            (entry.cache_path.clone(), entry.title.clone())
        };

        if let Some(dir) = snapshot_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match self.game.doc.encode_all(false) {
            Ok(encoded) => {
                let staging = snapshot_path.with_extension("rbxl.tmp");
                let saved = std::fs::write(&staging, &encoded)
                    .and_then(|()| std::fs::rename(&staging, &snapshot_path))
                    .or_else(|_| std::fs::write(&snapshot_path, &encoded));
                match saved {
                    Ok(()) => self.info(format!(
                        "Auto-saved {outgoing_title} — switching to {target_title}"
                    )),
                    Err(err) => self.warn(format!("Could not auto-save {outgoing_title}: {err}")),
                }
            }
            Err(err) => self.warn(format!(
                "Could not encode {outgoing_title} for auto-save: {err}"
            )),
        }
    }

    /// Closes a subplace tab, auto-saving it if active and returning focus to the Start Place.
    pub fn close_subplace_tab(&mut self, place_id: u64) {
        let closing_active = self.active_place_tab == Some(place_id);
        let start_entry = self
            .open_places
            .iter()
            .find(|p| p.is_start_place)
            .map(|p| (p.place_id, p.title.clone()));

        if closing_active {
            let dest_label = start_entry
                .as_ref()
                .map(|(_, t)| t.as_str())
                .unwrap_or("Start Place");
            self.auto_save_active_place_tab(dest_label);
            self.active_place_tab = None;
            if let Some((start_id, _)) = start_entry {
                self.pending_place_tab_switch = Some(start_id);
                self.focus_viewport_tab = true;
            }
        }

        self.open_places
            .retain(|entry| entry.place_id != place_id || entry.is_start_place);
        self.open_subplace_tabs.retain(|&id| id != place_id);
        if self.pending_place_tab_switch == Some(place_id) {
            self.pending_place_tab_switch = None;
        }
    }

    /// Executes pending dock tab opens/closes and performs any deferred place switch.
    fn process_place_tab_actions(
        &mut self,
        dock: &mut DockState<Tab>,
        panels: &mut crate::panels::Panels,
    ) {
        let activate_tab = |dock: &mut DockState<Tab>, tab: &Tab| -> bool {
            if let Some((node, idx)) = dock.main_surface_mut().find_tab(tab) {
                let _ = dock.main_surface_mut().set_active_tab(node, idx);
                dock.main_surface_mut().set_focused_node(node);
                true
            } else {
                false
            }
        };

        if std::mem::take(&mut self.close_all_subplace_tabs) {
            dock.retain_tabs(|t| !matches!(t, Tab::Subplace(_)));
        }
        for pid in std::mem::take(&mut self.open_subplace_tabs) {
            let tab = Tab::Subplace(pid);
            if !activate_tab(dock, &tab) {
                crate::panels::place(dock, tab, &panels.homes);
                let _ = activate_tab(dock, &tab);
            }
        }
        if std::mem::take(&mut self.focus_viewport_tab) {
            let _ = activate_tab(dock, &Tab::Viewport);
        }

        let Some(next_id) = self.pending_place_tab_switch.take() else {
            return;
        };
        if self.active_place_tab == Some(next_id) || self.game.play.is_some() {
            return;
        }
        let Some(entry) = self
            .open_places
            .iter()
            .find(|p| p.place_id == next_id)
            .cloned()
        else {
            return;
        };

        self.auto_save_active_place_tab(&entry.title);
        self.active_place_tab = Some(next_id);

        if entry.cache_path.exists() && !entry.is_team_create {
            self.drop_live_session();
            match std::fs::read(&entry.cache_path) {
                Ok(raw) => match Document::from_place_bytes(&raw, entry.title.clone()) {
                    Ok(mut doc) => {
                        let restored_origin = entry.cloud_origin.clone().or_else(|| {
                            (entry.place_id > 0).then(|| rostudio_account::CloudOrigin {
                                universe_id: entry.universe_id.unwrap_or(0),
                                place_id: entry.place_id,
                                name: entry.title.clone(),
                                ..Default::default()
                            })
                        });
                        if let Some(ref origin) = restored_origin {
                            Self::apply_restored_cloud_ids(
                                &mut doc,
                                Some(origin),
                                origin.place_id,
                                origin.universe_id,
                            );
                            doc.cloud = Some(origin.clone());
                        }
                        self.set_document(doc);
                        if let Some(cam) = entry.saved_cam {
                            self.game.cam = cam;
                        }
                        if entry.place_id > 0 {
                            rostudio_account::session::set_place_context(entry.place_id);
                        }
                        return;
                    }
                    Err(err) => self.warn(format!(
                        "Cached place {} unreadable ({err}); reloading from Roblox",
                        entry.title
                    )),
                },
                Err(err) => self.warn(format!(
                    "Could not read cached place {} ({err}); reloading from Roblox",
                    entry.title
                )),
            }
        }

        if entry.place_id > 0 {
            rostudio_account::session::set_place_context(entry.place_id);
            self.perform_open_cloud(entry.place_id, None, false);
        }
    }

    fn play_starting_modal(&mut self, ctx: &egui::Context) {
        let Some(run_mode) = self.game.starting_play_mode() else {
            return;
        };
        let heading = match run_mode {
            rostudio_engine::runtime::RunMode::Run => "Opening Run…",
            _ => "Opening Play Test…",
        };
        let mut aborted = false;
        egui::Window::new(heading)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .max_width(300.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Preparing scripts, physics, and character…");
                });
                ui.add_space(8.0);
                if ui.button("Cancel").clicked() {
                    aborted = true;
                }
            });
        if aborted {
            self.stop_play();
        }
    }

    /// Polls the background local place loader and commits the opened document on completion.
    pub fn poll_local_load(&mut self) {
        let outcome = {
            let Some(active) = self.local_load.active.as_ref() else {
                return;
            };
            match active.rx.try_recv() {
                Ok(res) => res,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Err("File loader stopped unexpectedly".to_string())
                }
            }
        };
        let Some(finished) = self.local_load.active.take() else {
            return;
        };
        if finished.gen != self.local_load.next_gen {
            return;
        }
        match outcome {
            Ok((doc, count, place_id)) => {
                if std::env::var_os("ROSTUDIO_PLACE_CONTEXT").is_none() {
                    rostudio_account::session::set_place_context(place_id);
                }
                rostudio_core::load_trace::mark("document built");
                self.set_document(doc);
                if !finished.harness {
                    self.autosave.check_local_recovery(&finished.path);
                }
                rostudio_core::load_trace::mark(&format!("opened ({count} instances)"));
                self.info(format!(
                    "Opened {} ({count} instances)",
                    finished.path.display()
                ));
            }
            Err(err) => self.show_import_error(
                "Could Not Open File",
                format!("Could not open {}: {err}", finished.path.display()),
            ),
        }
    }

    /// Progress modal shown while a local place file is being parsed off-thread.
    pub(crate) fn local_load_modal(&mut self, ctx: &egui::Context) {
        let Some((title, elapsed)) = self
            .local_load
            .active
            .as_ref()
            .map(|a| (a.label.clone(), a.started.elapsed().as_secs_f32()))
        else {
            return;
        };
        let mut cancelled = false;
        egui::Modal::new(egui::Id::new("local_load_modal")).show(ctx, |ui| {
            ui.set_min_width(280.0);
            ui.set_max_width(420.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(6.0);
                ui.strong(format!("Opening {title}..."));
            });
            ui.add_space(4.0);
            ui.weak(format!("Loading place in background ({elapsed:.1}s)"));
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Cancel").clicked() {
                    cancelled = true;
                }
            });
        });
        if cancelled {
            self.local_load.cancel();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }
    }

    /// Displays the queued import error modal with an option to open the Output panel.
    pub(crate) fn import_error_modal(&mut self, ctx: &egui::Context) {
        let Some((heading, detail)) = self.import_error.clone() else {
            return;
        };
        let bounds = ctx.content_rect();
        let width = (bounds.width() - 32.0).clamp(300.0, 440.0);
        let body_h = (bounds.height() - 140.0).clamp(80.0, 220.0);
        let pal = theme::current();
        let mut dismiss = false;
        let mut show_output = false;

        let resp = egui::Modal::new(egui::Id::new("import_error_modal"))
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(pal.chrome)
                    .stroke(egui::Stroke::new(1.0, pal.divider))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ctx, |ui| {
                let inner_w = width - 28.0;
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                ui.label(RichText::new(&heading).strong().size(14.5).color(pal.danger));
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height(body_h)
                    .show(ui, |ui| {
                        ui.label(RichText::new(&detail).color(pal.text));
                    });
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let close_btn = egui::Button::new(
                        RichText::new("Close").strong().color(pal.text_on_accent),
                    )
                    .fill(pal.accent)
                    .min_size(egui::vec2(76.0, 28.0));
                    if ui.add(close_btn).clicked() {
                        dismiss = true;
                    }
                    if ui
                        .add(egui::Button::new("Open Output").min_size(egui::vec2(96.0, 28.0)))
                        .clicked()
                    {
                        show_output = true;
                        dismiss = true;
                    }
                });
            });

        if resp.should_close() {
            dismiss = true;
        }
        if show_output {
            self.ui.panel_requests.push((Tab::Output, Some(true)));
        }
        if dismiss {
            self.import_error = None;
        }
    }

    pub(crate) fn studio_content_offline_modal_open(&self) -> bool {
        use rostudio_core::studio_content::{self, DownloadUiStatus};
        use std::sync::atomic::Ordering;
        let is_offline = matches!(
            studio_content::download_ui_status(),
            DownloadUiStatus::OfflineError(_)
        );
        is_offline && !STUDIO_CONTENT_OFFLINE_DISMISSED.load(Ordering::Relaxed)
    }

    /// Returns true if any editor modal window, confirmation prompt, picker, or popup is active.
    pub(crate) fn is_modal_open(&self, ctx: &egui::Context) -> bool {
        let editor_windows = self.ui.studio_settings.open
            || self.ui.graphics_settings
            || self.ui.about
            || self.beta_features_open
            || self.configs_window_open
            || self.chars.open
            || self.asset_picker.open
            || self.game.account.open
            || self.mcp.panel_open
            || self.ui.smart_bones.open
            || self.plugin_bar.shortcuts.open;

        let prompts_and_dialogs = self.project_choice.is_some()
            || self.project_export.is_some()
            || self.project_settings.is_some()
            || self.confirm_discard.is_some()
            || self.import_error.is_some()
            || self.autosave.pending_recovery.is_some()
            || self.account_destination.is_some()
            || self.import_3d_settings.pending_path.is_some()
            || self.game.starting_play_mode().is_some()
            || self.dialogs.busy()
            || !self.mcp.confirm.is_empty()
            || self.cloud.has_modal_open()
            || self.asset_manager.has_modal_open()
            || self.ui.anim.has_modal_open()
            || crate::plugin_store::ui::any_modal_open(&self.plugin_store)
            || crate::plugin_host::prompts::any_open();

        let popovers_and_pickers = self.file_sync.popover
            || self.file_sync.never_confirm.is_some()
            || self.toolbox.ask.is_some()
            || self.toolbox.ui.filters_open
            || self.toolbox.ui.hamburger
            || self.props.color_dialog.is_some()
            || self.props.brick_popup.is_some()
            || self.props.ribbon_brick.is_some()
            || self.props.color_seq_dialog.is_some()
            || self.props.number_seq_dialog.is_some()
            || self.props.ref_picker.is_some()
            || self.ui.insert_popup.is_some()
            || egui::Popup::is_any_open(ctx);

        editor_windows || prompts_and_dialogs || popovers_and_pickers
    }

    fn studio_content_offline_modal(&mut self, ctx: &egui::Context) {
        use rostudio_core::studio_content::{self, DownloadUiStatus};
        use std::sync::atomic::Ordering;

        match studio_content::download_ui_status() {
            DownloadUiStatus::Ready | DownloadUiStatus::Idle => {
                STUDIO_CONTENT_OFFLINE_DISMISSED.store(false, Ordering::Relaxed);
            }
            DownloadUiStatus::Downloading(_) => {}
            DownloadUiStatus::OfflineError(ref reason) => {
                if STUDIO_CONTENT_OFFLINE_DISMISSED.load(Ordering::Relaxed) {
                    return;
                }
                let mut do_retry = false;
                let mut do_dismiss = false;
                egui::Window::new("Roblox Studio Assets Unavailable")
                    .order(egui::Order::Foreground)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .max_width(420.0)
                    .show(ctx, |ui| {
                        ui.label("RoStudio could not download Roblox Studio's built-in assets (default character, player scripts, fonts, and textures) over the network.");
                        ui.add_space(6.0);
                        ui.label(RichText::new(reason).small().weak());
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui.button("Retry Download").clicked() {
                                do_retry = true;
                            }
                            if ui.button("Continue Offline (Limited Mode)").clicked() {
                                do_dismiss = true;
                            }
                        });
                    });
                if do_retry {
                    STUDIO_CONTENT_OFFLINE_DISMISSED.store(false, Ordering::Relaxed);
                    self.game.assets.retry_failed();
                    studio_content::retry_background_install();
                } else if do_dismiss {
                    STUDIO_CONTENT_OFFLINE_DISMISSED.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    fn confirm_ui(&mut self, ctx: &egui::Context) {
        let Some(action) = self.confirm_discard.clone() else {
            return;
        };
        let mut decided: Option<bool> = None;
        let leave = self.leave_check();
        let screen = ctx.content_rect();
        let modal_w = (screen.width() - 32.0).clamp(300.0, 440.0);
        let max_scroll_h = (screen.height() - 120.0).clamp(100.0, 240.0);
        egui::Modal::new(egui::Id::new("confirm_discard"))
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(theme::current().chrome)
                    .stroke(egui::Stroke::new(1.0, theme::current().divider))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ctx, |ui| {
                ui.set_min_width(modal_w - 28.0);
                ui.set_max_width(modal_w - 28.0);
                if let crate::cloud_ui::live_status::Leave::Ask { lacking, note } = &leave {
                    if !note.is_empty() {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, true])
                            .max_height(max_scroll_h)
                            .show(ui, |ui| {
                                ui.label(RichText::new("Leave without these edits?").strong().size(14.5));
                                ui.add_space(4.0);
                                ui.label(RichText::new(note).color(theme::current().text_dim));
                                ui.add_space(6.0);
                                for item in lacking {
                                    ui.label(format!("• {item}"));
                                }
                            });
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("Save As…").strong().color(theme::current().text_on_accent))
                                        .fill(theme::current().accent)
                                        .min_size(egui::vec2(76.0, 28.0)),
                                )
                                .clicked()
                            {
                                self.save_as();
                            }
                            if ui
                                .add(egui::Button::new("Close anyway").min_size(egui::vec2(88.0, 28.0)))
                                .clicked()
                            {
                                decided = Some(true);
                            }
                            if ui
                                .add(egui::Button::new("Cancel").min_size(egui::vec2(72.0, 28.0)))
                                .clicked()
                            {
                                decided = Some(false);
                            }
                        });
                        return;
                    }
                }
                ui.label(RichText::new("Discard unsaved changes?").strong().size(14.5));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("{} has changes that are not saved.", self.game.doc.title))
                        .color(theme::current().text_dim),
                );
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Save first").strong().color(theme::current().text_on_accent))
                                .fill(theme::current().accent)
                                .min_size(egui::vec2(76.0, 28.0)),
                        )
                        .clicked()
                    {
                        self.save();
                        decided = Some(!self.game.doc.dirty());
                    }
                    if ui
                        .add(egui::Button::new("Discard").min_size(egui::vec2(72.0, 28.0)))
                        .clicked()
                    {
                        decided = Some(true);
                    }
                    if ui
                        .add(egui::Button::new("Cancel").min_size(egui::vec2(72.0, 28.0)))
                        .clicked()
                    {
                        decided = Some(false);
                    }
                });
            });
        if let Some(go) = decided {
            self.confirm_discard = None;
            if go {
                self.perform(action);
            }
        }
    }
}

struct Viewer<'a> {
    ed: &'a mut Editor,
    /// The panel window this dock is in (None: the main window).
    window: Option<&'a str>,
    /// Every panel window: key and title (the tab menu's Move to window).
    windows: &'a [(String, String)],
}

fn tab_title_with_icon(icon_name: &str, text: &str, color_override: Option<egui::Color32>) -> egui::WidgetText {
    let mut job = egui::text::LayoutJob::default();
    let color = color_override.unwrap_or(egui::Color32::PLACEHOLDER);
    if let Some((ch, family)) = rostudio_engine::ti::glyph(icon_name) {
        let mut buf = [0u8; 4];
        job.append(
            ch.encode_utf8(&mut buf),
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::new(13.0, family),
                color,
                valign: egui::Align::Center,
                ..Default::default()
            },
        );
        job.append(
            " ",
            2.0,
            egui::TextFormat {
                font_id: egui::FontId::proportional(12.5),
                color,
                valign: egui::Align::Center,
                ..Default::default()
            },
        );
    }
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(12.5),
            color,
            valign: egui::Align::Center,
            ..Default::default()
        },
    );
    egui::WidgetText::LayoutJob(std::sync::Arc::new(job))
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        let icon = tab.icon_name();
        match tab {
            Tab::Script(r) => {
                let title = self.ed.script_title(*r);
                tab_title_with_icon(icon, &title, None)
            }
            // Studio's document tab: the Start Place's name.
            Tab::Viewport => {
                let start = self.ed.open_places.iter().find(|p| p.is_start_place);
                let is_active = start.is_none_or(|p| self.ed.active_place_tab == Some(p.place_id));
                let name = if is_active {
                    self.ed.game.doc.title.clone()
                } else {
                    start.map(|p| p.title.clone()).unwrap_or_else(|| self.ed.game.doc.title.clone())
                };
                match self.ed.game.play_status().filter(|_| is_active) {
                    Some(s) => tab_title_with_icon(icon, &format!("{name} — {s}"), Some(theme::current().accent)),
                    None => tab_title_with_icon(icon, &name, None),
                }
            }
            Tab::Subplace(pid) => {
                let is_active = self.ed.active_place_tab == Some(*pid);
                let name = self
                    .ed
                    .open_places
                    .iter()
                    .find(|p| p.place_id == *pid)
                    .map(|p| p.title.clone())
                    .unwrap_or_else(|| format!("Place {pid}"));
                match self.ed.game.play_status().filter(|_| is_active) {
                    Some(s) => tab_title_with_icon(icon, &format!("{name} — {s}"), Some(theme::current().accent)),
                    None => tab_title_with_icon(icon, &name, None),
                }
            }
            Tab::Properties => {
                let title = crate::properties::panel_title(self.ed);
                tab_title_with_icon(icon, &title, None)
            }
            Tab::Plugin(n) => {
                let title = self.ed.plugin_widget_title(*n);
                tab_title_with_icon(icon, &title, None)
            }
            other => tab_title_with_icon(icon, other.title(), None),
        }
    }

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        match tab {
            Tab::Script(r) => egui::Id::new(("script_tab", *r)),
            Tab::Subplace(pid) => egui::Id::new(("subplace_tab", *pid)),
            Tab::Plugin(n) => egui::Id::new(("plugin_widget_tab", *n)),
            other => egui::Id::new(("tab", other.title())),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        let _p = rostudio_core::bench::scope(match tab {
            Tab::Viewport | Tab::Subplace(_) => "viewport",
            Tab::Explorer => "explorer",
            Tab::Properties => "properties",
            Tab::Output => "output",
            Tab::Script(_) => "script_editor",
            _ => "other_tab",
        });
        match tab {
            Tab::Viewport => {
                if self.ed.game.play_status().is_none() && self.ed.pending_place_tab_switch.is_none() {
                    if let Some(start_id) = self.ed.open_places.iter().find(|p| p.is_start_place).map(|p| p.place_id) {
                        if self.ed.active_place_tab != Some(start_id) {
                            self.ed.pending_place_tab_switch = Some(start_id);
                        }
                    }
                }
                self.ed.viewport_ui(ui);
            }
            Tab::Subplace(pid) => {
                let pid = *pid;
                if self.ed.game.play_status().is_none()
                    && self.ed.active_place_tab != Some(pid)
                    && self.ed.pending_place_tab_switch.is_none()
                {
                    self.ed.pending_place_tab_switch = Some(pid);
                }
                self.ed.viewport_ui(ui);
            }
            Tab::Explorer if self.window.is_none() => self.ed.docked_panel(ui, *tab, Editor::explorer_ui),
            Tab::Explorer => self.ed.explorer_ui(ui),
            Tab::Properties if self.window.is_none() => self.ed.docked_panel(ui, *tab, Editor::properties_ui),
            Tab::Properties => self.ed.properties_ui(ui),
            Tab::Output if self.window.is_none() => self.ed.docked_panel(ui, *tab, Editor::output_ui),
            Tab::Output => self.ed.output_ui(ui),
            Tab::AvatarSettings => self.ed.avatar_settings_ui(ui),
            Tab::TerrainEditor => self.ed.terrain_editor_ui(ui),
            Tab::AnimEditor => self.ed.anim_editor_panel_ui(ui),
            Tab::Plugin(n) => {
                self.ed.plugin_widget_ui(ui, *n);
                if self.ed.plugin_ui.has_queued_input() {
                    ui.ctx().request_repaint();
                }
            }
            Tab::Toolbox => self.ed.toolbox_ui(ui),
            Tab::AssetManager => self.ed.asset_manager_ui(ui),
            Tab::Assistant => self.ed.assistant_ui(ui),
            Tab::FileSync => self.ed.file_sync_panel_ui(ui),
            Tab::Profiler => {
                let rect = ui.available_rect_before_wrap();
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                c.set_clip_rect(rect);
                let p = self.ed.profiler.get_or_insert_with(rostudio_profiler_ui::ProfilerWindow::new);
                p.can_open_scripts = true;
                p.show(&mut c);
                if let Some((path, line)) = p.take_open_script() {
                    self.ed.open_script_named(&path, line);
                }
                ui.allocate_rect(rect, egui::Sense::hover());
            }
            Tab::Script(r) => {
                if !self.ed.document_tabs_reset {
                    self.ed.script_tab_ui(ui, *r);
                }
            },
        }
    }

    fn show_pop_out_button(&self, tab: &Tab) -> bool {
        !matches!(*tab, Tab::Viewport | Tab::Subplace(_))
    }

    // The button: its own OS window and back (dragging a tab out floats it
    // inside rostudio instead).
    fn pop_out_docks_back(&self, _tab: &Tab) -> bool {
        self.window.is_some()
    }

    fn pop_out_tooltip(&self, _tab: &Tab) -> String {
        if self.window.is_some() {
            "Dock back into the main window".into()
        } else {
            "Pop out into its own window".into()
        }
    }

    fn on_pop_out(&mut self, tab: &mut Tab) {
        use crate::panels::DockMove;
        self.ed.ui.dock_moves.push(if self.window.is_some() { DockMove::DockBack(*tab) } else { DockMove::PopOut(*tab) });
    }

    fn show_minimize_button(&self, _tab: &Tab) -> bool {
        false
    }

    fn on_minimize(&mut self, tab: &mut Tab) {
        if !matches!(*tab, Tab::Viewport | Tab::Subplace(_)) {
            self.ed.ui.minimize_requests.push(*tab);
        }
    }

    fn on_tab_button(&mut self, tab: &mut Tab, response: &egui::Response) {
        if self.window.is_none()
            && !matches!(*tab, Tab::Viewport | Tab::Subplace(_))
            && response.double_clicked()
        {
            self.ed.ui.expand_toggle_requests.push(*tab);
        }
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, tab: &mut Tab, _path: egui_dock::NodePath) {
        use crate::panels::DockMove;
        if matches!(*tab, Tab::Viewport | Tab::Subplace(_)) {
            return;
        }
        if self.window.is_none() {
            if ui.button("Expand / Restore Size").clicked() {
                self.ed.ui.expand_toggle_requests.push(*tab);
                ui.close();
            }
        }
        let alone = self.window.is_some()
            && self.ed.ui.popped.iter().find(|(k, _)| Some(k.as_str()) == self.window).is_some_and(|(_, t)| t.len() == 1);
        let floating = self.window.is_none() && self.ed.ui.floating_tabs.contains(tab);
        if !alone && ui.button("Pop Out").clicked() {
            self.ed.ui.dock_moves.push(DockMove::PopOut(*tab));
        }
        if self.window.is_none() && !floating && ui.button("Float in Window").clicked() {
            self.ed.ui.dock_moves.push(DockMove::Float(*tab));
        }
        if floating && ui.button("Dock Back").clicked() {
            self.ed.ui.dock_moves.push(DockMove::Unfloat(*tab));
        }
        if self.window.is_some() && ui.button("Dock Back").clicked() {
            self.ed.ui.dock_moves.push(DockMove::DockBack(*tab));
        }
        let others: Vec<&(String, String)> = self.windows.iter().filter(|(k, _)| Some(k.as_str()) != self.window).collect();
        if !others.is_empty() {
            ui.menu_button("Move to Window", |ui| {
                for (k, title) in others {
                    if ui.button(title).clicked() {
                        self.ed.ui.dock_moves.push(DockMove::MoveTo(*tab, k.clone()));
                    }
                }
            });
        }
    }

    fn no_tab_bar(&self, tabs: &[Tab]) -> bool {
        // The 3D view alone: no strip with the place's name over it.
        tabs == [Tab::Viewport]
    }

    fn show_eject_in_context_menu(&self, _tab: &Tab) -> bool {
        false
    }

    fn allowed_in_windows(&self, tab: &mut Tab) -> bool {
        // Dragged out, a tab becomes a panel window; the 3D view and subplace tabs stay.
        !matches!(*tab, Tab::Viewport | Tab::Subplace(_))
    }

    fn is_closeable(&self, tab: &Tab) -> bool {
        // Place & subplace tabs can be closed only when not playing.
        match tab {
            Tab::Viewport | Tab::Subplace(_) => self.ed.game.play_status().is_none(),
            _ => true,
        }
    }

    fn on_close(&mut self, tab: &mut Tab) -> egui_dock::tab_viewer::OnCloseResponse {
        if *tab == Tab::Viewport {
            // Closing the place goes back to the Start Page (asks first
            // when there are unsaved changes); the tab itself stays.
            self.ed.request(PendingAction::Close);
            return egui_dock::tab_viewer::OnCloseResponse::Ignore;
        }
        if let Tab::Subplace(pid) = *tab {
            self.ed.close_subplace_tab(pid);
            return egui_dock::tab_viewer::OnCloseResponse::Close;
        }
        if let Tab::Plugin(n) = *tab {
            // The plugin hears of it (BindToClose, or Enabled = false) and
            // the panel goes when the widget is disabled. Save it in the bottom
            // recovery tray so the user can restore it in 1 tap.
            if !self.ed.ui.minimized_tabs.contains(tab) {
                self.ed.ui.minimized_tabs.push(*tab);
            }
            self.ed.plugin_widget_close(n);
            return egui_dock::tab_viewer::OnCloseResponse::Ignore;
        }
        if self.window.is_none() && !matches!(*tab, Tab::Viewport | Tab::Script(_) | Tab::Subplace(_) | Tab::Plugin(_)) {
            // Route main-dock panel closes through the minimize path so homes & rail side are captured before removal.
            self.ed.ui.minimize_requests.push(*tab);
            return egui_dock::tab_viewer::OnCloseResponse::Ignore;
        }
        if *tab == Tab::AnimEditor {
            self.ed.ui.anim.anim_open = false;
            self.ed.stop_anim_preview();
        }
        if !matches!(*tab, Tab::Viewport | Tab::Script(_))
            && !self.ed.ui.minimized_tabs.contains(tab)
        {
            self.ed.ui.minimized_tabs.push(*tab);
        }
        egui_dock::tab_viewer::OnCloseResponse::Close
    }

    fn scroll_bars(&self, _tab: &Tab) -> [bool; 2] {
        [false, false]
    }

    fn clear_background(&self, tab: &Tab) -> bool {
        !matches!(*tab, Tab::Viewport | Tab::Subplace(_))
    }
}

impl RoStudioApp {
    fn reset_document_tabs(&mut self) {
        if std::mem::take(&mut self.ed.document_tabs_reset) {
            crate::panels::close_document_tabs(&mut self.dock, &mut self.panels);
            let script_win_ids: Vec<String> = self
                .mobile_windows
                .windows()
                .iter()
                .filter(|w| matches!(w.tab, Tab::Script(_)))
                .map(|w| w.id.clone())
                .collect();
            for id in script_win_ids {
                self.mobile_windows.close(&id);
            }
            strip_disabled_native_tabs(&mut self.dock, &mut self.panels, self.ed.builtin_tools);
            self.ed.ui.popped.clear();
            self.ed.ui.viewport_group.clear();
        }
    }

    /// Draws each panel window (its own OS window: an immediate viewport),
    /// then does the frame's pop-out / dock-back moves and turns tabs
    /// dragged out of a dock into windows. `dock_rect`: the main dock's
    /// area (a popped tab's window opens over where it was).
    fn panel_windows(&mut self, ctx: &egui::Context, windows: &[(String, String)], dock_rect: egui::Rect) {
        self.panels.remember_windows();
        if !self.panels.popped.is_empty() {
            crate::hypr::float_panel_windows();
        }
        let mut closed = Vec::new();
        for (i, w) in self.panels.popped.iter_mut().enumerate() {
            let id = w.viewport_id();
            if !w.preplaced {
                w.preplaced = true;
                crate::hypr::preplace(&w.app_id(), w.wm_restore.as_ref(), w.open_size(), w.open_pos());
            }
            if std::mem::take(&mut w.focus) {
                ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
            }
            let ed = &mut self.ed;
            // eframe panics ("the user callback was never called") when it
            // can't make the window this frame (no event loop context, or
            // the platform refused the window: seen on a Windows host's hidden
            // desktop). That's not fatal: skip the window this frame, and
            // after a run of failures dock its tabs back.
            let builder = w.builder();
            let shown = rostudio_core::crash::recoverable(std::panic::AssertUnwindSafe(|| ctx.show_viewport_immediate(id, builder, |ui, class| {
                ed.ui.popped_class = Some(class);
                let vctx = ui.ctx().clone();
                w.track(&vctx);
                let key = w.key.clone();
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(theme::current().canvas))
                    .show(ui, |ui| {
                        DockArea::new(&mut w.dock)
                            .id(egui::Id::new(("panel_window_dock", &key)))
                            .style(theme::dock_style(ui.ctx()))
                            .show_add_buttons(false)
                            .show_leaf_collapse_buttons(false)
                            .show_leaf_close_all_buttons(false)
                            .show_inside(ui, &mut Viewer { ed: &mut *ed, window: Some(&key), windows });
                    });
                vctx.input(|i| i.viewport().close_requested())
            })));
            let close = match shown {
                Ok(c) => {
                    w.fails = 0;
                    c
                }
                Err(_) => {
                    w.fails += 1;
                    eprintln!("rostudio: panel window {} could not be shown ({} frames)", w.key, w.fails);
                    ctx.request_repaint();
                    w.fails >= rostudio_core::mech::PANEL_WINDOW_MAX_FAILS
                }
            };
            if close {
                // Closing the window docks its panels back (not lost).
                closed.push(i);
            }
        }
        for i in closed.into_iter().rev() {
            self.panels.dock_back_window(&mut self.dock, i);
        }
        // Tabs dragged out of a panel window's dock: windows of their own.
        let zoom = ctx.zoom_factor();
        let mut adopted = Vec::new();
        for w in self.panels.popped.iter_mut() {
            let mut sub = crate::panels::Panels::default();
            let origin = w.pos.map(|p| egui::pos2(p[0] / zoom, p[1] / zoom));
            sub.adopt_floating(&mut w.dock, origin, zoom);
            adopted.extend(sub.popped);
        }
        self.panels.popped.retain(|w| w.dock.iter_all_tabs().next().is_some());
        for mut w in adopted {
            w.key = self.panels.free_key(w.tabs()[0].key());
            self.panels.popped.push(w);
        }
        // Main window: its outer top-left on the screen (None on Wayland).
        let origin = ctx.input(|i| {
            let v = i.viewport();
            match (v.outer_rect, v.inner_rect) {
                (Some(_), Some(inner)) => Some(inner.min),
                _ => None,
            }
        });
        let use_mobile_float =
            cfg!(target_os = "android") || rostudio_core::rostudio_settings::mobile_floating_windows();
        // (Tabs dragged out of the main dock stay floating inside it.)
        for mv in std::mem::take(&mut self.ed.ui.dock_moves) {
            match &mv {
                crate::panels::DockMove::Float(t) => {
                    crate::panels::record_homes(&self.dock, &mut self.panels.homes);
                    let Some(found) = self.dock.find_tab(t) else { continue };
                    let Some(tab) = self.dock.remove_tab(found) else { continue };
                    if use_mobile_float {
                        let title = self.ed.resolved_tab_title(&tab);
                        let init_size = crate::plugin_host::widgets_ui::float_size(&tab)
                            .map(|s| egui::vec2(s[0].max(60.0), s[1].max(40.0)));
                        let init_pos = init_size.map(|sz| dock_rect.center() - sz * 0.5);
                        self.mobile_windows.open_or_focus_with_size(tab, title, dock_rect, init_size, init_pos);
                    } else {
                        let surface = self.dock.add_window(vec![tab]);
                        if let Some(w) = self.dock.get_window_state_mut(surface) {
                            let size = egui::vec2(420.0, 320.0);
                            w.set_position(dock_rect.center() - size * 0.5).set_size(size);
                        }
                    }
                    continue;
                }
                crate::panels::DockMove::PopOut(t) if use_mobile_float => {
                    crate::panels::record_homes(&self.dock, &mut self.panels.homes);
                    if let Some(found) = self.dock.find_tab(t) {
                        if let Some(tab) = self.dock.remove_tab(found) {
                            let title = self.ed.resolved_tab_title(&tab);
                            let init_size = crate::plugin_host::widgets_ui::float_size(&tab)
                                .map(|s| egui::vec2(s[0].max(60.0), s[1].max(40.0)));
                            let init_pos = init_size.map(|sz| dock_rect.center() - sz * 0.5);
                            self.mobile_windows.open_or_focus_with_size(tab, title, dock_rect, init_size, init_pos);
                        }
                    }
                    continue;
                }
                crate::panels::DockMove::Unfloat(t) => {
                    if let Some(found) = self.dock.find_tab(t).filter(|p| !p.surface.is_main()) {
                        if let Some(tab) = self.dock.remove_tab(found) {
                            // (not the remembered whole-layout snapshot: it was
                            // taken with this tab floating and would float it again)
                            let mut homes = self.panels.homes.clone();
                            homes.remove("__topology");
                            crate::panels::place(&mut self.dock, tab, &homes);
                        }
                    }
                    continue;
                }
                crate::panels::DockMove::DockAll => {
                    let ids: Vec<String> = self.mobile_windows.windows().iter().map(|w| w.id.clone()).collect();
                    for id in ids {
                        if let Some(tab) = self.mobile_windows.close(&id) {
                            if self.dock.find_tab(&tab).is_none() {
                                crate::panels::place(&mut self.dock, tab, &self.panels.homes);
                            }
                        }
                    }
                }
                _ => {}
            }
            // A popped tab opens about where it sat, at its size.
            let tab = match &mv {
                crate::panels::DockMove::PopOut(t) => Some(*t),
                _ => None,
            };
            let rect = tab
                .and_then(|t| self.dock.find_main_surface_tab(&t))
                .and_then(|(n, _)| self.dock.main_surface()[n].get_leaf().map(|l| l.rect))
                .filter(|r| r.is_finite() && r.width() > 50.0 && r.height() > 50.0)
                .unwrap_or_else(|| egui::Rect::from_center_size(dock_rect.center(), egui::vec2(420.0, 320.0)));
            let size = [(rect.width() * zoom).max(320.0), (rect.height() * zoom).max(220.0)];
            let pos = origin.filter(|_| rect.is_finite()).map(|o| [(o.x + rect.min.x) * zoom, (o.y + rect.min.y) * zoom]);
            self.panels.apply(&mut self.dock, mv, size, pos);
        }
    }
}

impl eframe::App for RoStudioApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::current().canvas.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self) {
        crate::crash::begin_shutdown();
        rostudio_core::crash::begin_shutdown();
        crate::studio_settings::flush();
        rostudio_core::rostudio_settings::flush();
        rostudio_render::pipeline_cache::save(true);
        crate::plugin_host::widgets_ui::on_exit();
        if !self.ed.game.doc.dirty() {
            crate::autosave::clear_for_doc(&self.ed.game.doc);
        }
        if let Some(s) = self.layout.as_mut() {
            s.save(&self.dock, &self.panels, &self.mobile_windows, &self.ed);
        }
    }
    /// eframe's own save moments (every 30 s, the activity losing its
    /// surface): on Android the loop can end without `on_exit` (a destroyed
    /// activity leaves the process, src/android/lifecycle.rs), so the layout
    /// goes to disk here too.
    #[cfg(target_os = "android")]
    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        if let Some(s) = self.layout.as_mut() {
            s.save(&self.dock, &self.panels, &self.mobile_windows, &self.ed);
        }
        if crate::android::lifecycle::is_backgrounded() {
            let is_start = self.ed.start.visible && self.ed.game.doc.id == self.ed.start.doc_id;
            if !is_start {
                self.ed.autosave.flush_sync(&self.ed.game.doc, self.ed.game.play.is_some());
            }
            self.watchdog.hidden();
            if let (Some(r), Some(rs)) = (self.ed.game.renderer.as_mut(), self.ed.game.render_state.as_ref()) {
                r.release_transient_targets(rs);
                self.ed.game.vf_draw_cache = Default::default();
            }
            self.ed.game.assets.clear_memory();
            self.ed.game.textures.trim();
            self.ed.toolbox.thumbs.clear_mem();
            rostudio_core::assets::clear_static_caches();
            rostudio_engine::runtime::domains::media::clear_pcm_cache();
            rostudio_engine::bytecode_cache::clear_memory();
            rostudio_render::hsr::clear_caches();
            rostudio_render::wrap::clear_caches();
            rostudio_render::skin::clear_cpu_caches();
            self.ed.plugin_ui.clear_textures();
            self.ed.plugin_bar.clear_textures();
            if let Some(lua) = self.ed.plugins.edit_lua() {
                let _ = lua.gc_collect();
            }
        }
        rostudio_render::pipeline_cache::save(true);
        // Going to the background: the free heap pages go back now, so the
        // process is judged (and kept) by what it really holds.
        rostudio_core::heap::trim();
    }
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Fingers: scroll / tap / hold / look, before egui sees them; a
        // paste brings the system clipboard's text.
        #[cfg(target_os = "android")]
        {
            // The Start Page is plain egui (lists that scroll by drag,
            // cards that are taps, long presses for menus): the finger
            // layer is for the editor's chrome and 3D view, once a place
            // is open.
            let start_page = (self.ed.start.visible && self.ed.game.doc.id == self.ed.start.doc_id)
                || self.bootstrapper.is_active();
            // Coalesce 90Hz/120Hz Android touch-move storms per TouchId before
            // hit-testing, virtual mouse, or game touch dispatch so a slow frame
            // never stalls on dozens of queued intermediate Move events.
            coalesce_touch_moves(&mut raw.events);
            let kb_open = self.keyboard.height(ctx) > 0.0;
            self.ed.virtual_mouse.process_touches(ctx, raw, &self.ed.game.touch.zones, kb_open || start_page);
            self.ed.game.touch.set_enabled(!start_page, raw);
            self.ed.game.touch.filter(ctx, raw, self.ed.game.frame_no);
            // (the clipboard first: it swaps egui-winit's pastes, Ctrl+V,
            // for the system clipboard's text; the menu's and the bar's
            // pastes come with their text)
            crate::android::clipboard::before_frame(raw);
            crate::android::ime_bridge::before_frame(ctx, raw);
            coalesce_pointer_moves(&mut raw.events);
            self.text_menu.before_frame(raw);
            self.text_bar.before_frame(raw);
            if !self.ed.scripts.portrait_queued_events.is_empty() {
                raw.events.append(&mut self.ed.scripts.portrait_queued_events);
            }
            let textbox = self.ed.textbox_focused();
            let game_box = self.ed.game.play.is_some() && self.ed.game.gui.focus.is_some();
            self.keyboard.before_frame(ctx, raw, textbox, game_box);
            let playing = self.ed.game.play_game_input();
            crate::android::lifecycle::back_pressed(ctx, raw, playing);
            // The window back in focus: the system bars hidden again, and kick repaint
            // for 1 second so resumed surfaces never sit idle waiting for a touch.
            crate::android::system_bars::before_frame(raw);
            if raw.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true))) {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("android_focus_kick_until"), Instant::now() + std::time::Duration::from_secs(1)));
                self.ed.on_android_resume_team_create();
            }
        }
        // A scripted run's window on Windows sits on the real desktop: the
        // person's (or an idle session's) mouse pointer over it would hover
        // and click like the script (a ribbon tooltip in a screenshot). Linux
        // runs them in a headless gamescope with no pointer; here the real
        // pointer is dropped before the script's own input goes in.
        if cfg!(windows)
            && (self.ed.harness.selftest.is_some() || self.ed.harness.run.screenshot.is_some() || self.ed.harness.ui_shots.is_some())
            && std::env::var_os("ROSTUDIO_VISIBLE_TESTS").is_none()
        {
            raw.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::MouseMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::PointerGone
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::Touch { .. }
                )
            });
        }
        if let Some(t) = self.ed.harness.selftest.as_mut() {
            t.inject(raw);
        }
        if !self.ed.harness.run.input.actions.is_empty() {
            self.ed.harness_inject(raw);
        }
        if let Some(u) = self.ed.harness.ui_shots.as_mut() {
            u.inject(raw);
        }
        if self.ed.game.play_game_input() && ctx.memory(|m| m.focused().is_none()) {
            rostudio_player::keys::PhysicalKeys::keep_tab_for_game(raw);
        }
        let plugin_receiving_input = self.plugin_widget_hovered_or_focused
            || self.ed.plugin_ui.has_queued_input()
            || self.ed.plugin_ui.has_text_focus()
            || self.ed.plugin_ui.core_pointer_over_sink()
            || self.ed.plugin_ui.has_active_adorn_interaction()
            || self.ed.plugins.active_plugin().is_some();
        if plugin_receiving_input
            && raw.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::MouseMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::Touch { .. }
                        | egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::Paste(_)
                )
            })
        {
            self.last_plugin_input = Some(Instant::now());
        }
        self.ed.game.phys.ingest(raw);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "android")]
        if crate::android::lifecycle::is_backgrounded() {
            return;
        }
        // eframe can run logic without a UI pass when the root is hidden.
        if ctx.input(|i| i.viewport().visible() == Some(false)) && !self.ed.on_start_page() {
            Self::tick_plugins(&mut self.ed, &mut self.last_plugin_tick, Instant::now());
            self.schedule_plugin_repaint(ctx, None);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // (a lost GPU device or one out of memory: save and restart,
        // src/android/mod.rs gpu_watch — must run BEFORE gpu_health::check()
        // so Vulkan device loss triggers Android's clean save & recovery
        // instead of panicking with a desktop message.)
        #[cfg(target_os = "android")]
        if crate::android::gpu_watch(&mut self.ed) {
            return;
        }
        rostudio_render::gpu_health::check();
        // The driver's pipeline cache goes to disk once a burst of pipeline
        // builds is over (pipeline_cache.rs): the next start skips them.
        rostudio_render::pipeline_cache::save(false);
        if let Some(message) = rostudio_render::gpu_health::take_uncaptured() {
            self.ed.warn(message);
        }
        // (a phone shows black until this frame is presented: logcat
        // `RustStdoutStderr` has the renderer's and the first frame's share
        // of its start, render.rs `ensure_pipelines` the viewport's)
        let first = self.last_ui_frame.is_none()
            && (cfg!(target_os = "android") || std::env::var_os("ROSTUDIO_STARTUP_TRACE").is_some());
        let t0 = Instant::now();
        self.last_ui_frame = Some(t0);
        if self.egui_ctx.is_none() {
            rostudio_core::load_trace::mark("first ui pass");
            self.egui_ctx = Some(ui.ctx().clone());
        }
        self.cpu_usage = frame.info().cpu_usage;
        self.frame(ui);
        if first {
            eprintln!(
                "[startup] first frame built in {} ms, {} ms after the engine's start",
                t0.elapsed().as_millis(),
                rostudio_engine::runtime::process_start().elapsed().as_millis()
            );
        }
    }
}

/// 60 Hz cadence while interacting with a plugin or shortly after user input.
const PLUGIN_ACTIVE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);
/// ~30 Hz idle fallback while at least one plugin widget is open.
const PLUGIN_WIDGET_OPEN_IDLE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);
/// Background idle fallback when no plugin widgets are open and no input arrived recently.
const PLUGIN_IDLE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
/// ~15 Hz cadence for passive plugin frame listeners while orbiting/panning the 3D camera.
const PLUGIN_CAMERA_ORBIT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(66);
/// Throttled plugin tick cadence while dragging a floating window or dock tab.
const PLUGIN_WINDOW_DRAG_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
/// Keep 60 Hz plugin responsiveness briefly after pointer, keyboard, scroll, or touch input.
const PLUGIN_RECENT_INPUT_WINDOW: std::time::Duration = std::time::Duration::from_millis(250);
/// 60 Hz cadence for playtest stepping when the surface is occluded or minimized.
const HIDDEN_PLAY_INTERVAL: std::time::Duration = std::time::Duration::from_micros(16_667);
/// 20 Hz cadence for Team Create polling when no redraws are arriving.
const HIDDEN_LIVE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
/// Interval between background MCP ticks while the window is hidden or occluded.
const HIDDEN_MCP_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);

impl RoStudioApp {
    /// Unified Android orientation controller across Script Editor portrait mode
    /// and Assistant portrait fullscreen so neither overrides the other.
    /// Returns the active Script tab `Ref` when Scripting mode is active
    /// (maximized fullscreen, focused in dock, or active tab in the main viewport leaf).
    fn active_script_in_dock(&mut self) -> Option<rbx_dom_weak::types::Ref> {
        if let Some(r) = self.ed.maximized_script() {
            return Some(r);
        }
        if let Some((_, Tab::Script(r))) = self.dock.find_active_focused() {
            if self.ed.game.doc.dom.get_by_ref(*r).is_some() {
                return Some(*r);
            }
        }
        if let Some((n, _)) = self.dock.find_main_surface_tab(&Tab::Viewport) {
            if let egui_dock::Node::Leaf(l) = &self.dock.main_surface()[n] {
                if let Some(Tab::Script(r)) = l.tabs.get(l.active.0) {
                    if self.ed.game.doc.dom.get_by_ref(*r).is_some() {
                        return Some(*r);
                    }
                }
            }
        }
        None
    }

    fn sync_orientation_unified(&mut self, script_active: bool, assistant_fullscreen: bool) {
        let script_portrait =
            script_active && self.ed.game.play.is_none() && self.ed.scripts.script_portrait;
        let want_portrait = script_portrait || (assistant_fullscreen && self.ed.game.play.is_none());
        if self.last_applied_portrait != Some(want_portrait) {
            self.last_applied_portrait = Some(want_portrait);
            #[cfg(target_os = "android")]
            crate::android::orientation::set_portrait(want_portrait);
        }
    }

    /// Drives non-visual work between frames: idle plugin/audio ticks, plus hidden-window
    /// simulation, Team Create sync, and background MCP execution when no frames are presented.
    pub fn tick_between_frames(&mut self, now: Instant, hidden: bool) -> Option<Instant> {
        let next_plugin = self.tick_plugins_between_frames(now);
        if !hidden {
            return next_plugin;
        }
        let next_sim = self.hidden_tick(now);
        let next_mcp = self.pump_background_mcp(now);
        [next_plugin, next_sim, next_mcp].into_iter().flatten().min()
    }

    /// Drives pending MCP requests from the event loop when redraw frames are paused.
    fn pump_background_mcp(&mut self, now: Instant) -> Option<Instant> {
        let egui_ctx = self.egui_ctx.as_ref()?.clone();
        self.ed.mcp_tick(&egui_ctx);
        if self.ed.mcp.has_work() {
            Some(now + HIDDEN_MCP_INTERVAL)
        } else {
            None
        }
    }

    /// Computes the background simulation cadence, or `None` when hidden ticking is disabled.
    fn hidden_interval(&self) -> Option<std::time::Duration> {
        let ed = &self.ed;
        let paused_by_pref =
            rostudio_core::rostudio_settings::performance_value("background") == "pause";
        let frame_locked = ed.game.fixed_dt.is_some()
            || ed.harness.run.screenshot.is_some()
            || ed.harness.run.bench.is_some()
            || ed.harness.selftest.is_some()
            || ed.place_loading();
        if paused_by_pref || frame_locked {
            return None;
        }
        if ed.game.play.is_some() {
            Some(HIDDEN_PLAY_INTERVAL)
        } else if ed.live_session_open() {
            Some(HIDDEN_LIVE_INTERVAL)
        } else {
            None
        }
    }

    /// Advances simulation and Team Create without rendering while the compositor skips frames.
    fn hidden_tick(&mut self, now: Instant) -> Option<Instant> {
        let cadence = self.hidden_interval()?;
        if now.saturating_duration_since(self.last_hidden_tick) >= cadence {
            let _scope = rostudio_core::bench::scope("hidden_tick");
            self.last_hidden_tick = now;
            self.watchdog.hidden();
            let ed = &mut self.ed;
            ed.game.frame_no += 1;
            let dt = now.saturating_duration_since(ed.last_frame).as_secs_f32();
            ed.last_frame = now;
            ed.game.poll_assets();
            ed.flush_output_changes();
            if ed.game.play.is_some() {
                let step = ed.game.play_step(dt);
                ed.play_tick_hidden(step);
            }
            if let Some(ctx) = self.egui_ctx.clone() {
                ed.hud.viewport_drawn = false;
                ed.cloud_poll(&ctx);
            }
        }
        self.hidden_interval().map(|next| self.last_hidden_tick + next)
    }

    fn plugin_has_recent_input(&self, now: Instant) -> bool {
        self.last_plugin_input
            .is_some_and(|t| now.saturating_duration_since(t) <= PLUGIN_RECENT_INPUT_WINDOW)
    }

    fn camera_orbiting_3d(&self) -> bool {
        self.ed.game.look_grab.is_some()
            || self.ed.game.touch.mode().is_some_and(|m| {
                matches!(
                    m,
                    rostudio_engine::touch_input::Mode::Look
                        | rostudio_engine::touch_input::Mode::Multi
                )
            })
    }

    fn plugin_tick_interval(&self, now: Instant, active_audio: bool) -> std::time::Duration {
        let plugin_active = self.ed.plugins.active_plugin().is_some();
        let plugin_ui_visible = self.any_plugin_widget_open
            || plugin_active
            || !self.ed.plugin_ui.core_adorn_screen_rects().is_empty();
        let direct_plugin_interaction = self.ed.plugin_ui.has_queued_input()
            || self.plugin_widget_hovered_or_focused
            || self.ed.plugin_ui.has_text_focus()
            || self.ed.plugin_ui.core_pointer_over_sink()
            || self.ed.plugin_ui.has_active_adorn_interaction();
        // While actively orbiting/moving the 3D camera (e.g. touch look or joystick),
        // throttle background plugin RenderStepped/Heartbeat loops (such as Eclipse's
        // 100+ per-frame hooks) even when an animation widget is open, unless the user
        // is directly interacting with plugin UI or a gizmo adornment.
        if self.camera_orbiting_3d() && !direct_plugin_interaction && self.ed.plugins.has_frame_listeners() {
            return PLUGIN_CAMERA_ORBIT_INTERVAL;
        }
        let recent_input = plugin_ui_visible && self.plugin_has_recent_input(now);
        let responsive = direct_plugin_interaction
            || self.ed.plugins.has_urgent_work()
            || recent_input
            || (self.ed.plugin_ui.has_open_animation_widget() && active_audio);
        if responsive {
            PLUGIN_ACTIVE_INTERVAL
        } else if self.ed.plugins.has_frame_listeners() {
            if active_audio || plugin_ui_visible {
                PLUGIN_WIDGET_OPEN_IDLE_INTERVAL
            } else {
                PLUGIN_IDLE_INTERVAL
            }
        } else if active_audio || plugin_ui_visible {
            PLUGIN_WIDGET_OPEN_IDLE_INTERVAL
        } else {
            PLUGIN_IDLE_INTERVAL
        }
    }

    pub fn tick_plugins_between_frames(&mut self, now: Instant) -> Option<Instant> {
        let active_audio = self.ed.game.play.is_none() && self.ed.game.edit_audio.has_active();
        if self.ed.place_loading() || self.ed.on_start_page() || (!self.ed.plugins.needs_idle_tick() && !active_audio) {
            return None;
        }
        let interval = self.plugin_tick_interval(now, active_audio);
        if now >= self.last_plugin_tick + interval {
            Self::tick_plugins(&mut self.ed, &mut self.last_plugin_tick, now);
            self.ed.edit_audio_tick();
            self.plugins_ticked_between_frames = true;
        }
        let still_audio = self.ed.game.play.is_none() && self.ed.game.edit_audio.has_active();
        (!self.ed.place_loading() && (self.ed.plugins.needs_idle_tick() || still_audio))
            .then(|| self.last_plugin_tick + self.plugin_tick_interval(now, still_audio))
    }

    fn tick_plugins(ed: &mut Editor, last_tick: &mut Instant, now: Instant) {
        let _p = rostudio_core::bench::scope("plugin_tick");
        let dt = now.saturating_duration_since(std::mem::replace(last_tick, now)).as_secs_f32();
        let step = ed.game.fixed_dt.map_or_else(|| frame_grid(dt) as f64, f64::from);
        ed.plugin_tick(step);
    }

    fn schedule_plugin_repaint(&self, ctx: &egui::Context, frame_start: Option<Instant>) {
        let ed = &self.ed;
        if !ed.place_loading() && !ed.on_start_page() && ed.plugins.needs_idle_tick() {
            let now = frame_start.unwrap_or_else(Instant::now);
            let plugin_active = ed.plugins.active_plugin().is_some();
            let plugin_ui_visible = self.any_plugin_widget_open
                || plugin_active
                || !ed.plugin_ui.core_adorn_screen_rects().is_empty();
            let recent_input = plugin_ui_visible && self.plugin_has_recent_input(now);
            let direct_plugin_interaction = ed.plugin_ui.has_queued_input()
                || self.plugin_widget_hovered_or_focused
                || ed.plugin_ui.has_text_focus()
                || ed.plugin_ui.core_pointer_over_sink()
                || ed.plugin_ui.has_active_adorn_interaction();
            let active_plugin_ui = !(self.camera_orbiting_3d() && !direct_plugin_interaction)
                && (direct_plugin_interaction
                    || ed.plugins.has_urgent_work()
                    || recent_input);
            if active_plugin_ui {
                ctx.request_repaint();
            } else {
                let wait = if ed.plugins.has_frame_listeners() {
                    if self.camera_orbiting_3d() {
                        PLUGIN_CAMERA_ORBIT_INTERVAL
                    } else if plugin_ui_visible {
                        PLUGIN_WIDGET_OPEN_IDLE_INTERVAL
                    } else {
                        PLUGIN_IDLE_INTERVAL
                    }
                } else if !plugin_ui_visible {
                    PLUGIN_IDLE_INTERVAL
                } else {
                    let idle_cap = PLUGIN_WIDGET_OPEN_IDLE_INTERVAL;
                    ed.plugins
                        .next_idle_wake()
                        .map(|w| w.clamp(PLUGIN_ACTIVE_INTERVAL, idle_cap))
                        .unwrap_or(idle_cap)
                };
                let elapsed = frame_start.map(|s| s.elapsed()).unwrap_or_default();
                let remain = wait.saturating_sub(elapsed);
                if remain.is_zero() {
                    ctx.request_repaint();
                } else {
                    ctx.request_repaint_after(remain);
                }
            }
        }
    }

    fn refresh_plugin_widget_activity(&mut self, ctx: &egui::Context, frame_start: Option<Instant>) {
        let ptr_pos = ctx.input(|i| i.pointer.latest_pos().or_else(|| i.pointer.interact_pos()));
        let mut any_open = false;
        let mut hovered = false;
        for (_, rect) in self.ed.plugin_widget_rects() {
            any_open = true;
            if ptr_pos.is_some_and(|p| rect.contains(p)) {
                hovered = true;
            }
        }
        let interactive_on_widget = hovered
            && ctx.input(|i| {
                i.pointer.any_down()
                    || i.pointer.any_pressed()
                    || i.pointer.any_released()
                    || i.pointer.any_click()
                    || i.smooth_scroll_delta != egui::Vec2::ZERO
            });
        self.any_plugin_widget_open = any_open;
        self.plugin_widget_hovered_or_focused = hovered
            || self.ed.plugin_ui.has_text_focus()
            || self.ed.plugin_ui.core_pointer_over_sink();
        if self.ed.plugin_ui.has_queued_input() || interactive_on_widget {
            self.last_plugin_input = Some(Instant::now());
            ctx.request_repaint();
        }
        self.schedule_plugin_repaint(ctx, frame_start);
    }

    /// One frame, in eframe's window or offscreen (src/offscreen.rs).
    pub fn frame(&mut self, ui: &mut egui::Ui) {
        // A display frame ends here and the next begins (the profiler gathers
        // every thread's records at this boundary).
        #[cfg(not(target_os = "android"))]
        let native_frames = crate::native_loop::NATIVE_FRAMES.load(std::sync::atomic::Ordering::Relaxed);
        // (the Android activity runs eframe's own loop, src/android/mod.rs:
        // no native_loop to mark the frames, so they are marked here)
        #[cfg(target_os = "android")]
        let native_frames = false;
        if !native_frames {
            rostudio_core::profiler::frame(rostudio_core::profiler::FrameKind::Render);
        }
        // (the whole frame, for --bench: the editor's and --no-ui's alike)
        let _frame_scope = rostudio_core::bench::scope("frame");
        rostudio_core::sim_clock::advance();
        let ctx = ui.ctx().clone();
        self.watchdog.begin(ctx.input(|i| !i.viewport().minimized.unwrap_or(false)) && (self.ed.game.play.is_some() || self.ed.harness.run.screenshot.is_some()));
        // The panels end above the soft keyboard while a field is typed in
        // — except a game's TextBox: the keyboard then lies over the
        // window, as it does over a phone's games (the panels laid out
        // above it leave a landscape phone a view a few lines tall, the
        // box typed into squeezed or off it, the status bar in its
        // place), and the view slides up to show the box
        // (Editor::keyboard_pan). Which of the two: android/keyboard.rs
        // `over`, decided in raw_input_hook with the safe-area inset.
        #[cfg(target_os = "android")]
        {
            if let Some(level) = crate::android::lifecycle::take_trim_level() {
                // ComponentCallbacks2: RUNNING_CRITICAL = 15 (foreground), MODERATE = 60, COMPLETE = 80 (background).
                // Never destroy active foreground viewport/GUI targets on level == 15: doing so stalls the UI
                // thread and forces immediate GPU reallocation on the next frame (causing a RAM/FPS thrash loop).
                static LAST_FG_TRIM_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let background_critical = level >= 60;
                let should_run = if background_critical {
                    true
                } else {
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    let prev = LAST_FG_TRIM_MS.load(std::sync::atomic::Ordering::Relaxed);
                    if now_ms.saturating_sub(prev) >= 30_000 {
                        LAST_FG_TRIM_MS.store(now_ms, std::sync::atomic::Ordering::Relaxed);
                        true
                    } else {
                        false
                    }
                };
                if should_run {
                    let rs = self.ed.game.render_state.clone();
                    self.ed.game.trim_memory(rs.as_ref(), background_critical);
                    self.ed.toolbox.thumbs.clear_mem();
                    if level >= 15 {
                        rostudio_render::skin::clear_cpu_caches();
                        rostudio_render::hsr::clear_caches();
                        rostudio_render::wrap::clear_caches();
                        if background_critical {
                            self.ed.game.doc.trim_history_emergency();
                            rostudio_physics::physics_mesh::clear_shape_cache();
                            self.ed.plugin_ui.clear_textures();
                            self.ed.plugin_bar.clear_textures();
                            if let Some(lua) = self.ed.plugins.edit_lua() {
                                let _ = lua.gc_collect();
                            }
                            if self.ed.game.play.is_some() {
                                self.ed.game.queue_play_side(rostudio_engine::runtime::Side::Client, |rt, _, _| {
                                    let _ = rt.lua.gc_collect();
                                });
                                self.ed.game.queue_play_side(rostudio_engine::runtime::Side::Server, |rt, _, _| {
                                    let _ = rt.lua.gc_collect();
                                });
                            }
                        } else {
                            if let Some(lua) = self.ed.plugins.edit_lua() {
                                if level >= 15 && lua.used_memory() > 32 * 1024 * 1024 {
                                    let _ = lua.gc_collect();
                                } else {
                                    let _ = lua.gc_step();
                                }
                            }
                            if self.ed.game.play.is_some() {
                                self.ed.game.queue_play_side(rostudio_engine::runtime::Side::Client, move |rt, _, _| {
                                    if level >= 15 && rt.lua.used_memory() > 32 * 1024 * 1024 {
                                        let _ = rt.lua.gc_collect();
                                    } else {
                                        let _ = rt.lua.gc_step();
                                    }
                                });
                                self.ed.game.queue_play_side(rostudio_engine::runtime::Side::Server, move |rt, _, _| {
                                    if level >= 15 && rt.lua.used_memory() > 32 * 1024 * 1024 {
                                        let _ = rt.lua.gc_collect();
                                    } else {
                                        let _ = rt.lua.gc_step();
                                    }
                                });
                            }
                        }
                    }
                    crate::android::memory::log_trim(level, background_critical);
                }
            }
            self.poll_android_insets(&ctx);
            let cutout_mode = rostudio_core::rostudio_settings::display_cutout_mode();
            if cutout_mode != self.last_cutout_mode {
                self.last_cutout_mode = cutout_mode;
                crate::android::jni::set_display_cutout_mode(cutout_mode == "avoid");
            }
            self.ed.keyboard_cover = self.keyboard.cover(&ctx);
            self.keyboard.shrink(ui);
            if cutout_mode == "safe_pad" && !self.play_fills_screen() && !self.ed.harness.run.no_ui {
                let ppp = ctx.pixels_per_point().max(0.5);
                let px = crate::android::jni::display_cutout_insets();
                let cut_l = (px[0].max(0) as f32) / ppp;
                let cut_t = (px[1].max(0) as f32) / ppp;
                let cut_r = (px[2].max(0) as f32) / ppp;
                let cut_b = if self.keyboard.room(&ctx) > 0.0 { 0.0 } else { (px[3].max(0) as f32) / ppp };
                if cut_l > 0.5 {
                    egui::Panel::left("cutout_pad_left")
                        .exact_size(cut_l)
                        .resizable(false)
                        .frame(egui::Frame::new().fill(theme::current().canvas))
                        .show(ui, |_| {});
                }
                if cut_r > 0.5 {
                    egui::Panel::right("cutout_pad_right")
                        .exact_size(cut_r)
                        .resizable(false)
                        .frame(egui::Frame::new().fill(theme::current().canvas))
                        .show(ui, |_| {});
                }
                if cut_t > 0.5 {
                    egui::Panel::top("cutout_pad_top")
                        .exact_size(cut_t)
                        .resizable(false)
                        .frame(egui::Frame::new().fill(theme::current().canvas))
                        .show(ui, |_| {});
                }
                if cut_b > 0.5 {
                    egui::Panel::bottom("cutout_pad_bottom")
                        .exact_size(cut_b)
                        .resizable(false)
                        .frame(egui::Frame::new().fill(theme::current().canvas))
                        .show(ui, |_| {});
                }
            }
        }
        // Files opened from Finder (double-click, Open With, the Dock icon).
        #[cfg(target_os = "macos")]
        for p in crate::macos::take_opened() {
            self.ed.request(PendingAction::Open(Some(p)));
        }
        // Files handed over by a file manager while the editor runs (a
        // second activity's VIEW intent: src/android/intent.rs), and the
        // opening marker of src/android/storage.rs once the start settled.
        #[cfg(target_os = "android")]
        {
            for p in crate::android::storage::take_opened() {
                if Editor::is_model_file(&p) {
                    let parent = self.ed.game.doc.default_parent();
                    self.ed.insert_model_file_into(p, Some(parent));
                } else {
                    self.ed.request(PendingAction::Open(Some(p)));
                }
            }
            crate::android::storage::settle();
        }
        // The first frames after the activity's surface came up are drawn
        // whatever the event loop says: a redraw request that arrives while
        // the first frame is still being set up has been seen to go
        // missing, leaving the window black until the next resume.
        #[cfg(target_os = "android")]
        {
            let focus_kick = ctx.data(|d| d.get_temp::<Instant>(egui::Id::new("android_focus_kick_until")))
                .is_some_and(|until| Instant::now() < until);
            if self.ed.harness.run.started.elapsed() < std::time::Duration::from_secs(3) || focus_kick {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            if !self.play_fills_screen() {
                crate::android::touch::auto_zoom(&mut self.ed, &ctx);
            }
            // Native Android graphics driver path (no Turnip/PanVK activation).
        }
        let ed = &mut self.ed;
        ed.poll_file_dialogs();
        ed.poll_local_load();
        self.crash_dialog.show(&ctx);
        #[cfg(target_os = "android")]
        let bootstrapper_active = self.bootstrapper.is_active();
        #[cfg(not(target_os = "android"))]
        let bootstrapper_active = false;
        if !bootstrapper_active {
            if let crate::update::Action::Restart = self.updater.show(&ctx) {
                ed.request(PendingAction::Restart);
            }
            if self.changelog_screen.is_visible() {
                ed.game.touch.zones.ui.push(ctx.content_rect());
            }
            if let crate::changelog_screen::ChangelogAction::Finished =
                self.changelog_screen.show(&ctx)
            {
                rostudio_core::rostudio_settings::set_last_seen_version(env!("CARGO_PKG_VERSION"));
            }
        }
        ed.game.frame_no += 1;
        if ed.game.frame_no >= 4 {
            crate::mark_graphics_boot_ok();
        }
        let frame_start = Instant::now();
        // The CPU governor's frame hint (src/android/perf_hint.rs): the
        // last frame's time on the CPU (eframe's, without the wait for the
        // display) against this frame's budget, the display's period.
        // (Performance > Editor frame limit is native_loop.rs's pacing,
        // which the activity's eframe loop hasn't: vsync sets the rate on
        // a phone.)
        #[cfg(target_os = "android")]
        if let Some(cpu) = self.cpu_usage {
            let hz = if self.refresh_hz > 1.0 { self.refresh_hz } else { 60.0 };
            let cpu_s = if cpu.is_finite() { cpu.clamp(0.0, 10.0) } else { 0.0 };
            crate::android::perf_hint::frame(
                std::time::Duration::from_secs_f32(cpu_s),
                std::time::Duration::from_secs_f32(1.0 / hz),
            );
        }
        let _causes = ctx.repaint_causes();
        let now = Instant::now();
        let dt = now.duration_since(ed.last_frame).as_secs_f32();
        ed.last_frame = now;
        rostudio_core::load_trace::frame(ed.game.frame_no.saturating_sub(1) as u64, dt as f64 * 1000.0);
        // The status bar's fps counts the frames that followed the frame
        // before at once — asked for by it, or brought by input — not the
        // ones a timer woke the editor for (a poll, a tooltip, a sway) or
        // the first after an idle pause: eframe draws on request, and on a
        // phone, where no pointer hovers, a still editor's few frames a
        // second are its idleness, not its frame rate.
        // (a frame longer than this follows an idle pause, not slow drawing)
        const IDLE_PAUSE_S: f32 = 0.25;
        let continuous = ed.game.play.is_some()
            || ed.game.is_starting_play()
            || ed.ui.anim.playing
            || ed.ui.smart_bones.shake.active
            || ctx.requested_repaint_last_pass();
        let is_idle_gap = !continuous && dt >= IDLE_PAUSE_S;
        if dt > 0.0 && !is_idle_gap && dt < 2.0 {
            let prev_dt = if ed.fps > 0.5 { 1.0 / ed.fps } else { dt };
            let avg_dt = prev_dt * 0.85 + dt * 0.15;
            ed.fps = if avg_dt > 0.0 { 1.0 / avg_dt } else { 0.0 };
        } else if is_idle_gap {
            ed.fps = 0.0;
        }
        ed.hud = HudStats::default();
        ed.game.poll_assets();
        ed.flush_output_changes();
        self.watchdog.stage("asset polling", "Play tick: scripts/physics");
        if ed.game.is_starting_play() {
            ed.poll_pending_play_start(&ctx);
        }
        if ed.game.play.is_some() {
            let step = ed.game.play_step(dt);
            if ed.game.fixed_dt.is_some() && ed.harness.run.play_started.is_some() {
                *ed.harness.run.play_game_time.get_or_insert(0.0) += step;
            }
            let _p = rostudio_core::bench::scope("play_tick");
            ed.play_tick(&ctx, step);
        }
        self.watchdog.stage("Play tick", "plugins");
        if !self.play_fills_screen() {
            if ctx.input(|i| i.viewport().visible() != Some(false)) && !self.ed.on_start_page() {
                let sep_dragged_tick = ctx.data(|d| d.get_temp::<bool>(egui::Id::new("egui_dock_separator_dragged")).unwrap_or(false));
                let window_or_tab_drag = ctx.dragged_id().is_some()
                    && self.ed.drag.is_none()
                    && !self.ed.plugin_ui.has_queued_input()
                    && !self.ed.plugin_ui.core_pointer_over_sink()
                    && !self.ed.plugin_ui.has_active_adorn_interaction()
                    && {
                        let drag_origin = ctx.input(|i| {
                            i.pointer
                                .press_origin()
                                .or_else(|| i.pointer.latest_pos())
                                .or_else(|| i.pointer.interact_pos())
                        });
                        !drag_origin.is_some_and(|p| {
                            self.ed.plugin_widget_rects().into_iter().any(|(_, r)| r.contains(p))
                        })
                    };
                let active_audio =
                    self.ed.game.play.is_none() && self.ed.game.edit_audio.has_active();
                let tick_interval = if window_or_tab_drag {
                    PLUGIN_WINDOW_DRAG_INTERVAL
                } else {
                    self.plugin_tick_interval(now, active_audio)
                };
                let plugin_due = self.ed.game.fixed_dt.is_some()
                    || (!window_or_tab_drag && tick_interval <= PLUGIN_ACTIVE_INTERVAL)
                    || now.saturating_duration_since(self.last_plugin_tick) >= tick_interval;
                let ticked_between = std::mem::take(&mut self.plugins_ticked_between_frames);
                if (!sep_dragged_tick && !ticked_between && plugin_due) || self.ed.plugin_ui.has_queued_input() {
                    let rev_before = self.ed.game.doc.revision;
                    Self::tick_plugins(&mut self.ed, &mut self.last_plugin_tick, now);
                    self.ed.edit_audio_tick();
                    if self.ed.plugin_ui.has_queued_input()
                        || (!window_or_tab_drag && self.plugin_widget_hovered_or_focused)
                        || (self.ed.game.doc.revision != rev_before && self.ed.plugins.active_plugin().is_some())
                    {
                        ctx.request_repaint();
                    }
                }
                self.schedule_plugin_repaint(&ctx, Some(now));
            }
            self.watchdog.stage("plugins", "project and scene synchronization");
            let ed = &mut self.ed;
            ed.project_tick();
            ed.file_sync_tick();
            ed.template_preview_tick();
            ed.plugins_tick();
            if ed.builtin_tools.use_native(rostudio_core::rostudio_settings::BuiltinTool::Toolbox) {
                ed.toolbox_tick(&ctx);
            }
            ed.asset_manager_tick(&ctx);
            if ed.builtin_tools.use_native(rostudio_core::rostudio_settings::BuiltinTool::Toolbox) {
                ed.toolbox_harness_tick();
            }
        }
        if self.ed.harness.run.no_ui {
            self.no_ui_frame(ui, &ctx, frame_start, dt);
            return;
        }
        if self.play_fills_screen() {
            self.play_full_frame(ui, &ctx, frame_start, dt);
            return;
        }
        let ed = &mut self.ed;
        // A folder with several project files: which one to open.
        if let Some((dir, files)) = ed.project_choice.clone() {
            let screen = ctx.content_rect();
            let win_w = (screen.width() - 32.0).clamp(300.0, 440.0);
            let win_h = (screen.height() - 28.0).clamp(220.0, 340.0);
            let mut pick = None;
            let mut open = true;
            let mut close_clicked = false;
            egui::Window::new("Open project")
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .collapsible(false)
                .resizable(false)
                .constrain_to(screen.shrink(8.0))
                .fixed_size(egui::vec2(win_w, win_h))
                .frame(
                    egui::Frame::window(&ctx.global_style())
                        .fill(theme::current().chrome)
                        .stroke(egui::Stroke::new(1.0, theme::current().divider))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::same(12)),
                )
                .open(&mut open)
                .show(&ctx, |ui| {
                    let scroll_h = (ui.available_height() - 44.0).max(100.0);
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!("{} has several project files:", dir.display()))
                                    .color(theme::current().text_dim),
                            );
                            ui.add_space(8.0);
                            for f in &files {
                                let n = crate::project::name_of(f).to_string();
                                let label = if n == "default.project.json" { format!("{n} (default)") } else { n };
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(label).strong())
                                            .min_size(egui::vec2(ui.available_width(), 30.0)),
                                    )
                                    .clicked()
                                {
                                    pick = Some(f.clone());
                                }
                                ui.add_space(4.0);
                            }
                        });
                    ui.separator();
                    ui.add_space(4.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(first) = files.first() {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("Open").strong().color(theme::current().text_on_accent))
                                        .fill(theme::current().accent)
                                        .min_size(egui::vec2(76.0, 28.0)),
                                )
                                .clicked()
                            {
                                pick = Some(first.clone());
                            }
                        }
                        if ui
                            .add(egui::Button::new("Cancel").min_size(egui::vec2(72.0, 28.0)))
                            .clicked()
                        {
                            close_clicked = true;
                        }
                    });
                });
            if close_clicked {
                open = false;
            }
            if let Some(f) = pick {
                ed.project_choice = None;
                ed.open_project(&f);
            } else if !open {
                ed.project_choice = None;
            }
        }
        ed.project_windows(&ctx);
        ed.sync_explorer_to_selection();
        {
            let _p = rostudio_core::bench::scope("scene_sync");
            ed.game.scene.sync(&mut ed.game.doc);
            ed.game.scene_synced_frame = ed.game.frame_no;
            ed.game.scene_synced_rev = (ed.game.doc.id, ed.game.doc.revision);
        }

        if ctx.input(|i| i.viewport().close_requested())
            && ed.leave_check() != crate::cloud_ui::live_status::Leave::Free
            && ed.harness.run.screenshot.is_none()
            && ed.harness.selftest.is_none()
            && ed.harness.run.bench.is_none()
            && ed.harness.ui_shots.is_none()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ed.confirm_discard = Some(PendingAction::Quit);
        }
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("reset_dock")))
            .unwrap_or(false)
        {
            // Reset Layout: panel windows close, their tabs go back too.
            let popped: Vec<Tab> = self.panels.popped_tabs().collect();
            self.panels = crate::panels::Panels::default();
            self.dock = default_dock_for(self.ed.builtin_tools);
            for t in popped {
                if self.dock.find_tab(&t).is_none()
                    && native_tab_enabled(t, self.ed.builtin_tools)
                    && !matches!(t, Tab::AvatarSettings | Tab::TerrainEditor | Tab::AnimEditor | Tab::Toolbox | Tab::AssetManager | Tab::Assistant | Tab::FileSync)
                {
                    crate::panels::place(&mut self.dock, t, &self.panels.homes);
                }
            }
        }

        self.reset_document_tabs();
        let theme_gen = theme::generation();
        if theme_gen != self.last_theme_gen {
            self.last_theme_gen = theme_gen;
            theme::apply_to_egui(&ctx);
            ctx.request_repaint();
        }
        if let Some(action) = crate::studio_settings::take_theme_ui_action() {
            use crate::file_dialog::{Kind, Purpose, Request};
            match action {
                crate::studio_settings::ThemeUiAction::ImportXmlTheme => {
                    let req = Request::new()
                        .set_title("Import XML Theme")
                        .add_filter("RoStudio XML Theme", &["xml"]);
                    self.ed.dialogs.start(Purpose::ImportXmlTheme, req, Kind::PickFile);
                }
                crate::studio_settings::ThemeUiAction::ExportXmlThemeDocs => {
                    let req = Request::new()
                        .set_title("Export XML Theme Documentation")
                        .set_file_name("rostudio-theme-guide.xml")
                        .add_filter("XML File", &["xml"]);
                    self.ed.dialogs.start(Purpose::ExportXmlThemeDocs, req, Kind::SaveFile);
                }
            }
        }
        let ed = &mut self.ed;
        if let Some(scale) = rostudio_core::rostudio_settings::ui_scale() {
            ed.ui.zoom = scale;
            ed.auto_zoom = false;
        }
        if (ctx.zoom_factor() - ed.ui.zoom).abs() > 1e-3 {
            ctx.set_zoom_factor(ed.ui.zoom);
            ctx.request_repaint();
        }
        #[cfg(target_os = "android")]
        if self.bootstrapper.is_active() {
            self.bootstrapper.show(&ctx, ui, &mut self.updater);
            self.watchdog.complete();
            return;
        }
        // The Start Page replaces the editor's chrome until something opens.
        if ed.start_page_ui(ui) {
            ed.virtual_mouse.show(&ctx, egui::Rect::NOTHING, true, &mut ed.game.touch.zones);
            ed.confirm_ui(&ctx);
            ed.import_error_modal(&ctx);
            ed.local_load_modal(&ctx);
            ed.account_window(&ctx);
            ed.cloud_windows(&ctx);
            ed.mcp_windows(&ctx);
            ed.file_sync_popover_ui(&ctx);
            ed.graphics_settings_ui(&ctx);
            ed.studio_settings_ui(&ctx);
            ed.mcp_tick(&ctx);
            if ed.harness.run.screenshot.is_some() {
                ed.harness_tick(&ctx);
                ctx.request_repaint();
            }
            if ed.game.account.busy() || ed.game.assets.busy() {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            let _ = ed;
            self.sync_orientation_unified(false, false);
            self.paint_obsidian_loading_overlay(&ctx);
            self.publish_accessibility_nodes(&ctx);
            #[cfg(target_os = "android")]
            {
                crate::android::clipboard::after_frame(&ctx);
                self.text_menu.end_frame(&ctx);
                self.keyboard.end_frame(&ctx, false, false);
            }
            self.watchdog.complete();
            return;
        }
        let is_harness = ed.harness.run.screenshot.is_some()
            || ed.harness.selftest.is_some()
            || ed.harness.run.bench.is_some()
            || ed.harness.ui_shots.is_some()
            || ed.harness.run.no_ui;
        if !is_harness {
            ed.autosave.tick(&ed.game.doc, ed.game.play.is_some());
        }
        self.watchdog.stage("scene synchronization", "dock UI and GPU viewport preparation");
        ed.shortcuts(&ctx);
        self.ed.scripts.top_bar_pointer_active = false;
        let active_script = self.active_script_in_dock();
        self.ed.ui.sync_script_ribbon_mode(active_script);
        let script_active = active_script.is_some();
        let assistant_fullscreen = self.ed.is_assistant_fullscreen() && self.ed.game.play.is_none();
        self.sync_orientation_unified(script_active, assistant_fullscreen);
        if self.ed.is_script_maximized() {
            #[cfg(target_os = "android")]
            let top_notch: i8 = {
                let screen = ctx.viewport_rect();
                let mode = rostudio_core::rostudio_settings::display_cutout_mode();
                let already_padded = if mode == "safe_pad" {
                    let ppp = ctx.pixels_per_point().max(0.5);
                    (crate::android::jni::display_cutout_insets()[1].max(0) as f32) / ppp
                } else {
                    0.0
                };
                if screen.height() > screen.width() && mode != "fullscreen_ignore" {
                    (self.android_insets.0[1].max(24.0) - already_padded)
                        .max(0.0)
                        .round()
                        .clamp(0.0, i8::MAX as f32) as i8
                } else {
                    0
                }
            };
            #[cfg(not(target_os = "android"))]
            let top_notch: i8 = 0;
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(theme::current().canvas)
                        .inner_margin(egui::Margin { top: top_notch, left: 0, right: 0, bottom: 0 }),
                )
                .show(ui, |ui| {
                    self.ed.maximized_script_ui(ui);
                });
            self.ed.mcp_windows(&ctx);
            self.ed.mcp_tick(&ctx);
            self.ed.game.touch.zones.viewport = egui::Rect::NOTHING;
            self.ed.game.touch.zones.frame = self.ed.game.frame_no;
            #[cfg(target_os = "android")]
            {
                crate::android::clipboard::after_frame(&ctx);
                self.text_menu.end_frame(&ctx);
                let want = crate::android::keyboard::wanted(&ctx, false);
                self.text_bar.end_frame(&ctx, &self.keyboard, want);
                self.ed.game.touch.zones.direct_drag.clear();
                if let Some(sr) = self.text_bar.slider_rect.or(self.ed.scripts.portrait_slider_rect) {
                    self.ed.game.touch.zones.direct_drag.push(sr);
                }
                self.keyboard.end_frame(&ctx, false, self.ed.scripts.portrait_bar_keep_kb);
            }
            self.watchdog.complete();
            return;
        }
        if self.ed.is_assistant_fullscreen() && self.ed.game.play.is_none() {
            self.ed.assistant_tick(&ctx);
            self.ed.mcp_tick(&ctx);
            #[cfg(target_os = "android")]
            let top_notch: i8 = {
                let screen = ctx.viewport_rect();
                let mode = rostudio_core::rostudio_settings::display_cutout_mode();
                let already_padded = if mode == "safe_pad" {
                    let ppp = ctx.pixels_per_point().max(0.5);
                    (crate::android::jni::display_cutout_insets()[1].max(0) as f32) / ppp
                } else {
                    0.0
                };
                if screen.height() > screen.width() && mode != "fullscreen_ignore" {
                    (self.android_insets.0[1].max(24.0) - already_padded)
                        .max(0.0)
                        .round()
                        .clamp(0.0, i8::MAX as f32) as i8
                } else {
                    0
                }
            };
            #[cfg(not(target_os = "android"))]
            let top_notch: i8 = 0;
            // `self.keyboard.shrink(ui)` already ran on the root `ui` above so the
            // fullscreen Assistant layout shifts cleanly above the Android keyboard.
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(theme::current().canvas)
                        .inner_margin(egui::Margin { top: top_notch, left: 0, right: 0, bottom: 0 }),
                )
                .show(ui, |ui| {
                    self.ed.assistant_ui(ui);
                });
            self.ed.game.touch.zones.viewport = egui::Rect::NOTHING;
            self.ed.game.touch.zones.frame = self.ed.game.frame_no;
            #[cfg(target_os = "android")]
            {
                crate::android::clipboard::after_frame(&ctx);
                self.text_menu.end_frame(&ctx);
                let want = crate::android::keyboard::wanted(&ctx, false);
                self.text_bar.end_frame(&ctx, &self.keyboard, want);
                self.ed.game.touch.zones.direct_drag.clear();
                if let Some(sr) = self.text_bar.slider_rect {
                    self.ed.game.touch.zones.direct_drag.push(sr);
                }
                self.keyboard.end_frame(&ctx, false, false);
            }
            self.watchdog.complete();
            return;
        }
        if self.ed.plugin_mode && self.ed.game.play.is_none() {
            self.plugin_mode_frame(ui, &ctx, frame_start, dt);
            return;
        }
        #[cfg(target_os = "android")]
        let hide_ribbon_for_kb = {
            let focused_in_ribbon = ctx
                .memory(|m| m.focused())
                .is_some_and(|fid| self.ribbon_focused_id == Some(fid));
            let screen = ctx.viewport_rect();
            screen.width() > screen.height() && self.keyboard.is_docked(&ctx) && !focused_in_ribbon
        };
        #[cfg(not(target_os = "android"))]
        let hide_ribbon_for_kb = false;
        let ed = &mut self.ed;

        {
            let _p = rostudio_core::bench::scope("editor_chrome");
            let menu_resp = egui::Panel::top("menu")
                .frame(
                    egui::Frame::new()
                        .fill(theme::current().bar)
                        .inner_margin(egui::Margin::symmetric(10, 4)),
                )
                .show(ui, |ui| {
                    let _p = rostudio_core::bench::scope("menu_bar");
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        crate::obsidian_chrome::paint_cursive_wordmark(ui, "Ro-Studio", 18.5);
                        ui.add_space(8.0);
                        ed.studio_menu_bar(ui);
                    });
                });
            let mr = menu_resp.response.rect;
            ui.painter().hline(mr.x_range(), mr.max.y, egui::Stroke::new(1.0, theme::current().divider));
            let testbar_resp = egui::Panel::top("testbar")
                .frame(
                    egui::Frame::new()
                        .fill(theme::current().chrome)
                        .inner_margin(egui::Margin::symmetric(10, 5)),
                )
                .show(ui, |ui| {
                    let _p = rostudio_core::bench::scope("test_toolbar");
                    ed.studio_top_row(ui);
                });
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("rostudio_testbar_rect"), testbar_resp.response.rect));
            let effective_ribbon_collapsed = ed.ui.effective_ribbon_collapsed();
            if hide_ribbon_for_kb || effective_ribbon_collapsed {
                let tbr = testbar_resp.response.rect;
                ui.painter().hline(tbr.x_range(), tbr.max.y, egui::Stroke::new(1.0, theme::current().divider));
            }
            if !hide_ribbon_for_kb && !effective_ribbon_collapsed {
                let toolbar_resp = egui::Panel::top("toolbar")
                    .frame(
                        egui::Frame::new()
                            .fill(theme::current().chrome)
                            .inner_margin(egui::Margin::symmetric(8, 4)),
                    )
                    .show(ui, |ui| {
                        let _p = rostudio_core::bench::scope("ribbon");
                        ed.studio_ribbon(ui);
                    });
                let tr = toolbar_resp.response.rect;
                ui.painter().hline(tr.x_range(), tr.max.y, egui::Stroke::new(1.0, theme::current().divider));
                #[cfg(target_os = "android")]
                {
                    let tb_rect = toolbar_resp.response.rect;
                    let pointer_in_ribbon = ctx.input(|i| {
                        i.pointer
                            .interact_pos()
                            .or_else(|| i.pointer.press_origin())
                            .is_some_and(|p| tb_rect.contains(p))
                    });
                    self.ribbon_focused_id = ctx.memory(|m| m.focused()).filter(|fid| {
                        match ctx.read_response(*fid) {
                            Some(r) => tb_rect.intersects(r.rect),
                            // Preserve focus across DragValue's 1-frame Button -> TextEdit
                            // handoff when the newly focused TextEdit has not rendered yet.
                            None => pointer_in_ribbon || self.ribbon_focused_id == Some(*fid),
                        }
                    });
                }
                #[cfg(not(target_os = "android"))]
                let _ = toolbar_resp;
            } else {
                // Keep ribbon color popup interactive even while the ribbon is collapsed.
                ed.ribbon_color_popup(&ctx);
            }
            // Keep any currently-open tab out of minimized_tabs, and collect all minimized
            // panels (from every side) into the swipeable icon strip inside the bottom status bar.
            let is_tab_open = |t: &Tab| {
                self.dock.find_tab(t).is_some()
                    || self.panels.popped.iter().any(|w| w.dock.find_tab(t).is_some())
                    || self.mobile_windows.contains_tab(t)
            };
            self.ed.ui.minimized_tabs.retain(|t| !is_tab_open(t));
            let mut tray_tabs: Vec<Tab> = self.ed.ui.minimized_tabs.clone();
            let default_tabs: &[Tab] = if native_tab_enabled(Tab::Toolbox, self.ed.builtin_tools) {
                &[Tab::Explorer, Tab::Properties, Tab::Output, Tab::Toolbox]
            } else {
                &[Tab::Explorer, Tab::Properties, Tab::Output]
            };
            for &dt in default_tabs {
                if !is_tab_open(&dt) && !tray_tabs.contains(&dt) {
                    tray_tabs.push(dt);
                }
            }
            let min_floating = if self.mobile_windows.has_minimized() {
                self.mobile_windows.minimized_windows_with_side()
            } else {
                Vec::new()
            };

            let mut minimized_items: Vec<StatusMinimizedItem> = Vec::new();
            if !self.ed.plugin_mode && self.ed.game.play.is_none() {
                for tab in &tray_tabs {
                    let label = match *tab {
                        Tab::Plugin(n) => self.ed.plugin_widget_title(n),
                        _ => tab.title().to_string(),
                    };
                    minimized_items.push(StatusMinimizedItem::Docked {
                        tab: *tab,
                        label,
                        icon: tab.icon_name(),
                    });
                }
                for (id, title, tab, _side) in &min_floating {
                    minimized_items.push(StatusMinimizedItem::Floating {
                        id: id.clone(),
                        label: title.clone(),
                        icon: tab.icon_name(),
                    });
                }
            }

            let mut restore_floating_ids: Vec<String> = Vec::new();
            let status_resp = egui::Panel::bottom("status")
                .exact_size(30.0)
                .resizable(false)
                .frame(
                    egui::Frame::new()
                        .fill(theme::current().bar)
                        .inner_margin(egui::Margin::symmetric(8, 3)),
                )
                .show(ui, |ui| {
                    self.ed.status_bar(
                        ui,
                        &mut self.status_info_collapsed,
                        &minimized_items,
                        &mut restore_floating_ids,
                    );
                });
            let sr = status_resp.response.rect;
            ui.painter().hline(sr.x_range(), sr.min.y, egui::Stroke::new(1.0, theme::current().divider));
            self.ed.game.touch.zones.ui.push(sr);
            if !restore_floating_ids.is_empty() {
                ctx.data_mut(|d| {
                    d.insert_temp(egui::Id::new("rostudio_restore_floating_ids"), restore_floating_ids);
                });
            }
        }

        // Editor::start_run requests this when a playtest begins.
        if std::mem::take(&mut self.ed.switch_to_viewport) {
            self.ed.set_script_maximized(None);
            self.ed.scripts.portrait_bar_keep_kb = false;
            self.ed.scripts.portrait_bar_keep_kb_frames = 0;
            self.sync_orientation_unified(false, false);
            if let Some(loc) = self.dock.find_tab(&Tab::Viewport) {
                let _ = self.dock.set_active_tab(loc);
            }
        }

        self.mobile_windows.fill_hit_rects(&mut self.ed.mobile_window_rects);
        self.mobile_windows.fill_drag_handle_rects(&mut self.ed.mobile_drag_rects);
        let (sep_rects, plugin_drag_rects) = ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new("egui_dock_separator_dragged_this_frame"), false);
            let s = std::mem::take(d.get_temp_mut_or_default::<Vec<egui::Rect>>(egui::Id::new("egui_dock_separator_rects")));
            let p = std::mem::take(d.get_temp_mut_or_default::<Vec<egui::Rect>>(egui::Id::new("rostudio_plugin_direct_drag_rects")));
            (s, p)
        });
        self.ed.mobile_drag_rects.extend(sep_rects);
        if self.ed.ui.studio_settings.open {
            if let Some(r) = self.ed.ui.studio_settings.rect {
                self.ed.mobile_drag_rects.push(egui::Rect::from_min_max(r.min, egui::Pos2::new(r.max.x, (r.min.y + 36.0).min(r.max.y))));
            }
        }
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new("rostudio_modal_direct_drag"), Vec::<egui::Rect>::new());
        });
        self.ed.game.touch.zones.direct_drag.clear();
        self.ed.game.touch.zones.direct_drag.extend_from_slice(&self.ed.mobile_drag_rects);
        self.ed.game.touch.zones.direct_drag.extend(plugin_drag_rects);
        #[cfg(target_os = "android")]
        if let Some(tbr) = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("rostudio_testbar_rect"))) {
            if tbr.is_positive() {
                self.ed.game.touch.zones.direct_drag.push(tbr);
            }
        }
        // Activate the cached-viewport fast path on Frame 1 when a finger/pointer
        // starts dragging any dock separator or floating-window resize/title handle,
        // preventing a 1-frame Vulkan target reallocation stall.
        let primary_down = ctx.input(|i| i.pointer.primary_down());
        let drag_origin_on_handle = primary_down
            && ctx.input(|i| i.pointer.press_origin())
                .is_some_and(|origin| self.ed.mobile_drag_rects.iter().any(|r| r.expand(4.0).contains(origin)));
        if !primary_down {
            ctx.data_mut(|d| {
                d.insert_temp(egui::Id::new("egui_dock_separator_dragged"), false);
            });
        } else if drag_origin_on_handle {
            ctx.data_mut(|d| {
                d.insert_temp(egui::Id::new("egui_dock_separator_dragged"), true);
            });
        }
        let _dock_scope = rostudio_core::bench::scope("dock_panels");
        let windows: Vec<(String, String)> = if self.panels.popped.is_empty() {
            Vec::new()
        } else {
            self.panels.popped.iter().map(|w| (w.key.clone(), w.title())).collect()
        };
        let dock_modal_open = self.is_modal_open(&ctx);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("rostudio_modal_open"), dock_modal_open));
        rostudio_engine::touch_input::set_modal_open(dock_modal_open);
        let anim_split_active = self.ed.ui.anim.anim_open && self.ed.ui.anim.split_view;
        if !anim_split_active {
            self.ed.game.cam.target_ndc_offset = glam::Vec2::ZERO;
        }
        let mut dock_rect = egui::Rect::NOTHING;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                dock_rect = ui.max_rect();
                self.ed.ui.floating_tabs.clear();
                if anim_split_active {
                    self.ed.viewport_ui(ui);
                } else {
                    for (i, s) in self.dock.iter_surfaces_indexed() {
                        if !i.is_main() {
                            for (_, t) in s.iter_all_tabs() {
                                self.ed.ui.floating_tabs.push(*t);
                            }
                        }
                    }
                    DockArea::new(&mut self.dock)
                        .style(theme::dock_style(ui.ctx()))
                        .show_add_buttons(false)
                        .show_leaf_collapse_buttons(false)
                        .show_leaf_close_all_buttons(false)
                        .show_inside(ui, &mut Viewer { ed: &mut self.ed, window: None, windows: &windows });
                    crate::panels::clamp_dock_splits(&mut self.dock, dock_rect.size());
                }
            });
        if anim_split_active {
            if let Some(card_rect) = self.ed.show_anim_split_view(&ctx, dock_rect) {
                self.ed.mobile_window_rects.push(card_rect);
            }
        }
        drop(_dock_scope);
        self.reset_document_tabs();
        self.panel_windows(&ctx, &windows, dock_rect);
        self.ed.validate_panel_cache(&ctx);
        // Render touch-friendly in-viewport floating windows (draggable, resizable, click-to-collapse).
        self.mobile_windows.set_touch_mode(
            cfg!(target_os = "android") || rostudio_core::rostudio_settings::mobile_floating_windows(),
        );
        // Process docked minimize / restore requests.
        let min_reqs = std::mem::take(&mut self.ed.ui.minimize_requests);
        for tab in min_reqs {
            if matches!(tab, Tab::Viewport | Tab::Subplace(_)) { continue; }
            if tab == Tab::AnimEditor {
                self.ed.ui.anim.anim_open = false;
                self.ed.stop_anim_preview();
            }
            self.panels.minimize(&mut self.dock, tab);
            if !self.ed.ui.minimized_tabs.contains(&tab) {
                self.ed.ui.minimized_tabs.push(tab);
            }
        }
        let restore_reqs = std::mem::take(&mut self.ed.ui.restore_requests);
        for tab in restore_reqs {
            self.ed.ui.minimized_tabs.retain(|t| *t != tab);
            if let Tab::Plugin(n) = tab {
                self.ed.plugin_widget_show(n);
            }
            self.panels.restore(&mut self.dock, tab);
        }
        let expand_reqs = std::mem::take(&mut self.ed.ui.expand_toggle_requests);
        for tab in expand_reqs {
            self.panels.toggle_expand(&mut self.dock, tab);
        }
        let modal_open = self.is_modal_open(&ctx);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("rostudio_modal_open"), modal_open));
        rostudio_engine::touch_input::set_modal_open(modal_open);
        // Sync live DockWidgetPluginGui titles into any floating plugin windows (zero-alloc when unchanged).
        for i in 0..self.mobile_windows.windows().len() {
            if let Tab::Plugin(n) = self.mobile_windows.windows()[i].tab {
                let title = self.ed.plugin_widget_title(n);
                if self.mobile_windows.windows()[i].title != title {
                    let tab = self.mobile_windows.windows()[i].tab;
                    self.mobile_windows.set_title(&tab, title);
                }
            }
        }
        let mobile_actions = {
            let mut viewer = Viewer { ed: &mut self.ed, window: None, windows: &windows };
            self.mobile_windows.show(&ctx, dock_rect, modal_open, |ui, tab| viewer.ui(ui, tab))
        };
        let sep_drag_ended = ctx.data_mut(|d| {
            let sep_now = d.get_temp::<bool>(egui::Id::new("egui_dock_separator_dragged_this_frame")).unwrap_or(false);
            let prev = d.get_temp::<bool>(egui::Id::new("egui_dock_separator_dragged")).unwrap_or(false);
            d.insert_temp(egui::Id::new("egui_dock_separator_dragged"), sep_now);
            prev && !sep_now
        });
        if sep_drag_ended {
            ctx.request_repaint();
        }
        // Apply floating window rail restores after `mobile_windows.show` so the restored
        // window is not clamped against the click-frame dock_rect shrunken by the collapse rail.
        let deferred_restore_floating = ctx.data_mut(|d| {
            std::mem::take(d.get_temp_mut_or_default::<Vec<String>>(egui::Id::new("rostudio_restore_floating_ids")))
        });
        if !deferred_restore_floating.is_empty() {
            for id in deferred_restore_floating {
                self.mobile_windows.restore(&id);
            }
            ctx.request_repaint();
        }
        for action in mobile_actions {
            match action {
                crate::mobile_windows::MobileWindowAction::DockBack(tab) => {
                    crate::panels::place(&mut self.dock, tab, &self.panels.homes);
                }
                crate::mobile_windows::MobileWindowAction::Closed(tab) => {
                    if let Tab::Plugin(n) = tab {
                        self.ed.plugin_widget_close(n);
                    }
                    if tab == Tab::AnimEditor {
                        self.ed.ui.anim.anim_open = false;
                        self.ed.stop_anim_preview();
                    }
                    if !matches!(tab, Tab::Viewport | Tab::Script(_))
                        && !self.ed.ui.minimized_tabs.contains(&tab)
                    {
                        self.ed.ui.minimized_tabs.push(tab);
                    }
                }
            }
        }
        self.mobile_windows.fill_hit_rects(&mut self.ed.mobile_window_rects);
        self.mobile_windows.fill_drag_handle_rects(&mut self.ed.mobile_drag_rects);
        ctx.data(|d| {
            if let Some(frame_sep_rects) = d.get_temp::<Vec<egui::Rect>>(egui::Id::new("egui_dock_separator_rects")) {
                self.ed.mobile_drag_rects.extend_from_slice(&frame_sep_rects);
            }

        });
        if self.ed.ui.studio_settings.open {
            if let Some(r) = self.ed.ui.studio_settings.rect {
                self.ed.mobile_drag_rects.push(egui::Rect::from_min_max(
                    r.min,
                    egui::Pos2::new(r.max.x, (r.min.y + 36.0).min(r.max.y)),
                ));
            }
        }
        if let Some(sr) = self.ed.scripts.portrait_slider_rect {
            self.ed.mobile_drag_rects.push(sr);
        }
        let modal_drag_rects = ctx.data_mut(|d| {
            std::mem::take(d.get_temp_mut_or_default::<Vec<egui::Rect>>(egui::Id::new("rostudio_modal_direct_drag")))
        });
        self.ed.mobile_drag_rects.extend(modal_drag_rects);
        if self.ed.game.play_game_input() {
            self.ed.game.touch.zones.direct_drag.clear();
        } else {
            for &r in &self.ed.mobile_drag_rects {
                if !self.ed.game.touch.zones.direct_drag.contains(&r) {
                    self.ed.game.touch.zones.direct_drag.push(r);
                }
            }
        }
        self.reset_document_tabs();
        // Window > Explorer / Properties / Output / Avatar Settings toggles
        // (in a panel window too), new panels where Studio docks them
        // (src/panels.rs, never over the 3D view), and which panels are
        // open (their checkmarks next frame).
        use crate::panels::Location;
        // `toolbox:ui:width:<px>` (Toolbox layout checks): the side-by-side
        // split holding the Toolbox gives it that width.
        if let Some(px) = self.ed.toolbox.ui.want_width.take() {
            // The split changes after this frame's draw: a layout report
            // waits for the next one (src/toolbox/glue.rs).
            self.ed.toolbox.ui.action_seq += 1;
            if let Some(path) = self.dock.find_tab(&Tab::Toolbox) {
                let mut node = path.node;
                let tree = &mut self.dock[path.surface];
                while let Some(parent) = node.parent() {
                    if let egui_dock::Node::Horizontal(sp) = &mut tree[parent] {
                        let w = sp.rect.width();
                        if w > px {
                            let f = (px / w).clamp(0.05, 0.95);
                            sp.fraction = if node.is_left() { f } else { 1.0 - f };
                        }
                        break;
                    }
                    node = parent;
                }
            }
        }
        if let Some(on) = rostudio_engine::gui::share().microprofiler_req.take() {
            self.ed.ui.panel_requests.push((Tab::Profiler, Some(on)));
        }
        for (tab, want) in std::mem::take(&mut self.ed.ui.panel_requests) {
            if !native_tab_enabled(tab, self.ed.builtin_tools) {
                continue;
            }
            let found = self.panels.locate(&self.dock, &tab);
            let mobile_id = self
                .mobile_windows
                .windows()
                .iter()
                .find(|w| w.tab == tab)
                .map(|w| (w.id.clone(), !w.minimized));
            let is_open = found.is_some() || mobile_id.as_ref().is_some_and(|(_, vis)| *vis);
            let open = want.unwrap_or(!is_open);
            if let Some((mid, _)) = mobile_id {
                if !open {
                    self.mobile_windows.close(&mid);
                    if tab == Tab::AnimEditor {
                        self.ed.ui.anim.anim_open = false;
                        self.ed.stop_anim_preview();
                    }
                    if matches!(tab, Tab::Plugin(_)) && !self.ed.ui.minimized_tabs.contains(&tab) {
                        self.ed.ui.minimized_tabs.push(tab);
                    }
                } else {
                    let title = self.ed.resolved_tab_title(&tab);
                    self.mobile_windows.open_or_focus(tab, title, dock_rect);
                }
                continue;
            }
            match (found, open) {
                (Some(_), false) => {
                    self.panels.take(&mut self.dock, &tab);
                    if tab == Tab::AnimEditor {
                        self.ed.ui.anim.anim_open = false;
                        self.ed.stop_anim_preview();
                    }
                    if matches!(tab, Tab::Plugin(_)) && !self.ed.ui.minimized_tabs.contains(&tab) {
                        self.ed.ui.minimized_tabs.push(tab);
                    }
                }
                (Some(Location::Main(at)), true) => {
                    let _ = self.dock.set_active_tab(at);
                }
                (Some(Location::Popped(i, at)), true) => {
                    let w = &mut self.panels.popped[i];
                    let _ = w.dock.set_active_tab(at);
                    w.focus = true;
                }
                (None, true) => {
                    if tab != Tab::Assistant && self.panels.restore_window(&self.dock, tab) {
                        // Restored the hidden panel in its original OS window.
                    } else if matches!(tab, Tab::Plugin(_))
                        && (cfg!(target_os = "android") || rostudio_core::rostudio_settings::mobile_floating_windows())
                    {
                        // On Android/mobile, open ALL plugin DockWidgets directly in the draggable/resizable
                        // MobileWindowManager right inside Normal Editor Mode so plugins work immediately
                        // without requiring the user to toggle Plugin Mode.
                        let raw = crate::plugin_host::widgets_ui::float_size(&tab)
                            .unwrap_or([dock_rect.width() * 0.72, dock_rect.height() * 0.48]);
                        let max_sz = if dock_rect.is_finite() {
                            (dock_rect.size() - egui::vec2(12.0, 12.0)).max(egui::vec2(220.0, 160.0))
                        } else {
                            egui::vec2(420.0, 320.0)
                        };
                        let size = egui::vec2(raw[0].max(220.0), raw[1].max(160.0)).min(max_sz);
                        let at = if dock_rect.is_finite() { dock_rect.center() - size / 2.0 } else { egui::pos2(40.0, 40.0) };
                        let title = self.ed.resolved_tab_title(&tab);
                        self.mobile_windows.open_or_focus_with_size(tab, title, dock_rect, Some(size), Some(at));
                    } else if let Some(size) = crate::plugin_host::widgets_ui::float_size(&tab) {
                        let max_sz = if dock_rect.is_finite() {
                            (dock_rect.size() - egui::vec2(8.0, 8.0)).max(egui::vec2(60.0, 40.0))
                        } else {
                            egui::vec2(420.0, 320.0)
                        };
                        let size = egui::vec2(size[0].max(60.0), size[1].max(40.0)).min(max_sz);
                        let at = if dock_rect.is_finite() { dock_rect.center() - size / 2.0 } else { egui::pos2(40.0, 40.0) };
                        let surface = self.dock.add_window(vec![tab]);
                        if let Some(w) = self.dock.get_window_state_mut(surface) {
                            w.set_position(at).set_size(size);
                        }
                    } else if tab == Tab::Profiler && std::env::var_os("ROSTUDIO_PROFILER_DOCKED").is_some() {
                        // (checks: docked under the 3D view so a window shot shows both)
                        crate::panels::place(&mut self.dock, tab, &self.panels.homes);
                    } else if tab == Tab::Profiler {
                        // (the mockup's size, smaller on a small screen)
                        let size = egui::vec2(1440.0, 900.0).min(ctx.content_rect().size() * 0.92);
                        self.panels.pop_out(tab, [size.x, size.y], None);
                    } else if crate::panels::placement(tab.key()).floats {
                        self.panels.pop_out(tab, [420.0, 520.0], None);
                    } else {
                        crate::panels::place(&mut self.dock, tab, &self.panels.homes);
                    }
                }
                (None, false) => {}
            }
        }
        {
            crate::plugin_host::widgets_ui::set_dock_area(dock_rect);
            let (dock, panels, mobile_windows) = (&self.dock, &self.panels, &self.mobile_windows);
            self.ed.plugin_ui_note_open(|t| {
                panels.locate(dock, t).is_some() || mobile_windows.contains_tab(t)
            });
            // Float widgets' windows sized so their content is Studio's client area.
            for (tab, size) in self.ed.plugin_float_fixes() {
                if let Some(path) = self.dock.find_tab(&tab) {
                    if let Some(w) = self.dock.get_window_state_mut(path.surface) {
                        w.set_size(size);
                    }
                } else if self.mobile_windows.contains_tab(&tab) {
                    self.mobile_windows.set_size(&tab, size, dock_rect);
                }
            }
            self.ed.plugin_drag_tick(&ctx);
            self.ed.plugin_widget_shots(&ctx);
            self.refresh_plugin_widget_activity(&ctx, Some(now));
        }
        self.ed.ui.panels_open.clear();
        for (t, name) in [
            (Tab::Explorer, "Explorer"),
            (Tab::Properties, "Properties"),
            (Tab::Output, "Output"),
            (Tab::AvatarSettings, "Avatar Settings"),
            (Tab::TerrainEditor, "Terrain Editor"),
            (Tab::AnimEditor, "RuANIMATOR"),
            (Tab::Toolbox, "Toolbox"),
            (Tab::AssetManager, "Asset Manager"),
            (Tab::Assistant, "Assistant"),
            (Tab::FileSync, "File Sync"),
            (Tab::Profiler, "MicroProfiler"),
        ] {
            if self.panels.locate(&self.dock, &t).is_some()
                || self.mobile_windows.windows().iter().any(|w| !w.minimized && w.tab == t)
            {
                self.ed.ui.panels_open.insert(name);
            }
        }
        // Closing the MicroProfiler stops recording.
        if self.ed.profiler.is_some() && !self.ed.ui.panels_open.contains("MicroProfiler") {
            self.ed.profiler = None;
        }
        let ed = &mut self.ed;
        ed.open_script_tabs(&mut self.dock, &mut self.panels);
        ed.process_place_tab_actions(&mut self.dock, &mut self.panels);
        let sep_dragged = ctx.data(|d| d.get_temp::<bool>(egui::Id::new("egui_dock_separator_dragged")).unwrap_or(false));
        if !sep_dragged {
            crate::panels::record_homes(&self.dock, &mut self.panels.homes);
        }
        self.ed.ui.popped.clear();
        if !self.panels.popped.is_empty() {
            self.ed.ui.popped.extend(self.panels.popped.iter().map(|w| (w.key.clone(), w.tabs())));
        }
        // A script tab in front of the 3D view (plugin toolbar buttons
        // without ClickableWhenViewportHidden grey out: ui_ribbon.rs).
        self.ed.ui.viewport_group.clear();
        if let Some((n, _)) = self.dock.find_main_surface_tab(&Tab::Viewport) {
            if let egui_dock::Node::Leaf(l) = &self.dock.main_surface()[n] {
                self.ed.ui.viewport_hidden =
                    !matches!(l.tabs.get(l.active.0), Some(Tab::Viewport | Tab::Subplace(_)));
                self.ed.ui.viewport_group.extend_from_slice(l.tabs());
            } else {
                self.ed.ui.viewport_hidden = false;
            }
        } else {
            self.ed.ui.viewport_hidden = false;
        }
        if !sep_dragged {
            if let Some(s) = self.layout.as_mut() {
                s.tick(&ctx, &self.dock, &self.panels, &self.mobile_windows, &self.ed);
            }
        }
        let ed = &mut self.ed;
        ed.insert_popup_ui(&ctx);
        ed.about_ui(&ctx);
        ed.beta_features_ui(&ctx);
        ed.configs_window_ui(&ctx);
        ed.plugins_ui(&ctx);
        ed.graphics_settings_ui(&ctx);
        ed.studio_settings_ui(&ctx);
        ed.user_screenshot_tick(&ctx);
        rostudio_engine::runtime::domains::assets_cloud::capture::frame_tick(&ctx, ed.game.viewport_rect);
        ed.confirm_ui(&ctx);
        ed.account_window(&ctx);
        if ed.builtin_tools.use_native(rostudio_core::rostudio_settings::BuiltinTool::RigBuilder) {
            ed.character_builder_window(&ctx);
        }
        ed.smart_bones_window(&ctx);
        let sb_dt = ctx.input(|i| i.stable_dt).clamp(0.0, 0.05);
        ed.step_smart_bones_preview(&ctx, sb_dt);
        ed.cloud_windows(&ctx);
        ed.asset_picker_ui(&ctx);
        ed.autosave_recovery_modal(&ctx);
        #[cfg(target_os = "android")]
        if !self.bootstrapper.continued_offline() {
            ed.studio_content_offline_modal(&ctx);
        }
        #[cfg(not(target_os = "android"))]
        ed.studio_content_offline_modal(&ctx);
        ed.play_starting_modal(&ctx);
        ed.import_3d_settings_modal(&ctx);
        ed.import_error_modal(&ctx);
        ed.mcp_windows(&ctx);
        ed.file_sync_popover_ui(&ctx);
        let _ = ed;
        if !self.ed.game.play_game_input() && self.ed.ui.studio_settings.open {
            if let Some(r) = self.ed.ui.studio_settings.rect {
                let title_bar = egui::Rect::from_min_max(
                    r.min,
                    egui::Pos2::new(r.max.x, (r.min.y + 36.0).min(r.max.y)),
                );
                if !self.ed.game.touch.zones.direct_drag.contains(&title_bar) {
                    self.ed.game.touch.zones.direct_drag.push(title_bar);
                }
            }
        }
        let end_modal_open = self.is_modal_open(&ctx);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("rostudio_modal_open"), end_modal_open));
        rostudio_engine::touch_input::set_modal_open(end_modal_open);
        #[cfg(target_os = "android")]
        let (vm_kb_open, vm_safe_rect) = (self.keyboard.height(&ctx) > 0.0, ctx.content_rect());
        #[cfg(not(target_os = "android"))]
        let (vm_kb_open, vm_safe_rect) = (false, ctx.content_rect());
        self.ed.virtual_mouse.show(&ctx, vm_safe_rect, vm_kb_open, &mut self.ed.game.touch.zones);
        self.paint_obsidian_loading_overlay(&ctx);
        self.publish_accessibility_nodes(&ctx);
        self.watchdog.stage("dock UI", "harness and screenshot readback");
        self.finish_frame(&ctx, frame_start, dt);
        // The soft keyboard follows what there is to type into; egui-winit
        // gets no IME output (src/android/keyboard.rs). Over the keyboard,
        // the text bar (src/android/text_bar.rs).
        #[cfg(target_os = "android")]
        {
            let textbox = self.ed.textbox_focused();
            let want = crate::android::keyboard::wanted(&ctx, textbox);
            self.text_bar.end_frame(&ctx, &self.keyboard, want);
            if let Some(sr) = self.text_bar.slider_rect {
                self.ed.game.touch.zones.direct_drag.push(sr);
            }
            let keep_kb = self.ed.scripts.portrait_bar_keep_kb
                && self.ed.game.play.is_none()
                && (self.ed.scripts.maximized.is_some()
                    || self.ed.scripts.script_portrait
                    || !self.ed.scripts.bufs.is_empty());
            if !keep_kb { self.ed.scripts.portrait_bar_keep_kb = false; self.ed.scripts.portrait_bar_keep_kb_frames = 0; }
            self.keyboard.end_frame(&ctx, textbox, keep_kb);
        }
        // The memory, as it grows (src/android/memory.rs).
        #[cfg(target_os = "android")]
        {
            let doc_id = self.ed.game.doc.id;
            let playing = self.ed.game.play.is_some();
            if self.last_memory_doing.0 != doc_id || self.last_memory_doing.1 != playing {
                self.last_memory_doing.0 = doc_id;
                self.last_memory_doing.1 = playing;
                self.last_memory_doing.2 = match &self.ed.game.doc.path {
                    Some(p) => format!(
                        "{} {}",
                        if playing { "playing" } else { "editing" },
                        p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
                    ),
                    None => String::new(),
                };
            }
            crate::android::memory::tick(&self.last_memory_doing.2);
        }
    }
}

/// Tracks whether the user dismissed the offline built-in assets prompt for this session.
static STUDIO_CONTENT_OFFLINE_DISMISSED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

impl RoStudioApp {
    fn active_loading_phase(&self) -> Option<(String, f32)> {
        use rostudio_core::studio_content::{self, DownloadUiStatus};
        if let DownloadUiStatus::Downloading(msg) = studio_content::download_ui_status() {
            let dp = studio_content::download_progress();
            let pct = if dp.bytes_total > 0 {
                (dp.bytes_done as f32 / dp.bytes_total as f32).clamp(0.0, 1.0)
            } else if dp.packages_total > 0 {
                (dp.packages_done as f32 / dp.packages_total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let label = if msg.is_empty() {
                "Downloading Studio Assets...".to_string()
            } else {
                msg
            };
            return Some((label, pct));
        }
        if self.ed.place_loading() {
            let label = if let Some(active) = self.ed.local_load.active.as_ref() {
                format!("Opening {}...", active.label)
            } else {
                "Loading Place...".to_string()
            };
            return Some((label, 0.0));
        }
        if self.ed.game.frame_no < 3 && self.splash.is_visible() {
            let pct = ((self.ed.game.frame_no as f32 + 1.0) / 4.0).clamp(0.15, 0.85);
            return Some(("Initializing Studio...".to_string(), pct));
        }
        None
    }

    fn paint_obsidian_loading_overlay(&mut self, ctx: &egui::Context) {
        let is_harness = self.ed.harness.run.screenshot.is_some()
            || self.ed.harness.selftest.is_some()
            || self.ed.harness.run.bench.is_some()
            || self.ed.harness.ui_shots.is_some()
            || self.ed.harness.run.no_ui;
        if is_harness {
            return;
        }
        match self.active_loading_phase() {
            Some((status, progress)) => {
                self.splash
                    .paint_if_visible(ctx, "Ro-Studio", &status, progress, true);
            }
            None => {
                self.splash
                    .paint_if_visible(ctx, "Ro-Studio", "Ready", 1.0, false);
            }
        }
    }

    fn publish_accessibility_nodes(&self, ctx: &egui::Context) {
        if !crate::obsidian_chrome::has_screen_nodes_hook() {
            return;
        }
        let active_mode = if self.ed.on_start_page() {
            "Start Page"
        } else if self.ed.game.play.is_some() {
            "Play"
        } else {
            "Edit"
        };
        let mut panel_rects = Vec::with_capacity(4);
        if let Some(tb) = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("rostudio_testbar_rect"))) {
            if tb.is_positive() {
                panel_rects.push(("StudioTopBar".to_string(), tb));
            }
        }
        if self.ed.game.viewport_rect.is_positive() {
            panel_rects.push(("Viewport3D".to_string(), self.ed.game.viewport_rect));
        }
        let studio_ctx = crate::obsidian_chrome::StudioScreenContext {
            screen_title: "Ro-Studio".to_string(),
            active_mode: active_mode.to_string(),
            active_tab: self.ed.ui.tab.label().to_string(),
            focused_textbox: {
                #[cfg(target_os = "android")]
                {
                    self.ed.textbox_focused()
                }
                #[cfg(not(target_os = "android"))]
                {
                    ctx.egui_wants_keyboard_input()
                }
            },
            loading_status: self.active_loading_phase().map(|(s, _)| s),
            panel_rects,
        };
        crate::obsidian_chrome::publish_screen_nodes(ctx, Some(&studio_ctx));
    }

    fn studio_content_offline_visible(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            if self.bootstrapper.continued_offline() {
                return false;
            }
        }
        self.ed.studio_content_offline_modal_open()
    }

    fn is_modal_open(&self, ctx: &egui::Context) -> bool {
        self.crash_dialog.is_open()
            || self.updater.is_visible()
            || self.studio_content_offline_visible()
            || self.ed.is_modal_open(ctx)
    }

    /// The end of every frame, the editor's and the no-UI mode's: the
    /// harness (shots, input, --luau), control, --bench, and repaints.
    fn finish_frame(&mut self, ctx: &egui::Context, frame_start: Instant, dt: f32) {
        let ctx = ctx.clone();
        let ed = &mut self.ed;
        ed.harness_tick(&ctx);
        #[cfg(unix)]
        ed.control_tick(&ctx);
        ed.mcp_tick(&ctx);
        ed.assistant_tick(&ctx);
        ed.edit_audio_tick();
        ed.ui_shots_tick(&ctx);
        let work_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
        ed.last_work_ms = work_ms;
        if rostudio_core::rostudio_settings::perf_overlay_enabled() {
            ed.perf_overlay.set_render_target(
                ed.game.last_render_scale,
                ed.game.last_render_target[0],
                ed.game.last_render_target[1],
            );
            let workspace_visible = !ed.on_start_page() && !ed.place_loading() && !ed.ui.viewport_hidden;
            if ed.game.play.is_some() || workspace_visible || dt < 0.25 {
                ed.perf_overlay.record_frame_auto_gpu(dt * 1000.0, work_ms);
            }
        }
        if rostudio_core::profiler::active() {
            rostudio_player::profiler_counters::sample(&ed.game);
            thread_local! { static TC: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) }; }
            TC.with(|tc| {
                let (mut s, mut r) = tc.get();
                use std::sync::atomic::Ordering::Relaxed;
                use rostudio_core::profiler::Cat;
                rostudio_player::profiler_counters::rate_from_total("Team Create sent", Cat::Network, rostudio_net::rtcio::BYTES_SENT.load(Relaxed), &mut s);
                rostudio_player::profiler_counters::rate_from_total("Team Create received", Cat::Network, rostudio_net::rtcio::BYTES_RECEIVED.load(Relaxed), &mut r);
                tc.set((s, r));
            });
        }
        // ROSTUDIO_GPU_TIMING: resolve this frame's GPU timestamps, collect finished ones.
        if let Some(rs) = ed.game.render_state.as_ref() {
            rostudio_render::gpu_timing::end_frame(&rs.device, &rs.queue);
        }
        if ed.harness.run.bench_frame(&mut ed.game, &ctx, work_ms, dt) {
            ed.finish_run(&ctx, "bench");
        }
        #[cfg(target_os = "android")]
        if crate::android::lifecycle::is_backgrounded() {
            self.watchdog.hidden();
            self.watchdog.complete();
            return;
        }
        let fps_cap = rostudio_core::rostudio_settings::fps_limit();
        let sep_dragged_now = ctx.data(|d| d.get_temp::<bool>(egui::Id::new("egui_dock_separator_dragged")).unwrap_or(false));
        let pointer_moved = ctx.input(|i| i.pointer.delta().length_sq() > 0.0);
        let has_input = ctx.input(|i| {
            let pointer_active = i.pointer.any_down() && (!sep_dragged_now || pointer_moved);
            pointer_active || !i.keys_down.is_empty()
        }) || ed.virtual_mouse.has_active_touch() || (ed.game.touch.any() && (!sep_dragged_now || pointer_moved));
        let high_priority_repaint = ed.drag.is_some()
            || ed.game.play.is_some()
            || ed.game.is_starting_play()
            || ed.place_loading()
            || ed.ui.anim.playing
            || ed.ui.smart_bones.shake.active
            || ed.editor_joystick.is_active()
            || ed.editor_joystick.velocity().length_squared() > 1e-4
            || ed.touch_look.is_rotating()
            || (ed.game.play.is_none() && ed.game.edit_audio.has_active())
            || ed.game.assets.busy()
            || ed.game.textures.decoding()
            || ed.game.gui.has_pending_images()
            || ed.game.asset_gen != ed.game.draws_asset_gen
            || ed.game.lighting.lightgrid_pending()
            || ed.game.renderer.as_ref().is_some_and(|r| r.has_stale_shadows())
            || has_input
            || ed.harness.run.screenshot.is_some()
            || ed.harness.selftest.is_some()
            || ed.game.account.busy()
            || ed.asset_picker.busy()
            || ed.plugin_ui.has_queued_input()
            || ed.plugin_bar.icons.busy();
        if high_priority_repaint {
            let _ = fps_cap;
            ctx.request_repaint();
        } else if ed.fps >= 0.5 {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
        // Text copied this frame goes to the system clipboard too; a long
        // press on a text field has its Cut / Copy / Paste menu.
        #[cfg(target_os = "android")]
        {
            crate::android::clipboard::after_frame(&ctx);
            self.text_menu.end_frame(&ctx);
        }
        self.watchdog.complete();
    }

    /// Returns true when Play mode should occupy the full window without Studio chrome.
    fn play_fills_screen(&self) -> bool {
        self.ed.game.play.is_some() && self.ed.ui.play_full && !self.ed.play_full_exit
    }

    /// Renders a full-screen Play frame (at native 1.0 UI scale) with top-right
    /// Stop/Windowed controls while keeping virtual mouse, modals, and mobile keyboard active.
    fn play_full_frame(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        frame_start: Instant,
        dt: f32,
    ) {
        {
            let _scope = rostudio_core::bench::scope("scene_sync");
            let game = &mut self.ed.game;
            game.scene.sync(&mut game.doc);
            game.scene_synced_frame = game.frame_no;
            game.scene_synced_rev = (game.doc.id, game.doc.revision);
        }

        if (ctx.zoom_factor() - 1.0).abs() > 1e-3 {
            ctx.set_zoom_factor(1.0);
            ctx.request_repaint();
        }
        self.watchdog.stage("scene synchronization", "3D view");

        self.ed.shortcuts(ctx);
        self.sync_orientation_unified(false, false);
        self.ed.ui.viewport_hidden = false;
        self.ed.mobile_window_rects.clear();
        if let Some(vm_rect) = self.ed.virtual_mouse.active_rect() {
            self.ed.mobile_window_rects.push(vm_rect);
        }

        let blocking_modal = self.is_modal_open(ctx);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("rostudio_modal_open"), blocking_modal));
        rostudio_engine::touch_input::set_modal_open(blocking_modal);

        let mut stop_clicked = false;
        let mut exit_full_clicked = false;
        {
            let ed = &mut self.ed;
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::current().canvas))
                .show(ui, |ui| {
                    let _scope = rostudio_core::bench::scope("viewport");
                    ed.viewport_ui(ui);
                    stop_clicked = ed.play_stop_button(ui);
                    exit_full_clicked = ed.play_full_button(ui, true);
                });
            if stop_clicked {
                ed.stop_play();
                ctx.request_repaint();
            } else if exit_full_clicked {
                ed.play_full_exit = true;
                ctx.request_repaint();
            }
            ed.user_screenshot_tick(ctx);
            rostudio_engine::runtime::domains::assets_cloud::capture::frame_tick(
                ctx,
                ed.game.viewport_rect,
            );
            ed.confirm_ui(ctx);
            ed.account_window(ctx);
            ed.cloud_windows(ctx);
            ed.mcp_windows(ctx);
        }

        #[cfg(target_os = "android")]
        let kb_open = self.keyboard.height(ctx) > 0.0;
        #[cfg(not(target_os = "android"))]
        let kb_open = false;

        self.ed
            .virtual_mouse
            .show(ctx, ctx.content_rect(), kb_open, &mut self.ed.game.touch.zones);
        if let Some(vm_rect) = self.ed.virtual_mouse.active_rect() {
            self.ed.mobile_window_rects.push(vm_rect);
        }

        self.watchdog.stage("3D view", "harness and screenshot readback");
        self.finish_frame(ctx, frame_start, dt);

        #[cfg(target_os = "android")]
        {
            let textbox_active = self.ed.textbox_focused();
            let want_kb = crate::android::keyboard::wanted(ctx, textbox_active);
            self.text_bar.end_frame(ctx, &self.keyboard, want_kb);
            self.keyboard.end_frame(ctx, textbox_active, false);
            let activity = self
                .ed
                .game
                .doc
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| format!("playing {}", n.to_string_lossy()))
                .unwrap_or_default();
            crate::android::memory::tick(&activity);
        }
    }

    /// Fullscreen Plugin Mode: hides the menu bar, ribbon, status bar,
    /// bottom tray, and built-in Studio panels (Explorer, Properties, Toolbox,
    /// Output, Asset Manager) while keeping the 3D viewport, plugin CoreGui UI,
    /// open plugin dock widgets, Virtual Mouse, and a floating Exit pill active.
    fn plugin_mode_frame(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, frame_start: Instant, dt: f32) {
        self.ed.ui.viewport_hidden = false;

        // Detect whether RuANIMATOR is open (docked, popped out, or floating) or has an active rig.
        let anim_tab_open = self.dock.find_tab(&Tab::AnimEditor).is_some()
            || self.panels.popped.iter().any(|w| w.dock.find_tab(&Tab::AnimEditor).is_some())
            || self
                .mobile_windows
                .windows()
                .iter()
                .any(|w| w.tab == Tab::AnimEditor && !w.minimized);
        let anim_rig_active = self.ed.ui.anim.has_active_rig();
        let show_ruanim_panel = self.ed.plugin_mode_ruanim_open.unwrap_or(anim_tab_open);
        let show_ruanim_toggle =
            anim_tab_open || anim_rig_active || self.ed.plugin_mode_ruanim_open.is_some();

        let pm_filter = |w: &crate::mobile_windows::FloatingWindowState| {
            matches!(w.tab, Tab::Plugin(_)) || (show_ruanim_panel && w.tab == Tab::AnimEditor)
        };

        // Seed mobile_window_rects and mobile_drag_rects from last frame's Plugin Mode
        // floating windows, Exit pill, Virtual Mouse, and plugin scrubber rects so
        // viewport_ui and plugin_viewport block passthrough and allow direct touch dragging.
        self.mobile_windows.fill_hit_rects_filtered(&mut self.ed.mobile_window_rects, pm_filter);
        if let Some(exit_r) = self.ed.plugin_mode_exit_rect {
            self.ed.mobile_window_rects.push(exit_r);
        }
        if let Some(vm_r) = self.ed.virtual_mouse.active_rect() {
            self.ed.mobile_window_rects.push(vm_r);
        }
        self.mobile_windows.fill_drag_handle_rects_filtered(&mut self.ed.mobile_drag_rects, pm_filter);
        let (sep_rects, plugin_drag_rects) = ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new("egui_dock_separator_dragged_this_frame"), false);
            let s = std::mem::take(
                d.get_temp_mut_or_default::<Vec<egui::Rect>>(egui::Id::new("egui_dock_separator_rects")),
            );
            let p = std::mem::take(
                d.get_temp_mut_or_default::<Vec<egui::Rect>>(egui::Id::new("rostudio_plugin_direct_drag_rects")),
            );
            (s, p)
        });
        self.ed.mobile_drag_rects.extend(sep_rects);
        self.ed.game.touch.zones.direct_drag.clear();
        self.ed.game.touch.zones.direct_drag.extend_from_slice(&self.ed.mobile_drag_rects);
        self.ed.game.touch.zones.direct_drag.extend(plugin_drag_rects);
        let primary_down = ctx.input(|i| i.pointer.primary_down());
        let drag_origin_on_handle = primary_down
            && ctx.input(|i| i.pointer.press_origin())
                .is_some_and(|origin| self.ed.mobile_drag_rects.iter().any(|r| r.expand(4.0).contains(origin)));
        if !primary_down {
            ctx.data_mut(|d| {
                d.insert_temp(egui::Id::new("egui_dock_separator_dragged"), false);
            });
        } else if drag_origin_on_handle {
            ctx.data_mut(|d| {
                d.insert_temp(egui::Id::new("egui_dock_separator_dragged"), true);
            });
        }

        let modal_open = self.is_modal_open(ctx);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("rostudio_modal_open"), modal_open));
        rostudio_engine::touch_input::set_modal_open(modal_open);

        let mut dock_rect = egui::Rect::NOTHING;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let _p = rostudio_core::bench::scope("viewport");
                dock_rect = ui.max_rect();
                self.ed.viewport_ui(ui);
            });

        crate::plugin_host::widgets_ui::set_dock_area(dock_rect);

        // Sync plugin widget open/close requests and docked plugin slots into mobile_windows
        // so every active DockWidgetPluginGui is floating, draggable, collapsible, and resizable.
        let mut remaining_requests = Vec::new();
        for (tab, want) in std::mem::take(&mut self.ed.ui.panel_requests) {
            if let Tab::Plugin(n) = tab {
                let is_open = self
                    .mobile_windows
                    .windows()
                    .iter()
                    .any(|w| !w.minimized && w.tab == tab);
                let open = want.unwrap_or(!is_open);
                if open {
                    let title = self.ed.plugin_widget_title(n);
                    let max_sz = if dock_rect.is_finite() {
                        (dock_rect.size() - egui::vec2(8.0, 8.0)).max(egui::vec2(60.0, 40.0))
                    } else {
                        egui::vec2(420.0, 320.0)
                    };
                    let init_size = crate::plugin_host::widgets_ui::float_size(&tab).map(|s| {
                        egui::vec2(s[0].max(60.0), s[1].max(40.0)).min(max_sz)
                    });
                    let init_pos = init_size.map(|sz| {
                        if dock_rect.is_finite() { dock_rect.center() - sz * 0.5 } else { egui::pos2(40.0, 40.0) }
                    });
                    self.mobile_windows.open_or_focus_with_size(tab, title, dock_rect, init_size, init_pos);
                } else {
                    let id = crate::mobile_windows::window_id_for_tab(&tab);
                    self.mobile_windows.close(&id);
                    self.panels.take(&mut self.dock, &tab);
                }
            } else {
                remaining_requests.push((tab, want));
            }
        }
        self.ed.ui.panel_requests = remaining_requests;

        // Mirror any Tab::Plugin(_) currently held in self.dock or popped windows into mobile_windows.
        let mut docked_plugins: Vec<Tab> = Vec::new();
        for (_, s) in self.dock.iter_surfaces_indexed() {
            for (_, t) in s.iter_all_tabs() {
                if matches!(t, Tab::Plugin(_))
                    && !self.mobile_windows.contains_tab(t)
                    && !docked_plugins.contains(t)
                {
                    docked_plugins.push(*t);
                }
            }
        }
        for p in &self.panels.popped {
            for (_, s) in p.dock.iter_surfaces_indexed() {
                for (_, t) in s.iter_all_tabs() {
                    if matches!(t, Tab::Plugin(_))
                        && !self.mobile_windows.contains_tab(t)
                        && !docked_plugins.contains(t)
                    {
                        docked_plugins.push(*t);
                    }
                }
            }
        }
        for tab in docked_plugins {
            let title = self.ed.resolved_tab_title(&tab);
            let max_sz = if dock_rect.is_finite() {
                (dock_rect.size() - egui::vec2(8.0, 8.0)).max(egui::vec2(60.0, 40.0))
            } else {
                egui::vec2(420.0, 320.0)
            };
            let init_size = crate::plugin_host::widgets_ui::float_size(&tab).map(|s| {
                egui::vec2(s[0].max(60.0), s[1].max(40.0)).min(max_sz)
            });
            let init_pos = init_size.map(|sz| {
                if dock_rect.is_finite() { dock_rect.center() - sz * 0.5 } else { egui::pos2(40.0, 40.0) }
            });
            self.mobile_windows.open_or_focus_with_size(tab, title, dock_rect, init_size, init_pos);
        }

        // Sync live plugin titles (zero-alloc when unchanged).
        for i in 0..self.mobile_windows.windows().len() {
            if let Tab::Plugin(n) = self.mobile_windows.windows()[i].tab {
                let title = self.ed.plugin_widget_title(n);
                if self.mobile_windows.windows()[i].title != title {
                    let tab = self.mobile_windows.windows()[i].tab;
                    self.mobile_windows.set_title(&tab, title);
                }
            }
        }

        // When RuANIMATOR is enabled in Plugin Mode, host it as a bottom-positioned
        // floating mobile window so it is freely draggable, collapsible, and resizable.
        let pm_anim_split = show_ruanim_panel && self.ed.ui.anim.split_view;
        if !pm_anim_split {
            self.ed.game.cam.target_ndc_offset = glam::Vec2::ZERO;
        }
        if show_ruanim_panel && !pm_anim_split {
            if !self.mobile_windows.contains_tab(&Tab::AnimEditor) {
                let margin = 10.0;
                let total_w = (dock_rect.width() - 2.0 * margin).max(240.0);
                let total_h = dock_rect.height().max(240.0);
                let default_h = (total_h * 0.38).clamp(220.0, 360.0);
                let default_size = egui::vec2(total_w, default_h);
                let default_pos = egui::pos2(dock_rect.min.x + margin, dock_rect.max.y - margin - default_h);
                self.mobile_windows.open_or_focus_with_size(
                    Tab::AnimEditor,
                    Tab::AnimEditor.title().to_string(),
                    dock_rect,
                    Some(default_size),
                    Some(default_pos),
                );
            } else if self
                .mobile_windows
                .windows()
                .iter()
                .any(|w| w.tab == Tab::AnimEditor && w.minimized)
            {
                // Plugin Mode has no edge minimize rails: minimizing RuANIMATOR
                // collapses it back into the Exit-pill RuANIMATOR toggle.
                let id = crate::mobile_windows::window_id_for_tab(&Tab::AnimEditor);
                self.mobile_windows.restore(&id);
                self.ed.plugin_mode_ruanim_open = Some(false);
            }
        }

        self.mobile_windows.set_touch_mode(
            cfg!(target_os = "android") || rostudio_core::rostudio_settings::mobile_floating_windows(),
        );
        let mobile_actions = self.mobile_windows.show_filtered(
            ctx,
            dock_rect,
            modal_open,
            pm_filter,
            |ui, tab| match *tab {
                Tab::Plugin(n) => {
                    self.ed.plugin_widget_ui(ui, n);
                    if self.ed.plugin_ui.has_queued_input() {
                        ui.ctx().request_repaint();
                    }
                }
                Tab::AnimEditor => self.ed.anim_editor_panel_ui(ui),
                Tab::Assistant => self.ed.assistant_ui(ui),
                _ => {}
            },
        );
        let sep_drag_ended = ctx.data_mut(|d| {
            let sep_now = d.get_temp::<bool>(egui::Id::new("egui_dock_separator_dragged_this_frame")).unwrap_or(false);
            let prev = d.get_temp::<bool>(egui::Id::new("egui_dock_separator_dragged")).unwrap_or(false);
            d.insert_temp(egui::Id::new("egui_dock_separator_dragged"), sep_now);
            prev && !sep_now
        });
        if sep_drag_ended {
            ctx.request_repaint();
        }
        for action in mobile_actions {
            match action {
                crate::mobile_windows::MobileWindowAction::DockBack(tab) => {
                    if tab == Tab::AnimEditor {
                        self.ed.plugin_mode_ruanim_open = Some(false);
                    }
                    if self.dock.find_tab(&tab).is_none() {
                        crate::panels::place(&mut self.dock, tab, &self.panels.homes);
                    }
                }
                crate::mobile_windows::MobileWindowAction::Closed(tab) => {
                    if let Tab::Plugin(n) = tab {
                        self.ed.plugin_widget_close(n);
                        self.panels.take(&mut self.dock, &tab);
                    }
                    if tab == Tab::AnimEditor {
                        self.ed.plugin_mode_ruanim_open = Some(false);
                    }
                }
            }
        }

        {
            let mobile_windows = &self.mobile_windows;
            self.ed.plugin_ui_note_open(|t| mobile_windows.contains_tab(t));
            for (tab, size) in self.ed.plugin_float_fixes() {
                if self.mobile_windows.contains_tab(&tab) {
                    self.mobile_windows.set_size(&tab, size, dock_rect);
                }
            }
            self.ed.plugin_drag_tick(ctx);
            self.ed.plugin_widget_shots(ctx);
            self.refresh_plugin_widget_activity(ctx, Some(frame_start));
        }

        // Track RuANIMATOR's current floating rect if visible.
        let pm_split_rect = if pm_anim_split {
            let r = self.ed.show_anim_split_view(ctx, dock_rect);
            if let Some(cr) = r {
                self.ed.mobile_window_rects.push(cr);
            }
            r
        } else {
            None
        };
        let title_h = self.mobile_windows.current_title_bar_height();
        self.ed.plugin_mode_ruanim_rect = if pm_anim_split {
            pm_split_rect
        } else if show_ruanim_panel {
            self.mobile_windows
                .windows()
                .iter()
                .find(|w| w.tab == Tab::AnimEditor && !w.minimized)
                .map(|w| w.visible_rect(title_h))
        } else {
            None
        };

        // Floating foreground Exit pill (+ optional 1-tap RuANIMATOR toggle when active).
        let ruanim_pill_state = show_ruanim_toggle.then_some(show_ruanim_panel);
        let (exit_clicked, ruanim_toggled) = self.ed.plugin_mode_exit_pill(ctx, ruanim_pill_state);
        if ruanim_toggled {
            self.ed.plugin_mode_ruanim_open = Some(!show_ruanim_panel);
            ctx.request_repaint();
        }

        // Refresh mobile_window_rects, mobile_drag_rects, and Android touch zones with
        // this frame's floating plugin windows, RuANIMATOR, scrubber rects, and Exit pill.
        self.mobile_windows.fill_hit_rects_filtered(&mut self.ed.mobile_window_rects, pm_filter);
        self.mobile_windows.fill_drag_handle_rects_filtered(&mut self.ed.mobile_drag_rects, pm_filter);
        ctx.data(|d| {
            if let Some(frame_sep_rects) =
                d.get_temp::<Vec<egui::Rect>>(egui::Id::new("egui_dock_separator_rects"))
            {
                self.ed.mobile_drag_rects.extend_from_slice(&frame_sep_rects);
            }
        });
        for &r in &self.ed.mobile_window_rects {
            self.ed.game.touch.zones.ui.push(r);
        }
        if let Some(exit_r) = self.ed.plugin_mode_exit_rect {
            self.ed.mobile_window_rects.push(exit_r);
            self.ed.game.touch.zones.ui.push(exit_r);
        }
        self.ed.game.touch.zones.direct_drag.extend_from_slice(&self.ed.mobile_drag_rects);

        let ed = &mut self.ed;
        ed.anim_and_avatar_windows_ui(ctx);
        ed.plugins_ui(ctx);
        ed.user_screenshot_tick(ctx);
        rostudio_engine::runtime::domains::assets_cloud::capture::frame_tick(ctx, ed.game.viewport_rect);
        ed.confirm_ui(ctx);
        ed.import_error_modal(ctx);
        ed.account_window(ctx);
        ed.cloud_windows(ctx);
        ed.mcp_windows(ctx);
        let _ = ed;

        let end_modal_open = self.is_modal_open(ctx);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("rostudio_modal_open"), end_modal_open));
        rostudio_engine::touch_input::set_modal_open(end_modal_open);

        let esc_exit = ctx.input(|i| i.key_pressed(egui::Key::Escape))
            && !ctx.egui_wants_keyboard_input()
            && !self.ed.plugin_ui.has_text_focus()
            && !end_modal_open
            && !self.ed.plugins.active_plugin_exclusive_mouse();
        if exit_clicked || esc_exit {
            // Close any Plugin Mode mirrored floating windows that are already hosted
            // in the main dock or popped windows so Normal Studio Mode restores cleanly
            // without rendering duplicate panels.
            let dup_ids: Vec<String> = self
                .mobile_windows
                .windows()
                .iter()
                .filter(|w| matches!(w.tab, Tab::Plugin(_) | Tab::AnimEditor))
                .filter(|w| {
                    self.dock.find_tab(&w.tab).is_some()
                        || self.panels.popped.iter().any(|p| p.dock.find_tab(&w.tab).is_some())
                })
                .map(|w| w.id.clone())
                .collect();
            for id in dup_ids {
                self.mobile_windows.close(&id);
            }
            self.ed.plugin_mode = false;
            self.ed.plugin_mode_exit_rect = None;
            self.ed.plugin_mode_exit_pressed = false;
            self.ed.plugin_mode_ruanim_open = None;
            self.ed.plugin_mode_ruanim_rect = None;
            ctx.request_repaint();
        }

        #[cfg(target_os = "android")]
        let (vm_kb_open, vm_safe_rect) = (self.keyboard.height(ctx) > 0.0, ctx.content_rect());
        #[cfg(not(target_os = "android"))]
        let (vm_kb_open, vm_safe_rect) = (false, ctx.content_rect());
        self.ed.virtual_mouse.show(ctx, vm_safe_rect, vm_kb_open, &mut self.ed.game.touch.zones);
        if let Some(vm_r) = self.ed.virtual_mouse.active_rect() {
            self.ed.mobile_window_rects.push(vm_r);
            if !self.ed.game.touch.zones.ui.contains(&vm_r) {
                self.ed.game.touch.zones.ui.push(vm_r);
            }
        }

        self.watchdog.stage("3D view", "harness and screenshot readback");
        self.finish_frame(ctx, frame_start, dt);

        #[cfg(target_os = "android")]
        {
            let textbox = self.ed.textbox_focused();
            let want = crate::android::keyboard::wanted(ctx, textbox);
            self.text_bar.end_frame(ctx, &self.keyboard, want);
            if let Some(sr) = self.text_bar.slider_rect {
                self.ed.game.touch.zones.direct_drag.push(sr);
            }
            self.keyboard.end_frame(ctx, textbox, false);
            let doing = match &self.ed.game.doc.path {
                Some(p) => format!(
                    "editing {}",
                    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                ),
                None => String::new(),
            };
            crate::android::memory::tick(&doing);
        }
    }

    /// `--no-ui`: the 3D view alone over the whole window, nothing of the
    /// editor built or drawn (no menus, ribbon, dock, Explorer, Properties,
    /// Output, status bar, panel windows or editor shortcuts). In Edit state
    /// the document's view through the edit camera; with --play the game,
    /// with every key going to it (game_keys).
    fn no_ui_frame(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, frame_start: Instant, dt: f32) {
        let ed = &mut self.ed;
        {
            let _p = rostudio_core::bench::scope("scene_sync");
            ed.game.scene.sync(&mut ed.game.doc);
            ed.game.scene_synced_frame = ed.game.frame_no;
            ed.game.scene_synced_rev = (ed.game.doc.id, ed.game.doc.revision);
        }
        if (ctx.zoom_factor() - ed.ui.zoom).abs() > 1e-3 {
            ctx.set_zoom_factor(ed.ui.zoom);
        }
        // --open-roblox / --team-create once the session is checked (no
        // picker or join windows are drawn).
        ed.cloud_poll(ctx);
        self.watchdog.stage("scene synchronization", "3D view");
        ed.game_keys(ctx);
        // (Studio menu actions need the editor: --action does nothing here,
        // except the edits that need no panel: Ctrl+Z / Ctrl+Y / Delete …,
        // which the plugin checks drive.)
        for a in std::mem::take(&mut ed.harness.ui_due) {
            // The ribbon's tools still switch (a plugin's Activate /
            // Deactivation against them: src/plugin_host/ui_ribbon.rs).
            if matches!(
                a.as_str(),
                "undo" | "redo" | "delete" | "duplicate" | "group" | "ungroup" | "tool_select" | "tool_move" | "tool_scale" | "tool_rotate"
            ) {
                ed.run_action(&a);
                continue;
            }
            // The Toolbox's deep links work without the panel (headless checks).
            if a.starts_with("toolbox:") {
                ed.toolbox_action(&a);
            } else {
                eprintln!("--action {a}: no editor in --no-ui");
            }
        }
        self.ed.mobile_window_rects.clear();
        let modal_open = self.is_modal_open(ctx);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("rostudio_modal_open"), modal_open));
        rostudio_engine::touch_input::set_modal_open(modal_open);
        let ed = &mut self.ed;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::current().canvas))
            .show(ui, |ui| {
                let _p = rostudio_core::bench::scope("viewport");
                ed.viewport_ui(ui);
            });
        // Open plugin widgets as fixed panels over the view (no dock here).
        if ed.game.play.is_none() {
            ed.plugin_noui_widgets(ctx);
        }
        ed.user_screenshot_tick(ctx);
        rostudio_engine::runtime::domains::assets_cloud::capture::frame_tick(ctx, ed.game.viewport_rect);
        self.watchdog.stage("3D view", "harness and screenshot readback");
        self.finish_frame(ctx, frame_start, dt);
    }
}

impl Editor {
    /// The way out of a game that fills the screen (`play_fills_screen`):
    /// a Stop button at the top right of the view, where Roblox's own top
    /// bar keeps nothing (its Roblox and chat buttons are at the left,
    /// play_game.rs `top_bar`; a game's TopbarPlus icons follow them). The
    /// ribbon's Stop and Shift+F5 are the editor's, which this mode hides,
    /// Top-right Stop button overlaid on the active playtest viewport.
    /// Styled in Ro-Studio's Obsidian AMOLED circle with a coral stop glyph.
    pub fn play_stop_button(&mut self, ui: &mut egui::Ui) -> bool {
        let mut is_down = self.stop_pressed;
        let triggered = self.play_top_right_button(
            ui,
            0,
            "play_full_stop",
            "Stop (Shift+F5)",
            &mut is_down,
            |painter, bounds| {
                rostudio_engine::ti::paint(
                    painter,
                    egui::Rect::from_center_size(bounds.center(), egui::vec2(20.0, 20.0)),
                    "player-stop-filled",
                    egui::Color32::from_rgb(0xF8, 0x71, 0x71),
                );
            },
        );
        self.stop_pressed = is_down;
        triggered
    }

    /// Top-right toggle between full-screen playtest and docked Studio chrome,
    /// using Ro-Studio's Tabler icons and Obsidian high-contrast colors.
    pub fn play_full_button(&mut self, ui: &mut egui::Ui, full: bool) -> bool {
        let mut is_down = self.full_pressed;
        let (slot, id, tooltip, icon_name) = if full {
            (
                1,
                "play_full_studio",
                "Studio around the game (Output, Explorer, plugins; View > Play Fills the Screen)",
                "rs-windowed",
            )
        } else {
            (0, "play_full_fill", "Fill the screen with the game", "maximize")
        };
        let triggered = self.play_top_right_button(
            ui,
            slot,
            id,
            tooltip,
            &mut is_down,
            |painter, bounds| {
                rostudio_engine::ti::paint(
                    painter,
                    egui::Rect::from_center_size(bounds.center(), egui::vec2(20.0, 20.0)),
                    icon_name,
                    egui::Color32::from_rgb(0xF4, 0xF5, 0xF8),
                );
            },
        );
        self.full_pressed = is_down;
        triggered
    }

    /// Renders a circular Obsidian AMOLED overlay button at top-right `slot`
    /// (respecting safe-area insets and touch-tolerant press/release handling).
    fn play_top_right_button(
        &mut self,
        ui: &mut egui::Ui,
        slot: usize,
        id: &str,
        tip: &str,
        pressed: &mut bool,
        draw_icon: impl FnOnce(&egui::Painter, egui::Rect),
    ) -> bool {
        use egui::{Color32, Pos2, Rect, Stroke, StrokeKind};
        if !self.game.is_playing() {
            return false;
        }
        let view = self.game.viewport_rect.intersect(ui.clip_rect());
        if !view.is_positive() || view.width() < 160.0 {
            return false;
        }

        const TOP_BAR_H: f32 = mech::GUI_TOP_INSET;
        const DIAMETER: f32 = 44.0;
        const PAD: f32 = 2.0;
        const SPACING: f32 = 12.0;
        const EDGE_INSET: f32 = 16.0;
        const BASE_TOP: f32 = TOP_BAR_H - DIAMETER - 2.0 * PAD;

        let [_, inset_top, inset_right, _] =
            rostudio_engine::runtime::domains::gui_input::device_safe_insets();
        let window_rect = ui.ctx().viewport_rect();
        let safe_top = (window_rect.min.y + inset_top - view.min.y).max(0.0);
        let safe_right = (view.max.x - (window_rect.max.x - inset_right)).max(0.0);

        let top_y = view.min.y + BASE_TOP.max(safe_top) + (TOP_BAR_H - BASE_TOP - DIAMETER) * 0.5;
        let left_x =
            view.max.x - EDGE_INSET.max(safe_right) - DIAMETER - slot as f32 * (DIAMETER + SPACING);
        let btn_rect = Rect::from_min_size(Pos2::new(left_x, top_y), egui::vec2(DIAMETER, DIAMETER));

        let guard_zone = btn_rect.expand(6.0);
        self.game.touch.zones.ui.push(guard_zone);
        self.game.touch.zones.direct_drag.push(guard_zone);

        let resp = ui
            .interact(btn_rect, ui.id().with(id), egui::Sense::click())
            .on_hover_text(tip);
        let hit_zone = btn_rect.expand(8.0);
        let (released, pointer_pos, any_down, ended_in_zone) = ui.input(|inp| {
            let touch_up = inp.events.iter().any(|ev| {
                matches!(
                    ev,
                    egui::Event::Touch { phase: egui::TouchPhase::End, pos, .. }
                        if hit_zone.contains(*pos)
                )
            });
            (
                inp.pointer.any_released(),
                inp.pointer.interact_pos(),
                inp.pointer.any_down(),
                touch_up,
            )
        });

        let held_on = resp.is_pointer_button_down_on();
        let (bg_color, rim_color) = if held_on {
            (
                Color32::from_rgba_unmultiplied(36, 39, 54, 245),
                Color32::from_rgb(0x4A, 0x51, 0x6D),
            )
        } else if resp.hovered() {
            (
                Color32::from_rgba_unmultiplied(28, 30, 40, 232),
                Color32::from_rgb(0x3B, 0x41, 0x58),
            )
        } else {
            (
                Color32::from_rgba_unmultiplied(17, 18, 24, 215),
                Color32::from_rgb(0x2A, 0x2D, 0x3D),
            )
        };

        let painter = ui.painter_at(view);
        let corner_r = DIAMETER * 0.5;
        painter.rect_filled(btn_rect, corner_r, bg_color);
        painter.rect_stroke(btn_rect, corner_r, Stroke::new(1.0, rim_color), StrokeKind::Inside);
        draw_icon(&painter, btn_rect);

        let release_hit = *pressed
            && ((released && pointer_pos.is_some_and(|pt| hit_zone.contains(pt))) || ended_in_zone);
        *pressed = held_on || (*pressed && !released && !ended_in_zone && any_down);
        if resp.clicked() || release_hit {
            *pressed = false;
            return true;
        }
        false
    }

    /// Compact semi-transparent floating "Exit Plugin Mode" pill (plus an optional
    /// 1-tap "RuANIMATOR" show/hide toggle pill when an animation rig/editor is active)
    /// rendered on `egui::Order::Foreground` in the top-right corner, safely inset
    /// from Android display cutouts / notches so plugin widgets never bury it.
    pub fn plugin_mode_exit_pill(&mut self, ctx: &egui::Context, ruanim_open: Option<bool>) -> (bool, bool) {
        use egui::{FontId, Sense, Stroke, Vec2};
        let [_, raw_t, raw_r, _] = rostudio_engine::runtime::domains::gui_input::device_safe_insets();
        let win = ctx.viewport_rect();
        let content = ctx.content_rect();
        let safe_top = (win.min.y + raw_t - content.min.y).max(0.0);
        let safe_right = (content.max.x - (win.max.x - raw_r)).max(0.0);
        let margin_top = 8.0_f32.max(safe_top + 4.0);
        let margin_right = 10.0_f32.max(safe_right + 4.0);

        let mut hit = false;
        let mut toggle_ruanim = false;
        let area_resp = egui::Area::new(egui::Id::new("plugin_mode_exit_pill"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_TOP, Vec2::new(-margin_right, margin_top))
            .interactable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if let Some(is_open) = ruanim_open {
                        let ru_label = "RuANIMATOR";
                        let font = FontId::proportional(12.0);
                        let pal = theme::current();
                        let fg = if is_open { pal.text_on_accent } else { pal.text };
                        let text_w = ui.fonts_mut(|f| {
                            f.layout_no_wrap(ru_label.into(), font.clone(), fg).size().x
                        });
                        let pill_size = Vec2::new((text_w + 34.0).max(106.0), 30.0);
                        let (r, resp) = ui.allocate_exact_size(pill_size, Sense::click());
                        let resp = resp.on_hover_text(if is_open {
                            "Hide RuANIMATOR panel"
                        } else {
                            "Show RuANIMATOR panel"
                        });
                        let radius = pill_size.y * 0.5;
                        let bg = if is_open {
                            if resp.hovered() { pal.accent_hover } else { pal.accent }
                        } else if resp.hovered() {
                            pal.pill_hover
                        } else {
                            pal.pill_bg
                        };
                        let p = ui.painter();
                        p.rect_filled(r, radius, bg);
                        p.rect_stroke(
                            r,
                            radius,
                            Stroke::new(1.0, if is_open { pal.accent_hover } else { pal.border }),
                            egui::StrokeKind::Inside,
                        );
                        let icon_r = egui::Rect::from_center_size(
                            egui::pos2(r.min.x + 15.0, r.center().y),
                            Vec2::splat(13.0),
                        );
                        rostudio_engine::ti::paint(
                            p,
                            icon_r,
                            if is_open { "movie" } else { "movie-off" },
                            fg,
                        );
                        p.text(
                            egui::pos2(r.min.x + 26.0, r.center().y),
                            egui::Align2::LEFT_CENTER,
                            ru_label,
                            font,
                            fg,
                        );
                        if resp.clicked() {
                            toggle_ruanim = true;
                        }
                    }

                    let pal = theme::current();
                    let label = "Exit Plugin Mode";
                    let font = FontId::proportional(12.5);
                    let text_w = ui.fonts_mut(|f| {
                        f.layout_no_wrap(label.into(), font.clone(), pal.text).size().x
                    });
                    let pill_size = Vec2::new((text_w + 38.0).max(128.0), 30.0);
                    let (r, resp) = ui.allocate_exact_size(pill_size, Sense::click());
                    let resp = resp.on_hover_text("Return to RoStudio GUI (Esc)");
                    let radius = pill_size.y * 0.5;
                    let down_on = resp.is_pointer_button_down_on();
                    let bg = if down_on {
                        pal.tab_active
                    } else if resp.hovered() {
                        pal.pill_hover
                    } else {
                        pal.pill_bg
                    };
                    let p = ui.painter();
                    p.rect_filled(r, radius, bg);
                    p.rect_stroke(
                        r,
                        radius,
                        Stroke::new(1.0, pal.border),
                        egui::StrokeKind::Inside,
                    );
                    let icon_r = egui::Rect::from_center_size(
                        egui::pos2(r.min.x + 17.0, r.center().y),
                        Vec2::splat(14.0),
                    );
                    rostudio_engine::ti::paint(p, icon_r, "rs-windowed", pal.text);
                    p.text(
                        egui::pos2(r.min.x + 29.0, r.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        font,
                        pal.text,
                    );

                    // Match play_top_right_button's touch-tolerant press/release so
                    // slow frames or resting fingers on Android always exit cleanly.
                    let (released, at) = ui.input(|i| (i.pointer.any_released(), i.pointer.interact_pos()));
                    let let_go = released && self.plugin_mode_exit_pressed && at.is_some_and(|pt| r.contains(pt));
                    self.plugin_mode_exit_pressed = down_on
                        || (self.plugin_mode_exit_pressed && !released && ui.input(|i| i.pointer.any_down()));
                    if resp.clicked() || let_go {
                        self.plugin_mode_exit_pressed = false;
                        hit = true;
                    }
                });
            });
        self.plugin_mode_exit_rect = Some(area_resp.response.rect);
        (hit, toggle_ruanim)
    }

    pub fn finish_run(&mut self, ctx: &egui::Context, reason: &str) {
        if self.harness.run.finished {
            return;
        }
        crate::plugin_host::widgets_ui::on_exit();
        let extras = self.harness.run.result.as_ref().map(|_| [
            ("plugins", self.plugins.result_json()),
            ("plugin_toolbars", self.plugin_ui_json()),
            ("toolbox", self.toolbox.result_json()),
        ]);
        self.harness.run.finish_run(&self.game, ctx, reason, extras.into_iter().flatten());
    }
}

// ------------------------------------------------------------------ harness

impl Editor {
    fn harness_tick(&mut self, ctx: &egui::Context) {
        if self.harness.run.start_play && self.game.viewport_rect.is_positive() && self.game.frame_no >= 2 && !self.place_loading() {
            self.harness.run.start_play = false;
            self.start_play(rostudio_engine::runtime::RunMode::Play);
            self.harness.run.play_started = Some(rostudio_core::sim_clock::now());
        }
        if let Some(reason) = self.harness.run.tick_before_shot(&mut self.game, self.last_work_ms) {
            self.finish_run(ctx, reason);
            return;
        }
        if self.harness.run.finished {
            return;
        }
        if let Some(mut t) = self.harness.selftest.take() {
            let done = t.tick(self, ctx);
            self.harness.selftest = Some(t);
            if done {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        let widgets = if self.harness.run.no_ui {
            Vec::new()
        } else {
            self.plugin_widget_rects()
        };
        let reason = self.harness.run.tick_shots(&self.game, ctx, |image, path, written| {
            let ppp = ctx.pixels_per_point();
            for (key, r) in widgets {
                let safe: String = key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
                let wp = path.with_extension(format!("widget-{safe}.png"));
                if save_png(&crate::plugin_host::widgets_ui::crop(image, r, ppp), &wp).is_ok() {
                    written.push(wp);
                }
            }
        });
        if let Some(reason) = reason {
            self.finish_run(ctx, reason);
        }

    }
}

impl Editor {
    pub fn harness_inject(&mut self, raw: &mut egui::RawInput) {
        let mut input = std::mem::take(&mut self.harness.run.input);
        input.inject(self.game.viewport_rect, self.game.lock_center_held(), self.harness.run.now(), raw, |name, raw| {
            if self.plugin_widget_action(&name, raw) {
                // plugin-widget:PLUGIN/WIDGET:CMD
            } else if self.harness_pointer(&name, raw) {
                // ptr:VERB:TARGET
            } else if let Some(ans) = name.strip_prefix("plugin-prompt:") {
                crate::plugin_host::prompts::answer_oldest(ans);
            } else if let Some(t) = crate::plugin_host::Trigger::parse(&name) {
                match t {
                    crate::plugin_host::Trigger::Button(tb, b) => self.plugin_harness_click(&tb, &b),
                    t => self.plugins.trigger(t),
                }
            } else {
                self.harness.ui_due.push(name);
            }
        });
        self.harness.run.input = input;
    }
}

/// The sample scene's parts, scripts and lights, into a place document
/// (`--demo`, and the fidelity corpus's demo place). Returns the Ball.
pub use crate::game::build_demo_parts;

/// The whole pixels the 3D view covers in a screenshot of the window: its
/// rectangle in points scaled by `ppp`, rounded inward, where an edge within
/// a hundredth of a pixel of a whole one counts as on it. With fractional
/// scaling (1.25) an edge at 143.2 points is pixel row 179 but comes out
/// 178.99997 in f32: truncating took row 178, the editor's frame (shots were
/// a pixel low), and plain inward rounding lost a row at the other edge.
/// `(x0, y0, w, h)`, clipped to `size`.
pub fn view_pixels(r: egui::Rect, ppp: f32, size: [usize; 2]) -> (usize, usize, usize, usize) {
    const EPS: f32 = 0.01;
    let start = |v: f32, n: usize| (((v * ppp) - EPS).ceil().max(0.0) as usize).min(n);
    let end = |v: f32, n: usize| (((v * ppp) + EPS).floor().max(0.0) as usize).min(n);
    let (x0, y0) = (start(r.min.x, size[0]), start(r.min.y, size[1]));
    let (x1, y1) = (end(r.max.x, size[0]), end(r.max.y, size[1]));
    (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
}

/// The selected parts for one (document, journal end, scene) state and
/// selection, and the ribbon's questions about them, answered once.
#[derive(Default)]
pub struct SelectionInfo {
    scene: Option<(u64, u64, usize)>,
    tree_rev: u64,
    journal: u64,
    selection: Vec<Ref>,
    parts: std::rc::Rc<Vec<Ref>>,
    /// (property, every selected part has it true)
    all_true: Vec<(&'static str, bool)>,
    /// Some(shared material, if any) once asked.
    material: Option<Option<u32>>,
}


/// Compacts redundant `TouchPhase::Move` events per touch ID in place while
/// preserving relative order across `Start`, `End`, and `Cancel` boundaries.
pub(crate) fn coalesce_touch_moves(events: &mut Vec<egui::Event>) {
    if events.len() < 2 {
        return;
    }
    let mut active_slots: Vec<(u64, usize)> = Vec::new();
    let mut write_idx = 0usize;
    for read_idx in 0..events.len() {
        match events[read_idx] {
            egui::Event::Touch {
                id,
                phase: egui::TouchPhase::Move,
                ..
            } => {
                if let Some(&(_, slot)) = active_slots.iter().find(|&&(tid, _)| tid == id.0) {
                    events.swap(slot, read_idx);
                } else {
                    active_slots.push((id.0, write_idx));
                    if write_idx != read_idx {
                        events.swap(write_idx, read_idx);
                    }
                    write_idx += 1;
                }
            }
            egui::Event::Touch { id, .. } => {
                active_slots.retain(|&(tid, _)| tid != id.0);
                if write_idx != read_idx {
                    events.swap(write_idx, read_idx);
                }
                write_idx += 1;
            }
            _ => {
                if write_idx != read_idx {
                    events.swap(write_idx, read_idx);
                }
                write_idx += 1;
            }
        }
    }
    events.truncate(write_idx);
}

/// Collapses adjacent `egui::Event::PointerMoved` entries in place, retaining
/// only the latest position in each contiguous run.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn coalesce_pointer_moves(events: &mut Vec<egui::Event>) {
    if events.len() < 2 {
        return;
    }
    let mut write_idx = 0usize;
    for read_idx in 0..events.len() {
        let is_move = matches!(events[read_idx], egui::Event::PointerMoved(_));
        let prev_is_move =
            write_idx > 0 && matches!(events[write_idx - 1], egui::Event::PointerMoved(_));
        if is_move && prev_is_move {
            events.swap(write_idx - 1, read_idx);
        } else {
            if write_idx != read_idx {
                events.swap(write_idx, read_idx);
            }
            write_idx += 1;
        }
    }
    events.truncate(write_idx);
}

#[cfg(test)]
mod app_cleanroom_tests {
    use super::{coalesce_pointer_moves, coalesce_touch_moves, Editor, LocalLoadState};
    use egui::{Event, Pos2, TouchDeviceId, TouchId, TouchPhase};
    use std::path::Path;

    fn make_touch(id: u64, phase: TouchPhase, x: f32, y: f32) -> Event {
        Event::Touch {
            device_id: TouchDeviceId(0),
            id: TouchId(id),
            phase,
            pos: Pos2::new(x, y),
            force: None,
        }
    }

    #[test]
    fn touch_coalescing_merges_interleaved_finger_moves() {
        let mut queue = vec![
            make_touch(7, TouchPhase::Start, 0.0, 0.0),
            make_touch(7, TouchPhase::Move, 4.0, 1.0),
            make_touch(9, TouchPhase::Start, 100.0, 50.0),
            make_touch(7, TouchPhase::Move, 9.0, 2.0),
            make_touch(9, TouchPhase::Move, 110.0, 50.0),
            make_touch(9, TouchPhase::Move, 125.0, 50.0),
            make_touch(7, TouchPhase::End, 9.0, 2.0),
        ];
        coalesce_touch_moves(&mut queue);
        let got: Vec<(u64, TouchPhase, f32)> = queue
            .iter()
            .filter_map(|e| match e {
                Event::Touch { id, phase, pos, .. } => Some((id.0, *phase, pos.x)),
                _ => None,
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (7, TouchPhase::Start, 0.0),
                (7, TouchPhase::Move, 9.0),
                (9, TouchPhase::Start, 100.0),
                (9, TouchPhase::Move, 125.0),
                (7, TouchPhase::End, 9.0),
            ]
        );
    }

    #[test]
    fn touch_coalescing_respects_phase_boundaries() {
        let mut queue = vec![
            make_touch(3, TouchPhase::Move, 5.0, 0.0),
            make_touch(3, TouchPhase::Move, 15.0, 0.0),
            make_touch(3, TouchPhase::Cancel, 15.0, 0.0),
            make_touch(3, TouchPhase::Start, 20.0, 0.0),
            make_touch(3, TouchPhase::Move, 25.0, 0.0),
            make_touch(3, TouchPhase::Move, 35.0, 0.0),
        ];
        coalesce_touch_moves(&mut queue);
        let got: Vec<(TouchPhase, f32)> = queue
            .iter()
            .filter_map(|e| match e {
                Event::Touch { phase, pos, .. } => Some((*phase, pos.x)),
                _ => None,
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (TouchPhase::Move, 15.0),
                (TouchPhase::Cancel, 15.0),
                (TouchPhase::Start, 20.0),
                (TouchPhase::Move, 35.0),
            ]
        );
    }

    #[test]
    fn pointer_coalescing_keeps_latest_in_contiguous_runs() {
        let mut queue = vec![
            Event::PointerMoved(Pos2::new(1.0, 2.0)),
            Event::PointerMoved(Pos2::new(3.0, 4.0)),
            Event::PointerGone,
            Event::PointerMoved(Pos2::new(10.0, 20.0)),
            Event::PointerMoved(Pos2::new(30.0, 40.0)),
        ];
        coalesce_pointer_moves(&mut queue);
        assert_eq!(queue.len(), 3);
        assert!(matches!(queue[0], Event::PointerMoved(p) if p == Pos2::new(3.0, 4.0)));
        assert!(matches!(queue[1], Event::PointerGone));
        assert!(matches!(queue[2], Event::PointerMoved(p) if p == Pos2::new(30.0, 40.0)));
    }

    #[test]
    fn model_format_detection_handles_magic_and_extensions() {
        assert_eq!(Editor::detect_model_format(Path::new("blob"), b"glTF\x02\x00"), "glb");
        assert_eq!(Editor::detect_model_format(Path::new("blob"), b"PK\x03\x04abc"), "zip");
        assert_eq!(Editor::detect_model_format(Path::new("blob"), b"<roblox!"), "rbxm");
        assert_eq!(Editor::detect_model_format(Path::new("blob"), b"version 4.00\n"), "mesh");
        assert_eq!(
            Editor::detect_model_format(Path::new("blob"), b"  {\"asset\":{\"version\":\"2.0\"}}"),
            "gltf"
        );
        assert_eq!(Editor::detect_model_format(Path::new("mesh.OBJ"), b"v 0 0 0\n"), "obj");
    }

    #[test]
    fn local_load_state_cancel_advances_generation() {
        let mut state = LocalLoadState::default();
        assert!(!state.is_active());
        let initial_gen = state.next_gen;
        state.cancel();
        assert_eq!(state.next_gen, initial_gen.wrapping_add(1));
        assert!(!state.is_active());
    }
}
