//! Fullscreen post-update GitHub Changelog screen.
//!
//! Shown once after the user upgrades Ro-Studio to a newer version (never on
//! brand-new fresh installs). Fetches the matching GitHub Release body in a
//! background thread and renders its Markdown in a sleek, left-anchored
//! AMOLED Obsidian editorial layout with zero-overhead vertex-colored
//! `egui::Mesh` gradients. If no matching release exists, the release body is
//! empty, or the device is offline, stays completely silent and invisible.

use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Margin, Mesh, Pos2, Rect,
    Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
};

use crate::studio_ui::theme;

const RELEASES_FEED: &str = "https://api.github.com/repos/ro-stud/Ro-Studio/releases";
const DISCORD_INVITE_URL: &str = "https://discord.gg/WpWHUzXDsR";
const ANIM_DURATION_SECS: f32 = 0.22;

static FONT_BOLD: LazyLock<FontFamily> = LazyLock::new(|| FontFamily::Name("bold".into()));
static FONT_MEDIUM: LazyLock<FontFamily> = LazyLock::new(|| FontFamily::Name("medium".into()));

#[inline]
fn bold_font(size: f32) -> FontId {
    FontId::new(size, FONT_BOLD.clone())
}

#[inline]
fn medium_font(size: f32) -> FontId {
    FontId::new(size, FONT_MEDIUM.clone())
}

#[inline]
fn scale_alpha(c: Color32, alpha: f32) -> Color32 {
    let a = ((c.a() as f32) * alpha.clamp(0.0, 1.0))
        .round()
        .clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangelogAction {
    None,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdSpan {
    Text(String),
    Bold(String),
    Italic(String),
    BoldItalic(String),
    Code(String),
    Link { text: String, url: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading { level: u8, spans: Vec<MdSpan> },
    Bullet { indent: usize, spans: Vec<MdSpan> },
    Numbered { indent: usize, number: String, spans: Vec<MdSpan> },
    Quote { spans: Vec<MdSpan> },
    CodeBlock { code: String },
    Separator,
    Paragraph { spans: Vec<MdSpan> },
}

#[derive(Debug, Clone)]
pub struct ChangelogRelease {
    pub version: String,
    pub title: Option<String>,
    pub published_date: Option<String>,
    pub page_url: Option<String>,
    pub blocks: Vec<MdBlock>,
}

#[derive(Clone)]
enum Stage {
    Hidden,
    Loading,
    Ready(ChangelogRelease),
}

pub struct ChangelogScreen {
    stage: Arc<Mutex<Stage>>,
    dismissed: bool,
    shown_at: Option<Instant>,
}

impl Default for ChangelogScreen {
    fn default() -> Self {
        Self::hidden()
    }
}

/// Normalizes a version string or GitHub release tag so equivalent forms match
/// reliably: e.g. `v1.0.9r5`, `v1.0.9-r5`, `1.0.9-r5`, and `1.0.9R5` all
/// normalize to `"1.0.9-r5"`.
pub fn normalize_version_tag(tag: &str) -> String {
    let trimmed = tag.trim();
    let no_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let no_build = no_v.split('+').next().unwrap_or(no_v).trim();
    let lower = no_build.to_ascii_lowercase();

    // Normalize compact revision tags without a hyphen: `1.0.9r5` -> `1.0.9-r5`.
    if !lower.contains('-') {
        if let Some(pos) = lower.rfind('r') {
            let (head, tail) = lower.split_at(pos);
            let digits = &tail[1..];
            if !head.is_empty()
                && head.chars().last().is_some_and(|c| c.is_ascii_digit())
                && !digits.is_empty()
                && digits.chars().all(|c| c.is_ascii_digit())
            {
                return format!("{head}-{tail}");
            }
        }
    }

    lower
}

/// Returns `true` ONLY when the user upgraded the app from an earlier version:
/// - `last_seen_version` is `Some(prev)` (non-empty) and differs from `current_version`
///   after tag normalization, OR
/// - `last_seen_version` is `None` (or empty) AND `has_existing_user_data` is `true`
///   (so existing users upgrading from a release before `last_seen_version` existed
///   still see the changelog, while brand-new fresh installs do NOT).
pub fn should_show_post_update_changelog(
    last_seen_version: Option<&str>,
    current_version: &str,
    has_existing_user_data: bool,
) -> bool {
    let cur = normalize_version_tag(current_version);
    if cur.is_empty() {
        return false;
    }
    match last_seen_version.map(str::trim).filter(|s| !s.is_empty()) {
        Some(prev) => normalize_version_tag(prev) != cur,
        None => has_existing_user_data,
    }
}

/// Heuristic check for whether this device already has persisted RoStudio user
/// data from a previous installation (distinguishing an upgrade from `r4` vs. a
/// brand-new fresh install).
pub fn has_existing_user_data() -> bool {
    let cfg_dir = rostudio_core::paths::config().join("rostudio");
    cfg_dir.join("rostudio-settings.json").is_file()
        || cfg_dir.join("recent.txt").is_file()
        || cfg_dir.join("layout.json").is_file()
}

impl ChangelogScreen {
    /// Creates an inert, hidden changelog screen (used when no changelog should show).
    pub fn hidden() -> Self {
        Self {
            stage: Arc::new(Mutex::new(Stage::Hidden)),
            dismissed: true,
            shown_at: None,
        }
    }

    /// Starts the non-blocking post-update changelog check if the user updated.
    /// Does nothing and stays completely invisible on fresh installs or same-version launches.
    pub fn start(
        last_seen_version: Option<&str>,
        current_version: &str,
        has_existing_user_data: bool,
    ) -> Self {
        if !should_show_post_update_changelog(
            last_seen_version,
            current_version,
            has_existing_user_data,
        ) {
            return Self::hidden();
        }
        if std::env::var_os("ROSTUDIO_NO_UPDATE_CHECK").is_some() {
            return Self::hidden();
        }

        let stage = Arc::new(Mutex::new(Stage::Loading));
        let bg_stage = Arc::clone(&stage);
        let version = current_version.to_string();

        std::thread::Builder::new()
            .name("changelog fetch".to_string())
            .spawn(move || {
                let next = match fetch_release_for_version(&version) {
                    Some(release) => Stage::Ready(release),
                    None => Stage::Hidden,
                };
                if let Ok(mut guard) = bg_stage.lock() {
                    *guard = next;
                }
            })
            .ok();

        Self {
            stage,
            dismissed: false,
            shown_at: None,
        }
    }

    /// True only when a matching release with non-empty notes has loaded and
    /// the user has not clicked **Continue** / **Finish** yet.
    pub fn is_visible(&self) -> bool {
        if self.dismissed {
            return false;
        }
        matches!(
            &*self.stage.lock().unwrap_or_else(|e| e.into_inner()),
            Stage::Ready(_)
        )
    }

    /// Renders the fullscreen post-update changelog overlay when ready.
    /// Returns [`ChangelogAction::Finished`] when the user dismisses the screen.
    pub fn show(&mut self, ctx: &egui::Context) -> ChangelogAction {
        if self.dismissed {
            return ChangelogAction::None;
        }
        let release = {
            let guard = self.stage.lock().unwrap_or_else(|e| e.into_inner());
            match &*guard {
                Stage::Ready(rel) => rel.clone(),
                Stage::Loading | Stage::Hidden => return ChangelogAction::None,
            }
        };

        let now = Instant::now();
        let shown_at = *self.shown_at.get_or_insert(now);
        let raw_t = (now.saturating_duration_since(shown_at).as_secs_f32() / ANIM_DURATION_SECS)
            .clamp(0.0, 1.0);
        // Smooth ease-out cubic entrance; zero repaint requests once settled.
        let anim = 1.0 - (1.0 - raw_t).powi(3);
        if raw_t < 1.0 {
            ctx.request_repaint();
        }

        // Allow quick Escape dismissal on hardware keyboards.
        let mut action = ChangelogAction::None;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.dismissed = true;
            return ChangelogAction::Finished;
        }

        let pal = theme::current();
        let screen = ctx.content_rect();
        let slide_y = (1.0 - anim) * 14.0;
        let is_split = screen.width() >= 640.0;
        let stats = release_stats(&release.blocks);

        egui::Area::new(egui::Id::new("post_update_changelog_screen"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                ui.set_max_size(screen.size());

                // Fullscreen obsidian canvas consuming pointer events underneath,
                // painted with a lightweight multi-stop vertex-colored Mesh glow.
                let bg_resp = ui.allocate_rect(screen, Sense::click_and_drag());
                paint_obsidian_gradient_backdrop(ui.painter(), bg_resp.rect, &pal, anim);

                // Generous safe container margins responsive to mobile & desktop.
                let outer_pad_x = (screen.width() * 0.035).clamp(16.0, 44.0);
                let outer_pad_y = (screen.height() * 0.045).clamp(14.0, 36.0);
                let container_w = (screen.width() - outer_pad_x * 2.0).clamp(280.0, 1080.0);
                let container_x = screen.center().x - container_w * 0.5;
                let container_rect = Rect::from_min_max(
                    Pos2::new(container_x, screen.min.y + outer_pad_y + slide_y),
                    Pos2::new(
                        container_x + container_w,
                        (screen.max.y - outer_pad_y).max(screen.min.y + outer_pad_y + 220.0),
                    ),
                );

                // Subtle top-right close button for quick dismissal.
                let close_size = 34.0;
                let close_rect = Rect::from_min_size(
                    Pos2::new(
                        (screen.max.x - outer_pad_x - close_size).max(container_rect.max.x - close_size),
                        screen.min.y + outer_pad_y.min(18.0),
                    ),
                    Vec2::splat(close_size),
                );
                let close_resp = ui.allocate_rect(close_rect, Sense::click());
                if ui.is_rect_visible(close_rect) {
                    let p = ui.painter();
                    let bg = if close_resp.is_pointer_button_down_on() {
                        pal.pill_hover
                    } else if close_resp.hovered() {
                        pal.hover
                    } else {
                        scale_alpha(pal.pill_bg, 0.85 * anim)
                    };
                    p.rect(
                        close_rect,
                        CornerRadius::same(10),
                        bg,
                        Stroke::new(1.0, scale_alpha(pal.border, anim)),
                        StrokeKind::Inside,
                    );
                    let icon_col = if close_resp.hovered() {
                        pal.text
                    } else {
                        pal.text_muted
                    };
                    rostudio_engine::ti::paint(
                        p,
                        close_rect.shrink(9.0),
                        "x",
                        scale_alpha(icon_col, anim),
                    );
                }
                if close_resp.clicked() {
                    self.dismissed = true;
                    action = ChangelogAction::Finished;
                }

                ui.scope_builder(egui::UiBuilder::new().max_rect(container_rect), |ui| {
                    ui.multiply_opacity(anim);

                    if is_split {
                        if render_split_layout(ui, ctx, container_rect, &release, stats, &pal) {
                            self.dismissed = true;
                            action = ChangelogAction::Finished;
                        }
                    } else if render_compact_layout(ui, ctx, container_rect, &release, stats, &pal) {
                        self.dismissed = true;
                        action = ChangelogAction::Finished;
                    }
                });
            });

        action
    }
}

// ------------------------------------------------------------------ Split & Compact Layouts

#[derive(Clone, Copy)]
struct ReleaseStats {
    sections: usize,
    items: usize,
}

fn release_stats(blocks: &[MdBlock]) -> ReleaseStats {
    let mut sections = 0usize;
    let mut items = 0usize;
    for block in blocks {
        match block {
            MdBlock::Heading { level, .. } if *level <= 2 => sections += 1,
            MdBlock::Bullet { .. } | MdBlock::Numbered { .. } => items += 1,
            _ => {}
        }
    }
    ReleaseStats { sections, items }
}

/// Landscape / desktop two-column editorial split layout:
/// Left anchored hero column (brand + title + version + meta + actions) |
/// subtle vertical gradient hairline | Right scrollable release notes card.
fn render_split_layout(
    ui: &mut Ui,
    ctx: &egui::Context,
    rect: Rect,
    release: &ChangelogRelease,
    stats: ReleaseStats,
    pal: &theme::ThemePalette,
) -> bool {
    let mut finished = false;
    let gap = 24.0;
    let left_w = (rect.width() * 0.34).clamp(235.0, 320.0);
    let right_w = (rect.width() - left_w - gap).max(260.0);

    let left_rect = Rect::from_min_size(rect.min, Vec2::new(left_w, rect.height()));
    let divider_x = left_rect.max.x + gap * 0.5;
    let right_rect = Rect::from_min_size(
        Pos2::new(left_rect.max.x + gap, rect.min.y),
        Vec2::new(right_w, rect.height()),
    );

    // Subtle vertical gradient hairline divider between hero column and notes pane.
    let div_rect = Rect::from_min_max(
        Pos2::new(divider_x - 0.5, rect.min.y + 12.0),
        Pos2::new(divider_x + 0.5, rect.max.y - 12.0),
    );
    paint_gradient_bar(
        ui.painter(),
        div_rect,
        Color32::TRANSPARENT,
        if pal.is_light {
            Color32::from_rgba_unmultiplied(0x63, 0x66, 0xF1, 0x55)
        } else {
            Color32::from_rgba_unmultiplied(0x63, 0x66, 0xF1, 0x70)
        },
        Color32::TRANSPARENT,
        false,
    );

    // ---- Left Hero Column ----
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(left_rect)
            .layout(Layout::top_down(Align::LEFT)),
        |ui| {
            ui.set_width(left_w);
            ui.set_min_height(left_rect.height());

            // Subtle atmospheric header card wash on the left column top.
            let hero_wash = Rect::from_min_size(
                left_rect.min,
                Vec2::new(left_w, (left_rect.height() * 0.42).min(210.0)),
            );
            paint_hero_header_wash(ui.painter(), hero_wash, pal);

            // Top editorial title block with left vertical gradient accent bar.
            render_left_hero_header(ui, ctx, release, stats, pal, false);

            // Bottom-pinned action stack (Discord + Continue/Finish).
            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                ui.set_width(left_w);
                if continue_button(ui, left_w, pal).clicked() {
                    finished = true;
                }
                ui.add_space(10.0);
                if discord_button(ui, left_w, pal).clicked() {
                    crate::browser::open_url(ctx, DISCORD_INVITE_URL);
                }
            });
        },
    );

    // ---- Right Scrollable Release Notes Card ----
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(right_rect)
            .layout(Layout::top_down(Align::LEFT)),
        |ui| {
            render_notes_card(ui, ctx, right_w, right_rect.height(), &release.blocks, pal);
        },
    );

    finished
}

