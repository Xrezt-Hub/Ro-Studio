//! Full-screen Obsidian pre-launch bootstrapper & setup screen for Android.
//!
//! Runs before the Home/Start Page opens so the user sees:
//! 1. GitHub release update check (and in-place APK download + installer launch).
//! 2. First-launch Studio built-in content download with live package & MB progress
//!    (fast-paths cleanly when already cached so offline launches work without internet).
//! 3. Reflection API dump warmup, then smooth transition into Home/Editor.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{Color32, CornerRadius, FontFamily, FontId, Rect, RichText, Stroke, Vec2};
use rostudio_core::studio_content::{self, DownloadUiStatus};

use crate::obsidian_chrome;
use crate::studio_ui::theme;
use crate::update::{UpdateStageKind, Updater};

const UPDATE_CHECK_SOFT_TIMEOUT: Duration = Duration::from_secs(5);
const API_LOAD_SOFT_TIMEOUT: Duration = Duration::from_secs(4);
const DONE_SETTLE_DELAY: Duration = Duration::from_millis(180);
const RARE_LOGO_THRESHOLD_PER_MILLE: u64 = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    CheckingUpdates,
    UpdatePrompt,
    DownloadingUpdate,
    UpdateInstalled,
    UpdateFailed,
    CheckingAssets,
    DownloadingAssets,
    AssetsOffline(String),
    Finalizing(Instant),
    Done,
}

pub struct Bootstrapper {
    phase: Phase,
    started_at: Instant,
    phase_started: Instant,
    continued_offline: bool,
    assets_started: bool,
    use_rare_logo: bool,
}

impl Default for Bootstrapper {
    fn default() -> Self {
        Self::new()
    }
}

impl Bootstrapper {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            phase: Phase::CheckingUpdates,
            started_at: now,
            phase_started: now,
            continued_offline: false,
            assets_started: false,
            use_rare_logo: roll_rare_logo(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.phase != Phase::Done
    }

    pub fn continued_offline(&self) -> bool {
        self.continued_offline
    }

    fn enter(&mut self, next: Phase) {
        self.phase = next;
        self.phase_started = Instant::now();
    }

    fn advance_to_assets(&mut self) {
        if studio_content::is_fully_cached() {
            self.enter(Phase::Finalizing(Instant::now()));
            return;
        }
        self.enter(Phase::CheckingAssets);
    }

    fn start_asset_download(&mut self) {
        if !self.assets_started {
            self.assets_started = true;
            if crate::android::jni::network_available().unwrap_or(true) {
                studio_content::spawn_background_install_if_missing();
            } else {
                studio_content::set_offline_error(
                    "No internet connection detected. Connect to Wi-Fi or mobile data to download Studio's built-in assets (character rigs, player scripts, fonts, and textures) so you can use Ro-Studio offline later.",
                );
            }
        }
    }

