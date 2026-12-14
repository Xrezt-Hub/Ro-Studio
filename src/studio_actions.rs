//! What each Studio menu and ribbon item does in rostudio, and whether it
//! is available (src/studio_ui.rs lists them). Anything rostudio can't do
//! yet is disabled rather than faked.


use egui::{Rect, RichText, Sense, Vec2};
use rbx_dom_weak::types::{Ref, Variant};

use crate::app::{Editor, PendingAction, Tab, Tool};
use rostudio_render::render::MeshKind;
use crate::studio_ui::{menu_rect_key, menu_shortcuts, RunType, MENUS, M};

/// Studio's File menu is 233 px wide (checks/ui/studio/menu-File.png);
/// the account menu uses this width.
pub const MENU_W: f32 = 228.0;

/// One menu item as Studio draws it: a check column, the label, and the
/// shortcut left-aligned in a column after the menu's longest label.
pub fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool, checked: Option<bool>) -> egui::Response {
    menu_item_at(ui, label, shortcut, enabled, checked, MENU_W - 70.0, MENU_W)
}

pub(crate) fn menu_item_at(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool, checked: Option<bool>, col: f32, w: f32) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), sense);
    let p = ui.painter();
    if enabled && resp.hovered() {
        p.rect_filled(r, 2.0, crate::studio_ui::theme::current().hover);
    }
    let c = if enabled { crate::studio_ui::theme::current().text } else { crate::studio_ui::theme::current().text_dim };
    if checked == Some(true) {
        let cr = Rect::from_center_size(egui::pos2(r.min.x + 11.0, r.center().y), Vec2::splat(14.0));
        rostudio_engine::ti::paint(p, cr, "check", c);
    }
    let font = egui::FontId::proportional(13.0);
    p.text(egui::pos2(r.min.x + 24.0, r.center().y), egui::Align2::LEFT_CENTER, label, font.clone(), c);
    if !shortcut.is_empty() {
        let shortcut = crate::studio_ui::shortcut_label(shortcut);
        p.text(egui::pos2(r.min.x + col, r.center().y), egui::Align2::LEFT_CENTER, shortcut, font, c);
    }
    resp
}

/// A menu's shortcut column and width, from its longest label and shortcut.
fn menu_metrics(ui: &egui::Ui, items: &[M]) -> (f32, f32) {
    let font = egui::FontId::proportional(13.0);
    let width = |t: &str| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), crate::studio_ui::theme::current().text).size().x);
    let (mut label, mut sc) = (0.0f32, 0.0f32);
    for m in items {
        match m {
            M::I(l, k, _) => {
                label = label.max(width(l));
                sc = sc.max(width(&crate::studio_ui::shortcut_label(k)));
            }
            M::Sub(l, _) => label = label.max(width(l) + 16.0),
            M::S => {}
        }
    }
    let col = 24.0 + label + 28.0;
    (col, (col + sc + 16.0).max(150.0))
}

/// A submenu title, indented like the items beside it (their check column).
fn sub_label(label: &str) -> egui::RichText {
    RichText::new(format!("\u{2007}\u{2007}\u{2007}{label}")).size(13.0)
}

