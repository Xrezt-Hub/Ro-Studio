//! Studio's top row (run type, Play / Pause / Stop, the ribbon tabs, the
//! account) and the ribbon tabs' buttons, as in an offline Studio
//! (checks/ui/studio/ribbon-*.png).

use egui::{Color32, Rect, Sense, Vec2};

use crate::app::{Editor, Tool};
use crate::studio_ui::{run_type_key, tab_rect_key, RibbonTab, RunType};
use crate::studio_ui::theme;

/// The dragger settings drop-down's popup id (the `dragger_menu` action opens it).
pub(crate) const DRAGGER_MENU_ID: &str = "dragger_menu";
/// Model > Constraint drop-down's popup id (the `constraint_menu` action opens it).
pub(crate) const CONSTRAINT_MENU_ID: &str = "constraint_menu";

fn divider(ui: &mut egui::Ui) {
    let pal = theme::current();
    ui.add_space(4.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(1.0, 46.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, pal.divider);
    ui.add_space(4.0);
}

fn ribbon_button_impl(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    active: bool,
    enabled: bool,
    has_chevron: bool,
) -> egui::Response {
    let pal = theme::current();
    let font = egui::FontId::proportional(11.5);
    let col = if !enabled { pal.text_dim } else { pal.text };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, col);
    let gsz = galley.size();
    let chev_w = if has_chevron { 10.0 } else { 0.0 };
    let min_w = if has_chevron { 62.0 } else { 54.0 };
    let w = (gsz.x + 14.0 + chev_w).max(min_w);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 50.0), sense);
    let p = ui.painter();
    let content_cx = r.left() + (r.width() - chev_w) * 0.5;
    let icon_r = Rect::from_center_size(egui::pos2(content_cx, r.center().y - 8.0), Vec2::splat(24.0));
    let pill_r = r.shrink(1.0);
    let pill_radius = egui::CornerRadius::same(7);
    if active {
        p.rect_filled(pill_r, pill_radius, pal.tab_active);
        p.rect_stroke(pill_r, pill_radius, egui::Stroke::new(1.0, pal.border_strong), egui::StrokeKind::Inside);
    } else if enabled && resp.hovered() {
        p.rect_filled(pill_r, pill_radius, pal.hover);
    }
    let icon_color = ribbon_icon_color(icon, &pal);
    let icon_color = if enabled { icon_color } else { icon_color.gamma_multiply(0.55) };
    rostudio_engine::ti::paint(p, icon_r, icon, icon_color);
    p.galley(egui::pos2(content_cx - gsz.x * 0.5, r.max.y - 7.0 - gsz.y * 0.5), galley, col);
    resp
}

/// Studio's ribbon button: a 24-px icon over an 11-px label.
pub fn ribbon_button(ui: &mut egui::Ui, icon: &str, label: &str, active: bool, enabled: bool) -> egui::Response {
    ribbon_button_impl(ui, icon, label, active, enabled, false)
}

/// Ribbon button reserving extra right space so an overlaid dropdown chevron never collides with the icon or label.
fn ribbon_dropdown_button(ui: &mut egui::Ui, icon: &str, label: &str, active: bool, enabled: bool) -> egui::Response {
    ribbon_button_impl(ui, icon, label, active, enabled, true)
}

/// Palette audited against ../checks/ui/studio/ribbon-{Home,Model,Avatar,UI,Script,Plugins}.png.
/// Neutral tools follow the active theme's foreground text; disabled icons retain their hue at reduced brightness.
fn ribbon_icon_color(icon: &str, pal: &theme::ThemePalette) -> Color32 {
    let rgb = match icon {
        "rs-assistant" => {
            if pal.is_light { [124, 58, 237] } else { [178, 146, 255] }
        }
        "sparkles" => {
            if pal.is_light { [124, 58, 237] } else { [0xC4, 0xA7, 0xFF] }
        }
        "cube" | "circle-dot" | "link" | "link-plus" | "layers-union" | "layers-subtract" | "layers-intersect" | "layers-off" => {
            if pal.is_light { [124, 58, 237] } else { [183, 135, 242] }
        }
        "mountain" | "arrows-maximize" | "rs-windowed" | "puzzle" => {
            if pal.is_light { [13, 148, 136] } else { [89, 210, 190] }
        }
        "user-plus" | "user-cog" | "accessible" | "hanger" | "shirt" | "checklist" |
        "movie" | "chart-line" => {
            if pal.is_light { [217, 119, 6] } else { [255, 160, 35] }
        }
        "app-window" | "square" | "typography" | "click" | "forms" | "border-corner-rounded" |
        "layout-list" | "aspect-ratio" | "layout-grid" => {
            if pal.is_light { [219, 39, 119] } else { [229, 126, 174] }
        }
        "file-code" | "indent-increase" | "search" | "list-numbers" | "terminal-2" |
        "terminal" | "point" | "stack-2" | "chart-bar" | "activity" => {
            if pal.is_light { [101, 163, 13] } else { [190, 218, 86] }
        }
        _ => return pal.text,
    };
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

/// A top-row icon button with unified 28x26 sizing, 6px corner radius, and optional active pill styling.
fn top_icon_toggle(ui: &mut egui::Ui, icon: &str, color: Color32, enabled: bool, active: bool) -> egui::Response {
    let pal = theme::current();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 26.0), sense);
    let radius = egui::CornerRadius::same(6);
    if active && enabled {
        ui.painter().rect_filled(r, radius, pal.tab_active);
        ui.painter().rect_stroke(
            r,
            radius,
            egui::Stroke::new(1.0, pal.border_strong),
            egui::StrokeKind::Inside,
        );
    } else if enabled && resp.hovered() {
        ui.painter().rect_filled(r, radius, pal.hover);
    }
    let col = if enabled { color } else { color.gamma_multiply(0.35) };
    let icon_r = Rect::from_center_size(r.center(), Vec2::splat(16.0));
    rostudio_engine::ti::paint(ui.painter(), icon_r, icon, col);
    resp
}

/// A top-row icon button (Play, Pause, Stop, Collaborate…).
fn top_icon(ui: &mut egui::Ui, icon: &str, color: Color32, enabled: bool) -> egui::Response {
    top_icon_toggle(ui, icon, color, enabled, false)
}

fn tool_key(t: Tool) -> &'static str {
    match t {
        Tool::None => "tool.none",
        Tool::Transform => "tool.transform",
        Tool::Select => "tool.select",
        Tool::Move => "tool.move",
        Tool::Scale => "tool.scale",
        Tool::Rotate => "tool.rotate",
    }
}

/// Constructs a horizontal slice within `row` spanning `[x_min, x_max]`.
#[inline]
fn horizontal_slice(row: Rect, x_min: f32, x_max: f32) -> Rect {
    let lo = x_min.min(x_max);
    let hi = x_max.max(lo);
    Rect::from_min_max(egui::pos2(lo, row.min.y), egui::pos2(hi, row.max.y))
}

/// Computes non-overlapping left-bound and right-cluster rectangles for the
/// top studio bar, preserving `gap` clearance and a narrow-width center reserve.
pub(crate) fn top_bar_right_and_left_bounds(full: Rect, raw_right_w: f32, gap: f32) -> (Rect, Rect) {
    let total_w = full.width();
    let is_compact = total_w < 560.0;
    let max_right_share = if is_compact {
        (total_w * 0.38).max(96.0)
    } else {
        (total_w * 0.50).max(120.0)
    };
    let clamped_right_w = raw_right_w.min(max_right_share).min(total_w);
    let right_x0 = (full.max.x - clamped_right_w).max(full.min.x);
    let right_zone = horizontal_slice(full, right_x0, full.max.x);

    let center_allowance = if is_compact { 36.0 + gap } else { 0.0 };
    let left_x1 = (right_zone.min.x - gap - center_allowance).max(full.min.x);
    let left_bound = horizontal_slice(full, full.min.x, left_x1);
    (left_bound, right_zone)
}

/// Computes the center zone rectangle between `left_end` and `right_rect`,
/// maintaining at least `gap` clearance on each side whenever non-empty.
pub(crate) fn top_bar_center_rect(full: Rect, left_end: f32, right_rect: Rect, gap: f32) -> Rect {
    let max_left = (right_rect.min.x - gap).max(full.min.x);
    let anchored_left = left_end.clamp(full.min.x, max_left);
    let x0 = (anchored_left + gap).min(right_rect.min.x);
    let x1 = (right_rect.min.x - gap).max(x0);
    horizontal_slice(full, x0, x1)
}

/// Per-DPI cached tab label widths for the top studio bar so steady-state
/// frames avoid re-measuring static tab labels.
#[derive(Clone, Copy)]
struct TabStripMetrics {
    scale_bits: u32,
    widths: [f32; 6],
}

impl TabStripMetrics {
    fn resolve(ui: &mut egui::Ui, label_color: Color32) -> Self {
        let scale_bits = ui.ctx().pixels_per_point().to_bits();
        let cache_key = egui::Id::new("studio_top_bar_text_widths");
        if let Some(hit) = ui.ctx().data(|store| store.get_temp::<Self>(cache_key)) {
            if hit.scale_bits == scale_bits {
                return hit;
            }
        }
        let font = egui::FontId::proportional(13.0);
        let widths = ui.fonts_mut(|fonts| {
            std::array::from_fn(|idx| {
                let text = RibbonTab::ALL[idx].label().to_owned();
                let measured = fonts.layout_no_wrap(text, font.clone(), label_color).size().x;
                (measured + 18.0).clamp(44.0, 76.0)
            })
        });
        let fresh = Self { scale_bits, widths };
        ui.ctx().data_mut(|store| store.insert_temp(cache_key, fresh));
        fresh
    }

    fn expanded_strip_width(&self) -> f32 {
        // 6 tab pills + quick-add (26px) + collapse toggle (26px) + 7 gaps (5px each).
        self.widths.iter().sum::<f32>() + 52.0 + 35.0
    }
}

/// Horizontal width required by the collapsed top-row quick-action strip for `tab`.
fn compact_action_strip_width(tab: RibbonTab) -> f32 {
    let icon_slots: usize = match tab {
        RibbonTab::Home | RibbonTab::Model | RibbonTab::Avatar => 10,
        RibbonTab::Ui => 8,
        RibbonTab::Script => 7,
        RibbonTab::Plugins => 5,
    };
    let gaps = icon_slots.saturating_sub(1);
    (icon_slots as f32) * 28.0 + (gaps as f32) * 4.0
}

struct ConstraintEntry {
    class_name: &'static str,
    label: &'static str,
}

const FALLBACK_CONSTRAINTS: &[ConstraintEntry] = &[
    ConstraintEntry { class_name: "WeldConstraint", label: "Weld" },
    ConstraintEntry { class_name: "HingeConstraint", label: "Hinge" },
    ConstraintEntry { class_name: "SpringConstraint", label: "Spring" },
    ConstraintEntry { class_name: "RopeConstraint", label: "Rope" },
    ConstraintEntry { class_name: "RodConstraint", label: "Rod" },
    ConstraintEntry { class_name: "BallSocketConstraint", label: "Ball in Socket" },
    ConstraintEntry { class_name: "PrismaticConstraint", label: "Prismatic" },
    ConstraintEntry { class_name: "CylindricalConstraint", label: "Cylindrical" },
    ConstraintEntry { class_name: "RigidConstraint", label: "Rigid" },
    ConstraintEntry { class_name: "AlignPosition", label: "Align Position" },
    ConstraintEntry { class_name: "AlignOrientation", label: "Align Orientation" },
    ConstraintEntry { class_name: "LinearVelocity", label: "Linear Velocity" },
    ConstraintEntry { class_name: "AngularVelocity", label: "Angular Velocity" },
    ConstraintEntry { class_name: "VectorForce", label: "Vector Force" },
    ConstraintEntry { class_name: "NoCollisionConstraint", label: "No Collision" },
];

fn paint_fallback_constraint_menu(
    anchor: &egui::Response,
    popup_id: egui::Id,
    min_w: f32,
    act: &mut Option<String>,
) {
    egui::Popup::menu(anchor)
        .id(popup_id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(min_w);
            for item in FALLBACK_CONSTRAINTS {
                if ui.selectable_label(false, item.label).clicked() {
                    *act = Some(format!("constraint:{}", item.class_name));
                    ui.close();
                }
            }
        });
}

#[derive(Clone, Copy)]
struct AnchorPreset {
    tag: &'static str,
    coords: &'static str,
    x: f32,
    y: f32,
}

const ANCHOR_GRID: [[AnchorPreset; 3]; 3] = [
    [
        AnchorPreset { tag: "TL", coords: "(0, 0)", x: 0.0, y: 0.0 },
        AnchorPreset { tag: "TC", coords: "(0.5, 0)", x: 0.5, y: 0.0 },
        AnchorPreset { tag: "TR", coords: "(1, 0)", x: 1.0, y: 0.0 },
    ],
    [
        AnchorPreset { tag: "ML", coords: "(0, 0.5)", x: 0.0, y: 0.5 },
        AnchorPreset { tag: "C", coords: "(0.5, 0.5)", x: 0.5, y: 0.5 },
        AnchorPreset { tag: "MR", coords: "(1, 0.5)", x: 1.0, y: 0.5 },
    ],
    [
        AnchorPreset { tag: "BL", coords: "(0, 1)", x: 0.0, y: 1.0 },
        AnchorPreset { tag: "BC", coords: "(0.5, 1)", x: 0.5, y: 1.0 },
        AnchorPreset { tag: "BR", coords: "(1, 1)", x: 1.0, y: 1.0 },
    ],
];

enum GuiAlignOp {
    Anchor(f32, f32),
    Center,
    Fill,
}

fn paint_anchor_tile(
    ui: &mut egui::Ui,
    preset: AnchorPreset,
    current: Option<(f32, f32)>,
    interactive: bool,
    pal: &theme::ThemePalette,
) -> bool {
    let is_active = current.is_some_and(|(cx, cy)| {
        (cx - preset.x).abs() < 0.01 && (cy - preset.y).abs() < 0.01
    });
    let sense = if interactive { Sense::click() } else { Sense::hover() };
    let (tile, resp) = ui.allocate_exact_size(Vec2::new(58.0, 38.0), sense);
    let fill = if is_active {
        pal.selection
    } else if interactive && resp.hovered() {
        pal.hover
    } else {
        pal.pill_bg
    };
    let border = if is_active { pal.accent } else { pal.border };
    let painter = ui.painter();
    painter.rect_filled(tile, 6.0, fill);
    painter.rect_stroke(tile, 6.0, egui::Stroke::new(1.0, border), egui::StrokeKind::Inside);

    let title_color = if !interactive {
        pal.text_dim
    } else if is_active {
        pal.selection_text
    } else {
        pal.text
    };
    let sub_color = if is_active { pal.selection_text } else { pal.text_muted };
    painter.text(
        egui::pos2(tile.center().x, tile.min.y + 13.0),
        egui::Align2::CENTER_CENTER,
        preset.tag,
        egui::FontId::proportional(12.0),
        title_color,
    );
    painter.text(
        egui::pos2(tile.center().x, tile.max.y - 10.0),
        egui::Align2::CENTER_CENTER,
        preset.coords,
        egui::FontId::proportional(9.5),
        sub_color,
    );
    resp.on_hover_text(format!("{} {}", preset.tag, preset.coords)).clicked() && interactive
}

