//! Roblox account modal dialog (docs/AUTH.md): centered Obsidian dialog for
//! signing in, monitoring live session/account loading state, switching saved
//! accounts, and inspecting account details.
//!
//! Network and keyring work runs on background threads; results come back
//! over a channel and are polled each frame. The cookie never reaches this
//! module: it stays inside `rostudio_account::Session`.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use egui::{Color32, CornerRadius, FontFamily, FontId, RichText, Stroke, Vec2};
use rostudio_account::{CookieSource, SavedAccount};

use crate::obsidian_chrome;
use crate::studio_ui::theme;

const HEADSHOT_RETRY_COOLDOWN: Duration = Duration::from_secs(15);

struct AvatarHeadshotCache {
    requested: HashSet<u64>,
    failed_at: HashMap<u64, Instant>,
    pending: Vec<(u64, egui::ColorImage)>,
    textures: HashMap<u64, egui::TextureHandle>,
}

fn avatar_headshot_cache() -> &'static Mutex<AvatarHeadshotCache> {
    static CACHE: OnceLock<Mutex<AvatarHeadshotCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(AvatarHeadshotCache {
            requested: HashSet::new(),
            failed_at: HashMap::new(),
            pending: Vec::new(),
            textures: HashMap::new(),
        })
    })
}