impl Editor {
    /// (enabled, checked) of a menu / ribbon action.
    pub fn action_state(&self, a: &str) -> (bool, Option<bool>) {
        let sel = !self.game.doc.selection.is_empty();
        let playing = self.game.play.is_some();
        let edit = !playing;
        let open = |n: &str| Some(self.ui.panels_open.contains(n));
        match a {
            "new" | "open" | "open_roblox" | "open_folder" | "close_place" | "import_model" | "import_animation" | "import_image" | "import_audio" | "import_script" => (edit, None),
            "import_3d" => {
                if self.builtin_tools.plugins_enabled {
                    let (en, ck) = self.builtin_button_state("AssetImporter", Some("Mesh Importer"), Some("Import"));
                    if en {
                        return (edit, ck);
                    }
                }
                (edit, None)
            }
            "save" | "save_as" => (edit, None),
            "save_roblox" | "save_roblox_as" | "publish" | "publish_as" => {
                (edit && self.game.doc.kind == rostudio_core::doc::DocKind::Place, None)
            }
            "export_project" => (edit, None),
            "export_obj" | "export_gltf" => (edit && !self.game.scene.parts.is_empty(), None),
            "export_selection_obj" | "export_selection_glb" => {
                (edit && !self.game.doc.selection.is_empty() && !self.game.scene.parts.is_empty(), None)
            }
            "project_settings" => (edit, None),
            "manage_audience" => (self.game.doc.cloud.is_some() || self.live_team_create_ids().is_some(), None),
            "auto_saves" => (edit, None),
            "open_configs" | "beta_features" => (true, None),
            "experience_settings" | "account" | "add_account" => (true, None),
            "live_collaborators" | "invite_collaborators" => (true,None),
            "avatar_settings" => (true, open("Avatar Settings")),
            "terrain_editor" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::TerrainEditor) {
                    self.promoted_button_state("TerrainEditor")
                } else {
                    (true, open("Terrain Editor"))
                }
            }
            "toolbox" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::Toolbox) {
                    self.promoted_button_state("Toolbox")
                } else {
                    (true, open("Toolbox"))
                }
            }
            "asset_manager" => (true, open("Asset Manager")),
            "file_sync" => (true, open("File Sync")),
            "microprofiler" => (true, open("MicroProfiler")),
            a if a.starts_with("toolbox:") => (
                self.builtin_tools.use_native(rostudio_core::rostudio_settings::BuiltinTool::Toolbox),
                None,
            ),
            "character" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::RigBuilder) {
                    let (en, ck) = self.promoted_button_state("RigGenerator");
                    (edit && en, ck)
                } else {
                    (edit, Some(self.chars.open))
                }
            }
            a if a.starts_with("character:") => (
                edit && self.builtin_tools.use_native(rostudio_core::rostudio_settings::BuiltinTool::RigBuilder),
                None,
            ),
            "about" | "exit" | "restart" | "studio_settings" | "logs_folder" => (true, None),
            "customize_shortcuts" => (true, Some(self.plugin_bar.shortcuts.open)),
            a if a.starts_with("studio_settings:") || a.starts_with("studio_settings_fill:") || a.starts_with("ribbon_tab:") => (true, None),
            "undo" => (edit && self.game.doc.can_undo().is_some(), None),
            "redo" => (edit && self.game.doc.can_redo().is_some(), None),
            "cut" | "copy" | "duplicate" | "delete" => (edit && sel, None),
            "paste" | "paste_original" => (edit && self.clipboard.is_some(), None),
            "paste_into" | "paste_into_original" => (edit && self.clipboard.is_some() && sel, None),
            "group" | "group_folder" => (edit && sel, None),
            "ungroup" => (
                edit && self.game
                    .doc
                    .selection
                    .iter()
                    .any(|r| matches!(self.game.doc.class_of(*r).as_deref(), Some("Model" | "Folder"))),
                None,
            ),
            "lock" | "anchor" => {
                let any = !self.selected_parts_shared().is_empty();
                let prop = if a == "lock" { "Locked" } else { "Anchored" };
                (edit && any, Some(any && self.selected_parts_all(prop)))
            }
            "lock_tool" | "anchor_tool" => (edit && !self.selected_parts_shared().is_empty(), None),
            "default_instance" => (edit && sel, None),
            "format_document" | "format_selection" | "indent" | "unindent" => {
                (edit && self.active_script_tab().is_some(), None)
            }
            "reload_script" => (self.active_script_tab().is_some(), None),
            "script_back" | "script_fwd" => (self.scripts.bufs.len() > 1, None),
            "csg_union" | "csg_intersect" => (edit && self.can_csg_combine(), None),
            "csg_negate" => (edit && self.can_csg_negate(), None),
            "csg_separate" => (edit && self.can_csg_separate(), None),
            "unlock_all" | "select_all" => (edit, None),
            "zoom_in" | "zoom_out" => (true, None),
            "full_screen" => (true, Some(self.game.fullscreen)),
            "view_selector" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::ViewSelector) {
                    self.promoted_button_state("ViewSelector")
                } else {
                    (true, Some(self.ui.show_view_selector))
                }
            }
            "wind_direction" => {
                if self.builtin_tools.plugins_enabled {
                    self.builtin_button_state("WindControl", Some("windControl"), Some("WindControl"))
                } else {
                    (false, None)
                }
            }
            "player_emulator" => {
                if self.builtin_tools.plugins_enabled {
                    self.builtin_button_state("PlayerEmulator", Some("luaPlayerEmulatorToolbar"), Some("luaPlayerEmulatorButton"))
                } else {
                    (false, None)
                }
            }
            "align" | "align_tool" => {
                if self.builtin_tools.plugins_enabled {
                    let s = self.builtin_button_state("AlignmentTool", Some("Alignment"), Some("AlignTool"));
                    if s.0 {
                        return s;
                    }
                }
                (
                    true,
                    Some(self.is_tool_panel_open(
                        crate::studio_panels::studio_tools_panels::ToolPanel::AlignmentTool,
                    )),
                )
            }
            "collision_groups" => (
                true,
                Some(self.is_tool_panel_open(
                    crate::studio_panels::studio_tools_panels::ToolPanel::CollisionGroups,
                )),
            ),
            "material_manager" => {
                if self.builtin_tools.plugins_enabled {
                    let s = self.builtin_button_state("MaterialManager", Some("Edit"), Some("MaterialManager"));
                    if s.0 {
                        return s;
                    }
                }
                (true, None)
            }
            "clip_editor" => {
                if self.builtin_tools.plugins_enabled {
                    let s = self.builtin_button_state("AnimationClipEditor", Some("Animations"), Some("Animation Editor"));
                    if s.0 {
                        return s;
                    }
                }
                (
                    true,
                    Some(
                        self.ui.anim.anim_open
                            && self.ui.anim.mode == crate::studio_panels::anim_editor::AnimViewMode::Clip,
                    ),
                )
            }
            "graph_editor" => (
                true,
                Some(
                    self.ui.anim.anim_open
                        && self.ui.anim.mode == crate::studio_panels::anim_editor::AnimViewMode::Graph,
                ),
            ),
            "ru_animator" => (
                true,
                Some(self.ui.panels_open.contains("RuANIMATOR") || self.ui.anim.anim_open),
            ),
            "smart_bones" => (
                !playing,
                Some(self.ui.smart_bones.open),
            ),
            "avatar_setup" => {
                if self.builtin_tools.plugins_enabled {
                    let s = self.builtin_button_state("AvatarCompatibilityPreviewer", Some("AvatarPreviewer"), Some("previewAvatar"));
                    if s.0 {
                        return s;
                    }
                }
                (
                    true,
                    Some(self.is_avatar_tool_open(crate::studio_panels::anim_editor::AvatarToolPanel::AvatarSetup)),
                )
            }
            "accessory_editor" => (
                true,
                Some(self.is_avatar_tool_open(crate::studio_panels::anim_editor::AvatarToolPanel::AccessoryFitter)),
            ),
            "attach_part" => (
                true,
                Some(self.is_avatar_tool_open(crate::studio_panels::anim_editor::AvatarToolPanel::PartAttacher) || self.ui.anim.attach_drawer_open),
            ),
            "adaptive" => (
                true,
                Some(self.is_avatar_tool_open(crate::studio_panels::anim_editor::AvatarToolPanel::AdaptiveWrap)),
            ),
            "ugc_validation" => (
                true,
                Some(self.is_avatar_tool_open(crate::studio_panels::anim_editor::AvatarToolPanel::UgcValidation)),
            ),
            "style_editor" => {
                if self.builtin_tools.plugins_enabled {
                    let st = self.builtin_button_state("StyleEditor", Some("StyleEditor"), Some("StyleEditorToolbarButton"));
                    if st.0 {
                        st
                    } else {
                        (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::StyleEditor)))
                    }
                } else {
                    (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::StyleEditor)))
                }
            }
            "localization_tools" => {
                if self.builtin_tools.plugins_enabled {
                    self.builtin_button_state("LocalizationTools", Some("Localization"), Some("Tools"))
                } else {
                    (false, None)
                }
            }
            "drafts" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::Drafts))),
            "tag_editor" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::TagEditor))),
            "audio_discovery" => {
                if self.builtin_tools.plugins_enabled {
                    self.builtin_button_state("AudioDiscovery", Some("Audio Discovery"), Some("View Sounds"))
                } else {
                    (false, None)
                }
            }
            "pivot" => {
                if self.builtin_tools.plugins_enabled {
                    let (en, ck) = self.builtin_button_state("PivotEditor", Some("Pivot"), Some("EditPivot"));
                    if en {
                        return (edit && en, ck);
                    }
                }
                let has_target = self.game.doc.selection.iter().any(|&r| {
                    self.game.doc.class_of(r).is_some_and(|c| {
                        rostudio_core::doc::is_a(&c, "BasePart") || c == "Model"
                    })
                });
                (edit && has_target, None)
            }
            "pivot_reset" | "reset_pivot" => {
                if self.builtin_tools.plugins_enabled {
                    let (en, ck) = self.builtin_button_state("PivotEditor", Some("Pivot"), Some("ClearPivot"));
                    if en {
                        return (edit && en, ck);
                    }
                }
                let has_target = self.game.doc.selection.iter().any(|&r| {
                    self.game.doc.class_of(r).is_some_and(|c| {
                        rostudio_core::doc::is_a(&c, "BasePart") || c == "Model"
                    })
                });
                (edit && has_target, None)
            }
            "constraint" => {
                if self.builtin_tools.plugins_enabled {
                    let any = crate::plugin_host::builtin_lazy::CONSTRAINT_MENU_ITEMS
                        .iter()
                        .flatten()
                        .any(|(tb, _)| self.builtin_button_state("ConstraintTool", Some(tb), Some("Place")).0);
                    if any {
                        let active = crate::plugin_host::builtin_lazy::CONSTRAINT_MENU_ITEMS
                            .iter()
                            .flatten()
                            .any(|(tb, _)| self.builtin_button_state("ConstraintTool", Some(tb), Some("Place")).1 == Some(true));
                        return (edit && any, Some(active));
                    }
                }
                (edit && self.has_selected_parts(), None)
            }
            "constraint_menu" => (
                edit && (self.has_selected_parts()
                    || (self.builtin_tools.plugins_enabled
                        && self.builtin_plugin_button("ConstraintTool", None, None).is_some())),
                None,
            ),
            a if a.starts_with("constraint:") => {
                if self.builtin_tools.plugins_enabled {
                    let tb = &a["constraint:".len()..];
                    let (en, ck) = self.builtin_button_state("ConstraintTool", Some(tb), Some("Place"));
                    if en {
                        return (edit && en, ck);
                    }
                }
                (edit && self.has_selected_parts(), None)
            }
            "graphics_settings" => (true, Some(self.ui.graphics_settings)),
            "perf_overlay" => (true, Some(rostudio_core::rostudio_settings::perf_overlay_enabled())),
            "editor_joystick" => (true, Some(rostudio_core::rostudio_settings::joystick_enabled())),
            "mobile_floating_windows" => (true, Some(rostudio_core::rostudio_settings::mobile_floating_windows())),
            "virtual_mouse" => (true, Some(rostudio_core::rostudio_settings::virtual_mouse_enabled())),
            "device_simulator" => (true, Some(rostudio_engine::gui::Gui::device_emulator_enabled())),
            "show_grid" => (true, Some(self.show_grid)),
            "align_dragged" => (true, Some(self.align_dragged)),
            "dragger_menu" | "dragger_physical" | "dragger_geometric" => (true, None),
            "grid_2" => (self.show_grid, Some(self.ui.grid_size == 2.0)),
            "grid_4" => (self.show_grid, Some(self.ui.grid_size == 4.0)),
            "grid_16" => (self.show_grid, Some(self.ui.grid_size == 16.0)),
            "show_ui" => (true, Some(self.ui.show_gui)),
            "play_full" => (true, Some(self.ui.play_full)),
            "screenshot" => (true, None),
            "mute" => (true, Some(rostudio_engine::audio::muted())),
            "audio_preview" => {
                let target = (edit && self.game.doc.selection.len() == 1)
                    .then(|| self.game.doc.selection[0])
                    .filter(|r| matches!(self.game.doc.class_of(*r).as_deref(), Some("Sound" | "AudioPlayer")));
                match target {
                    Some(r) => (true, Some(self.game.edit_audio.preview_state(r).0)),
                    None => (false, None),
                }
            }
            "test" | "test_here" | "run" | "server_clients" => (!playing, None),
            "break_never" => (false, Some(true)),
            "toggle_client_server" | "client_viewport" => (
                self.game.play.as_ref().is_some_and(|p| p.mode == rostudio_engine::runtime::RunMode::Play),
                None,
            ),
            "server_viewport" => (
                self.game.play.as_ref().is_some_and(|p| p.mode == rostudio_engine::runtime::RunMode::Play),
                Some(self.game.play_view_target() == Some(rostudio_player::PlayViewTarget::Server)),
            ),
            "add_clients" => (self.game.can_add_play_client(), None),
            "stop" | "end_session" | "exit_client" => (playing, None),
            "panel_properties" => (true, open("Properties")),
            "panel_explorer" => (true, open("Explorer")),
            "panel_output" => (true, open("Output")),
            "panel_assistant" => (true, open("Assistant")),
            "insert_object" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::InsertObject))),
            "activity_history" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::ActivityHistory))),
            "find_in_place" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::FindInPlace))),
            "toggle_comment" => (edit && self.active_script_tab().is_some(), None),
            "goto_line" => (self.active_script_tab().is_some(), None),
            "object_browser" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::ObjectBrowser))),
            "breakpoints" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::Breakpoints))),
            "call_stack" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::CallStack))),
            "watch" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::Watch))),
            "script_analysis" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::ScriptAnalysis))),
            "script_activity" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::ScriptActivity))),
            "run_script" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::RunScript))),
            "task_scheduler" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::TaskScheduler))),
            "reset_layout" => (true, None),
            "dock_all" => (!self.ui.popped.is_empty() || !self.mobile_window_rects.is_empty(), None),
            "documentation" | "tutorials" | "developer_forum" | "studio_tour" => (true, None),
            "perf_diagnostics" | "perf_summary" | "stats" => {
                (true, Some(rostudio_core::rostudio_settings::perf_overlay_enabled()))
            }
            "render_stats" => (true, Some(self.ui.graphics_settings)),
            "physics_stats" => (true, open("MicroProfiler")),
            "manage_plugins" => (true, Some(self.plugin_store.ui.open)),
            a if a.starts_with("manage_plugins:") => (true, None),
            "import_local_plugin" => (true, None),
            "plugins_folder" => (true, None),
            "save_local_plugin" | "publish_plugin" => (edit && sel, None),
            "command_bar" => (true, Some(self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::CommandBar))),
            // Ribbon-only actions.
            "transform" => (true, None),
            "tool_select" | "tool_move" | "tool_scale" | "tool_rotate" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::Draggers) {
                    let stem = match a {
                        "tool_select" => "SelectDragger",
                        "tool_move" => "MoveDragger",
                        "tool_scale" => "ScaleDragger",
                        _ => "RotateDragger",
                    };
                    self.promoted_button_state(stem)
                } else {
                    (true, None)
                }
            }
            "part" | "part_block" | "part_sphere" | "part_wedge" | "part_corner" | "part_cylinder" => (edit, None),
            "gui" | "script" => (edit, None),
            "effect" => (edit, None),
            "color" | "texture_tool" => (edit && self.has_selected_parts(), None),
            "material" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::MaterialPicker) {
                    let (en, ck) = self.promoted_button_state("MaterialPicker");
                    (edit && en, ck)
                } else {
                    (edit && self.has_selected_parts(), None)
                }
            }
            "attachment" => {
                if self.builtin_tools.plugins_enabled
                    && self.builtin_plugin_button("ConstraintTool", Some("Attachment"), Some("Place")).is_some()
                {
                    let (en, ck) = self.builtin_button_state("ConstraintTool", Some("Attachment"), Some("Place"));
                    (edit && en, ck)
                } else {
                    (edit && self.has_selected_parts(), None)
                }
            }
            "weld" | "weld_selected_parts" => {
                if a == "weld"
                    && self.builtin_tools.plugins_enabled
                    && self.builtin_plugin_button("ConstraintTool", Some("WeldConstraint"), Some("Place")).is_some()
                {
                    let (en, ck) = self.builtin_button_state("ConstraintTool", Some("WeldConstraint"), Some("Place"));
                    (edit && en, ck)
                } else {
                    (edit && self.selected_parts_shared().len() >= 2, None)
                }
            }
            "ui_frame" | "ui_label" | "ui_button" | "ui_input" | "ui_styling" => (edit, None),
            "ui_appearance" | "ui_layout" | "ui_constraint" => {
                (edit && self.gui_target().is_some(), None)
            }
            a if a.starts_with("class:") => (edit, None),
            _ => (false, None),
        }
    }

    pub fn all_parts(&self, prop: &str) -> bool {
        self.parts_have(&self.selected_parts(), prop)
    }

    fn parts_have(&self, parts: &[Ref], prop: &str) -> bool {
        parts.iter()
            .all(|r| matches!(self.game.doc.prop(*r, prop), Some(Variant::Bool(true))))
    }

    /// Where a UI-tab insert goes: the first selected LayerCollector or GuiObject,
    /// walking up ancestors when a child UI modifier (UIStroke, UICorner, UIShadow, etc.) is selected.
    pub fn gui_target(&self) -> Option<Ref> {
        for &r in &self.game.doc.selection {
            let mut cur = Some(r);
            let mut guard = 0;
            while let Some(node) = cur {
                if node.is_none() || guard > 32 {
                    break;
                }
                if self.game.doc.class_of(node).is_some_and(|c| {
                    rostudio_core::doc::is_a(&c, "GuiObject") || rostudio_core::doc::is_a(&c, "LayerCollector")
                }) {
                    return Some(node);
                }
                // Only walk up from UIBase children (modifiers/layouts/constraints/styles).
                if node == r
                    && !self.game.doc.class_of(node).is_some_and(|c| rostudio_core::doc::is_a(&c, "UIBase"))
                {
                    break;
                }
                cur = self.game.doc.dom.get_by_ref(node).map(|i| i.parent());
                guard += 1;
            }
        }
        None
    }

    fn is_gui_container(&self, node: Ref) -> bool {
        self.game.doc.class_of(node).is_some_and(|cls| {
            rostudio_core::doc::is_a(&cls, "GuiObject")
                || rostudio_core::doc::is_a(&cls, "LayerCollector")
        })
    }

    fn apply_gui_props_to_selection(&mut self, action_name: &str, props: &[(&str, Variant)]) {
        let targets = self.selected_gui_objects();
        if targets.is_empty() || props.is_empty() {
            return;
        }
        let mut batch = Vec::with_capacity(targets.len() * props.len());
        for target in targets {
            for (key, value) in props {
                batch.push((target, rbx_dom_weak::ustr(key), value.clone()));
            }
        }
        self.game.doc.set_props(action_name, batch, None);
    }

    /// Resolves a parent container for newly inserted 2D UI instances: prefers the
    /// current selection's GUI target or nearest GUI ancestor, then reuses or creates
    /// a `ScreenGui` in `StarterGui`.
    pub(crate) fn ensure_gui_target(&mut self) -> Ref {
        if let Some(existing) = self.gui_target() {
            return existing;
        }
        if let Some(&lead) = self.game.doc.selection.first() {
            let mut ancestor = self.game.doc.dom.get_by_ref(lead).map(|inst| inst.parent());
            let mut hops = 0usize;
            while let Some(parent_ref) = ancestor {
                if parent_ref.is_none() || hops >= 64 {
                    break;
                }
                if self.is_gui_container(parent_ref) {
                    return parent_ref;
                }
                ancestor = self.game.doc.dom.get_by_ref(parent_ref).map(|inst| inst.parent());
                hops += 1;
            }
        }
        let starter_gui = self.service("StarterGui");
        let existing_screen = self
            .game
            .doc
            .dom
            .get_by_ref(starter_gui)
            .and_then(|inst| {
                inst.children()
                    .iter()
                    .copied()
                    .find(|&child| self.game.doc.class_of(child).as_deref() == Some("ScreenGui"))
            });
        if let Some(screen) = existing_screen {
            return screen;
        }
        let builder = rbx_dom_weak::InstanceBuilder::new("ScreenGui")
            .with_name("ScreenGui")
            .with_property("ZIndexBehavior", rbx_dom_weak::types::Enum::from_u32(1));
        self.game.doc.insert(starter_gui, builder)
    }

    /// Returns every selected instance whose class derives from `GuiObject`.
    pub(crate) fn selected_gui_objects(&self) -> Vec<Ref> {
        let mut out = Vec::new();
        for &node in &self.game.doc.selection {
            if self
                .game
                .doc
                .class_of(node)
                .is_some_and(|cls| rostudio_core::doc::is_a(&cls, "GuiObject"))
            {
                out.push(node);
            }
        }
        out
    }

    /// Snaps selected `GuiObject`s to normalized anchor coordinates `(ax, ay)` within their parent.
    pub(crate) fn set_gui_anchor_point(&mut self, ax: f32, ay: f32) {
        let anchor = Variant::Vector2(rbx_dom_weak::types::Vector2::new(ax, ay));
        let position = Variant::UDim2(rbx_dom_weak::types::UDim2::new(
            rbx_dom_weak::types::UDim::new(ax, 0),
            rbx_dom_weak::types::UDim::new(ay, 0),
        ));
        self.apply_gui_props_to_selection(
            "Anchor GuiObject",
            &[("AnchorPoint", anchor), ("Position", position)],
        );
    }

    /// Converts `Position` and `Size` of selected `GuiObject`s between pure Scale and pure Offset.
    pub(crate) fn convert_gui_scale_offset(&mut self, to_scale: bool) {
        let targets = self.selected_gui_objects();
        if targets.is_empty() {
            return;
        }
        let convert_axis = |dim: rbx_dom_weak::types::UDim, parent_span: f32, scale_factor: f32| {
            if to_scale {
                let raw_scale = dim.scale + (dim.offset as f32 * scale_factor) / parent_span;
                let snapped = (raw_scale * 10_000.0).round() / 10_000.0;
                rbx_dom_weak::types::UDim::new(snapped, 0)
            } else {
                let raw_px = (dim.scale * parent_span) / scale_factor + dim.offset as f32;
                rbx_dom_weak::types::UDim::new(0.0, raw_px.round() as i32)
            }
        };
        let mut batch = Vec::with_capacity(targets.len() * 2);
        for node in targets {
            let parent_bounds = self.game.gui.parent_rect_of(&self.game.doc, node, self.game.viewport_rect);
            let scale_factor = self.game.gui.ancestor_ui_scale(&self.game.doc, node).max(1e-3);
            let span_x = parent_bounds.width().max(1.0);
            let span_y = parent_bounds.height().max(1.0);
            for prop_name in ["Position", "Size"] {
                if let Some(Variant::UDim2(val)) = self.game.doc.prop(node, prop_name) {
                    let converted = rbx_dom_weak::types::UDim2::new(
                        convert_axis(val.x, span_x, scale_factor),
                        convert_axis(val.y, span_y, scale_factor),
                    );
                    batch.push((node, rbx_dom_weak::ustr(prop_name), Variant::UDim2(converted)));
                }
            }
        }
        if !batch.is_empty() {
            let action = if to_scale {
                "Convert GUI to Scale"
            } else {
                "Convert GUI to Offset"
            };
            self.game.doc.set_props(action, batch, None);
        }
    }

    /// Shifts `ZIndex` on all selected `GuiObject`s by `delta`.
    pub(crate) fn bump_gui_zindex(&mut self, delta: i32) {
        let targets = self.selected_gui_objects();
        if targets.is_empty() {
            return;
        }
        let mut batch = Vec::with_capacity(targets.len());
        for node in targets {
            let current = match self.game.doc.prop(node, "ZIndex") {
                Some(Variant::Int32(v)) => v,
                Some(Variant::Float32(v)) => v as i32,
                _ => 1,
            };
            let next = current.saturating_add(delta);
            batch.push((node, rbx_dom_weak::ustr("ZIndex"), Variant::Int32(next)));
        }
        self.game.doc.set_props("Adjust ZIndex", batch, None);
    }

    /// Centers selected `GuiObject`s inside their parent bounds.
    pub(crate) fn center_gui_in_parent(&mut self) {
        let anchor = Variant::Vector2(rbx_dom_weak::types::Vector2::new(0.5, 0.5));
        let position = Variant::UDim2(rbx_dom_weak::types::UDim2::new(
            rbx_dom_weak::types::UDim::new(0.5, 0),
            rbx_dom_weak::types::UDim::new(0.5, 0),
        ));
        self.apply_gui_props_to_selection(
            "Center in Parent",
            &[("AnchorPoint", anchor), ("Position", position)],
        );
    }

    /// Stretches selected `GuiObject`s to cover 100% of their parent bounds.
    pub(crate) fn fill_gui_parent(&mut self) {
        let anchor = Variant::Vector2(rbx_dom_weak::types::Vector2::new(0.0, 0.0));
        let position = Variant::UDim2(rbx_dom_weak::types::UDim2::new(
            rbx_dom_weak::types::UDim::new(0.0, 0),
            rbx_dom_weak::types::UDim::new(0.0, 0),
        ));
        let size = Variant::UDim2(rbx_dom_weak::types::UDim2::new(
            rbx_dom_weak::types::UDim::new(1.0, 0),
            rbx_dom_weak::types::UDim::new(1.0, 0),
        ));
        self.apply_gui_props_to_selection(
            "Fill Parent",
            &[("AnchorPoint", anchor), ("Position", position), ("Size", size)],
        );
    }

    /// Inserts go into the first selected object, else Workspace (Studio).
    pub fn insert_parent(&self) -> Ref {
        self.game.doc.selection.first().copied().unwrap_or(self.game.doc.default_parent())
    }

    pub(crate) fn service(&self, name: &str) -> Ref {
        let root = self.game.doc.dom.root_ref();
        self.game.doc.find_child(root, name).unwrap_or(self.game.doc.default_parent())
    }

    fn set_on_parts(&mut self, label: &str, prop: &str, v: bool) {
        let edits = self
            .selected_parts()
            .into_iter()
            .map(|r| (r, rbx_dom_weak::ustr(prop), Variant::Bool(v)))
            .collect();
        self.game.doc.set_props(label, edits, None);
    }

    fn reset_selected_pivots(&mut self) {
        let identity_cf = rostudio_core::math::Xform {
            pos: glam::Vec3::ZERO,
            rot: glam::Mat3::IDENTITY,
        }
        .to_cframe();
        let mut batch: Vec<(Ref, rbx_dom_weak::Ustr, Variant)> = Vec::new();
        let mut touched = std::collections::HashSet::<(Ref, &'static str)>::new();
        let mut push_once = |target: Ref, key: &'static str, val: Variant| {
            if touched.insert((target, key)) {
                batch.push((target, rbx_dom_weak::ustr(key), val));
            }
        };
        for &node in &self.game.doc.selection {
            let Some(class_name) = self.game.doc.class_of(node) else {
                continue;
            };
            if rostudio_core::doc::is_a(&class_name, "BasePart") {
                push_once(node, "PivotOffset", Variant::CFrame(identity_cf));
            } else if class_name == "Model" {
                push_once(node, "WorldPivotData", Variant::OptionalCFrame(None));
                if let Some(Variant::Ref(primary)) = self.game.doc.prop(node, "PrimaryPart") {
                    if self.game.doc.dom.get_by_ref(primary).is_some() {
                        push_once(primary, "PivotOffset", Variant::CFrame(identity_cf));
                    }
                }
            }
        }
        if !batch.is_empty() {
            self.game.doc.set_props("Reset Pivot", batch, None);
        }
    }

    /// Runs a menu or ribbon action (disabled ones do nothing).
    pub fn ui_action(&mut self, ctx: &egui::Context, a: &str) {
        if !a.starts_with("class:") && !self.action_state(a).0 {
            return;
        }
        match a {
            "live_collaborators" | "invite_collaborators" => self.cloud.live_collaborators_open=true,
            "new" => self.request(PendingAction::New),
            "close_place" => self.request(PendingAction::Close),
            "open" => self.request(PendingAction::Open(None)),
            "open_folder" => self.request(PendingAction::OpenFolder),
            "export_project" => self.open_export_dialog(),
            "project_settings" => self.open_settings_dialog(),
            "open_roblox" => {
                self.cloud.open = true;
                let client = self.game.account.shared_client();
                let tab = self.cloud.tab;
                self.cloud.refresh(client, tab);
            }
            "import_model" => self.insert_from_file(),
            "import_animation" => self.import_animation_dialog(),
            "import_image" => self.import_image_dialog(),
            "import_audio" => self.import_audio_dialog(),
            "import_script" => self.import_script_dialog(),
            "import_3d" => {
                if cfg!(target_os = "android")
                    || !self.trigger_builtin_plugin_button("AssetImporter", Some("Mesh Importer"), Some("Import"))
                {
                    self.import_3d_dialog();
                }
            }
            "export_obj" => self.export_obj_dialog(),
            "export_gltf" => self.export_gltf_dialog(),
            "export_selection_obj" => self.export_selection_obj(),
            "export_selection_glb" => self.export_selection_glb(),
            "manage_audience" => {
                let universe_id = self
                    .live_team_create_ids()
                    .map(|(u, _)| u)
                    .or_else(|| self.game.doc.cloud.as_ref().map(|c| c.universe_id));
                if let Some(uid) = universe_id {
                    let url = format!("https://create.roblox.com/dashboard/creations/experiences/{uid}/access");
                    crate::browser::open_url(ctx, &url);
                }
            }
            "auto_saves" => {
                let dir = rostudio_core::paths::data().join("AutoSaves");
                let _ = std::fs::create_dir_all(&dir);
                use crate::file_dialog::{Kind, Purpose};
                let d = crate::file_dialog::Request::new()
                    .set_title("Open Auto Save")
                    .set_directory(dir)
                    .add_filter("Roblox place or model", &["rbxl", "rbxlx", "rbxm", "rbxmx"]);
                self.dialogs.start(Purpose::OpenPlace, d, Kind::PickFile);
            }
            "open_configs" => self.open_configs_action(),
            "beta_features" => self.beta_features_open = true,
            "character" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::RigBuilder) {
                    self.trigger_promoted_plugin_button("RigGenerator");
                } else {
                    self.toggle_character_builder();
                }
            }
            a if a.starts_with("character:") => self.character_action(&a["character:".len()..]),
            // "Save to File": a place from Roblox goes to a file too (Ctrl+S
            // saves it to Roblox).
            "save" if self.game.doc.cloud.is_some() || self.live_team_create_ids().is_some() => match self.game.doc.path.clone() {
                Some(p) => self.save_to(p),
                None => self.save_as(),
            },
            "save" => self.save(),
            "save_as" => self.save_as(),
            "save_roblox" | "save_roblox_as" | "publish" | "publish_as" => {
                use rostudio_account::VersionType;
                let vt = match a {
                    "publish" | "publish_as" => VersionType::Published,
                    _ => VersionType::Saved,
                };
                let linked = self.game.doc.cloud.is_some() || self.live_team_create_ids().is_some();
                if matches!(a, "save_roblox_as" | "publish_as") || !linked {
                    self.open_roblox_destination(vt);
                } else if self.game.doc.cloud.as_ref().is_some_and(|o| o.local_copy) {
                    self.cloud.confirm_copy_save = Some(vt);
                } else {
                    self.save_cloud(vt, false);
                }
            }
            "account" => self.game.account.open = true,
            "add_account" => {
                self.game.account.open = true;
                self.game.account.adding = true;
            }
            "experience_settings" => self.cloud.settings_open = true,
            "avatar_settings" => self.ui.panel_requests.push((Tab::AvatarSettings, None)),
            "terrain_editor" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::TerrainEditor) {
                    self.trigger_promoted_plugin_button("TerrainEditor");
                } else {
                    self.ui.panel_requests.push((Tab::TerrainEditor, None));
                }
            }
            "toolbox" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::Toolbox) {
                    self.trigger_promoted_plugin_button("Toolbox");
                } else {
                    self.ui.panel_requests.push((Tab::Toolbox, None));
                }
            }
            "asset_manager" => self.ui.panel_requests.push((Tab::AssetManager, None)),
            "file_sync" => self.ui.panel_requests.push((Tab::FileSync, Some(true))),
            "microprofiler" => self.ui.panel_requests.push((Tab::Profiler, None)),
            a if a.starts_with("toolbox:") => self.toolbox_action(a),
            "about" => self.ui.about = true,
            "logs_folder" => {
                #[cfg(target_os = "android")]
                {
                    if let Some(log_path) = rostudio_core::diagnostics::path() {
                        match std::fs::read(log_path) {
                            Ok(bytes) => {
                                let name = log_path
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("rostudio-session.log");
                                match crate::android::crash_export::save_to_downloads_android(name, &bytes) {
                                    Ok(saved) => self.info(format!("Saved diagnostic log to {saved}")),
                                    Err(e) => self.error(format!("Could not export diagnostic log: {e}")),
                                }
                            }
                            Err(e) => self.error(format!("Could not read diagnostic log: {e}")),
                        }
                    } else {
                        self.info("Logs are stored in Android/data/com.logosforge.studios.rostudio/cache/rostudio/logs");
                    }
                }
                #[cfg(not(target_os = "android"))]
                {
                    if let Err(error) = rostudio_core::diagnostics::open_folder() {
                        self.error(format!("Could not open the logs folder: {error}"));
                    }
                }
            }
            "studio_settings" => self.ui.studio_settings.open = true,
            "customize_shortcuts" => self.plugin_bar.shortcuts.open = true,
            // Harness: open on a page ("studio_settings:Physics"), or filling
            // the window like the Vinegar captures ("studio_settings_fill:…").
            a if a.starts_with("studio_settings:") => self.ui.studio_settings.open_at(&a["studio_settings:".len()..], false),
            a if a.starts_with("studio_settings_fill:") => self.ui.studio_settings.open_at(&a["studio_settings_fill:".len()..], true),
            a if a.starts_with("ribbon_tab:") => {
                let want = &a["ribbon_tab:".len()..];
                if let Some(tab) = crate::studio_ui::RibbonTab::ALL
                    .into_iter()
                    .find(|t| t.label().eq_ignore_ascii_case(want))
                {
                    self.ui.tab = tab;
                }
            }
            "restart" => self.request(PendingAction::Restart),
            "exit" => self.request(PendingAction::Quit),
            "undo" | "redo" | "cut" | "copy" | "paste" | "paste_into" | "duplicate" | "delete" | "group"
            | "ungroup" => {
                self.run_action(a);
                if matches!(a, "cut" | "copy") {
                    self.note_os_clipboard(ctx);
                }
            }
            "paste_original" => self.run_action("paste"),
            "paste_into_original" => self.run_action("paste_into"),
            "group_folder" => {
                let sel = self.game.doc.selection.clone();
                if let Some(f) = self.game.doc.group_as(&sel, "Folder") {
                    self.select(vec![f]);
                }
            }
            "lock" => {
                let on = !self.all_parts("Locked");
                self.set_on_parts("Lock", "Locked", on);
            }
            "lock_tool" => self.set_on_parts("Lock", "Locked", true),
            "anchor" => {
                let on = !self.all_parts("Anchored");
                self.set_on_parts("Anchor", "Anchored", on);
            }
            "anchor_tool" => self.set_on_parts("Anchor", "Anchored", true),
            "default_instance" => self.save_default_instance(),
            "format_document" | "format_selection" => self.format_active_script(),
            "indent" => self.indent_active_script(false),
            "unindent" => self.indent_active_script(true),
            "reload_script" => self.reload_active_script(),
            "script_back" => self.cycle_script_tab(false),
            "script_fwd" => self.cycle_script_tab(true),
            "csg_union" => self.csg_combine(false),
            "csg_intersect" => self.csg_combine(true),
            "csg_negate" => self.csg_negate(),
            "csg_separate" => self.csg_separate(),
            "unlock_all" => {
                let edits: Vec<_> = self.game
                    .doc
                    .dom
                    .descendants()
                    .filter(|i| rostudio_core::doc::is_a(i.class.as_str(), "BasePart"))
                    .map(|i| (i.referent(), rbx_dom_weak::ustr("Locked"), Variant::Bool(false)))
                    .collect();
                self.game.doc.set_props("Unlock All", edits, None);
            }
            "select_all" => {
                // Studio: everything directly in Workspace but the camera and terrain.
                if let Some(ws) = self.game.doc.workspace() {
                    let kids: Vec<Ref> = self.game
                        .doc
                        .dom
                        .get_by_ref(ws)
                        .map(|i| i.children().to_vec())
                        .unwrap_or_default();
                    let all = kids
                        .into_iter()
                        .filter(|r| !matches!(self.game.doc.class_of(*r).as_deref(), Some("Camera" | "Terrain")))
                        .collect();
                    self.select(all);
                }
            }
            "zoom_in" => self.ui.zoom = (self.ui.zoom + 0.1).min(2.0),
            "zoom_out" => self.ui.zoom = (self.ui.zoom - 0.1).max(0.5),
            "graphics_settings" => self.ui.graphics_settings = !self.ui.graphics_settings,
            "perf_overlay" => {
                let on = !rostudio_core::rostudio_settings::perf_overlay_enabled();
                rostudio_core::rostudio_settings::set_perf_overlay_enabled(on);
            }
            "editor_joystick" => {
                let on = !rostudio_core::rostudio_settings::joystick_enabled();
                rostudio_core::rostudio_settings::set_joystick_enabled(on);
                self.joystick_config.enabled = on;
            }
            "mobile_floating_windows" => {
                let on = !rostudio_core::rostudio_settings::mobile_floating_windows();
                rostudio_core::rostudio_settings::set_mobile_floating_windows(on);
            }
            "virtual_mouse" => {
                let on = !rostudio_core::rostudio_settings::virtual_mouse_enabled();
                rostudio_core::rostudio_settings::set_virtual_mouse_enabled(on);
            }
            "device_simulator" => {
                rostudio_engine::gui::Gui::toggle_device_emulator();
            }
            "full_screen" => {
                self.game.fullscreen = !self.game.fullscreen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.game.fullscreen));
            }
            "view_selector" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::ViewSelector) {
                    self.trigger_promoted_plugin_button("ViewSelector");
                } else {
                    self.ui.show_view_selector = !self.ui.show_view_selector;
                    rostudio_core::rostudio_settings::set_show_view_selector(self.ui.show_view_selector);
                }
            }
            "wind_direction" => {
                self.trigger_builtin_plugin_button("WindControl", Some("windControl"), Some("WindControl"));
            }
            "player_emulator" => {
                self.trigger_builtin_plugin_button("PlayerEmulator", Some("luaPlayerEmulatorToolbar"), Some("luaPlayerEmulatorButton"));
            }
            "align" | "align_tool" => {
                if !self.builtin_tools.plugins_enabled
                    || !self.trigger_builtin_plugin_button("AlignmentTool", Some("Alignment"), Some("AlignTool"))
                {
                    self.toggle_tool_panel(
                        crate::studio_panels::studio_tools_panels::ToolPanel::AlignmentTool,
                    );
                }
            }
            "collision_groups" => {
                self.toggle_tool_panel(
                    crate::studio_panels::studio_tools_panels::ToolPanel::CollisionGroups,
                );
            }
            "material_manager" => {
                if !self.builtin_tools.plugins_enabled
                    || !self.trigger_builtin_plugin_button("MaterialManager", Some("Edit"), Some("MaterialManager"))
                {
                    let ms = self.service("MaterialService");
                    self.select(vec![ms]);
                    self.ui.panel_requests.push((Tab::Properties, Some(true)));
                    self.info("Selected MaterialService in Properties");
                }
            }
            "material" => {
                if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::MaterialPicker) {
                    self.trigger_promoted_plugin_dropdown("MaterialPicker");
                }
            }
            "clip_editor" => {
                if self.builtin_tools.plugins_enabled {
                    let _ = self.trigger_builtin_plugin_button("AnimationClipEditor", Some("Animations"), Some("Animation Editor"));
                } else {
                    // Prompt to enable built-in Roblox plugins instead of hijacking RuANIMATOR
                    rostudio_core::log::tee_log("[Animation] Enable Built-in Roblox Plugins in Studio Settings to open Roblox Animation Editor (or use RuANIMATOR).");
                }
            }
            "graph_editor" => {
                let already_open = self.ui.panels_open.iter().any(|&p| p == "RuANIMATOR");
                let want = if already_open && self.ui.anim.mode == crate::studio_panels::anim_editor::AnimViewMode::Graph {
                    Some(false)
                } else {
                    Some(true)
                };
                self.ui.anim.mode = crate::studio_panels::anim_editor::AnimViewMode::Graph;
                self.ui.panel_requests.push((Tab::AnimEditor, want));
            }
            "ru_animator" => {
                let already_open = self.ui.panels_open.iter().any(|&p| p == "RuANIMATOR");
                let want = Some(!already_open);
                self.ui.anim.mode = crate::studio_panels::anim_editor::AnimViewMode::Clip;
                self.ui.panel_requests.push((Tab::AnimEditor, want));
            }
            "smart_bones" => {
                self.ui.smart_bones.open = !self.ui.smart_bones.open;
            }
            "avatar_setup" => {
                if !self.builtin_tools.plugins_enabled
                    || !self.trigger_builtin_plugin_button("AvatarCompatibilityPreviewer", Some("AvatarPreviewer"), Some("previewAvatar"))
                {
                    self.toggle_avatar_tool_panel(crate::studio_panels::anim_editor::AvatarToolPanel::AvatarSetup);
                }
            }
            "accessory_editor" => {
                self.toggle_avatar_tool_panel(crate::studio_panels::anim_editor::AvatarToolPanel::AccessoryFitter);
            }
            "attach_part" => {
                if self.ui.anim.anim_open {
                    self.ui.anim.attach_drawer_open = !self.ui.anim.attach_drawer_open;
                } else {
                    self.toggle_avatar_tool_panel(crate::studio_panels::anim_editor::AvatarToolPanel::PartAttacher);
                }
            }
            "adaptive" => {
                self.toggle_avatar_tool_panel(crate::studio_panels::anim_editor::AvatarToolPanel::AdaptiveWrap);
            }
            "ugc_validation" => {
                self.toggle_avatar_tool_panel(crate::studio_panels::anim_editor::AvatarToolPanel::UgcValidation);
            }
            "style_editor" => {
                let st = if self.builtin_tools.plugins_enabled {
                    self.builtin_button_state("StyleEditor", Some("StyleEditor"), Some("StyleEditorToolbarButton"))
                } else {
                    (false, None)
                };
                if st.0 {
                    self.trigger_builtin_plugin_button("StyleEditor", Some("StyleEditor"), Some("StyleEditorToolbarButton"));
                } else {
                    self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::StyleEditor);
                }
            }
            "localization_tools" => {
                self.trigger_builtin_plugin_button("LocalizationTools", Some("Localization"), Some("Tools"));
            }
            "drafts" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::Drafts),
            "tag_editor" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::TagEditor),
            "audio_discovery" => {
                self.trigger_builtin_plugin_button("AudioDiscovery", Some("Audio Discovery"), Some("View Sounds"));
            }
            "pivot" => {
                if !self.builtin_tools.plugins_enabled
                    || !self.trigger_builtin_plugin_button("PivotEditor", Some("Pivot"), Some("EditPivot"))
                {
                    self.center_selected_pivots();
                }
            }
            "pivot_reset" | "reset_pivot" => {
                if !self.builtin_tools.plugins_enabled
                    || !self.trigger_builtin_plugin_button("PivotEditor", Some("Pivot"), Some("ClearPivot"))
                {
                    self.reset_selected_pivots();
                }
            }
            "constraint_menu" => egui::Popup::open_id(ctx, egui::Id::new(crate::studio_ribbon::CONSTRAINT_MENU_ID)),
            a if a.starts_with("constraint:") => {
                let tb = &a["constraint:".len()..];
                if !self.builtin_tools.plugins_enabled
                    || !self.trigger_builtin_plugin_button("ConstraintTool", Some(tb), Some("Place"))
                {
                    self.insert_native_constraint(tb);
                }
            }
            "show_grid" => self.show_grid = !self.show_grid,
            "align_dragged" => self.align_dragged = !self.align_dragged,
            "dragger_menu" => egui::Popup::open_id(ctx, egui::Id::new(crate::studio_ribbon::DRAGGER_MENU_ID)),
            "dragger_physical" => self.physical_drag = true,
            "dragger_geometric" => self.physical_drag = false,
            "grid_2" => self.ui.grid_size = 2.0,
            "grid_4" => self.ui.grid_size = 4.0,
            "grid_16" => self.ui.grid_size = 16.0,
            "show_ui" => self.ui.show_gui = !self.ui.show_gui,
            "play_full" => self.ui.play_full = !self.ui.play_full,
            "screenshot" => {
                let dir = rostudio_core::paths::pictures();
                let _ = std::fs::create_dir_all(&dir);
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                self.pending_user_shot = Some(dir.join(format!("rostudio-{secs}.png")));
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
            "mute" => {
                let on = !rostudio_engine::audio::muted();
                rostudio_engine::audio::set_muted_global(on);
                self.game.edit_audio.set_muted(on);
                if let Some(s) = self.game.play.as_mut() {
                    s.game.set_muted(on);
                }
            }
            "audio_preview" => self.run_action("audio_preview"),
            "test" => self.start_run(RunType::Test),
            "test_here" => self.start_run(RunType::TestHere),
            "run" => self.start_run(RunType::Run),
            "server_clients" => self.start_run(RunType::ServerClients),
            // Studio's Client / Server button: the other side of the running
            // Play in front (Explorer, viewport, the plugins' toolbars and
            // widgets); each Play still starts on the client.
            "toggle_client_server" => {
                let side = match self.game.play.as_ref().map(|p| p.showing) {
                    Some(rostudio_engine::runtime::Side::Client) => rostudio_engine::runtime::Side::Server,
                    _ => rostudio_engine::runtime::Side::Client,
                };
                self.show_play_side(side);
            }
            "client_viewport" => self.show_play_side(rostudio_engine::runtime::Side::Client),
            "server_viewport" => {
                let next = if self.game.play_view_target() == Some(rostudio_player::PlayViewTarget::Server) {
                    rostudio_engine::runtime::Side::Client
                } else {
                    rostudio_engine::runtime::Side::Server
                };
                self.show_play_side(next);
            }
            "add_clients" => {
                let _ = self.add_play_client();
            }
            "stop" | "end_session" | "exit_client" => self.stop_play(),
            "panel_properties" => self.ui.panel_requests.push((Tab::Properties, None)),
            "panel_explorer" => self.ui.panel_requests.push((Tab::Explorer, None)),
            "panel_output" => self.ui.panel_requests.push((Tab::Output, None)),
            "panel_assistant" => self.ui.panel_requests.push((Tab::Assistant, None)),
            "insert_object" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::InsertObject),
            "activity_history" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::ActivityHistory),
            "command_bar" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::CommandBar),
            "find_in_place" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::FindInPlace),
            "toggle_comment" => self.toggle_comment(ctx),
            "goto_line" => self.open_goto_line(),
            "object_browser" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::ObjectBrowser),
            "breakpoints" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::Breakpoints),
            "call_stack" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::CallStack),
            "watch" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::Watch),
            "script_analysis" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::ScriptAnalysis),
            "script_activity" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::ScriptActivity),
            "run_script" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::RunScript),
            "task_scheduler" => self.toggle_tool_panel(crate::studio_panels::studio_tools_panels::ToolPanel::TaskScheduler),
            "dock_all" => self.ui.dock_moves.push(crate::panels::DockMove::DockAll),
            "reset_layout" => {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("reset_dock"), true));
            }
            "discord_server" => crate::browser::open_url(ctx, "https://discord.gg/WpWHUzXDsR"),
            "github_repo" => crate::browser::open_url(ctx, "https://github.com/ro-stud/Ro-Studio"),
            "documentation" => crate::browser::open_url(ctx, "https://create.roblox.com/docs"),
            "tutorials" => crate::browser::open_url(ctx, "https://create.roblox.com/docs/tutorials"),
            "developer_forum" => crate::browser::open_url(ctx, "https://devforum.roblox.com"),
            "studio_tour" => crate::browser::open_url(ctx, "https://create.roblox.com/docs/studio/overview"),
            "perf_diagnostics" | "perf_summary" | "stats" => {
                let on = !rostudio_core::rostudio_settings::perf_overlay_enabled();
                rostudio_core::rostudio_settings::set_perf_overlay_enabled(on);
            }
            "render_stats" => self.ui.graphics_settings = !self.ui.graphics_settings,
            "physics_stats" => self.ui.panel_requests.push((Tab::Profiler, None)),
            "manage_plugins" => self.plugin_store.ui.open = !self.plugin_store.ui.open,
            // Harness: Manage Plugins on a page ("manage_plugins:find:WORDS",
            // "manage_plugins:perms:ID").
            a if a.starts_with("manage_plugins:") => {
                self.plugin_store.ui.open = true;
                let rest = &a["manage_plugins:".len()..];
                if let Some(q) = rest.strip_prefix("find:") {
                    self.plugin_store.ui.find = true;
                    self.plugin_store.ui.query = q.to_string();
                    let client = self.game.account.shared_client();
                    self.plugin_store.search(client, q.to_string());
                } else if let Some(id) = rest.strip_prefix("perms:") {
                    self.plugin_store.ui.perms_page = Some(id.to_string());
                } else if let Some((on, id)) = rest.strip_prefix("enable:").map(|i| (true, i)).or_else(|| rest.strip_prefix("disable:").map(|i| (false, i))) {
                    // The Enabled switch on a plugin's card.
                    let client = self.game.account.shared_client();
                    self.plugin_store.set_enabled(client, id, on);
                }
            }
            "import_local_plugin" => self.import_local_plugin(),
            "plugins_folder" => crate::plugin_store::ui::open_plugins_folder(&mut self.plugin_store),
            "save_local_plugin" => self.save_local_plugin(),
            "publish_plugin" => self.publish_as_plugin(),
            "transform" => self.tool = self.tool.toggle(Tool::Transform),
            "tool_select" => self.trigger_dragger_or_native(Tool::Select, "SelectDragger"),
            "tool_move" => self.trigger_dragger_or_native(Tool::Move, "MoveDragger"),
            "tool_scale" => self.trigger_dragger_or_native(Tool::Scale, "ScaleDragger"),
            "tool_rotate" => self.trigger_dragger_or_native(Tool::Rotate, "RotateDragger"),
            "part" | "part_block" => self.insert_part(MeshKind::Block),
            "part_sphere" => self.insert_part(MeshKind::Ball),
            "part_wedge" => self.insert_part(MeshKind::Wedge),
            "part_corner" => self.insert_part(MeshKind::CornerWedge),
            "part_cylinder" => self.insert_part(MeshKind::Cylinder),
            "gui" => {
                let sg = self.service("StarterGui");
                self.insert_class("ScreenGui", sg);
            }
            "ui_frame" => self.run_action("class:Frame"),
            "ui_label" => self.run_action("class:TextLabel"),
            "ui_button" => self.run_action("class:TextButton"),
            "ui_input" => self.run_action("class:TextBox"),
            "script" => {
                // Into the selection, else ServerScriptService (Studio's Script button).
                let p = match self.game.doc.selection.first() {
                    Some(r) => *r,
                    None => self.service("ServerScriptService"),
                };
                self.insert_class("Script", p);
            }
            "attachment" => {
                if self.builtin_tools.plugins_enabled
                    && self.trigger_builtin_plugin_button("ConstraintTool", Some("Attachment"), Some("Place"))
                {
                } else {
                    for p in self.selected_parts() {
                        self.insert_class("Attachment", p);
                    }
                }
            }
            "weld" => {
                if self.builtin_tools.plugins_enabled
                    && self.trigger_builtin_plugin_button("ConstraintTool", Some("WeldConstraint"), Some("Place"))
                {
                } else {
                    self.weld_selected_parts();
                }
            }
            "weld_selected_parts" => {
                self.weld_selected_parts();
            }
            other => {
                if let Some(class) = other.strip_prefix("class:") {
                    let class = class.to_string();
                    if class == "ScreenGui" {
                        let sg = self.service("StarterGui");
                        self.insert_class(&class, sg);
                    } else if matches!(class.as_str(), "BillboardGui" | "SurfaceGui") {
                        let parent = self
                            .selected_parts()
                            .first()
                            .copied()
                            .unwrap_or_else(|| self.service("StarterGui"));
                        self.insert_class(&class, parent);
                    } else if matches!(
                        class.as_str(),
                        "StyleSheet" | "StyleRule" | "StyleLink" | "StyleDerive" | "StyleQuery"
                    ) {
                        let parent = match class.as_str() {
                            "StyleSheet" => self.service("ReplicatedStorage"),
                            "StyleLink" => self.ensure_gui_target(),
                            _ => self
                                .game
                                .doc
                                .selection
                                .first()
                                .copied()
                                .filter(|&r| self.game.doc.class_of(r).as_deref() == Some("StyleSheet"))
                                .unwrap_or_else(|| self.service("ReplicatedStorage")),
                        };
                        self.insert_class(&class, parent);
                    } else if class.starts_with("UI")
                        || class == "Path2D"
                        || rostudio_core::doc::is_a(&class, "GuiObject")
                        || rostudio_core::doc::is_a(&class, "UIBase")
                    {
                        let target = self.ensure_gui_target();
                        self.insert_class(&class, target);
                    } else if matches!(class.as_str(), "PointLight" | "SpotLight" | "SurfaceLight") {
                        let mut targets: Vec<Ref> = self
                            .game
                            .doc
                            .selection
                            .iter()
                            .copied()
                            .filter(|&r| {
                                self.game
                                    .doc
                                    .class_of(r)
                                    .as_deref()
                                    .is_some_and(|c| rostudio_core::doc::is_a(c, "BasePart") || c == "Attachment")
                            })
                            .collect();
                        if targets.is_empty() {
                            targets = self.selected_parts();
                        }
                        if targets.is_empty() {
                            let parent = self.insert_parent();
                            self.insert_class(&class, parent);
                        } else {
                            let mut inserted = Vec::with_capacity(targets.len());
                            for p in targets {
                                self.insert_class(&class, p);
                                if let Some(&r) = self.game.doc.selection.first() {
                                    inserted.push(r);
                                }
                            }
                            if inserted.len() > 1 {
                                self.select(inserted);
                            }
                        }
                    } else {
                        let parts = self.selected_parts();
                        if parts.is_empty() {
                            let parent = self.insert_parent();
                            self.insert_class(&class, parent);
                        } else {
                            for p in parts {
                                self.insert_class(&class, p);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Plugins > Save as Local Plugin: the selection as a model file in the
    /// local Plugins folder, named after the first selected object, then
    /// loaded at once (Studio).
    pub fn save_local_plugin(&mut self) {
        if self.game.doc.selection.is_empty() {
            self.warn("Select the plugin's objects in the Explorer first");
            return;
        }
        let name = self.game.doc.dom.get_by_ref(self.game.doc.selection[0]).map(|i| i.name.to_string()).unwrap_or_else(|| "Plugin".into());
        let _ = self.plugin_store.store.ensure_plugins_dir();
        let default = self.plugin_store.store.local_save_path(&name, "rbxmx");
        if std::env::var_os("ROSTUDIO_NO_DIALOGS").is_some() {
            self.save_local_plugin_to(default);
            return;
        }
        use crate::file_dialog::{Kind, Purpose};
        let d = crate::file_dialog::Request::new()
            .add_filter("Roblox model", &["rbxmx", "rbxm"])
            .set_directory(&self.plugin_store.store.plugins_dir)
            .set_file_name(default.file_name().map(|n| n.to_string_lossy()).as_deref().unwrap_or("Plugin.rbxm"));
        self.dialogs.start(Purpose::SaveLocalPlugin(self.game.doc.selection.clone()), d, Kind::SaveFile);
    }

    /// Writes the selection to `path` as a local plugin and loads it.
    pub fn save_local_plugin_to(&mut self, path: std::path::PathBuf) {
        let sel = self.game.doc.selection.clone();
        let xml = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("rbxmx"));
        let bytes = match self.game.doc.encode(&self.game.doc.top_level(&sel), xml) {
            Ok(b) => b,
            Err(e) => return self.error(format!("Save as Local Plugin: {e}")),
        };
        if let Err(e) = self.plugin_store.save_local(&path, &bytes) {
            self.error(format!("Save as Local Plugin: {e}"));
        }
    }

    /// Shows the plugin import modal (local file, repository URL, or procedural plugins).
    pub fn import_local_plugin(&mut self) {
        self.plugin_store.ui.import_dialog_open = true;
    }

    /// Launches a multi-file picker for local `.rbxm`, `.rbxmx`, `.lua`, or `.luau` plugins.
    pub fn open_local_plugin_file_picker(&mut self) {
        let _ = self.plugin_store.store.ensure_plugins_dir();
        let request = crate::file_dialog::Request::new()
            .set_title("Import Plugin")
            .add_filter("Roblox Plugin", &["rbxm", "rbxmx", "lua", "luau"]);
        self.dialogs
            .start_multi(crate::file_dialog::Purpose::ImportLocalPlugin, request);
    }

    /// Copies each chosen plugin file into the local Plugins directory and activates it.
    pub fn import_local_plugins_from(&mut self, paths: Vec<std::path::PathBuf>) {
        for file_path in paths {
            match self.plugin_store.import_local_file(&file_path) {
                Ok((installed, replaced)) => {
                    let status = if replaced { "Updated" } else { "Imported" };
                    self.info(format!(
                        "{status} plugin {} ({})",
                        installed.name,
                        installed.path.display()
                    ));
                }
                Err(err) => self.error(format!("Import Plugin: {err}")),
            }
        }
    }

    /// Plugins > Publish as Plugin: the confirm dialog (name, description,
    /// creator; new plugin or overwrite one the account owns), then the
    /// upload through the session.
    pub fn publish_as_plugin(&mut self) {
        if self.game.doc.selection.is_empty() {
            self.warn("Select the plugin's objects in the Explorer first");
            return;
        }
        if !self.game.account.signed_in() {
            self.warn("Sign in to publish a plugin (File > Account)");
            return;
        }
        let sel = self.game.doc.top_level(&self.game.doc.selection.clone());
        let rbxm = match self.game.doc.encode(&sel, false) {
            Ok(b) => b,
            Err(e) => return self.error(format!("Publish as Plugin: {e}")),
        };
        let name = self.game.doc.dom.get_by_ref(sel[0]).map(|i| i.name.to_string()).unwrap_or_default();
        let creator = self.game.account.shared_client().and_then(|c| c.lock().ok().and_then(|g| g.as_ref().map(|c| c.who()))).unwrap_or_default();
        self.plugin_store.ui.publish = Some(crate::plugin_store::ui::PublishDialog { name, description: String::new(), creator, overwrite: String::new(), rbxm, error: None });
    }

    /// Launches the requested playtest configuration (Test, Test Here, Run, or Server & Clients).
    pub fn start_run(&mut self, run_kind: RunType) {
        use rostudio_engine::runtime::RunMode;
        if self.game.play.is_some() || self.game.is_starting_play() || !run_kind.available() {
            return;
        }
        self.ui.run_type = run_kind;
        let (spawn_override, split_view, mode, clients) = match run_kind {
            RunType::Test => (None, false, RunMode::Play, 1),
            RunType::TestHere => (Some(self.game.cam.pos), false, RunMode::Play, 1),
            RunType::Run => (None, false, RunMode::Run, 1),
            RunType::ServerClients => {
                let n = self.ui.server_client_count.clamp(1, 4);
                (None, n > 1, RunMode::Play, n)
            }
        };
        self.game.play_here = spawn_override;
        self.ui.multi_client_split_view = split_view;
        if clients > 1 || run_kind == RunType::ServerClients {
            self.start_play_with_clients(mode, clients);
        } else {
            self.start_play(mode);
        }
        self.switch_to_viewport = true;
    }

    /// The menu bar: Studio's menus in Studio's order.
    pub fn studio_menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut chosen: Option<String> = None;
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.spacing_mut().button_padding = egui::vec2(8.0, 4.0);
        egui::MenuBar::new().ui(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.spacing_mut().button_padding = egui::vec2(8.0, 4.0);
            for (title, items) in MENUS {
                let r = ui.menu_button(*title, |ui| {
                    self.menu_items(ui, items, &mut chosen);
                    if *title == "Plugins" {
                        // One submenu per plugin toolbar (src/plugin_host/ui_ribbon.rs).
                        self.plugins_menu_toolbars(ui);
                    }
                });
                self.ui_rects.insert(menu_rect_key(title), r.response.rect);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let dirty = if self.game.doc.dirty() { " •" } else { "" };
                // A place from Roblox: its experience and creator, and
                // whether Team Create is on (File > Experience Settings).
                let cloud = match &self.game.doc.cloud {
                    Some(o) => {
                        let tc = match self.cloud.status.as_ref().filter(|(u, _)| *u == o.universe_id) {
                            Some((_, s)) if s.enabled == Some(true) => " · Team Create on",
                            _ => "",
                        };
                        format!(" · {} ({}) v{}{tc}", o.experience, o.creator_label(), o.version)
                    }
                    None => String::new(),
                };
                let r = ui.label(
                    RichText::new(format!("{}{dirty}{cloud}", self.game.doc.title))
                        .color(crate::studio_ui::theme::current().text_dim),
                );
                if let Some((u, s)) = self.cloud.status.as_ref().filter(|_| self.game.doc.cloud.is_some()) {
                    r.on_hover_text(self.describe_team_create_status(*u, s));
                }
            });
        });
        if let Some(a) = chosen {
            self.ui_action(&ctx, &a);
        }
    }

    fn menu_items(&mut self, ui: &mut egui::Ui, items: &'static [M], chosen: &mut Option<String>) {
        let (col, w) = menu_metrics(ui, items);
        ui.set_width(w);
        for m in items {
            match m {
                M::S => {
                    ui.separator();
                }
                M::I(label, sc, a) => {
                    let (en, ck) = self.action_state(a);
                    if menu_item_at(ui, label, sc, en, ck, col, w).clicked() {
                        *chosen = Some(a.to_string());
                        ui.close();
                    }
                }
                M::Sub("Recent", _) => {
                    let local = self.ui.recent.clone();
                    let had_local = !local.is_empty();
                    let cloud = self.cloud.cache.recent();
                    ui.add_enabled_ui(had_local || !cloud.is_empty(), |ui| {
                        ui.menu_button(sub_label("Recent"), |ui| {
                            if had_local {
                                let home = rostudio_core::paths::home();
                                for p in local {
                                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                                    let label = match p.parent().filter(|d| !d.as_os_str().is_empty()) {
                                        Some(parent) if !name.is_empty() => {
                                            let p_str = match parent.strip_prefix(&home) {
                                                Ok(rel) if rel.as_os_str().is_empty() => "~".to_string(),
                                                Ok(rel) => format!("~/{}", rel.display()),
                                                Err(_) => parent.display().to_string(),
                                            };
                                            format!("{name}  —  {p_str}")
                                        }
                                        _ => p.display().to_string(),
                                    };
                                    if ui.button(label).on_hover_text(p.display().to_string()).clicked() {
                                        self.request(PendingAction::Open(Some(p)));
                                        ui.close();
                                    }
                                }
                            }
                            if !cloud.is_empty() {
                                if had_local {
                                    ui.separator();
                                }
                                ui.label(RichText::new("Roblox Places").small().strong().color(crate::studio_ui::theme::current().text_dim));
                                for r in cloud.into_iter().take(10) {
                                    let o = r.origin;
                                    let label = if !o.experience.is_empty() && o.experience != o.name {
                                        format!("{} ({})", o.name, o.experience)
                                    } else {
                                        o.name.clone()
                                    };
                                    let tip = format!(
                                        "{} by {}\nplace {} · universe {}",
                                        o.experience,
                                        o.creator_label(),
                                        o.place_id,
                                        o.universe_id
                                    );
                                    if ui.button(label).on_hover_text(tip).clicked() {
                                        self.open_cloud(o.place_id, None, false);
                                        ui.close();
                                    }
                                }
                            }
                        });
                    });
                }
                M::Sub(label, sub) => {
                    ui.menu_button(sub_label(label), |ui| {
                        self.menu_items(ui, sub, chosen);
                    });
                }
            }
        }
    }

    /// The menus' own accelerators (Ctrl+Shift+V, Alt+A, F11…), as actions.
    pub fn menu_shortcut_actions(&mut self, ctx: &egui::Context) -> Vec<&'static str> {
        let mut out = Vec::new();
        ctx.input_mut(|i| {
            // (only a key press can match a shortcut)
            if !i.events.iter().any(|e| matches!(e, egui::Event::Key { .. })) {
                return;
            }
            for &(k, a) in menu_shortcuts() {
                // Clipboard keys come as egui events; Del, F5, F8 and
                // Shift+F5 go through the editor's own paths.
                if matches!(a, "cut" | "copy" | "paste" | "test" | "run" | "stop" | "delete") {
                    continue;
                }
                if i.consume_shortcut(&k) {
                    out.push(a);
                }
            }
        });
        out
    }

    /// File > Studio Settings (Alt+S); keeps the Diagnostics counts current
    /// and writes changed settings.
    pub fn studio_settings_ui(&mut self, ctx: &egui::Context) {
        if self.ui.studio_settings.open {
            let instances = self.game.doc.dom.descendants_of(self.game.doc.dom.root_ref()).count() as i64;
            let (models, players) = match self.game.play.as_ref() {
                Some(p) if p.mode == rostudio_engine::runtime::RunMode::Play => (3, 1),
                Some(_) => (2, 0),
                None => (1, 0),
            };
            crate::studio_settings::set_live([instances, players, models, 0]);
        }
        self.ui.studio_settings.ui(ctx);
        crate::studio_settings::tick();
        rostudio_core::rostudio_settings::tick();
    }

    /// File > About rostudio.
    pub fn about_ui(&mut self, ctx: &egui::Context) {
        if !self.ui.about {
            return;
        }
        let mut open = true;
        egui::Window::new("About Ro-Studio")
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                crate::icons::logo(ui, 32.0);
                ui.label(RichText::new(format!("Ro-Studio {}", env!("CARGO_PKG_VERSION"))).strong());
                ui.label("A native editor for Roblox places. Not made by Roblox.");
                ui.label("Icons: Tabler Icons (MIT). See CREDITS.md.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.link("Discord").clicked() {
                        crate::browser::open_url(ctx, "https://discord.gg/WpWHUzXDsR");
                    }
                    ui.label("·");
                    if ui.link("GitHub").clicked() {
                        crate::browser::open_url(ctx, "https://github.com/ro-stud/Ro-Studio");
                    }
                });
            });
        self.ui.about = open;
    }
}