fn paint_class_picker_menu(
    ui: &mut egui::Ui,
    classes: &[&str],
    pal: &theme::ThemePalette,
    act: &mut Option<String>,
) {
    ui.set_min_width(156.0);
    for &class_name in classes {
        let row_w = ui.available_width().max(156.0);
        let (row_rect, row_resp) = ui.allocate_exact_size(Vec2::new(row_w, 28.0), Sense::click());
        if row_resp.hovered() {
            ui.painter().rect_filled(row_rect, 4.0, pal.hover);
        }
        let glyph_rect = Rect::from_center_size(
            egui::pos2(row_rect.left() + 14.0, row_rect.center().y),
            Vec2::splat(16.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(glyph_rect), |ui| {
            crate::icons::class_icon(ui, class_name, 16.0);
        });
        ui.painter().text(
            egui::pos2(row_rect.left() + 28.0, row_rect.center().y),
            egui::Align2::LEFT_CENTER,
            class_name,
            egui::FontId::proportional(13.0),
            pal.text,
        );
        if row_resp.clicked() {
            *act = Some(format!("class:{class_name}"));
            ui.close();
        }
    }
}

/// Vertical rail sizing calculations for floating viewport toolbars.
struct RailGeometry {
    needs_scroll: bool,
    scroll_max_h: f32,
    outer_h: f32,
}

impl RailGeometry {
    const BTN_SIZE: f32 = 34.0;
    const GAP: f32 = 4.0;
    const SEP_H: f32 = 5.0;
    const FRAME_PAD: f32 = 8.0;
    const OUTER_W: f32 = 42.0;

    fn compute(buttons: usize, separators: usize, max_outer_h: f32) -> Self {
        let slots = buttons + separators;
        let content_h = (buttons as f32) * Self::BTN_SIZE
            + (separators as f32) * Self::SEP_H
            + (slots.saturating_sub(1) as f32) * Self::GAP;
        let avail_inner = (max_outer_h - Self::FRAME_PAD).max(Self::BTN_SIZE);
        let needs_scroll = content_h > avail_inner + 0.5;
        let step = Self::BTN_SIZE + Self::GAP;
        let snapped_rows = ((avail_inner + Self::GAP) / step).floor().max(1.0);
        let scroll_max_h = (snapped_rows * step - Self::GAP).max(Self::BTN_SIZE);
        let inner_h = if needs_scroll { scroll_max_h } else { content_h };
        Self {
            needs_scroll,
            scroll_max_h,
            outer_h: inner_h + Self::FRAME_PAD,
        }
    }
}

impl Editor {
    /// Under the menus: run type, Play / Pause / Stop, the ribbon tabs in
    /// the middle, the account at the right (Studio's layout).
    ///
    /// Strictly partitioned into 3 non-overlapping horizontal zones:
    /// `[left_rect | center_rect | right_rect]`, each clipped to its own rect so
    /// tabs (including `Plugins`) can never overlap `File Sync` or left controls.
    pub fn studio_top_row(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current();
        let mode = self.game.play.as_ref().map(|p| p.mode).or_else(|| self.game.starting_play_mode());
        let (row_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().max(1.0), 30.0), Sense::hover());
        let full = row_rect;
        let compact_right = full.width() < 980.0;

        // ── Measure Zone 3 (Right Cluster) using cached static widths ─────────
        let top_ctx = ui.ctx().clone();
        let strip_metrics = TabStripMetrics::resolve(ui, pal.text);
        let right_spacing = 6.0;
        let icon_count: f32 = if self.game.doc.cloud.is_some() { 5.0 } else { 4.0 };
        let raw_right_w = 28.0 * icon_count + 26.0 + right_spacing * icon_count + 12.0;
        let (left_max_rect, right_rect) = top_bar_right_and_left_bounds(full, raw_right_w, 8.0);
        let left_limit_x = left_max_rect.max.x;

        // Cached per-tab widths for Zone 2 (script icon strip when scripting, or collapsed quick-actions, or 6 ribbon tabs).
        let effective_collapsed = self.ui.effective_ribbon_collapsed();
        let active_script_ref = self.ui.active_script_ref;
        let show_script_top_bar = active_script_ref.is_some() && effective_collapsed;
        let tab_font = egui::FontId::proportional(13.0);
        let tab_widths = strip_metrics.widths;
        let tabs_total: f32 = if show_script_top_bar {
            self.script_top_bar_width() + 9.0 + 28.0 + 5.0
        } else if effective_collapsed {
            compact_action_strip_width(self.ui.tab)
        } else {
            strip_metrics.expanded_strip_width()
        };

        // ── Zone 1: Left Cluster (Run type, Play/Pause/Stop, Device, Plugin Mode) ──
        let mut left_end = full.min.x;

        ui.scope_builder(egui::UiBuilder::new().max_rect(left_max_rect), |ui| {
            ui.set_clip_rect(left_max_rect.intersect(ui.clip_rect()));
            let resp = ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);
                let mut picked = None;
                let combo_w = if compact_right { 68.0 } else { 80.0 };
                let resp = ui
                    .scope(|ui| {
                        let r = egui::CornerRadius::same(6);
                        let w = &mut ui.visuals_mut().widgets;
                        w.inactive.corner_radius = r;
                        w.hovered.corner_radius = r;
                        w.active.corner_radius = r;
                        w.open.corner_radius = r;
                        ui.spacing_mut().interact_size.y = 26.0;
                        ui.spacing_mut().button_padding = egui::vec2(8.0, 4.0);
                        egui::ComboBox::from_id_salt("run_type")
                            .width(combo_w)
                            .selected_text(self.ui.run_type.label())
                            .show_ui(ui, |ui| {
                                for t in RunType::ALL {
                                    let b = egui::Button::selectable(self.ui.run_type == t, t.label());
                                    let r = ui.add_enabled(t.available(), b);
                                    self.ui_rects.insert(run_type_key(t), r.rect);
                                    if r.clicked() {
                                        picked = Some(t);
                                    }
                                }
                            })
                            .response
                    })
                    .inner;
                self.ui_rects.insert("test.type", resp.rect);
                if let Some(t) = picked {
                    self.ui.run_type = t;
                }
                if mode.is_none() && self.ui.run_type == RunType::ServerClients {
                    let current_players = self.ui.server_client_count.clamp(1, 4);
                    let player_label = |n: u8| {
                        if n == 1 {
                            "1 Player".to_string()
                        } else {
                            format!("{n} Players")
                        }
                    };
                    let combo_text = if compact_right {
                        format!("{current_players}P")
                    } else {
                        player_label(current_players)
                    };
                    let mut chosen_players = None;
                    ui.scope(|ui| {
                        let r = egui::CornerRadius::same(6);
                        let w = &mut ui.visuals_mut().widgets;
                        w.inactive.corner_radius = r;
                        w.hovered.corner_radius = r;
                        w.active.corner_radius = r;
                        w.open.corner_radius = r;
                        ui.spacing_mut().interact_size.y = 26.0;
                        ui.spacing_mut().button_padding = egui::vec2(6.0, 4.0);
                        egui::ComboBox::from_id_salt("server_client_count")
                            .width(if compact_right { 38.0 } else { 78.0 })
                            .selected_text(combo_text)
                            .show_ui(ui, |ui| {
                                for count in 1u8..=4 {
                                    if ui
                                        .selectable_label(current_players == count, player_label(count))
                                        .clicked()
                                    {
                                        chosen_players = Some(count);
                                    }
                                }
                            })
                            .response
                    })
                    .inner
                    .on_hover_text("Simulated client count for Server & Clients");
                    if let Some(count) = chosen_players {
                        self.ui.server_client_count = count;
                    }
                }
                let play_tip = self.ui.run_type.label().to_string();
                let resp = top_icon(ui, "player-play-filled", pal.accent, mode.is_none()).on_hover_text(play_tip);
                self.ui_rects.insert("test.play", resp.rect);
                if mode.is_none() && resp.clicked() {
                    self.start_run(self.ui.run_type);
                }
                let resp = top_icon(ui, "player-pause-filled", pal.text, false).on_hover_text("Pause: not in Ro-Studio yet");
                self.ui_rects.insert("test.pause", resp.rect);
                let resp = top_icon(ui, "player-stop-filled", pal.danger, mode.is_some())
                    .on_hover_text("Stop");
                self.ui_rects.insert("test.stop", resp.rect);
                if mode.is_some() && resp.clicked() {
                    self.stop_play();
                }
                if mode == Some(rostudio_engine::runtime::RunMode::Play) {
                    use rostudio_player::PlayViewTarget;
                    let current_target = self
                        .game
                        .pending_play_view_target()
                        .or_else(|| self.game.play_view_target())
                        .unwrap_or(PlayViewTarget::Client(0));
                    let total_clients = self.game.play_client_count().max(1);
                    let compact_pills = compact_right || cfg!(target_os = "android");
                    let mut next_target: Option<PlayViewTarget> = None;

                    ui.add_space(2.0);
                    let (sep_rect, _) = ui.allocate_exact_size(Vec2::new(1.0, 16.0), Sense::hover());
                    ui.painter().rect_filled(sep_rect, 0.0, pal.divider);
                    ui.add_space(2.0);

                    let paint_pill = |ui: &mut egui::Ui, caption: &str, tooltip: &str, active: bool| -> egui::Response {
                        let font = egui::FontId::proportional(if compact_pills { 11.0 } else { 11.5 });
                        let fg = if active { pal.text_on_accent } else { pal.text };
                        let text_galley = ui.painter().layout_no_wrap(caption.to_owned(), font, fg);
                        let h_pad = if compact_pills { 5.0 } else { 7.0 };
                        let min_w = if cfg!(target_os = "android") { 34.0_f32 } else { 0.0 };
                        let height = if cfg!(target_os = "android") { 28.0_f32 } else { 22.0 };
                        let (rect, resp) = ui.allocate_exact_size(
                            Vec2::new((text_galley.size().x + h_pad * 2.0).max(min_w), height),
                            Sense::click(),
                        );
                        let fill = if active {
                            pal.accent
                        } else if resp.hovered() {
                            pal.pill_hover
                        } else {
                            pal.pill_bg
                        };
                        let border = if active { pal.accent } else { pal.border };
                        ui.painter().rect_filled(rect, 4.0, fill);
                        ui.painter().rect_stroke(
                            rect,
                            4.0,
                            egui::Stroke::new(1.0, border),
                            egui::StrokeKind::Inside,
                        );
                        let text_origin = rect.center() - text_galley.size() * 0.5;
                        ui.painter().galley(text_origin, text_galley, fg);
                        resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tooltip)
                    };

                    // Build the ordered list of selectable playtest targets: Server followed by Client 1..N.
                    let mut targets: Vec<(PlayViewTarget, String, String)> = Vec::with_capacity(total_clients + 1);
                    targets.push((
                        PlayViewTarget::Server,
                        if total_clients > 1 && compact_pills { "Srv".into() } else { "Server".into() },
                        "Switch viewport and Explorer to Server".into(),
                    ));
                    for idx in 0..total_clients {
                        let ordinal = idx + 1;
                        let caption = match (total_clients <= 1, compact_pills) {
                            (true, true) => "C1".to_string(),
                            (true, false) => "Client".to_string(),
                            (false, true) => format!("C{ordinal}"),
                            (false, false) => format!("Client {ordinal}"),
                        };
                        let tooltip = if total_clients <= 1 {
                            "Switch viewport and Explorer to Client".to_string()
                        } else {
                            format!("Switch viewport and Explorer to Client {ordinal}")
                        };
                        targets.push((PlayViewTarget::Client(idx), caption, tooltip));
                    }

                    for (target, caption, tooltip) in &targets {
                        let resp = paint_pill(ui, caption, tooltip, current_target == *target);
                        if resp.clicked() && current_target != *target {
                            next_target = Some(*target);
                        }
                    }

                    if self.game.play_server_authority() {
                        let caption = if compact_pills { "Auth" } else { "Server Auth" };
                        let galley = ui.painter().layout_no_wrap(
                            caption.to_owned(),
                            egui::FontId::proportional(10.5),
                            pal.success,
                        );
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 10.0, 20.0), Sense::hover());
                        ui.painter().rect_filled(rect, 4.0, pal.success.gamma_multiply(0.14));
                        ui.painter().rect_stroke(
                            rect,
                            4.0,
                            egui::Stroke::new(1.0, pal.success.gamma_multiply(0.45)),
                            egui::StrokeKind::Inside,
                        );
                        ui.painter().galley(rect.center() - galley.size() * 0.5, galley, pal.success);
                        resp.on_hover_text("Server Authority is active for this playtest");
                    }

                    let can_spawn = self.game.can_add_play_client();
                    let add_caption = if compact_pills { "+" } else { "+ Client" };
                    let add_tooltip = if can_spawn {
                        "Spawn an additional simulated local client (up to 4)"
                    } else {
                        "Maximum of 4 simulated local clients reached"
                    };
                    let add_btn = ui
                        .add_enabled_ui(can_spawn, |ui| paint_pill(ui, add_caption, add_tooltip, false))
                        .inner;
                    if can_spawn && add_btn.clicked() {
                        let _ = self.add_play_client();
                    }

                    let split_btn = paint_pill(
                        ui,
                        if compact_pills { "Split" } else { "Split View" },
                        "Toggle Multi-Client Split View bar over the viewport",
                        self.ui.multi_client_split_view,
                    );
                    if split_btn.clicked() {
                        self.ui.multi_client_split_view = !self.ui.multi_client_split_view;
                    }

                    if let Some(target) = next_target {
                        self.show_play_target(target);
                    }
                }
                let dev_emul = rostudio_engine::gui::Gui::device_emulator_enabled();
                let dev_enabled = true;
                let dev_color = if dev_emul && dev_enabled { pal.accent } else { pal.text };
                let dev_resp = top_icon_toggle(ui, "device-mobile", dev_color, dev_enabled, dev_emul).on_hover_text(
                    if dev_emul {
                        "Device Emulator: On (click to disable)"
                    } else {
                        "Device Emulator: Preview screen sizes"
                    },
                );
                self.ui_rects.insert("test.device_simulator", dev_resp.rect);
                if dev_enabled && dev_resp.clicked() {
                    rostudio_engine::gui::Gui::toggle_device_emulator();
                }
                let pm_enabled = mode.is_none();
                let pm_color = if self.plugin_mode && pm_enabled { pal.accent } else { pal.text };
                let pm_resp = top_icon_toggle(ui, "puzzle", pm_color, pm_enabled, self.plugin_mode).on_hover_text(
                    if self.plugin_mode {
                        "Plugin Mode: On (click to return to Studio GUI)"
                    } else {
                        "Plugin Mode: Fullscreen viewport & plugins (hides Studio GUI)"
                    },
                );
                self.ui_rects.insert("test.plugin_mode", pm_resp.rect);
                if pm_enabled && pm_resp.clicked() {
                    self.plugin_mode = !self.plugin_mode;
                }

                // Android quick-action strip (Undo, Redo, Duplicate, Delete, Focus):
                // only shown when expanded so controls are never duplicated with the collapsed Zone 2 bar.
                if cfg!(target_os = "android") && !effective_collapsed && active_script_ref.is_none() {
                    let cur_x = ui.cursor().min.x;
                    let spare = (right_rect.min.x - 16.0 - tabs_total - cur_x).max(0.0);
                    let avail = spare.min(198.0);
                    if avail >= 36.0 {
                        let has_sel = !self.game.doc.selection.is_empty();
                        let can_undo = mode.is_none() && self.game.doc.can_undo().is_some();
                        let can_redo = mode.is_none() && self.game.doc.can_redo().is_some();
                        let can_edit_sel = mode.is_none() && has_sel;
                        let can_focus = self.can_focus_or_lock_camera();
                        let cam_locked = self.is_camera_locked();
                        let can_lock_cam = cam_locked || can_focus;
                        let mut do_undo = false;
                        let mut do_redo = false;
                        let mut do_dup = false;
                        let mut do_del = false;
                        let mut do_focus = false;
                        let mut do_toggle_cam_lock = false;

                        ui.allocate_ui_with_layout(
                            Vec2::new(avail, 26.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                                egui::ScrollArea::horizontal()
                                    .id_salt("android_top_quick_actions")
                                    .max_width(avail)
                                    .max_height(26.0)
                                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                                            let (dr, _) = ui.allocate_exact_size(Vec2::new(1.0, 16.0), Sense::hover());
                                            ui.painter().rect_filled(dr, 0.0, pal.divider);
                                            ui.add_space(4.0);

                                            if top_icon(ui, "arrow-back-up", pal.text, can_undo)
                                                .on_hover_text("Undo")
                                                .clicked()
                                                && can_undo
                                            {
                                                do_undo = true;
                                            }
                                            if top_icon(ui, "arrow-forward-up", pal.text, can_redo)
                                                .on_hover_text("Redo")
                                                .clicked()
                                                && can_redo
                                            {
                                                do_redo = true;
                                            }
                                            if top_icon(ui, "copy", pal.text, can_edit_sel)
                                                .on_hover_text("Duplicate")
                                                .clicked()
                                                && can_edit_sel
                                            {
                                                do_dup = true;
                                            }
                                            if top_icon(ui, "trash", pal.danger, can_edit_sel)
                                                .on_hover_text("Delete")
                                                .clicked()
                                                && can_edit_sel
                                            {
                                                do_del = true;
                                            }
                                            if top_icon(ui, "focus-2", pal.accent, can_focus)
                                                .on_hover_text("Focus Camera")
                                                .clicked()
                                                && can_focus
                                            {
                                                do_focus = true;
                                            }
                                            let lock_icon = if cam_locked { "pinned" } else { "pin" };
                                            let lock_tip = if cam_locked { "Unlock Camera" } else { "Lock Camera" };
                                            let lock_resp = top_icon_toggle(
                                                ui,
                                                lock_icon,
                                                if cam_locked { pal.accent } else { pal.text },
                                                can_lock_cam,
                                                cam_locked,
                                            );
                                            if lock_resp.on_hover_text(lock_tip).clicked() && can_lock_cam {
                                                do_toggle_cam_lock = true;
                                            }
                                        });
                                    });
                            },
                        );

                        if do_undo {
                            self.undo();
                        }
                        if do_redo {
                            self.redo();
                        }
                        if do_dup {
                            self.duplicate();
                        }
                        if do_del {
                            self.delete();
                        }
                        if do_focus {
                            self.focus_camera_on_selection();
                        }
                        if do_toggle_cam_lock {
                            self.toggle_camera_lock();
                        }
                    }
                }
            });
            left_end = resp.response.rect.max.x.min(left_limit_x);
        });

        // ── Zone 2: Center Cluster (Ribbon Tabs or Collapsed Quick-Action Bar) ─
        let center_rect = top_bar_center_rect(full, left_end, right_rect, 8.0);

        if center_rect.width() >= 24.0 {
            ui.scope_builder(egui::UiBuilder::new().max_rect(center_rect), |ui| {
                ui.set_clip_rect(center_rect.intersect(ui.clip_rect()));
                let fits = tabs_total <= center_rect.width() + 0.5;
                let paint_zone2 = |ui: &mut egui::Ui, ed: &mut Editor| {
                    ui.spacing_mut().item_spacing = egui::vec2(5.0, 0.0);
                    if let Some(script_ref) = ed.ui.active_script_ref.filter(|_| ed.ui.effective_ribbon_collapsed()) {
                        ed.script_top_bar_icons(ui, script_ref, false);
                        let (dr, _) = ui.allocate_exact_size(Vec2::new(1.0, 16.0), Sense::hover());
                        ui.painter().rect_filled(dr, 0.0, pal.divider);
                        let cresp = top_icon(ui, "chevron-down", pal.accent, true);
                        ed.ui_rects.insert("ribbon.collapse", cresp.rect);
                        if cresp.on_hover_text("Expand 3D Ribbon Toolbar").clicked() {
                            ed.ui.ribbon_collapsed = false;
                            ed.ui.ribbon_script_auto_collapsed = false;
                            ed.ui.ribbon_script_user_expanded = true;
                        }
                    } else if ed.ui.effective_ribbon_collapsed() {
                        // Tab-aware Collapsed Top Bar Zone 2: key creation/tab actions up top
                        // while Left Rail holds gizmos, Right Rail holds styling/panels, and
                        // Bottom Pill holds quick selection actions (zero duplication).
                        let can_edit = mode.is_none();
                        let can_undo = can_edit && ed.game.doc.can_undo().is_some();
                        let can_redo = can_edit && ed.game.doc.can_redo().is_some();

                        let top_act = |ui: &mut egui::Ui, ed: &mut Editor, icon: &str, tip: &str, action: &str| {
                            let (enabled, active) = ed.action_state(action);
                            let col = if active == Some(true) {
                                pal.accent
                            } else {
                                ribbon_icon_color(icon, &pal)
                            };
                            if top_icon(ui, icon, col, enabled).on_hover_text(tip).clicked() && enabled {
                                ed.ui_action(&top_ctx, action);
                            }
                        };

                        match ed.ui.tab {
                            RibbonTab::Home => {
                                top_act(ui, ed, "cube", "Insert Part", "part");
                                top_act(ui, ed, "mountain", "Terrain Editor", "terrain_editor");
                                top_act(ui, ed, "user-plus", "Character", "character");
                                top_act(ui, ed, "app-window", "Insert GUI", "gui");
                                top_act(ui, ed, "file-code", "Insert Script", "script");
                                top_act(ui, ed, "file-import", "Import 3D", "import_3d");
                                top_act(ui, ed, "box-multiple", "Group", "group");
                            }
                            RibbonTab::Model => {
                                top_act(ui, ed, "cube", "Insert Part", "part");
                                top_act(ui, ed, "focus-centered", "Edit Pivot", "pivot");
                                top_act(ui, ed, "restore", "Reset Pivot", "pivot_reset");
                                top_act(ui, ed, "sparkles", "Insert Effect", "effect");
                                top_act(ui, ed, "circle-dot", "Attachment", "attachment");
                                top_act(ui, ed, "link", "Constraint", "constraint");
                                top_act(ui, ed, "link-plus", "Weld", "weld");
                            }
                            RibbonTab::Avatar => {
                                top_act(ui, ed, "user-cog", "Avatar Settings", "avatar_settings");
                                top_act(ui, ed, "user-plus", "Character", "character");
                                top_act(ui, ed, "accessible", "Avatar Setup", "avatar_setup");
                                top_act(ui, ed, "hanger", "Accessory", "accessory_editor");
                                top_act(ui, ed, "link-plus", "Attach Part", "attach_part");
                                top_act(ui, ed, "shirt", "Adaptive", "adaptive");
                                top_act(ui, ed, "checklist", "UGC Validation", "ugc_validation");
                                top_act(ui, ed, "link", "Smart Bones", "smart_bones");
                            }
                            RibbonTab::Ui => {
                                top_act(ui, ed, "app-window", "Insert ScreenGui", "gui");
                                top_act(ui, ed, "square", "Insert Frame", "class:Frame");
                                top_act(ui, ed, "typography", "Insert Label", "class:TextLabel");
                                top_act(ui, ed, "click", "Insert Button", "class:TextButton");
                                top_act(ui, ed, "forms", "Insert Input", "class:TextBox");
                            }
                            RibbonTab::Script => {
                                top_act(ui, ed, "file-code", "New Script", "script");
                                top_act(ui, ed, "indent-increase", "Format Document", "format_document");
                                top_act(ui, ed, "search", "Find in Place", "find_in_place");
                                top_act(ui, ed, "list-numbers", "Go to Line", "goto_line");
                            }
                            RibbonTab::Plugins => {
                                top_act(ui, ed, "file-import", "Import Plugin", "import_local_plugin");
                                let pm_col = if ed.plugin_mode { pal.accent } else { pal.text };
                                if top_icon(ui, "puzzle", pm_col, can_edit)
                                    .on_hover_text("Plugin Mode")
                                    .clicked()
                                    && can_edit
                                {
                                    ed.plugin_mode = !ed.plugin_mode;
                                }
                                top_act(ui, ed, "link", "Smart Bones", "smart_bones");
                                top_act(ui, ed, "settings", "Manage Plugins", "manage_plugins");
                            }
                        }

                        if top_icon(ui, "arrow-back-up", pal.text, can_undo)
                            .on_hover_text("Undo")
                            .clicked()
                            && can_undo
                        {
                            ed.undo();
                        }
                        if ed.ui.tab != RibbonTab::Plugins {
                            if top_icon(ui, "arrow-forward-up", pal.text, can_redo)
                                .on_hover_text("Redo")
                                .clicked()
                                && can_redo
                            {
                                ed.redo();
                            }
                        }
                        let cresp = top_icon(ui, "chevron-down", pal.accent, true);
                        ed.ui_rects.insert("ribbon.collapse", cresp.rect);
                        if cresp.on_hover_text("Expand Toolbar").clicked() {
                            ed.ui.ribbon_collapsed = false;
                        }
                    } else {
                        for (i, t) in RibbonTab::ALL.into_iter().enumerate() {
                            let w = tab_widths[i];
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::click());
                            let active = ed.ui.tab == t;
                            let bg = if active {
                                pal.tab_active
                            } else if resp.hovered() {
                                pal.tab_hover
                            } else {
                                Color32::TRANSPARENT
                            };
                            ui.painter().rect_filled(r, 6.0, bg);
                            if active {
                                ui.painter().rect_stroke(
                                    r,
                                    6.0,
                                    egui::Stroke::new(1.0, pal.border_strong),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            let col = if active { pal.text } else { pal.text_muted };
                            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, t.label(), tab_font.clone(), col);
                            ed.ui_rects.insert(tab_rect_key(t), r);
                            if resp.clicked() {
                                ed.ui.tab = t;
                            }
                        }
                        let plus_popup_id = egui::Id::new("ribbon_plus_quick_menu");
                        let plus_open = egui::Popup::is_id_open(ui.ctx(), plus_popup_id);
                        let (plus, plus_resp) = ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::click());
                        if plus_open {
                            ui.painter().rect_filled(plus, 6.0, pal.tab_active);
                            ui.painter().rect_stroke(
                                plus,
                                6.0,
                                egui::Stroke::new(1.0, pal.border_strong),
                                egui::StrokeKind::Inside,
                            );
                        } else if plus_resp.hovered() {
                            ui.painter().rect_filled(plus, 6.0, pal.hover);
                        }
                        rostudio_engine::ti::paint(
                            ui.painter(),
                            plus.shrink(5.0),
                            "plus",
                            if plus_open || plus_resp.hovered() {
                                pal.text
                            } else {
                                pal.text_muted
                            },
                        );
                        ed.ui_rects.insert("ribbon.add", plus);
                        let mut plus_act: Option<&'static str> = None;
                        let mut toggle_wireframe = false;
                        egui::Popup::menu(&plus_resp)
                            .id(plus_popup_id)
                            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                            .show(|ui| {
                                ui.set_min_width(200.0);
                                ui.spacing_mut().item_spacing.y = 2.0;
                                let row = |ui: &mut egui::Ui,
                                           icon: &str,
                                           label: &str,
                                           enabled: bool,
                                           checked: bool|
                                 -> bool {
                                    let sense = if enabled { Sense::click() } else { Sense::hover() };
                                    let (rr, rresp) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width().max(200.0), 30.0),
                                        sense,
                                    );
                                    if enabled && rresp.hovered() {
                                        ui.painter().rect_filled(rr, 5.0, pal.hover);
                                    }
                                    let ir = Rect::from_center_size(
                                        egui::pos2(rr.left() + 15.0, rr.center().y),
                                        Vec2::splat(16.0),
                                    );
                                    let base_icon_col = ribbon_icon_color(icon, &pal);
                                    let icon_col = if enabled {
                                        base_icon_col
                                    } else {
                                        base_icon_col.gamma_multiply(0.45)
                                    };
                                    rostudio_engine::ti::paint(ui.painter(), ir, icon, icon_col);
                                    ui.painter().text(
                                        egui::pos2(rr.left() + 30.0, rr.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        label,
                                        egui::FontId::proportional(13.0),
                                        if enabled { pal.text } else { pal.text_dim },
                                    );
                                    if checked {
                                        let cr = Rect::from_center_size(
                                            egui::pos2(rr.right() - 14.0, rr.center().y),
                                            Vec2::splat(14.0),
                                        );
                                        rostudio_engine::ti::paint(ui.painter(), cr, "check", pal.accent);
                                    }
                                    enabled && rresp.clicked()
                                };
                                {
                                    let mut act_row = |ui: &mut egui::Ui,
                                                       icon: &str,
                                                       label: &str,
                                                       action: &'static str| {
                                        let (en, active) = ed.action_state(action);
                                        if row(ui, icon, label, en, active == Some(true)) {
                                            plus_act = Some(action);
                                            ui.close();
                                        }
                                    };
                                    act_row(ui, "cube", "Insert Part", "part");
                                    act_row(ui, "file-code", "Insert Script", "script");
                                    act_row(ui, "app-window", "Insert ScreenGui", "gui");
                                    act_row(ui, "user-plus", "Insert Character", "character");
                                    act_row(ui, "sparkles", "Insert Object…", "insert_object");
                                    ui.separator();
                                    act_row(ui, "file-import", "Import Local Plugin…", "import_local_plugin");
                                    act_row(ui, "settings", "Manage Plugins", "manage_plugins");
                                    act_row(ui, "tools", "Toolbox", "toolbox");
                                    act_row(ui, "mountain", "Terrain Editor", "terrain_editor");
                                    ui.separator();
                                    act_row(ui, "list-tree", "Explorer", "panel_explorer");
                                    act_row(ui, "list-details", "Properties", "panel_properties");
                                    act_row(ui, "terminal", "Output", "panel_output");
                                }
                                if row(ui, "polygon", "Wireframe View", true, ed.ui.wireframe_mode) {
                                    toggle_wireframe = true;
                                    ui.close();
                                }
                            });
                        plus_resp.on_hover_text("Quick Add & Studio Actions");
                        if let Some(a) = plus_act {
                            ed.ui_action(&top_ctx, a);
                        }
                        if toggle_wireframe {
                            ed.ui.wireframe_mode = !ed.ui.wireframe_mode;
                        }

                        // Collapse ribbon toolbar toggle.
                        let (cr, cresp) = ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::click());
                        if cresp.hovered() {
                            ui.painter().rect_filled(cr, 6.0, pal.hover);
                        }
                        rostudio_engine::ti::paint(
                            ui.painter(),
                            cr.shrink(4.0),
                            "chevron-up",
                            pal.text_muted,
                        );
                        ed.ui_rects.insert("ribbon.collapse", cr);
                        if cresp
                            .on_hover_text("Collapse Toolbar into Floating Viewport Palette")
                            .clicked()
                        {
                            if ed.ui.active_script_ref.is_some() {
                                ed.ui.ribbon_script_user_expanded = false;
                                ed.ui.ribbon_script_auto_collapsed = true;
                            } else {
                                ed.ui.ribbon_collapsed = true;
                            }
                        }
                    }
                };

                ui.add_space(2.0);
                if fits {
                    // Center symmetrically using leftover space when available, clamped to center_rect.
                    let ideal_start = full.center().x - tabs_total * 0.5;
                    let start_x = ideal_start.clamp(
                        center_rect.min.x,
                        (center_rect.max.x - tabs_total).max(center_rect.min.x),
                    );
                    let lead = (start_x - center_rect.min.x).max(0.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        if lead > 0.5 {
                            ui.add_space(lead);
                        }
                        paint_zone2(ui, self);
                    });
                } else {
                    egui::ScrollArea::horizontal()
                        .id_salt("studio_top_tabs_scroll")
                        .max_width(center_rect.width())
                        .max_height(26.0)
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                paint_zone2(ui, self);
                            });
                        });
                }
            });
        }

        ui.scope_builder(egui::UiBuilder::new().max_rect(right_rect), |ui| {
            ui.set_clip_rect(right_rect.intersect(ui.clip_rect()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(right_spacing, 0.0);
                ui.add_space(6.0);
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                let avatar_r = Rect::from_center_size(r.center(), Vec2::splat(24.0));
                self.paint_account_avatar(ui, avatar_r);
                self.ui_rects.insert("account", avatar_r);
                let resp = resp.on_hover_text(self.game.account.status_short());
                if resp.clicked() {
                    self.game.account.open = !self.game.account.open;
                    self.game.account.adding = false;
                }
                let discord_col = if pal.is_light {
                    Color32::from_rgb(0x58, 0x65, 0xF2)
                } else {
                    Color32::from_rgb(0x72, 0x89, 0xDA)
                };
                let discord_resp = top_icon(ui, "brand-discord", discord_col, true)
                    .on_hover_text("Join Ro-Studio Discord");
                self.ui_rects.insert("top.discord", discord_resp.rect);
                if discord_resp.clicked() {
                    crate::browser::open_url(ui.ctx(), "https://discord.gg/WpWHUzXDsR");
                }
                let tc_live = matches!(
                    (&self.game.doc.cloud, &self.cloud.status),
                    (Some(o), Some((u, _))) if *u == o.universe_id
                );
                let tc = match (&self.game.doc.cloud, &self.cloud.status) {
                    (Some(o), Some((u, s))) if *u == o.universe_id => {
                        self.describe_team_create_status(*u, s)
                    }
                    _ => "Collaborate / Live Team Create".into(),
                };
                let collab_col = if tc_live { pal.accent } else { pal.text };
                if top_icon(ui, "users-group", collab_col, true).on_hover_text(tc).clicked() {
                    self.cloud.live_collaborators_open = true;
                }
                if let Some(place_id) = self.game.doc.cloud.as_ref().map(|c| c.place_id) {
                    if top_icon(ui, "share", pal.text, true)
                        .on_hover_text("Copy Roblox Experience link")
                        .clicked()
                    {
                        let url = format!("https://www.roblox.com/games/{place_id}");
                        ui.ctx().copy_text(url.clone());
                        self.info(format!("Copied place link: {url}"));
                    }
                }
                self.mcp_top_button(ui);
                self.file_sync_top_button(ui);
            });
        });
    }

    fn ribbon_tools(&mut self, ui: &mut egui::Ui, act: &mut Option<String>) {
        let roblox_draggers = self
            .builtin_tools
            .use_roblox(rostudio_core::rostudio_settings::BuiltinTool::Draggers);
        for (icon, label, a, tool) in [
            ("pointer", "Select", "tool_select", Tool::Select),
            ("arrows-move", "Move", "tool_move", Tool::Move),
            ("resize", "Scale", "tool_scale", Tool::Scale),
            ("rotate-clockwise-2", "Rotate", "tool_rotate", Tool::Rotate),
        ] {
            let on = if roblox_draggers {
                self.action_state(a).1 == Some(true)
            } else {
                self.tool == tool
            };
            let r = self.rb(ui, icon, label, a, on, act);
            self.ui_rects.insert(tool_key(tool), r);
            self.hud.toolbar_buttons += 1;
        }
        self.rb(ui, "transform", "Transform", "transform", self.tool == Tool::Transform, act);
        divider(ui);
        self.movement_mode_button(ui);
        self.snap_widget(ui);
        divider(ui);
    }

    /// The selected ribbon tab's buttons, grouped with dividers like Studio's.
    pub fn studio_ribbon(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut act: Option<String> = None;
        if self.ui.tab != RibbonTab::Plugins {
            self.plugins_tab_hidden();
        }
        let a = &mut act;
        ui.scope(|ui| {
        ui.style_mut().spacing.scroll = egui::style::ScrollStyle::floating();
        egui::ScrollArea::horizontal()
            .id_salt(("studio_ribbon_scroll", self.ui.tab as u8))
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
            match self.ui.tab {
                RibbonTab::Home => {
                    self.ribbon_tools(ui, a);
                    self.part_button(ui, a);
                    let terrain_on = self.action_state("terrain_editor").1 == Some(true);
                    self.rb(ui, "mountain", "Terrain", "terrain_editor", terrain_on, a);
                    let char_on = self.action_state("character").1 == Some(true);
                    let r = self.rb(ui, "user-plus", "Character", "character", char_on, a);
                    self.ui_rects.insert("home.character", r);
                    self.rb(ui, "app-window", "GUI", "gui", false, a);
                    self.rb(ui, "file-code", "Script", "script", false, a);
                    self.import_button(ui, a);
                    divider(ui);
                    self.material_quick_button(ui, a);
                    self.color_quick_button(ui);
                    self.rb(ui, "box-multiple", "Group", "group", false, a);
                    let lock = self.action_state("lock").1 == Some(true);
                    self.rb(ui, "lock", "Lock", "lock", lock, a);
                    let anchored = self.action_state("anchor").1 == Some(true);
                    let r = self.rb(ui, "anchor", "Anchor", "anchor", anchored, a);
                    self.ui_rects.insert("home.anchor", r);
                    divider(ui);
                    let e = self.ui.panels_open.contains("Explorer");
                    self.rb(ui, "list-tree", "Explorer", "panel_explorer", e, a);
                    let p = self.ui.panels_open.contains("Properties");
                    self.rb(ui, "list-details", "Properties", "panel_properties", p, a);
                    let tb_on = self.action_state("toolbox").1 == Some(true);
                    self.rb(ui, "tools", "Toolbox", "toolbox", tb_on, a);
                    let assets_on = self.ui.panels_open.contains("Asset Manager");
                    self.rb(ui, "folders", "Assets", "asset_manager", assets_on, a);
                    let asst_on = self.ui.panels_open.contains("Assistant");
                    self.rb(ui, "rs-assistant", "Assistant", "panel_assistant", asst_on, a);
                }
                RibbonTab::Model => {
                    self.ribbon_tools(ui, a);
                    let pivot_on = self.action_state("pivot").1 == Some(true);
                    self.rb(ui, "focus-centered", "Pivot", "pivot", pivot_on, a);
                    self.rb(ui, "restore", "Reset", "pivot_reset", false, a);
                    divider(ui);
                    self.part_button(ui, a);
                    let fx = [
                        "ParticleEmitter", "Beam", "Trail", "Fire", "Smoke", "Sparkles", "Highlight",
                        "PointLight", "SpotLight", "SurfaceLight",
                    ];
                    self.class_menu_button(ui, "sparkles", "Effect", "effect", &fx, a);
                    divider(ui);
                    self.attachment_button(ui, a);
                    self.constraint_button(ui, a);
                    let weld_on = self.action_state("weld").1 == Some(true);
                    self.rb(ui, "link-plus", "Weld", "weld", weld_on, a);
                    divider(ui);
                    self.material_quick_button(ui, a);
                    self.color_quick_button(ui);
                    let tex = ["Texture", "Decal", "SurfaceAppearance"];
                    self.class_menu_button(ui, "photo", "Texture", "texture_tool", &tex, a);
                    self.rb(ui, "box-multiple", "Group", "group", false, a);
                    let lock = self.action_state("lock").1 == Some(true);
                    self.rb(ui, "lock", "Lock", "lock", lock, a);
                    let anchored = self.action_state("anchor").1 == Some(true);
                    self.rb(ui, "anchor", "Anchor", "anchor", anchored, a);
                    divider(ui);
                    self.rb(ui, "layers-union", "Union", "csg_union", false, a);
                    self.rb(ui, "layers-subtract", "Negate", "csg_negate", false, a);
                    self.rb(ui, "layers-intersect", "Intersect", "csg_intersect", false, a);
                    self.rb(ui, "layers-off", "Separate", "csg_separate", false, a);
                    divider(ui);
                    let align_on = self.action_state("align").1 == Some(true);
                    self.rb(ui, "layout-align-center", "Align", "align", align_on, a);
                    divider(ui);
                    let wf_resp = ribbon_button(ui, "polygon", "Wireframe", self.ui.wireframe_mode, true)
                        .on_hover_text("Toggle Wireframe View");
                    self.ui_rects.insert("model.wireframe", wf_resp.rect);
                    if wf_resp.clicked() {
                        self.ui.wireframe_mode = !self.ui.wireframe_mode;
                    }
                }
                RibbonTab::Avatar => {
                    self.ribbon_tools(ui, a);
                    let open = self.ui.panels_open.contains("Avatar Settings");
                    let r = self.rb(ui, "user-cog", "Settings", "avatar_settings", open, a);
                    self.ui_rects.insert("avatar.settings", r);
                    divider(ui);
                    let char_on = self.action_state("character").1 == Some(true);
                    let r = self.rb(ui, "user-plus", "Character", "character", char_on, a);
                    self.ui_rects.insert("avatar.character", r);
                    let setup_on = self.action_state("avatar_setup").1 == Some(true);
                    self.rb(ui, "accessible", "Setup", "avatar_setup", setup_on, a);
                    let acc_on = self.action_state("accessory_editor").1 == Some(true);
                    self.rb(ui, "hanger", "Accessory", "accessory_editor", acc_on, a);
                    let att_on = self.action_state("attach_part").1 == Some(true);
                    self.rb(ui, "link-plus", "Attach Part", "attach_part", att_on, a);
                    let adap_on = self.action_state("adaptive").1 == Some(true);
                    self.rb(ui, "shirt", "Adaptive…", "adaptive", adap_on, a);
                    let ugc_on = self.action_state("ugc_validation").1 == Some(true);
                    self.rb(ui, "checklist", "UGC Validati…", "ugc_validation", ugc_on, a);
                    let sb_on = self.action_state("smart_bones").1 == Some(true);
                    self.rb(ui, "link", "Smart Bones", "smart_bones", sb_on, a);
                    divider(ui);
                    let clip_on = self.action_state("clip_editor").1 == Some(true);
                    self.rb(ui, "movie", "Clip Editor", "clip_editor", clip_on, a);
                    let graph_on = self.action_state("graph_editor").1 == Some(true);
                    self.rb(ui, "chart-line", "Graph Editor", "graph_editor", graph_on, a);
                    let ruanim_on = self.action_state("ru_animator").1 == Some(true);
                    self.rb(ui, "sparkles", "RuANIMATOR", "ru_animator", ruanim_on, a);
                }
                RibbonTab::Ui => {
                    let guis = ["ScreenGui", "BillboardGui", "SurfaceGui"];
                    self.class_split_button(ui, "app-window", "GUI", "gui", "ScreenGui", &guis, a);
                    let frames = ["Frame", "ScrollingFrame", "CanvasGroup", "ViewportFrame", "VideoFrame"];
                    self.class_split_button(ui, "square", "Frame", "ui_frame", "Frame", &frames, a);
                    let labels = ["TextLabel", "ImageLabel"];
                    self.class_split_button(ui, "typography", "Label", "ui_label", "TextLabel", &labels, a);
                    let buttons = ["TextButton", "ImageButton"];
                    self.class_split_button(ui, "click", "Button", "ui_button", "TextButton", &buttons, a);
                    let inputs = ["TextBox", "UIDragDetector", "Path2D"];
                    self.class_split_button(ui, "forms", "Input", "ui_input", "TextBox", &inputs, a);
                    divider(ui);
                    let ap = ["UICorner", "UIStroke", "UIShadow", "UIGradient", "UIPadding", "UIScale", "UIBlur"];
                    self.class_menu_button(ui, "border-corner-rounded", "Appearance", "ui_appearance", &ap, a);
                    let la = ["UIListLayout", "UIGridLayout", "UIPageLayout", "UITableLayout", "UIFlexItem"];
                    self.class_menu_button(ui, "layout-list", "Layout", "ui_layout", &la, a);
                    let co = ["UIAspectRatioConstraint", "UISizeConstraint", "UITextSizeConstraint"];
                    self.class_menu_button(ui, "aspect-ratio", "Constraint", "ui_constraint", &co, a);
                    let st = ["StyleSheet", "StyleRule", "StyleLink", "StyleDerive", "StyleQuery"];
                    self.class_menu_button(ui, "palette", "Styling", "ui_styling", &st, a);
                    divider(ui);
                    self.ui_anchor_button(ui);
                    divider(ui);
                    let style_on = self.action_state("style_editor").1 == Some(true);
                    self.rb(ui, "brush", "Style Editor", "style_editor", style_on, a);
                }
                RibbonTab::Script => {
                    self.rb(ui, "chevron-left", "Back", "script_back", false, a);
                    self.rb(ui, "chevron-right", "Fwd", "script_fwd", false, a);
                    divider(ui);
                    self.rb(ui, "file-code", "Script", "script", false, a);
                    divider(ui);
                    self.rb(ui, "indent-increase", "Format", "format_document", false, a);
                    self.rb(ui, "search", "Find", "find_in_place", false, a);
                    self.rb(ui, "list-numbers", "Go to Line", "goto_line", false, a);
                    divider(ui);
                    self.rb(ui, "terminal-2", "Command", "command_bar", false, a);
                    let o = self.ui.panels_open.contains("Output");
                    self.rb(ui, "terminal", "Output", "panel_output", o, a);
                    divider(ui);
                    let bp_on = self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::Breakpoints);
                    self.rb(ui, "point", "Breakpoints", "breakpoints", bp_on, a);
                    let cs_on = self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::CallStack);
                    self.rb(ui, "stack-2", "Call Stack", "call_stack", cs_on, a);
                    let w_on = self.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::Watch);
                    self.rb(ui, "eye", "Watch", "watch", w_on, a);
                    divider(ui);
                    self.rb(ui, "chart-bar", "Analysis", "script_analysis", false, a);
                    self.rb(ui, "activity", "Script Activity", "script_activity", false, a);
                }
                // Only plugin toolbars, as Studio's (Manage Plugins and
                // Plugins Folder are in the Plugins menu): src/plugin_host/ui_ribbon.rs.
                RibbonTab::Plugins => {
                    self.rb(ui, "file-import", "Import Plugin", "import_local_plugin", false, a);
                    let pm_enabled = self.game.play.is_none();
                    let pm_resp = ribbon_button(ui, "puzzle", "Plugin Mode", self.plugin_mode, pm_enabled)
                        .on_hover_text("Fullscreen viewport & plugins (hides Studio GUI)");
                    self.ui_rects.insert("plugins.plugin_mode", pm_resp.rect);
                    if pm_enabled && pm_resp.clicked() {
                        self.plugin_mode = !self.plugin_mode;
                    }
                    let sb_on = self.action_state("smart_bones").1 == Some(true);
                    self.rb(ui, "link", "Smart Bones", "smart_bones", sb_on, a);
                    divider(ui);
                    self.plugins_ribbon(ui);
                }
            }
        });
        });
        });
        self.ribbon_color_popup(&ctx);
        if let Some(a) = act {
            self.ui_action(&ctx, &a);
            if let Some(class_name) = a.strip_prefix("class:") {
                if let Some(&target) = self.game.doc.selection.first() {
                    if self.game.doc.class_of(target).as_deref() == Some(class_name) {
                        seed_inserted_gui_defaults(&mut self.game.doc, target, class_name);
                    }
                }
            }
        }
    }

    /// Studio PNG icon URI when `action` is currently backed by a Roblox
    /// built-in plugin (so Home/Model/Avatar/UI draw Studio's real PNG icon
    /// with the Tabler icon as fallback, never a diamond placeholder).
    fn action_plugin_icon(&self, action: &str) -> Option<String> {
        use rostudio_core::rostudio_settings::BuiltinTool;
        if !self.builtin_tools.plugins_enabled {
            return None;
        }
        let btn = match action {
            "toolbox" if self.builtin_tools.use_roblox(BuiltinTool::Toolbox) => {
                self.builtin_plugin_button("Toolbox", None, None)
            }
            "terrain_editor" if self.builtin_tools.use_roblox(BuiltinTool::TerrainEditor) => {
                self.builtin_plugin_button("TerrainEditor", None, None)
            }
            "character" if self.builtin_tools.use_roblox(BuiltinTool::RigBuilder) => {
                self.builtin_plugin_button("RigGenerator", None, None)
            }
            "material" if self.builtin_tools.use_roblox(BuiltinTool::MaterialPicker) => {
                self.builtin_plugin_button("MaterialPicker", None, None)
            }
            "tool_select" if self.builtin_tools.use_roblox(BuiltinTool::Draggers) => {
                self.builtin_plugin_button("SelectDragger", None, None)
            }
            "tool_move" if self.builtin_tools.use_roblox(BuiltinTool::Draggers) => {
                self.builtin_plugin_button("MoveDragger", None, None)
            }
            "tool_scale" if self.builtin_tools.use_roblox(BuiltinTool::Draggers) => {
                self.builtin_plugin_button("ScaleDragger", None, None)
            }
            "tool_rotate" if self.builtin_tools.use_roblox(BuiltinTool::Draggers) => {
                self.builtin_plugin_button("RotateDragger", None, None)
            }
            "import_3d" => self.builtin_plugin_button("AssetImporter", Some("Mesh Importer"), Some("Import")),
            "pivot" => self.builtin_plugin_button("PivotEditor", Some("Pivot"), Some("EditPivot")),
            "pivot_reset" => self.builtin_plugin_button("PivotEditor", Some("Pivot"), Some("ClearPivot")),
            "attachment" => self.builtin_plugin_button("ConstraintTool", Some("Attachment"), Some("Place")),
            "weld" => self.builtin_plugin_button("ConstraintTool", Some("WeldConstraint"), Some("Place")),
            "align" => self.builtin_plugin_button("AlignmentTool", Some("Alignment"), Some("AlignTool")),
            "avatar_setup" => self.builtin_plugin_button("AvatarCompatibilityPreviewer", Some("AvatarPreviewer"), Some("previewAvatar")),
            "clip_editor" => self.builtin_plugin_button("AnimationClipEditor", Some("Animations"), Some("Animation Editor")),
            "style_editor" => self.builtin_plugin_button("StyleEditor", Some("StyleEditor"), Some("StyleEditorToolbarButton")),
            _ => None,
        }?;
        (!btn.icon.trim().is_empty()).then(|| btn.icon.clone())
    }

    fn rb_icon_inner(
        &mut self,
        ui: &mut egui::Ui,
        fallback_icon: &str,
        plugin_icon: Option<&str>,
        label: &str,
        active: bool,
        enabled: bool,
        has_chevron: bool,
    ) -> egui::Response {
        let pal = theme::current();
        let font = egui::FontId::proportional(11.5);
        let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.into(), font.clone(), pal.text).size().x);
        let chev_w = if has_chevron { 10.0 } else { 0.0 };
        let min_w = if has_chevron { 62.0 } else { 54.0 };
        let w = (tw + 14.0 + chev_w).max(min_w);
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 50.0), sense);
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let content_cx = r.left() + (r.width() - chev_w) * 0.5;
        let icon_r = Rect::from_center_size(egui::pos2(content_cx, r.center().y - 8.0), Vec2::splat(24.0));
        let pill_r = r.shrink(1.0);
        let pill_radius = egui::CornerRadius::same(7);
        if active {
            p.rect_filled(pill_r, pill_radius, pal.tab_active);
            p.rect_stroke(pill_r, pill_radius, egui::Stroke::new(1.0, pal.border_strong), egui::StrokeKind::Inside);
        } else if enabled && resp.hovered() {
            p.rect_filled(pill_r, pill_radius, pal.hover);
        }
        let col = if !enabled {
            pal.text_dim
        } else {
            pal.text
        };
        let tint = if enabled { Color32::WHITE } else { Color32::WHITE.gamma_multiply(0.45) };
        let painted = plugin_icon.is_some_and(|uri| self.paint_builtin_icon(&ctx, &p, icon_r, uri, tint));
        if !painted {
            let icon_color = ribbon_icon_color(fallback_icon, &pal);
            let icon_color = if enabled { icon_color } else { icon_color.gamma_multiply(0.55) };
            rostudio_engine::ti::paint(&p, icon_r, fallback_icon, icon_color);
        }
        p.text(egui::pos2(content_cx, r.max.y - 7.0), egui::Align2::CENTER_CENTER, label, font, col);
        resp
    }

    /// Ribbon button that paints a Studio PNG icon (when available) over the
    /// standard ribbon cell, falling back to the Tabler icon while loading or
    /// when Studio textures aren't present.
    fn rb_icon(
        &mut self,
        ui: &mut egui::Ui,
        fallback_icon: &str,
        plugin_icon: Option<&str>,
        label: &str,
        active: bool,
        enabled: bool,
    ) -> egui::Response {
        self.rb_icon_inner(ui, fallback_icon, plugin_icon, label, active, enabled, false)
    }

    /// Variant of `rb_icon` reserving extra right width for an overlaid dropdown chevron.
    fn rb_icon_dropdown(
        &mut self,
        ui: &mut egui::Ui,
        fallback_icon: &str,
        plugin_icon: Option<&str>,
        label: &str,
        active: bool,
        enabled: bool,
    ) -> egui::Response {
        self.rb_icon_inner(ui, fallback_icon, plugin_icon, label, active, enabled, true)
    }

    /// A ribbon button for an action; disabled ones say so. Returns its rect.
    pub(crate) fn rb(&mut self, ui: &mut egui::Ui, icon: &str, label: &str, action: &str, active: bool, act: &mut Option<String>) -> Rect {
        let (enabled, _) = self.action_state(action);
        let plugin_icon = self.action_plugin_icon(action);
        let resp = self.rb_icon(ui, icon, plugin_icon.as_deref(), label, active, enabled);
        let rect = resp.rect;
        if enabled {
            if resp.clicked() {
                *act = Some(action.to_string());
            }
        } else {
            let tip = match action {
                "toolbox" | "terrain_editor" | "character" | "material" | "tool_select" | "tool_move" | "tool_scale" | "tool_rotate"
                    if self.builtin_tools.plugins_enabled =>
                {
                    format!("{label}: Roblox's built-in plugin is unavailable")
                }
                _ => format!("{label}: not in Ro-Studio yet"),
            };
            resp.on_hover_text(tip);
        }
        rect
    }

    /// Home > Import: unified split button for Import 3D, Roblox Model, Animation,
    /// Image, Audio, and Script (always available on desktop & Android).
    fn import_button(&mut self, ui: &mut egui::Ui, act: &mut Option<String>) {
        let active = self.builtin_tools.plugins_enabled && self.action_state("import_3d").1 == Some(true);
        let icon_uri = if self.builtin_tools.plugins_enabled {
            self.action_plugin_icon("import_3d")
        } else {
            None
        };
        let resp = self.rb_icon_dropdown(ui, "file-import", icon_uri.as_deref(), "Import", active, true);
        self.ui_rects.insert("home.import", resp.rect);
        let arrow = Rect::from_min_size(resp.rect.right_top() + Vec2::new(-13.0, 18.0), Vec2::splat(12.0));
        rostudio_engine::ti::paint(ui.painter(), arrow, "chevron-down", theme::current().text_muted);
        let ar = ui.interact(arrow, egui::Id::new("import_arrow"), Sense::click());
        if resp.clicked() && !ar.hovered() {
            *act = Some("import_3d".into());
        }
        egui::Popup::menu(&ar).show(|ui| {
            if ui.button("Import 3D…").clicked() {
                *act = Some("import_3d".into());
                ui.close();
            }
            if ui.button("Import Roblox Model…").clicked() {
                *act = Some("import_model".into());
                ui.close();
            }
            ui.separator();
            if ui.button("Import Animation…").clicked() {
                *act = Some("import_animation".into());
                ui.close();
            }
            if ui.button("Import Image…").clicked() {
                *act = Some("import_image".into());
                ui.close();
            }
            if ui.button("Import Audio…").clicked() {
                *act = Some("import_audio".into());
                ui.close();
            }
            if ui.button("Import Script…").clicked() {
                *act = Some("import_script".into());
                ui.close();
            }
        });
    }

    /// Model > Attachment: native Attachment inserter when built-in plugins are
    /// OFF; Studio's ConstraintTool Attachment / Bone placer when ON.
    fn attachment_button(&mut self, ui: &mut egui::Ui, act: &mut Option<String>) {
        if !self.builtin_tools.plugins_enabled
            || self.builtin_plugin_button("ConstraintTool", Some("Attachment"), Some("Place")).is_none()
        {
            self.rb(ui, "circle-dot", "Attachment", "attachment", false, act);
            return;
        }
        let (enabled, active) = self.action_state("attachment");
        let bone_active = self.action_state("constraint:Bone").1 == Some(true);
        let active = active == Some(true) || bone_active;
        let icon_uri = if bone_active {
            self.builtin_plugin_button("ConstraintTool", Some("Bone"), Some("Place"))
                .map(|b| b.icon.clone())
        } else {
            self.action_plugin_icon("attachment")
        };
        let resp = self.rb_icon_dropdown(ui, "circle-dot", icon_uri.as_deref(), "Attachment", active, enabled);
        self.ui_rects.insert("model.attachment", resp.rect);
        let arrow = Rect::from_min_size(resp.rect.right_top() + Vec2::new(-13.0, 18.0), Vec2::splat(12.0));
        rostudio_engine::ti::paint(ui.painter(), arrow, "chevron-down", theme::current().text_muted);
        let ar = ui.interact(arrow, egui::Id::new("attachment_arrow"), Sense::click());
        if enabled && resp.clicked() && !ar.hovered() {
            *act = Some("attachment".into());
        }
        let ctx = ui.ctx().clone();
        egui::Popup::menu(&ar).show(|ui| {
            for &(tb, label) in crate::plugin_host::builtin_lazy::ATTACHMENT_MENU_ITEMS {
                let icon = self
                    .builtin_plugin_button("ConstraintTool", Some(tb), Some("Place"))
                    .map(|b| b.icon.clone())
                    .unwrap_or_default();
                let item_on = self.action_state(&format!("constraint:{tb}")).1 == Some(true);
                ui.horizontal(|ui| {
                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    let p = ui.painter().clone();
                    if !self.paint_builtin_icon(&ctx, &p, ir, &icon, Color32::WHITE) {
                        rostudio_engine::ti::paint(&p, ir, "circle-dot", ribbon_icon_color("circle-dot", &theme::current()));
                    }
                    if ui.selectable_label(item_on, label).clicked() {
                        *act = Some(format!("constraint:{tb}"));
                        ui.close();
                    }
                });
            }
        });
    }

    /// Model > Constraint: Studio 0.748's ConstraintTool dropdown listing all
    /// mechanical & mover constraints with their Studio PNG icons.
    fn constraint_button(&mut self, ui: &mut egui::Ui, act: &mut Option<String>) {
        let (enabled, active) = self.action_state("constraint");
        let use_builtin = self.builtin_tools.plugins_enabled
            && self.builtin_plugin_button("ConstraintTool", None, None).is_some();
        if !use_builtin {
            let resp = self.rb_icon_dropdown(ui, "link", None, "Constraint", false, enabled);
            self.ui_rects.insert("model.constraint", resp.rect);
            let arrow = Rect::from_min_size(resp.rect.right_top() + Vec2::new(-13.0, 18.0), Vec2::splat(12.0));
            rostudio_engine::ti::paint(ui.painter(), arrow, "chevron-down", theme::current().text_muted);
            if !enabled {
                resp.on_hover_text("Constraint: select one or more parts first");
                return;
            }
            paint_fallback_constraint_menu(&resp, egui::Id::new(CONSTRAINT_MENU_ID), 168.0, act);
            return;
        }
        let active_icon = crate::plugin_host::builtin_lazy::CONSTRAINT_MENU_ITEMS
            .iter()
            .flatten()
            .find_map(|(tb, _)| {
                let b = self.builtin_plugin_button("ConstraintTool", Some(tb), Some("Place"))?;
                b.active.then(|| b.icon.clone())
            })
            .or_else(|| {
                self.builtin_plugin_button("ConstraintTool", Some("HingeConstraint"), Some("Place"))
                    .map(|b| b.icon.clone())
            });
        let resp = self.rb_icon_dropdown(ui, "link", active_icon.as_deref(), "Constraint", active == Some(true), true);
        self.ui_rects.insert("model.constraint", resp.rect);
        let arrow = Rect::from_min_size(resp.rect.right_top() + Vec2::new(-13.0, 18.0), Vec2::splat(12.0));
        rostudio_engine::ti::paint(ui.painter(), arrow, "chevron-down", theme::current().text_muted);
        let ctx = ui.ctx().clone();
        egui::Popup::menu(&resp)
            .id(egui::Id::new(CONSTRAINT_MENU_ID))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(168.0);
                for entry in crate::plugin_host::builtin_lazy::CONSTRAINT_MENU_ITEMS {
                    let Some((tb, label)) = *entry else {
                        ui.separator();
                        continue;
                    };
                    let Some(btn) = self.builtin_plugin_button("ConstraintTool", Some(tb), Some("Place")).cloned() else {
                        continue;
                    };
                    ui.horizontal(|ui| {
                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                        let p = ui.painter().clone();
                        if !self.paint_builtin_icon(&ctx, &p, ir, &btn.icon, Color32::WHITE) {
                            rostudio_engine::ti::paint(&p, ir, "link", ribbon_icon_color("link", &theme::current()));
                        }
                        if ui.selectable_label(btn.active, label).clicked() {
                            *act = Some(format!("constraint:{tb}"));
                            ui.close();
                        }
                    });
                }
            });
    }

    /// UI tab Anchor button: 3x3 AnchorPoint preset grid and parent alignment shortcuts.
    fn ui_anchor_button(&mut self, ui: &mut egui::Ui) {
        let can_edit = self.game.play.is_none();
        let gui_refs = self.selected_gui_objects();
        let has_target = can_edit && !gui_refs.is_empty();
        let active_anchor = gui_refs.first().map(|&r| match self.game.doc.prop(r, "AnchorPoint") {
            Some(rbx_dom_weak::types::Variant::Vector2(v)) => (v.x, v.y),
            _ => (0.0, 0.0),
        });

        let pal = theme::current();
        let btn = ribbon_dropdown_button(ui, "layout-grid", "Anchor", false, can_edit);
        let chev = Rect::from_min_size(btn.rect.right_top() + Vec2::new(-13.0, 18.0), Vec2::splat(12.0));
        rostudio_engine::ti::paint(ui.painter(), chev, "chevron-down", pal.text_muted);
        let tip = if has_target {
            "AnchorPoint & Alignment presets for selected GuiObjects"
        } else {
            "Select a GuiObject to set AnchorPoint or align to parent"
        };
        let btn = btn.on_hover_text(tip);
        if !can_edit {
            return;
        }

        let mut pending_op: Option<GuiAlignOp> = None;
        egui::Popup::menu(&btn)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(188.0);
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                ui.label(egui::RichText::new("AnchorPoint").size(12.5).strong().color(pal.text));
                if !has_target {
                    ui.label(
                        egui::RichText::new("Select a GuiObject to apply presets.")
                            .size(11.0)
                            .color(pal.text_muted),
                    );
                }
                ui.add_enabled_ui(has_target, |ui| {
                    for row in ANCHOR_GRID {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            for preset in row {
                                if paint_anchor_tile(ui, preset, active_anchor, has_target, &pal) {
                                    pending_op = Some(GuiAlignOp::Anchor(preset.x, preset.y));
                                    ui.close();
                                }
                            }
                        });
                    }
                    ui.separator();
                    let center_btn = ui
                        .add_sized(Vec2::new(186.0, 30.0), egui::Button::new("Center in Parent"))
                        .on_hover_text("AnchorPoint = (0.5, 0.5), Position = (0.5, 0, 0.5, 0)");
                    if center_btn.clicked() {
                        pending_op = Some(GuiAlignOp::Center);
                        ui.close();
                    }
                    let fill_btn = ui
                        .add_sized(Vec2::new(186.0, 30.0), egui::Button::new("Fill Parent"))
                        .on_hover_text("AnchorPoint = (0, 0), Position = (0, 0, 0, 0), Size = (1, 0, 1, 0)");
                    if fill_btn.clicked() {
                        pending_op = Some(GuiAlignOp::Fill);
                        ui.close();
                    }
                });
            });

        if let Some(op) = pending_op {
            match op {
                GuiAlignOp::Anchor(ax, ay) => self.set_gui_anchor_point(ax, ay),
                GuiAlignOp::Center => self.center_gui_in_parent(),
                GuiAlignOp::Fill => self.fill_gui_parent(),
            }
        }
    }

    /// Split ribbon button: main area inserts `primary_class`, adjacent chevron opens `variants`.
    #[allow(clippy::too_many_arguments)]
    fn class_split_button(
        &mut self,
        ui: &mut egui::Ui,
        icon: &str,
        label: &str,
        id: &str,
        primary_class: &str,
        variants: &[&str],
        act: &mut Option<String>,
    ) {
        let pal = theme::current();
        let enabled = self.action_state(id).0;
        let main_resp = ribbon_button(ui, icon, label, false, enabled);
        let drop_sense = if enabled { Sense::click() } else { Sense::hover() };
        let (drop_rect, drop_resp) =
            ui.allocate_exact_size(Vec2::new(18.0, main_resp.rect.height()), drop_sense);
        if enabled && drop_resp.hovered() {
            ui.painter().rect_filled(drop_rect, 4.0, pal.hover);
        }
        let chev_rect = Rect::from_center_size(
            drop_rect.center() - Vec2::new(0.0, 4.0),
            Vec2::splat(12.0),
        );
        let chev_color = if enabled { pal.text_muted } else { pal.text_dim };
        rostudio_engine::ti::paint(ui.painter(), chev_rect, "chevron-down", chev_color);
        ui.add_space(2.0);

        if !enabled {
            let reason = format!("{label}: select where it goes first");
            main_resp.on_hover_text(reason.as_str());
            drop_resp.on_hover_text(reason);
            return;
        }

        if main_resp.on_hover_text(format!("Insert {primary_class}")).clicked() {
            *act = Some(format!("class:{primary_class}"));
        }

        let drop_resp = drop_resp.on_hover_text(format!("More {label} classes…"));
        egui::Popup::menu(&drop_resp)
            .id(egui::Id::new(("class_split_menu", id)))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| paint_class_picker_menu(ui, variants, &pal, act));
    }

    /// A ribbon button whose drop-down inserts one of `classes` into the selection.
    fn class_menu_button(&mut self, ui: &mut egui::Ui, icon: &str, label: &str, action: &str, classes: &[&str], act: &mut Option<String>) {
        let pal = theme::current();
        let (enabled, _) = self.action_state(action);
        let font = egui::FontId::proportional(11.5);
        let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.into(), font.clone(), pal.text).size().x);
        let chev_w = 12.0;
        let w = (tw + 14.0 + chev_w).max(62.0);
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 50.0), sense);
        let p = ui.painter();
        if enabled && resp.hovered() {
            p.rect_filled(r.shrink(1.0), egui::CornerRadius::same(7), pal.hover);
        }
        let content_cx = r.left() + (r.width() - chev_w) * 0.5;
        let icon_r = Rect::from_center_size(egui::pos2(content_cx, r.center().y - 8.0), Vec2::splat(24.0));
        let icon_color = ribbon_icon_color(icon, &pal);
        let icon_color = if enabled { icon_color } else { icon_color.gamma_multiply(0.55) };
        rostudio_engine::ti::paint(p, icon_r, icon, icon_color);
        let text_col = if enabled { pal.text } else { pal.text_dim };
        p.text(egui::pos2(content_cx, r.max.y - 7.0), egui::Align2::CENTER_CENTER, label, font, text_col);
        let chev_col = if enabled { pal.text_muted } else { pal.text_dim };
        let chev = Rect::from_center_size(egui::pos2(r.right() - chev_w * 0.5, r.center().y - 4.0), Vec2::splat(11.0));
        rostudio_engine::ti::paint(p, chev, "chevron-down", chev_col);
        if !enabled {
            resp.on_hover_text(format!("{label}: select where it goes first"));
            return;
        }
        egui::Popup::menu(&resp)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(156.0);
                for c in classes {
                    let (row_r, row_resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width().max(156.0), 28.0),
                        Sense::click(),
                    );
                    if row_resp.hovered() {
                        ui.painter().rect_filled(row_r, 4.0, pal.hover);
                    }
                    let icon_r = Rect::from_center_size(
                        egui::Pos2::new(row_r.left() + 14.0, row_r.center().y),
                        Vec2::splat(16.0),
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(icon_r), |ui| {
                        crate::icons::class_icon(ui, c, 16.0);
                    });
                    ui.painter().text(
                        egui::Pos2::new(row_r.left() + 28.0, row_r.center().y),
                        egui::Align2::LEFT_CENTER,
                        *c,
                        egui::FontId::proportional(13.0),
                        pal.text,
                    );
                    if row_resp.clicked() {
                        *act = Some(format!("class:{c}"));
                        ui.close();
                    }
                }
            });
    }

    /// Part: inserts a block; the arrow beside it lists the shapes (Studio).
    fn part_button(&mut self, ui: &mut egui::Ui, act: &mut Option<String>) {
        let enabled = self.action_state("part").0;
        let resp = ribbon_dropdown_button(ui, "cube", "Part", false, enabled);
        self.ui_rects.insert("insert.part", resp.rect);
        self.hud.toolbar_buttons += 1;
        let arrow = Rect::from_min_size(resp.rect.right_top() + Vec2::new(-13.0, 18.0), Vec2::splat(12.0));
        rostudio_engine::ti::paint(ui.painter(), arrow, "chevron-down", theme::current().text_muted);
        let ar = ui.interact(arrow, egui::Id::new("part_arrow"), Sense::click());
        if enabled && resp.clicked() && !ar.hovered() {
            *act = Some("part".into());
        }
        egui::Popup::menu(&ar).show(|ui| {
            for (label, a) in [
                ("Block", "part_block"),
                ("Sphere", "part_sphere"),
                ("Wedge", "part_wedge"),
                ("Corner Wedge", "part_corner"),
                ("Cylinder", "part_cylinder"),
            ] {
                if ui.button(label).clicked() {
                    *act = Some(a.into());
                    ui.close();
                }
            }
        });
    }

    /// The dragger settings drop-down, labelled with the movement mode
    /// (Studio's "Geometric ▾"): Dragger modes Geometric | Physical
    /// (DraggerService.DraggerMovementMode), Collisions (plugin.CollisionEnabled),
    /// Join Surfaces (plugin:GetJoinMode()), then Snap: Use Bounding Boxes
    /// (DraggerService.UseBoundingBoxes) and Snap to Parts (PartSnapEnabled).
    fn movement_mode_button(&mut self, ui: &mut egui::Ui) {
        let mode = if self.physical_drag { "Physical" } else { "Geometric" };
        let resp = ribbon_dropdown_button(ui, if self.physical_drag { "atom-2" } else { "geometry" }, mode, false, true);
        self.ui_rects.insert("model.geometric", resp.rect);
        let arrow = Rect::from_min_size(resp.rect.right_top() + Vec2::new(-13.0, 18.0), Vec2::splat(12.0));
        rostudio_engine::ti::paint(ui.painter(), arrow, "chevron-down", theme::current().text_muted);
        let resp = resp.on_hover_text("Dragger settings: movement mode, collisions, joins and snapping");
        egui::Popup::menu(&resp)
            .id(egui::Id::new(DRAGGER_MENU_ID))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.dragger_menu(ui));
    }

    fn dragger_menu(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current();
        ui.set_width(186.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        let head = |ui: &mut egui::Ui, t: &str| {
            ui.label(egui::RichText::new(t).size(12.5).color(pal.text));
        };
        ui.add_space(2.0);
        head(ui, "Dragger modes");
        // Segmented Geometric | Physical toggle.
        let (r, _) = ui.allocate_exact_size(Vec2::new(186.0, 26.0), Sense::hover());
        ui.painter().rect_filled(r, 6.0, pal.input_bg);
        ui.painter().rect_stroke(r, 6.0, egui::Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
        for (i, (label, physical)) in [("Geometric", false), ("Physical", true)].into_iter().enumerate() {
            let half = Rect::from_min_size(r.min + Vec2::new(i as f32 * r.width() / 2.0, 0.0), Vec2::new(r.width() / 2.0, r.height()));
            let resp = ui.interact(half, egui::Id::new(("dragger_mode", i)), Sense::click());
            self.ui_rects.insert(if physical { "dragger.physical" } else { "dragger.geometric" }, half);
            let on = self.physical_drag == physical;
            if on {
                ui.painter().rect_filled(half.shrink(2.0), 4.0, pal.tab_active);
                ui.painter().rect_stroke(half.shrink(2.0), 4.0, egui::Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
            } else if resp.hovered() {
                ui.painter().rect_filled(half.shrink(2.0), 4.0, pal.hover);
            }
            ui.painter().text(half.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(13.0),
                if on { pal.text } else { pal.text_muted });
            if resp.clicked() {
                self.physical_drag = physical;
            }
        }
        ui.add_space(2.0);
        let r = ui.checkbox(&mut self.collisions, "Collisions")
            .on_hover_text("Physical drags and handle moves / scales stop where parts would overlap");
        self.ui_rects.insert("dragger.collisions", r.rect);
        let r = ui.checkbox(&mut self.join_surfaces, "Join Surfaces")
            .on_hover_text("Dropped parts are welded to the parts they touch");
        self.ui_rects.insert("dragger.join", r.rect);
        ui.add_space(2.0);
        head(ui, "Snap");
        let r = ui.checkbox(&mut self.use_bounding_boxes, "Use Bounding Boxes")
            .on_hover_text("Drop onto the bounding box of the part under the mouse instead of its shape");
        self.ui_rects.insert("dragger.bbox", r.rect);
        let r = ui.checkbox(&mut self.part_snap, "Snap to Parts")
            .on_hover_text("Snap the dragged selection's edges and centre to the target's");
        self.ui_rects.insert("dragger.part_snap", r.rect);
        ui.add_space(2.0);
    }

    /// Studio's snap controls: a crisp rounded-square checkbox and fixed-width
    /// increment pill for moves and rotations, symmetrically aligned with the 50px ribbon.
    fn snap_widget(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current();
        let paint_checkbox = |ui: &mut egui::Ui, checked: &mut bool, tip: &str| {
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
            if resp.clicked() {
                *checked = !*checked;
            }
            let r = egui::CornerRadius::same(3);
            let p = ui.painter();
            if *checked {
                p.rect_filled(rect, r, pal.accent);
                rostudio_engine::ti::paint(p, rect.shrink(2.0), "check", pal.text_on_accent);
            } else {
                let fill = if resp.hovered() { pal.hover } else { pal.input_bg };
                p.rect_filled(rect, r, fill);
                p.rect_stroke(rect, r, egui::Stroke::new(1.0, pal.border_strong), egui::StrokeKind::Inside);
            }
            resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
        };
        let style_pill = |ui: &mut egui::Ui| {
            let r = egui::CornerRadius::same(6);
            let w = &mut ui.visuals_mut().widgets;
            w.inactive.corner_radius = r;
            w.hovered.corner_radius = r;
            w.active.corner_radius = r;
            w.open.corner_radius = r;
            ui.spacing_mut().interact_size.y = 20.0;
        };

        ui.vertical(|ui| {
            ui.add_space(2.0);
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            ui.allocate_ui_with_layout(
                Vec2::new(110.0, 22.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    paint_checkbox(ui, &mut self.game.snap_move, "Snap moves to the grid");
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    rostudio_engine::ti::paint(ui.painter(), r, "arrows-move", pal.text_muted);
                    ui.scope(|ui| {
                        style_pill(ui);
                        let dv = egui::DragValue::new(&mut self.game.move_inc)
                            .range(0.01..=512.0)
                            .speed(0.1)
                            .suffix(" studs");
                        if ui.add_sized(Vec2::new(68.0, 20.0), dv).changed() && self.game.move_inc > 0.0 {
                            self.game.snap_move = true;
                        }
                    });
                },
            );
            ui.allocate_ui_with_layout(
                Vec2::new(110.0, 22.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    paint_checkbox(ui, &mut self.game.snap_rotate, "Snap rotation");
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    rostudio_engine::ti::paint(ui.painter(), r, "rotate", pal.text_muted);
                    ui.scope(|ui| {
                        style_pill(ui);
                        let dv = egui::DragValue::new(&mut self.game.rotate_inc)
                            .range(0.1..=180.0)
                            .speed(0.5)
                            .suffix("°");
                        if ui.add_sized(Vec2::new(68.0, 20.0), dv).changed() && self.game.rotate_inc > 0.0 {
                            self.game.snap_rotate = true;
                        }
                    });
                },
            );
        });
    }

    // ── Floating Viewport Icon Palette (Collapsed Ribbon Mode) ───────────────

    fn paint_rail_separator(ui: &mut egui::Ui) {
        let pal = theme::current();
        let (slot, _) = ui.allocate_exact_size(Vec2::new(RailGeometry::BTN_SIZE, RailGeometry::SEP_H), Sense::hover());
        ui.painter().hline(
            (slot.min.x + 4.0)..=(slot.max.x - 4.0),
            slot.center().y,
            egui::Stroke::new(1.0, pal.divider),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_rail_button(
        &mut self,
        ui: &mut egui::Ui,
        icon: &str,
        plugin_icon: Option<&str>,
        tooltip: &str,
        active: bool,
        enabled: bool,
        color_override: Option<Color32>,
    ) -> egui::Response {
        let pal = theme::current();
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let (cell, resp) = ui.allocate_exact_size(Vec2::splat(RailGeometry::BTN_SIZE), sense);
        let ctx = ui.ctx().clone();
        let painter = ui.painter().clone();
        let badge = cell.shrink(1.0);
        if active {
            painter.rect_filled(badge, 6.0, pal.tab_active);
            painter.rect_stroke(badge, 6.0, egui::Stroke::new(1.2, pal.accent), egui::StrokeKind::Inside);
        } else if enabled && resp.hovered() {
            painter.rect_filled(badge, 6.0, pal.hover);
        }

        let glyph_box = Rect::from_center_size(cell.center(), Vec2::splat(20.0));
        let sprite_tint = if enabled { Color32::WHITE } else { Color32::WHITE.gamma_multiply(0.45) };
        let drew_plugin = plugin_icon.is_some_and(|uri| self.paint_builtin_icon(&ctx, &painter, glyph_box, uri, sprite_tint));
        if !drew_plugin {
            let base = color_override.unwrap_or_else(|| ribbon_icon_color(icon, &pal));
            let tint = if enabled { base } else { base.gamma_multiply(0.45) };
            rostudio_engine::ti::paint(&painter, glyph_box, icon, tint);
        }

        if enabled {
            resp.on_hover_text(tooltip)
        } else {
            resp.on_hover_text(format!("{tooltip}: unavailable"))
        }
    }

    fn run_rail_action(
        &mut self,
        ui: &mut egui::Ui,
        icon: &str,
        tooltip: &str,
        action: &str,
        active: bool,
        act: &mut Option<String>,
    ) -> egui::Response {
        let enabled = self.action_state(action).0;
        let plugin_icon = self.action_plugin_icon(action);
        let resp = self.paint_rail_button(ui, icon, plugin_icon.as_deref(), tooltip, active, enabled, None);
        if enabled && resp.clicked() {
            *act = Some(action.to_string());
        }
        resp
    }

    fn paint_rail_class_picker(
        &mut self,
        ui: &mut egui::Ui,
        icon: &str,
        tooltip: &str,
        action: &str,
        classes: &[&str],
        act: &mut Option<String>,
    ) {
        let pal = theme::current();
        let enabled = self.action_state(action).0;
        let resp = self.paint_rail_button(ui, icon, None, tooltip, false, enabled, None);
        let corner = Rect::from_min_size(resp.rect.right_bottom() - Vec2::new(8.0, 8.0), Vec2::splat(7.0));
        let corner_col = if enabled { pal.text_muted } else { pal.text_dim };
        rostudio_engine::ti::paint(ui.painter(), corner, "chevron-down", corner_col);
        if !enabled {
            return;
        }
        egui::Popup::menu(&resp)
            .id(egui::Id::new(("collapsed_class_menu", action)))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| paint_class_picker_menu(ui, classes, &pal, act));
    }

    fn paint_rail_dragger_group(&mut self, ui: &mut egui::Ui, act: &mut Option<String>) {
        let use_plugin_draggers = self
            .builtin_tools
            .use_roblox(rostudio_core::rostudio_settings::BuiltinTool::Draggers);
        for (icon, tip, action, tool) in [
            ("pointer", "Select", "tool_select", Tool::Select),
            ("arrows-move", "Move", "tool_move", Tool::Move),
            ("resize", "Scale", "tool_scale", Tool::Scale),
            ("rotate-clockwise-2", "Rotate", "tool_rotate", Tool::Rotate),
        ] {
            let active = if use_plugin_draggers {
                self.action_state(action).1 == Some(true)
            } else {
                self.tool == tool
            };
            let resp = self.run_rail_action(ui, icon, tip, action, active, act);
            self.ui_rects.insert(tool_key(tool), resp.rect);
        }
        self.run_rail_action(ui, "transform", "Transform", "transform", self.tool == Tool::Transform, act);

        let (drag_icon, drag_tip) = if self.physical_drag {
            ("atom-2", "Physical Dragger")
        } else {
            ("geometry", "Geometric Dragger")
        };
        let drag_resp = self.paint_rail_button(ui, drag_icon, None, drag_tip, self.physical_drag, true, None);
        egui::Popup::menu(&drag_resp)
            .id(egui::Id::new("collapsed_dragger_menu"))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.dragger_menu(ui));

        let snap_active = self.game.snap_move || self.game.snap_rotate;
        let snap_resp = self.paint_rail_button(ui, "magnet", None, "Grid & Rotation Snap", snap_active, true, None);
        egui::Popup::menu(&snap_resp)
            .id(egui::Id::new("collapsed_snap_menu"))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(172.0);
                self.snap_widget(ui);
            });
    }

    fn paint_rail_color_picker(&mut self, ui: &mut egui::Ui, viewport_rect: Rect) {
        let enabled = self.action_state("color").0;
        let open = self.props.ribbon_brick.is_some();
        let resp = self.paint_rail_button(ui, "color-swatch", None, "Color", open, enabled, None);
        if enabled && resp.clicked() && !open {
            let x = (resp.rect.left() - 220.0).max(viewport_rect.min.x + 8.0);
            self.props.ribbon_brick = Some(crate::color_editors::BrickPopup {
                prop: "BrickColor".into(),
                origin: egui::pos2(x, resp.rect.top()),
                opened_frame: self.game.frame_no,
                hovered: None,
            });
        }
    }

    fn paint_rail_anchor_picker(&mut self, ui: &mut egui::Ui) {
        let can_edit = self.game.play.is_none();
        let has_target = can_edit && !self.selected_gui_objects().is_empty();
        let resp = self.paint_rail_button(ui, "layout-grid", None, "UI Anchor & Alignment", false, can_edit, None);
        if !can_edit {
            return;
        }
        let mut pending_op: Option<GuiAlignOp> = None;
        egui::Popup::menu(&resp)
            .id(egui::Id::new("collapsed_ui_anchor_menu"))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(168.0);
                ui.add_enabled_ui(has_target, |ui| {
                    for (caption, ax, ay) in [
                        ("Top-Left (0, 0)", 0.0, 0.0),
                        ("Center (0.5, 0.5)", 0.5, 0.5),
                        ("Bottom-Right (1, 1)", 1.0, 1.0),
                    ] {
                        if ui.button(caption).clicked() {
                            pending_op = Some(GuiAlignOp::Anchor(ax, ay));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Center in Parent").clicked() {
                        pending_op = Some(GuiAlignOp::Center);
                        ui.close();
                    }
                    if ui.button("Fill Parent").clicked() {
                        pending_op = Some(GuiAlignOp::Fill);
                        ui.close();
                    }
                });
            });
        if let Some(op) = pending_op {
            match op {
                GuiAlignOp::Anchor(ax, ay) => self.set_gui_anchor_point(ax, ay),
                GuiAlignOp::Center => self.center_gui_in_parent(),
                GuiAlignOp::Fill => self.fill_gui_parent(),
            }
        }
    }

    /// Checks whether an interactive or opaque plugin `CoreGui` widget intersects `bounds`
    /// so floating viewport rails yield to open plugin overlays.
    fn rect_hits_plugin_overlay(&self, bounds: Rect) -> bool {
        if !self.ui.show_gui || self.game.is_playing() || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return false;
        }
        let x_steps = ((bounds.width() / 28.0).ceil() as usize).clamp(2, 5);
        let y_steps = ((bounds.height() / 28.0).ceil() as usize).clamp(2, 12);
        for row in 0..=y_steps {
            let y = egui::lerp(bounds.min.y..=bounds.max.y, row as f32 / y_steps as f32);
            for col in 0..=x_steps {
                let x = egui::lerp(bounds.min.x..=bounds.max.x, col as f32 / x_steps as f32);
                if self.plugin_ui.core_pointer_over_interactive_or_opaque(egui::pos2(x, y)) {
                    return true;
                }
            }
        }
        false
    }

    fn paint_collapsed_mode_pill(
        &mut self,
        ctx: &egui::Context,
        viewport_rect: Rect,
        frame: egui::Frame,
        pal: &theme::ThemePalette,
    ) -> Rect {
        let origin = egui::pos2(viewport_rect.min.x + 8.0, viewport_rect.min.y + 8.0);
        let resp = egui::Area::new(egui::Id::new("collapsed_vp_top_bar"))
            .order(egui::Order::Background)
            .fixed_pos(origin)
            .show(ctx, |ui| {
                frame
                    .inner_margin(egui::Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);
                            let active_tab = self.ui.tab;
                            let font = egui::FontId::proportional(13.0);
                            let text_w = ui.fonts_mut(|f| {
                                f.layout_no_wrap(active_tab.label().to_owned(), font.clone(), pal.text)
                                    .size()
                                    .x
                            });
                            let pill_w = (text_w + 56.0).max(96.0);
                            let (pill_rect, pill_resp) =
                                ui.allocate_exact_size(Vec2::new(pill_w, 30.0), Sense::click());
                            let fill = if pill_resp.hovered() { pal.hover } else { pal.pill_bg };
                            ui.painter().rect_filled(pill_rect, 6.0, fill);
                            ui.painter().rect_stroke(
                                pill_rect,
                                6.0,
                                egui::Stroke::new(1.0, pal.border_strong),
                                egui::StrokeKind::Inside,
                            );

                            let icon_box = Rect::from_center_size(
                                egui::pos2(pill_rect.left() + 15.0, pill_rect.center().y),
                                Vec2::splat(16.0),
                            );
                            rostudio_engine::ti::paint(
                                ui.painter(),
                                icon_box,
                                active_tab.icon(),
                                ribbon_icon_color(active_tab.icon(), pal),
                            );
                            ui.painter().text(
                                egui::pos2(pill_rect.left() + 28.0, pill_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                active_tab.label(),
                                font,
                                pal.text,
                            );
                            let chev_box = Rect::from_center_size(
                                egui::pos2(pill_rect.right() - 12.0, pill_rect.center().y),
                                Vec2::splat(12.0),
                            );
                            rostudio_engine::ti::paint(ui.painter(), chev_box, "chevron-down", pal.text_muted);

                            egui::Popup::menu(&pill_resp)
                                .id(egui::Id::new("collapsed_vp_tab_menu"))
                                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                                .show(|ui| {
                                    ui.set_min_width(142.0);
                                    for candidate in RibbonTab::ALL {
                                        let selected = self.ui.tab == candidate;
                                        let row_w = ui.available_width().max(142.0);
                                        let (row_rect, row_resp) =
                                            ui.allocate_exact_size(Vec2::new(row_w, 30.0), Sense::click());
                                        if selected {
                                            ui.painter().rect_filled(row_rect, 5.0, pal.tab_active);
                                            ui.painter().rect_stroke(
                                                row_rect,
                                                5.0,
                                                egui::Stroke::new(1.0, pal.accent),
                                                egui::StrokeKind::Inside,
                                            );
                                        } else if row_resp.hovered() {
                                            ui.painter().rect_filled(row_rect, 5.0, pal.hover);
                                        }
                                        let glyph = Rect::from_center_size(
                                            egui::pos2(row_rect.left() + 15.0, row_rect.center().y),
                                            Vec2::splat(16.0),
                                        );
                                        rostudio_engine::ti::paint(
                                            ui.painter(),
                                            glyph,
                                            candidate.icon(),
                                            ribbon_icon_color(candidate.icon(), pal),
                                        );
                                        ui.painter().text(
                                            egui::pos2(row_rect.left() + 30.0, row_rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            candidate.label(),
                                            egui::FontId::proportional(13.0),
                                            if selected { pal.text } else { pal.text_muted },
                                        );
                                        if row_resp.clicked() {
                                            self.ui.tab = candidate;
                                            ui.close();
                                        }
                                    }
                                });
                        });
                    });
            });
        resp.response.rect
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_floating_rail(
        &mut self,
        ctx: &egui::Context,
        area_id: &'static str,
        scroll_salt: &'static str,
        pivot: Option<egui::Align2>,
        anchor_pos: egui::Pos2,
        probe_rect: Rect,
        geom: RailGeometry,
        frame: egui::Frame,
        act: &mut Option<String>,
        paint_items: impl FnOnce(&mut egui::Ui, &mut Editor, &mut Option<String>),
    ) -> Option<Rect> {
        if self.rect_hits_plugin_overlay(probe_rect) {
            return None;
        }
        let mut area = egui::Area::new(egui::Id::new(area_id))
            .order(egui::Order::Background)
            .fixed_pos(anchor_pos);
        if let Some(p) = pivot {
            area = area.pivot(p);
        }
        let tab_idx = self.ui.tab as u8;
        let resp = area.show(ctx, |ui| {
            frame.show(ui, |ui| {
                let render_column = |ui: &mut egui::Ui, ed: &mut Editor, a: &mut Option<String>| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, RailGeometry::GAP);
                        paint_items(ui, ed, a);
                    });
                };
                if geom.needs_scroll {
                    egui::ScrollArea::vertical()
                        .id_salt((scroll_salt, tab_idx))
                        .max_height(geom.scroll_max_h)
                        .auto_shrink([true, false])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| render_column(ui, self, act));
                } else {
                    render_column(ui, self, act);
                }
            });
        });
        Some(resp.response.rect)
    }

    /// Floating viewport icon palette rendered when the ribbon is collapsed:
    /// top-left tab switcher pill, left/right vertical icon rails, optional plugins strip,
    /// and bottom-center selection/camera quick pill.
    ///
    /// Returns all painted overlay rectangles for hit-testing and touch-zone exclusion.
    pub fn collapsed_viewport_toolbar(
        &mut self,
        ctx: &egui::Context,
        rect: egui::Rect,
        joystick_zone: Option<egui::Rect>,
        has_view_selector: bool,
    ) -> Vec<egui::Rect> {
        let mut rects = Vec::with_capacity(5);
        if rect.width() < 120.0 || rect.height() < 90.0 {
            return rects;
        }

        let pal = theme::current();
        let panel_alpha = if pal.is_light { 232 } else { 218 };
        let bg = Color32::from_rgba_unmultiplied(pal.panel.r(), pal.panel.g(), pal.panel.b(), panel_alpha);
        let pill_frame = egui::Frame::new()
            .fill(bg)
            .stroke(egui::Stroke::new(1.0, pal.border))
            .corner_radius(egui::CornerRadius::same(7))
            .inner_margin(egui::Margin::same(4));

        if self.ui.tab != RibbonTab::Plugins {
            self.plugins_tab_hidden();
        }

        let mut act: Option<String> = None;
        let mut trigger_focus = false;
        let mut trigger_cam_lock = false;

        // 1. Top-left tab switcher pill
        let top_bar_rect = self.paint_collapsed_mode_pill(ctx, rect, pill_frame, &pal);
        rects.push(top_bar_rect);

        // 2. Left vertical icon rail (kept clear of joystick_zone)
        let left_top = top_bar_rect.max.y + 8.0;
        let left_bottom = joystick_zone
            .map(|jr| jr.min.y - 8.0)
            .unwrap_or(rect.max.y - 8.0)
            .min(rect.max.y - 8.0);
        let left_max_h = (left_bottom - left_top).max(0.0);
        if left_max_h >= 44.0 {
            let (btn_count, sep_count) = match self.ui.tab {
                RibbonTab::Home | RibbonTab::Model | RibbonTab::Avatar | RibbonTab::Plugins => (7, 0),
                RibbonTab::Ui => (4, 0),
                RibbonTab::Script => (2, 0),
            };
            let geom = RailGeometry::compute(btn_count, sep_count, left_max_h);
            let left_anchor = egui::pos2(rect.min.x + 8.0, left_top);
            let probe = Rect::from_min_size(left_anchor, Vec2::new(RailGeometry::OUTER_W, geom.outer_h));
            if let Some(drawn) = self.paint_floating_rail(
                ctx,
                "collapsed_vp_left_rail",
                "collapsed_left_rail_scroll",
                None,
                left_anchor,
                probe,
                geom,
                pill_frame,
                &mut act,
                |ui, ed, a| match ed.ui.tab {
                    RibbonTab::Home | RibbonTab::Model | RibbonTab::Avatar | RibbonTab::Plugins => {
                        ed.paint_rail_dragger_group(ui, a);
                    }
                    RibbonTab::Ui => {
                        let appearance = ["UICorner", "UIStroke", "UIShadow", "UIGradient", "UIPadding", "UIScale", "UIBlur"];
                        ed.paint_rail_class_picker(ui, "border-corner-rounded", "Appearance", "ui_appearance", &appearance, a);
                        let layouts = ["UIListLayout", "UIGridLayout", "UIPageLayout", "UITableLayout", "UIFlexItem"];
                        ed.paint_rail_class_picker(ui, "layout-list", "Layout", "ui_layout", &layouts, a);
                        let constraints = ["UIAspectRatioConstraint", "UISizeConstraint", "UITextSizeConstraint"];
                        ed.paint_rail_class_picker(ui, "aspect-ratio", "Constraint", "ui_constraint", &constraints, a);
                        let styling = ["StyleSheet", "StyleRule", "StyleLink", "StyleDerive", "StyleQuery"];
                        ed.paint_rail_class_picker(ui, "palette", "Styling", "ui_styling", &styling, a);
                    }
                    RibbonTab::Script => {
                        ed.run_rail_action(ui, "chevron-left", "Back", "script_back", false, a);
                        ed.run_rail_action(ui, "chevron-right", "Forward", "script_fwd", false, a);
                    }
                },
            ) {
                rects.push(drawn);
            }
        }

        // 2b. Compact floating plugins strip
        if self.ui.tab == RibbonTab::Plugins && self.has_visible_plugins_ribbon_items() {
            let strip_x0 = top_bar_rect.max.x + 8.0;
            let strip_x1 = if has_view_selector {
                rect.max.x - 108.0
            } else {
                rect.max.x - 56.0
            };
            let strip_w = (strip_x1 - strip_x0).max(0.0);
            if strip_w >= 80.0 {
                let p_resp = egui::Area::new(egui::Id::new("collapsed_vp_plugins_strip"))
                    .order(egui::Order::Background)
                    .fixed_pos(egui::pos2(strip_x0, rect.min.y + 8.0))
                    .show(ctx, |ui| {
                        pill_frame.show(ui, |ui| {
                            self.plugins_ribbon_compact(ui, (strip_w - 8.0).max(0.0));
                        });
                    });
                rects.push(p_resp.response.rect);
            }
        }

        // 3. Right vertical icon rail (positioned below ViewCube when active)
        let right_top = rect.min.y + if has_view_selector { 108.0 } else { 8.0 };
        let right_max_h = (rect.max.y - 8.0 - right_top).max(0.0);
        if right_max_h >= 44.0 {
            let (btn_count, sep_count) = match self.ui.tab {
                RibbonTab::Home => (9, 1),
                RibbonTab::Model => (12, 2),
                RibbonTab::Avatar => (5, 0),
                RibbonTab::Ui => (4, 1),
                RibbonTab::Script => (7, 1),
                RibbonTab::Plugins => (3, 0),
            };
            let geom = RailGeometry::compute(btn_count, sep_count, right_max_h);
            let right_anchor = egui::pos2(rect.max.x - 8.0, right_top);
            let probe = Rect::from_min_size(
                egui::pos2(right_anchor.x - RailGeometry::OUTER_W, right_top),
                Vec2::new(RailGeometry::OUTER_W, geom.outer_h),
            );
            if let Some(drawn) = self.paint_floating_rail(
                ctx,
                "collapsed_vp_right_rail",
                "collapsed_right_rail_scroll",
                Some(egui::Align2::RIGHT_TOP),
                right_anchor,
                probe,
                geom,
                pill_frame,
                &mut act,
                |ui, ed, a| match ed.ui.tab {
                    RibbonTab::Home => {
                        let mat_on = ed.action_state("material").1 == Some(true);
                        ed.run_rail_action(ui, "palette", "Material", "material", mat_on, a);
                        ed.paint_rail_color_picker(ui, rect);
                        let lock_on = ed.action_state("lock").1 == Some(true);
                        ed.run_rail_action(ui, "lock", "Lock", "lock", lock_on, a);
                        let anchor_on = ed.action_state("anchor").1 == Some(true);
                        ed.run_rail_action(ui, "anchor", "Anchor", "anchor", anchor_on, a);
                        Self::paint_rail_separator(ui);
                        let exp_on = ed.ui.panels_open.contains("Explorer");
                        ed.run_rail_action(ui, "list-tree", "Explorer", "panel_explorer", exp_on, a);
                        let prop_on = ed.ui.panels_open.contains("Properties");
                        ed.run_rail_action(ui, "list-details", "Properties", "panel_properties", prop_on, a);
                        let tb_on = ed.action_state("toolbox").1 == Some(true);
                        ed.run_rail_action(ui, "tools", "Toolbox", "toolbox", tb_on, a);
                        let asst_on = ed.ui.panels_open.contains("Assistant");
                        ed.run_rail_action(ui, "rs-assistant", "Assistant", "panel_assistant", asst_on, a);
                        ed.run_rail_action(ui, "folders", "Assets", "asset_manager", false, a);
                    }
                    RibbonTab::Model => {
                        let mat_on = ed.action_state("material").1 == Some(true);
                        ed.run_rail_action(ui, "palette", "Material", "material", mat_on, a);
                        ed.paint_rail_color_picker(ui, rect);
                        let textures = ["Texture", "Decal", "SurfaceAppearance"];
                        ed.paint_rail_class_picker(ui, "photo", "Texture", "texture_tool", &textures, a);
                        ed.run_rail_action(ui, "box-multiple", "Group", "group", false, a);
                        let lock_on = ed.action_state("lock").1 == Some(true);
                        ed.run_rail_action(ui, "lock", "Lock", "lock", lock_on, a);
                        let anchor_on = ed.action_state("anchor").1 == Some(true);
                        ed.run_rail_action(ui, "anchor", "Anchor", "anchor", anchor_on, a);
                        Self::paint_rail_separator(ui);
                        ed.run_rail_action(ui, "layers-union", "Union", "csg_union", false, a);
                        ed.run_rail_action(ui, "layers-subtract", "Negate", "csg_negate", false, a);
                        ed.run_rail_action(ui, "layers-intersect", "Intersect", "csg_intersect", false, a);
                        ed.run_rail_action(ui, "layers-off", "Separate", "csg_separate", false, a);
                        Self::paint_rail_separator(ui);
                        let align_on = ed.action_state("align").1 == Some(true);
                        ed.run_rail_action(ui, "layout-align-center", "Align", "align", align_on, a);
                        let wf_on = ed.ui.wireframe_mode;
                        let wf_tint = if wf_on { Some(pal.accent) } else { None };
                        if ed
                            .paint_rail_button(ui, "polygon", None, "Wireframe View", wf_on, true, wf_tint)
                            .clicked()
                        {
                            ed.ui.wireframe_mode = !ed.ui.wireframe_mode;
                        }
                    }
                    RibbonTab::Avatar => {
                        let clip_on = ed.action_state("clip_editor").1 == Some(true);
                        ed.run_rail_action(ui, "movie", "Clip Editor", "clip_editor", clip_on, a);
                        let graph_on = ed.action_state("graph_editor").1 == Some(true);
                        ed.run_rail_action(ui, "chart-line", "Graph Editor", "graph_editor", graph_on, a);
                        let ruanim_on = ed.action_state("ru_animator").1 == Some(true);
                        ed.run_rail_action(ui, "sparkles", "RuANIMATOR", "ru_animator", ruanim_on, a);
                        let sb_on = ed.action_state("smart_bones").1 == Some(true);
                        ed.run_rail_action(ui, "link", "Smart Bones", "smart_bones", sb_on, a);
                        let att_on = ed.action_state("attach_part").1 == Some(true);
                        ed.run_rail_action(ui, "link-plus", "Attach Part", "attach_part", att_on, a);
                    }
                    RibbonTab::Ui => {
                        ed.paint_rail_anchor_picker(ui);
                        let style_on = ed.action_state("style_editor").1 == Some(true);
                        ed.run_rail_action(ui, "brush", "Style Editor", "style_editor", style_on, a);
                        Self::paint_rail_separator(ui);
                        let exp_on = ed.ui.panels_open.contains("Explorer");
                        ed.run_rail_action(ui, "list-tree", "Explorer", "panel_explorer", exp_on, a);
                        let prop_on = ed.ui.panels_open.contains("Properties");
                        ed.run_rail_action(ui, "list-details", "Properties", "panel_properties", prop_on, a);
                    }
                    RibbonTab::Script => {
                        ed.run_rail_action(ui, "terminal-2", "Command Bar", "command_bar", false, a);
                        let out_on = ed.ui.panels_open.contains("Output");
                        ed.run_rail_action(ui, "terminal", "Output", "panel_output", out_on, a);
                        Self::paint_rail_separator(ui);
                        let bp_on = ed.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::Breakpoints);
                        ed.run_rail_action(ui, "point", "Breakpoints", "breakpoints", bp_on, a);
                        let cs_on = ed.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::CallStack);
                        ed.run_rail_action(ui, "stack-2", "Call Stack", "call_stack", cs_on, a);
                        let w_on = ed.is_tool_panel_open(crate::studio_panels::studio_tools_panels::ToolPanel::Watch);
                        ed.run_rail_action(ui, "eye", "Watch", "watch", w_on, a);
                        ed.run_rail_action(ui, "chart-bar", "Analysis", "script_analysis", false, a);
                        ed.run_rail_action(ui, "activity", "Script Activity", "script_activity", false, a);
                    }
                    RibbonTab::Plugins => {
                        let exp_on = ed.ui.panels_open.contains("Explorer");
                        ed.run_rail_action(ui, "list-tree", "Explorer", "panel_explorer", exp_on, a);
                        let prop_on = ed.ui.panels_open.contains("Properties");
                        ed.run_rail_action(ui, "list-details", "Properties", "panel_properties", prop_on, a);
                        let out_on = ed.ui.panels_open.contains("Output");
                        ed.run_rail_action(ui, "terminal", "Output", "panel_output", out_on, a);
                    }
                },
            ) {
                rects.push(drawn);
            }
        }

        // 4. Bottom-center quick selection/camera pill
        let cam_locked = self.is_camera_locked();
        let can_focus = self.can_focus_or_lock_camera();
        if !self.game.doc.selection.is_empty() || cam_locked {
            let pill_w = 4.0 * RailGeometry::BTN_SIZE + 3.0 * RailGeometry::GAP + 12.0;
            let right_clearance = if right_max_h >= 44.0 { 58.0 } else { 8.0 };
            let max_cx = (rect.max.x - right_clearance - pill_w * 0.5).max(rect.center().x);
            let mut cx = rect.center().x.min(max_cx);
            if let Some(jr) = joystick_zone {
                let min_cx = jr.max.x + 10.0 + pill_w * 0.5;
                if cx < min_cx {
                    cx = min_cx.min(max_cx);
                }
            }
            let pill_probe = Rect::from_min_size(
                egui::pos2(cx - pill_w * 0.5, rect.max.y - 8.0 - RailGeometry::OUTER_W),
                Vec2::new(pill_w, RailGeometry::OUTER_W),
            );
            if !self.rect_hits_plugin_overlay(pill_probe) {
                let pill_resp = egui::Area::new(egui::Id::new("collapsed_vp_quick_pill"))
                    .order(egui::Order::Background)
                    .pivot(egui::Align2::CENTER_BOTTOM)
                    .fixed_pos(egui::pos2(cx, rect.max.y - 8.0))
                    .show(ctx, |ui| {
                        pill_frame.show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(RailGeometry::GAP, 0.0);
                                let a = &mut act;
                                self.run_rail_action(ui, "copy", "Duplicate", "duplicate", false, a);
                                let can_delete = self.action_state("delete").0;
                                if self
                                    .paint_rail_button(ui, "trash", None, "Delete", false, can_delete, Some(pal.danger))
                                    .clicked()
                                    && can_delete
                                {
                                    *a = Some("delete".into());
                                }
                                if self
                                    .paint_rail_button(ui, "focus-2", None, "Focus Camera", false, can_focus, Some(pal.accent))
                                    .clicked()
                                    && can_focus
                                {
                                    trigger_focus = true;
                                }
                                let can_lock = cam_locked || can_focus;
                                let (lock_icon, lock_tip, lock_tint) = if cam_locked {
                                    ("pinned", "Unlock Camera", Some(pal.accent))
                                } else {
                                    ("pin", "Lock Camera", None)
                                };
                                if self
                                    .paint_rail_button(ui, lock_icon, None, lock_tip, cam_locked, can_lock, lock_tint)
                                    .clicked()
                                    && can_lock
                                {
                                    trigger_cam_lock = true;
                                }
                            });
                        });
                    });
                rects.push(pill_resp.response.rect);
            }
        }

        self.ribbon_color_popup(ctx);
        if trigger_focus {
            self.focus_camera_on_selection();
        }
        if trigger_cam_lock {
            self.toggle_camera_lock();
        }
        if let Some(action) = act {
            self.ui_action(ctx, &action);
            if let Some(class_name) = action.strip_prefix("class:") {
                if let Some(&target) = self.game.doc.selection.first() {
                    if self.game.doc.class_of(target).as_deref() == Some(class_name) {
                        seed_inserted_gui_defaults(&mut self.game.doc, target, class_name);
                    }
                }
            }
        }
        rects
    }
}

