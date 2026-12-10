//! Reusable clean-room **Obsidian / Gothic-Script** landscape UI chrome helpers.
//!
//! Styled around the AMOLED Obsidian aesthetic:
//! - `#070709` obsidian canvas
//! - `#121319` rounded cards (`12px` radius) with `1px` `#232531` hairline borders
//! - `#F4F5F8` crisp white pill primary buttons (`18px` radius) with `#0B0C10` text
//! - `#8E92A4` muted secondary labels and pill status badges
//! - Calligraphic cursive (`Great Vibes`, OFL-1.1) wordmark paired with geometric sans
//!   (`Plus Jakarta Sans`, OFL-1.1) UI typography.

use egui::{
    Align, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Id, InnerResponse, Layout,
    Margin, Order, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::studio_ui::theme;

/// Renders the calligraphic brand title (e.g. `"Ro-Studio"`) in the bundled OFL-1.1
/// cursive script font paired with a crisp geometric sans subtitle underneath.
pub fn paint_cursive_brand_title(ui: &mut Ui, title: &str, subtitle: &str) {
    let pal = theme::current();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new(title)
                .font(theme::cursive_font(32.0))
                .color(pal.text),
        );
        if !subtitle.is_empty() {
            ui.label(
                RichText::new(subtitle)
                    .font(FontId::new(11.5, FontFamily::Name("medium".into())))
                    .color(pal.text_muted),
            );
        }
    });
}

/// Wraps `add_contents` in an Obsidian AMOLED rounded card (`#121319` fill, `1px` `#232531`
/// hairline border, `12px` corner radius, generous landscape padding).
pub fn obsidian_card<R>(
    ui: &mut Ui,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    let pal = theme::current();
    Frame::new()
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(theme::CARD_ROUNDING))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, add_contents)
}

/// Renders a crisp `#F4F5F8` white pill primary action button with `#0B0C10` text and
/// `18px` pill corner rounding.
pub fn obsidian_pill_button(ui: &mut Ui, label: &str) -> Response {
    let pal = theme::current();
    let font = FontId::new(13.5, FontFamily::Name("bold".into()));
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, pal.text_on_accent);
    let desired = Vec2::new((galley.size().x + 36.0).max(108.0), 36.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());

    if ui.is_rect_visible(rect) {
        let fill = if response.is_pointer_button_down_on() {
            pal.accent_secondary
        } else if response.hovered() {
            pal.accent_hover
        } else {
            pal.accent
        };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(theme::PILL_ROUNDING), fill);
        if response.has_focus() {
            painter.rect_stroke(
                rect.expand(1.5),
                CornerRadius::same(theme::PILL_ROUNDING),
                Stroke::new(1.5, pal.border_strong),
                StrokeKind::Outside,
            );
        }
        let text_pos = Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        painter.galley(text_pos, galley, pal.text_on_accent);
    }

    response
}

/// Renders a compact Obsidian pill status badge (`#161820` fill, `1px` `#232531` hairline
/// border, `18px` pill rounding) with an optional leading status dot.
pub fn obsidian_status_badge(
    ui: &mut Ui,
    label: &str,
    dot_color: Option<Color32>,
) -> Response {
    let pal = theme::current();
    let font = FontId::new(11.5, FontFamily::Name("medium".into()));
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, pal.text_muted);
    let dot_space = if dot_color.is_some() { 14.0 } else { 0.0 };
    let desired = Vec2::new(galley.size().x + 22.0 + dot_space, 24.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::hover());

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(theme::PILL_ROUNDING),
            pal.pill_bg,
            Stroke::new(1.0, pal.border),
            StrokeKind::Inside,
        );
        let mut cursor_x = rect.min.x + 11.0;
        if let Some(dot) = dot_color {
            painter.circle_filled(Pos2::new(cursor_x + 3.5, rect.center().y), 3.5, dot);
            cursor_x += dot_space;
        }
        let text_pos = Pos2::new(cursor_x, rect.center().y - galley.size().y * 0.5);
        painter.galley(text_pos, galley, pal.text_muted);
    }

    response
}

/// Paints a full-screen AMOLED Obsidian landscape loading / splash screen with the
/// calligraphic wordmark (`title`, e.g. `"Ro-Studio"`), a pill status badge (`status`),
/// and a smooth rounded progress bar (`progress` clamped to `0.0..=1.0`).
pub fn paint_loading_screen(ctx: &egui::Context, title: &str, status: &str, progress: f32) {
    let pal = theme::current();
    let pct = progress.clamp(0.0, 1.0);
    let viewport = ctx.viewport_rect();

    egui::Area::new(Id::new("obsidian_loading_screen"))
        .order(Order::Foreground)
        .fixed_pos(viewport.min)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_min_size(viewport.size());
            ui.set_max_size(viewport.size());

            // Full-bleed AMOLED obsidian canvas (#070709)
            ui.painter().rect_filled(viewport, CornerRadius::ZERO, pal.canvas);

            // Centered landscape hero card (wide horizontal proportions)
            let card_w = (viewport.width() - 48.0).clamp(280.0, 560.0);
            let card_h = 168.0_f32.min((viewport.height() - 32.0).max(132.0));
            let card_rect = Rect::from_center_size(viewport.center(), Vec2::new(card_w, card_h));

            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(card_rect)
                    .layout(Layout::top_down(Align::LEFT)),
                |card_ui| {
                    obsidian_card(card_ui, |ui| {
                        ui.set_min_width((card_w - 32.0).max(200.0));

                        // Landscape header row: cursive wordmark on left, pill status badge on right
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(title)
                                    .font(theme::cursive_font(40.0))
                                    .color(pal.text),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let dot = if pct >= 1.0 { pal.success } else { pal.accent };
                                obsidian_status_badge(ui, status, Some(dot));
                            });
                        });

                        ui.add_space(18.0);

                        // Smooth rounded progress track
                        let track_w = ui.available_width();
                        let (track_rect, _) =
                            ui.allocate_exact_size(Vec2::new(track_w, 8.0), Sense::hover());
                        {
                            let p = ui.painter();
                            let track_radius = CornerRadius::same(4);
                            p.rect(
                                track_rect,
                                track_radius,
                                pal.pill_bg,
                                Stroke::new(1.0, pal.border),
                                StrokeKind::Inside,
                            );
                            if pct > 0.0 {
                                let fill_w =
                                    (track_rect.width() * pct).max(8.0).min(track_rect.width());
                                let fill_rect = Rect::from_min_size(
                                    track_rect.min,
                                    Vec2::new(fill_w, track_rect.height()),
                                );
                                p.rect_filled(fill_rect, track_radius, pal.accent);
                            }
                        }

                        ui.add_space(8.0);

                        // Footer metadata row
                        let pct_label = format!("{}%", (pct * 100.0).round() as u32);
                        let (footer_rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 16.0),
                            Sense::hover(),
                        );
                        {
                            let p = ui.painter();
                            p.text(
                                Pos2::new(footer_rect.min.x, footer_rect.center().y),
                                Align2::LEFT_CENTER,
                                "Obsidian Studio Engine",
                                FontId::new(11.0, FontFamily::Proportional),
                                pal.text_dim,
                            );
                            p.text(
                                Pos2::new(footer_rect.max.x, footer_rect.center().y),
                                Align2::RIGHT_CENTER,
                                pct_label,
                                FontId::new(11.5, FontFamily::Name("medium".into())),
                                pal.text_muted,
                            );
                        }
                    });
                },
            );
        });
}