/// Compact / portrait layout: left-aligned editorial header on top, scrollable
/// release notes card in the middle, Discord + Continue action row pinned below.
fn render_compact_layout(
    ui: &mut Ui,
    ctx: &egui::Context,
    rect: Rect,
    release: &ChangelogRelease,
    stats: ReleaseStats,
    pal: &theme::ThemePalette,
) -> bool {
    let mut finished = false;
    let w = rect.width();

    ui.set_width(w);
    render_left_hero_header(ui, ctx, release, stats, pal, true);
    ui.add_space(12.0);

    let footer_h = 56.0;
    let card_h = (ui.available_height() - footer_h).max(120.0);
    render_notes_card(ui, ctx, w, card_h, &release.blocks, pal);

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let discord_w = (w * 0.40).clamp(118.0, 172.0);
        let cont_w = (w - discord_w - 10.0).max(120.0);
        if discord_button(ui, discord_w, pal).clicked() {
            crate::browser::open_url(ctx, DISCORD_INVITE_URL);
        }
        if continue_button(ui, cont_w, pal).clicked() {
            finished = true;
        }
    });

    finished
}

fn render_left_hero_header(
    ui: &mut Ui,
    ctx: &egui::Context,
    release: &ChangelogRelease,
    stats: ReleaseStats,
    pal: &theme::ThemePalette,
    compact: bool,
) {
    let top_y = ui.cursor().min.y;
    let bar_x = ui.cursor().min.x;

    // Indent slightly to make room for the crisp left vertical gradient accent bar.
    let inner_pad = 14.0;
    let content_w = (ui.available_width() - inner_pad).max(160.0);

    let resp = ui.horizontal_top(|ui| {
        ui.add_space(inner_pad);
        ui.vertical(|ui| {
            ui.set_width(content_w);
            ui.spacing_mut().item_spacing.y = if compact { 4.0 } else { 7.0 };

            // Row 1: Logo + Calligraphic cursive "Ro-Studio" eyebrow
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 9.0;
                crate::icons::logo(ui, if compact { 26.0 } else { 32.0 });
                ui.label(
                    RichText::new("Ro-Studio")
                        .font(theme::cursive_font(if compact { 26.0 } else { 32.0 }))
                        .color(pal.text),
                );
            });

            // Eyebrow label
            ui.label(
                RichText::new("RELEASE NOTES")
                    .font(medium_font(10.5))
                    .color(if pal.is_light {
                        Color32::from_rgb(0x4F, 0x46, 0xE5)
                    } else {
                        Color32::from_rgb(0x81, 0x8C, 0xF8)
                    }),
            );

            // Bold commanding left-aligned headline
            ui.label(
                RichText::new("What's New")
                    .font(bold_font(if compact { 24.0 } else { 30.0 }))
                    .color(pal.text),
            );

            // Version pill + optional compact date
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                paint_version_pill(ui, &release.version, pal);
                if let Some(date) = release.published_date.as_deref() {
                    paint_meta_chip(ui, "calendar", date, pal);
                }
            });

            // Optional release subtitle / codename
            if let Some(title) = release.title.as_deref() {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(title)
                        .font(FontId::proportional(if compact { 12.5 } else { 13.5 }))
                        .color(pal.text_muted),
                );
            }

            // Stats + GitHub link (full richness on split layout, compact on mobile portrait)
            if !compact {
                if stats.sections > 0 || stats.items > 0 {
                    ui.add_space(6.0);
                    let (rule_rect, _) =
                        ui.allocate_exact_size(Vec2::new(content_w, 1.0), Sense::hover());
                    paint_gradient_bar(
                        ui.painter(),
                        rule_rect,
                        Color32::from_rgba_unmultiplied(0x63, 0x66, 0xF1, 0x70),
                        Color32::from_rgba_unmultiplied(0x38, 0xBD, 0xF8, 0x35),
                        Color32::TRANSPARENT,
                        true,
                    );
                    ui.add_space(6.0);

                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                        if stats.sections > 0 {
                            let label = if stats.sections == 1 {
                                "1 section".to_string()
                            } else {
                                format!("{} sections", stats.sections)
                            };
                            paint_meta_chip(ui, "sparkles", &label, pal);
                        }
                        if stats.items > 0 {
                            let label = if stats.items == 1 {
                                "1 update".to_string()
                            } else {
                                format!("{} updates", stats.items)
                            };
                            paint_meta_chip(ui, "tag", &label, pal);
                        }
                    });
                }
            }

            if let Some(url) = release.page_url.as_deref() {
                ui.add_space(if compact { 2.0 } else { 4.0 });
                if github_link_button(ui, pal).clicked() {
                    crate::browser::open_url(ctx, url);
                }
            }
        });
    });

    // Paint the vertical multi-stop gradient accent bar along the left edge of the hero block.
    let bar_h = (resp.response.rect.max.y - top_y).max(48.0);
    let accent_bar = Rect::from_min_size(Pos2::new(bar_x, top_y + 2.0), Vec2::new(3.0, bar_h - 4.0));
    paint_gradient_bar(
        ui.painter(),
        accent_bar,
        Color32::from_rgb(0x63, 0x66, 0xF1), // Electric indigo
        Color32::from_rgb(0xA8, 0x55, 0xF7), // Refined violet
        Color32::from_rgb(0x38, 0xBD, 0xF8), // Crisp cyan
        false,
    );
}