fn fetch_circular_headshot(id: u64) -> Option<egui::ColorImage> {
    let url = format!(
        "https://thumbnails.roblox.com/v1/users/avatar-headshot?userIds={id}&size=150x150&format=Png&isCircular=true"
    );
    let agent = ureq::Agent::new_with_defaults();
    let mut resp = agent.get(&url).call().ok()?;
    let text = resp.body_mut().read_to_string().ok()?;
    let v = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    let img_url = v
        .get("data")
        .and_then(|d| d.as_array())
        .and_then(|a| a.first())
        .and_then(|t| t.get("imageUrl"))
        .and_then(|u| u.as_str())?;
    if img_url.is_empty() {
        return None;
    }
    let mut img_resp = agent.get(img_url).call().ok()?;
    if img_resp.status().as_u16() != 200 {
        return None;
    }
    let bytes = img_resp
        .body_mut()
        .with_config()
        .limit(4 << 20)
        .read_to_vec()
        .ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let rgba = img.thumbnail(150, 150).to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

fn request_circular_headshot(ctx: egui::Context, id: u64) {
    {
        let mut c = avatar_headshot_cache().lock().unwrap_or_else(|e| e.into_inner());
        if c.failed_at
            .get(&id)
            .is_some_and(|t| t.elapsed() < HEADSHOT_RETRY_COOLDOWN)
        {
            return;
        }
        if !c.requested.insert(id) {
            return;
        }
    }
    std::thread::spawn(move || match fetch_circular_headshot(id) {
        Some(color_img) => {
            if let Ok(mut c) = avatar_headshot_cache().lock() {
                c.failed_at.remove(&id);
                c.pending.push((id, color_img));
            }
            ctx.request_repaint();
        }
        None => {
            if let Ok(mut c) = avatar_headshot_cache().lock() {
                c.requested.remove(&id);
                c.failed_at.insert(id, Instant::now());
            }
        }
    });
}

fn poll_circular_headshot(ctx: &egui::Context, id: u64) -> Option<egui::TextureHandle> {
    let mut c = avatar_headshot_cache().lock().ok()?;
    for (pid, img) in std::mem::take(&mut c.pending) {
        let tex = ctx.load_texture(format!("account-circular-head-{pid}"), img, egui::TextureOptions::LINEAR);
        c.failed_at.remove(&pid);
        c.textures.insert(pid, tex);
    }
    if let Some(tex) = c.textures.get(&id) {
        return Some(tex.clone());
    }
    let in_cooldown = c
        .failed_at
        .get(&id)
        .is_some_and(|t| t.elapsed() < HEADSHOT_RETRY_COOLDOWN);
    let need = !c.requested.contains(&id) && !in_cooldown;
    drop(c);
    if need {
        request_circular_headshot(ctx.clone(), id);
    }
    None
}

fn paint_circular_headshot_widget(
    ui: &mut egui::Ui,
    a: &crate::account::Account,
    id: u64,
    name: &str,
    size: f32,
) {
    if let Some(tex) = poll_circular_headshot(ui.ctx(), id) {
        ui.add(
            egui::Image::new(&tex)
                .fit_to_exact_size(egui::vec2(size, size))
                .corner_radius(size * 0.5),
        );
    } else {
        a.head_widget(ui, id, name, size);
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
}

fn paint_circular_headshot_at(
    ui: &egui::Ui,
    a: &crate::account::Account,
    r: egui::Rect,
    id: u64,
    name: &str,
) {
    if let Some(tex) = poll_circular_headshot(ui.ctx(), id) {
        egui::Image::new(&tex)
            .corner_radius(r.width() * 0.5)
            .paint_at(ui, r);
    } else {
        a.paint_head(ui, r, id, name);
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
}

fn copy_login_code(ctx: &egui::Context, code: &str) {
    #[cfg(target_os = "android")]
    crate::android::clipboard::set(code.to_string());
    ctx.copy_text(code.to_string());
}

use crate::account::client_snapshot;
pub use crate::account::SessionState;
use crate::app::Editor;

#[path = "account_destination.rs"]
mod destination;
pub(crate) use destination::Picker;

impl Editor {
    pub fn account_window(&mut self, ctx: &egui::Context) {
        if self.game.account.open || self.cloud_upload_mode().is_some() {
            self.game.account.restore();
        }
        if self.game.account.take_changed() {
            self.cloud.forget_lists();
            self.start.forget_lists();
        }
        if self.game.account.signed_in() || self.game.account.open {
            self.game.account.heads(ctx);
            if let Some(id) = self.game.account.user_id() {
                let _ = poll_circular_headshot(ctx, id);
            }
        }
        if self.game.account.open {
            self.account_dialog(ctx);
        }
        self.roblox_destination_window(ctx);
    }

    /// Centered Obsidian modal dialog for Roblox account sign-in, loading status,
    /// profile details, and saved account switching.
    fn account_dialog(&mut self, ctx: &egui::Context) {
        let pal = theme::current();
        let screen = ctx.content_rect();
        let dialog_w = (screen.width() - 48.0).clamp(320.0, 440.0);
        let max_h = (screen.height() - 40.0).max(240.0);

        // Dimmed backdrop scrim behind the modal dialog.
        let mut close_requested = false;
        let backdrop = egui::Area::new(egui::Id::new("account_dialog_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::ZERO,
                    Color32::from_black_alpha(if pal.is_light { 90 } else { 155 }),
                );
                if resp.clicked() {
                    close_requested = true;
                }
            });
        let backdrop_layer = backdrop.response.layer_id;

        let frame = egui::Frame::new()
            .fill(pal.popup_bg)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(CornerRadius::same(14))
            .shadow(egui::epaint::Shadow {
                offset: [0, 10],
                blur: 28,
                spread: 0,
                color: Color32::from_black_alpha(if pal.is_light { 55 } else { 150 }),
            });

        egui::Window::new("account_dialog_modal")
            .id(egui::Id::new("account_dialog_modal"))
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .movable(false)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(dialog_w)
            .min_width(dialog_w)
            .max_width(dialog_w)
            .default_height(max_h)
            .max_height(max_h)
            .frame(frame)
            .show(ctx, |ui| {
                let modal_layer = ui.layer_id();
                ctx.memory_mut(|m| m.areas_mut().set_sublayer(backdrop_layer, modal_layer));
                ui.set_width(dialog_w);
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                // Dialog header: Title + live status pill + close button.
                pad(ui, 18.0, 14.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Roblox Account")
                                .font(FontId::new(15.5, FontFamily::Name("bold".into())))
                                .color(pal.text),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // Close button
                            let (cr, cresp) = ui.allocate_exact_size(Vec2::new(26.0, 26.0), egui::Sense::click());
                            if cresp.hovered() {
                                ui.painter().rect_filled(cr, CornerRadius::same(8), pal.hover);
                            }
                            rostudio_engine::ti::paint(
                                ui.painter(),
                                cr.shrink(5.0),
                                "x",
                                if cresp.hovered() { pal.text } else { pal.text_muted },
                            );
                            if cresp.on_hover_text("Close").clicked() {
                                close_requested = true;
                            }

                            ui.add_space(8.0);

                            // Live status pill
                            let (badge_label, badge_dot) = if self.game.account.quick.is_some() {
                                ("Waiting for browser", Some(pal.accent))
                            } else if matches!(self.game.account.state, SessionState::Checking(_)) || self.game.account.busy() {
                                ("Loading account…", Some(pal.accent))
                            } else if self.game.account.signed_in() {
                                if self.start.busy() || self.cloud.busy() {
                                    ("Syncing places…", Some(pal.success))
                                } else {
                                    ("Signed in", Some(pal.success))
                                }
                            } else {
                                ("Not signed in", Some(pal.text_dim))
                            };
                            obsidian_chrome::obsidian_status_badge(ui, badge_label, badge_dot);
                        });
                    });
                });

                divider(ui);

                egui::ScrollArea::vertical()
                    .id_salt("account_dialog_scroll")
                    .max_height((max_h - 60.0).max(160.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(dialog_w);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        self.account_contents(ui);
                    });
            });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close_requested = true;
        }
        if close_requested {
            self.game.account.open = false;
            // Keep an active browser quick sign-in alive if user dismisses the dialog
            // so switching back from Android's browser doesn't discard the code.
            if self.game.account.quick.is_none() {
                self.game.account.adding = false;
                self.game.account.cookie_input.clear();
                self.game.account.add_error = None;
            }
        }
    }

    fn account_contents(&mut self, ui: &mut egui::Ui) {
        enum Do {
            Switch(u64),
            Remove(u64),
            SignOut,
            Retry,
            BrowserSignIn,
        }
        let pal = theme::current();
        let mut todo: Option<Do> = None;
        let syncing_cloud = self.start.busy() || self.cloud.busy();
        let a = &mut self.game.account;
        let accounts = a.accounts();
        let signed = a.signed_in();
        let checking = matches!(a.state, SessionState::Checking(_));
        let busy = a.busy();
        let active = a.active_id();
        let me = active.and_then(|id| accounts.iter().find(|x| x.id == id).cloned());

        // Keep dialog animated while checking, syncing, or waiting for avatar/browser.
        if checking || busy || syncing_cloud || a.quick.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
        }

        // Profile / Session status card.
        pad(ui, 18.0, 14.0, |ui| {
            egui::Frame::new()
                .fill(pal.card)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        match (&me, signed || checking) {
                            (Some(m), true) => paint_circular_headshot_widget(ui, a, m.id, &m.name, 50.0),
                            _ if checking || busy => spinner_plate(ui, 50.0),
                            _ => icon_plate(ui, "user", 50.0),
                        }
                        ui.add_space(14.0);
                        ui.vertical(|ui| {
                            ui.add_space(2.0);
                            match (&me, signed, checking) {
                                (Some(m), true, _) => {
                                    ui.label(
                                        RichText::new(disp(m))
                                            .font(FontId::new(16.0, FontFamily::Name("bold".into())))
                                            .color(pal.text),
                                    );
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(format!("@{}", m.name))
                                            .size(12.5)
                                            .color(pal.text_muted),
                                    );
                                    ui.add_space(6.0);
                                    if busy || syncing_cloud {
                                        ui.horizontal(|ui| {
                                            ui.add(egui::Spinner::new().size(11.0).color(pal.accent));
                                            ui.add_space(6.0);
                                            let detail = if busy {
                                                "Loading account profile & avatar…"
                                            } else {
                                                "Loading your Roblox places & experiences…"
                                            };
                                            ui.label(RichText::new(detail).size(11.5).color(pal.text_muted));
                                        });
                                    } else {
                                        let avatar = match a.avatar() {
                                            Some(l) => if l.r15 { "R15 Avatar" } else { "R6 Avatar" },
                                            None => "Default Avatar",
                                        };
                                        let storage = match a.source {
                                            Some(CookieSource::Keyring) | Some(CookieSource::File { imported: true }) => "Keyring",
                                            _ => "Saved Session",
                                        };
                                        let id_str = active.map(|i| format!("ID {i}")).unwrap_or_default();
                                        ui.label(
                                            RichText::new(format!("{id_str}  ·  {avatar}  ·  {storage}"))
                                                .size(11.5)
                                                .color(pal.text_dim),
                                        );
                                    }
                                }
                                (_, _, true) => {
                                    let who = match &a.state {
                                        SessionState::Checking(Some(w)) => w.clone(),
                                        _ => "Loading account…".into(),
                                    };
                                    ui.label(
                                        RichText::new(who)
                                            .font(FontId::new(15.5, FontFamily::Name("bold".into())))
                                            .color(pal.text),
                                    );
                                    ui.add_space(5.0);
                                    ui.horizontal(|ui| {
                                        ui.add(egui::Spinner::new().size(12.0).color(pal.accent));
                                        ui.add_space(7.0);
                                        ui.label(
                                            RichText::new("Connecting to Roblox & verifying session…")
                                                .size(12.0)
                                                .color(pal.text_muted),
                                        );
                                    });
                                }
                                _ => {
                                    ui.label(
                                        RichText::new("Not signed in")
                                            .font(FontId::new(15.5, FontFamily::Name("bold".into())))
                                            .color(pal.text),
                                    );
                                    ui.add_space(3.0);
                                    ui.label(
                                        RichText::new("Sign in to open your cloud places, Team Create sessions, and Toolbox assets.")
                                            .size(12.0)
                                            .color(pal.text_muted),
                                    );
                                }
                            }
                        });
                    });

                    if let SessionState::SignedOut(why) = &a.state {
                        if why != "signed out" && !why.starts_with("signed out (") {
                            ui.add_space(10.0);
                            ui.label(RichText::new(why).size(12.0).color(pal.warning));
                        }
                    }
                });
        });

        if a.adding || (!signed && !checking && accounts.is_empty()) {
            divider(ui);
            pad(ui, 18.0, 14.0, |ui| {
                // Primary option: Sign in with browser (Quick Sign-in).
                if let Some(q) = &mut a.quick {
                    let code = q.code.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let note = q.note.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    egui::Frame::new()
                        .fill(pal.card)
                        .stroke(Stroke::new(1.0, pal.border))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::symmetric(14, 14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical_centered(|ui| {
                                match &code {
                                    Some(c) => {
                                        ui.label(
                                            RichText::new("Enter this code on Roblox")
                                                .font(FontId::new(12.5, FontFamily::Name("medium".into())))
                                                .color(pal.text_muted),
                                        );
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(c)
                                                .size(28.0)
                                                .monospace()
                                                .strong()
                                                .color(pal.text),
                                        );
                                        if q.copied {
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new("Code copied to clipboard — paste it on roblox.com")
                                                    .size(11.5)
                                                    .color(pal.success),
                                            );
                                        }
                                        ui.add_space(10.0);
                                        ui.horizontal(|ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(RichText::new("Copy Code").size(12.0).color(pal.text_on_accent))
                                                        .fill(pal.accent)
                                                        .corner_radius(CornerRadius::same(theme::PILL_ROUNDING))
                                                        .min_size(Vec2::new(92.0, 28.0)),
                                                )
                                                .clicked()
                                            {
                                                copy_login_code(ui.ctx(), c);
                                                q.copied = true;
                                            }
                                            ui.add_space(8.0);
                                            if ui
                                                .add(
                                                    egui::Button::new(RichText::new("Open Browser Again").size(12.0).color(pal.text))
                                                        .fill(pal.pill_bg)
                                                        .stroke(Stroke::new(1.0, pal.border))
                                                        .corner_radius(CornerRadius::same(theme::PILL_ROUNDING))
                                                        .min_size(Vec2::new(132.0, 28.0)),
                                                )
                                                .clicked()
                                            {
                                                copy_login_code(ui.ctx(), c);
                                                q.copied = true;
                                                q.opened = false;
                                            }
                                        });
                                    }
                                    None => {
                                        ui.horizontal(|ui| {
                                            ui.add(egui::Spinner::new().size(14.0).color(pal.accent));
                                            ui.add_space(8.0);
                                            ui.label(RichText::new("Requesting login code from Roblox…").size(12.5).color(pal.text));
                                        });
                                    }
                                }
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().size(10.0).color(pal.text_muted));
                                    ui.add_space(6.0);
                                    ui.label(RichText::new(note).size(11.5).color(pal.text_muted));
                                });
                            });
                        });
                    if let Some(c) = code.as_deref().filter(|_| !q.opened) {
                        copy_login_code(ui.ctx(), c);
                        q.copied = true;
                        q.opened = true;
                        crate::browser::open_url(ui.ctx(), rostudio_account::quick_login::CONFIRM_URL);
                    }
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                } else {
                    let browser = ui.add_enabled(
                        !busy,
                        egui::Button::new(
                            RichText::new("Sign in with Browser")
                                .font(FontId::new(13.5, FontFamily::Name("bold".into())))
                                .color(pal.text_on_accent),
                        )
                        .fill(pal.accent)
                        .corner_radius(CornerRadius::same(theme::PILL_ROUNDING))
                        .min_size(Vec2::new(ui.available_width(), 36.0)),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Opens roblox.com with a one-time code to confirm your account securely.")
                            .size(11.5)
                            .color(pal.text_muted),
                    );
                    if browser.clicked() {
                        todo = Some(Do::BrowserSignIn);
                    }
                }

                ui.add_space(14.0);
                ui.label(
                    RichText::new("Or paste .ROBLOSECURITY cookie")
                        .font(FontId::new(12.5, FontFamily::Name("medium".into())))
                        .color(pal.text),
                );
                ui.add_space(6.0);
                let field = ui.add(
                    egui::TextEdit::singleline(&mut a.cookie_input)
                        .password(true)
                        .hint_text("Paste .ROBLOSECURITY cookie")
                        .margin(egui::vec2(10.0, 8.0))
                        .desired_width(f32::INFINITY),
                );
                if a.adding
                    && a.quick.is_none()
                    && a.cookie_input.is_empty()
                    && !field.has_focus()
                    && !field.lost_focus()
                    && a.add_error.is_none()
                {
                    field.request_focus();
                }
                if let Some(e) = &a.add_error {
                    ui.add_space(6.0);
                    ui.label(RichText::new(e).size(12.0).color(pal.danger));
                }

                ui.add_space(12.0);
                let mut go = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let row = Vec2::new(ui.available_width(), 34.0);
                ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let ready = !busy && !a.cookie_input.trim().is_empty();
                    let label = if busy { "Signing in…" } else { "Sign in with Cookie" };
                    go |= ui
                        .add_enabled(
                            ready,
                            egui::Button::new(
                                RichText::new(label)
                                    .font(FontId::new(12.5, FontFamily::Name("medium".into())))
                                    .color(if ready { pal.text } else { pal.text_dim }),
                            )
                            .fill(pal.pill_bg)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(theme::PILL_ROUNDING))
                            .min_size(Vec2::new(136.0, 32.0)),
                        )
                        .clicked();
                    if (signed || !accounts.is_empty() || a.quick.is_some())
                        && ui
                            .add(
                                egui::Button::new(RichText::new("Cancel").size(12.5).color(pal.text_muted))
                                    .fill(Color32::TRANSPARENT)
                                    .corner_radius(CornerRadius::same(theme::PILL_ROUNDING))
                                    .min_size(Vec2::new(72.0, 32.0)),
                            )
                            .clicked()
                    {
                        if let Some(q) = &a.quick {
                            q.cancel();
                        }
                        a.adding = false;
                        a.cookie_input.clear();
                        a.add_error = None;
                    }
                });
                if go && !busy && !a.cookie_input.trim().is_empty() {
                    a.add_account();
                }
            });
        } else {
            // Other saved accounts: click to switch.
            let others: Vec<&SavedAccount> =
                accounts.iter().filter(|x| Some(x.id) != active || !(signed || checking)).collect();
            if !others.is_empty() {
                divider(ui);
                pad(ui, 18.0, 8.0, |ui| {
                    ui.label(
                        RichText::new("SWITCH ACCOUNT")
                            .font(FontId::new(10.5, FontFamily::Name("bold".into())))
                            .color(pal.text_dim),
                    );
                });
                for x in &others {
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), egui::Sense::click());
                    let hover = resp.hovered() && !busy;
                    if hover {
                        ui.painter().rect_filled(r.shrink2(Vec2::new(10.0, 2.0)), 8.0, pal.hover);
                    }
                    let head = egui::Rect::from_min_size(egui::pos2(r.min.x + 18.0, r.center().y - 15.0), Vec2::new(30.0, 30.0));
                    paint_circular_headshot_at(ui, a, head, x.id, &x.name);
                    let tx = head.max.x + 12.0;
                    ui.painter().text(egui::pos2(tx, r.center().y - 7.0), egui::Align2::LEFT_CENTER, disp(x), FontId::proportional(13.5), pal.text);
                    ui.painter().text(egui::pos2(tx, r.center().y + 8.0), egui::Align2::LEFT_CENTER, format!("@{}", x.name), FontId::proportional(11.5), pal.text_muted);
                    let xr = egui::Rect::from_center_size(egui::pos2(r.max.x - 28.0, r.center().y), Vec2::new(24.0, 24.0));
                    let mut on_x = false;
                    if a.confirm_remove == Some(x.id) {
                        let rr = egui::Rect::from_min_max(egui::pos2(r.max.x - 98.0, r.center().y - 13.0), egui::pos2(r.max.x - 16.0, r.center().y + 13.0));
                        let b = ui.put(rr, egui::Button::new(RichText::new("Remove").size(12.0).color(pal.text_on_accent)).fill(pal.danger).corner_radius(CornerRadius::same(12)));
                        if b.clicked() {
                            todo = Some(Do::Remove(x.id));
                        }
                        on_x = true;
                    } else if hover || resp.hovered() {
                        let xh = ui.interact(xr, ui.id().with(("remove", x.id)), egui::Sense::click());
                        if xh.hovered() {
                            ui.painter().rect_filled(xr, 6.0, pal.pill_hover);
                        }
                        rostudio_engine::ti::paint(ui.painter(), xr.shrink(5.0), "x", if xh.hovered() { pal.text } else { pal.text_muted });
                        if xh.clicked() {
                            a.confirm_remove = Some(x.id);
                        }
                        on_x = xh.hovered();
                        xh.on_hover_text("Remove saved account");
                    }
                    if resp.clicked() && !on_x && !busy {
                        todo = Some(Do::Switch(x.id));
                    }
                }
                if let Some(e) = &a.add_error {
                    pad(ui, 18.0, 6.0, |ui| {
                        ui.label(RichText::new(e).size(12.0).color(pal.danger));
                    });
                }
            }

            divider(ui);
            pad(ui, 10.0, 6.0, |ui| {
                if pop_row(ui, "user-plus", "Add another account", !busy).clicked() {
                    a.adding = true;
                    a.add_error = None;
                    a.confirm_remove = None;
                }
                if signed {
                    if pop_row(ui, "logout", "Sign out", !busy).clicked() {
                        todo = Some(Do::SignOut);
                    }
                } else if pop_row(ui, "refresh", "Check session again", !busy).clicked() {
                    todo = Some(Do::Retry);
                }
            });
        }

        match todo {
            Some(Do::Switch(id)) => {
                a.confirm_remove = None;
                a.switch_to(id);
            }
            Some(Do::Remove(id)) => {
                a.confirm_remove = None;
                a.remove_account(id);
            }
            Some(Do::SignOut) => a.sign_out(),
            Some(Do::Retry) => a.sign_in(),
            Some(Do::BrowserSignIn) => a.browser_sign_in(),
            None => {}
        }
    }

    /// Paints the top-right account profile circle with the signed-in user's
    /// circular avatar headshot (falling back to the default user icon).
    pub(crate) fn paint_account_avatar(&mut self, ui: &egui::Ui, r: egui::Rect) {
        let pal = theme::current();
        let signed = self.game.account.signed_in();
        let fill = if signed { pal.accent } else { pal.pill_bg };
        ui.painter().circle_filled(r.center(), r.width() * 0.5, fill);
        if let Some(id) = self.game.account.user_id() {
            if let Some(tex) = poll_circular_headshot(ui.ctx(), id)
                .or_else(|| self.game.account.head_texture(id).cloned())
            {
                egui::Image::new(&tex).corner_radius(r.width() * 0.5).paint_at(ui, r);
                return;
            }
        }
        let icon_col = if signed { pal.text_on_accent } else { pal.text };
        rostudio_engine::ti::paint(ui.painter(), r.shrink(5.0), "user", icon_col);
    }
}