fn extract_part_rgb(doc: &rostudio_core::doc::Document, node: Ref) -> [f32; 3] {
    match doc.prop(node, "Color") {
        Some(Variant::Color3uint8(rgb)) => [
            rgb.r as f32 / 255.0,
            rgb.g as f32 / 255.0,
            rgb.b as f32 / 255.0,
        ],
        Some(Variant::Color3(rgb)) => [rgb.r, rgb.g, rgb.b],
        Some(Variant::BrickColor(brick)) => {
            let rgb = brick.to_color3uint8();
            [
                rgb.r as f32 / 255.0,
                rgb.g as f32 / 255.0,
                rgb.b as f32 / 255.0,
            ]
        }
        _ => [163.0 / 255.0, 162.0 / 255.0, 165.0 / 255.0],
    }
}

impl Editor {
    fn selected_csg_parts(&self) -> Vec<Ref> {
        let mut eligible = Vec::new();
        for &node in &self.game.doc.selection {
            let ok = self
                .game
                .doc
                .class_of(node)
                .is_some_and(|cls| rostudio_core::doc::is_a(&cls, "BasePart") && cls != "Terrain");
            if ok {
                eligible.push(node);
            }
        }
        eligible
    }

    pub(crate) fn can_csg_combine(&self) -> bool {
        self.selected_csg_parts().len() >= 2
    }