fn render_notes_card(
    ui: &mut Ui,
    ctx: &egui::Context,
    width: f32,
    height: f32,
    blocks: &[MdBlock],
    pal: &theme::ThemePalette,
) {
    let card_frame = egui::Frame::new()
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(theme::CARD_ROUNDING.saturating_add(2)))
        .inner_margin(Margin::symmetric(20, 16));

    let resp = card_frame.show(ui, |ui| {
        let inner_w = (width - 40.0).max(200.0);
        let inner_h = (height - 32.0).max(96.0);
        ui.set_width(inner_w);
        ui.set_min_height(inner_h);
        ui.set_max_height(inner_h);

        egui::ScrollArea::vertical()
            .id_salt("changelog_screen_scroll")
            .scroll_source(egui::scroll_area::ScrollSource::ALL)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    ui.set_width((inner_w - 8.0).max(180.0));
                    ui.spacing_mut().item_spacing.y = 7.0;
                    render_markdown_blocks(ui, ctx, blocks, pal);
                    ui.add_space(12.0);
                });
            });
    });

    // Subtle 1.5px top-edge luminous gradient accent along the card rim (zero extra layout cost).
    let cr = resp.response.rect;
    let top_glow = Rect::from_min_max(
        Pos2::new(cr.min.x + 18.0, cr.min.y),
        Pos2::new(cr.max.x - 18.0, cr.min.y + 1.5),
    );
    paint_gradient_bar(
        ui.painter(),
        top_glow,
        Color32::TRANSPARENT,
        Color32::from_rgba_unmultiplied(0x81, 0x8C, 0xF8, if pal.is_light { 0x60 } else { 0x88 }),
        Color32::TRANSPARENT,
        true,
    );
}

// ------------------------------------------------------------------ Zero-Cost Mesh Gradients

/// Paints the deep AMOLED Obsidian backdrop with a refined, multi-stop indigo /
/// violet / cyan atmospheric glow anchored on the left header side using a single
/// 6-vertex, 4-triangle `egui::Mesh` (zero textures, zero shaders, nanoseconds on GPU).
fn paint_obsidian_gradient_backdrop(
    painter: &egui::Painter,
    rect: Rect,
    pal: &theme::ThemePalette,
    anim: f32,
) {
    let base_alpha = 0.94 + 0.06 * anim;
    painter.rect_filled(rect, 0.0, scale_alpha(pal.canvas, base_alpha));

    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }

    let (tl_col, mid_top_col, bl_col, mid_bot_col) = if pal.is_light {
        (
            scale_alpha(Color32::from_rgba_unmultiplied(0x63, 0x66, 0xF1, 0x22), anim),
            scale_alpha(Color32::from_rgba_unmultiplied(0x38, 0xBD, 0xF8, 0x14), anim),
            scale_alpha(Color32::from_rgba_unmultiplied(0x8B, 0x5C, 0xF6, 0x16), anim),
            Color32::TRANSPARENT,
        )
    } else {
        (
            scale_alpha(Color32::from_rgba_unmultiplied(0x4F, 0x46, 0xE5, 0x38), anim),
            scale_alpha(Color32::from_rgba_unmultiplied(0x38, 0xBD, 0xF8, 0x16), anim),
            scale_alpha(Color32::from_rgba_unmultiplied(0x7C, 0x3A, 0xED, 0x24), anim),
            scale_alpha(Color32::from_rgba_unmultiplied(0x1E, 0x1B, 0x4B, 0x10), anim),
        )
    };

    let mid_x = rect.min.x + rect.width() * 0.42;
    let mut mesh = Mesh::default();
    // 6 vertices: left column (0,1), mid stop (2,3), right edge transparent (4,5)
    mesh.colored_vertex(Pos2::new(rect.min.x, rect.min.y), tl_col);
    mesh.colored_vertex(Pos2::new(rect.min.x, rect.max.y), bl_col);
    mesh.colored_vertex(Pos2::new(mid_x, rect.min.y), mid_top_col);
    mesh.colored_vertex(Pos2::new(mid_x, rect.max.y), mid_bot_col);
    mesh.colored_vertex(Pos2::new(rect.max.x, rect.min.y), Color32::TRANSPARENT);
    mesh.colored_vertex(Pos2::new(rect.max.x, rect.max.y), Color32::TRANSPARENT);

    // 4 triangles covering left->mid and mid->right
    mesh.add_triangle(0, 2, 1);
    mesh.add_triangle(2, 3, 1);
    mesh.add_triangle(2, 4, 3);
    mesh.add_triangle(4, 5, 3);

    painter.add(Shape::mesh(mesh));
}

/// Soft 4-vertex directional wash behind the top-left editorial title block.
fn paint_hero_header_wash(painter: &egui::Painter, rect: Rect, pal: &theme::ThemePalette) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let tl = if pal.is_light {
        Color32::from_rgba_unmultiplied(0x63, 0x66, 0xF1, 0x14)
    } else {
        Color32::from_rgba_unmultiplied(0x63, 0x66, 0xF1, 0x1E)
    };
    let tr = if pal.is_light {
        Color32::from_rgba_unmultiplied(0x38, 0xBD, 0xF8, 0x0A)
    } else {
        Color32::from_rgba_unmultiplied(0x38, 0xBD, 0xF8, 0x0C)
    };
    let mut mesh = Mesh::default();
    mesh.colored_vertex(Pos2::new(rect.min.x, rect.min.y), tl);
    mesh.colored_vertex(Pos2::new(rect.max.x, rect.min.y), tr);
    mesh.colored_vertex(Pos2::new(rect.min.x, rect.max.y), Color32::TRANSPARENT);
    mesh.colored_vertex(Pos2::new(rect.max.x, rect.max.y), Color32::TRANSPARENT);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(Shape::mesh(mesh));
}