fn disp(a: &SavedAccount) -> &str {
    if a.display_name.is_empty() { &a.name } else { &a.display_name }
}

/// A section with side and vertical padding.
fn pad(ui: &mut egui::Ui, x: f32, y: f32, f: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(x as i8, y as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            f(ui);
        });
}

fn divider(ui: &mut egui::Ui) {
    let pal = theme::current();
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 0.0, pal.divider);
}

/// A round plate with an icon (no headshot).
fn icon_plate(ui: &mut egui::Ui, icon: &str, size: f32) {
    let pal = theme::current();
    let (r, _) = ui.allocate_exact_size(Vec2::new(size, size), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), size * 0.5, pal.pill_bg);
    ui.painter().circle_stroke(r.center(), size * 0.5, Stroke::new(1.0, pal.border));
    rostudio_engine::ti::paint(ui.painter(), r.shrink(size * 0.25), icon, pal.text_muted);
}

/// A round plate with a centered spinner while loading an account session.
fn spinner_plate(ui: &mut egui::Ui, size: f32) {
    let pal = theme::current();
    let (r, _) = ui.allocate_exact_size(Vec2::new(size, size), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), size * 0.5, pal.pill_bg);
    ui.painter().circle_stroke(r.center(), size * 0.5, Stroke::new(1.0, pal.border));
    ui.put(
        r.shrink(size * 0.26),
        egui::Spinner::new().size(size * 0.44).color(pal.accent),
    );
}

/// A full-width menu row: icon and label, hover highlight.
fn pop_row(ui: &mut egui::Ui, icon: &str, label: &str, enabled: bool) -> egui::Response {
    let pal = theme::current();
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), sense);
    if enabled && resp.hovered() {
        ui.painter().rect_filled(r.shrink2(Vec2::new(6.0, 2.0)), 8.0, pal.hover);
    }
    let c = if enabled { pal.text } else { pal.text_dim };
    let ir = egui::Rect::from_center_size(egui::pos2(r.min.x + 26.0, r.center().y), Vec2::new(17.0, 17.0));
    rostudio_engine::ti::paint(ui.painter(), ir, icon, if enabled { pal.text_muted } else { pal.divider });
    ui.painter().text(egui::pos2(r.min.x + 48.0, r.center().y), egui::Align2::LEFT_CENTER, label, FontId::proportional(13.5), c);
    resp.on_hover_cursor(if enabled { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Default })
}