    /// Drives the bootstrapper state machine and renders the full-screen Obsidian
    /// setup screen with a lightweight drifting blurry white ambient background glow.
    /// Call before `start_page_ui` while `is_active()` is true.
    pub fn show(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, updater: &mut Updater) {
        self.tick(updater);
        if self.phase == Phase::Done {
            ctx.request_repaint();
            return;
        }

        // Smooth 60 FPS ambient drift & progress bar shimmer while active.
        ctx.request_repaint_after(Duration::from_millis(16));

        let snap = updater.snapshot();
        let asset_prog = studio_content::download_progress();
        let pal = theme::current();
        let elapsed_t = self.started_at.elapsed().as_secs_f32();

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.canvas).inner_margin(egui::Margin::ZERO))
            .show(ui, |ui| {
                let avail = ui.available_rect_before_wrap();

                // Full-screen smooth drifting blurry white gradient glow (zero allocations / shaders).
                obsidian_chrome::paint_ambient_white_glow(ctx, ui.painter(), avail, elapsed_t, 1.0);

                // Spacious centered layout directly on the full-screen canvas (no cramped box).
                let content_w = (avail.width() * 0.60).clamp(280.0, 560.0).min((avail.width() - 40.0).max(240.0));
                let content_h: f32 = match &self.phase {
                    Phase::UpdatePrompt | Phase::UpdateFailed | Phase::AssetsOffline(_) => 290.0,
                    _ => 240.0,
                };
                let content_h = content_h.min((avail.height() - 32.0).max(190.0));
                let content_rect = Rect::from_center_size(avail.center(), Vec2::new(content_w, content_h));
                let bar_w = (content_w * 0.88).clamp(220.0, 480.0);
                let title_size = (avail.height() * 0.145).clamp(44.0, 64.0);

                ui.scope_builder(egui::UiBuilder::new().max_rect(content_rect), |ui| {
                    ui.vertical_centered(|ui| {
                        // Rare 1.5% splash Easter egg mark above the wordmark when rolled.
                        if self.use_rare_logo {
                            crate::icons::rare_splash_logo(ui, 44.0);
                            ui.add_space(6.0);
                        }

                        // Large calligraphic cursive "Ro-Studio" hero wordmark.
                        ui.label(
                            RichText::new("Ro-Studio")
                                .font(theme::cursive_font(title_size))
                                .color(pal.text),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(format!("v{}  •  Android", env!("CARGO_PKG_VERSION")))
                                .font(FontId::new(12.0, FontFamily::Name("medium".into())))
                                .color(pal.text_muted),
                        );
                        ui.add_space(28.0);

                        match self.phase.clone() {
                            Phase::CheckingUpdates => {
                                obsidian_chrome::paint_shimmer_progress_bar(ui, bar_w, 9.0, None, elapsed_t, 1.0);
                                ui.add_space(16.0);
                                ui.label(
                                    RichText::new("Checking for updates…")
                                        .font(FontId::new(14.0, FontFamily::Name("medium".into())))
                                        .color(pal.text),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Verifying latest release & offline cache")
                                        .size(12.0)
                                        .color(pal.text_muted),
                                );
                            }
                            Phase::UpdatePrompt => {
                                let ver = snap.version.as_deref().unwrap_or("new version");
                                ui.label(
                                    RichText::new(format!("Update available: {ver}"))
                                        .font(FontId::new(15.5, FontFamily::Name("bold".into())))
                                        .color(pal.text),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Install the latest Ro-Studio release now before opening.")
                                        .size(12.5)
                                        .color(pal.text_muted),
                                );
                                ui.add_space(20.0);
                                action_row(ui, bar_w, "Update Now", "Skip for Now", |primary| {
                                    if primary {
                                        updater.start_install();
                                        self.enter(Phase::DownloadingUpdate);
                                    } else {
                                        updater.skip_update();
                                        self.advance_to_assets();
                                    }
                                });
                            }
                            Phase::DownloadingUpdate => {
                                let frac = (snap.bytes_total > 0)
                                    .then(|| (snap.bytes_done as f32 / snap.bytes_total as f32).clamp(0.0, 1.0));
                                obsidian_chrome::paint_shimmer_progress_bar(ui, bar_w, 9.0, frac, elapsed_t, 1.0);
                                ui.add_space(16.0);
                                let ver = snap.version.as_deref().unwrap_or("update");
                                ui.label(
                                    RichText::new(format!("Downloading Ro-Studio {ver}…"))
                                        .font(FontId::new(14.0, FontFamily::Name("medium".into())))
                                        .color(pal.text),
                                );
                                ui.add_space(4.0);
                                let sub = format_bytes_progress(snap.bytes_done, snap.bytes_total);
                                ui.label(RichText::new(sub).size(12.0).color(pal.text_muted));
                            }
                            Phase::UpdateInstalled => {
                                obsidian_chrome::paint_shimmer_progress_bar(ui, bar_w, 9.0, Some(1.0), elapsed_t, 1.0);
                                ui.add_space(16.0);
                                ui.label(
                                    RichText::new("Update ready to install")
                                        .font(FontId::new(14.5, FontFamily::Name("bold".into())))
                                        .color(pal.text),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Confirm the Android installer prompt to finish updating.")
                                        .size(12.0)
                                        .color(pal.text_muted),
                                );
                                ui.add_space(18.0);
                                action_row(ui, bar_w, "Open Installer", "Continue", |primary| {
                                    if primary {
                                        updater.retry_install_prompt();
                                    } else {
                                        self.advance_to_assets();
                                    }
                                });
                            }
                            Phase::UpdateFailed => {
                                let err = snap.error.as_deref().unwrap_or("Update download failed.");
                                ui.label(
                                    RichText::new("Could not install update")
                                        .font(FontId::new(14.5, FontFamily::Name("bold".into())))
                                        .color(pal.danger),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(truncate_str(err, 110))
                                        .size(12.0)
                                        .color(pal.text_muted),
                                );
                                ui.add_space(18.0);
                                action_row(ui, bar_w, "Retry", "Continue", |primary| {
                                    if primary {
                                        updater.start_install();
                                        self.enter(Phase::DownloadingUpdate);
                                    } else {
                                        self.advance_to_assets();
                                    }
                                });
                            }
                            Phase::CheckingAssets => {
                                obsidian_chrome::paint_shimmer_progress_bar(ui, bar_w, 9.0, None, elapsed_t, 1.0);
                                ui.add_space(16.0);
                                ui.label(
                                    RichText::new("Checking Studio assets…")
                                        .font(FontId::new(14.0, FontFamily::Name("medium".into())))
                                        .color(pal.text),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Preparing offline-ready Studio packages")
                                        .size(12.0)
                                        .color(pal.text_muted),
                                );
                            }
                            Phase::DownloadingAssets => {
                                let byte_f = (asset_prog.bytes_total > 0).then(|| {
                                    (asset_prog.bytes_done as f32 / asset_prog.bytes_total as f32)
                                        .clamp(0.0, 1.0)
                                });
                                let frac = if asset_prog.packages_total > 0 {
                                    let pkg_f = asset_prog.packages_done as f32
                                        / asset_prog.packages_total as f32;
                                    Some((pkg_f.max(byte_f.unwrap_or(0.0) * 0.95)).clamp(0.03, 0.99))
                                } else {
                                    byte_f.map(|f| f.clamp(0.03, 0.99))
                                };
                                obsidian_chrome::paint_shimmer_progress_bar(ui, bar_w, 9.0, frac, elapsed_t, 1.0);
                                ui.add_space(16.0);
                                let raw_stage = if asset_prog.stage.is_empty() {
                                    "Downloading Studio assets…"
                                } else {
                                    asset_prog.stage.as_str()
                                };
                                let stage = raw_stage
                                    .strip_prefix("Studio content: ")
                                    .unwrap_or(raw_stage);
                                ui.label(
                                    RichText::new(truncate_str(stage, 64))
                                        .font(FontId::new(14.0, FontFamily::Name("medium".into())))
                                        .color(pal.text),
                                );
                                ui.add_space(4.0);
                                let detail = if asset_prog.packages_total > 0 && asset_prog.bytes_done > 0 {
                                    if asset_prog.bytes_total >= asset_prog.bytes_done && asset_prog.bytes_total > 0 {
                                        format!(
                                            "Package {}/{}  ·  {:.1} / {:.1} MB downloaded",
                                            asset_prog.packages_done.min(asset_prog.packages_total),
                                            asset_prog.packages_total,
                                            asset_prog.bytes_done as f64 / 1_048_576.0,
                                            asset_prog.bytes_total as f64 / 1_048_576.0,
                                        )
                                    } else {
                                        format!(
                                            "Package {}/{}  ·  {:.1} MB downloaded (saved for offline use)",
                                            asset_prog.packages_done.min(asset_prog.packages_total),
                                            asset_prog.packages_total,
                                            asset_prog.bytes_done as f64 / 1_048_576.0
                                        )
                                    }
                                } else if asset_prog.bytes_done > 0 {
                                    format_bytes_progress(asset_prog.bytes_done, asset_prog.bytes_total)
                                } else {
                                    "First-time setup — works offline once downloaded".to_string()
                                };
                                ui.label(RichText::new(detail).size(12.0).color(pal.text_muted));
                            }
                            Phase::AssetsOffline(err) => {
                                ui.label(
                                    RichText::new("First-Time Asset Setup Needed")
                                        .font(FontId::new(15.0, FontFamily::Name("bold".into())))
                                        .color(pal.output_warn),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(truncate_str(&err, 130))
                                        .size(12.0)
                                        .color(pal.text_muted),
                                );
                                ui.add_space(18.0);
                                action_row(ui, bar_w, "Retry Download", "Continue Offline", |primary| {
                                    if primary {
                                        self.assets_started = true;
                                        studio_content::retry_background_install();
                                        self.enter(Phase::DownloadingAssets);
                                    } else {
                                        self.continued_offline = true;
                                        self.enter(Phase::Finalizing(Instant::now()));
                                    }
                                });
                            }
                            Phase::Finalizing(_) => {
                                obsidian_chrome::paint_shimmer_progress_bar(ui, bar_w, 9.0, Some(1.0), elapsed_t, 1.0);
                                ui.add_space(16.0);
                                ui.label(
                                    RichText::new("Opening Ro-Studio…")
                                        .font(FontId::new(14.0, FontFamily::Name("medium".into())))
                                        .color(pal.text),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("All checks complete — ready for offline & online use")
                                        .size(12.0)
                                        .color(pal.text_muted),
                                );
                            }
                            Phase::Done => {}
                        }
                    });
                });
            });
    }

    fn tick(&mut self, updater: &Updater) {
        let snap = updater.snapshot();
        match &self.phase {
            Phase::CheckingUpdates => {
                let offline = !crate::android::jni::network_available().unwrap_or(true);
                if offline || updater.is_snoozed() {
                    self.advance_to_assets();
                    return;
                }
                match snap.stage {
                    UpdateStageKind::Available => self.enter(Phase::UpdatePrompt),
                    UpdateStageKind::Downloading => self.enter(Phase::DownloadingUpdate),
                    UpdateStageKind::Installed => self.enter(Phase::UpdateInstalled),
                    UpdateStageKind::Failed => self.enter(Phase::UpdateFailed),
                    UpdateStageKind::Current => self.advance_to_assets(),
                    UpdateStageKind::Checking => {
                        if self.phase_started.elapsed() >= UPDATE_CHECK_SOFT_TIMEOUT {
                            self.advance_to_assets();
                        }
                    }
                }
            }
            Phase::UpdatePrompt => match snap.stage {
                UpdateStageKind::Downloading => self.enter(Phase::DownloadingUpdate),
                UpdateStageKind::Installed => self.enter(Phase::UpdateInstalled),
                UpdateStageKind::Failed => self.enter(Phase::UpdateFailed),
                UpdateStageKind::Current => self.advance_to_assets(),
                _ => {}
            },
            Phase::DownloadingUpdate => match snap.stage {
                UpdateStageKind::Installed => self.enter(Phase::UpdateInstalled),
                UpdateStageKind::Failed => self.enter(Phase::UpdateFailed),
                UpdateStageKind::Current => self.advance_to_assets(),
                _ => {}
            },
            Phase::UpdateInstalled | Phase::UpdateFailed => {}
            Phase::CheckingAssets => {
                if studio_content::is_fully_cached() {
                    self.enter(Phase::Finalizing(Instant::now()));
                    return;
                }
                self.start_asset_download();
                self.enter(Phase::DownloadingAssets);
            }
            Phase::DownloadingAssets => {
                if studio_content::is_fully_cached() {
                    self.enter(Phase::Finalizing(Instant::now()));
                    return;
                }
                match studio_content::download_ui_status() {
                    DownloadUiStatus::Ready => self.enter(Phase::Finalizing(Instant::now())),
                    DownloadUiStatus::OfflineError(err) => self.enter(Phase::AssetsOffline(err)),
                    DownloadUiStatus::Idle => {
                        if self.phase_started.elapsed() >= Duration::from_secs(2) {
                            self.enter(Phase::Finalizing(Instant::now()));
                        }
                    }
                    DownloadUiStatus::Downloading(_) => {}
                }
            }
            Phase::AssetsOffline(_) => {
                if studio_content::is_fully_cached()
                    || matches!(studio_content::download_ui_status(), DownloadUiStatus::Ready)
                {
                    self.enter(Phase::Finalizing(Instant::now()));
                }
            }
            Phase::Finalizing(entered) => {
                let api_ready = rostudio_core::api::is_loaded();
                let elapsed = entered.elapsed();
                if (api_ready && elapsed >= DONE_SETTLE_DELAY) || elapsed >= API_LOAD_SOFT_TIMEOUT {
                    self.enter(Phase::Done);
                }
            }
            Phase::Done => {}
        }
    }
}