/// Paints a 3-stop linear gradient bar (accent strip or hairline divider) with
/// 6 vertices / 4 triangles and zero texture allocations.
fn paint_gradient_bar(
    painter: &egui::Painter,
    rect: Rect,
    c_start: Color32,
    c_mid: Color32,
    c_end: Color32,
    horizontal: bool,
) {
    if rect.width() <= 0.1 || rect.height() <= 0.1 {
        return;
    }
    let mut mesh = Mesh::default();
    if horizontal {
        let mid_x = rect.center().x;
        mesh.colored_vertex(Pos2::new(rect.min.x, rect.min.y), c_start);
        mesh.colored_vertex(Pos2::new(rect.min.x, rect.max.y), c_start);
        mesh.colored_vertex(Pos2::new(mid_x, rect.min.y), c_mid);
        mesh.colored_vertex(Pos2::new(mid_x, rect.max.y), c_mid);
        mesh.colored_vertex(Pos2::new(rect.max.x, rect.min.y), c_end);
        mesh.colored_vertex(Pos2::new(rect.max.x, rect.max.y), c_end);
    } else {
        let mid_y = rect.center().y;
        mesh.colored_vertex(Pos2::new(rect.min.x, rect.min.y), c_start);
        mesh.colored_vertex(Pos2::new(rect.max.x, rect.min.y), c_start);
        mesh.colored_vertex(Pos2::new(rect.min.x, mid_y), c_mid);
        mesh.colored_vertex(Pos2::new(rect.max.x, mid_y), c_mid);
        mesh.colored_vertex(Pos2::new(rect.min.x, rect.max.y), c_end);
        mesh.colored_vertex(Pos2::new(rect.max.x, rect.max.y), c_end);
    }
    mesh.add_triangle(0, 2, 1);
    mesh.add_triangle(2, 3, 1);
    mesh.add_triangle(2, 4, 3);
    mesh.add_triangle(4, 5, 3);
    painter.add(Shape::mesh(mesh));
}

// ------------------------------------------------------------------ Chrome Pills & Buttons

fn paint_version_pill(ui: &mut Ui, version: &str, pal: &theme::ThemePalette) {
    let label = if version.starts_with(['v', 'V']) {
        version.to_string()
    } else {
        format!("v{version}")
    };
    let font = bold_font(12.0);
    let text_col = if pal.is_light {
        Color32::from_rgb(0x37, 0x30, 0xA3)
    } else {
        Color32::from_rgb(0xE0, 0xE7, 0xFF)
    };
    let galley = ui.painter().layout_no_wrap(label, font, text_col);
    let desired = Vec2::new(galley.size().x + 32.0, 26.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }

    let p = ui.painter();
    let fill = if pal.is_light {
        Color32::from_rgba_unmultiplied(0x63, 0x66, 0xF1, 0x1A)
    } else {
        Color32::from_rgb(0x16, 0x18, 0x26)
    };
    let stroke = if pal.is_light {
        Color32::from_rgba_unmultiplied(0x63, 0x66, 0xF1, 0x55)
    } else {
        Color32::from_rgba_unmultiplied(0x81, 0x8C, 0xF8, 0x55)
    };
    p.rect(
        rect,
        CornerRadius::same(theme::PILL_ROUNDING),
        fill,
        Stroke::new(1.0, stroke),
        StrokeKind::Inside,
    );
    // Crisp status dot
    let dot_center = Pos2::new(rect.min.x + 12.0, rect.center().y);
    p.circle_filled(dot_center, 5.2, scale_alpha(pal.success, 0.24));
    p.circle_filled(dot_center, 3.0, pal.success);
    p.galley(
        Pos2::new(rect.min.x + 22.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_col,
    );
}

fn paint_meta_chip(ui: &mut Ui, icon: &str, text: &str, pal: &theme::ThemePalette) {
    let font = medium_font(11.5);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, pal.text_muted);
    let desired = Vec2::new(galley.size().x + 34.0, 26.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }

    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(theme::PILL_ROUNDING),
        pal.pill_bg,
        Stroke::new(1.0, pal.border),
        StrokeKind::Inside,
    );
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.min.x + 14.0, rect.center().y),
        Vec2::splat(13.0),
    );
    rostudio_engine::ti::paint(p, icon_rect, icon, pal.text_muted);
    p.galley(
        Pos2::new(rect.min.x + 25.0, rect.center().y - galley.size().y * 0.5),
        galley,
        pal.text_muted,
    );
}

