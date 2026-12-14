//! Clean-room implementation of Ro-Studio's floating and dockable tool panels:
//! Command Bar, Insert Object, Activity History, Drafts, Find in Place,
//! Object Browser, Script Analysis, Script Activity, Run Script, Tag Editor,
//! Task Scheduler, Collision Groups, Alignment Tool, Style Editor,
//! Breakpoints, Call Stack, and Watch.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use egui::{Color32, FontId, RichText, Sense, Vec2};
use rbx_dom_weak::types::{Ref, Tags, Variant};
use rbx_dom_weak::{ustr, Instance, InstanceBuilder};
use rostudio_core::collision_groups::{
    self, CollisionGroups, DEFAULT as DEFAULT_COLLISION_GROUP, MAX_GROUPS,
};
use rostudio_core::math::{v3, Xform};
use rostudio_engine::runtime::Side;

use crate::app::Editor;
use crate::cloud_ui::DraftState;
use crate::studio_panels::class_meta;
use crate::studio_ui::theme::ThemePalette;

#[inline]
fn theme() -> ThemePalette {
    crate::studio_ui::theme::current()
}

#[inline]
fn is_script_class(class_name: &str) -> bool {
    matches!(class_name, "Script" | "LocalScript" | "ModuleScript")
}

#[inline]
fn is_script_disabled(inst: &Instance) -> bool {
    matches!(inst.properties.get(&ustr("Disabled")), Some(Variant::Bool(true)))
        || matches!(inst.properties.get(&ustr("Enabled")), Some(Variant::Bool(false)))
}

fn draw_status_line(ui: &mut egui::Ui, status: Option<&(bool, String)>) {
    if let Some((ok, msg)) = status {
        let p = theme();
        let color = if *ok { p.success } else { p.danger };
        ui.label(RichText::new(msg).small().color(color));
    }
}

/// Identifies each Studio tool panel window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolPanel {
    CommandBar,
    InsertObject,
    ActivityHistory,
    Drafts,
    FindInPlace,
    ObjectBrowser,
    ScriptAnalysis,
    ScriptActivity,
    RunScript,
    TagEditor,
    TaskScheduler,
    CollisionGroups,
    AlignmentTool,
    StyleEditor,
    Breakpoints,
    CallStack,
    Watch,
}

impl ToolPanel {
    const ALL: [ToolPanel; 17] = [
        ToolPanel::CommandBar,
        ToolPanel::InsertObject,
        ToolPanel::ActivityHistory,
        ToolPanel::Drafts,
        ToolPanel::FindInPlace,
        ToolPanel::ObjectBrowser,
        ToolPanel::ScriptAnalysis,
        ToolPanel::ScriptActivity,
        ToolPanel::RunScript,
        ToolPanel::TagEditor,
        ToolPanel::TaskScheduler,
        ToolPanel::CollisionGroups,
        ToolPanel::AlignmentTool,
        ToolPanel::StyleEditor,
        ToolPanel::Breakpoints,
        ToolPanel::CallStack,
        ToolPanel::Watch,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::CommandBar => "Command Bar",
            Self::InsertObject => "Insert Object",
            Self::ActivityHistory => "Activity History",
            Self::Drafts => "Drafts",
            Self::FindInPlace => "Find in Place",
            Self::ObjectBrowser => "Object Browser",
            Self::ScriptAnalysis => "Script Analysis",
            Self::ScriptActivity => "Script Activity",
            Self::RunScript => "Run Script",
            Self::TagEditor => "Tag Editor",
            Self::TaskScheduler => "Task Scheduler",
            Self::CollisionGroups => "Collision Groups",
            Self::AlignmentTool => "Alignment Tool",
            Self::StyleEditor => "Style Editor",
            Self::Breakpoints => "Breakpoints",
            Self::CallStack => "Call Stack",
            Self::Watch => "Watch",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::CommandBar => "command_bar",
            Self::InsertObject => "insert_object",
            Self::ActivityHistory => "activity_history",
            Self::Drafts => "drafts",
            Self::FindInPlace => "find_in_place",
            Self::ObjectBrowser => "object_browser",
            Self::ScriptAnalysis => "script_analysis",
            Self::ScriptActivity => "script_activity",
            Self::RunScript => "run_script",
            Self::TagEditor => "tag_editor",
            Self::TaskScheduler => "task_scheduler",
            Self::CollisionGroups => "collision_groups",
            Self::AlignmentTool => "align_tool",
            Self::StyleEditor => "style_editor",
            Self::Breakpoints => "breakpoints",
            Self::CallStack => "call_stack",
            Self::Watch => "watch",
        }
    }

    fn default_size(self) -> Vec2 {
        match self {
            Self::CommandBar => Vec2::new(620.0, 120.0),
            Self::InsertObject => Vec2::new(300.0, 440.0),
            Self::ActivityHistory => Vec2::new(320.0, 360.0),
            Self::Drafts => Vec2::new(380.0, 340.0),
            Self::FindInPlace => Vec2::new(460.0, 380.0),
            Self::ObjectBrowser => Vec2::new(660.0, 460.0),
            Self::ScriptAnalysis => Vec2::new(500.0, 320.0),
            Self::ScriptActivity => Vec2::new(460.0, 360.0),
            Self::RunScript => Vec2::new(480.0, 360.0),
            Self::TagEditor => Vec2::new(340.0, 400.0),
            Self::TaskScheduler => Vec2::new(400.0, 380.0),
            Self::CollisionGroups => Vec2::new(540.0, 420.0),
            Self::AlignmentTool => Vec2::new(280.0, 300.0),
            Self::StyleEditor => Vec2::new(360.0, 440.0),
            Self::Breakpoints => Vec2::new(420.0, 280.0),
            Self::CallStack => Vec2::new(440.0, 280.0),
            Self::Watch => Vec2::new(440.0, 320.0),
        }
    }
}

/// Target VM context for Command Bar and Run Script execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvalTarget {
    Edit,
    Server,
    Client,
}

impl EvalTarget {
    fn label(self) -> &'static str {
        match self {
            Self::Edit => "Edit",
            Self::Server => "Server",
            Self::Client => "Client",
        }
    }
}

struct PendingEval {
    id: u64,
    side: Option<Side>,
    source_label: &'static str,
}