fn action_row(
    ui: &mut egui::Ui,
    row_w: f32,
    primary_label: &str,
    secondary_label: &str,
    mut on_click: impl FnMut(bool),
) {
    let gap = 12.0;
    let btn_w = ((row_w - gap) * 0.5).clamp(110.0, 200.0);
    let total_w = btn_w * 2.0 + gap;
    ui.allocate_ui(Vec2::new(total_w, 38.0), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            if primary_button(ui, primary_label, btn_w).clicked() {
                on_click(true);
            }
            if secondary_button(ui, secondary_label, btn_w).clicked() {
                on_click(false);
            }
        });
    });
}

fn primary_button(ui: &mut egui::Ui, label: &str, width: f32) -> egui::Response {
    let pal = theme::current();
    let btn = egui::Button::new(
        RichText::new(label)
            .font(FontId::new(13.5, FontFamily::Name("bold".into())))
            .color(pal.text_on_accent),
    )
    .fill(pal.accent)
    .corner_radius(CornerRadius::same(theme::PILL_ROUNDING))
    .min_size(Vec2::new(width, 38.0));
    let resp = ui.add(btn);
    if resp.hovered() {
        ui.painter().rect_filled(
            resp.rect,
            CornerRadius::same(theme::PILL_ROUNDING),
            Color32::from_rgba_unmultiplied(
                pal.accent_hover.r(),
                pal.accent_hover.g(),
                pal.accent_hover.b(),
                30,
            ),
        );
    }
    resp
}