fn github_link_button(ui: &mut Ui, pal: &theme::ThemePalette) -> Response {
    let font = medium_font(12.0);
    let label = "View release on GitHub";
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, pal.text_muted);
    let desired = Vec2::new(galley.size().x + 36.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let fg = if resp.hovered() {
            pal.text
        } else {
            pal.text_muted
        };
        if resp.hovered() {
            p.rect_filled(rect, CornerRadius::same(8), pal.hover);
        }
        let icon_l = Rect::from_center_size(
            Pos2::new(rect.min.x + 10.0, rect.center().y),
            Vec2::splat(14.0),
        );
        rostudio_engine::ti::paint(p, icon_l, "brand-github", fg);
        p.galley(
            Pos2::new(rect.min.x + 22.0, rect.center().y - galley.size().y * 0.5),
            galley,
            fg,
        );
        let icon_r = Rect::from_center_size(
            Pos2::new(rect.max.x - 8.0, rect.center().y),
            Vec2::splat(12.0),
        );
        rostudio_engine::ti::paint(p, icon_r, "external-link", fg);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn discord_button(ui: &mut Ui, width: f32, pal: &theme::ThemePalette) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let blurple = Color32::from_rgb(0x58, 0x65, 0xF2);
        let (fill, stroke, fg) = if pal.is_light {
            let f = if resp.is_pointer_button_down_on() {
                Color32::from_rgba_unmultiplied(0x58, 0x65, 0xF2, 0x30)
            } else if resp.hovered() {
                Color32::from_rgba_unmultiplied(0x58, 0x65, 0xF2, 0x22)
            } else {
                Color32::from_rgba_unmultiplied(0x58, 0x65, 0xF2, 0x14)
            };
            (f, Color32::from_rgba_unmultiplied(0x58, 0x65, 0xF2, 0x66), Color32::from_rgb(0x47, 0x52, 0xC4))
        } else {
            let f = if resp.is_pointer_button_down_on() {
                Color32::from_rgb(0x25, 0x29, 0x46)
            } else if resp.hovered() {
                Color32::from_rgb(0x1E, 0x22, 0x3A)
            } else {
                Color32::from_rgb(0x16, 0x18, 0x24)
            };
            let s = if resp.hovered() {
                Color32::from_rgba_unmultiplied(0x72, 0x89, 0xDA, 0xAA)
            } else {
                Color32::from_rgba_unmultiplied(0x58, 0x65, 0xF2, 0x60)
            };
            (f, s, Color32::from_rgb(0xDB, 0xE1, 0xFF))
        };

        p.rect(
            rect,
            CornerRadius::same(theme::PILL_ROUNDING),
            fill,
            Stroke::new(1.0, stroke),
            StrokeKind::Inside,
        );

        let font = bold_font(13.0);
        let galley = p.layout_no_wrap("Join Discord".to_string(), font, fg);
        let icon_sz = 16.0;
        let gap = 8.0;
        let total_w = icon_sz + gap + galley.size().x;
        let start_x = rect.center().x - total_w * 0.5;
        let icon_rect = Rect::from_center_size(
            Pos2::new(start_x + icon_sz * 0.5, rect.center().y),
            Vec2::splat(icon_sz),
        );
        rostudio_engine::ti::paint(
            p,
            icon_rect,
            "brand-discord",
            if pal.is_light { fg } else { blurple },
        );
        p.galley(
            Pos2::new(start_x + icon_sz + gap, rect.center().y - galley.size().y * 0.5),
            galley,
            fg,
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn continue_button(ui: &mut Ui, width: f32, pal: &theme::ThemePalette) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 44.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let fill = if resp.is_pointer_button_down_on() {
            pal.accent.gamma_multiply(0.86)
        } else if resp.hovered() {
            pal.accent_hover
        } else {
            pal.accent
        };
        p.rect_filled(rect, CornerRadius::same(theme::PILL_ROUNDING), fill);

        let font = bold_font(14.5);
        let galley = p.layout_no_wrap("Continue".to_string(), font, pal.text_on_accent);
        let icon_sz = 16.0;
        let gap = 8.0;
        let total_w = galley.size().x + gap + icon_sz;
        let start_x = rect.center().x - total_w * 0.5;
        p.galley(
            Pos2::new(start_x, rect.center().y - galley.size().y * 0.5),
            galley,
            pal.text_on_accent,
        );
        let icon_rect = Rect::from_center_size(
            Pos2::new(start_x + total_w - icon_sz * 0.5, rect.center().y),
            Vec2::splat(icon_sz),
        );
        rostudio_engine::ti::paint(p, icon_rect, "arrow-right", pal.text_on_accent);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ------------------------------------------------------------------ GitHub Fetch

fn http_agent() -> ureq::Agent {
    rostudio_account::http::agent(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(rostudio_account::http::CONNECT_TIMEOUT))
            .timeout_global(Some(Duration::from_secs(20)))
            .max_idle_connections_per_host(rostudio_account::http::MAX_IDLE_CONNECTIONS_PER_HOST)
            .max_idle_connections(rostudio_account::http::MAX_IDLE_CONNECTIONS)
            .user_agent(concat!("rostudio/", env!("CARGO_PKG_VERSION")))
            .build(),
    )
}

fn fetch_release_for_version(current_version: &str) -> Option<ChangelogRelease> {
    let url = std::env::var("ROSTUDIO_CHANGELOG_URL").unwrap_or_else(|_| RELEASES_FEED.into());
    let (status, bytes) = rostudio_account::http::retry_idempotent(
        None,
        |_| {
            let mut resp = http_agent()
                .get(&url)
                .header("Accept", "application/vnd.github+json")
                .call()?;
            let status = resp.status().as_u16();
            if !(200..300).contains(&status) {
                return Ok((status, Vec::new()));
            }
            let bytes = resp
                .body_mut()
                .with_config()
                .limit(4 * 1024 * 1024)
                .read_to_vec()?;
            Ok((status, bytes))
        },
        |(status, _)| Some(*status),
    )
    .ok()?;
    if !(200..300).contains(&status) {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    find_matching_release(&json, current_version)
}

/// Finds the GitHub release in a `/releases` JSON array matching `current_version`
/// after tag normalization. Returns `None` if no matching non-draft release exists
/// or if its `body` is empty.
pub fn find_matching_release(
    releases_json: &serde_json::Value,
    current_version: &str,
) -> Option<ChangelogRelease> {
    let want = normalize_version_tag(current_version);
    if want.is_empty() {
        return None;
    }

    let items: Vec<&serde_json::Value> = if let Some(arr) = releases_json.as_array() {
        arr.iter().collect()
    } else if releases_json.is_object() {
        vec![releases_json]
    } else {
        return None;
    };

    for item in items {
        if item["draft"].as_bool() == Some(true) {
            continue;
        }
        let Some(tag) = item["tag_name"].as_str() else {
            continue;
        };
        if normalize_version_tag(tag) != want {
            continue;
        }
        let body = item["body"].as_str().map(str::trim).unwrap_or("");
        if body.is_empty() {
            return None;
        }
        let blocks = parse_markdown_blocks(body);
        if blocks.is_empty() {
            return None;
        }
        let display_ver = tag.trim().trim_start_matches(['v', 'V']).to_string();
        let raw_title = item["name"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let title = raw_title
            .filter(|t| normalize_version_tag(t) != want)
            .map(ToString::to_string);
        let published_date = item["published_at"]
            .as_str()
            .and_then(|s| s.split('T').next())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let page_url = item["html_url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        return Some(ChangelogRelease {
            version: if display_ver.is_empty() {
                current_version.to_string()
            } else {
                display_ver
            },
            title,
            published_date,
            page_url,
            blocks,
        });
    }

    None
}

// ------------------------------------------------------------------ Markdown Parser

/// Parses a GitHub release Markdown body into structured blocks.
pub fn parse_markdown_blocks(input: &str) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let mut para_buf: Vec<String> = Vec::new();
    let mut in_code_block = false;
    let mut code_lines: Vec<String> = Vec::new();

    let flush_para = |buf: &mut Vec<String>, out: &mut Vec<MdBlock>| {
        if !buf.is_empty() {
            let joined = buf.join(" ");
            let trimmed = joined.trim();
            if !trimmed.is_empty() {
                out.push(MdBlock::Paragraph {
                    spans: parse_inline_markdown(trimmed),
                });
            }
            buf.clear();
        }
    };

    for raw_line in input.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();

        if trimmed.starts_with("```") {
            flush_para(&mut para_buf, &mut blocks);
            if in_code_block {
                blocks.push(MdBlock::CodeBlock {
                    code: code_lines.join("\n"),
                });
                code_lines.clear();
                in_code_block = false;
            } else {
                in_code_block = true;
            }
            continue;
        }

        if in_code_block {
            code_lines.push(line.to_string());
            continue;
        }

        if trimmed.is_empty() {
            flush_para(&mut para_buf, &mut blocks);
            continue;
        }

        // Horizontal rule: `---`, `***`, `___` (3+ identical chars).
        if is_horizontal_rule(trimmed) {
            flush_para(&mut para_buf, &mut blocks);
            blocks.push(MdBlock::Separator);
            continue;
        }

        // Headings: `# `, `## `, `### `, `#### `.
        if let Some((level, rest)) = parse_heading(trimmed) {
            flush_para(&mut para_buf, &mut blocks);
            blocks.push(MdBlock::Heading {
                level,
                spans: parse_inline_markdown(rest),
            });
            continue;
        }

        // Blockquotes: `> ...`
        if let Some(rest) = trimmed
            .strip_prefix("> ")
            .or_else(|| trimmed.strip_prefix('>'))
        {
            flush_para(&mut para_buf, &mut blocks);
            blocks.push(MdBlock::Quote {
                spans: parse_inline_markdown(rest.trim()),
            });
            continue;
        }

        // Unordered bullet list (`- `, `* `, `+ `) with leading indentation support.
        if let Some((indent, rest)) = parse_bullet(line) {
            flush_para(&mut para_buf, &mut blocks);
            blocks.push(MdBlock::Bullet {
                indent,
                spans: parse_inline_markdown(rest),
            });
            continue;
        }

        // Ordered numbered list (`1. `, `2. `) with leading indentation support.
        if let Some((indent, number, rest)) = parse_numbered(line) {
            flush_para(&mut para_buf, &mut blocks);
            blocks.push(MdBlock::Numbered {
                indent,
                number,
                spans: parse_inline_markdown(rest),
            });
            continue;
        }

        para_buf.push(trimmed.to_string());
    }

    if in_code_block && !code_lines.is_empty() {
        blocks.push(MdBlock::CodeBlock {
            code: code_lines.join("\n"),
        });
    }
    flush_para(&mut para_buf, &mut blocks);
    blocks
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let chars: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    chars.len() >= 3 && matches!(chars[0], '-' | '*' | '_') && chars.iter().all(|&c| c == chars[0])
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=4).contains(&hashes) {
        let rest = trimmed[hashes..].trim_start();
        if !rest.is_empty() && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            return Some((hashes as u8, rest.trim_end_matches('#').trim()));
        }
    }
    None
}

fn leading_indent_level(line: &str) -> (usize, &str) {
    let mut spaces = 0usize;
    let mut byte_idx = 0usize;
    for (idx, ch) in line.char_indices() {
        match ch {
            ' ' => {
                spaces += 1;
                byte_idx = idx + 1;
            }
            '\t' => {
                spaces += 2;
                byte_idx = idx + 1;
            }
            _ => break,
        }
    }
    (spaces / 2, &line[byte_idx..])
}

fn parse_bullet(line: &str) -> Option<(usize, &str)> {
    let (indent, rest) = leading_indent_level(line);
    let after = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| rest.strip_prefix("+ "))?;
    Some((indent, after.trim()))
}

fn parse_numbered(line: &str) -> Option<(usize, String, &str)> {
    let (indent, rest) = leading_indent_level(line);
    let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let after_digits = &rest[digits_len..];
    let after = after_digits.strip_prefix(". ")?;
    Some((indent, rest[..digits_len].to_string(), after.trim()))
}

/// Parses inline Markdown formatting: `***bold italic***`, `**bold**`,
/// `*italic*`, `` `inline code` ``, and `[text](url)` links.
pub fn parse_inline_markdown(input: &str) -> Vec<MdSpan> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    let flush_text = |buf: &mut String, out: &mut Vec<MdSpan>| {
        if !buf.is_empty() {
            out.push(MdSpan::Text(std::mem::take(buf)));
        }
    };

    while i < bytes.len() {
        let rest = &input[i..];

        // Escaped character: `\*`, `` \` ``, `\[`
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next = input[i + 1..].chars().next().unwrap();
            buf.push(next);
            i += 1 + next.len_utf8();
            continue;
        }

        // Inline code: `` `code` ``
        if bytes[i] == b'`' {
            if let Some(end_rel) = rest[1..].find('`') {
                let code = &rest[1..1 + end_rel];
                if !code.is_empty() {
                    flush_text(&mut buf, &mut spans);
                    spans.push(MdSpan::Code(code.to_string()));
                    i += 2 + end_rel;
                    continue;
                }
            }
        }

        // Link: `[text](url)`
        if bytes[i] == b'[' {
            if let Some(close_bracket) = rest[1..].find(']') {
                let after_bracket = &rest[1 + close_bracket + 1..];
                if let Some(after_paren) = after_bracket.strip_prefix('(') {
                    if let Some(close_paren) = after_paren.find(')') {
                        let text = &rest[1..1 + close_bracket];
                        let url = &after_paren[..close_paren];
                        if !text.is_empty() && !url.is_empty() {
                            flush_text(&mut buf, &mut spans);
                            spans.push(MdSpan::Link {
                                text: text.to_string(),
                                url: url.to_string(),
                            });
                            i += 1 + close_bracket + 1 + 1 + close_paren + 1;
                            continue;
                        }
                    }
                }
            }
        }

        // Bold + Italic: `***text***`
        if rest.starts_with("***") {
            if let Some(end_rel) = rest[3..].find("***") {
                let inner = &rest[3..3 + end_rel];
                if !inner.is_empty() {
                    flush_text(&mut buf, &mut spans);
                    spans.push(MdSpan::BoldItalic(inner.to_string()));
                    i += 6 + end_rel;
                    continue;
                }
            }
        }

        // Bold: `**text**` or `__text__`
        if rest.starts_with("**") || rest.starts_with("__") {
            let delim = &rest[..2];
            if let Some(end_rel) = rest[2..].find(delim) {
                let inner = &rest[2..2 + end_rel];
                if !inner.is_empty() {
                    flush_text(&mut buf, &mut spans);
                    spans.push(MdSpan::Bold(inner.to_string()));
                    i += 4 + end_rel;
                    continue;
                }
            }
        }

        // Italic: `*text*` (avoid eating list markers or spaces right after `*`).
        if bytes[i] == b'*' && !rest.starts_with("**") {
            if let Some(end_rel) = rest[1..].find('*') {
                let inner = &rest[1..1 + end_rel];
                if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                    flush_text(&mut buf, &mut spans);
                    spans.push(MdSpan::Italic(inner.to_string()));
                    i += 2 + end_rel;
                    continue;
                }
            }
        }

        let ch = rest.chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush_text(&mut buf, &mut spans);
    spans
}