#[cfg(test)]
mod tests {
    /// Every icon the top row and the ribbon name exists in the bundled set.
    #[test]
    fn icons_exist() {
        let all = include_str!("studio_ribbon.rs");
        // (the code above this test module, not the test's own strings)
        let src = &all[..all.find("#[cfg(test)]").unwrap_or(all.len())];
        let quoted: Vec<&str> = src.split('"').collect();
        let mut missing = Vec::new();
        for w in quoted.windows(2) {
            let calls = ["rb(ui, ", "top_icon(ui, ", "class_menu_button(ui, ", "class_split_button(ui, ", "rb_class(ui, ", "ribbon_button(ui, ", "run_rail_action(ui, ", "paint_rail_class_picker(ui, ", "paint_rail_button(ui, "];
            if calls.iter().any(|p| w[0].ends_with(p)) && !rostudio_engine::ti::has(w[1]) {
                missing.push(w[1]);
            }
        }
        for i in ["pointer", "arrows-move", "resize", "rotate-clockwise-2", "user", "chevron-down", "rotate", "check", "focus-2", "pin", "pinned", "polygon", "plus", "puzzle", "brand-discord", "rs-assistant", "rs-windowed"] {
            if !rostudio_engine::ti::has(i) {
                missing.push(i);
            }
        }
        assert!(missing.is_empty(), "icons not in Tabler: {missing:?}");
    }

