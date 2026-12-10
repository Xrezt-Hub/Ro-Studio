//! Top-bar MCP status button and Studio Bridge panel (Connect, Settings, Activity).

use std::time::{Duration, Instant};

use egui::{Color32, CornerRadius, Margin, RichText, Sense, Stroke, StrokeKind, Vec2};

use super::settings::{normalize_relay_url, Confirm, Group, DEFAULT_PORT, DEFAULT_RELAY_URL};
use crate::app::Editor;
use crate::studio_ui::theme::ThemePalette;

/// Active page inside the MCP Studio Bridge window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Settings,
    Connect,
    Activity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum ClientKind {
    #[default]
    Claude,
    ChatGpt,
    Cli,
}

const ONLINE_GREEN: Color32 = Color32::from_rgb(72, 199, 116);
const COPIED_FLASH: Duration = Duration::from_millis(1600);

fn current_exe_string() -> String {
    std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "rustudio".to_string())
}

fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-:".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

pub struct Snippets {
    pub claude_http: String,
    pub claude_stdio: String,
    pub json_http: String,
    pub json_stdio: String,
}

/// Builds a connector URL carrying the bearer token as the trailing path segment
/// for web/mobile MCP clients that cannot attach custom Authorization headers.
pub fn connector_url(mcp_url: &str, token: &str) -> String {
    format!("{}/{token}", mcp_url.trim_end_matches('/'))
}

/// Builds CLI and JSON configuration snippets for the given MCP endpoint and optional token.
pub fn snippets(url: &str, token: Option<&str>) -> Snippets {
    let bin = current_exe_string();
    let header_flag = token
        .map(|t| format!(" --header \"Authorization: Bearer {t}\""))
        .unwrap_or_default();
    let mut http_cfg = serde_json::json!({ "type": "http", "url": url });
    if let Some(t) = token {
        http_cfg["headers"] = serde_json::json!({ "Authorization": format!("Bearer {t}") });
    }
    Snippets {
        claude_http: format!("claude mcp add --scope user --transport http rustudio {url}{header_flag}"),
        claude_stdio: format!("claude mcp add --scope user rustudio -- {} mcp", shell_quote(&bin)),
        json_http: serde_json::to_string_pretty(&serde_json::json!({
            "mcpServers": { "rustudio": http_cfg }
        }))
        .unwrap_or_default(),
        json_stdio: serde_json::to_string_pretty(&serde_json::json!({
            "mcpServers": { "rustudio": { "command": bin, "args": ["mcp"] } }
        }))
        .unwrap_or_default(),
    }
}

fn redact(secret: &str, keep: usize) -> String {
    let head: String = secret.chars().take(keep).collect();
    if secret.len() <= keep {
        head
    } else {
        format!("{head}••••••••••••••••")
    }
}

fn redacted_relay_url(relay_url: &str, connect_code: &str) -> String {
    let base = normalize_relay_url(relay_url);
    format!("{}/api/mcp/{}", base.trim_end_matches('/'), redact(connect_code, 5))
}

fn tint(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

fn section_card(t: &ThemePalette) -> egui::Frame {
    egui::Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.border_subtle))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10))
}

fn inset_box(t: &ThemePalette) -> egui::Frame {
    egui::Frame::new()
        .fill(t.input_bg)
        .stroke(Stroke::new(1.0, t.border_subtle))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 7))
}

fn badge(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().strong().color(fg));
        });
}

fn copy_btn(
    ui: &mut egui::Ui,
    t: &ThemePalette,
    id_key: &'static str,
    label: &str,
    value: &str,
    accent: bool,
) -> bool {
    let state_id = egui::Id::new(("mcp_copy_flash", id_key));
    let flashed = ui
        .ctx()
        .data(|d| d.get_temp::<Instant>(state_id))
        .is_some_and(|at| at.elapsed() < COPIED_FLASH);
    if flashed {
        ui.ctx().request_repaint_after(Duration::from_millis(120));
    }

    let text = if flashed { "Copied" } else { label };
    let (fill, fg, stroke) = if flashed {
        (tint(t.success, 40), t.success, Stroke::new(1.0, t.success))
    } else if accent {
        (t.accent, t.text_on_accent, Stroke::NONE)
    } else {
        (t.pill_bg, t.text, Stroke::new(1.0, t.border))
    };

    let button = egui::Button::new(RichText::new(text).size(12.0).strong().color(fg))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(0.0, 26.0));

    if ui.add(button).clicked() {
        ui.ctx().copy_text(value.to_string());
        ui.ctx().data_mut(|d| d.insert_temp(state_id, Instant::now()));
        true
    } else {
        false
    }
}

fn pill_button(ui: &mut egui::Ui, t: &ThemePalette, label: &str, min_w: f32) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(11.5).color(t.text_muted))
            .fill(t.pill_bg)
            .stroke(Stroke::new(1.0, t.border))
            .corner_radius(CornerRadius::same(6))
            .min_size(Vec2::new(min_w, 25.0)),
    )
}

fn switch(ui: &mut egui::Ui, value: &mut bool, on_color: Color32, t: &ThemePalette) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(36.0, 20.0), Sense::click());
    if resp.clicked() {
        *value = !*value;
        resp.mark_changed();
    }
    let anim = ui.ctx().animate_bool_responsive(resp.id, *value);
    let track_bg = if *value {
        on_color
    } else if resp.hovered() {
        t.pill_hover
    } else {
        t.pill_bg
    };
    let r = rect.height() * 0.5;
    ui.painter().rect_filled(rect, r, track_bg);
    ui.painter().rect_stroke(
        rect,
        r,
        Stroke::new(1.0, if *value { on_color } else { t.border }),
        StrokeKind::Inside,
    );
    let knob_x = egui::lerp((rect.left() + r)..=(rect.right() - r), anim);
    let knob_fg = if *value { t.text_on_accent } else { t.text_muted };
    ui.painter()
        .circle_filled(egui::pos2(knob_x, rect.center().y), r - 3.0, knob_fg);
    resp
}