    pub(crate) fn can_csg_negate(&self) -> bool {
        self.selected_csg_parts().into_iter().any(|node| {
            let already_neg = self.game.doc.class_of(node).as_deref() == Some("NegateOperation");
            !already_neg || rostudio_core::mesh::csg_child_data_bytes(&self.game.doc, node).is_some()
        })
    }

    pub(crate) fn can_csg_separate(&self) -> bool {
        self.game.doc.selection.iter().copied().any(|node| {
            let is_part_op = self
                .game
                .doc
                .class_of(node)
                .is_some_and(|cls| rostudio_core::doc::is_a(&cls, "PartOperation"));
            is_part_op && rostudio_core::mesh::csg_child_data_bytes(&self.game.doc, node).is_some()
        })
    }

    fn csg_part_polys(
        &self,
        r: Ref,
    ) -> Result<
        (
            Vec<rostudio_engine::runtime::domains::geometry::csg::Poly>,
            rostudio_core::math::Xform,
        ),
        String,
    > {
        use rostudio_engine::runtime::domains::geometry::csg;
        let doc = &self.game.doc;
        let cls_owned = doc.class_of(r).ok_or_else(|| "Unknown part".to_string())?;
        let cls = cls_owned.as_str();
        let xform = rostudio_core::doc::xform_of(doc, r).ok_or_else(|| "Missing CFrame".to_string())?;
        let extents = rostudio_core::doc::vec3_of(doc.prop(r, "Size")).unwrap_or(glam::Vec3::ONE);
        let rgb = extract_part_rgb(doc, r);

        let shape = match cls {
            "WedgePart" => csg::Shape::Wedge,
            "CornerWedgePart" => csg::Shape::CornerWedge,
            "TrussPart" => csg::Shape::Block,
            _ if rostudio_core::doc::is_a(cls, "Part") => {
                match rostudio_core::doc::enum_u32(doc.prop(r, "Shape")) {
                    Some(0) => csg::Shape::Ball,
                    Some(2) => csg::Shape::Cylinder,
                    Some(3) => csg::Shape::Wedge,
                    Some(4) => csg::Shape::CornerWedge,
                    _ => csg::Shape::Block,
                }
            }
            _ if cls == "MeshPart" || rostudio_core::doc::is_a(cls, "PartOperation") => {
                let is_part_op = rostudio_core::doc::is_a(cls, "PartOperation");
                let asset_key = if is_part_op {
                    rostudio_core::mesh::union_mesh(doc, r).map(|mesh| mesh.id)
                } else {
                    rostudio_core::doc::content_string(doc.prop(r, "MeshId"))
                        .or_else(|| rostudio_core::doc::content_string(doc.prop(r, "MeshContent")))
                };
                match asset_key {
                    Some(key) => {
                        let offset = rostudio_core::mesh_bvh::union_offset(&key);
                        if is_part_op {
                            let colored = rostudio_core::assets::mesh_colored_triangles(&key)
                                .ok_or_else(|| "CSG source mesh not loaded yet".to_string())?;
                            csg::Shape::ColoredMesh(colored, offset)
                        } else {
                            let tris = rostudio_core::assets::mesh_triangles(&key)
                                .ok_or_else(|| "CSG source mesh not loaded yet".to_string())?;
                            csg::Shape::Mesh(tris, offset)
                        }
                    }
                    None => csg::Shape::Block,
                }
            }
            _ => return Err(format!("Unsupported part type: {cls}")),
        };
        Ok((csg::part_polys(&shape, &xform, extents, rgb), xform))
    }