#[derive(Clone)]
struct FindHit {
    script: Ref,
    class: String,
    path: String,
    line: usize,
    preview: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiagSeverity {
    Error,
    Warning,
}

#[derive(Clone)]
struct AnalysisDiag {
    script: Ref,
    path: String,
    line: usize,
    severity: DiagSeverity,
    message: String,
}

struct AnalysisJobResult {
    generation: u64,
    doc_id: u64,
    checked_scripts: usize,
    err_count: usize,
    warn_count: usize,
    diags: Vec<AnalysisDiag>,
}

struct ActivityRow {
    script: Ref,
    cls: String,
    cls_lower: String,
    path: String,
    path_lower: String,
    disabled: bool,
    lines: usize,
}

#[derive(Clone)]
struct HistoryRecord {
    label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignMode {
    Min,
    Center,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignRelativeTo {
    SelectionBoundingBox,
    ActiveObject,
}

/// Persistent UI state for all Studio tool panels, stored on `UiState`.
pub struct StudioToolsState {
    pub command_bar_open: bool,
    pub insert_object_open: bool,
    pub activity_history_open: bool,
    pub drafts_open: bool,
    pub find_in_place_open: bool,
    pub object_browser_open: bool,
    pub script_analysis_open: bool,
    pub script_activity_open: bool,
    pub run_script_open: bool,
    pub tag_editor_open: bool,
    pub task_scheduler_open: bool,
    pub collision_groups_open: bool,
    pub align_tool_open: bool,
    pub style_editor_open: bool,
    pub breakpoints_open: bool,
    pub call_stack_open: bool,
    pub watch_open: bool,
    pub style_new_selector: String,
    focus_next: Option<ToolPanel>,

    next_eval_id: u64,
    pending_evals: Vec<PendingEval>,

    cmd_input: String,
    cmd_multiline: bool,
    cmd_target: EvalTarget,
    cmd_history: Vec<String>,
    cmd_history_idx: Option<usize>,
    cmd_last_result: Option<(bool, String)>,

    insert_query: String,
    insert_category: String,

    hist_doc_id: u64,
    hist_last_rev: u64,
    hist_last_undo_len: usize,
    hist_undo_stack: Vec<HistoryRecord>,
    hist_redo_stack: Vec<HistoryRecord>,

    find_query: String,
    find_replace: String,
    find_case_sensitive: bool,
    find_class_filter: u8,
    find_hits: Vec<FindHit>,
    find_last_query: String,
    find_last_case: bool,
    find_last_filter: u8,
    find_last_rev: u64,
    find_status: Option<String>,

    browser_query: String,
    browser_selected: String,
    browser_member_filter: String,
    browser_show_inherited: bool,
    browser_show_hidden: bool,
    browser_tab: u8,
    browser_selected_enum: String,

    analysis_diags: Vec<AnalysisDiag>,
    analysis_checked_scripts: usize,
    analysis_err_count: usize,
    analysis_warn_count: usize,
    analysis_has_run: bool,
    analysis_doc_id: u64,
    analysis_include_warnings: bool,
    analysis_generation: u64,
    analysis_rx: Option<Receiver<AnalysisJobResult>>,

    activity_filter: String,
    activity_last_filter: String,
    activity_doc_id: u64,
    activity_last_rev: u64,
    activity_has_run: bool,
    activity_last_scan: Option<Instant>,
    activity_rows: Vec<ActivityRow>,
    activity_filtered: Vec<usize>,

    run_script_code: String,
    run_script_path: String,
    run_script_target: EvalTarget,
    run_script_status: Option<(bool, String)>,
    run_script_picker: Option<Receiver<Option<PathBuf>>>,

    tag_new_name: String,
    tag_filter: String,
    tag_custom: BTreeSet<String>,

    cg_groups: CollisionGroups,
    cg_doc_id: u64,
    cg_last_rev: u64,
    cg_new_name: String,
    cg_selected: String,
    cg_renaming: Option<(String, String)>,
    cg_status: Option<(bool, String)>,

    align_mode: AlignMode,
    align_axis_x: bool,
    align_axis_y: bool,
    align_axis_z: bool,
    align_relative_to: AlignRelativeTo,
    align_status: Option<String>,

    bp_filter: String,
    watch_expressions: Vec<String>,
    watch_new_expr: String,
}

impl Default for StudioToolsState {
    fn default() -> Self {
        Self {
            command_bar_open: false,
            insert_object_open: false,
            activity_history_open: false,
            drafts_open: false,
            find_in_place_open: false,
            object_browser_open: false,
            script_analysis_open: false,
            script_activity_open: false,
            run_script_open: false,
            tag_editor_open: false,
            task_scheduler_open: false,
            collision_groups_open: false,
            align_tool_open: false,
            style_editor_open: false,
            breakpoints_open: false,
            call_stack_open: false,
            watch_open: false,
            style_new_selector: String::new(),
            focus_next: None,

            next_eval_id: 900_000,
            pending_evals: Vec::new(),

            cmd_input: String::new(),
            cmd_multiline: false,
            cmd_target: EvalTarget::Edit,
            cmd_history: Vec::new(),
            cmd_history_idx: None,
            cmd_last_result: None,

            insert_query: String::new(),
            insert_category: "Common".to_string(),

            hist_doc_id: 0,
            hist_last_rev: u64::MAX,
            hist_last_undo_len: 0,
            hist_undo_stack: Vec::new(),
            hist_redo_stack: Vec::new(),

            find_query: String::new(),
            find_replace: String::new(),
            find_case_sensitive: false,
            find_class_filter: 0,
            find_hits: Vec::new(),
            find_last_query: String::new(),
            find_last_case: false,
            find_last_filter: 0,
            find_last_rev: u64::MAX,
            find_status: None,

            browser_query: String::new(),
            browser_selected: "Part".to_string(),
            browser_member_filter: String::new(),
            browser_show_inherited: true,
            browser_show_hidden: false,
            browser_tab: 0,
            browser_selected_enum: "Material".to_string(),

            analysis_diags: Vec::new(),
            analysis_checked_scripts: 0,
            analysis_err_count: 0,
            analysis_warn_count: 0,
            analysis_has_run: false,
            analysis_doc_id: 0,
            analysis_include_warnings: true,
            analysis_generation: 0,
            analysis_rx: None,

            activity_filter: String::new(),
            activity_last_filter: String::new(),
            activity_doc_id: 0,
            activity_last_rev: u64::MAX,
            activity_has_run: false,
            activity_last_scan: None,
            activity_rows: Vec::new(),
            activity_filtered: Vec::new(),

            run_script_code:
                "-- Enter Luau code or load a .lua / .luau file\nprint(\"Hello from Run Script!\")\n"
                    .to_string(),
            run_script_path: String::new(),
            run_script_target: EvalTarget::Edit,
            run_script_status: None,
            run_script_picker: None,

            tag_new_name: String::new(),
            tag_filter: String::new(),
            tag_custom: BTreeSet::new(),

            cg_groups: CollisionGroups::default(),
            cg_doc_id: 0,
            cg_last_rev: u64::MAX,
            cg_new_name: String::new(),
            cg_selected: DEFAULT_COLLISION_GROUP.to_string(),
            cg_renaming: None,
            cg_status: None,

            align_mode: AlignMode::Center,
            align_axis_x: true,
            align_axis_y: false,
            align_axis_z: false,
            align_relative_to: AlignRelativeTo::SelectionBoundingBox,
            align_status: None,

            bp_filter: String::new(),
            watch_expressions: Vec::new(),
            watch_new_expr: String::new(),
        }
    }
}

impl StudioToolsState {
    pub fn is_open(&self, p: ToolPanel) -> bool {
        match p {
            ToolPanel::CommandBar => self.command_bar_open,
            ToolPanel::InsertObject => self.insert_object_open,
            ToolPanel::ActivityHistory => self.activity_history_open,
            ToolPanel::Drafts => self.drafts_open,
            ToolPanel::FindInPlace => self.find_in_place_open,
            ToolPanel::ObjectBrowser => self.object_browser_open,
            ToolPanel::ScriptAnalysis => self.script_analysis_open,
            ToolPanel::ScriptActivity => self.script_activity_open,
            ToolPanel::RunScript => self.run_script_open,
            ToolPanel::TagEditor => self.tag_editor_open,
            ToolPanel::TaskScheduler => self.task_scheduler_open,
            ToolPanel::CollisionGroups => self.collision_groups_open,
            ToolPanel::AlignmentTool => self.align_tool_open,
            ToolPanel::StyleEditor => self.style_editor_open,
            ToolPanel::Breakpoints => self.breakpoints_open,
            ToolPanel::CallStack => self.call_stack_open,
            ToolPanel::Watch => self.watch_open,
        }
    }

    pub fn open_mut(&mut self, p: ToolPanel) -> &mut bool {
        match p {
            ToolPanel::CommandBar => &mut self.command_bar_open,
            ToolPanel::InsertObject => &mut self.insert_object_open,
            ToolPanel::ActivityHistory => &mut self.activity_history_open,
            ToolPanel::Drafts => &mut self.drafts_open,
            ToolPanel::FindInPlace => &mut self.find_in_place_open,
            ToolPanel::ObjectBrowser => &mut self.object_browser_open,
            ToolPanel::ScriptAnalysis => &mut self.script_analysis_open,
            ToolPanel::ScriptActivity => &mut self.script_activity_open,
            ToolPanel::RunScript => &mut self.run_script_open,
            ToolPanel::TagEditor => &mut self.tag_editor_open,
            ToolPanel::TaskScheduler => &mut self.task_scheduler_open,
            ToolPanel::CollisionGroups => &mut self.collision_groups_open,
            ToolPanel::AlignmentTool => &mut self.align_tool_open,
            ToolPanel::StyleEditor => &mut self.style_editor_open,
            ToolPanel::Breakpoints => &mut self.breakpoints_open,
            ToolPanel::CallStack => &mut self.call_stack_open,
            ToolPanel::Watch => &mut self.watch_open,
        }
    }

    pub fn toggle(&mut self, p: ToolPanel) {
        let flag = self.open_mut(p);
        *flag = !*flag;
        if *flag {
            self.focus_next = Some(p);
        }
    }
}

/// Curated Insert Object categories for quick instance creation.
pub const INSERT_CATEGORIES: &[(&str, &[&str])] = &[
    (
        "Parts & 3D",
        &[
            "Part",
            "WedgePart",
            "CornerWedgePart",
            "TrussPart",
            "Seat",
            "VehicleSeat",
            "SpawnLocation",
            "Model",
            "Folder",
            "MeshPart",
            "SpecialMesh",
            "Decal",
            "Texture",
            "Attachment",
            "Highlight",
            "ClickDetector",
            "ProximityPrompt",
        ],
    ),
    ("Scripts", &["Script", "LocalScript", "ModuleScript"]),
    (
        "Events & Values",
        &[
            "RemoteEvent",
            "RemoteFunction",
            "UnreliableRemoteEvent",
            "BindableEvent",
            "BindableFunction",
            "StringValue",
            "IntValue",
            "NumberValue",
            "BoolValue",
            "ObjectValue",
            "Color3Value",
            "Vector3Value",
            "CFrameValue",
            "BrickColorValue",
            "Configuration",
        ],
    ),
    (
        "Lighting & Effects",
        &[
            "PointLight",
            "SpotLight",
            "SurfaceLight",
            "ParticleEmitter",
            "Beam",
            "Trail",
            "Fire",
            "Smoke",
            "Sparkles",
            "Explosion",
            "Sky",
            "Atmosphere",
            "Clouds",
            "BloomEffect",
            "BlurEffect",
            "ColorCorrectionEffect",
            "ColorGradingEffect",
            "DepthOfFieldEffect",
            "SunRaysEffect",
            "Sound",
            "SoundGroup",
        ],
    ),
    (
        "UI / Gui",
        &[
            "ScreenGui",
            "BillboardGui",
            "SurfaceGui",
            "Frame",
            "ScrollingFrame",
            "CanvasGroup",
            "TextLabel",
            "TextButton",
            "TextBox",
            "ImageLabel",
            "ImageButton",
            "ViewportFrame",
            "VideoFrame",
            "Path2D",
            "UIDragDetector",
            "UIListLayout",
            "UIGridLayout",
            "UITableLayout",
            "UIPageLayout",
            "UIFlexItem",
            "UIPadding",
            "UICorner",
            "UIStroke",
            "UIShadow",
            "UIBlur",
            "UIGradient",
            "UIAspectRatioConstraint",
            "UISizeConstraint",
            "UITextSizeConstraint",
            "UIScale",
            "StyleSheet",
            "StyleRule",
            "StyleLink",
            "StyleDerive",
            "StyleQuery",
        ],
    ),
    (
        "Constraints & Physics",
        &[
            "WeldConstraint",
            "Motor6D",
            "RigidConstraint",
            "HingeConstraint",
            "BallSocketConstraint",
            "PrismaticConstraint",
            "CylindricalConstraint",
            "RopeConstraint",
            "RodConstraint",
            "SpringConstraint",
            "AlignPosition",
            "AlignOrientation",
            "LinearVelocity",
            "AngularVelocity",
            "VectorForce",
            "Torque",
            "NoCollisionConstraint",
            "PlaneConstraint",
        ],
    ),
    (
        "Character & Tools",
        &[
            "Tool",
            "Humanoid",
            "HumanoidDescription",
            "Animation",
            "Animator",
            "Accessory",
            "Shirt",
            "Pants",
            "BodyColors",
            "ForceField",
            "Team",
            "Dialog",
            "DialogChoice",
        ],
    ),
];

impl Editor {
    pub fn toggle_tool_panel(&mut self, panel: ToolPanel) {
        self.ui.tools.toggle(panel);
    }

    pub fn is_tool_panel_open(&self, panel: ToolPanel) -> bool {
        self.ui.tools.is_open(panel)
    }

    /// Polls background evals/pickers and renders all open floating tool windows.
    pub fn studio_tools_windows_ui(&mut self, ctx: &egui::Context) {
        self.sync_activity_history_mirror();
        self.poll_tool_evals();
        self.poll_run_script_picker();

        let screen = ctx.content_rect().shrink(8.0);

        for panel in ToolPanel::ALL {
            if !self.ui.tools.is_open(panel) {
                continue;
            }
            let bring_to_front = self.ui.tools.focus_next == Some(panel);
            if bring_to_front {
                self.ui.tools.focus_next = None;
            }

            let base_size = panel.default_size();
            let clamped = egui::vec2(
                base_size.x.min(screen.width().max(220.0)),
                base_size.y.min(screen.height().max(180.0)),
            );

            let mut keep_open = true;
            let mut window = egui::Window::new(panel.title())
                .id(egui::Id::new(("studio_tool_window", panel.key())))
                .open(&mut keep_open)
                .default_size(clamped)
                .max_size(screen.size())
                .constrain_to(screen)
                .resizable(true)
                .collapsible(true);

            if panel == ToolPanel::CommandBar {
                let bounds = ctx.content_rect();
                let pos = egui::pos2(
                    (bounds.center().x - clamped.x * 0.5).max(bounds.min.x + 12.0),
                    (bounds.max.y - clamped.y - 24.0).max(bounds.min.y + 40.0),
                );
                window = window.default_pos(pos);
            }

            let shown = window.show(ctx, |ui| self.dispatch_tool_panel_ui(panel, ui));
            if let Some(inner) = shown {
                self.mobile_window_rects.push(inner.response.rect);
                if bring_to_front {
                    ctx.move_to_top(inner.response.layer_id);
                }
            }
            if !keep_open {
                *self.ui.tools.open_mut(panel) = false;
            }
        }
    }

    fn dispatch_tool_panel_ui(&mut self, panel: ToolPanel, ui: &mut egui::Ui) {
        match panel {
            ToolPanel::CommandBar => self.command_bar_panel_ui(ui),
            ToolPanel::InsertObject => self.insert_object_panel_ui(ui),
            ToolPanel::ActivityHistory => self.activity_history_panel_ui(ui),
            ToolPanel::Drafts => self.drafts_panel_ui(ui),
            ToolPanel::FindInPlace => self.find_in_place_panel_ui(ui),
            ToolPanel::ObjectBrowser => self.object_browser_panel_ui(ui),
            ToolPanel::ScriptAnalysis => self.script_analysis_panel_ui(ui),
            ToolPanel::ScriptActivity => self.script_activity_panel_ui(ui),
            ToolPanel::RunScript => self.run_script_panel_ui(ui),
            ToolPanel::TagEditor => self.tag_editor_panel_ui(ui),
            ToolPanel::TaskScheduler => self.task_scheduler_panel_ui(ui),
            ToolPanel::CollisionGroups => self.collision_groups_panel_ui(ui),
            ToolPanel::AlignmentTool => self.align_tool_panel_ui(ui),
            ToolPanel::StyleEditor => self.style_editor_panel_ui(ui),
            ToolPanel::Breakpoints => self.breakpoints_panel_ui(ui),
            ToolPanel::CallStack => self.call_stack_panel_ui(ui),
            ToolPanel::Watch => self.watch_panel_ui(ui),
        }
    }

    // -------------------------------------------------------------------------
    // Shared Luau Evaluation Path
    // -------------------------------------------------------------------------

    fn execute_luau_snippet(
        &mut self,
        code: &str,
        target: EvalTarget,
        source_label: &'static str,
    ) -> Result<Option<String>, String> {
        if code.trim().is_empty() {
            return Err("No Luau code to run.".into());
        }

        let playing = self.game.is_playing();
        let target_side = match target {
            EvalTarget::Edit => {
                if playing {
                    return Err(
                        "Play is active: switch target to Server or Client, or Stop Play first."
                            .into(),
                    );
                }
                None
            }
            EvalTarget::Server => {
                if !playing {
                    return Err(
                        "Play is not active: switch target to Edit, or start Play/Run first."
                            .into(),
                    );
                }
                Some(Side::Server)
            }
            EvalTarget::Client => {
                if !playing {
                    return Err(
                        "Play is not active: switch target to Edit, or start Play first.".into(),
                    );
                }
                if !self.game.play_sides().contains(&Side::Client) {
                    return Err("Current session has no Client VM: switch target to Server.".into());
                }
                Some(Side::Client)
            }
        };

        self.ui.tools.next_eval_id += 1;
        let eval_id = self.ui.tools.next_eval_id;

        match target_side {
            None => {
                let identity = rostudio_engine::runtime::security::COMMAND;
                let audio_lengths = self.game.edit_audio.lengths.clone();
                let immediate = self.plugins.with_edit_vm(
                    &mut self.game.doc,
                    |rt| -> Result<Option<serde_json::Value>, String> {
                        if let Ok(mut world) = rostudio_engine::runtime::world(&rt.lua) {
                            for (&sound_ref, &len) in &audio_lengths {
                                world.input.sound_len.insert(sound_ref, len);
                            }
                        }
                        rostudio_player::luau_eval::start(&rt.lua, code, eval_id, identity)?;
                        rt.dispatch();
                        Ok(rostudio_player::luau_eval::poll(&rt.lua, eval_id))
                    },
                )??;

                if let Some(result_json) = immediate {
                    self.game.doc.commit_pending_script_changes(source_label);
                    Ok(Some(self.record_eval_outcome(source_label, result_json)))
                } else {
                    self.ui.tools.pending_evals.push(PendingEval {
                        id: eval_id,
                        side: None,
                        source_label,
                    });
                    Ok(None)
                }
            }
            Some(side) => {
                self.game.mcp_eval_start(side, code, eval_id)?;
                self.ui.tools.pending_evals.push(PendingEval {
                    id: eval_id,
                    side: Some(side),
                    source_label,
                });
                Ok(None)
            }
        }
    }

    fn poll_tool_evals(&mut self) {
        if self.ui.tools.pending_evals.is_empty() {
            return;
        }
        let queued = std::mem::take(&mut self.ui.tools.pending_evals);
        let mut remaining = Vec::with_capacity(queued.len());

        for job in queued {
            let polled = match job.side {
                None => match self.plugins.with_edit_vm(&mut self.game.doc, |rt| {
                    rostudio_player::luau_eval::poll(&rt.lua, job.id)
                }) {
                    Ok(opt) => opt,
                    Err(err) => Some(serde_json::json!({ "ok": false, "error": err })),
                },
                Some(side) => {
                    if self.game.is_playing() {
                        self.game.mcp_eval_poll(side, job.id)
                    } else {
                        Some(serde_json::json!({
                            "ok": false,
                            "error": "Play stopped before script finished."
                        }))
                    }
                }
            };

            if let Some(val) = polled {
                if job.side.is_none() {
                    self.game.doc.commit_pending_script_changes(job.source_label);
                }
                let summary = self.record_eval_outcome(job.source_label, val);
                let ok = !summary.starts_with("Error:");
                if job.source_label == "Command Bar" {
                    self.ui.tools.cmd_last_result = Some((ok, summary));
                } else {
                    self.ui.tools.run_script_status = Some((ok, summary));
                }
            } else {
                remaining.push(job);
            }
        }
        self.ui.tools.pending_evals = remaining;
    }

    fn record_eval_outcome(&mut self, source_label: &str, val: serde_json::Value) -> String {
        let succeeded = val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        if succeeded {
            let payload = val.get("values").or_else(|| val.get("result"));
            let summary = match payload {
                Some(serde_json::Value::Array(items)) if items.is_empty() => {
                    "Ran successfully.".to_string()
                }
                Some(other) => format!("=> {other}"),
                None => "Ran successfully.".to_string(),
            };
            if summary != "Ran successfully." {
                self.info(format!("[{source_label}] {summary}"));
            }
            summary
        } else {
            let err = val
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown Luau error");
            self.error(format!("[{source_label}] {err}"));
            format!("Error: {err}")
        }
    }

    fn draw_eval_target_selector(
        ui: &mut egui::Ui,
        playing: bool,
        has_client: bool,
        target: &mut EvalTarget,
    ) {
        if playing && *target == EvalTarget::Edit {
            *target = if has_client {
                EvalTarget::Client
            } else {
                EvalTarget::Server
            };
        } else if !playing && *target != EvalTarget::Edit {
            *target = EvalTarget::Edit;
        }

        let p = theme();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Target:").color(p.text_muted).small());
            let choices = [
                (EvalTarget::Edit, !playing),
                (EvalTarget::Server, playing),
                (EvalTarget::Client, playing && has_client),
            ];
            for (choice, enabled) in choices {
                if ui
                    .add_enabled(enabled, egui::Button::selectable(*target == choice, choice.label()))
                    .clicked()
                {
                    *target = choice;
                }
            }
        });
    }

    // -------------------------------------------------------------------------
    // 1. Command Bar
    // -------------------------------------------------------------------------

    pub fn command_bar_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let playing = self.game.is_playing();
        let has_client = playing && self.game.play_sides().contains(&Side::Client);
        let mut target = self.ui.tools.cmd_target;
        let mut submit = false;

        ui.horizontal(|ui| {
            Self::draw_eval_target_selector(ui, playing, has_client, &mut target);
            self.ui.tools.cmd_target = target;
            ui.separator();
            ui.checkbox(&mut self.ui.tools.cmd_multiline, "Multi-line");
            let hist_len = self.ui.tools.cmd_history.len();
            if hist_len > 0 {
                ui.label(
                    RichText::new(format!("({hist_len} in history, ↑/↓)"))
                        .small()
                        .color(p.text_muted),
                );
            }
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let input_w = (ui.available_width() - 68.0).max(120.0);
            let resp = if self.ui.tools.cmd_multiline {
                ui.add(
                    egui::TextEdit::multiline(&mut self.ui.tools.cmd_input)
                        .font(FontId::monospace(13.0))
                        .desired_rows(3)
                        .desired_width(input_w)
                        .hint_text("Enter Luau command (Ctrl+Enter to run)…"),
                )
            } else {
                ui.add(
                    egui::TextEdit::singleline(&mut self.ui.tools.cmd_input)
                        .font(FontId::monospace(13.0))
                        .desired_width(input_w)
                        .hint_text("Run a Luau command… (Enter to run, ↑/↓ history)"),
                )
            };

            if resp.has_focus() {
                let multiline = self.ui.tools.cmd_multiline;
                if !multiline && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                } else if multiline
                    && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter))
                {
                    submit = true;
                }