impl Editor {
    /// Summary color and status text for the top-bar MCP button tooltip.
    pub fn mcp_status_text(&self) -> (Color32, String) {
        let t = crate::studio_ui::theme::current();
        if let Some(err) = &self.mcp.error {
            return (t.danger, format!("Failed to start: {err}"));
        }
        let Some(port) = self.mcp.port() else {
            return (t.text_dim, "Off".to_string());
        };
        if !self.mcp.confirm.is_empty() {
            return (
                t.warning,
                format!("{} call(s) awaiting approval", self.mcp.confirm.len()),
            );
        }
        let clients = self.mcp.clients();
        if clients.is_empty() {
            (ONLINE_GREEN, format!("Listening on 127.0.0.1:{port} · no clients"))
        } else {
            let names: Vec<String> = clients.iter().map(|c| c.name.clone()).collect();
            (
                t.selection,
                format!("Listening on 127.0.0.1:{port} · {} client(s): {}", clients.len(), names.join(", ")),
            )
        }
    }

    /// Top-bar MCP status button placed left of Collaborate.
    pub fn mcp_top_button(&mut self, ui: &mut egui::Ui) {
        let t = crate::studio_ui::theme::current();
        let (dot_color, tooltip) = self.mcp_status_text();
        let client_count = self.mcp.clients().len();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, 24.0), Sense::click());
        let bg = if self.mcp.panel_open {
            t.tab_active
        } else if resp.hovered() {
            t.hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 6.0, bg);
        let icon_rect = egui::Rect::from_center_size(rect.center(), Vec2::splat(16.0));
        rustudio_engine::ti::paint(ui.painter(), icon_rect, "mcp", t.text);
        ui.painter()
            .circle_filled(egui::pos2(rect.max.x - 5.5, rect.min.y + 5.5), 3.5, dot_color);
        if client_count > 0 {
            let count_txt = if client_count > 9 {
                "9+".to_string()
            } else {
                client_count.to_string()
            };
            let badge_pos = egui::pos2(rect.max.x - 5.5, rect.max.y - 5.5);
            ui.painter().circle_filled(badge_pos, 5.5, t.accent);
            ui.painter().text(
                badge_pos,
                egui::Align2::CENTER_CENTER,
                count_txt,
                egui::FontId::proportional(8.5),
                t.text_on_accent,
            );
        }
        self.ui_rects.insert("mcp.button", rect);
        if resp.on_hover_text(format!("MCP server: {tooltip}")).clicked() {
            self.mcp.panel_open = !self.mcp.panel_open;
        }
    }

    /// Renders the MCP Studio Bridge panel and any active confirmation modal.
    pub fn mcp_windows(&mut self, ctx: &egui::Context) {
        self.mcp_confirm_dialog(ctx);
        if !self.mcp.panel_open {
            return;
        }
        let mut open = true;
        let anchor = self
            .ui_rects
            .get("mcp.button")
            .map(|r| egui::pos2(r.max.x + 120.0, r.max.y + 6.0))
            .unwrap_or_else(|| egui::pos2(ctx.content_rect().right() - 12.0, 60.0));
        let anchor = egui::pos2(anchor.x.min(ctx.content_rect().right() - 8.0), anchor.y);
        let width = (ctx.content_rect().width() - 16.0).clamp(300.0, 600.0);
        let height = (ctx.content_rect().height() - 68.0).clamp(260.0, 780.0);

        egui::Window::new("MCP Studio Bridge")
            .id(egui::Id::new("mcp_panel"))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .pivot(egui::Align2::RIGHT_TOP)
            .default_pos(anchor)
            .default_width(width)
            .default_height(height)
            .max_width(width)
            .max_height(height)
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| self.mcp_panel_body(ui));

        self.mcp.panel_open = open;
        if let Some(rect) = ctx.memory(|m| m.area_rect(egui::Id::new("mcp_panel"))) {
            self.ui_rects.insert("mcp.panel", rect);
        }
    }

    fn mcp_panel_body(&mut self, ui: &mut egui::Ui) {
        let t = crate::studio_ui::theme::current();
        self.mcp_header_card(ui, &t);
        ui.add_space(8.0);

        egui::Frame::new()
            .fill(t.panel_alt)
            .stroke(Stroke::new(1.0, t.border_subtle))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let items = [
                        (Tab::Connect, "Connect".to_string()),
                        (Tab::Settings, "Settings".to_string()),
                        (Tab::Activity, format!("Activity ({})", self.mcp.activity.len())),
                    ];
                    let tab_w = ((ui.available_width() - 8.0) / 3.0).max(70.0);
                    for (tab, label) in items {
                        let selected = self.mcp.tab == tab;
                        let fill = if selected { t.tab_active } else { Color32::TRANSPARENT };
                        let fg = if selected { t.text } else { t.text_muted };
                        let stroke = if selected {
                            Stroke::new(1.0, t.border)
                        } else {
                            Stroke::NONE
                        };
                        let btn = egui::Button::new(RichText::new(label).size(12.5).strong().color(fg))
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(tab_w, 28.0));
                        if ui.add(btn).clicked() {
                            self.mcp.tab = tab;
                        }
                    }
                });
            });

        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| match self.mcp.tab {
                Tab::Connect => self.mcp_connect_tab(ui, &t),
                Tab::Settings => self.mcp_settings_tab(ui, &t),
                Tab::Activity => self.mcp_activity_tab(ui, &t),
            });
    }

    fn mcp_header_card(&mut self, ui: &mut egui::Ui, t: &ThemePalette) {
        let ts = self.mcp.tunnel_state();
        let clients = self.mcp.clients();
        let port = self.mcp.port();

        let (dot_col, state_label, state_bg, state_fg) = if self.mcp.error.is_some() {
            (t.danger, "ERROR", tint(t.danger, 36), t.danger)
        } else if port.is_some() {
            if ts.connecting {
                (t.warning, "CONNECTING", tint(t.warning, 36), t.warning)
            } else if !self.mcp.confirm.is_empty() {
                (t.warning, "APPROVAL NEEDED", tint(t.warning, 36), t.warning)
            } else {
                (ONLINE_GREEN, "ONLINE", tint(ONLINE_GREEN, 36), ONLINE_GREEN)
            }
        } else {
            (t.text_dim, "OFFLINE", t.pill_bg, t.text_dim)
        };

        section_card(t).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 5.0, dot_col);
                badge(ui, state_label, state_bg, state_fg);

                if ts.running {
                    if ts.connecting {
                        badge(ui, "Tunnel Connecting…", tint(t.warning, 30), t.warning);
                    } else if ts.relay_registered {
                        badge(ui, "Relay Connected", tint(ONLINE_GREEN, 30), ONLINE_GREEN);
                    } else if ts.relay_error.is_some() {
                        badge(ui, "Direct Tunnel", tint(t.warning, 30), t.warning);
                    } else {
                        badge(ui, "Relay Syncing…", tint(t.info, 30), t.info);
                    }
                } else if port.is_some() {
                    badge(ui, "Local Only", t.pill_bg, t.text_muted);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let enabled = self.mcp.settings.enabled;
                    let (lbl, fill, fg) = if enabled {
                        ("Turn Off", t.pill_bg, t.text)
                    } else {
                        ("Turn On", t.accent, t.text_on_accent)
                    };
                    let power = egui::Button::new(RichText::new(lbl).size(12.0).strong().color(fg))
                        .fill(fill)
                        .stroke(if enabled { Stroke::new(1.0, t.border) } else { Stroke::NONE })
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(72.0, 28.0));
                    if ui.add(power).clicked() {
                        self.mcp.settings.enabled = !enabled;
                        self.mcp.save_settings();
                    }
                    if self.mcp.error.is_some() {
                        let retry = egui::Button::new(RichText::new("Retry").size(12.0).strong().color(t.warning))
                            .fill(tint(t.warning, 30))
                            .stroke(Stroke::new(1.0, t.warning))
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(56.0, 28.0));
                        if ui.add(retry).clicked() {
                            self.mcp.retry();
                        }
                    }
                });
            });

            if let Some(err) = &self.mcp.error {
                ui.add_space(4.0);
                ui.label(RichText::new(err).small().color(t.danger));
            }

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                let addr = match port {
                    Some(p) => format!("127.0.0.1:{p}"),
                    None => format!("Port {} (stopped)", self.mcp.settings.port),
                };
                badge(ui, &addr, t.input_bg, t.text_muted);

                let count_str = match clients.len() {
                    0 => "0 clients".to_string(),
                    1 => "1 client".to_string(),
                    n => format!("{n} clients"),
                };
                let (c_bg, c_fg) = if clients.is_empty() {
                    (t.input_bg, t.text_dim)
                } else {
                    (tint(t.accent, 34), t.accent)
                };
                badge(ui, &count_str, c_bg, c_fg);

                for client in clients.iter().take(3) {
                    badge(ui, &client.name, t.pill_bg, t.text);
                }
                if clients.len() > 3 {
                    badge(ui, &format!("+{}", clients.len() - 3), t.pill_bg, t.text_dim);
                }
            });
        });
    }

    /// Web MCP relay connection card with permanent relay link, connect code,
    /// and Direct Tunnel connector URL fallback.
    fn mcp_relay_connection_card(&mut self, ui: &mut egui::Ui, t: &ThemePalette) {
        let ts = self.mcp.tunnel_state();
        let perm_url = self.mcp.settings.permanent_mcp_url();
        let masked_url = redacted_relay_url(&self.mcp.settings.relay_url, &self.mcp.settings.connect_code);
        let code = self.mcp.settings.connect_code.clone();
        let masked_code = format!("{} ({} chars)", redact(&code, 5), code.len());

        let show_url_id = egui::Id::new("mcp_ui_show_relay_url");
        let show_url = ui.ctx().data(|d| d.get_temp::<bool>(show_url_id)).unwrap_or(false);
        let show_code_id = egui::Id::new("mcp_ui_show_connect_code");
        let show_code = ui.ctx().data(|d| d.get_temp::<bool>(show_code_id)).unwrap_or(false);
        let regen_id = egui::Id::new("mcp_ui_confirm_regen");
        let confirming_regen = ui.ctx().data(|d| d.get_temp::<bool>(regen_id)).unwrap_or(false);

        section_card(t).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Web MCP Relay").size(14.0).strong().color(t.text));
                    ui.label(
                        RichText::new("Permanent HTTPS endpoint and Connect Code for web and mobile AI clients.")
                            .small()
                            .color(t.text_dim),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.mcp.port().is_some() {
                        let (lbl, fill, fg) = if ts.running {
                            ("Stop Tunnel", tint(t.danger, 30), t.danger)
                        } else {
                            ("Start Tunnel", t.accent, t.text_on_accent)
                        };
                        let btn = egui::Button::new(RichText::new(lbl).size(12.0).strong().color(fg))
                            .fill(fill)
                            .stroke(if ts.running { Stroke::new(1.0, t.danger) } else { Stroke::NONE })
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(92.0, 28.0));
                        if ui.add(btn).clicked() {
                            self.mcp.toggle_public_tunnel();
                        }
                    } else {
                        let btn = egui::Button::new(RichText::new("Enable MCP").size(12.0).strong().color(t.text_on_accent))
                            .fill(t.accent)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(88.0, 28.0));
                        if ui.add(btn).clicked() {
                            self.mcp.settings.enabled = true;
                            self.mcp.save_settings();
                        }
                    }
                });
            });

            if ts.connecting {
                ui.add_space(6.0);
                ui.label(RichText::new("Establishing public tunnel and registering with relay…").small().color(t.warning));
            } else if let Some(err) = &ts.error {
                ui.add_space(6.0);
                ui.label(RichText::new(err).small().color(t.danger));
            } else if let Some(r_err) = &ts.relay_error {
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(tint(t.warning, 24))
                    .stroke(Stroke::new(1.0, tint(t.warning, 90)))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(format!("Relay unavailable: {r_err}")).small().color(t.warning))
                                .wrap(),
                        );
                    });
            }

            ui.add_space(10.0);

            // Permanent Relay URL
            ui.horizontal(|ui| {
                ui.label(RichText::new("Permanent Relay URL").size(12.5).strong().color(t.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    copy_btn(ui, t, "relay_perm_url", "Copy Relay URL", &perm_url, true);
                    if pill_button(ui, t, if show_url { "Hide" } else { "Show" }, 46.0).clicked() {
                        ui.ctx().data_mut(|d| d.insert_temp(show_url_id, !show_url));
                    }
                });
            });
            ui.add_space(4.0);
            inset_box(t).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let shown = if show_url { &perm_url } else { &masked_url };
                ui.add(egui::Label::new(RichText::new(shown).monospace().size(11.5).color(t.text)).wrap());
            });

            ui.add_space(10.0);

            // Connect Code
            ui.horizontal(|ui| {
                ui.label(RichText::new("Connect Code").size(12.5).strong().color(t.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if confirming_regen {
                        if pill_button(ui, t, "Cancel", 0.0).clicked() {
                            ui.ctx().data_mut(|d| d.insert_temp(regen_id, false));
                        }
                        let confirm = egui::Button::new(RichText::new("Confirm Reset").size(11.5).strong().color(t.danger))
                            .fill(tint(t.danger, 34))
                            .stroke(Stroke::new(1.0, t.danger))
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(0.0, 25.0));
                        if ui.add(confirm).clicked() {
                            self.mcp.regenerate_connect_code();
                            ui.ctx().data_mut(|d| d.insert_temp(regen_id, false));
                        }
                    } else if pill_button(ui, t, "Regenerate", 0.0)
                        .on_hover_text("Rotates the 100-character Connect Code and invalidates previous relay links")
                        .clicked()
                    {
                        ui.ctx().data_mut(|d| d.insert_temp(regen_id, true));
                    }
                    copy_btn(ui, t, "relay_connect_code", "Copy Code", &code, false);
                    if pill_button(ui, t, if show_code { "Hide" } else { "Show" }, 46.0).clicked() {
                        ui.ctx().data_mut(|d| d.insert_temp(show_code_id, !show_code));
                    }
                });
            });
            ui.add_space(4.0);
            inset_box(t).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let shown = if show_code { &code } else { &masked_code };
                ui.add(egui::Label::new(RichText::new(shown).monospace().size(11.5).color(t.text)).wrap());
            });

            // Direct Tunnel fallback section with connector URL copy button
            if let Some(public_url) = &ts.public_url {
                ui.add_space(8.0);
                let relay_failed = ts.relay_error.is_some();
                let heading = if relay_failed {
                    "Direct Tunnel (Active Fallback)"
                } else {
                    "Direct Tunnel (Fallback)"
                };
                egui::CollapsingHeader::new(
                    RichText::new(heading)
                        .small()
                        .color(if relay_failed { t.warning } else { t.text_muted }),
                )
                .id_salt(if relay_failed {
                    "mcp_direct_tunnel_open"
                } else {
                    "mcp_direct_tunnel"
                })
                .default_open(relay_failed)
                .show(ui, |ui| {
                    let tok = self.mcp.settings.token.as_str();
                    let direct_connector = connector_url(public_url, tok);
                    let details = format!("URL: {public_url}\nToken: {tok}");
                    ui.horizontal_wrapped(|ui| {
                        copy_btn(
                            ui,
                            t,
                            "direct_connector_url",
                            "Copy Connector URL",
                            &direct_connector,
                            relay_failed,
                        );
                        copy_btn(ui, t, "direct_base_url", "Copy Direct URL", public_url, false);
                        copy_btn(ui, t, "direct_token", "Copy Token", tok, false);
                    });
                    ui.add_space(4.0);
                    let mut preview = details;
                    ui.add(
                        egui::TextEdit::multiline(&mut preview)
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );
                });
            }
        });
    }

    fn mcp_relay_summary_card(&mut self, ui: &mut egui::Ui, t: &ThemePalette) {
        let ts = self.mcp.tunnel_state();
        let perm_url = self.mcp.settings.permanent_mcp_url();
        let masked_url = redacted_relay_url(&self.mcp.settings.relay_url, &self.mcp.settings.connect_code);
        let code = self.mcp.settings.connect_code.clone();

        section_card(t).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Web MCP Relay").size(13.0).strong().color(t.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let guide_btn = egui::Button::new(RichText::new("Connect Tab ->").size(11.5).color(t.accent))
                        .fill(tint(t.accent, 24))
                        .stroke(Stroke::new(1.0, tint(t.accent, 80)))
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(0.0, 24.0));
                    if ui.add(guide_btn).clicked() {
                        self.mcp.tab = Tab::Connect;
                    }
                    if self.mcp.port().is_some() {
                        let lbl = if ts.running { "Stop Tunnel" } else { "Start Tunnel" };
                        if pill_button(ui, t, lbl, 0.0).clicked() {
                            self.mcp.toggle_public_tunnel();
                        }
                    }
                });
            });
            ui.add_space(5.0);
            inset_box(t).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(&masked_url).monospace().size(11.0).color(t.text_muted)).wrap());
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                copy_btn(ui, t, "summary_relay_url", "Copy Relay URL", &perm_url, true);
                copy_btn(ui, t, "summary_connect_code", "Copy Connect Code", &code, false);
                if let Some(pub_url) = &ts.public_url {
                    let direct_connector = connector_url(pub_url, &self.mcp.settings.token);
                    copy_btn(ui, t, "summary_direct_connector", "Copy Direct Connector URL", &direct_connector, false);
                }
            });
        });
    }

    fn mcp_connect_tab(&mut self, ui: &mut egui::Ui, t: &ThemePalette) {
        self.mcp_relay_connection_card(ui, t);
        ui.add_space(10.0);

        let kind_id = egui::Id::new("mcp_ui_client_kind");
        let mut kind = ui
            .ctx()
            .data(|d| d.get_temp::<ClientKind>(kind_id))
            .unwrap_or_default();

        section_card(t).show(ui, |ui| {
            ui.label(RichText::new("Client Setup").size(13.5).strong().color(t.text));
            ui.add_space(6.0);

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for (opt, label) in [
                    (ClientKind::Claude, "Claude"),
                    (ClientKind::ChatGpt, "ChatGPT"),
                    (ClientKind::Cli, "CLI / JSON"),
                ] {
                    let active = kind == opt;
                    let fill = if active { tint(t.accent, 34) } else { t.pill_bg };
                    let fg = if active { t.accent } else { t.text_muted };
                    let stroke = Stroke::new(1.0, if active { t.accent } else { t.border });
                    let btn = egui::Button::new(RichText::new(label).size(12.0).strong().color(fg))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(14))
                        .min_size(Vec2::new(0.0, 28.0));
                    if ui.add(btn).clicked() {
                        kind = opt;
                        ui.ctx().data_mut(|d| d.insert_temp(kind_id, kind));
                    }
                }
            });

            ui.add_space(10.0);
            let perm_url = self.mcp.settings.permanent_mcp_url();
            let masked_url = redacted_relay_url(&self.mcp.settings.relay_url, &self.mcp.settings.connect_code);
            let code = self.mcp.settings.connect_code.clone();

            match kind {
                ClientKind::Claude => {
                    ui.label(
                        RichText::new("Open Claude Settings -> Connectors -> Add custom connector and enter:")
                            .small()
                            .color(t.text_muted),
                    );
                    ui.add_space(8.0);
                    inset_box(t).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            badge(ui, "1", tint(t.accent, 36), t.accent);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Connector Name").small().color(t.text_dim));
                                ui.label(RichText::new("Rustudio").monospace().strong().color(t.text));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                copy_btn(ui, t, "claude_connector_name", "Copy", "Rustudio", false);
                            });
                        });
                    });
                    ui.add_space(6.0);
                    inset_box(t).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            badge(ui, "2", tint(t.accent, 36), t.accent);
                            ui.label(RichText::new("Remote MCP Server URL").small().color(t.text_dim));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                copy_btn(ui, t, "claude_connector_url", "Copy Relay URL", &perm_url, true);
                            });
                        });
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(&masked_url).monospace().size(11.0).color(t.text)).wrap());
                    });
                }
                ClientKind::ChatGpt => {
                    ui.label(
                        RichText::new("Add Rustudio as a ChatGPT MCP connector (Developer Mode) or via Connect Code:")
                            .small()
                            .color(t.text_muted),
                    );
                    ui.add_space(8.0);
                    inset_box(t).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            badge(ui, "1", tint(t.accent, 36), t.accent);
                            ui.label(RichText::new("Create Connector").size(12.0).strong().color(t.text));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                copy_btn(ui, t, "chatgpt_relay_url", "Copy Relay URL", &perm_url, true);
                            });
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("In Settings -> Apps & Connectors -> Create, paste the Permanent Relay URL with Authentication set to None.")
                                .small()
                                .color(t.text_dim),
                        );
                        ui.add_space(3.0);
                        ui.add(egui::Label::new(RichText::new(&masked_url).monospace().size(11.0).color(t.text)).wrap());
                    });
                    ui.add_space(6.0);
                    inset_box(t).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            badge(ui, "2", tint(t.accent, 36), t.accent);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Connect Code (Optional)").size(12.0).strong().color(t.text));
                                ui.label(
                                    RichText::new("Keep the tunnel running while issuing tool calls. On Android, a foreground service keeps the bridge alive in the background.")
                                        .small()
                                        .color(t.text_dim),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                copy_btn(ui, t, "chatgpt_connect_code", "Copy Code", &code, false);
                            });
                        });
                    });
                }
                ClientKind::Cli => {
                    self.mcp_cli_snippets(ui, t);
                }
            }
        });
    }

    fn mcp_cli_snippets(&mut self, ui: &mut egui::Ui, t: &ThemePalette) {
        let port = self.mcp.port().unwrap_or(self.mcp.settings.port);
        let local_url = format!("http://127.0.0.1:{port}/mcp");
        let ts = self.mcp.tunnel_state();
        let active_url = if ts.relay_registered {
            self.mcp.settings.permanent_mcp_url()
        } else {
            ts.public_url.clone().unwrap_or(local_url)
        };
        let tok = if ts.relay_registered {
            None
        } else {
            self.mcp.settings.require_token.then_some(self.mcp.settings.token.as_str())
        };
        let sn = snippets(&active_url, tok);

        let show_snippet = |ui: &mut egui::Ui, key: &'static str, title: &str, desc: &str, body: &str| {
            egui::CollapsingHeader::new(RichText::new(title).size(12.5).strong().color(t.text))
                .id_salt(("mcp_cli_snip", key))
                .show(ui, |ui| {
                    if !desc.is_empty() {
                        ui.label(RichText::new(desc).small().color(t.text_dim));
                        ui.add_space(4.0);
                    }
                    copy_btn(ui, t, key, "Copy Snippet", body, false);
                    ui.add_space(4.0);
                    let mut text = body.to_string();
                    let rows = text.lines().count().clamp(1, 8);
                    ui.add(
                        egui::TextEdit::multiline(&mut text)
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(rows)
                            .desired_width(f32::INFINITY),
                    );
                });
        };

        show_snippet(
            ui,
            "cli_claude_http",
            "Claude Code (HTTP)",
            "Registers the Streamable HTTP endpoint directly.",
            &sn.claude_http,
        );
        ui.add_space(4.0);
        show_snippet(
            ui,
            "cli_json_http",
            "mcpServers JSON (HTTP)",
            "Works with Cursor, Windsurf, and Streamable HTTP MCP hosts.",
            &sn.json_http,
        );

        #[cfg(target_os = "android")]
        {
            ui.add_space(4.0);
            let adb_cmd = format!("adb forward tcp:{port} tcp:{port}");
            show_snippet(
                ui,
                "cli_adb_forward",
                "USB / ADB Port Forward",
                "Forward the device's local MCP port over USB to connect from a desktop client.",
                &adb_cmd,
            );
        }

        #[cfg(not(target_os = "android"))]
        {
            ui.add_space(4.0);
            egui::CollapsingHeader::new(RichText::new("Claude Code (Local stdio bridge)").size(12.5).strong().color(t.text))
                .id_salt("mcp_cli_claude_stdio")
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Automatically discovers open Rustudio windows on this machine.")
                            .small()
                            .color(t.text_dim),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        copy_btn(ui, t, "cli_claude_stdio", "Copy Command", &sn.claude_stdio, false);
                        if pill_button(ui, t, "Run claude mcp add", 0.0)
                            .on_hover_text(&sn.claude_stdio)
                            .clicked()
                        {
                            let out = std::process::Command::new("claude")
                                .args(["mcp", "add", "--scope", "user", "rustudio", "--", &current_exe_string(), "mcp"])
                                .output();
                            let msg = match out {
                                Ok(o) if o.status.success() => {
                                    format!("Added: {}", String::from_utf8_lossy(&o.stdout).trim())
                                }
                                Ok(o) => format!(
                                    "claude failed: {}{}",
                                    String::from_utf8_lossy(&o.stdout).trim(),
                                    String::from_utf8_lossy(&o.stderr).trim()
                                ),
                                Err(e) => format!("Could not launch claude ({e}); copy the command instead"),
                            };
                            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("mcp_add_cli_msg"), msg));
                        }
                    });
                    if let Some(msg) = ui.ctx().data(|d| d.get_temp::<String>(egui::Id::new("mcp_add_cli_msg"))) {
                        ui.add_space(4.0);
                        ui.label(RichText::new(msg).small().color(t.text_muted));
                    }
                    ui.add_space(4.0);
                    let mut text = sn.claude_stdio.clone();
                    ui.add(
                        egui::TextEdit::multiline(&mut text)
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );
                });

            ui.add_space(4.0);
            show_snippet(
                ui,
                "cli_json_stdio",
                "mcpServers JSON (Desktop stdio)",
                "For Claude Desktop and local stdio MCP hosts.",
                &sn.json_stdio,
            );
        }
    }

    fn mcp_settings_tab(&mut self, ui: &mut egui::Ui, t: &ThemePalette) {
        let mut save_needed = false;
        let mut relay_dirty = false;

        self.mcp_relay_summary_card(ui, t);
        ui.add_space(10.0);

        // Server & Relay settings
        section_card(t).show(ui, |ui| {
            ui.label(RichText::new("Relay & Server").size(13.5).strong().color(t.text));
            ui.add_space(6.0);

            ui.label(RichText::new("Relay Base URL").small().strong().color(t.text_muted));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let mut draft = self.mcp.settings.relay_url.clone();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut draft)
                        .hint_text(DEFAULT_RELAY_URL)
                        .desired_width((ui.available_width() - 68.0).max(140.0)),
                );
                if resp.changed() {
                    self.mcp.settings.relay_url = draft;
                    save_needed = true;
                }
                if resp.lost_focus() {
                    let norm = normalize_relay_url(&self.mcp.settings.relay_url);
                    if norm != self.mcp.settings.relay_url {
                        self.mcp.settings.relay_url = norm;
                        save_needed = true;
                    }
                    relay_dirty = true;
                }
                if normalize_relay_url(&self.mcp.settings.relay_url) != DEFAULT_RELAY_URL
                    && pill_button(ui, t, "Reset", 54.0).clicked()
                {
                    self.mcp.settings.relay_url = DEFAULT_RELAY_URL.to_string();
                    save_needed = true;
                    relay_dirty = true;
                }
            });

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Local Port").small().strong().color(t.text_muted));
                let mut port = self.mcp.settings.port;
                if ui.add(egui::DragValue::new(&mut port).range(1024..=65535)).changed() {
                    self.mcp.settings.port = port;
                    save_needed = true;
                    self.mcp.retry();
                }
                if port != DEFAULT_PORT && ui.small_button("Default").clicked() {
                    self.mcp.settings.port = DEFAULT_PORT;
                    save_needed = true;
                    self.mcp.retry();
                }
                if let Some(bound) = self.mcp.port() {
                    if self.mcp.env_port.is_some() {
                        ui.label(RichText::new(format!("active on {bound} (RUSTUDIO_MCP)")).small().color(t.text_dim));
                    } else if bound != self.mcp.settings.port {
                        ui.label(RichText::new(format!("active on {bound} (preferred port busy)")).small().color(t.text_dim));
                    }
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Bearer Token").small().strong().color(t.text_muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if switch(ui, &mut self.mcp.settings.require_token, t.accent, t).changed() {
                        save_needed = true;
                    }
                    ui.label(RichText::new("Require Auth").small().color(t.text_dim));
                });
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let reveal_id = egui::Id::new("mcp_ui_reveal_token");
                let revealed = ui.ctx().data(|d| d.get_temp::<bool>(reveal_id)).unwrap_or(false);
                let tok = self.mcp.settings.token.clone();
                ui.monospace(if revealed { tok.clone() } else { redact(&tok, 4) });
                if pill_button(ui, t, if revealed { "Hide" } else { "Show" }, 46.0).clicked() {
                    ui.ctx().data_mut(|d| d.insert_temp(reveal_id, !revealed));
                }
                copy_btn(ui, t, "settings_bearer_token", "Copy", &tok, false);
                if pill_button(ui, t, "Rotate Token", 0.0)
                    .on_hover_text("Generates a new bearer token and re-syncs any active relay tunnel")
                    .clicked()
                {
                    self.mcp.settings.token = super::settings::new_token();
                    save_needed = true;
                    relay_dirty = true;
                }
            });
            if !self.mcp.settings.require_token {
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Warning: disabling token auth lets any local process invoke MCP tools.")
                        .small()
                        .color(t.warning),
                );
            }
        });

        ui.add_space(10.0);

        // Tool Permissions
        section_card(t).show(ui, |ui| {
            ui.label(RichText::new("Allowed Tool Groups").size(13.5).strong().color(t.text));
            ui.add_space(6.0);
            for (idx, group) in Group::ALL.iter().copied().enumerate() {
                if idx > 0 {
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                }
                let live_group = group == Group::Live;
                let active_col = if live_group { t.warning } else { t.accent };
                let label_col = if live_group { t.warning } else { t.text };
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(group.label()).size(12.5).strong().color(label_col));
                        ui.add(egui::Label::new(RichText::new(group.hint()).small().color(t.text_dim)).wrap());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let flag = self.mcp.settings.groups.get_mut(group);
                        if switch(ui, flag, active_col, t).changed() {
                            save_needed = true;
                        }
                    });
                });
            }
        });

        ui.add_space(10.0);

        // Approval Rules
        section_card(t).show(ui, |ui| {
            ui.label(RichText::new("Confirmation Policy").size(13.5).strong().color(t.text));
            ui.label(
                RichText::new("Select which calls require your explicit approval before executing.")
                    .small()
                    .color(t.text_dim),
            );
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for mode in [Confirm::Never, Confirm::Live, Confirm::Writes] {
                    let selected = self.mcp.settings.confirm == mode;
                    let fill = if selected { tint(t.accent, 34) } else { t.pill_bg };
                    let fg = if selected { t.accent } else { t.text_muted };
                    let stroke = Stroke::new(1.0, if selected { t.accent } else { t.border });
                    let btn = egui::Button::new(RichText::new(mode.label()).size(12.0).strong().color(fg))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(0.0, 28.0));
                    if ui.add(btn).clicked() {
                        self.mcp.settings.confirm = mode;
                        save_needed = true;
                    }
                }
            });
            if self.mcp.allow_all {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Auto-approving all tool calls for the rest of this session.")
                            .small()
                            .color(t.warning),
                    );
                    if ui.small_button("Resume Asking").clicked() {
                        self.mcp.allow_all = false;
                    }
                });
            }
        });

        if save_needed {
            self.mcp.save_settings();
        }
        if relay_dirty {
            self.mcp.sync_tunnel_relay();
        }
    }

    fn mcp_activity_tab(&mut self, ui: &mut egui::Ui, t: &ThemePalette) {
        if self.mcp.activity.is_empty() {
            section_card(t).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(12.0);
                    ui.label(RichText::new("No tool calls recorded yet").size(13.5).strong().color(t.text_muted));
                    ui.label(
                        RichText::new("Incoming MCP calls and their results will appear here live.")
                            .small()
                            .color(t.text_dim),
                    );
                    ui.add_space(12.0);
                });
            });
            return;
        }

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{} recorded call(s)", self.mcp.activity.len()))
                    .small()
                    .color(t.text_dim),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pill_button(ui, t, "Clear Completed", 0.0).clicked() {
                    self.mcp.activity.retain(|entry| entry.ok.is_none());
                }
            });
        });
        ui.add_space(6.0);

        let mut decision = None;
        for entry in self.mcp.activity.iter() {
            let awaiting = entry.ok.is_none() && self.mcp.confirm.iter().any(|(_, id, _)| *id == entry.id);
            let (status_tag, status_col) = match entry.ok {
                Some(true) => ("OK", ONLINE_GREEN),
                Some(false) => ("ERR", t.danger),
                None if awaiting => ("WAIT", t.warning),
                None => ("RUN", t.info),
            };
            let duration_txt = entry
                .ms
                .map(|m| format!("{m} ms"))
                .unwrap_or_else(|| format!("{:.0} s", entry.started.elapsed().as_secs_f32()));

            section_card(t).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    badge(ui, status_tag, tint(status_col, 32), status_col);
                    ui.label(RichText::new(&entry.tool).monospace().strong().size(12.0).color(t.text));
                    badge(ui, &entry.client, t.input_bg, t.text_muted);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(&entry.at).monospace().small().color(t.text_dim));
                        ui.label(RichText::new(&duration_txt).monospace().small().color(t.text_muted));
                    });
                });

                egui::CollapsingHeader::new(RichText::new("Payload & Output").small().color(t.text_dim))
                    .id_salt(("mcp_log_entry", entry.id))
                    .default_open(awaiting)
                    .show(ui, |ui| {
                        ui.label(RichText::new("Arguments").small().strong().color(t.text_muted));
                        inset_box(t).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(RichText::new(&entry.args).monospace().small().color(t.text)).wrap());
                        });
                        if entry.ok.is_some() {
                            ui.add_space(4.0);
                            ui.label(RichText::new("Result").small().strong().color(t.text_muted));
                            let mut out = entry.result.clone();
                            if out.len() > 1500 {
                                out.truncate(out.floor_char_boundary(1500));
                                out.push('…');
                            }
                            inset_box(t).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(egui::Label::new(RichText::new(out).monospace().small().color(t.text)).wrap());
                            });
                        } else if awaiting {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                let allow = egui::Button::new(RichText::new("Allow").size(12.0).strong().color(t.text_on_accent))
                                    .fill(t.accent)
                                    .corner_radius(CornerRadius::same(6))
                                    .min_size(Vec2::new(68.0, 26.0));
                                if ui.add(allow).clicked() {
                                    decision = Some((entry.id, true));
                                }
                                let deny = egui::Button::new(RichText::new("Deny").size(12.0).color(t.danger))
                                    .fill(tint(t.danger, 28))
                                    .stroke(Stroke::new(1.0, t.danger))
                                    .corner_radius(CornerRadius::same(6))
                                    .min_size(Vec2::new(68.0, 26.0));
                                if ui.add(deny).clicked() {
                                    decision = Some((entry.id, false));
                                }
                            });
                        }
                    });
            });
            ui.add_space(6.0);
        }

        if let Some((id, allow)) = decision {
            self.mcp_answer(id, allow);
        }
    }

    fn mcp_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some((job, act_id, asked_at)) = self.mcp.confirm.front() else {
            return;
        };
        let t = crate::studio_ui::theme::current();
        let (tool, client, act_id) = (job.tool.clone(), job.client.clone(), *act_id);
        let mut pretty_args = serde_json::to_string_pretty(&job.args).unwrap_or_default();
        if pretty_args.len() > 4000 {
            pretty_args.truncate(pretty_args.floor_char_boundary(4000));
            pretty_args.push('…');
        }
        let remaining_s = (120.0 - asked_at.elapsed().as_secs_f32()).max(0.0);
        let is_live = self.live_team_create_ids().is_some();
        let mut choice = None;

        egui::Window::new("Allow this MCP call?")
            .id(egui::Id::new("mcp_confirm"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(true)
            .default_width(460.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    badge(ui, &client, t.pill_bg, t.text);
                    ui.label("requested");
                    ui.label(RichText::new(&tool).monospace().strong().color(t.accent));
                });
                if is_live {
                    ui.add_space(4.0);
                    ui.colored_label(
                        t.warning,
                        "Live Team Create session active: changes sync to all collaborators.",
                    );
                }
                ui.add_space(6.0);
                inset_box(&t).show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                        ui.label(RichText::new(&pretty_args).monospace().small());
                    });
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "Auto-declines in {:.0} s · {} more queued",
                        remaining_s,
                        self.mcp.confirm.len() - 1
                    ))
                    .small()
                    .color(t.text_dim),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let allow = egui::Button::new(RichText::new("Allow").strong().color(t.text_on_accent))
                        .fill(t.accent)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(72.0, 28.0));
                    if ui.add(allow).clicked() {
                        choice = Some(1);
                    }
                    let deny = egui::Button::new(RichText::new("Deny").color(t.danger))
                        .fill(tint(t.danger, 28))
                        .stroke(Stroke::new(1.0, t.danger))
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(72.0, 28.0));
                    if ui.add(deny).clicked() {
                        choice = Some(0);
                    }
                    let allow_all = egui::Button::new(RichText::new("Allow all this session").color(t.text_muted))
                        .fill(t.pill_bg)
                        .stroke(Stroke::new(1.0, t.border))
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(0.0, 28.0));
                    if ui.add(allow_all).clicked() {
                        choice = Some(2);
                    }
                });
            });

        match choice {
            Some(2) => {
                self.mcp.allow_all = true;
                let queued: Vec<u64> = self.mcp.confirm.iter().map(|(_, id, _)| *id).collect();
                for id in queued {
                    self.mcp_answer(id, true);
                }
            }
            Some(v) => self.mcp_answer(act_id, v == 1),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn connector_url_ends_with_the_token() {
        assert_eq!(super::connector_url("https://x.loca.lt/mcp", "abc"), "https://x.loca.lt/mcp/abc");
    }

    #[test]
    fn snippets_carry_the_url_and_token() {
        let s = super::snippets("http://127.0.0.1:44755/mcp", Some("abc"));
        assert!(
            s.claude_http
                .contains("--transport http rustudio http://127.0.0.1:44755/mcp --header \"Authorization: Bearer abc\""),
            "{}",
            s.claude_http
        );
        assert!(s.claude_stdio.ends_with(" mcp") && s.claude_stdio.contains("-- "));
        let j: serde_json::Value = serde_json::from_str(&s.json_http).unwrap();
        assert_eq!(j["mcpServers"]["rustudio"]["headers"]["Authorization"], "Bearer abc");
        let n = super::snippets("http://x/mcp", None);
        assert!(!n.claude_http.contains("--header"));
        assert_eq!(super::shell_quote("/a b/c"), "'/a b/c'");
    }
}