// ------------------------------------------------------------------ Category Badges

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CategoryTag {
    New,
    Fix,
    Perf,
    Ui,
    Physics,
    Android,
    Improved,
    Breaking,
}

impl CategoryTag {
    fn label(self) -> &'static str {
        match self {
            Self::New => "NEW",
            Self::Fix => "FIX",
            Self::Perf => "PERF",
            Self::Ui => "UI",
            Self::Physics => "PHYSICS",
            Self::Android => "ANDROID",
            Self::Improved => "IMPROVED",
            Self::Breaking => "BREAKING",
        }
    }

    fn colors(self, is_light: bool) -> (Color32, Color32, Color32) {
        // Returns (bg_fill, border_stroke, text_fg)
        let accent = match self {
            Self::New => Color32::from_rgb(0x34, 0xD3, 0x99),      // Emerald
            Self::Fix => Color32::from_rgb(0xF8, 0x71, 0x71),      // Rose coral
            Self::Perf => Color32::from_rgb(0xFB, 0xBF, 0x24),     // Amber gold
            Self::Ui => Color32::from_rgb(0xA7, 0x8B, 0xFA),       // Violet
            Self::Physics => Color32::from_rgb(0x38, 0xBD, 0xF8),  // Sky cyan
            Self::Android => Color32::from_rgb(0x4A, 0xDE, 0x80),  // Mint green
            Self::Improved => Color32::from_rgb(0x81, 0x8C, 0xF8), // Indigo
            Self::Breaking => Color32::from_rgb(0xFB, 0x71, 0x85), // Crimson
        };
        if is_light {
            let fg = Color32::from_rgb(
                (f32::from(accent.r()) * 0.62) as u8,
                (f32::from(accent.g()) * 0.62) as u8,
                (f32::from(accent.b()) * 0.62) as u8,
            );
            (scale_alpha(accent, 0.16), scale_alpha(accent, 0.45), fg)
        } else {
            (scale_alpha(accent, 0.15), scale_alpha(accent, 0.42), accent)
        }
    }

    fn accent(self) -> Color32 {
        self.colors(false).2
    }
}

fn match_category_word(raw: &str) -> Option<CategoryTag> {
    let w = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '[' | ']' | ':' | '-' | '–' | '—'))
        .trim();
    if w.eq_ignore_ascii_case("new")
        || w.eq_ignore_ascii_case("added")
        || w.eq_ignore_ascii_case("feat")
        || w.eq_ignore_ascii_case("feature")
    {
        Some(CategoryTag::New)
    } else if w.eq_ignore_ascii_case("fix")
        || w.eq_ignore_ascii_case("fixed")
        || w.eq_ignore_ascii_case("bugfix")
        || w.eq_ignore_ascii_case("hotfix")
    {
        Some(CategoryTag::Fix)
    } else if w.eq_ignore_ascii_case("perf")
        || w.eq_ignore_ascii_case("performance")
        || w.eq_ignore_ascii_case("speed")
        || w.eq_ignore_ascii_case("opt")
    {
        Some(CategoryTag::Perf)
    } else if w.eq_ignore_ascii_case("ui")
        || w.eq_ignore_ascii_case("ux")
        || w.eq_ignore_ascii_case("ui/ux")
        || w.eq_ignore_ascii_case("design")
    {
        Some(CategoryTag::Ui)
    } else if w.eq_ignore_ascii_case("physics")
        || w.eq_ignore_ascii_case("solver")
        || w.eq_ignore_ascii_case("engine")
    {
        Some(CategoryTag::Physics)
    } else if w.eq_ignore_ascii_case("android") || w.eq_ignore_ascii_case("mobile") {
        Some(CategoryTag::Android)
    } else if w.eq_ignore_ascii_case("improved")
        || w.eq_ignore_ascii_case("changed")
        || w.eq_ignore_ascii_case("updated")
    {
        Some(CategoryTag::Improved)
    } else if w.eq_ignore_ascii_case("breaking") || w.eq_ignore_ascii_case("removed") {
        Some(CategoryTag::Breaking)
    } else {
        None
    }
}

/// Detects an explicit category tag at the start of a bullet's spans, e.g.:
/// `[NEW] ...`, `[PERF] ...`, `**FIX:** ...`, `UI: ...`, `ANDROID - ...`.
/// Returns the matched `CategoryTag` and the remaining spans with the tag stripped.
fn extract_leading_category_badge(spans: &[MdSpan]) -> Option<(CategoryTag, Vec<MdSpan>)> {
    let first = spans.first()?;
    match first {
        MdSpan::Text(s) => {
            let trimmed = s.trim_start();
            // Bracketed form: `[NEW] Rest of text`
            if let Some(after_open) = trimmed.strip_prefix('[') {
                if let Some(close) = after_open.find(']') {
                    let word = &after_open[..close];
                    if let Some(tag) = match_category_word(word) {
                        let rest = after_open[close + 1..]
                            .trim_start_matches([':', '-', ' ']);
                        let mut out = Vec::with_capacity(spans.len());
                        if !rest.is_empty() {
                            out.push(MdSpan::Text(rest.to_string()));
                        }
                        out.extend_from_slice(&spans[1..]);
                        return Some((tag, out));
                    }
                }
            }
            // Colon form: `FIX: Rest of text`
            if let Some((head, tail)) = trimmed.split_once(':') {
                if head.len() <= 14 {
                    if let Some(tag) = match_category_word(head) {
                        let rest = tail.trim_start();
                        let mut out = Vec::with_capacity(spans.len());
                        if !rest.is_empty() {
                            out.push(MdSpan::Text(rest.to_string()));
                        }
                        out.extend_from_slice(&spans[1..]);
                        return Some((tag, out));
                    }
                }
            }
            None
        }
        MdSpan::Bold(s) => {
            if let Some(tag) = match_category_word(s) {
                let mut out = Vec::with_capacity(spans.len().saturating_sub(1));
                for (i, sp) in spans[1..].iter().enumerate() {
                    if i == 0 {
                        if let MdSpan::Text(t) = sp {
                            let clean = t.trim_start_matches([':', '-', '–', '—', ' ']);
                            if !clean.is_empty() {
                                out.push(MdSpan::Text(clean.to_string()));
                            }
                            continue;
                        }
                    }
                    out.push(sp.clone());
                }
                return Some((tag, out));
            }
            None
        }
        _ => None,
    }
}

/// Infers a subtle section theme hue from a heading's text so bullets under
/// `## Bug Fixes`, `## Performance`, `## Android`, etc. inherit a refined accent dot.
fn infer_heading_category(spans: &[MdSpan]) -> Option<CategoryTag> {
    let mut joined = String::new();
    for sp in spans {
        match sp {
            MdSpan::Text(s)
            | MdSpan::Bold(s)
            | MdSpan::Italic(s)
            | MdSpan::BoldItalic(s)
            | MdSpan::Code(s) => {
                joined.push_str(s);
                joined.push(' ');
            }
            MdSpan::Link { text, .. } => {
                joined.push_str(text);
                joined.push(' ');
            }
        }
    }
    let lower = joined.to_ascii_lowercase();
    if lower.contains("android") || lower.contains("mobile") {
        Some(CategoryTag::Android)
    } else if lower.contains("physics") || lower.contains("solver") || lower.contains("render") {
        Some(CategoryTag::Physics)
    } else if lower.contains("perf") || lower.contains("optim") || lower.contains("speed") || lower.contains("fps") {
        Some(CategoryTag::Perf)
    } else if lower.contains("fix") || lower.contains("bug") || lower.contains("crash") {
        Some(CategoryTag::Fix)
    } else if lower.contains("ui") || lower.contains("ux") || lower.contains("design") || lower.contains("theme") {
        Some(CategoryTag::Ui)
    } else if lower.contains("new") || lower.contains("feature") || lower.contains("highlight") || lower.contains("added") {
        Some(CategoryTag::New)
    } else if lower.contains("breaking") || lower.contains("removed") {
        Some(CategoryTag::Breaking)
    } else if lower.contains("improv") || lower.contains("chang") {
        Some(CategoryTag::Improved)
    } else {
        None
    }
}