                if !multiline && ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    if !self.ui.tools.cmd_history.is_empty() {
                        let next_idx = match self.ui.tools.cmd_history_idx {
                            None => self.ui.tools.cmd_history.len() - 1,
                            Some(cur) => cur.saturating_sub(1),
                        };
                        self.ui.tools.cmd_history_idx = Some(next_idx);
                        self.ui.tools.cmd_input = self.ui.tools.cmd_history[next_idx].clone();
                    }
                }
                if !multiline && ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    if let Some(cur) = self.ui.tools.cmd_history_idx {
                        if cur + 1 < self.ui.tools.cmd_history.len() {
                            let next_idx = cur + 1;
                            self.ui.tools.cmd_history_idx = Some(next_idx);
                            self.ui.tools.cmd_input = self.ui.tools.cmd_history[next_idx].clone();
                        } else {
                            self.ui.tools.cmd_history_idx = None;
                            self.ui.tools.cmd_input.clear();
                        }
                    }
                }
            }

            if ui.button("Run").clicked() {
                submit = true;
            }
        });

        if submit {
            let raw = self.ui.tools.cmd_input.clone();
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                if self.ui.tools.cmd_history.last().map(String::as_str) != Some(trimmed) {
                    self.ui.tools.cmd_history.push(trimmed.to_string());
                    if self.ui.tools.cmd_history.len() > 100 {
                        self.ui.tools.cmd_history.remove(0);
                    }
                }
                self.ui.tools.cmd_history_idx = None;
                self.info(format!("> {trimmed}"));

                let outcome =
                    self.execute_luau_snippet(trimmed, self.ui.tools.cmd_target, "Command Bar");
                self.ui.tools.cmd_last_result = Some(match outcome {
                    Ok(Some(res)) => (!res.starts_with("Error:"), res),
                    Ok(None) => (
                        true,
                        format!("Running on {}…", self.ui.tools.cmd_target.label()),
                    ),
                    Err(err) => {
                        self.error(format!("[Command Bar] {err}"));
                        (false, format!("Error: {err}"))
                    }
                });

                if !self.ui.tools.cmd_multiline {
                    self.ui.tools.cmd_input.clear();
                }
            }
        }

        if self.ui.tools.cmd_last_result.is_some() {
            ui.add_space(4.0);
            draw_status_line(ui, self.ui.tools.cmd_last_result.as_ref());
        }
    }

    // -------------------------------------------------------------------------
    // 2. Insert Object
    // -------------------------------------------------------------------------

    pub fn insert_object_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let playing = self.game.is_playing();
        let parent = self.insert_parent();
        let parent_path = crate::mcp::tree::path(&self.game.doc, parent);

        ui.horizontal(|ui| {
            ui.label(RichText::new("Insert into:").small().color(p.text_muted));
            ui.label(RichText::new(&parent_path).small().strong());
        });
        if playing {
            ui.label(
                RichText::new("Stop Play to insert instances into the Edit DataModel.")
                    .small()
                    .color(p.warning),
            );
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.ui.tools.insert_query)
                    .hint_text("Search class…")
                    .desired_width((ui.available_width() - 48.0).max(80.0)),
            );
            if !self.ui.tools.insert_query.is_empty() && ui.small_button("Clear").clicked() {
                self.ui.tools.insert_query.clear();
            }
        });

        let query = self.ui.tools.insert_query.trim().to_lowercase();
        if query.is_empty() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for cat in std::iter::once("Common")
                    .chain(INSERT_CATEGORIES.iter().map(|(name, _)| *name))
                    .chain(std::iter::once("All"))
                {
                    if ui
                        .selectable_label(self.ui.tools.insert_category == cat, cat)
                        .clicked()
                    {
                        self.ui.tools.insert_category = cat.to_string();
                    }
                }
            });
        }
        ui.separator();

        let mut selected_class: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("insert_object_panel_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !query.is_empty() || self.ui.tools.insert_category == "All" {
                    let meta = class_meta();
                    let mut seen: HashSet<&str> = HashSet::new();
                    let mut classes: Vec<&str> = Vec::new();

                    for &name in rostudio_core::doc::db().classes.keys() {
                        if rostudio_core::doc::is_creatable(name)
                            && (query.is_empty() || name.to_lowercase().contains(&query))
                            && seen.insert(name)
                        {
                            classes.push(name);
                        }
                    }
                    if let Some(api) = rostudio_core::api::get() {
                        for name in api.classes.keys() {
                            let s = name.as_str();
                            if rostudio_core::doc::is_creatable(s)
                                && (query.is_empty() || s.to_lowercase().contains(&query))
                                && seen.insert(s)
                            {
                                classes.push(s);
                            }
                        }
                    }

                    if query.is_empty() {
                        classes.sort_by(|a, b| {
                            let cat_a = meta
                                .get(*a)
                                .map(|m| m.category.as_str())
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Other");
                            let cat_b = meta
                                .get(*b)
                                .map(|m| m.category.as_str())
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Other");
                            cat_a.cmp(cat_b).then_with(|| a.cmp(b))
                        });
                    } else {
                        classes.sort_by_key(|c| {
                            (!c.to_lowercase().starts_with(&query), c.len(), *c)
                        });
                    }

                    let mut current_group = "";
                    for &cls in classes.iter().take(400) {
                        if query.is_empty() {
                            let group = meta
                                .get(cls)
                                .map(|m| m.category.as_str())
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Other");
                            if group != current_group {
                                ui.add_space(4.0);
                                ui.label(RichText::new(group).small().strong().color(p.text_muted));
                                current_group = group;
                            }
                        }
                        if Self::draw_insert_class_row(ui, cls, !playing) {
                            selected_class = Some(cls.to_string());
                        }
                    }
                } else {
                    let active_cat = self.ui.tools.insert_category.as_str();
                    for &(cat_name, items) in INSERT_CATEGORIES {
                        if active_cat != "Common" && active_cat != cat_name {
                            continue;
                        }
                        ui.add_space(4.0);
                        ui.label(RichText::new(cat_name).small().strong().color(p.text_muted));
                        for &cls in items {
                            if !rostudio_core::doc::is_creatable(cls) {
                                continue;
                            }
                            if Self::draw_insert_class_row(ui, cls, !playing) {
                                selected_class = Some(cls.to_string());
                            }
                        }
                    }
                }
            });

        if let Some(cls) = selected_class {
            if !playing {
                self.insert_class(&cls, parent);
            }
        }
    }

    fn draw_insert_class_row(ui: &mut egui::Ui, class_name: &str, enabled: bool) -> bool {
        let p = theme();
        let width = ui.available_width().max(120.0);
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 22.0), sense);
        if enabled && resp.hovered() {
            ui.painter().rect_filled(rect, 4.0, p.hover);
        }
        let icon_rect = egui::Rect::from_min_size(rect.min + Vec2::new(4.0, 3.0), Vec2::splat(16.0));
        crate::icons::paint_class_icon(ui.painter(), icon_rect, class_name);
        let label_color = if enabled { p.text } else { p.text_dim };
        ui.painter().text(
            egui::pos2(rect.min.x + 26.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            class_name,
            FontId::proportional(13.0),
            label_color,
        );
        enabled && resp.clicked()
    }

    // -------------------------------------------------------------------------
    // 3. Activity History
    // -------------------------------------------------------------------------

    fn sync_activity_history_mirror(&mut self) {
        let doc = &self.game.doc;
        let t = &mut self.ui.tools;
        let cur_len = doc.undo_len();

        if t.hist_doc_id != doc.id {
            t.hist_doc_id = doc.id;
            t.hist_last_rev = doc.revision;
            t.hist_last_undo_len = cur_len;
            t.hist_undo_stack.clear();
            t.hist_redo_stack.clear();
            if let Some(top_label) = doc.undo_display().or_else(|| doc.can_undo()) {
                for idx in 0..cur_len {
                    let label = if idx + 1 == cur_len {
                        top_label.to_string()
                    } else {
                        format!("Action #{}", idx + 1)
                    };
                    t.hist_undo_stack.push(HistoryRecord { label });
                }
            }
            return;
        }

        if doc.revision == t.hist_last_rev && cur_len == t.hist_last_undo_len {
            return;
        }

        if cur_len == 0 && doc.can_redo().is_none() {
            t.hist_undo_stack.clear();
            t.hist_redo_stack.clear();
        } else if cur_len > t.hist_last_undo_len {
            let added = cur_len - t.hist_last_undo_len;
            for _ in 0..added {
                if let Some(lbl) = doc.undo_display().or_else(|| doc.can_undo()) {
                    if t.hist_redo_stack.last().is_some_and(|r| r.label == lbl) {
                        if let Some(rec) = t.hist_redo_stack.pop() {
                            t.hist_undo_stack.push(rec);
                            continue;
                        }
                    }
                    t.hist_redo_stack.clear();
                    t.hist_undo_stack.push(HistoryRecord {
                        label: lbl.to_string(),
                    });
                }
            }
        } else if cur_len < t.hist_last_undo_len {
            let undone = t.hist_last_undo_len - cur_len;
            for _ in 0..undone {
                if let Some(rec) = t.hist_undo_stack.pop() {
                    t.hist_redo_stack.push(rec);
                } else if let Some(lbl) = doc.can_redo() {
                    t.hist_redo_stack.push(HistoryRecord {
                        label: lbl.to_string(),
                    });
                }
            }
        } else if let Some(lbl) = doc.undo_display().or_else(|| doc.can_undo()) {
            if let Some(top) = t.hist_undo_stack.last_mut() {
                top.label = lbl.to_string();
            }
        }

        t.hist_undo_stack.truncate(cur_len);
        if doc.can_redo().is_none() {
            t.hist_redo_stack.clear();
        }
        t.hist_last_rev = doc.revision;
        t.hist_last_undo_len = cur_len;
    }

    pub fn activity_history_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let playing = self.game.is_playing();
        let undo_tip = self.game.doc.can_undo().map(str::to_string);
        let redo_tip = self.game.doc.can_redo().map(str::to_string);
        let undo_count = self.game.doc.undo_len();
        let chs_enabled = self.game.doc.chs_enabled();
        let recording = self.game.doc.chs_recording_in_progress(None);

        ui.horizontal(|ui| {
            if ui
                .add_enabled(!playing && undo_tip.is_some(), egui::Button::new("Undo"))
                .on_hover_text(undo_tip.as_deref().unwrap_or("Nothing to undo"))
                .clicked()
            {
                self.run_action("undo");
                self.sync_activity_history_mirror();
            }
            if ui
                .add_enabled(!playing && redo_tip.is_some(), egui::Button::new("Redo"))
                .on_hover_text(redo_tip.as_deref().unwrap_or("Nothing to redo"))
                .clicked()
            {
                self.run_action("redo");
                self.sync_activity_history_mirror();
            }
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "{undo_count} undo · {} redo",
                    self.ui.tools.hist_redo_stack.len()
                ))
                .small()
                .color(p.text_muted),
            );
            if recording {
                ui.label(RichText::new("● Recording").small().color(p.warning));
            }
            if !chs_enabled {
                ui.label(RichText::new("(History disabled)").small().color(p.warning));
            }
        });

        if playing {
            ui.label(
                RichText::new("Undo/Redo is paused while Play is active.")
                    .small()
                    .color(p.text_muted),
            );
        }
        ui.separator();

        let mut undo_steps = 0usize;
        let mut redo_steps = 0usize;

        egui::ScrollArea::vertical()
            .id_salt("activity_history_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.ui.tools.hist_undo_stack.is_empty()
                    && self.ui.tools.hist_redo_stack.is_empty()
                {
                    ui.add_space(12.0);
                    ui.label(RichText::new("No recorded actions yet.").color(p.text_muted));
                    return;
                }

                let redo_len = self.ui.tools.hist_redo_stack.len();
                for (idx, rec) in self.ui.tools.hist_redo_stack.iter().enumerate() {
                    let steps = redo_len - idx;
                    if ui
                        .add_enabled(
                            !playing,
                            egui::Button::selectable(
                                false,
                                RichText::new(format!("↷ {}", rec.label)).color(p.text_muted),
                            ),
                        )
                        .clicked()
                    {
                        redo_steps = steps;
                    }
                }

                ui.horizontal(|ui| {
                    ui.label(RichText::new("▸ Current State").strong().color(p.accent));
                });

                let total = self.ui.tools.hist_undo_stack.len();
                for (rev_idx, rec) in self.ui.tools.hist_undo_stack.iter().rev().enumerate() {
                    let is_latest = rev_idx == 0;
                    let text = format!("#{}  {}", total - rev_idx, rec.label);
                    let styled = if is_latest {
                        RichText::new(text).strong()
                    } else {
                        RichText::new(text)
                    };
                    if ui
                        .add_enabled(!playing, egui::Button::selectable(is_latest, styled))
                        .clicked()
                    {
                        undo_steps = rev_idx + 1;
                    }
                }
            });

        if !playing && (undo_steps > 0 || redo_steps > 0) {
            for _ in 0..undo_steps {
                self.run_action("undo");
            }
            for _ in 0..redo_steps {
                self.run_action("redo");
            }
            self.sync_activity_history_mirror();
        }
    }

    // -------------------------------------------------------------------------
    // 4. Drafts
    // -------------------------------------------------------------------------

    pub fn drafts_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let live_refs = self.mcp_live_drafts();
        let is_live = self.live_team_create_place().is_some();

        let mut local_entries: Vec<(Ref, String, String, bool, usize)> = Vec::new();
        for (&script_ref, buf) in &self.scripts.bufs {
            let Some(inst) = self.game.doc.dom.get_by_ref(script_ref) else {
                continue;
            };
            let doc_src = match self.game.doc.prop(script_ref, "Source") {
                Some(Variant::String(s)) => s,
                _ => String::new(),
            };
            let modified = buf.text != doc_src;
            let path = crate::mcp::tree::path(&self.game.doc, script_ref);
            let lines = buf.text.lines().count().max(1);
            local_entries.push((script_ref, inst.class.to_string(), path, modified, lines));
        }
        local_entries.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.2.cmp(&b.2)));

        ui.horizontal(|ui| {
            let summary = if is_live {
                format!("Team Create live drafts: {}", live_refs.len())
            } else {
                let mod_count = local_entries.iter().filter(|e| e.3).count();
                format!(
                    "Open script buffers: {} ({mod_count} modified)",
                    local_entries.len()
                )
            };
            ui.label(RichText::new(summary).small().color(p.text_muted));
        });
        ui.separator();

        let mut open_ref: Option<Ref> = None;
        let mut commit_live: Option<Ref> = None;
        let mut discard_live: Option<Ref> = None;
        let mut save_local: Option<(Ref, String)> = None;
        let mut revert_local: Option<Ref> = None;

        egui::ScrollArea::vertical()
            .id_salt("drafts_panel_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if is_live {
                    ui.label(RichText::new("Team Create Drafts").strong());
                    if live_refs.is_empty() {
                        ui.label(
                            RichText::new("No uncommitted Team Create script drafts.")
                                .small()
                                .color(p.text_muted),
                        );
                    }
                    for &r in &live_refs {
                        let state = self.live_draft_state(r);
                        let path = crate::mcp::tree::path(&self.game.doc, r);
                        let cls = self
                            .game
                            .doc
                            .class_of(r)
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "Script".into());
                        let (badge, color) = match state {
                            DraftState::Conflict => ("Conflict", p.danger),
                            DraftState::Rejected => ("Rejected", p.danger),
                            DraftState::Committing => ("Committing…", p.warning),
                            DraftState::Submitted => ("Submitted", p.success),
                            _ => ("Draft", p.info),
                        };
                        ui.horizontal(|ui| {
                            crate::icons::class_icon(ui, &cls, 16.0);
                            ui.label(&path);
                            ui.label(RichText::new(badge).small().color(color));
                            if ui.small_button("Open").clicked() {
                                open_ref = Some(r);
                            }
                            if !matches!(state, DraftState::Committing | DraftState::Submitted)
                                && ui.small_button("Commit").clicked()
                            {
                                commit_live = Some(r);
                            }
                            if state != DraftState::Committing
                                && ui.small_button("Revert").clicked()
                            {
                                discard_live = Some(r);
                            }
                        });
                    }
                    ui.add_space(8.0);
                    ui.separator();
                }

                ui.label(RichText::new("Open Script Buffers").strong());
                if local_entries.is_empty() {
                    ui.label(
                        RichText::new("No scripts are open in the Script Editor yet.")
                            .small()
                            .color(p.text_muted),
                    );
                }
                for (r, cls, path, modified, lines) in &local_entries {
                    ui.horizontal(|ui| {
                        crate::icons::class_icon(ui, cls, 16.0);
                        ui.label(path);
                        ui.label(RichText::new(format!("{lines}L")).small().color(p.text_muted));
                        if *modified {
                            ui.label(RichText::new("Modified").small().color(p.warning));
                        } else {
                            ui.label(RichText::new("Synced").small().color(p.success));
                        }
                        if ui.small_button("Open").clicked() {
                            open_ref = Some(*r);
                        }
                        if *modified {
                            if ui.small_button("Save").clicked() {
                                if let Some(buf) = self.scripts.bufs.get(r) {
                                    save_local = Some((*r, buf.text.clone()));
                                }
                            }
                            if ui.small_button("Revert").clicked() {
                                revert_local = Some(*r);
                            }
                        }
                    });
                }
            });

        if let Some(r) = open_ref {
            self.open_script.push(r);
        }
        if let Some(r) = commit_live {
            match self.mcp_commit_draft(r) {
                Ok(msg) => self.info(format!("[Drafts] {msg}")),
                Err(err) => self.error(format!("[Drafts] {err}")),
            }
        }
        if let Some(r) = discard_live {
            self.discard_live_draft(r);
            self.info("[Drafts] Reverted script draft to server version.");
        }
        if let Some((r, text)) = save_local {
            self.game.doc.set_props(
                "Save Script Draft",
                vec![(r, ustr("Source"), Variant::String(text))],
                None,
            );
            self.info("[Drafts] Saved script buffer to DataModel.");
        }
        if let Some(r) = revert_local {
            if let Some(Variant::String(src)) = self.game.doc.prop(r, "Source") {
                if let Some(buf) = self.scripts.bufs.get_mut(&r) {
                    buf.text = src;
                }
                self.info("[Drafts] Reverted script buffer to DataModel source.");
            }
        }
    }

    // -------------------------------------------------------------------------
    // 5. Find / Replace in Place
    // -------------------------------------------------------------------------

    pub fn find_in_place_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let can_edit = self.game.play.is_none();
        let mut replace_all = false;

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.ui.tools.find_query)
                    .hint_text("Find text across all scripts…")
                    .desired_width((ui.available_width() - 120.0).max(120.0)),
            );
            ui.checkbox(&mut self.ui.tools.find_case_sensitive, "Match case");
        });

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.ui.tools.find_replace)
                    .hint_text("Replace with…")
                    .desired_width((ui.available_width() - 120.0).max(120.0)),
            );
            let can_replace_all = can_edit
                && !self.ui.tools.find_query.is_empty()
                && !self.ui.tools.find_hits.is_empty();
            if ui
                .add_enabled(can_replace_all, egui::Button::new("Replace All"))
                .on_hover_text("Replace all matches across matching scripts")
                .clicked()
            {
                replace_all = true;
            }
        });

        ui.horizontal(|ui| {
            ui.label(RichText::new("Scope:").small().color(p.text_muted));
            for (idx, label) in [
                (0u8, "All Scripts"),
                (1, "Script"),
                (2, "LocalScript"),
                (3, "ModuleScript"),
            ] {
                if ui
                    .selectable_label(self.ui.tools.find_class_filter == idx, label)
                    .clicked()
                {
                    self.ui.tools.find_class_filter = idx;
                }
            }
        });

        let params_changed = self.ui.tools.find_query != self.ui.tools.find_last_query
            || self.ui.tools.find_case_sensitive != self.ui.tools.find_last_case
            || self.ui.tools.find_class_filter != self.ui.tools.find_last_filter;
        if params_changed {
            self.ui.tools.find_status = None;
        }
        if params_changed || self.game.doc.revision != self.ui.tools.find_last_rev {
            self.rescan_find_in_place();
        }

        let hit_count = self.ui.tools.find_hits.len();
        ui.horizontal(|ui| {
            let caption = if self.ui.tools.find_query.is_empty() {
                "Type a search term to scan all Script, LocalScript, and ModuleScript sources."
                    .to_string()
            } else {
                format!("{hit_count} match{}", if hit_count == 1 { "" } else { "es" })
            };
            ui.label(RichText::new(caption).small().color(p.text_muted));
            if let Some(status) = &self.ui.tools.find_status {
                ui.label(RichText::new(format!("· {status}")).small().color(p.success));
            }
        });
        ui.separator();

        let mut jump: Option<(Ref, usize)> = None;
        let mut replace_hit: Option<(Ref, usize)> = None;
        const ROW_H: f32 = 22.0;

        egui::ScrollArea::vertical()
            .id_salt("find_in_place_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H, hit_count, |ui, range| {
                for idx in range {
                    let hit = &self.ui.tools.find_hits[idx];
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width().max(1.0), ROW_H),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                            if ui
                                .add_enabled(can_edit, egui::Button::new("Replace").small())
                                .on_hover_text("Replace matches on this line")
                                .clicked()
                            {
                                replace_hit = Some((hit.script, hit.line));
                            }
                            let bg_slot = ui.painter().add(egui::Shape::Noop);
                            let resp = ui
                                .horizontal(|ui| {
                                    crate::icons::class_icon(ui, &hit.class, 14.0);
                                    ui.label(
                                        RichText::new(format!("{}:{}", hit.path, hit.line))
                                            .strong()
                                            .small(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&hit.preview)
                                                .font(FontId::monospace(12.0))
                                                .color(p.text_muted),
                                        )
                                        .truncate(),
                                    );
                                })
                                .response
                                .interact(Sense::click());
                            if resp.hovered() {
                                ui.painter().set(
                                    bg_slot,
                                    egui::Shape::rect_filled(resp.rect, 2.0, p.hover),
                                );
                            }
                            if resp.clicked() {
                                jump = Some((hit.script, hit.line));
                            }
                        },
                    );
                }
            });

        if let Some((r, line)) = replace_hit {
            self.replace_find_in_place_hit(ui.ctx(), r, line);
        } else if replace_all {
            self.replace_all_find_in_place(ui.ctx());
        } else if let Some((r, line)) = jump {
            self.scripts.goto.insert(r, line);
            self.open_script.push(r);
        }
    }

    fn sync_open_script_buffer(
        &mut self,
        ctx: &egui::Context,
        script_ref: Ref,
        old_src: &str,
        new_src: &str,
    ) {
        if let Some(buf) = self.scripts.bufs.get_mut(&script_ref) {
            buf.text = new_src.to_string();
        }
        let editor_id = egui::Id::new(("script_text", script_ref));
        if let Some(mut state) = egui::TextEdit::load_state(ctx, editor_id) {
            if let Some(mut range) = state.cursor.char_range() {
                let max_chars = new_src.chars().count();
                range.primary.index.0 = range.primary.index.0.min(max_chars);
                range.secondary.index.0 = range.secondary.index.0.min(max_chars);
                state.cursor.set_char_range(Some(range));
                state.store(ctx, editor_id);
            }
        }
        if let Some(change) = crate::plugin_host::script_docs::diff(old_src, new_src) {
            crate::plugin_host::script_docs::changed(script_ref, vec![change]);
        }
    }

    fn replace_find_in_place_hit(&mut self, ctx: &egui::Context, r: Ref, line_1based: usize) {
        let query = self.ui.tools.find_query.clone();
        if query.is_empty() {
            return;
        }
        let replacement = self.ui.tools.find_replace.clone();
        let case_sensitive = self.ui.tools.find_case_sensitive;
        let Some(Variant::String(src)) = self.game.doc.prop(r, "Source") else {
            return;
        };

        let mut offset = 0usize;
        let mut target_range = None;
        for (idx, line) in src.split('\n').enumerate() {
            if idx + 1 == line_1based {
                target_range = Some(offset..offset + line.len());
                break;
            }
            offset += line.len() + 1;
        }
        let Some(range) = target_range else {
            return;
        };

        let (updated_line, replaced) = crate::script_editor::replace_all_in_text(
            &src[range.clone()],
            &query,
            &replacement,
            case_sensitive,
        );
        if replaced == 0 {
            return;
        }

        let mut new_src = String::with_capacity(src.len() + updated_line.len());
        new_src.push_str(&src[..range.start]);
        new_src.push_str(&updated_line);
        new_src.push_str(&src[range.end..]);
        if new_src == src {
            return;
        }

        self.game.doc.set_props(
            "Replace in Place",
            vec![(r, ustr("Source"), Variant::String(new_src.clone()))],
            None,
        );
        self.sync_open_script_buffer(ctx, r, &src, &new_src);
        self.ui.tools.find_status = Some(format!(
            "Replaced {replaced} occurrence{} on line {line_1based}",
            if replaced == 1 { "" } else { "s" }
        ));
        self.rescan_find_in_place();
    }

    fn replace_all_find_in_place(&mut self, ctx: &egui::Context) {
        let query = self.ui.tools.find_query.clone();
        if query.is_empty() {
            return;
        }
        let replacement = self.ui.tools.find_replace.clone();
        let case_sensitive = self.ui.tools.find_case_sensitive;
        let scope = self.ui.tools.find_class_filter;

        let mut edits = Vec::new();
        let mut synced = Vec::new();
        let mut total_replaced = 0usize;

        for inst in self.game.doc.dom.descendants() {
            let cls = inst.class.as_str();
            if !matches_script_scope(cls, scope) {
                continue;
            }
            let Some(Variant::String(src)) = inst.properties.get(&ustr("Source")) else {
                continue;
            };
            let (new_src, count) = crate::script_editor::replace_all_in_text(
                src,
                &query,
                &replacement,
                case_sensitive,
            );
            if count > 0 && new_src != *src {
                let r = inst.referent();
                edits.push((r, ustr("Source"), Variant::String(new_src.clone())));
                synced.push((r, src.clone(), new_src));
                total_replaced += count;
            }
        }

        if edits.is_empty() {
            return;
        }

        let scripts_updated = edits.len();
        self.game.doc.set_props("Replace All in Place", edits, None);
        for (r, old_src, new_src) in synced {
            self.sync_open_script_buffer(ctx, r, &old_src, &new_src);
        }
        self.ui.tools.find_status = Some(format!(
            "Replaced {total_replaced} occurrence{} across {scripts_updated} script{}",
            if total_replaced == 1 { "" } else { "s" },
            if scripts_updated == 1 { "" } else { "s" },
        ));
        self.rescan_find_in_place();
    }

    fn rescan_find_in_place(&mut self) {
        let query = self.ui.tools.find_query.clone();
        let case_sensitive = self.ui.tools.find_case_sensitive;
        let scope = self.ui.tools.find_class_filter;
        let query_lower = query.to_lowercase();

        let mut hits = Vec::new();
        if !query.is_empty() {
            let doc = &self.game.doc;
            'scripts: for inst in doc.dom.descendants() {
                let cls = inst.class.as_str();
                if !matches_script_scope(cls, scope) {
                    continue;
                }
                let Some(Variant::String(src)) = inst.properties.get(&ustr("Source")) else {
                    continue;
                };
                let path = crate::mcp::tree::path(doc, inst.referent());
                for (idx, line) in src.lines().enumerate() {
                    let found = if case_sensitive {
                        line.contains(&query)
                    } else {
                        line.to_lowercase().contains(&query_lower)
                    };
                    if found {
                        let trimmed = line.trim();
                        let mut preview: String = trimmed.chars().take(140).collect();
                        if trimmed.chars().count() > 140 {
                            preview.push('…');
                        }
                        hits.push(FindHit {
                            script: inst.referent(),
                            class: cls.to_string(),
                            path: path.clone(),
                            line: idx + 1,
                            preview,
                        });
                        if hits.len() >= 1000 {
                            break 'scripts;
                        }
                    }
                }
            }
        }

        self.ui.tools.find_hits = hits;
        self.ui.tools.find_last_query = query;
        self.ui.tools.find_last_case = case_sensitive;
        self.ui.tools.find_last_filter = scope;
        self.ui.tools.find_last_rev = self.game.doc.revision;
    }

    // -------------------------------------------------------------------------
    // 6. Object Browser
    // -------------------------------------------------------------------------

    pub fn object_browser_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.ui.tools.browser_tab == 0, "Classes")
                .clicked()
            {
                self.ui.tools.browser_tab = 0;
            }
            if ui
                .selectable_label(self.ui.tools.browser_tab == 1, "Enums")
                .clicked()
            {
                self.ui.tools.browser_tab = 1;
            }
            ui.separator();
            let hint = if self.ui.tools.browser_tab == 0 {
                "Filter classes…"
            } else {
                "Filter enums…"
            };
            ui.add(
                egui::TextEdit::singleline(&mut self.ui.tools.browser_query)
                    .hint_text(hint)
                    .desired_width(180.0),
            );
            if self.ui.tools.browser_tab == 0 {
                ui.checkbox(&mut self.ui.tools.browser_show_inherited, "Inherited");
                ui.checkbox(&mut self.ui.tools.browser_show_hidden, "Hidden");
            }
        });
        ui.separator();

        if self.ui.tools.browser_tab == 1 {
            self.object_browser_enums_ui(ui);
            return;
        }

        let api = rostudio_core::api::get();
        let db = rostudio_core::doc::db();
        let query = self.ui.tools.browser_query.trim().to_lowercase();

        let mut class_names: Vec<String> = if let Some(a) = api {
            a.class_order
                .iter()
                .filter(|c| query.is_empty() || c.to_lowercase().contains(&query))
                .cloned()
                .collect()
        } else {
            let mut list: Vec<String> = db
                .classes
                .keys()
                .filter(|c| query.is_empty() || c.to_lowercase().contains(&query))
                .map(|c| (*c).to_string())
                .collect();
            list.sort();
            list
        };
        if !query.is_empty() {
            class_names.sort_by_key(|c| (!c.to_lowercase().starts_with(&query), c.len(), c.clone()));
        }

        let avail = ui.available_size();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((avail.x * 0.34).clamp(150.0, 240.0));
                ui.label(
                    RichText::new(format!("{} classes", class_names.len()))
                        .small()
                        .color(p.text_muted),
                );
                egui::ScrollArea::vertical()
                    .id_salt("obj_browser_classes")
                    .max_height((avail.y - 24.0).max(160.0))
                    .show(ui, |ui| {
                        for name in &class_names {
                            let selected = self.ui.tools.browser_selected == *name;
                            ui.horizontal(|ui| {
                                crate::icons::class_icon(ui, name, 14.0);
                                if ui.selectable_label(selected, name).clicked() {
                                    self.ui.tools.browser_selected = name.clone();
                                }
                            });
                        }
                    });
            });

            ui.separator();

            ui.vertical(|ui| {
                let sel = self.ui.tools.browser_selected.clone();
                ui.horizontal(|ui| {
                    crate::icons::class_icon(ui, &sel, 18.0);
                    ui.label(RichText::new(&sel).strong().size(15.0));
                    if rostudio_core::doc::is_creatable(&sel) {
                        ui.label(RichText::new("Creatable").small().color(p.success));
                    }
                    if api.and_then(|a| a.classes.get(&sel)).is_some_and(|c| c.service) {
                        ui.label(RichText::new("Service").small().color(p.info));
                    }
                });

                let mut hierarchy = Vec::new();
                let mut cursor = Some(sel.clone());
                while let Some(curr) = cursor {
                    hierarchy.push(curr.clone());
                    cursor = if let Some(a) = api {
                        a.classes.get(&curr).and_then(|c| c.superclass.clone())
                    } else {
                        db.classes
                            .get(curr.as_str())
                            .and_then(|c| c.superclass.as_ref().map(|s| s.to_string()))
                    };
                }

                if hierarchy.len() > 1 {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Hierarchy:").small().color(p.text_muted));
                        for (idx, ancestor) in hierarchy.iter().enumerate() {
                            if idx > 0 {
                                ui.label(RichText::new("→").small().color(p.text_muted));
                            }
                            if ui.small_button(ancestor).clicked() {
                                self.ui.tools.browser_selected = ancestor.clone();
                            }
                        }
                    });
                }

                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ui.tools.browser_member_filter)
                            .hint_text("Filter members…")
                            .desired_width(200.0),
                    );
                });
                ui.separator();

                let member_filter = self.ui.tools.browser_member_filter.trim().to_lowercase();
                let show_inherited = self.ui.tools.browser_show_inherited;
                let show_hidden = self.ui.tools.browser_show_hidden;

                let walk_classes: Vec<&str> = if show_inherited {
                    hierarchy.iter().map(String::as_str).collect()
                } else {
                    vec![sel.as_str()]
                };

                egui::ScrollArea::vertical()
                    .id_salt("obj_browser_members")
                    .max_height((avail.y - 96.0).max(120.0))
                    .show(ui, |ui| {
                        if let Some(a) = api {
                            let mut seen = BTreeSet::new();
                            let mut props = Vec::new();
                            let mut funcs = Vec::new();
                            let mut events = Vec::new();
                            let mut callbacks = Vec::new();

                            for &cls in &walk_classes {
                                let Some(cdef) = a.classes.get(cls) else {
                                    continue;
                                };
                                for mname in &cdef.order {
                                    if !seen.insert(mname.clone()) {
                                        continue;
                                    }
                                    let Some(member) = cdef.members.get(mname) else {
                                        continue;
                                    };
                                    if member.hidden && !show_hidden {
                                        continue;
                                    }
                                    if !member_filter.is_empty()
                                        && !mname.to_lowercase().contains(&member_filter)
                                    {
                                        continue;
                                    }
                                    let row = (
                                        mname.clone(),
                                        cls.to_string(),
                                        member.read_only,
                                        member.deprecated,
                                        member.security.clone(),
                                    );
                                    match member.kind {
                                        rostudio_core::api::Kind::Property => props.push(row),
                                        rostudio_core::api::Kind::Function => funcs.push(row),
                                        rostudio_core::api::Kind::Event => events.push(row),
                                        rostudio_core::api::Kind::Callback => callbacks.push(row),
                                    }
                                }
                            }

                            for (heading, entries, accent_col) in [
                                ("Properties", props, p.info),
                                ("Methods / Functions", funcs, p.accent_secondary),
                                ("Events", events, p.warning),
                                ("Callbacks", callbacks, p.success),
                            ] {
                                if entries.is_empty() {
                                    continue;
                                }
                                egui::CollapsingHeader::new(format!(
                                    "{heading} ({})",
                                    entries.len()
                                ))
                                .default_open(
                                    heading == "Properties" || heading == "Methods / Functions",
                                )
                                .show(ui, |ui| {
                                    for (name, owner, read_only, deprecated, security) in entries {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(&name).color(accent_col));
                                            if owner != sel {
                                                ui.label(
                                                    RichText::new(format!("({owner})"))
                                                        .small()
                                                        .color(p.text_muted),
                                                );
                                            }
                                            if read_only {
                                                ui.label(
                                                    RichText::new("RO").small().color(p.text_muted),
                                                );
                                            }
                                            if deprecated {
                                                ui.label(
                                                    RichText::new("Deprecated")
                                                        .small()
                                                        .color(p.warning),
                                                );
                                            }
                                            if security != "None" {
                                                ui.label(
                                                    RichText::new(security)
                                                        .small()
                                                        .color(p.text_muted),
                                                );
                                            }
                                        });
                                    }
                                });
                            }
                        } else {
                            let mut seen = BTreeSet::new();
                            let mut props: Vec<(String, String)> = Vec::new();
                            for &cls in &walk_classes {
                                let Some(cdef) = db.classes.get(cls) else {
                                    continue;
                                };
                                for pname in cdef.properties.keys() {
                                    let prop_name = pname.to_string();
                                    if !seen.insert(prop_name.clone()) {
                                        continue;
                                    }
                                    if !member_filter.is_empty()
                                        && !prop_name.to_lowercase().contains(&member_filter)
                                    {
                                        continue;
                                    }
                                    props.push((prop_name, cls.to_string()));
                                }
                            }
                            props.sort_by(|a, b| a.0.cmp(&b.0));
                            ui.label(
                                RichText::new(format!("Properties ({})", props.len())).strong(),
                            );
                            for (prop_name, owner) in props {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&prop_name).color(p.info));
                                    if owner != sel {
                                        ui.label(
                                            RichText::new(format!("({owner})"))
                                                .small()
                                                .color(p.text_muted),
                                        );
                                    }
                                });
                            }
                        }
                    });
            });
        });
    }

    fn object_browser_enums_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let query = self.ui.tools.browser_query.trim().to_lowercase();
        let api = rostudio_core::api::get();
        let db = rostudio_core::doc::db();

        let mut enum_names: Vec<String> = if let Some(a) = api {
            a.enums
                .keys()
                .filter(|e| query.is_empty() || e.to_lowercase().contains(&query))
                .cloned()
                .collect()
        } else {
            db.enums
                .keys()
                .filter(|e| query.is_empty() || e.to_lowercase().contains(&query))
                .map(|e| (*e).to_string())
                .collect()
        };
        enum_names.sort();

        let avail = ui.available_size();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((avail.x * 0.34).clamp(150.0, 240.0));
                ui.label(
                    RichText::new(format!("{} enums", enum_names.len()))
                        .small()
                        .color(p.text_muted),
                );
                egui::ScrollArea::vertical()
                    .id_salt("obj_browser_enums")
                    .max_height((avail.y - 24.0).max(160.0))
                    .show(ui, |ui| {
                        for name in &enum_names {
                            let selected = self.ui.tools.browser_selected_enum == *name;
                            if ui.selectable_label(selected, name).clicked() {
                                self.ui.tools.browser_selected_enum = name.clone();
                            }
                        }
                    });
            });

            ui.separator();

            ui.vertical(|ui| {
                let sel = self.ui.tools.browser_selected_enum.clone();
                ui.label(RichText::new(format!("Enum.{sel}")).strong().size(15.0));
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("obj_browser_enum_items")
                    .max_height((avail.y - 48.0).max(140.0))
                    .show(ui, |ui| {
                        if let Some(items) = api.and_then(|a| a.enums.get(&sel)) {
                            for (item_name, val) in items {
                                ui.horizontal(|ui| {
                                    ui.label(item_name);
                                    ui.label(
                                        RichText::new(format!("= {val}"))
                                            .small()
                                            .color(p.text_muted),
                                    );
                                });
                            }
                        } else if let Some(edef) = db.enums.get(sel.as_str()) {
                            let mut items: Vec<(&str, u32)> =
                                edef.items.iter().map(|(k, v)| (k.as_ref(), *v)).collect();
                            items.sort_by_key(|(_, val)| *val);
                            for (item_name, val) in items {
                                ui.horizontal(|ui| {
                                    ui.label(item_name);
                                    ui.label(
                                        RichText::new(format!("= {val}"))
                                            .small()
                                            .color(p.text_muted),
                                    );
                                });
                            }
                        }
                    });
            });
        });
    }
}