    fn build_csg_instance(
        &self,
        main: Ref,
        class: &str,
        name: &str,
        piece: &rostudio_engine::runtime::domains::geometry::ops::Piece,
        child_data: Vec<u8>,
        negate_tint: bool,
    ) -> rbx_dom_weak::InstanceBuilder {
        const INHERITED_PROPS: &[&str] = &[
            "Anchored",
            "Archivable",
            "CanCollide",
            "CanQuery",
            "CanTouch",
            "CastShadow",
            "CollisionGroup",
            "CollisionGroupId",
            "Color",
            "CustomPhysicalProperties",
            "EnableFluidForces",
            "Locked",
            "Massless",
            "Material",
            "MaterialVariant",
            "MaterialVariantSerialized",
            "Reflectance",
            "RootPriority",
            "Transparency",
            "BackSurface",
            "BottomSurface",
            "FrontSurface",
            "LeftSurface",
            "RightSurface",
            "TopSurface",
        ];
        let mut builder = rbx_dom_weak::InstanceBuilder::new(class).with_name(name);
        if let Some(template) = self.game.doc.dom.get_by_ref(main) {
            for &prop_key in INHERITED_PROPS {
                if let Some(val) = template.properties.get(&rbx_dom_weak::ustr(prop_key)) {
                    builder = builder.with_property(prop_key, val.clone());
                }
            }
        }
        let dims = rbx_dom_weak::types::Vector3::new(piece.size.x, piece.size.y, piece.size.z);
        builder = builder
            .with_property("CFrame", Variant::CFrame(piece.xf.to_cframe()))
            .with_property("Size", Variant::Vector3(dims))
            .with_property("InitialSize", Variant::Vector3(dims))
            .with_property("MeshSize", Variant::Vector3(dims))
            .with_property(
                "MeshData2",
                Variant::SharedString(rbx_dom_weak::types::SharedString::new(piece.blob.clone())),
            )
            .with_property(
                "ChildData2",
                Variant::SharedString(rbx_dom_weak::types::SharedString::new(child_data)),
            )
            .with_property("UsePartColor", Variant::Bool(negate_tint))
            .with_property("TriangleCount", Variant::Int32(piece.tris as i32))
            .with_property(
                "CollisionFidelity",
                Variant::Enum(rbx_dom_weak::types::Enum::from_u32(0)),
            )
            .with_property(
                "RenderFidelity",
                Variant::Enum(rbx_dom_weak::types::Enum::from_u32(0)),
            );
        if negate_tint {
            builder = builder
                .with_property("Transparency", Variant::Float32(0.25))
                .with_property(
                    "Color",
                    Variant::Color3uint8(rbx_dom_weak::types::Color3uint8::new(218, 70, 70)),
                );
        }
        builder
    }