fn paint_category_pill(ui: &mut Ui, tag: CategoryTag, pal: &theme::ThemePalette) {
    let (fill, stroke, fg) = tag.colors(pal.is_light);
    let font = bold_font(9.5);
    let galley = ui
        .painter()
        .layout_no_wrap(tag.label().to_string(), font, fg);
    let desired = Vec2::new(galley.size().x + 12.0, 18.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(5),
        fill,
        Stroke::new(1.0, stroke),
        StrokeKind::Inside,
    );
    p.galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        fg,
    );
}

// ------------------------------------------------------------------ Markdown Renderer

fn render_markdown_blocks(
    ui: &mut Ui,
    ctx: &egui::Context,
    blocks: &[MdBlock],
    pal: &theme::ThemePalette,
) {
    let default_accent = if pal.is_light {
        Color32::from_rgb(0x4F, 0x46, 0xE5)
    } else {
        Color32::from_rgb(0x81, 0x8C, 0xF8)
    };
    let mut section_accent = default_accent;

    for (idx, block) in blocks.iter().enumerate() {
        match block {
            MdBlock::Heading { level, spans } => {
                if idx > 0 {
                    ui.add_space(match level {
                        1 => 16.0,
                        2 => 14.0,
                        _ => 8.0,
                    });
                }
                let inferred = infer_heading_category(spans);
                if *level <= 2 {
                    section_accent = inferred.map(CategoryTag::accent).unwrap_or(default_accent);
                }

                let size = match level {
                    1 => 19.0,
                    2 => 16.0,
                    3 => 14.0,
                    _ => 13.0,
                };

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if *level <= 2 {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::new(8.0, size + 3.0), Sense::hover());
                        let c = Pos2::new(dot_rect.center().x, dot_rect.center().y);
                        ui.painter()
                            .circle_filled(c, 4.5, scale_alpha(section_accent, 0.24));
                        ui.painter().circle_filled(c, 2.5, section_accent);
                    }
                    ui.vertical(|ui| {
                        render_inline_spans(ui, ctx, spans, size, true, pal.text, pal);
                    });
                });

                if *level <= 2 {
                    ui.add_space(3.0);
                    let (sep_rect, _) =
                        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                    paint_gradient_bar(
                        ui.painter(),
                        sep_rect,
                        scale_alpha(section_accent, 0.50),
                        scale_alpha(pal.divider, 0.70),
                        Color32::TRANSPARENT,
                        true,
                    );
                    ui.add_space(3.0);
                }
            }
            MdBlock::Bullet { indent, spans } => {
                let left_pad = (*indent as f32) * 16.0;
                let badge = extract_leading_category_badge(spans);

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if left_pad > 0.0 {
                        ui.add_space(left_pad);
                    }

                    if let Some((tag, rest_spans)) = badge {
                        ui.add_space(0.0);
                        paint_category_pill(ui, tag, pal);
                        ui.vertical(|ui| {
                            render_inline_spans(ui, ctx, &rest_spans, 13.5, false, pal.text, pal);
                        });
                    } else {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::new(10.0, 18.0), Sense::hover());
                        let c = Pos2::new(dot_rect.center().x, dot_rect.center().y + 1.0);
                        match indent {
                            0 => {
                                ui.painter().circle_filled(c, 2.4, section_accent);
                            }
                            1 => {
                                ui.painter().circle_stroke(
                                    c,
                                    2.3,
                                    Stroke::new(1.1, pal.text_muted),
                                );
                            }
                            _ => {
                                ui.painter().rect_filled(
                                    Rect::from_center_size(c, Vec2::splat(3.6)),
                                    CornerRadius::same(1),
                                    pal.text_dim,
                                );
                            }
                        }
                        ui.vertical(|ui| {
                            render_inline_spans(ui, ctx, spans, 13.5, false, pal.text, pal);
                        });
                    }
                });
            }
            MdBlock::Numbered {
                indent,
                number,
                spans,
            } => {
                let left_pad = (*indent as f32) * 16.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if left_pad > 0.0 {
                        ui.add_space(left_pad);
                    }
                    let (num_rect, _) =
                        ui.allocate_exact_size(Vec2::new(20.0, 20.0), Sense::hover());
                    ui.painter().rect_filled(
                        num_rect,
                        CornerRadius::same(6),
                        scale_alpha(section_accent, 0.16),
                    );
                    ui.painter().text(
                        num_rect.center(),
                        Align2::CENTER_CENTER,
                        number,
                        bold_font(11.0),
                        section_accent,
                    );
                    ui.vertical(|ui| {
                        render_inline_spans(ui, ctx, spans, 13.5, false, pal.text, pal);
                    });
                });
            }
            MdBlock::Quote { spans } => {
                ui.add_space(2.0);
                let fill = if pal.is_light {
                    Color32::from_rgba_unmultiplied(0x63, 0x66, 0xF1, 0x0E)
                } else {
                    Color32::from_rgb(0x15, 0x17, 0x24)
                };
                let resp = egui::Frame::new()
                    .fill(fill)
                    .stroke(Stroke::new(1.0, scale_alpha(section_accent, 0.25)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin {
                        left: 14,
                        right: 12,
                        top: 8,
                        bottom: 8,
                    })
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width() - 26.0).max(120.0));
                        render_inline_spans(ui, ctx, spans, 13.0, false, pal.text_muted, pal);
                    });
                let qr = resp.response.rect;
                let stripe = Rect::from_min_max(
                    Pos2::new(qr.min.x + 1.0, qr.min.y + 4.0),
                    Pos2::new(qr.min.x + 4.0, qr.max.y - 4.0),
                );
                paint_gradient_bar(
                    ui.painter(),
                    stripe,
                    section_accent,
                    Color32::from_rgb(0xA8, 0x55, 0xF7),
                    Color32::from_rgb(0x38, 0xBD, 0xF8),
                    false,
                );
                ui.add_space(2.0);
            }
            MdBlock::CodeBlock { code } => {
                ui.add_space(3.0);
                egui::Frame::new()
                    .fill(if pal.is_light {
                        pal.panel_alt
                    } else {
                        Color32::from_rgb(0x0A, 0x0B, 0x10)
                    })
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(code)
                                .monospace()
                                .size(12.0)
                                .color(if pal.is_light {
                                    pal.text
                                } else {
                                    Color32::from_rgb(0xC7, 0xD2, 0xFE)
                                }),
                        );
                    });
                ui.add_space(3.0);
            }
            MdBlock::Separator => {
                ui.add_space(8.0);
                let (sep_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                paint_gradient_bar(
                    ui.painter(),
                    sep_rect,
                    Color32::TRANSPARENT,
                    pal.divider,
                    Color32::TRANSPARENT,
                    true,
                );
                ui.add_space(8.0);
            }
            MdBlock::Paragraph { spans } => {
                render_inline_spans(ui, ctx, spans, 13.5, false, pal.text, pal);
            }
        }
    }
}

fn render_inline_spans(
    ui: &mut Ui,
    ctx: &egui::Context,
    spans: &[MdSpan],
    font_size: f32,
    force_strong: bool,
    base_color: Color32,
    pal: &theme::ThemePalette,
) {
    let has_links = spans.iter().any(|s| matches!(s, MdSpan::Link { .. }));

    if !has_links {
        let mut job = LayoutJob::default();
        job.wrap.max_width = ui.available_width().max(120.0);
        for span in spans {
            append_span_to_job(&mut job, span, font_size, force_strong, base_color, pal);
        }
        ui.label(job);
        return;
    }

    // When links are present, wrap inline so each link is individually clickable.
    let link_col = if pal.is_light {
        Color32::from_rgb(0x4F, 0x46, 0xE5)
    } else {
        Color32::from_rgb(0x7D, 0xB8, 0xFF)
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
        for span in spans {
            match span {
                MdSpan::Link { text, url } => {
                    let resp = ui.add(
                        egui::Button::new(
                            RichText::new(text)
                                .size(font_size)
                                .underline()
                                .color(link_col),
                        )
                        .frame(false),
                    );
                    if resp.clicked() {
                        crate::browser::open_url(ctx, url);
                    }
                    resp.on_hover_text(url)
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                }
                other => {
                    let mut job = LayoutJob::default();
                    append_span_to_job(&mut job, other, font_size, force_strong, base_color, pal);
                    ui.label(job);
                }
            }
        }
    });
}