fn secondary_button(ui: &mut egui::Ui, label: &str, width: f32) -> egui::Response {
    let pal = theme::current();
    let btn = egui::Button::new(
        RichText::new(label)
            .font(FontId::new(13.5, FontFamily::Name("medium".into())))
            .color(pal.text),
    )
    .fill(pal.pill_bg)
    .stroke(Stroke::new(1.0, pal.border))
    .corner_radius(CornerRadius::same(theme::PILL_ROUNDING))
    .min_size(Vec2::new(width, 38.0));
    ui.add(btn)
}

fn format_bytes_progress(done: u64, total: u64) -> String {
    let mb = |b: u64| b as f64 / 1_048_576.0;
    if total > 0 {
        let pct = ((done as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
        format!("{:.1} / {:.1} MB ({:.0}%)", mb(done), mb(total), pct)
    } else if done > 0 {
        format!("{:.1} MB downloaded", mb(done))
    } else {
        "Connecting…".to_string()
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn is_rare_logo_hash(hash: u64) -> bool {
    (hash % 1000) < RARE_LOGO_THRESHOLD_PER_MILLE
}

fn roll_rare_logo() -> bool {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let hash = RandomState::new().hash_one((nanos, std::process::id()));
    is_rare_logo_hash(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rare_logo_threshold_matches_1_5_percent() {
        assert!(is_rare_logo_hash(0));
        assert!(is_rare_logo_hash(14));
        assert!(!is_rare_logo_hash(15));
        assert!(!is_rare_logo_hash(999));
        assert!(is_rare_logo_hash(1000));
        assert!(is_rare_logo_hash(1014));
        assert!(!is_rare_logo_hash(1015));

        let hits = (0u64..10_000).filter(|&h| is_rare_logo_hash(h)).count();
        assert_eq!(hits, 150);
    }
}