    fn rebind_joints_after_csg(&mut self, replaced: &[Ref], replacement: Ref) {
        let old_set: std::collections::HashSet<Ref> = replaced.iter().copied().collect();
        let mut updates = Vec::new();
        for inst in self.game.doc.dom.descendants() {
            let inst_ref = inst.referent();
            if inst_ref == replacement || old_set.contains(&inst_ref) {
                continue;
            }
            for prop_name in ["Part0", "Part1", "Part0Internal", "Part1Internal"] {
                let key = rbx_dom_weak::ustr(prop_name);
                if let Some(Variant::Ref(bound)) = inst.properties.get(&key) {
                    if old_set.contains(bound) {
                        updates.push((inst_ref, key, Variant::Ref(replacement)));
                    }
                }
            }
        }
        if !updates.is_empty() {
            self.game.doc.set_props("Rebind CSG joints", updates, None);
        }
    }

    /// Combines selected solid parts via CSG Union or Intersect, subtracting any selected `NegateOperation`s.
    pub(crate) fn csg_combine(&mut self, intersect: bool) {
        use rostudio_engine::runtime::domains::geometry::{csg, ops};
        let selected = self.selected_csg_parts();
        if selected.len() < 2 {
            self.warn("Select at least 2 parts to Union or Intersect");
            return;
        }
        let (negatives, solids): (Vec<Ref>, Vec<Ref>) = selected
            .iter()
            .copied()
            .partition(|&node| self.game.doc.class_of(node).as_deref() == Some("NegateOperation"));
        if solids.is_empty() {
            self.warn("Select at least 1 solid part along with NegateOperation(s)");
            return;
        }
        if intersect && solids.len() < 2 {
            self.warn("Select at least 2 solid parts to Intersect");
            return;
        }
        let primary = solids[0];
        let dest_parent = self
            .game
            .doc
            .dom
            .get_by_ref(primary)
            .map(|inst| inst.parent())
            .unwrap_or_else(|| self.game.doc.default_parent());

        let (mut combined_polys, primary_xf) = match self.csg_part_polys(primary) {
            Ok(res) => res,
            Err(err) => return self.error(format!("CSG failed: {err}")),
        };
        for &solid in &solids[1..] {
            let (polys, _) = match self.csg_part_polys(solid) {
                Ok(res) => res,
                Err(err) => return self.error(format!("CSG failed: {err}")),
            };
            combined_polys = if intersect {
                csg::intersect(combined_polys, polys)
            } else {
                csg::union(combined_polys, polys)
            };
        }
        for &neg in &negatives {
            let (polys, _) = match self.csg_part_polys(neg) {
                Ok(res) => res,
                Err(err) => return self.error(format!("CSG failed: {err}")),
            };
            combined_polys = csg::subtract(combined_polys, polys);
        }

        let triangles = csg::triangles(&combined_polys);
        if triangles.is_empty() {
            self.warn("CSG result is empty");
            return;
        }
        let piece = match ops::piece(&triangles, primary_xf.rot) {
            Ok(p) => p,
            Err(err) => return self.error(format!("CSG failed: {err}")),
        };
        let encoded_children = self.game.doc.encode(&selected, false).unwrap_or_default();
        let (op_class, op_name) = if intersect {
            ("IntersectOperation", "Intersection")
        } else {
            ("UnionOperation", "Union")
        };
        let builder = self.build_csg_instance(primary, op_class, op_name, &piece, encoded_children, false);
        let created_ref = self.game.doc.insert(dest_parent, builder);
        self.rebind_joints_after_csg(&selected, created_ref);
        self.game.doc.remove(&selected);
        self.select(vec![created_ref]);
        self.info(format!("Created {op_name} ({} triangles)", piece.tris));
    }