#[inline]
fn matches_script_scope(class_name: &str, scope: u8) -> bool {
    if !is_script_class(class_name) {
        return false;
    }
    match scope {
        1 => class_name == "Script",
        2 => class_name == "LocalScript",
        3 => class_name == "ModuleScript",
        _ => true,
    }
}

impl Editor {
    // -------------------------------------------------------------------------
    // 7. Script Analysis
    // -------------------------------------------------------------------------

    pub fn script_analysis_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();

        if let Some(rx) = self.ui.tools.analysis_rx.as_ref() {
            match rx.try_recv() {
                Ok(job) => {
                    self.ui.tools.analysis_rx = None;
                    if job.generation == self.ui.tools.analysis_generation
                        && job.doc_id == self.game.doc.id
                    {
                        self.ui.tools.analysis_diags = job.diags;
                        self.ui.tools.analysis_checked_scripts = job.checked_scripts;
                        self.ui.tools.analysis_err_count = job.err_count;
                        self.ui.tools.analysis_warn_count = job.warn_count;
                        self.ui.tools.analysis_has_run = true;
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.ui.tools.analysis_rx = None;
                    self.ui.tools.analysis_has_run = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        if self.ui.tools.analysis_doc_id != self.game.doc.id {
            self.ui.tools.analysis_doc_id = self.game.doc.id;
            self.ui.tools.analysis_diags.clear();
            self.ui.tools.analysis_checked_scripts = 0;
            self.ui.tools.analysis_err_count = 0;
            self.ui.tools.analysis_warn_count = 0;
            self.ui.tools.analysis_has_run = false;
            self.ui.tools.analysis_rx = None;
        }

        if !self.ui.tools.analysis_has_run && self.ui.tools.analysis_rx.is_none() {
            self.start_script_analysis(ui.ctx());
        }

        let mut trigger_refresh = false;
        let running = self.ui.tools.analysis_rx.is_some();
        ui.horizontal(|ui| {
            if ui.button("Refresh").clicked() {
                trigger_refresh = true;
            }
            if ui
                .checkbox(&mut self.ui.tools.analysis_include_warnings, "Include warnings")
                .changed()
            {
                trigger_refresh = true;
            }
            ui.separator();
            if running {
                ui.spinner();
                ui.label(RichText::new("Analyzing scripts…").small().color(p.text_muted));
            } else {
                let errs = self.ui.tools.analysis_err_count;
                let warns = self.ui.tools.analysis_warn_count;
                ui.label(
                    RichText::new(format!(
                        "{} scripts checked · {errs} error{} · {warns} warning{}",
                        self.ui.tools.analysis_checked_scripts,
                        if errs == 1 { "" } else { "s" },
                        if warns == 1 { "" } else { "s" },
                    ))
                    .small()
                    .color(p.text_muted),
                );
            }
        });
        if trigger_refresh {
            self.start_script_analysis(ui.ctx());
        }
        ui.separator();

        let mut jump: Option<(Ref, usize)> = None;
        if self.ui.tools.analysis_diags.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("script_analysis_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);
                    if self.ui.tools.analysis_rx.is_some() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Analyzing scripts in background…")
                                    .color(p.text_muted),
                            );
                        });
                    } else {
                        ui.label(
                            RichText::new("No syntax errors or warnings found.").color(p.success),
                        );
                    }
                });
        } else {
            const ROW_H: f32 = 20.0;
            let total = self.ui.tools.analysis_diags.len();
            egui::ScrollArea::vertical()
                .id_salt("script_analysis_scroll")
                .auto_shrink([false, false])
                .show_rows(ui, ROW_H, total, |ui, range| {
                    for idx in range {
                        let diag = &self.ui.tools.analysis_diags[idx];
                        let (badge, badge_col) = match diag.severity {
                            DiagSeverity::Error => ("ERR", p.danger),
                            DiagSeverity::Warning => ("WARN", p.warning),
                        };
                        let bg_slot = ui.painter().add(egui::Shape::Noop);
                        let resp = ui
                            .allocate_ui_with_layout(
                                Vec2::new(ui.available_width().max(1.0), ROW_H),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                    ui.label(RichText::new(badge).small().strong().color(badge_col));
                                    ui.label(
                                        RichText::new(format!("{}:{}", diag.path, diag.line))
                                            .strong()
                                            .small(),
                                    );
                                    ui.add(
                                        egui::Label::new(RichText::new(&diag.message).small())
                                            .truncate(),
                                    );
                                },
                            )
                            .response
                            .interact(Sense::click());
                        if resp.hovered() {
                            ui.painter()
                                .set(bg_slot, egui::Shape::rect_filled(resp.rect, 2.0, p.hover));
                        }
                        if resp.clicked() {
                            jump = Some((diag.script, diag.line));
                        }
                    }
                });
        }

        if let Some((r, line)) = jump {
            self.scripts.goto.insert(r, line);
            self.open_script.push(r);
        }
    }

    fn start_script_analysis(&mut self, ctx: &egui::Context) {
        let include_warnings = self.ui.tools.analysis_include_warnings;
        let doc_id = self.game.doc.id;
        let doc = &self.game.doc;
        let mut scripts: Vec<(Ref, String, String)> = Vec::new();

        for inst in doc.dom.descendants() {
            if !is_script_class(inst.class.as_str()) {
                continue;
            }
            let r = inst.referent();
            let path = crate::mcp::tree::path(doc, r);
            let src = self
                .scripts
                .bufs
                .get(&r)
                .map(|b| b.text.clone())
                .unwrap_or_else(|| match inst.properties.get(&ustr("Source")) {
                    Some(Variant::String(s)) => s.clone(),
                    _ => String::new(),
                });
            scripts.push((r, path, src));
        }

        self.ui.tools.analysis_generation = self.ui.tools.analysis_generation.wrapping_add(1);
        let generation = self.ui.tools.analysis_generation;
        self.ui.tools.analysis_doc_id = doc_id;
        let (tx, rx) = mpsc::channel();
        let repaint_ctx = ctx.clone();

        std::thread::spawn(move || {
            let checked_scripts = scripts.len();
            let mut diags = Vec::new();
            let mut err_count = 0usize;
            let mut warn_count = 0usize;

            for (r, path, src) in scripts {
                for item in crate::luau_intellisense::analyze_script(&src, &path, include_warnings) {
                    let severity = match item.severity {
                        crate::luau_intellisense::ScriptDiagSeverity::Error => {
                            err_count += 1;
                            DiagSeverity::Error
                        }
                        crate::luau_intellisense::ScriptDiagSeverity::Warning => {
                            warn_count += 1;
                            DiagSeverity::Warning
                        }
                    };
                    diags.push(AnalysisDiag {
                        script: r,
                        path: path.clone(),
                        line: item.line,
                        severity,
                        message: format!("[{}] {}", item.code, item.message),
                    });
                }
            }

            diags.sort_by(|a, b| {
                (a.severity != DiagSeverity::Error)
                    .cmp(&(b.severity != DiagSeverity::Error))
                    .then_with(|| a.path.cmp(&b.path))
                    .then_with(|| a.line.cmp(&b.line))
            });

            let _ = tx.send(AnalysisJobResult {
                generation,
                doc_id,
                checked_scripts,
                err_count,
                warn_count,
                diags,
            });
            repaint_ctx.request_repaint();
        });

        self.ui.tools.analysis_rx = Some(rx);
    }

    // -------------------------------------------------------------------------
    // 8. Script Activity
    // -------------------------------------------------------------------------

    fn refresh_script_activity(&mut self) {
        let doc = &self.game.doc;
        let mut rows = Vec::new();
        for inst in doc.dom.descendants() {
            let cls = inst.class.as_str();
            if !is_script_class(cls) {
                continue;
            }
            let r = inst.referent();
            let path = crate::mcp::tree::path(doc, r);
            let disabled = is_script_disabled(inst);
            let lines = match inst.properties.get(&ustr("Source")) {
                Some(Variant::String(s)) if !s.is_empty() => {
                    s.bytes().filter(|&b| b == b'\n').count() + 1
                }
                _ => 0,
            };
            let cls_string = cls.to_string();
            let cls_lower = cls_string.to_lowercase();
            let path_lower = path.to_lowercase();
            rows.push(ActivityRow {
                script: r,
                cls: cls_string,
                cls_lower,
                path,
                path_lower,
                disabled,
                lines,
            });
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        self.ui.tools.activity_rows = rows;
        self.ui.tools.activity_doc_id = self.game.doc.id;
        self.ui.tools.activity_last_rev = self.game.doc.revision;
        self.ui.tools.activity_has_run = true;
        self.ui.tools.activity_last_scan = Some(Instant::now());
        self.rebuild_script_activity_filter();
    }

    fn rebuild_script_activity_filter(&mut self) {
        let query = self.ui.tools.activity_filter.trim().to_lowercase();
        self.ui.tools.activity_filtered.clear();
        if query.is_empty() {
            self.ui
                .tools
                .activity_filtered
                .extend(0..self.ui.tools.activity_rows.len());
        } else {
            for (idx, row) in self.ui.tools.activity_rows.iter().enumerate() {
                if row.path_lower.contains(&query) || row.cls_lower.contains(&query) {
                    self.ui.tools.activity_filtered.push(idx);
                }
            }
        }
        self.ui.tools.activity_last_filter = self.ui.tools.activity_filter.clone();
    }

    pub fn script_activity_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let playing = self.game.is_playing();
        let mut force_refresh = false;

        ui.horizontal(|ui| {
            if ui.button("Refresh").clicked() {
                force_refresh = true;
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.ui.tools.activity_filter)
                    .hint_text("Filter scripts…")
                    .desired_width(180.0),
            );
            let mode_text = match self.game.play_status() {
                Some(s) => format!("Live: {s}"),
                None => "Edit Mode".to_string(),
            };
            ui.label(RichText::new(mode_text).small().color(p.text_muted));
            ui.label(
                RichText::new(format!("· {} scripts", self.ui.tools.activity_filtered.len()))
                    .small()
                    .color(p.text_muted),
            );
        });
        ui.separator();

        let doc_changed =
            !self.ui.tools.activity_has_run || self.ui.tools.activity_doc_id != self.game.doc.id;
        let rev_changed = self.ui.tools.activity_last_rev != self.game.doc.revision;
        if force_refresh || doc_changed {
            self.refresh_script_activity();
        } else if rev_changed {
            let ready = self
                .ui
                .tools
                .activity_last_scan
                .map_or(true, |t| t.elapsed() >= Duration::from_millis(500));
            if ready {
                self.refresh_script_activity();
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
        }
        if self.ui.tools.activity_filter != self.ui.tools.activity_last_filter {
            self.rebuild_script_activity_filter();
        }

        let mut open_ref: Option<Ref> = None;
        let mut toggle_disabled: Option<(Ref, bool)> = None;

        if self.ui.tools.activity_filtered.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("script_activity_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.label(RichText::new("No scripts found.").color(p.text_muted));
                });
        } else {
            const ROW_H: f32 = 22.0;
            let total = self.ui.tools.activity_filtered.len();
            egui::ScrollArea::vertical()
                .id_salt("script_activity_scroll")
                .auto_shrink([false, false])
                .show_rows(ui, ROW_H, total, |ui, range| {
                    for idx in range {
                        let row = &self.ui.tools.activity_rows[self.ui.tools.activity_filtered[idx]];
                        ui.allocate_ui_with_layout(
                            Vec2::new(ui.available_width().max(1.0), ROW_H),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                crate::icons::class_icon(ui, &row.cls, 16.0);
                                let (badge, badge_col) = if row.cls == "ModuleScript" {
                                    ("Module", p.text_muted)
                                } else if row.disabled {
                                    ("Disabled", p.text_muted)
                                } else if playing {
                                    ("Running", p.success)
                                } else {
                                    ("Ready", p.info)
                                };
                                ui.label(RichText::new(badge).small().color(badge_col));
                                if ui.link(&row.path).clicked() {
                                    open_ref = Some(row.script);
                                }
                                ui.label(
                                    RichText::new(format!("{}L", row.lines))
                                        .small()
                                        .color(p.text_muted),
                                );
                                if row.cls != "ModuleScript" {
                                    let mut dis = row.disabled;
                                    if ui
                                        .add_enabled(
                                            !playing,
                                            egui::Checkbox::new(&mut dis, "Disabled"),
                                        )
                                        .changed()
                                    {
                                        toggle_disabled = Some((row.script, dis));
                                    }
                                }
                            },
                        );
                    }
                });
        }

        if let Some(r) = open_ref {
            self.open_script.push(r);
        }
        if let Some((r, dis)) = toggle_disabled {
            self.game.doc.set_props(
                "Toggle Script Disabled",
                vec![
                    (r, ustr("Disabled"), Variant::Bool(dis)),
                    (r, ustr("Enabled"), Variant::Bool(!dis)),
                ],
                None,
            );
            if let Some(row) = self.ui.tools.activity_rows.iter_mut().find(|row| row.script == r) {
                row.disabled = dis;
            }
            self.ui.tools.activity_last_rev = self.game.doc.revision;
        }
    }

    // -------------------------------------------------------------------------
    // 9. Run Script
    // -------------------------------------------------------------------------

    fn start_run_script_picker(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_os = "android"))]
        {
            let (tx, rx) = mpsc::channel();
            let repaint_ctx = ctx.clone();
            let dialog = rfd::AsyncFileDialog::new()
                .set_title("Run Luau Script")
                .add_filter("Luau Scripts", &["luau", "lua", "txt"]);
            std::thread::spawn(move || {
                let picked =
                    pollster::block_on(dialog.pick_file()).map(|h| h.path().to_path_buf());
                let _ = tx.send(picked);
                repaint_ctx.request_repaint();
            });
            self.ui.tools.run_script_picker = Some(rx);
        }
        #[cfg(target_os = "android")]
        {
            let _ = ctx;
            self.ui.tools.run_script_status = Some((
                true,
                "Enter a .lua/.luau path below or paste code directly to run.".to_string(),
            ));
        }
    }

    fn poll_run_script_picker(&mut self) {
        let Some(rx) = self.ui.tools.run_script_picker.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(Some(path)) => {
                self.ui.tools.run_script_picker = None;
                self.ui.tools.run_script_path = path.display().to_string();
                match std::fs::read_to_string(&path) {
                    Ok(code) => {
                        self.ui.tools.run_script_code = code.clone();
                        self.info(format!("[Run Script] Loaded {}", path.display()));
                        let outcome = self.execute_luau_snippet(
                            &code,
                            self.ui.tools.run_script_target,
                            "Run Script",
                        );
                        self.ui.tools.run_script_status = Some(match outcome {
                            Ok(Some(res)) => (!res.starts_with("Error:"), res),
                            Ok(None) => (true, "Running script…".to_string()),
                            Err(err) => {
                                self.error(format!("[Run Script] {err}"));
                                (false, format!("Error: {err}"))
                            }
                        });
                    }
                    Err(err) => {
                        let msg = format!("Could not read {}: {err}", path.display());
                        self.error(format!("[Run Script] {msg}"));
                        self.ui.tools.run_script_status = Some((false, format!("Error: {msg}")));
                    }
                }
            }
            Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                self.ui.tools.run_script_picker = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    pub fn run_script_panel_ui(&mut self, ui: &mut egui::Ui) {
        let playing = self.game.is_playing();
        let has_client = playing && self.game.play_sides().contains(&Side::Client);
        let mut target = self.ui.tools.run_script_target;
        let ctx = ui.ctx().clone();

        ui.horizontal(|ui| {
            Self::draw_eval_target_selector(ui, playing, has_client, &mut target);
            self.ui.tools.run_script_target = target;
            ui.separator();
            let picking = self.ui.tools.run_script_picker.is_some();
            if ui
                .add_enabled(!picking, egui::Button::new("Browse .lua / .luau…"))
                .clicked()
            {
                self.start_run_script_picker(&ctx);
            }
        });

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.ui.tools.run_script_path)
                    .hint_text("Path to .lua / .luau file…")
                    .desired_width((ui.available_width() - 80.0).max(120.0)),
            );
            if ui.button("Load File").clicked() {
                let trimmed = self.ui.tools.run_script_path.trim().to_string();
                if !trimmed.is_empty() {
                    match std::fs::read_to_string(&trimmed) {
                        Ok(text) => {
                            self.ui.tools.run_script_code = text;
                            self.ui.tools.run_script_status =
                                Some((true, format!("Loaded {trimmed}")));
                        }
                        Err(err) => {
                            self.ui.tools.run_script_status =
                                Some((false, format!("Error: {err}")));
                        }
                    }
                }
            }
        });

        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("run_script_editor_scroll")
            .max_height(200.0)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.ui.tools.run_script_code)
                        .font(FontId::monospace(12.5))
                        .desired_rows(10)
                        .desired_width(ui.available_width()),
                );
            });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("Run Now").clicked() {
                let code = self.ui.tools.run_script_code.clone();
                let outcome = self.execute_luau_snippet(
                    &code,
                    self.ui.tools.run_script_target,
                    "Run Script",
                );
                self.ui.tools.run_script_status = Some(match outcome {
                    Ok(Some(res)) => (!res.starts_with("Error:"), res),
                    Ok(None) => (true, "Running…".to_string()),
                    Err(err) => {
                        self.error(format!("[Run Script] {err}"));
                        (false, format!("Error: {err}"))
                    }
                });
            }
            draw_status_line(ui, self.ui.tools.run_script_status.as_ref());
        });
    }

    // -------------------------------------------------------------------------
    // 10. Tag Editor (CollectionService)
    // -------------------------------------------------------------------------

    pub fn tag_editor_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let playing = self.game.is_playing();
        let selection = self.game.doc.selection.clone();

        let mut tag_map: BTreeMap<String, Vec<Ref>> = BTreeMap::new();
        for custom in &self.ui.tools.tag_custom {
            tag_map.entry(custom.clone()).or_default();
        }
        for inst in self.game.doc.dom.descendants() {
            if let Some(Variant::Tags(tags)) = inst.properties.get(&ustr("Tags")) {
                for tag in tags.iter() {
                    tag_map
                        .entry(tag.to_string())
                        .or_default()
                        .push(inst.referent());
                }
            }
        }

        ui.horizontal(|ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.ui.tools.tag_new_name)
                    .hint_text("New CollectionService tag…")
                    .desired_width((ui.available_width() - 80.0).max(120.0)),
            );
            let add_now = ui.button("Add Tag").clicked()
                || (resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if add_now {
                let name = self.ui.tools.tag_new_name.trim().to_string();
                if !name.is_empty() {
                    self.ui.tools.tag_custom.insert(name.clone());
                    self.ui.tools.tag_new_name.clear();
                    if !playing && !selection.is_empty() {
                        self.apply_tag_to_selection(&name, true);
                    }
                }
            }
        });

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.ui.tools.tag_filter)
                    .hint_text("Filter tags…")
                    .desired_width(150.0),
            );
            ui.label(
                RichText::new(format!("{} selected", selection.len()))
                    .small()
                    .color(p.text_muted),
            );
        });
        ui.separator();

        let query = self.ui.tools.tag_filter.trim().to_lowercase();
        let mut toggle_action: Option<(String, bool)> = None;
        let mut select_refs: Option<Vec<Ref>> = None;

        egui::ScrollArea::vertical()
            .id_salt("tag_editor_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if tag_map.is_empty() {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("No CollectionService tags in this place yet. Add one above.")
                            .small()
                            .color(p.text_muted),
                    );
                    return;
                }
                for (tag, refs) in &tag_map {
                    if !query.is_empty() && !tag.to_lowercase().contains(&query) {
                        continue;
                    }
                    let all_have = !selection.is_empty() && selection.iter().all(|r| refs.contains(r));
                    let any_has = !selection.is_empty() && selection.iter().any(|r| refs.contains(r));
                    let mut checked = all_have;

                    ui.horizontal(|ui| {
                        let label = if any_has && !all_have {
                            format!("{tag} (partial)")
                        } else {
                            tag.clone()
                        };
                        if ui
                            .add_enabled(
                                !playing && !selection.is_empty(),
                                egui::Checkbox::new(&mut checked, label),
                            )
                            .changed()
                        {
                            toggle_action = Some((tag.clone(), checked));
                        }
                        ui.label(RichText::new(format!("({})", refs.len())).small().color(p.text_muted));
                        if !refs.is_empty() && ui.small_button("Select").clicked() {
                            select_refs = Some(refs.clone());
                        }
                    });
                }
            });

        if let Some((tag, add)) = toggle_action {
            self.apply_tag_to_selection(&tag, add);
        }
        if let Some(refs) = select_refs {
            self.select(refs);
        }
    }

    fn apply_tag_to_selection(&mut self, tag: &str, add: bool) {
        let selection = self.game.doc.selection.clone();
        if selection.is_empty() {
            return;
        }
        let mut edits = Vec::with_capacity(selection.len());
        for r in selection {
            let mut items: Vec<String> = match self.game.doc.prop(r, "Tags") {
                Some(Variant::Tags(existing)) => existing.iter().map(str::to_string).collect(),
                _ => Vec::new(),
            };
            if add {
                if !items.iter().any(|existing| existing == tag) {
                    items.push(tag.to_string());
                }
            } else {
                items.retain(|existing| existing != tag);
            }
            let mut updated = Tags::default();
            for item in &items {
                updated.push(item.as_str());
            }
            edits.push((r, ustr("Tags"), Variant::Tags(updated)));
        }
        let action = if add {
            format!("Add Tag {tag}")
        } else {
            format!("Remove Tag {tag}")
        };
        self.game.doc.set_props(&action, edits, None);
    }

    // -------------------------------------------------------------------------
    // 11. Task Scheduler
    // -------------------------------------------------------------------------

    pub fn task_scheduler_panel_ui(&mut self, ui: &mut egui::Ui) {
        let metrics = &self.perf_overlay.metrics;
        let has_samples = metrics.sample_count() > 0;
        let fps = if has_samples {
            metrics.smoothed_fps()
        } else {
            self.fps
        };
        let frame_ms = if has_samples {
            metrics.avg_frame_ms()
        } else if self.fps > 0.0 {
            1000.0 / self.fps
        } else {
            0.0
        };
        let low1 = metrics.one_percent_low_fps();
        let cpu_ms = if has_samples {
            metrics.avg_cpu_ms()
        } else {
            self.last_work_ms
        };
        let gpu_ms = metrics.avg_gpu_ms();
        let rss_mb = metrics.rss_mb();

        let mut total_instances = 0usize;
        let mut part_count = 0usize;
        let mut script_count = 0usize;
        let mut active_scripts = 0usize;

        for inst in self.game.doc.dom.descendants() {
            total_instances += 1;
            let cls = inst.class.as_str();
            if rostudio_core::doc::is_a(cls, "BasePart") {
                part_count += 1;
            }
            if is_script_class(cls) {
                script_count += 1;
                if cls != "ModuleScript" && !is_script_disabled(inst) {
                    active_scripts += 1;
                }
            }
        }

        let sim_state = match &self.game.play {
            None => "Edit (Simulation Idle)".to_string(),
            Some(play) => format!("{:?} — Viewing {:?}", play.mode, play.showing),
        };

        egui::ScrollArea::vertical()
            .id_salt("task_scheduler_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("task_scheduler_grid")
                    .num_columns(2)
                    .spacing([16.0, 6.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(RichText::new("Simulation State").strong());
                        ui.label(&sim_state);
                        ui.end_row();

                        ui.label(RichText::new("Frame Rate (FPS)").strong());
                        let fps_text = match low1 {
                            Some(v) => format!("{fps:.1} fps  (1% low: {v:.1} fps)"),
                            None => format!("{fps:.1} fps"),
                        };
                        ui.label(fps_text);
                        ui.end_row();

                        ui.label(RichText::new("Frame Time").strong());
                        ui.label(format!("{frame_ms:.2} ms"));
                        ui.end_row();

                        ui.label(RichText::new("CPU Work Time").strong());
                        ui.label(format!("{cpu_ms:.2} ms"));
                        ui.end_row();

                        ui.label(RichText::new("GPU Scene Time").strong());
                        ui.label(crate::perf_overlay::format_gpu_ms(gpu_ms));
                        ui.end_row();

                        ui.label(RichText::new("Render Target").strong());
                        ui.label(crate::perf_overlay::format_render_scale(
                            metrics.render_scale(),
                            metrics.render_target_px(),
                        ));
                        ui.end_row();

                        if !metrics.backend().is_empty() {
                            ui.label(RichText::new("Graphics Adapter").strong());
                            ui.label(format!("{} — {}", metrics.backend(), metrics.adapter_name()));
                            ui.end_row();
                        }

                        ui.label(RichText::new("Process Memory (RSS)").strong());
                        ui.label(match rss_mb {
                            Some(mb) => format!("{mb:.1} MB"),
                            None => "N/A".to_string(),
                        });
                        ui.end_row();

                        ui.label(RichText::new("DataModel Instances").strong());
                        ui.label(format!("{total_instances} total · {part_count} BaseParts"));
                        ui.end_row();

                        ui.label(RichText::new("Scripts").strong());
                        ui.label(format!(
                            "{script_count} total · {active_scripts} enabled ({} open tabs)",
                            self.scripts.bufs.len()
                        ));
                        ui.end_row();

                        ui.label(RichText::new("Undo Stack").strong());
                        ui.label(format!(
                            "{} steps · rev {}",
                            self.game.doc.undo_len(),
                            self.game.doc.revision
                        ));
                        ui.end_row();

                        ui.label(RichText::new("Pending Tool Evals").strong());
                        ui.label(format!("{}", self.ui.tools.pending_evals.len()));
                        ui.end_row();
                    });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Open Script Activity").clicked() {
                        *self.ui.tools.open_mut(ToolPanel::ScriptActivity) = true;
                        self.ui.tools.focus_next = Some(ToolPanel::ScriptActivity);
                    }
                    if ui.button("Open MicroProfiler").clicked() {
                        self.ui
                            .panel_requests
                            .push((crate::app::Tab::Profiler, Some(true)));
                    }
                });
            });
    }

    // -------------------------------------------------------------------------
    // 12. Collision Groups Editor
    // -------------------------------------------------------------------------

    fn sync_collision_groups_from_doc(&mut self) {
        if self.ui.tools.cg_doc_id == self.game.doc.id
            && self.ui.tools.cg_last_rev == self.game.doc.revision
        {
            return;
        }
        self.ui.tools.cg_groups = CollisionGroups::load_from_doc(&self.game.doc);
        self.ui.tools.cg_doc_id = self.game.doc.id;
        self.ui.tools.cg_last_rev = self.game.doc.revision;
        if !self.ui.tools.cg_groups.is_registered(&self.ui.tools.cg_selected) {
            self.ui.tools.cg_selected = DEFAULT_COLLISION_GROUP.to_string();
        }
        if let Some((orig, _)) = &self.ui.tools.cg_renaming {
            if !self.ui.tools.cg_groups.is_registered(orig) {
                self.ui.tools.cg_renaming = None;
            }
        }
    }

    fn save_collision_groups_to_doc(&mut self, label: &str, remap: Option<(&str, &str)>) {
        let encoded = serialize_collision_groups(&self.ui.tools.cg_groups);
        let root = self.game.doc.dom.root_ref();
        let service_ref = match self.game.doc.find_child(root, "PhysicsService") {
            Some(r) => r,
            None => self.game.doc.insert(
                root,
                InstanceBuilder::new("PhysicsService").with_name("PhysicsService"),
            ),
        };

        let mut edits = vec![(service_ref, ustr("CollisionGroups"), Variant::String(encoded))];
        if let Some((old_name, new_name)) = remap {
            for inst in self.game.doc.dom.descendants() {
                if !rostudio_core::doc::is_a(inst.class.as_str(), "BasePart") {
                    continue;
                }
                if matches!(
                    inst.properties.get(&ustr("CollisionGroup")),
                    Some(Variant::String(cur)) if cur == old_name
                ) {
                    edits.push((
                        inst.referent(),
                        ustr("CollisionGroup"),
                        Variant::String(new_name.to_string()),
                    ));
                }
            }
        }
        self.game.doc.set_props(label, edits, None);
        self.ui.tools.cg_doc_id = self.game.doc.id;
        self.ui.tools.cg_last_rev = self.game.doc.revision;
    }

    pub fn collision_groups_panel_ui(&mut self, ui: &mut egui::Ui) {
        self.sync_collision_groups_from_doc();
        let p = theme();
        let playing = self.game.is_playing();
        let selected_parts = self.selected_parts();

        ui.horizontal(|ui| {
            let resp = ui.add_enabled(
                !playing,
                egui::TextEdit::singleline(&mut self.ui.tools.cg_new_name)
                    .hint_text("New collision group…")
                    .desired_width((ui.available_width() - 140.0).max(120.0)),
            );
            let add_now = ui
                .add_enabled(!playing, egui::Button::new("Add Group"))
                .clicked()
                || (!playing && resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if add_now {
                let name = self.ui.tools.cg_new_name.trim().to_string();
                if name.contains('^') || name.contains('\\') {
                    self.ui.tools.cg_status =
                        Some((false, "Group name cannot contain '^' or '\\'.".into()));
                } else {
                    match self.ui.tools.cg_groups.register(&name) {
                        Ok(()) => {
                            self.ui.tools.cg_new_name.clear();
                            self.ui.tools.cg_selected = name.clone();
                            self.save_collision_groups_to_doc(
                                &format!("Add Collision Group {name}"),
                                None,
                            );
                            self.ui.tools.cg_status =
                                Some((true, format!("Added collision group '{name}'.")));
                        }
                        Err(err) => {
                            self.ui.tools.cg_status = Some((false, err));
                        }
                    }
                }
            }
            ui.label(
                RichText::new(format!(
                    "{}/{}",
                    self.ui.tools.cg_groups.names().len(),
                    MAX_GROUPS
                ))
                .small()
                .color(p.text_muted),
            );
        });

        if playing {
            ui.label(
                RichText::new("Stop Play to edit collision groups on the Edit DataModel.")
                    .small()
                    .color(p.warning),
            );
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Active Group:").small().color(p.text_muted));
            ui.label(RichText::new(&self.ui.tools.cg_selected).small().strong());
            ui.separator();
            let assign_btn = format!("Assign Selected Parts ({})", selected_parts.len());
            if ui
                .add_enabled(!playing && !selected_parts.is_empty(), egui::Button::new(assign_btn))
                .clicked()
            {
                let group = self.ui.tools.cg_selected.clone();
                let edits: Vec<_> = selected_parts
                    .iter()
                    .map(|&r| (r, ustr("CollisionGroup"), Variant::String(group.clone())))
                    .collect();
                let count = edits.len();
                self.game
                    .doc
                    .set_props(&format!("Assign CollisionGroup {group}"), edits, None);
                self.ui.tools.cg_last_rev = self.game.doc.revision;
                self.ui.tools.cg_status =
                    Some((true, format!("Assigned {count} part(s) to '{group}'.")));
            }
            if ui.small_button("Select Parts").clicked() {
                let target = self.ui.tools.cg_selected.clone();
                let matched: Vec<Ref> = self
                    .game
                    .doc
                    .dom
                    .descendants()
                    .filter(|inst| {
                        if !rostudio_core::doc::is_a(inst.class.as_str(), "BasePart") {
                            return false;
                        }
                        let current = match inst.properties.get(&ustr("CollisionGroup")) {
                            Some(Variant::String(s)) if !s.is_empty() => s.as_str(),
                            _ => DEFAULT_COLLISION_GROUP,
                        };
                        current == target
                    })
                    .map(|inst| inst.referent())
                    .collect();
                let count = matched.len();
                self.select(matched);
                self.ui.tools.cg_status =
                    Some((true, format!("Selected {count} part(s) in '{target}'.")));
            }
        });

        ui.separator();

        let names: Vec<String> = self.ui.tools.cg_groups.names().to_vec();
        let mut toggle_pair: Option<(String, String, bool)> = None;
        let mut delete_group: Option<String> = None;
        let mut commit_rename: Option<(String, String)> = None;
        let mut start_rename: Option<String> = None;
        let mut cancel_rename = false;

        egui::ScrollArea::both()
            .id_salt("collision_groups_matrix_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("collision_groups_matrix_grid")
                    .striped(true)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Group").strong().small());
                        for col_name in &names {
                            let label = if col_name.chars().count() > 10 {
                                format!("{}…", col_name.chars().take(9).collect::<String>())
                            } else {
                                col_name.clone()
                            };
                            ui.label(RichText::new(label).strong().small())
                                .on_hover_text(col_name);
                        }
                        ui.end_row();

                        for row_name in &names {
                            let is_default = row_name == DEFAULT_COLLISION_GROUP;
                            let is_renaming = self
                                .ui
                                .tools
                                .cg_renaming
                                .as_ref()
                                .is_some_and(|(orig, _)| orig == row_name);

                            ui.horizontal(|ui| {
                                if is_renaming {
                                    if let Some((_, draft)) = self.ui.tools.cg_renaming.as_mut() {
                                        let edit = ui.add(
                                            egui::TextEdit::singleline(draft).desired_width(100.0),
                                        );
                                        let enter = edit.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        let esc = edit.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Escape));
                                        if enter || ui.small_button("✓").clicked() {
                                            commit_rename =
                                                Some((row_name.clone(), draft.trim().to_string()));
                                        }
                                        if esc || ui.small_button("✕").clicked() {
                                            cancel_rename = true;
                                        }
                                    }
                                } else {
                                    let selected = self.ui.tools.cg_selected == *row_name;
                                    if ui.selectable_label(selected, row_name).clicked() {
                                        self.ui.tools.cg_selected = row_name.clone();
                                    }
                                    if !is_default && !playing {
                                        if ui
                                            .small_button("✎")
                                            .on_hover_text("Rename group")
                                            .clicked()
                                        {
                                            start_rename = Some(row_name.clone());
                                        }
                                        if ui
                                            .small_button("✕")
                                            .on_hover_text("Delete group")
                                            .clicked()
                                        {
                                            delete_group = Some(row_name.clone());
                                        }
                                    }
                                }
                            });

                            for col_name in &names {
                                let mut collidable =
                                    self.ui.tools.cg_groups.collidable(row_name, col_name);
                                let resp = ui
                                    .add_enabled(!playing, egui::Checkbox::without_text(&mut collidable))
                                    .on_hover_text(format!("{row_name} ↔ {col_name}"));
                                if resp.changed() {
                                    toggle_pair =
                                        Some((row_name.clone(), col_name.clone(), collidable));
                                }
                            }
                            ui.end_row();
                        }
                    });
            });

        if cancel_rename {
            self.ui.tools.cg_renaming = None;
        }
        if let Some(name) = start_rename {
            self.ui.tools.cg_renaming = Some((name.clone(), name));
        }
        if let Some((from, to)) = commit_rename {
            self.ui.tools.cg_renaming = None;
            if from != to {
                if to.contains('^') || to.contains('\\') {
                    self.ui.tools.cg_status =
                        Some((false, "Group name cannot contain '^' or '\\'.".into()));
                } else if let Err(err) = collision_groups::check_name(&to) {
                    self.ui.tools.cg_status = Some((false, err));
                } else if self.ui.tools.cg_groups.is_registered(&to) {
                    self.ui.tools.cg_status =
                        Some((false, format!("Collision group '{to}' already exists.")));
                } else {
                    self.ui.tools.cg_groups.rename(&from, &to);
                    if self.ui.tools.cg_selected == from {
                        self.ui.tools.cg_selected = to.clone();
                    }
                    self.save_collision_groups_to_doc(
                        &format!("Rename Collision Group {from} to {to}"),
                        Some((&from, &to)),
                    );
                    self.ui.tools.cg_status =
                        Some((true, format!("Renamed '{from}' to '{to}'.")));
                }
            }
        }
        if let Some(name) = delete_group {
            self.ui.tools.cg_groups.unregister(&name);
            if self.ui.tools.cg_selected == name {
                self.ui.tools.cg_selected = DEFAULT_COLLISION_GROUP.to_string();
            }
            if self
                .ui
                .tools
                .cg_renaming
                .as_ref()
                .is_some_and(|(orig, _)| orig == &name)
            {
                self.ui.tools.cg_renaming = None;
            }
            self.save_collision_groups_to_doc(
                &format!("Delete Collision Group {name}"),
                Some((&name, DEFAULT_COLLISION_GROUP)),
            );
            self.ui.tools.cg_status = Some((true, format!("Deleted collision group '{name}'.")));
        }
        if let Some((a, b, enabled)) = toggle_pair {
            self.ui.tools.cg_groups.set_collidable(&a, &b, enabled);
            self.save_collision_groups_to_doc(&format!("Toggle Collision {a} / {b}"), None);
        }

        if self.ui.tools.cg_status.is_some() {
            ui.add_space(4.0);
            draw_status_line(ui, self.ui.tools.cg_status.as_ref());
        }
    }

    // -------------------------------------------------------------------------
    // 13. Alignment Tool
    // -------------------------------------------------------------------------

    pub fn align_tool_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let playing = self.game.is_playing();
        let top = self.game.doc.top_level(&self.game.doc.selection);
        let is_alignable = |r: Ref| {
            self.game
                .doc
                .class_of(r)
                .is_some_and(|c| rostudio_core::doc::is_a(&c, "BasePart") || c == "Model")
        };
        let alignable_count = top.iter().copied().filter(|&r| is_alignable(r)).count();
        let active_name = top
            .iter()
            .rev()
            .copied()
            .find(|&r| is_alignable(r))
            .and_then(|r| self.game.doc.dom.get_by_ref(r).map(|i| i.name.clone()));

        egui::ScrollArea::vertical()
            .id_salt("align_tool_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("Mode").strong().small());
                ui.horizontal(|ui| {
                    for (mode, label) in [
                        (AlignMode::Min, "Min"),
                        (AlignMode::Center, "Center"),
                        (AlignMode::Max, "Max"),
                    ] {
                        if ui
                            .selectable_label(self.ui.tools.align_mode == mode, label)
                            .clicked()
                        {
                            self.ui.tools.align_mode = mode;
                        }
                    }
                });

                ui.add_space(6.0);
                ui.label(RichText::new("Align Axes").strong().small());
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.ui.tools.align_axis_x, "X");
                    ui.checkbox(&mut self.ui.tools.align_axis_y, "Y");
                    ui.checkbox(&mut self.ui.tools.align_axis_z, "Z");
                });

                ui.add_space(6.0);
                ui.label(RichText::new("Relative To").strong().small());
                ui.radio_value(
                    &mut self.ui.tools.align_relative_to,
                    AlignRelativeTo::SelectionBoundingBox,
                    "Selection Bounding Box",
                );
                let active_label = match &active_name {
                    Some(name) => format!("Active Object ({name})"),
                    None => "Active Object".to_string(),
                };
                ui.radio_value(
                    &mut self.ui.tools.align_relative_to,
                    AlignRelativeTo::ActiveObject,
                    active_label,
                );

                ui.add_space(8.0);
                ui.separator();

                let any_axis = self.ui.tools.align_axis_x
                    || self.ui.tools.align_axis_y
                    || self.ui.tools.align_axis_z;
                let can_align = !playing && alignable_count >= 2 && any_axis;

                if playing {
                    ui.label(
                        RichText::new("Stop Play to align objects.")
                            .small()
                            .color(p.warning),
                    );
                } else if alignable_count < 2 {
                    ui.label(
                        RichText::new("Select 2 or more Parts or Models to align.")
                            .small()
                            .color(p.text_muted),
                    );
                } else if !any_axis {
                    ui.label(
                        RichText::new("Enable at least one axis (X, Y, or Z).")
                            .small()
                            .color(p.text_muted),
                    );
                } else {
                    ui.label(
                        RichText::new(format!("{alignable_count} alignable objects selected"))
                            .small()
                            .color(p.text_muted),
                    );
                }

                ui.add_space(4.0);
                if ui
                    .add_enabled(
                        can_align,
                        egui::Button::new("Align").min_size(Vec2::new(ui.available_width(), 26.0)),
                    )
                    .clicked()
                {
                    self.execute_align_selection();
                }

                if let Some(msg) = &self.ui.tools.align_status {
                    ui.add_space(4.0);
                    ui.label(RichText::new(msg).small().color(p.text_muted));
                }
            });
    }

    fn execute_align_selection(&mut self) {
        struct AlignTarget {
            min: glam::Vec3,
            max: glam::Vec3,
            parts: Vec<Ref>,
            models: Vec<Ref>,
        }

        let top = self.game.doc.top_level(&self.game.doc.selection);
        let mut targets: Vec<AlignTarget> = Vec::new();

        for r in top {
            let Some(cls) = self.game.doc.class_of(r) else {
                continue;
            };
            if rostudio_core::doc::is_a(&cls, "BasePart") {
                if let Some((min, max)) = part_world_aabb(&self.game.doc, r) {
                    targets.push(AlignTarget {
                        min,
                        max,
                        parts: vec![r],
                        models: Vec::new(),
                    });
                }
            } else if cls == "Model" {
                let mut lo = glam::Vec3::splat(f32::INFINITY);
                let mut hi = glam::Vec3::splat(f32::NEG_INFINITY);
                let mut parts = Vec::new();
                let mut models = Vec::new();

                let has_primary = |doc: &rostudio_core::doc::Document, m: Ref| {
                    matches!(
                        doc.prop(m, "PrimaryPart"),
                        Some(Variant::Ref(pp)) if doc.dom.get_by_ref(pp).is_some()
                    )
                };

                if !has_primary(&self.game.doc, r) {
                    models.push(r);
                }
                for inst in self.game.doc.dom.descendants_of(r) {
                    let dr = inst.referent();
                    if rostudio_core::doc::is_a(inst.class.as_str(), "BasePart") {
                        if let Some((pmin, pmax)) = part_world_aabb(&self.game.doc, dr) {
                            lo = lo.min(pmin);
                            hi = hi.max(pmax);
                            parts.push(dr);
                        }
                    } else if inst.class.as_str() == "Model"
                        && dr != r
                        && !has_primary(&self.game.doc, dr)
                    {
                        models.push(dr);
                    }
                }
                if !parts.is_empty() && lo.is_finite() && hi.is_finite() {
                    targets.push(AlignTarget {
                        min: lo,
                        max: hi,
                        parts,
                        models,
                    });
                }
            }
        }

        if targets.len() < 2 {
            self.ui.tools.align_status =
                Some("Select at least 2 Parts or Models with geometry.".into());
            return;
        }

        let (anchor_min, anchor_max) = match self.ui.tools.align_relative_to {
            AlignRelativeTo::SelectionBoundingBox => {
                let mut lo = glam::Vec3::splat(f32::INFINITY);
                let mut hi = glam::Vec3::splat(f32::NEG_INFINITY);
                for item in &targets {
                    lo = lo.min(item.min);
                    hi = hi.max(item.max);
                }
                (lo, hi)
            }
            AlignRelativeTo::ActiveObject => {
                let active = targets.last().expect("at least 2 targets");
                (active.min, active.max)
            }
        };

        let axes = [
            self.ui.tools.align_axis_x,
            self.ui.tools.align_axis_y,
            self.ui.tools.align_axis_z,
        ];
        let mode = self.ui.tools.align_mode;
        let mut edits = Vec::new();
        let mut moved_count = 0usize;

        for item in &targets {
            let mut delta = glam::Vec3::ZERO;
            for axis in 0..3 {
                if !axes[axis] {
                    continue;
                }
                delta[axis] = match mode {
                    AlignMode::Min => anchor_min[axis] - item.min[axis],
                    AlignMode::Center => {
                        (anchor_min[axis] + anchor_max[axis]) * 0.5
                            - (item.min[axis] + item.max[axis]) * 0.5
                    }
                    AlignMode::Max => anchor_max[axis] - item.max[axis],
                };
            }
            if delta.length_squared() <= 1e-8 {
                continue;
            }
            moved_count += 1;

            for &pr in &item.parts {
                if let Some(Variant::CFrame(cf)) = self.game.doc.prop(pr, "CFrame") {
                    let mut xf = Xform::from_cframe(&cf);
                    xf.pos += delta;
                    edits.push((pr, ustr("CFrame"), Variant::CFrame(xf.to_cframe())));
                }
            }
            for &mr in &item.models {
                if let Some(Variant::OptionalCFrame(Some(cf))) =
                    self.game.doc.prop(mr, "WorldPivotData")
                {
                    let mut xf = Xform::from_cframe(&cf);
                    xf.pos += delta;
                    edits.push((
                        mr,
                        ustr("WorldPivotData"),
                        Variant::OptionalCFrame(Some(xf.to_cframe())),
                    ));
                }
            }
        }

        if edits.is_empty() {
            self.ui.tools.align_status = Some("Selection is already aligned.".into());
        } else {
            self.game.doc.set_props("Align Objects", edits, None);
            self.ui.tools.align_status = Some(format!("Aligned {moved_count} object(s)."));
        }
    }

    // -------------------------------------------------------------------------
    // 14. Style Editor
    // -------------------------------------------------------------------------

    pub fn style_editor_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Design Sheets & Rules").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("+ StyleSheet").clicked() {
                    let parent = self.service("ReplicatedStorage");
                    let created = self.game.doc.insert(
                        parent,
                        InstanceBuilder::new("StyleSheet").with_name("StyleSheet"),
                    );
                    self.select(vec![created]);
                }
            });
        });
        ui.separator();

        let mut sheets: Vec<(Ref, String)> = Vec::new();
        let mut stack = vec![self.game.doc.dom.root_ref()];
        while let Some(r) = stack.pop() {
            if let Some(inst) = self.game.doc.dom.get_by_ref(r) {
                if inst.class == "StyleSheet" {
                    sheets.push((r, inst.name.clone()));
                }
                stack.extend_from_slice(inst.children());
            }
        }

        if sheets.is_empty() {
            ui.label(
                RichText::new(
                    "No StyleSheets in this place yet. Click + StyleSheet to create one in ReplicatedStorage.",
                )
                .color(p.text_muted),
            );
            return;
        }

        let gui_target = self.gui_target();
        if let Some(target) = gui_target {
            let target_name = self
                .game
                .doc
                .dom
                .get_by_ref(target)
                .map(|i| i.name.clone())
                .unwrap_or_default();
            ui.label(
                RichText::new(format!("Target GUI: {target_name}"))
                    .small()
                    .color(p.text_muted),
            );
        }

        egui::ScrollArea::vertical()
            .id_salt("style_editor_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (sheet_ref, sheet_name) in sheets {
                    egui::CollapsingHeader::new(RichText::new(&sheet_name).strong())
                        .id_salt(("style_sheet_hdr", sheet_ref))
                        .default_open(true)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if ui.small_button("Select").clicked() {
                                    self.select(vec![sheet_ref]);
                                }
                                if ui.small_button("+ Rule").clicked() {
                                    let selector = if self.ui.tools.style_new_selector.trim().is_empty() {
                                        "TextButton".to_string()
                                    } else {
                                        self.ui.tools.style_new_selector.trim().to_string()
                                    };
                                    let created = self.game.doc.insert(
                                        sheet_ref,
                                        InstanceBuilder::new("StyleRule")
                                            .with_name(&selector)
                                            .with_property("Selector", Variant::String(selector)),
                                    );
                                    self.select(vec![created]);
                                }
                                if ui.small_button("+ Query").clicked() {
                                    let created = self.game.doc.insert(
                                        sheet_ref,
                                        InstanceBuilder::new("StyleQuery").with_name("StyleQuery"),
                                    );
                                    self.select(vec![created]);
                                }
                                if let Some(target) = gui_target {
                                    if ui.small_button("Link to GUI").clicked() {
                                        let created = self.game.doc.insert(
                                            target,
                                            InstanceBuilder::new("StyleLink")
                                                .with_name("StyleLink")
                                                .with_property(
                                                    "StyleSheet",
                                                    Variant::Ref(sheet_ref),
                                                ),
                                        );
                                        self.select(vec![created]);
                                    }
                                }
                            });

                            ui.horizontal(|ui| {
                                ui.label("Selector:");
                                ui.add(
                                    egui::TextEdit::singleline(
                                        &mut self.ui.tools.style_new_selector,
                                    )
                                    .hint_text("e.g. TextButton, .Primary, #Title, :hover")
                                    .desired_width(180.0),
                                );
                            });

                            let children: Vec<Ref> = self
                                .game
                                .doc
                                .dom
                                .get_by_ref(sheet_ref)
                                .map(|i| i.children().to_vec())
                                .unwrap_or_default();
                            for child_ref in children {
                                let Some(inst) = self.game.doc.dom.get_by_ref(child_ref) else {
                                    continue;
                                };
                                let cls = inst.class.as_str();
                                if !matches!(cls, "StyleRule" | "StyleQuery" | "StyleDerive") {
                                    continue;
                                }
                                let caption = match cls {
                                    "StyleRule" => match inst.properties.get(&ustr("Selector")) {
                                        Some(Variant::String(s)) if !s.is_empty() => {
                                            format!("Rule: {s}")
                                        }
                                        _ => format!("Rule: {}", inst.name),
                                    },
                                    "StyleQuery" => format!("Query: {}", inst.name),
                                    _ => format!("Derive: {}", inst.name),
                                };
                                let selected = self.game.doc.selection.contains(&child_ref);
                                if ui.selectable_label(selected, caption).clicked() {
                                    self.select(vec![child_ref]);
                                }
                            }
                        });
                }
            });
    }

    // -------------------------------------------------------------------------
    // 15. Breakpoints
    // -------------------------------------------------------------------------

    pub fn breakpoints_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let breakpoints = rostudio_engine::debugger::all_breakpoints();
        let snap = rostudio_engine::debugger::pause_snapshot();
        let enabled_count = breakpoints.iter().filter(|bp| bp.enabled).count();

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} breakpoint{} ({enabled_count} enabled)",
                    breakpoints.len(),
                    if breakpoints.len() == 1 { "" } else { "s" },
                ))
                .small()
                .color(p.text_muted),
            );
            if !breakpoints.is_empty() {
                let all_enabled = enabled_count == breakpoints.len();
                let btn = if all_enabled {
                    "Disable All"
                } else {
                    "Enable All"
                };
                if ui.small_button(btn).clicked() {
                    rostudio_engine::debugger::set_all_breakpoints_enabled(!all_enabled);
                }
                if ui.small_button("Clear All").clicked() {
                    rostudio_engine::debugger::clear_all_breakpoints();
                }
            }
        });

        if !breakpoints.is_empty() {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.ui.tools.bp_filter)
                        .hint_text("Filter by script path…")
                        .desired_width((ui.available_width() - 48.0).max(80.0)),
                );
                if !self.ui.tools.bp_filter.is_empty() && ui.small_button("×").clicked() {
                    self.ui.tools.bp_filter.clear();
                }
            });
        }
        ui.separator();

        if breakpoints.is_empty() {
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "No breakpoints set. Click the line-number gutter in any Script Editor to toggle a breakpoint.",
                )
                .small()
                .color(p.text_dim),
            );
            return;
        }

        let filter = self.ui.tools.bp_filter.trim().to_ascii_lowercase();
        let mut jump: Option<(String, usize)> = None;

        egui::ScrollArea::vertical()
            .id_salt("debugger_breakpoints_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut visible = 0usize;
                for bp in &breakpoints {
                    if !filter.is_empty() && !bp.source.to_ascii_lowercase().contains(&filter) {
                        continue;
                    }
                    visible += 1;
                    let paused_here = snap.as_ref().is_some_and(|s| {
                        s.line == bp.line
                            && rostudio_engine::debugger::source_matches(&s.source, &bp.source)
                    });

                    let fill = if paused_here {
                        p.accent_soft
                    } else {
                        Color32::TRANSPARENT
                    };
                    egui::Frame::new()
                        .fill(fill)
                        .corner_radius(3.0)
                        .inner_margin(egui::Margin::symmetric(4, 2))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let mut enabled = bp.enabled;
                                if ui.checkbox(&mut enabled, "").changed() {
                                    rostudio_engine::debugger::set_breakpoint_enabled(
                                        &bp.source,
                                        bp.line,
                                        enabled,
                                    );
                                }
                                let (marker, marker_col) = if paused_here {
                                    ("▶", p.warning)
                                } else if bp.enabled {
                                    ("●", p.danger)
                                } else {
                                    ("○", p.text_dim)
                                };
                                ui.label(RichText::new(marker).small().color(marker_col));

                                let loc = format!("{}:{}", bp.source, bp.line);
                                let text_col = if bp.enabled { p.text } else { p.text_dim };
                                let label_w = (ui.available_width() - 28.0).max(60.0);
                                let clicked = ui
                                    .add_sized(
                                        [label_w, 20.0],
                                        egui::Button::selectable(
                                            paused_here,
                                            RichText::new(&loc).monospace().small().color(text_col),
                                        ),
                                    )
                                    .on_hover_text(format!("Jump to {loc}"))
                                    .clicked();
                                if clicked {
                                    jump = Some((bp.source.clone(), bp.line));
                                }

                                if ui
                                    .small_button("×")
                                    .on_hover_text("Remove breakpoint")
                                    .clicked()
                                {
                                    rostudio_engine::debugger::remove_breakpoint(
                                        &bp.source,
                                        bp.line,
                                    );
                                }
                            });
                        });
                }

                if visible == 0 {
                    ui.label(
                        RichText::new("No breakpoints match the current filter.")
                            .small()
                            .color(p.text_dim),
                    );
                }
            });

        if let Some((src, line)) = jump {
            self.open_debugger_source(&src, Some(line));
        }
        if snap.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
    }

    // -------------------------------------------------------------------------
    // 16. Call Stack
    // -------------------------------------------------------------------------

    pub fn call_stack_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let snap = rostudio_engine::debugger::pause_snapshot();
        let playing = self.game.is_playing();
        let paused = snap.is_some();

        ui.horizontal_wrapped(|ui| {
            if paused {
                for (label, action) in [
                    ("▶ Continue", rostudio_engine::debugger::StepAction::Continue),
                    ("⤵ Step Over", rostudio_engine::debugger::StepAction::StepOver),
                    ("↓ Step Into", rostudio_engine::debugger::StepAction::StepInto),
                    ("↑ Step Out", rostudio_engine::debugger::StepAction::StepOut),
                ] {
                    if ui.small_button(label).clicked() {
                        rostudio_engine::debugger::resume(action);
                    }
                }
            } else if playing {
                if ui.small_button("⏸ Pause").clicked() {
                    rostudio_engine::debugger::request_pause_next();
                }
                for label in ["▶ Continue", "⤵ Step Over", "↓ Step Into", "↑ Step Out"] {
                    ui.add_enabled(false, egui::Button::new(label).small());
                }
            } else {
                ui.label(
                    RichText::new("Stopped — start Play to debug scripts.")
                        .small()
                        .color(p.text_dim),
                );
            }
        });
        ui.separator();

        let Some(snap) = snap else {
            ui.add_space(6.0);
            let msg = if playing {
                "Running… Hit a breakpoint or click Pause to inspect the call stack."
            } else {
                "Call stack is empty while stopped."
            };
            ui.label(RichText::new(msg).small().color(p.text_dim));
            return;
        };

        ui.label(
            RichText::new(format!("⏸ Paused at {}:{}", snap.source, snap.line))
                .strong()
                .small()
                .color(p.warning),
        );
        ui.add_space(4.0);

        let mut jump: Option<(String, usize)> = None;
        egui::ScrollArea::vertical()
            .id_salt("debugger_call_stack_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if snap.stack.is_empty() {
                    ui.label(
                        RichText::new("No stack frames captured.")
                            .small()
                            .color(p.text_dim),
                    );
                    return;
                }
                const ROW_H: f32 = 22.0;
                for frame in &snap.stack {
                    let is_top = frame.level == 0;
                    let bg_slot = ui.painter().add(egui::Shape::Noop);
                    let loc = format!("{}:{}", frame.source, frame.line);
                    let resp = ui
                        .allocate_ui_with_layout(
                            Vec2::new(ui.available_width().max(1.0), ROW_H),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                ui.label(
                                    RichText::new(format!("#{}", frame.level))
                                        .monospace()
                                        .small()
                                        .color(if is_top { p.warning } else { p.text_dim }),
                                );
                                ui.label(RichText::new(&frame.name).strong().small().color(p.text));
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&loc)
                                            .monospace()
                                            .small()
                                            .color(p.text_muted),
                                    )
                                    .truncate(),
                                );
                            },
                        )
                        .response
                        .interact(Sense::click())
                        .on_hover_text(format!("{} — jump to {loc}", frame.name));

                    if is_top {
                        ui.painter()
                            .set(bg_slot, egui::Shape::rect_filled(resp.rect, 2.0, p.accent_soft));
                    } else if resp.hovered() {
                        ui.painter()
                            .set(bg_slot, egui::Shape::rect_filled(resp.rect, 2.0, p.hover));
                    }
                    if resp.clicked() {
                        jump = Some((frame.source.clone(), frame.line));
                    }
                }
            });

        if let Some((src, line)) = jump {
            self.open_debugger_source(&src, Some(line));
        }
        ui.ctx().request_repaint_after(Duration::from_millis(60));
    }

    // -------------------------------------------------------------------------
    // 17. Watch & Locals
    // -------------------------------------------------------------------------

    pub fn watch_panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme();
        let snap = rostudio_engine::debugger::pause_snapshot();

        let mut add_watch = false;
        let has_watches = !self.ui.tools.watch_expressions.is_empty();
        ui.horizontal(|ui| {
            let clear_w = if has_watches { 54.0 } else { 0.0 };
            let input_w = (ui.available_width() - 62.0 - clear_w).max(90.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.ui.tools.watch_new_expr)
                    .hint_text("Watch variable name…")
                    .desired_width(input_w),
            );
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                add_watch = true;
            }
            if ui.small_button("+ Watch").clicked() {
                add_watch = true;
            }
            if has_watches && ui.small_button("Clear").clicked() {
                self.ui.tools.watch_expressions.clear();
            }
        });

        if add_watch {
            let expr = self.ui.tools.watch_new_expr.trim().to_string();
            if !expr.is_empty() && !self.ui.tools.watch_expressions.iter().any(|e| e == &expr) {
                self.ui.tools.watch_expressions.push(expr);
            }
            self.ui.tools.watch_new_expr.clear();
        }
        ui.separator();

        let mut remove_idx: Option<usize> = None;
        let mut add_from_local: Option<String> = None;

        egui::ScrollArea::vertical()
            .id_salt("debugger_watch_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "Watch Expressions ({})",
                        self.ui.tools.watch_expressions.len()
                    ))
                    .strong()
                    .small()
                    .color(p.text_muted),
                );
                ui.add_space(2.0);

                if self.ui.tools.watch_expressions.is_empty() {
                    ui.label(
                        RichText::new(
                            "No watch expressions. Add a local variable name above or click + on any local below.",
                        )
                        .small()
                        .color(p.text_dim),
                    );
                } else {
                    for (idx, expr) in self.ui.tools.watch_expressions.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(expr).monospace().strong().small().color(p.text));
                            ui.label(RichText::new("=").small().color(p.text_dim));

                            match &snap {
                                Some(s) => {
                                    let (val, ty, found) = resolve_watch_value(expr, s);
                                    let col = if found {
                                        debug_value_color(&ty, &p)
                                    } else {
                                        p.text_dim
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&val).monospace().small().color(col),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&val);
                                    if !ty.is_empty() {
                                        ui.label(
                                            RichText::new(format!("({ty})"))
                                                .small()
                                                .color(p.text_dim),
                                        );
                                    }
                                }
                                None => {
                                    ui.label(
                                        RichText::new("<pause to inspect>")
                                            .monospace()
                                            .small()
                                            .color(p.text_dim),
                                    );
                                }
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("×").on_hover_text("Remove watch").clicked() {
                                    remove_idx = Some(idx);
                                }
                            });
                        });
                    }
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);

                let local_count = snap.as_ref().map_or(0, |s| s.locals.len());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Locals ({local_count})"))
                            .strong()
                            .small()
                            .color(p.text_muted),
                    );
                    if let Some(ref s) = snap {
                        ui.label(
                            RichText::new(format!("at {}:{}", s.source, s.line))
                                .monospace()
                                .small()
                                .color(p.text_dim),
                        );
                    }
                });
                ui.add_space(2.0);

                match &snap {
                    Some(s) if s.locals.is_empty() => {
                        ui.label(
                            RichText::new("No local variables in the current stack frame.")
                                .small()
                                .color(p.text_dim),
                        );
                    }
                    Some(s) => {
                        for local in &s.locals {
                            let watched = self
                                .ui
                                .tools
                                .watch_expressions
                                .iter()
                                .any(|e| e == &local.name);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&local.name)
                                        .monospace()
                                        .strong()
                                        .small()
                                        .color(p.text),
                                );
                                ui.label(RichText::new("=").small().color(p.text_dim));
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&local.value)
                                            .monospace()
                                            .small()
                                            .color(debug_value_color(&local.ty, &p)),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&local.value);
                                ui.label(
                                    RichText::new(format!("({})", local.ty))
                                        .small()
                                        .color(p.text_dim),
                                );

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add_enabled(!watched, egui::Button::new("+").small())
                                            .on_hover_text("Add to Watch")
                                            .clicked()
                                        {
                                            add_from_local = Some(local.name.clone());
                                        }
                                    },
                                );
                            });
                        }
                    }
                    None => {
                        ui.label(
                            RichText::new(
                                "Pause execution at a breakpoint to inspect local variables.",
                            )
                            .small()
                            .color(p.text_dim),
                        );
                    }
                }
            });

        if let Some(idx) = remove_idx {
            if idx < self.ui.tools.watch_expressions.len() {
                self.ui.tools.watch_expressions.remove(idx);
            }
        }
        if let Some(name) = add_from_local {
            if !self.ui.tools.watch_expressions.iter().any(|e| e == &name) {
                self.ui.tools.watch_expressions.push(name);
            }
        }
        if snap.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
    }
}