    #[test]
    fn ribbon_tab_dropdown_icons_exist() {
        assert_eq!(super::RibbonTab::ALL.len(), 6);
        for tab in super::RibbonTab::ALL {
            assert!(
                rostudio_engine::ti::has(tab.icon()),
                "RibbonTab::{tab:?} icon {:?} missing from Tabler",
                tab.icon()
            );
        }
    }

    #[test]
    fn top_bar_three_zone_partitioning_never_overlaps() {
        use super::{top_bar_center_rect, top_bar_right_and_left_bounds};
        use egui::{Rect, Vec2};

        let gap = 8.0;
        let widths = [320.0_f32, 640.0, 800.0, 915.0, 980.0, 1280.0, 1920.0];
        let left_scenarios = [180.0_f32, 244.0, 260.0, 424.0];
        let right_scenarios = [240.0_f32, 270.0, 310.0, 385.0];
        let tabs_total = 410.0_f32;

        for w in widths {
            let full = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(w, 24.0));
            for raw_right_w in right_scenarios {
                let (left_max_rect, right_rect) = top_bar_right_and_left_bounds(full, raw_right_w, gap);
                assert!(left_max_rect.min.x >= full.min.x);
                assert!(right_rect.min.x >= full.min.x);
                assert!((right_rect.max.x - full.max.x).abs() < 1e-3);
                assert!(
                    left_max_rect.max.x <= right_rect.min.x,
                    "w={w}: left_max_rect {:?} overlapped right_rect {:?}",
                    left_max_rect,
                    right_rect
                );

                for left_content_w in left_scenarios {
                    let left_end = (full.min.x + left_content_w).min(left_max_rect.max.x);
                    let left_actual = Rect::from_min_max(full.min, egui::pos2(left_end, full.max.y));
                    let center_rect = top_bar_center_rect(full, left_end, right_rect, gap);

                    assert!(
                        center_rect.min.x >= left_actual.max.x,
                        "w={w}: center_rect {:?} overlapped left_actual {:?}",
                        center_rect,
                        left_actual
                    );
                    assert!(
                        center_rect.max.x <= right_rect.min.x,
                        "w={w}: center_rect {:?} overlapped right_rect {:?}",
                        center_rect,
                        right_rect
                    );
                    if center_rect.width() > 0.0 {
                        assert!(
                            center_rect.min.x >= left_actual.max.x + gap - 1e-3,
                            "w={w}: left-center gap < {gap}"
                        );
                        assert!(
                            right_rect.min.x >= center_rect.max.x + gap - 1e-3,
                            "w={w}: center-right gap < {gap}"
                        );
                    }
                    // When tabs fit without scrolling, the centered tab strip (including Plugins)
                    // must remain strictly inside center_rect and never touch File Sync in right_rect.
                    if tabs_total <= center_rect.width() + 0.5 {
                        let ideal_start = full.center().x - tabs_total * 0.5;
                        let start_x = ideal_start.clamp(
                            center_rect.min.x,
                            (center_rect.max.x - tabs_total).max(center_rect.min.x),
                        );
                        let plugins_max_x = start_x + tabs_total;
                        assert!(start_x >= center_rect.min.x - 1e-3);
                        assert!(
                            plugins_max_x <= right_rect.min.x - gap + 0.5,
                            "w={w}: Plugins end {plugins_max_x} collided with File Sync at {}",
                            right_rect.min.x
                        );
                    }
                }
            }
        }
    }
}