fn append_span_to_job(
    job: &mut LayoutJob,
    span: &MdSpan,
    font_size: f32,
    force_strong: bool,
    base_color: Color32,
    pal: &theme::ThemePalette,
) {
    let strong_color = pal.text;
    let body_color = if force_strong {
        strong_color
    } else if pal.is_light {
        base_color
    } else if base_color == pal.text {
        Color32::from_rgb(0xDC, 0xDF, 0xEA)
    } else {
        base_color
    };

    match span {
        MdSpan::Text(s) => {
            job.append(
                s,
                0.0,
                TextFormat {
                    font_id: if force_strong {
                        bold_font(font_size)
                    } else {
                        FontId::proportional(font_size)
                    },
                    color: body_color,
                    ..Default::default()
                },
            );
        }
        MdSpan::Bold(s) => {
            job.append(
                s,
                0.0,
                TextFormat {
                    font_id: bold_font(font_size),
                    color: strong_color,
                    ..Default::default()
                },
            );
        }
        MdSpan::Italic(s) => {
            job.append(
                s,
                0.0,
                TextFormat {
                    font_id: FontId::proportional(font_size),
                    color: body_color,
                    italics: true,
                    ..Default::default()
                },
            );
        }
        MdSpan::BoldItalic(s) => {
            job.append(
                s,
                0.0,
                TextFormat {
                    font_id: bold_font(font_size),
                    color: strong_color,
                    italics: true,
                    ..Default::default()
                },
            );
        }
        MdSpan::Code(s) => {
            let (code_fg, code_bg) = if pal.is_light {
                (Color32::from_rgb(0x43, 0x38, 0xCA), Color32::from_rgb(0xE8, 0xEC, 0xF7))
            } else {
                (Color32::from_rgb(0x93, 0xC5, 0xFD), Color32::from_rgb(0x1B, 0x1E, 0x2E))
            };
            job.append(
                &format!(" {s} "),
                0.0,
                TextFormat {
                    font_id: FontId::monospace((font_size - 1.2).max(11.0)),
                    color: code_fg,
                    background: code_bg,
                    ..Default::default()
                },
            );
        }
        MdSpan::Link { text, .. } => {
            let link_col = if pal.is_light {
                Color32::from_rgb(0x4F, 0x46, 0xE5)
            } else {
                Color32::from_rgb(0x7D, 0xB8, 0xFF)
            };
            job.append(
                text,
                0.0,
                TextFormat {
                    font_id: FontId::proportional(font_size),
                    color: link_col,
                    underline: Stroke::new(1.0, link_col),
                    ..Default::default()
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_version_tag_handles_v_prefix_and_compact_revisions() {
        assert_eq!(normalize_version_tag("v1.0.9r5"), "1.0.9-r5");
        assert_eq!(normalize_version_tag("v1.0.9-r5"), "1.0.9-r5");
        assert_eq!(normalize_version_tag("1.0.9-r5"), "1.0.9-r5");
        assert_eq!(normalize_version_tag("1.0.9r5"), "1.0.9-r5");
        assert_eq!(normalize_version_tag(" V1.0.9-R5 "), "1.0.9-r5");
        assert_eq!(normalize_version_tag("v1.0.9+build.7"), "1.0.9");
        assert_eq!(normalize_version_tag("v1.0.9-rc.1"), "1.0.9-rc.1");
    }

    #[test]
    fn should_show_post_update_changelog_distinguishes_updates_from_fresh_installs() {
        // Brand-new fresh install: must NOT show changelog.
        assert!(!should_show_post_update_changelog(None, "1.0.9-r5", false));
        assert!(!should_show_post_update_changelog(Some(""), "1.0.9-r5", false));

        // Existing user upgrading from a version before `last_seen_version` existed (e.g. r4 -> r5).
        assert!(should_show_post_update_changelog(None, "1.0.9-r5", true));

        // User updated from an older recorded version.
        assert!(should_show_post_update_changelog(Some("1.0.9-r4"), "1.0.9-r5", false));
        assert!(should_show_post_update_changelog(Some("v1.0.9r4"), "1.0.9-r5", true));

        // Same version (including equivalent tag forms): must NOT show again.
        assert!(!should_show_post_update_changelog(Some("1.0.9-r5"), "1.0.9-r5", true));
        assert!(!should_show_post_update_changelog(Some("v1.0.9r5"), "1.0.9-r5", true));
    }

    #[test]
    fn find_matching_release_matches_normalized_tags_and_skips_empty_or_draft() {
        let json = serde_json::json!([
            {
                "tag_name": "v1.0.9r6",
                "draft": true,
                "body": "Draft notes"
            },
            {
                "tag_name": "v1.0.9r5",
                "name": "RoStudio v1.0.9r5",
                "draft": false,
                "published_at": "2026-12-02T10:00:00Z",
                "html_url": "https://github.com/ro-stud/Ro-Studio/releases/tag/v1.0.9r5",
                "body": "## Highlights\n- Fixed **Discord RPC** with `notify_app_resumed()`"
            },
            {
                "tag_name": "v1.0.9r4",
                "draft": false,
                "body": "   "
            }
        ]);

        // Matches v1.0.9r5 against Cargo version 1.0.9-r5.
        let rel = find_matching_release(&json, "1.0.9-r5").expect("should match v1.0.9r5");
        assert_eq!(rel.version, "1.0.9r5");
        assert_eq!(rel.published_date.as_deref(), Some("2026-12-02"));
        assert!(!rel.blocks.is_empty());

        // Draft release is ignored.
        assert!(find_matching_release(&json, "1.0.9-r6").is_none());

        // Empty body hides gracefully.
        assert!(find_matching_release(&json, "1.0.9-r4").is_none());

        // Unknown version hides gracefully.
        assert!(find_matching_release(&json, "1.0.9-r99").is_none());
    }

    #[test]
    fn parse_inline_markdown_parses_bold_italic_code_and_links() {
        let spans = parse_inline_markdown(
            "Added **bold**, *italic*, `inline_code`, and [GitHub](https://github.com/ro-stud/Ro-Studio).",
        );
        assert_eq!(
            spans,
            vec![
                MdSpan::Text("Added ".to_string()),
                MdSpan::Bold("bold".to_string()),
                MdSpan::Text(", ".to_string()),
                MdSpan::Italic("italic".to_string()),
                MdSpan::Text(", ".to_string()),
                MdSpan::Code("inline_code".to_string()),
                MdSpan::Text(", and ".to_string()),
                MdSpan::Link {
                    text: "GitHub".to_string(),
                    url: "https://github.com/ro-stud/Ro-Studio".to_string(),
                },
                MdSpan::Text(".".to_string()),
            ]
        );
    }

    #[test]
    fn parse_markdown_blocks_parses_headings_nested_bullets_and_separators() {
        let md = "\
# Release 1.0.9-r5
## What's New
- Top item with **bold**
  - Nested item with `code`
---
### Notes
1. First step
";
        let blocks = parse_markdown_blocks(md);
        assert_eq!(blocks.len(), 7);
        assert!(matches!(blocks[0], MdBlock::Heading { level: 1, .. }));
        assert!(matches!(blocks[1], MdBlock::Heading { level: 2, .. }));
        assert!(matches!(blocks[2], MdBlock::Bullet { indent: 0, .. }));
        assert!(matches!(blocks[3], MdBlock::Bullet { indent: 1, .. }));
        assert_eq!(blocks[4], MdBlock::Separator);
        assert!(matches!(blocks[5], MdBlock::Heading { level: 3, .. }));
        assert!(matches!(blocks[6], MdBlock::Numbered { indent: 0, .. }));
    }

    #[test]
    fn extract_leading_category_badge_parses_bracket_colon_and_bold_tags() {
        let bracket = parse_inline_markdown("[PERF] Faster Mali-G52 frame pacing");
        let (tag, rest) = extract_leading_category_badge(&bracket).expect("should match [PERF]");
        assert_eq!(tag, CategoryTag::Perf);
        assert_eq!(rest, vec![MdSpan::Text("Faster Mali-G52 frame pacing".to_string())]);

        let bold = parse_inline_markdown("**FIX:** Resolved touch scroll jitter");
        let (tag, rest) = extract_leading_category_badge(&bold).expect("should match **FIX:**");
        assert_eq!(tag, CategoryTag::Fix);
        assert_eq!(rest, vec![MdSpan::Text("Resolved touch scroll jitter".to_string())]);

        let colon = parse_inline_markdown("ANDROID: Scoped Storage export");
        let (tag, rest) = extract_leading_category_badge(&colon).expect("should match ANDROID:");
        assert_eq!(tag, CategoryTag::Android);
        assert_eq!(rest, vec![MdSpan::Text("Scoped Storage export".to_string())]);

        let plain = parse_inline_markdown("Regular bullet item");
        assert!(extract_leading_category_badge(&plain).is_none());
    }
}