// -----------------------------------------------------------------------------
// Pure Domain Helpers
// -----------------------------------------------------------------------------

fn serialize_collision_groups(groups: &CollisionGroups) -> String {
    let names = groups.names();
    let mut encoded = String::new();
    for (i, name) in names.iter().enumerate() {
        let mut mask: u32 = u32::MAX;
        for (j, other) in names.iter().enumerate() {
            if !groups.collidable(name, other) {
                mask &= !(1u32 << j);
            }
        }
        if !encoded.is_empty() {
            encoded.push('\\');
        }
        encoded.push_str(&format!("{name}^{i}^{}", mask as i32));
    }
    encoded
}

fn part_world_aabb(
    doc: &rostudio_core::doc::Document,
    r: Ref,
) -> Option<(glam::Vec3, glam::Vec3)> {
    let Variant::CFrame(cf) = doc.prop(r, "CFrame")? else {
        return None;
    };
    let xf = Xform::from_cframe(&cf);
    let size = match doc.prop(r, "Size") {
        Some(Variant::Vector3(v)) => v3(v),
        _ => glam::Vec3::ONE,
    };
    let hx = (0..3).map(|i| xf.rot.col(i).x.abs() * size[i] * 0.5).sum::<f32>();
    let hy = (0..3).map(|i| xf.rot.col(i).y.abs() * size[i] * 0.5).sum::<f32>();
    let hz = (0..3).map(|i| xf.rot.col(i).z.abs() * size[i] * 0.5).sum::<f32>();
    let half = glam::Vec3::new(hx, hy, hz);
    Some((xf.pos - half, xf.pos + half))
}

fn debug_value_color(ty: &str, p: &ThemePalette) -> Color32 {
    match ty {
        "nil" => p.text_dim,
        "boolean" => p.accent,
        "number" => p.info,
        "string" => p.success,
        "table" | "userdata" | "function" | "thread" => p.warning,
        _ => p.text,
    }
}

fn resolve_watch_value(
    expr: &str,
    snap: &rostudio_engine::debugger::PauseSnapshot,
) -> (String, String, bool) {
    let trimmed = expr.trim();
    if let Some(local) = snap.locals.iter().find(|l| l.name == trimmed) {
        return (local.value.clone(), local.ty.clone(), true);
    }
    let root = trimmed
        .split(['.', '[', ':'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    if !root.is_empty() && root != trimmed {
        if let Some(local) = snap.locals.iter().find(|l| l.name == root) {
            return (
                format!("{} (nested field not captured)", local.value),
                local.ty.clone(),
                true,
            );
        }
    }
    ("<not in scope>".to_string(), String::new(), false)
}