/// Returns default pixel dimensions for newly created visible GuiObject classes.
fn default_gui_pixel_size(class_name: &str) -> Option<(i32, i32)> {
    match class_name {
        "TextLabel" | "TextButton" | "TextBox" => Some((200, 50)),
        "Frame"
        | "ImageLabel"
        | "ImageButton"
        | "ScrollingFrame"
        | "CanvasGroup"
        | "ViewportFrame"
        | "VideoFrame" => Some((100, 100)),
        _ => None,
    }
}

/// Ensures newly inserted GuiObjects receive non-zero default `Size` and white
/// `BackgroundColor3` when those properties are not already populated.
fn seed_inserted_gui_defaults(
    doc: &mut rostudio_core::doc::Document,
    target: rbx_dom_weak::types::Ref,
    class_name: &str,
) {
    use rbx_dom_weak::types::{Color3, UDim, UDim2, Variant};
    use rbx_dom_weak::ustr;

    let Some((width, height)) = default_gui_pixel_size(class_name) else {
        return;
    };
    let Some(instance) = doc.dom.get_by_ref_mut(target) else {
        return;
    };
    if !instance.properties.contains_key(&ustr("Size")) {
        instance.properties.insert(
            ustr("Size"),
            Variant::UDim2(UDim2::new(UDim::new(0.0, width), UDim::new(0.0, height))),
        );
    }
    if !instance.properties.contains_key(&ustr("BackgroundColor3")) {
        instance.properties.insert(
            ustr("BackgroundColor3"),
            Variant::Color3(Color3::new(1.0, 1.0, 1.0)),
        );
    }
}