    /// Transforms restored child parts to match a `PartOperation`'s current
    /// `CFrame` and `Size` when the operation was moved, rotated, or resized
    /// after creation.
    fn apply_separate_delta(
        &mut self,
        inserted: &[Ref],
        cur_xf: rostudio_core::math::Xform,
        cur_size: glam::Vec3,
        initial_size: Option<glam::Vec3>,
    ) {
        let doc = &self.game.doc;
        let parts: Vec<(Ref, rostudio_core::math::Xform, glam::Vec3)> = inserted
            .iter()
            .copied()
            .filter_map(|r| {
                let is_bp = doc.class_of(r).is_some_and(|c| rostudio_core::doc::is_a(&c, "BasePart"));
                if !is_bp {
                    return None;
                }
                let xf = rostudio_core::doc::xform_of(doc, r)?;
                let sz = rostudio_core::doc::vec3_of(doc.prop(r, "Size")).unwrap_or(glam::Vec3::ONE);
                Some((r, xf, sz))
            })
            .collect();
        if parts.is_empty() {
            return;
        }
        let orig_rot = parts
            .iter()
            .find(|(r, _, _)| doc.class_of(*r).as_deref() != Some("NegateOperation"))
            .unwrap_or(&parts[0])
            .1
            .rot;
        let inv_orig_rot = orig_rot.transpose();
        let mut lo = glam::Vec3::splat(f32::MAX);
        let mut hi = glam::Vec3::splat(f32::MIN);
        for (_, xf, sz) in &parts {
            let h = *sz * 0.5;
            for sx in [-1.0f32, 1.0] {
                for sy in [-1.0f32, 1.0] {
                    for sz_s in [-1.0f32, 1.0] {
                        let corner = xf.pos + xf.rot * glam::Vec3::new(sx * h.x, sy * h.y, sz_s * h.z);
                        let local = inv_orig_rot * corner;
                        lo = lo.min(local);
                        hi = hi.max(local);
                    }
                }
            }
        }
        let orig_pos = orig_rot * ((lo + hi) * 0.5);
        let orig_ext = initial_size
            .filter(|v| v.is_finite() && v.min_element() > 1e-4)
            .unwrap_or_else(|| (hi - lo).max(glam::Vec3::splat(1e-4)));
        let scale = glam::Vec3::new(
            if orig_ext.x > 1e-4 { cur_size.x / orig_ext.x } else { 1.0 },
            if orig_ext.y > 1e-4 { cur_size.y / orig_ext.y } else { 1.0 },
            if orig_ext.z > 1e-4 { cur_size.z / orig_ext.z } else { 1.0 },
        );
        let moved = (cur_xf.pos - orig_pos).length() > 1e-4;
        let rot_delta = cur_xf.rot * inv_orig_rot;
        let rotated = (rot_delta.x_axis - glam::Vec3::X).length() > 1e-4
            || (rot_delta.y_axis - glam::Vec3::Y).length() > 1e-4
            || (rot_delta.z_axis - glam::Vec3::Z).length() > 1e-4;
        let scaled = (scale - glam::Vec3::ONE).abs().max_element() > 1e-4;
        if !moved && !rotated && !scaled {
            return;
        }
        let mut updates: Vec<(Ref, rbx_dom_weak::Ustr, Variant)> = Vec::new();
        for (r, xf, sz) in parts {
            let rel = inv_orig_rot * (xf.pos - orig_pos);
            let new_xf = rostudio_core::math::Xform {
                pos: cur_xf.pos + cur_xf.rot * (rel * scale),
                rot: rot_delta * xf.rot,
            };
            updates.push((r, rbx_dom_weak::ustr("CFrame"), Variant::CFrame(new_xf.to_cframe())));
            if scaled {
                let ns = (sz * scale).max(glam::Vec3::splat(0.001));
                updates.push((
                    r,
                    rbx_dom_weak::ustr("Size"),
                    Variant::Vector3(rbx_dom_weak::types::Vector3::new(ns.x, ns.y, ns.z)),
                ));
            }
        }
        if !updates.is_empty() {
            self.game.doc.set_props("Transform separated CSG parts", updates, None);
        }
    }

    fn restore_part_operation_children(&mut self, op_ref: Ref, parent: Ref, label: &str) -> Option<Vec<Ref>> {
        let payload = rostudio_core::mesh::csg_child_data_bytes(&self.game.doc, op_ref)?;
        let cur_xf = rostudio_core::doc::xform_of(&self.game.doc, op_ref);
        let cur_size = rostudio_core::doc::vec3_of(self.game.doc.prop(op_ref, "Size"));
        let init_size = rostudio_core::doc::vec3_of(self.game.doc.prop(op_ref, "InitialSize"));
        let pasted = self.game.doc.paste(&payload, parent, label);
        if pasted.is_empty() {
            return None;
        }
        if let (Some(xf), Some(sz)) = (cur_xf, cur_size) {
            self.apply_separate_delta(&pasted, xf, sz, init_size);
        }
        Some(pasted)
    }

    /// Toggles CSG negation on selected parts: wraps solid parts into `NegateOperation`s
    /// and restores existing `NegateOperation`s back to their original child parts.
    pub(crate) fn csg_negate(&mut self) {
        use rostudio_engine::runtime::domains::geometry::{csg, ops};
        let selected = self.selected_csg_parts();
        if selected.is_empty() {
            self.warn("Select at least 1 part to Negate");
            return;
        }
        let mut produced = Vec::new();
        let mut retired = Vec::new();
        for node in selected {
            let parent = self
                .game
                .doc
                .dom
                .get_by_ref(node)
                .map(|inst| inst.parent())
                .unwrap_or_else(|| self.game.doc.default_parent());
            if self.game.doc.class_of(node).as_deref() == Some("NegateOperation") {
                if let Some(restored) = self.restore_part_operation_children(node, parent, "Un-Negate") {
                    produced.extend(restored);
                    retired.push(node);
                }
                continue;
            }
            let (polys, xform) = match self.csg_part_polys(node) {
                Ok(res) => res,
                Err(err) => {
                    self.error(format!("Negate failed: {err}"));
                    continue;
                }
            };
            let triangles = csg::triangles(&polys);
            let piece = match ops::piece(&triangles, xform.rot) {
                Ok(p) => p,
                Err(err) => {
                    self.error(format!("Negate failed: {err}"));
                    continue;
                }
            };
            let encoded = self.game.doc.encode(&[node], false).unwrap_or_default();
            let builder = self.build_csg_instance(
                node,
                "NegateOperation",
                "NegativePart",
                &piece,
                encoded,
                true,
            );
            let neg_ref = self.game.doc.insert(parent, builder);
            produced.push(neg_ref);
            retired.push(node);
        }
        if !retired.is_empty() {
            self.game.doc.remove(&retired);
            self.select(produced);
        }
    }

    /// Restores selected `PartOperation` instances into their archived source parts,
    /// applying any transform or scale delta accrued after creation.
    pub(crate) fn csg_separate(&mut self) {
        let candidates: Vec<(Ref, Ref)> = self
            .game
            .doc
            .selection
            .iter()
            .copied()
            .filter_map(|node| {
                let is_part_op = self
                    .game
                    .doc
                    .class_of(node)
                    .is_some_and(|cls| rostudio_core::doc::is_a(&cls, "PartOperation"));
                if !is_part_op || rostudio_core::mesh::csg_child_data_bytes(&self.game.doc, node).is_none() {
                    return None;
                }
                let parent = self
                    .game
                    .doc
                    .dom
                    .get_by_ref(node)
                    .map(|inst| inst.parent())
                    .unwrap_or_else(|| self.game.doc.default_parent());
                Some((node, parent))
            })
            .collect();
        if candidates.is_empty() {
            self.warn("Selected operation has no child data to separate");
            return;
        }
        let mut restored = Vec::new();
        let mut retired = Vec::new();
        for (op_ref, parent) in candidates {
            if let Some(children) = self.restore_part_operation_children(op_ref, parent, "Separate") {
                restored.extend(children);
                retired.push(op_ref);
            }
        }
        if !retired.is_empty() {
            self.game.doc.remove(&retired);
            self.select(restored);
        }
    }

    /// Creates `WeldConstraint` instances linking the primary selected `BasePart`
    /// to every other selected `BasePart` (`Part0` = primary, `Part1` = secondary,
    /// parented under the primary part) in a single undoable transaction.
    pub fn weld_selected_parts(&mut self) -> Vec<Ref> {
        let mut parts: Vec<Ref> = Vec::new();
        for r in self.selected_parts() {
            if self.game.doc.exists(r) && !parts.contains(&r) {
                parts.push(r);
            }
        }
        if parts.len() < 2 {
            self.warn("Select at least 2 parts to weld");
            return Vec::new();
        }
        let primary = parts[0];
        let primary_name = self
            .game
            .doc
            .dom
            .get_by_ref(primary)
            .map(|i| i.name.clone())
            .unwrap_or_else(|| "Part".to_string());
        let mut welds: Vec<Ref> = Vec::with_capacity(parts.len() - 1);
        let mut created: Vec<(Ref, Ref)> = Vec::with_capacity(parts.len() - 1);
        for &other in &parts[1..] {
            let builder = rbx_dom_weak::InstanceBuilder::new("WeldConstraint")
                .with_name("WeldConstraint")
                .with_property("Part0", Variant::Ref(primary))
                .with_property("Part1", Variant::Ref(other))
                .with_property("Enabled", Variant::Bool(true));
            let w = self.game.doc.dom.insert(primary, builder);
            welds.push(w);
            created.push((w, primary));
        }
        self.game.doc.record_drag("Weld", Vec::new(), created);
        self.select(welds.clone());
        if welds.len() == 1 {
            let other_name = self
                .game
                .doc
                .dom
                .get_by_ref(parts[1])
                .map(|i| i.name.clone())
                .unwrap_or_else(|| "Part".to_string());
            self.info(format!(
                "Welded {other_name} to {primary_name} (1 WeldConstraint)"
            ));
        } else {
            self.info(format!(
                "Welded {} parts to {primary_name} ({} WeldConstraints)",
                welds.len(),
                welds.len()
            ));
        }
        welds
    }

    /// Inserts a physics constraint directly onto the selected parts when the built-in
    /// ConstraintTool plugin is unavailable.
    fn insert_native_constraint(&mut self, class: &str) {
        let parts = self.selected_parts();
        if class == "WeldConstraint" && parts.len() >= 2 {
            self.weld_selected_parts();
            return;
        }
        let Some(&first) = parts.first() else {
            self.warn("Select at least one part to insert a constraint");
            return;
        };
        let second = parts.get(1).copied();
        let builder = if matches!(class, "WeldConstraint" | "NoCollisionConstraint") {
            let mut b = rbx_dom_weak::InstanceBuilder::new(class)
                .with_name(class)
                .with_property("Part0", Variant::Ref(first));
            if let Some(other) = second {
                b = b.with_property("Part1", Variant::Ref(other));
            }
            b
        } else {
            let att0 = self.game.doc.insert(
                first,
                rbx_dom_weak::InstanceBuilder::new("Attachment").with_name("Attachment0"),
            );
            let mut b = rbx_dom_weak::InstanceBuilder::new(class)
                .with_name(class)
                .with_property("Attachment0", Variant::Ref(att0));
            if let Some(other) = second {
                let att1 = self.game.doc.insert(
                    other,
                    rbx_dom_weak::InstanceBuilder::new("Attachment").with_name("Attachment1"),
                );
                b = b.with_property("Attachment1", Variant::Ref(att1));
            }
            b
        };
        let constraint_ref = self.game.doc.insert(first, builder);
        self.select(vec![constraint_ref]);
    }

    /// Sets `WorldPivotData` of selected `Model`s to their descendant bounding-box midpoint
    /// and resets `PivotOffset` on selected `BasePart`s.
    fn center_selected_pivots(&mut self) {
        let identity_cf = rostudio_core::math::Xform {
            pos: glam::Vec3::ZERO,
            rot: glam::Mat3::IDENTITY,
        }
        .to_cframe();
        let mut batch = Vec::new();
        for &node in &self.game.doc.selection {
            let Some(class_name) = self.game.doc.class_of(node) else {
                continue;
            };
            if rostudio_core::doc::is_a(&class_name, "BasePart") {
                batch.push((node, rbx_dom_weak::ustr("PivotOffset"), Variant::CFrame(identity_cf)));
            } else if class_name == "Model" {
                let mut bounds: Option<(glam::Vec3, glam::Vec3)> = None;
                for desc in self.game.doc.dom.descendants_of(node) {
                    if !rostudio_core::doc::is_a(desc.class.as_str(), "BasePart") {
                        continue;
                    }
                    let Some(xf) = rostudio_core::doc::xform_of(&self.game.doc, desc.referent()) else {
                        continue;
                    };
                    let half = rostudio_core::doc::vec3_of(self.game.doc.prop(desc.referent(), "Size"))
                        .unwrap_or(glam::Vec3::ONE)
                        * 0.5;
                    let p_min = xf.pos - half;
                    let p_max = xf.pos + half;
                    bounds = Some(match bounds {
                        Some((lo, hi)) => (lo.min(p_min), hi.max(p_max)),
                        None => (p_min, p_max),
                    });
                }
                if let Some((lo, hi)) = bounds {
                    let pivot_cf = rostudio_core::math::Xform {
                        pos: (lo + hi) * 0.5,
                        rot: glam::Mat3::IDENTITY,
                    }
                    .to_cframe();
                    batch.push((
                        node,
                        rbx_dom_weak::ustr("WorldPivotData"),
                        Variant::OptionalCFrame(Some(pivot_cf)),
                    ));
                }
            }
        }
        if !batch.is_empty() {
            self.game.doc.set_props("Center Pivot", batch, None);
            self.info("Centered pivot on selection");
        }
    }

    /// Saves the first selected instance as an XML template at `<DefaultInstancesDir>/<ClassName>.rbxmx`.
    fn save_default_instance(&mut self) {
        let Some(&node) = self.game.doc.selection.first() else {
            return;
        };
        let Some(class_name) = self.game.doc.class_of(node) else {
            return;
        };
        let target_dir = match crate::studio_settings::get("Studio", "DefaultInstancesDir") {
            Some(crate::studio_settings::Val::Str(custom)) if !custom.is_empty() => {
                std::path::PathBuf::from(custom)
            }
            _ => rostudio_core::paths::data()
                .join("rostudio")
                .join("DefaultInstances"),
        };
        if let Err(err) = std::fs::create_dir_all(&target_dir) {
            return self.error(format!("Save as Default Instance: {err}"));
        }
        let xml_bytes = match self.game.doc.encode(&[node], true) {
            Ok(data) => data,
            Err(err) => return self.error(format!("Save as Default Instance: {err}")),
        };
        let dest_path = target_dir.join(format!("{}.rbxmx", class_name.as_str()));
        match std::fs::write(&dest_path, xml_bytes) {
            Ok(()) => self.info(format!(
                "Saved default {} to {}",
                class_name.as_str(),
                dest_path.display()
            )),
            Err(err) => self.error(format!("Save as Default Instance: {err}")),
        }
    }

    fn script_indent_unit() -> String {
        if crate::studio_settings::flag("Studio", "Indent Using Spaces", false) {
            let cols = (crate::studio_settings::num("Studio", "Tab Width", 4.0).round() as usize)
                .clamp(1, 16);
            " ".repeat(cols)
        } else {
            "\t".to_string()
        }
    }

    fn read_script_text(&self, node: Ref) -> String {
        if let Some(buf) = self.scripts.bufs.get(&node) {
            return buf.text.clone();
        }
        match self.game.doc.prop(node, "Source") {
            Some(Variant::String(text)) => text,
            _ => String::new(),
        }
    }

    fn apply_script_source(&mut self, r: Ref, label: &str, new_src: String) {
        if let Some(buf) = self.scripts.bufs.get_mut(&r) {
            if buf.text == new_src {
                return;
            }
            buf.text = new_src.clone();
        }
        self.game.doc.set_props(
            label,
            vec![(r, rbx_dom_weak::ustr("Source"), Variant::String(new_src))],
            None,
        );
    }

    fn format_active_script(&mut self) {
        let Some(node) = self.active_script_tab() else {
            return;
        };
        let source = self.read_script_text(node);
        let formatted = format_luau_source(&source, &Self::script_indent_unit());
        self.apply_script_source(node, "Format Document", formatted);
    }

    fn indent_active_script(&mut self, unindent: bool) {
        let Some(node) = self.active_script_tab() else {
            return;
        };
        let source = self.read_script_text(node);
        let shifted = indent_luau_source(&source, &Self::script_indent_unit(), unindent);
        let action = if unindent { "Unindent" } else { "Indent" };
        self.apply_script_source(node, action, shifted);
    }

    fn reload_active_script(&mut self) {
        let Some(node) = self.active_script_tab() else {
            return;
        };
        let dom_source = match self.game.doc.prop(node, "Source") {
            Some(Variant::String(text)) => text,
            _ => String::new(),
        };
        if let Some(buf) = self.scripts.bufs.get_mut(&node) {
            buf.text = dom_source;
            buf.error = None;
        }
        self.info("Reloaded script buffer from DataModel");
    }

    fn cycle_script_tab(&mut self, forward: bool) {
        let mut live_tabs: Vec<Ref> = self
            .scripts
            .bufs
            .keys()
            .copied()
            .filter(|&node| self.game.doc.dom.get_by_ref(node).is_some())
            .collect();
        if live_tabs.len() < 2 {
            return;
        }
        live_tabs.sort_by(|lhs, rhs| self.script_title(*lhs).cmp(&self.script_title(*rhs)));
        let active_idx = self
            .active_script_tab()
            .and_then(|cur| live_tabs.iter().position(|&item| item == cur))
            .unwrap_or(0);
        let count = live_tabs.len();
        let target_idx = if forward {
            (active_idx + 1) % count
        } else {
            (active_idx + count - 1) % count
        };
        self.open_script.push(live_tabs[target_idx]);
    }
}

/// Removes quoted string contents and `--` single-line comments from a Luau line
/// so block-indentation analysis only sees executable tokens and delimiters.
fn strip_luau_strings_and_comments(line: &str) -> String {
    let mut cleaned = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut active_quote: Option<char> = None;
    while let Some(ch) = chars.next() {
        if let Some(delim) = active_quote {
            if ch == '\\' {
                let _ = chars.next();
            } else if ch == delim {
                active_quote = None;
            }
            cleaned.push(' ');
            continue;
        }
        if ch == '-' && chars.peek() == Some(&'-') {
            break;
        }
        if matches!(ch, '"' | '\'' | '`') {
            active_quote = Some(ch);
            cleaned.push(' ');
            continue;
        }
        cleaned.push(ch);
    }
    cleaned
}

/// Re-indents Luau source code by tracking block keywords and bracket/parenthesis balance.
pub fn format_luau_source(src: &str, indent_unit: &str) -> String {
    let mut level: usize = 0;
    let mut formatted_lines = Vec::new();
    for raw in src.lines() {
        let body = raw.trim();
        if body.is_empty() {
            formatted_lines.push(String::new());
            continue;
        }
        let stripped = strip_luau_strings_and_comments(body);
        let words: Vec<&str> = stripped
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|w| !w.is_empty())
            .collect();
        let lead_word = words.first().copied().unwrap_or("");
        let lead_delim_close = body.starts_with('}') || body.starts_with(')');
        let dedent_before =
            matches!(lead_word, "end" | "until" | "else" | "elseif") || lead_delim_close;

        if dedent_before {
            level = level.saturating_sub(1);
        }
        let mut line_buf = String::with_capacity(level * indent_unit.len() + body.len());
        for _ in 0..level {
            line_buf.push_str(indent_unit);
        }
        line_buf.push_str(body);
        formatted_lines.push(line_buf);

        let mut delta: isize = 0;
        for (pos, &word) in words.iter().enumerate() {
            match word {
                "function" | "then" | "do" | "repeat" => delta += 1,
                "else" if pos > 0 || dedent_before => delta += 1,
                "end" | "until" if !(pos == 0 && dedent_before) => delta -= 1,
                _ => {}
            }
        }
        let mut skip_first_close = lead_delim_close;
        for ch in stripped.chars() {
            match ch {
                '{' | '(' => delta += 1,
                '}' | ')' => {
                    if skip_first_close {
                        skip_first_close = false;
                    } else {
                        delta -= 1;
                    }
                }
                _ => {}
            }
        }
        if delta >= 0 {
            level = level.saturating_add(delta as usize);
        } else {
            level = level.saturating_sub((-delta) as usize);
        }
    }
    let mut result = formatted_lines.join("\n");
    if src.ends_with('\n') && !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// Adds or removes one `indent_unit` of leading indentation on every non-blank line.
pub fn indent_luau_source(src: &str, indent_unit: &str, unindent: bool) -> String {
    let max_spaces = indent_unit.len().max(1);
    let mut shifted = Vec::new();
    for line in src.lines() {
        if line.trim().is_empty() {
            shifted.push(String::new());
            continue;
        }
        if !unindent {
            shifted.push(format!("{indent_unit}{line}"));
        } else if let Some(tail) = line
            .strip_prefix(indent_unit)
            .or_else(|| line.strip_prefix('\t'))
        {
            shifted.push(tail.to_string());
        } else {
            let leading_spaces = line
                .bytes()
                .take_while(|&b| b == b' ')
                .count()
                .min(max_spaces);
            shifted.push(line[leading_spaces..].to_string());
        }
    }
    let mut result = shifted.join("\n");
    if src.ends_with('\n') && !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

fn selection_export_stem(
    doc: &rostudio_core::doc::Document,
    sel: &[rbx_dom_weak::types::Ref],
) -> String {
    let base_name = sel
        .first()
        .and_then(|&node| doc.dom.get_by_ref(node))
        .map(|inst| inst.name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or("selection");
    let sanitized: String = base_name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == ' ' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        "selection".to_string()
    } else {
        trimmed.to_string()
    }
}

impl Editor {
    fn launch_selection_export(&mut self, is_glb: bool) {
        use crate::file_dialog::{Kind, Purpose, Request};
        let sel = self.game.doc.selection.clone();
        if sel.is_empty() {
            let ext = if is_glb { ".glb" } else { ".obj" };
            self.warn(format!("Select one or more objects to export as {ext}."));
            return;
        }
        if !crate::export_3d::selection_has_parts(&self.game.doc, &self.game.scene, &sel) {
            self.warn("Nothing to export (no 3D parts in selection)");
            return;
        }
        let stem = selection_export_stem(&self.game.doc, &sel);
        if is_glb {
            let default_name = format!("{stem}.glb");
            let req = Request::export_glb("Export Selection as .glb", &default_name);
            self.dialogs.start(Purpose::ExportGltf(sel), req, Kind::SaveFile);
        } else {
            let default_name = format!("{stem}.obj");
            let req = Request::export_obj("Export Selection as .obj", &default_name);
            self.dialogs.start(Purpose::ExportObj(sel), req, Kind::SaveFile);
        }
    }

    /// Prompts for a save location to export the selected instances and descendants as Wavefront `.obj`.
    pub fn export_selection_obj(&mut self) {
        self.launch_selection_export(false);
    }

    /// Prompts for a save location to export the selected instances and descendants as glTF 2.0 `.glb`.
    pub fn export_selection_glb(&mut self) {
        self.launch_selection_export(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luau_formatter_indents_blocks_and_tables() {
        let raw = "local function greet(name)\nif name then\nprint(\"end then\")\nelse\nprint(\"hi\")\nend\nend\n";
        let expected = "local function greet(name)\n\tif name then\n\t\tprint(\"end then\")\n\telse\n\t\tprint(\"hi\")\n\tend\nend\n";
        assert_eq!(format_luau_source(raw, "\t"), expected);
    }

    #[test]
    fn luau_indent_and_unindent_roundtrip() {
        let raw = "local x = 1\n\nprint(x)\n";
        let indented = indent_luau_source(raw, "    ", false);
        assert_eq!(indented, "    local x = 1\n\n    print(x)\n");
        let unindented = indent_luau_source(&indented, "    ", true);
        assert_eq!(unindented, raw);
    }

    #[test]
    fn csg_separate_child_data_and_union_mesh_fallback() {
        use rbx_dom_weak::{InstanceBuilder, WeakDom};
        use rbx_dom_weak::types::{BinaryString, ContentId, SharedString};

        let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
        let root = dom.root_ref();
        let ws = dom.insert(root, InstanceBuilder::new("Workspace"));
        let p1 = dom.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("PartA")
                .with_property("Size", Variant::Vector3(rbx_dom_weak::types::Vector3::new(4.0, 2.0, 2.0))),
        );
        let doc_tmp = rostudio_core::doc::Document::from_play_dom(dom, "sep-test".into());
        let child_rbxm = doc_tmp.encode(&[p1], false).expect("encode child");

        let mut dom2 = WeakDom::new(InstanceBuilder::new("DataModel"));
        let root2 = dom2.root_ref();
        let ws2 = dom2.insert(root2, InstanceBuilder::new("Workspace"));
        let u = dom2.insert(
            ws2,
            InstanceBuilder::new("UnionOperation")
                .with_property("ChildData", Variant::BinaryString(BinaryString::from(child_rbxm.clone())))
                .with_property("MeshData2", Variant::SharedString(SharedString::new(b"CSGKmissing".to_vec())))
                .with_property("AssetId", Variant::ContentId(ContentId::from("rbxassetid://1234567")))
                .with_property("UsePartColor", Variant::Bool(true)),
        );
        let doc2 = rostudio_core::doc::Document::from_play_dom(dom2, "sep-test-2".into());
        assert_eq!(rostudio_core::mesh::csg_child_data_bytes(&doc2, u), Some(child_rbxm));
        let ma = rostudio_core::mesh::union_mesh(&doc2, u).expect("union_mesh fallback");
        assert_eq!(ma.id, "rbxassetid://1234567#partcolor");
    }
}
