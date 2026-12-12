//! Reusable clean-room **Obsidian / Gothic-Script** landscape UI chrome helpers,
//! animated splash/loading screen, and live screen-awareness bridge.
//!
//! Styled around the AMOLED Obsidian aesthetic:
//! - `#070709` obsidian canvas
//! - `#121319` rounded cards (`12px` radius) with `1px` `#232531` hairline borders
//! - `#F4F5F8` crisp white pill primary buttons (`18px` radius) with `#0B0C10` text
//! - `#161820` dark pill badges with `#232531` 1px borders and `#8E92A4` muted labels
//! - Calligraphic cursive (`Great Vibes`, OFL-1.1) wordmark paired with geometric sans
//!   (`Plus Jakarta Sans`, OFL-1.1) UI typography.

use std::sync::{LazyLock, RwLock};

use egui::{
    Align, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Id, InnerResponse, Layout,
    Margin, Order, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::studio_ui::theme;

/// Obsidian dark pill badge fill (`#161820`).
const PILL_BADGE_BG: Color32 = Color32::from_rgb(0x16, 0x18, 0x20);
/// Obsidian hairline stroke (`#232531`).
const PILL_BADGE_STROKE: Color32 = Color32::from_rgb(0x23, 0x25, 0x31);

/// Scales a color's alpha channel by `alpha` (`0.0..=1.0`) without distorting RGB hues.
#[inline]
fn scale_alpha(c: Color32, alpha: f32) -> Color32 {
    let a = ((c.a() as f32) * alpha.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Lazily builds and caches a single 128×128 RGBA Gaussian radial-blur texture in `ctx`.
/// GPU bilinear filtering (`TextureOptions::LINEAR`) stretches this texture smoothly to any
/// screen size with zero concentric ring banding and near-zero GPU cost (3 quads / 6 tris).
fn ambient_glow_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let id = Id::new("obsidian_ambient_gaussian_glow_v1");
    if let Some(handle) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return handle;
    }
    const SIZE: usize = 128;
    let mut pixels = vec![Color32::TRANSPARENT; SIZE * SIZE];
    let half = (SIZE as f32 - 1.0) * 0.5;
    let edge_exp = (-4.8_f32).exp();
    let inv_norm = 1.0 / (1.0 - edge_exp);

    for y in 0..SIZE {
        let dy = (y as f32 - half) / half;
        for x in 0..SIZE {
            let dx = (x as f32 - half) / half;
            let d2 = dx * dx + dy * dy;
            if d2 < 1.0 {
                let raw = ((-4.8 * d2).exp() - edge_exp) * inv_norm;
                let smooth = raw.clamp(0.0, 1.0).powf(1.35);
                let a = (smooth * 255.0).round().clamp(0.0, 255.0) as u8;
                pixels[y * SIZE + x] = Color32::from_rgba_unmultiplied(255, 255, 255, a);
            }
        }
    }
    let image = egui::ColorImage {
        size: [SIZE, SIZE],
        source_size: Vec2::new(SIZE as f32, SIZE as f32),
        pixels,
    };
    let handle = ctx.load_texture(
        "obsidian_ambient_gaussian_glow",
        image,
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
    handle
}

/// Paints a silky-smooth, truly blurry drifting white ambient gradient on an obsidian canvas
/// using a single cached 128×128 Gaussian radial texture sampled with bilinear filtering.
///
/// Zero per-frame allocations, zero blur shaders, zero concentric banding — only 3 textured
/// quads (6 triangles total) per frame so 60 FPS performance is completely unaffected.
pub fn paint_ambient_white_glow(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    t: f32,
    alpha: f32,
) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.001 || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let tex = ambient_glow_texture(ctx);
    let clipped = painter.with_clip_rect(rect);
    let w = rect.width();
    let h = rect.height();
    let base_r = w.max(h) * 0.56;
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

    // Three slow-drifting soft white luminous clouds gliding smoothly across the viewport.
    let orbs: [(Pos2, Vec2, Color32, f32); 3] = [
        (
            Pos2::new(
                rect.left() + w * (0.26 + 0.22 * (t * 0.27).sin()),
                rect.top() + h * (0.32 + 0.20 * (t * 0.21 + 0.7).cos()),
            ),
            Vec2::new(base_r * 1.18, base_r * 0.92),
            Color32::from_rgb(0xF6, 0xF8, 0xFF),
            0.13,
        ),
        (
            Pos2::new(
                rect.left() + w * (0.74 + 0.20 * (t * 0.23 + 2.1).cos()),
                rect.top() + h * (0.64 + 0.20 * (t * 0.19 + 1.4).sin()),
            ),
            Vec2::new(base_r * 1.05, base_r * 0.86),
            Color32::from_rgb(0xE8, 0xEE, 0xFF),
            0.11,
        ),
        (
            Pos2::new(
                rect.left() + w * (0.50 + 0.24 * (t * 0.16 + 4.0).sin()),
                rect.top() + h * (0.48 + 0.18 * (t * 0.25 + 3.2).cos()),
            ),
            Vec2::new(base_r * 0.88, base_r * 0.74),
            Color32::from_rgb(0xFF, 0xFF, 0xFF),
            0.09,
        ),
    ];

    for (center, size, color, peak_alpha) in orbs {
        let quad = Rect::from_center_size(center, size);
        clipped.image(tex.id(), quad, uv, scale_alpha(color, peak_alpha * alpha));
    }
}

/// Paints a sleek rounded pill progress bar with an animated gliding shimmer highlight.
/// When `fraction` is `None`, renders a smooth indeterminate gliding wave.
pub fn paint_shimmer_progress_bar(
    ui: &mut Ui,
    width: f32,
    height: f32,
    fraction: Option<f32>,
    t: f32,
    alpha: f32,
) {
    let pal = theme::current();
    let w = width.max(120.0);
    let h = height.max(6.0);
    let (track_rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    if !ui.is_rect_visible(track_rect) {
        return;
    }

    let p = ui.painter();
    let radius = CornerRadius::same(((h * 0.5).ceil() as u8).max(3));
    p.rect(
        track_rect,
        radius,
        scale_alpha(PILL_BADGE_BG, alpha),
        Stroke::new(1.0, scale_alpha(PILL_BADGE_STROKE, alpha)),
        StrokeKind::Inside,
    );

    let shimmer_phase = (t * 0.72).fract();
    match fraction.map(|f| f.clamp(0.0, 1.0)) {
        Some(pct) if pct > 0.005 => {
            let fill_w = (track_rect.width() * pct).max(h).min(track_rect.width());
            let fill_rect = Rect::from_min_size(track_rect.min, Vec2::new(fill_w, track_rect.height()));
            p.rect_filled(fill_rect, radius, scale_alpha(pal.accent, alpha));

            if pct < 0.999 {
                let band_w = (fill_w * 0.38).clamp(32.0, 110.0);
                let travel = fill_w + band_w;
                let band_x = fill_rect.min.x - band_w + shimmer_phase * travel;
                let clipped_p = p.with_clip_rect(fill_rect);
                let outer = Rect::from_min_size(
                    Pos2::new(band_x, fill_rect.min.y),
                    Vec2::new(band_w, fill_rect.height()),
                );
                let inner = Rect::from_min_size(
                    Pos2::new(band_x + band_w * 0.26, fill_rect.min.y),
                    Vec2::new(band_w * 0.48, fill_rect.height()),
                );
                clipped_p.rect_filled(outer, radius, scale_alpha(Color32::WHITE, 0.22 * alpha));
                clipped_p.rect_filled(inner, radius, scale_alpha(Color32::WHITE, 0.38 * alpha));
            }
        }
        _ => {
            let band_w = (track_rect.width() * 0.30).clamp(56.0, 150.0);
            let travel = track_rect.width() + band_w;
            let band_x = track_rect.min.x - band_w + shimmer_phase * travel;
            let clipped_p = p.with_clip_rect(track_rect.shrink(1.0));
            let outer = Rect::from_min_size(
                Pos2::new(band_x, track_rect.min.y),
                Vec2::new(band_w, track_rect.height()),
            );
            let core = Rect::from_min_size(
                Pos2::new(band_x + band_w * 0.22, track_rect.min.y),
                Vec2::new(band_w * 0.56, track_rect.height()),
            );
            clipped_p.rect_filled(outer, radius, scale_alpha(pal.accent, 0.34 * alpha));
            clipped_p.rect_filled(core, radius, scale_alpha(pal.accent, 0.88 * alpha));
        }
    }
}

/// Cycle period (seconds) between subtle metallic sheen sweeps on the cursive wordmark.
const WORDMARK_SHEEN_CYCLE_SECS: f64 = 4.5;
/// Active duration (seconds) of each luminous sheen sweep.
const WORDMARK_SHEEN_SWEEP_SECS: f64 = 1.1;

/// Paints a pre-laid-out cursive `Galley` with a lightweight, zero-allocation metallic
/// white sheen band that glides across the text every ~4.5s over ~1.1s.
///
/// When `schedule_repaint` is `true`, uses gentle `request_repaint_after` intervals
/// (50ms / ~20fps during the active sweep and up to 500ms between sweeps) so static
/// screens animate smoothly while costing ~0% GPU/CPU in the 3D editor.
fn paint_cursive_galley_with_sheen(
    ui: &Ui,
    text_pos: Pos2,
    galley: std::sync::Arc<egui::Galley>,
    base_color: Color32,
    alpha: f32,
    schedule_repaint: bool,
) {
    let painter = ui.painter();
    let galley_size = galley.size();
    let t = ui.input(|i| i.time);
    let phase = t.rem_euclid(WORDMARK_SHEEN_CYCLE_SECS);

    // Slightly soften near-white base ink into brushed silver-platinum so the
    // pure-white metallic glint band reads clearly on AMOLED screens.
    let base_tint = Color32::from_rgba_unmultiplied(
        (f32::from(base_color.r()) * 0.78) as u8,
        (f32::from(base_color.g()) * 0.80) as u8,
        (f32::from(base_color.b()) * 0.86) as u8,
        base_color.a(),
    );

    if phase < WORDMARK_SHEEN_SWEEP_SECS {
        let u = (phase / WORDMARK_SHEEN_SWEEP_SECS) as f32;
        let envelope = (u * std::f32::consts::PI).sin();
        let eased_u = u * u * (3.0 - 2.0 * u);

        painter.galley_with_override_text_color(
            text_pos,
            std::sync::Arc::clone(&galley),
            base_tint,
        );

        let text_rect = Rect::from_min_size(text_pos, galley_size).expand2(Vec2::new(6.0, 4.0));
        let band_w = (galley_size.x * 0.32).clamp(20.0, 64.0);
        let travel = text_rect.width() + band_w;
        let band_x = text_rect.min.x - band_w + eased_u * travel;
        let band_rect = Rect::from_min_size(
            Pos2::new(band_x, text_rect.min.y),
            Vec2::new(band_w, text_rect.height()),
        )
        .intersect(text_rect)
        .intersect(painter.clip_rect());

        if band_rect.is_positive() {
            let sheen_alpha = (envelope * 0.98 * alpha).clamp(0.0, 1.0);
            if sheen_alpha > 0.01 {
                let sheen_col = scale_alpha(Color32::WHITE, sheen_alpha);
                let clipped = painter.with_clip_rect(band_rect);
                clipped.galley_with_override_text_color(text_pos, galley, sheen_col);
            }
        }

        if schedule_repaint {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
    } else {
        painter.galley_with_override_text_color(text_pos, galley, base_tint);
        if schedule_repaint {
            let wait_ms = ((WORDMARK_SHEEN_CYCLE_SECS - phase) * 1000.0).max(50.0) as u64;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(wait_ms));
        }
    }
}

/// Renders the calligraphic brand title (e.g. `"Ro-Studio"`) in the bundled OFL-1.1
/// cursive script font paired with a crisp geometric sans subtitle underneath.
pub fn paint_cursive_brand_title(ui: &mut Ui, title: &str, subtitle: &str) {
    let pal = theme::current();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        paint_cursive_wordmark(ui, title, 32.0);
        if !subtitle.is_empty() {
            ui.label(
                RichText::new(subtitle)
                    .font(FontId::new(11.5, FontFamily::Name("medium".into())))
                    .color(pal.text_muted),
            );
        }
    });
}

/// Renders a compact inline calligraphic wordmark (e.g. `"Ro-Studio"`) suitable for
/// top studio bars without inflating landscape chrome height.
pub fn paint_cursive_wordmark(ui: &mut Ui, title: &str, size: f32) -> Response {
    let pal = theme::current();
    let galley = ui
        .painter()
        .layout_no_wrap(title.to_owned(), theme::cursive_font(size), pal.text);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    if ui.is_rect_visible(rect) {
        let pos = rect.min + Vec2::new(0.0, 1.5);
        paint_cursive_galley_with_sheen(ui, pos, galley, pal.text, 1.0, true);
    }
    response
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
    obsidian_status_badge_animated(ui, label, dot_color, None, 1.0)
}

/// Internal helper that renders an Obsidian pill status badge with optional pulsing dot
/// animation (`pulse_time`) and fade `alpha`.
fn obsidian_status_badge_animated(
    ui: &mut Ui,
    label: &str,
    dot_color: Option<Color32>,
    pulse_time: Option<f32>,
    alpha: f32,
) -> Response {
    let pal = theme::current();
    let font = FontId::new(11.5, FontFamily::Name("medium".into()));
    let text_col = scale_alpha(pal.text_muted, alpha);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, text_col);
    let dot_space = if dot_color.is_some() { 16.0 } else { 0.0 };
    let desired = Vec2::new(galley.size().x + 24.0 + dot_space, 26.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::hover());

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(theme::PILL_ROUNDING),
            scale_alpha(PILL_BADGE_BG, alpha),
            Stroke::new(1.0, scale_alpha(PILL_BADGE_STROKE, alpha)),
            StrokeKind::Inside,
        );
        let mut cursor_x = rect.min.x + 12.0;
        if let Some(dot) = dot_color {
            let dot_center = Pos2::new(cursor_x + 4.0, rect.center().y);
            if let Some(t) = pulse_time {
                let pulse = 0.5 + 0.5 * (t * 3.6).sin();
                // Soft pulsing outer halo ring around the status dot
                let halo_r = 3.8 + pulse * 3.0;
                let halo_a = (0.12 + (1.0 - pulse) * 0.28) * alpha;
                painter.circle_filled(dot_center, halo_r, scale_alpha(dot, halo_a));
                // Core pulsing dot
                let core_r = 3.1 + pulse * 0.65;
                let core_a = (0.78 + 0.22 * pulse) * alpha;
                painter.circle_filled(dot_center, core_r, scale_alpha(dot, core_a));
            } else {
                painter.circle_filled(dot_center, 3.5, scale_alpha(dot, alpha));
            }
            cursor_x += dot_space;
        }
        let text_pos = Pos2::new(cursor_x, rect.center().y - galley.size().y * 0.5);
        painter.galley(text_pos, galley, text_col);
    }

    response
}

/// Tracks smooth fade-out alpha over ~0.45s once studio initialization or place
/// loading finishes, so the transition into the 3D editor feels silky smooth.
#[derive(Debug, Clone)]
pub struct SplashAnimState {
    active: bool,
    alpha: f32,
    fade_started_at: Option<f64>,
    last_status: String,
    last_progress: f32,
}

impl Default for SplashAnimState {
    fn default() -> Self {
        Self::new()
    }
}

impl SplashAnimState {
    /// Duration (seconds) of the smooth fade-out transition into the 3D editor.
    pub const FADE_OUT_DURATION: f32 = 0.45;

    /// Creates a new splash state that starts visible (`alpha = 1.0`) and will
    /// fade out smoothly once `loading` becomes `false`.
    pub fn new() -> Self {
        Self {
            active: true,
            alpha: 1.0,
            fade_started_at: None,
            last_status: "Initializing Studio...".to_string(),
            last_progress: 0.0,
        }
    }

    /// Creates an initially hidden splash state (used for headless / automated
    /// screenshot harness runs).
    pub fn hidden() -> Self {
        Self {
            active: false,
            alpha: 0.0,
            fade_started_at: None,
            last_status: String::new(),
            last_progress: 1.0,
        }
    }

    /// Returns true while the splash overlay is still visible (either loading or fading out).
    #[inline]
    pub fn is_visible(&self) -> bool {
        self.alpha > 0.001
    }

    /// Returns the current opacity (`0.0..=1.0`).
    #[inline]
    pub fn alpha(&self) -> f32 {
        self.alpha
    }

    /// Advances the splash animation state for timestamp `now_secs` (typically
    /// `ctx.input(|i| i.time)`), returning the updated opacity (`0.0..=1.0`).
    pub fn update(&mut self, loading: bool, now_secs: f64, status: &str, progress: f32) -> f32 {
        if loading {
            self.active = true;
            self.fade_started_at = None;
            self.alpha = 1.0;
            if !status.is_empty() {
                self.last_status.clear();
                self.last_status.push_str(status);
            }
            self.last_progress = progress.clamp(0.0, 1.0);
            return self.alpha;
        }

        if !self.active && self.alpha <= 0.001 {
            self.alpha = 0.0;
            return 0.0;
        }

        self.active = false;
        self.last_progress = 1.0;
        let start = *self.fade_started_at.get_or_insert(now_secs);
        let elapsed = (now_secs - start).max(0.0) as f32;
        let t = (elapsed / Self::FADE_OUT_DURATION).clamp(0.0, 1.0);
        // Cubic ease-out fade from 1.0 -> 0.0 for a silky transition into the 3D editor.
        let eased = 1.0 - (1.0 - t).powi(3);
        self.alpha = if t >= 1.0 {
            0.0
        } else {
            (1.0 - eased).clamp(0.0, 1.0)
        };
        self.alpha
    }

    /// Updates the fade state from `ctx.input(|i| i.time)` and paints the animated
    /// Obsidian loading screen whenever visible. Returns `true` if painted.
    pub fn paint_if_visible(
        &mut self,
        ctx: &egui::Context,
        title: &str,
        status: &str,
        progress: f32,
        loading: bool,
    ) -> bool {
        let now = ctx.input(|i| i.time);
        let alpha = self.update(loading, now, status, progress);
        if alpha <= 0.001 {
            return false;
        }
        let display_status = if !loading {
            "Ready"
        } else if !status.is_empty() {
            status
        } else {
            &self.last_status
        };
        paint_loading_screen_with_alpha(ctx, title, display_status, self.last_progress, alpha);
        true
    }
}

/// Paints a full-screen AMOLED Obsidian landscape loading / splash screen with:
/// - Subtle breathing obsidian radial/ring glow behind the calligraphic wordmark (`title`)
/// - Pulsing status dot inside a `#161820` / `#232531` pill status badge (`status`)
/// - Smooth rounded progress bar (`progress` clamped to `0.0..=1.0`) with an animated
///   indeterminate shimmer / gliding highlight
/// - Continuous `ctx.request_repaint()` while visible.
pub fn paint_loading_screen(ctx: &egui::Context, title: &str, status: &str, progress: f32) {
    paint_loading_screen_with_alpha(ctx, title, status, progress, 1.0);
}

/// Paints the animated Obsidian loading screen with an explicit overall opacity
/// (`alpha` in `0.0..=1.0`) for smooth fade-out transitions via [`SplashAnimState`].
pub fn paint_loading_screen_with_alpha(
    ctx: &egui::Context,
    title: &str,
    status: &str,
    progress: f32,
    alpha: f32,
) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.001 {
        return;
    }

    // Keep animations smooth every frame while visible.
    ctx.request_repaint();

    let pal = theme::current();
    let pct = progress.clamp(0.0, 1.0);
    let t = ctx.input(|i| i.time) as f32;
    let viewport = ctx.viewport_rect();

    egui::Area::new(Id::new("obsidian_loading_screen"))
        .order(Order::Foreground)
        .fixed_pos(viewport.min)
        .interactable(alpha >= 0.99)
        .show(ctx, |ui| {
            ui.set_min_size(viewport.size());
            ui.set_max_size(viewport.size());

            // Full-bleed AMOLED obsidian canvas (#070709) + drifting blurry white ambient glow
            ui.painter().rect_filled(
                viewport,
                CornerRadius::ZERO,
                scale_alpha(pal.canvas, alpha),
            );
            paint_ambient_white_glow(ctx, ui.painter(), viewport, t, alpha);

            // Landscape-optimized wide centered obsidian card (never cramped portrait)
            let max_w = (viewport.width() - 32.0).max(260.0);
            let card_w = (viewport.width() * 0.62).clamp(360.0, 620.0).min(max_w);
            let card_h = 176.0_f32.min((viewport.height() - 28.0).max(136.0));
            let card_rect = Rect::from_center_size(viewport.center(), Vec2::new(card_w, card_h));

            // Subtle ambient breathing glow behind the card in obsidian space
            let breath = 0.5 + 0.5 * (t * 2.1).sin();
            let glow_tint = Color32::from_rgb(0xD8, 0xDE, 0xF2);
            let card_painter = ui.painter();
            card_painter.rect(
                card_rect.expand(1.0 + breath * 1.5),
                CornerRadius::same(theme::CARD_ROUNDING.saturating_add(2)),
                Color32::TRANSPARENT,
                Stroke::new(1.0, scale_alpha(glow_tint, (0.04 + breath * 0.05) * alpha)),
                StrokeKind::Outside,
            );

            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(card_rect)
                    .layout(Layout::top_down(Align::LEFT)),
                |card_ui| {
                    Frame::new()
                        .fill(scale_alpha(pal.card, alpha))
                        .stroke(Stroke::new(1.0, scale_alpha(pal.border, alpha)))
                        .corner_radius(CornerRadius::same(theme::CARD_ROUNDING))
                        .inner_margin(Margin::symmetric(22, 18))
                        .show(card_ui, |ui| {
                            ui.set_min_width((card_w - 44.0).max(200.0));

                            // Landscape header row: breathing glow + cursive wordmark on left,
                            // pulsing dark pill status badge on right.
                            ui.horizontal(|ui| {
                                let title_font = theme::cursive_font(42.0);
                                let title_col = scale_alpha(pal.text, alpha);
                                let galley = ui.painter().layout_no_wrap(
                                    title.to_owned(),
                                    title_font,
                                    title_col,
                                );
                                let (title_rect, _) = ui.allocate_exact_size(
                                    Vec2::new(galley.size().x + 8.0, galley.size().y.max(44.0)),
                                    Sense::hover(),
                                );

                                // Subtle breathing obsidian radial + ring glow behind the cursive wordmark
                                let glow_center = title_rect.center();
                                let p = ui.painter();
                                p.circle_filled(
                                    glow_center,
                                    48.0 + breath * 8.0,
                                    scale_alpha(glow_tint, (0.025 + breath * 0.025) * alpha),
                                );
                                p.circle_filled(
                                    glow_center,
                                    32.0 + breath * 5.0,
                                    scale_alpha(glow_tint, (0.04 + breath * 0.035) * alpha),
                                );
                                p.circle_stroke(
                                    glow_center,
                                    28.0 + breath * 7.0,
                                    Stroke::new(
                                        1.0,
                                        scale_alpha(glow_tint, (0.06 + breath * 0.08) * alpha),
                                    ),
                                );

                                let text_pos = Pos2::new(
                                    title_rect.min.x + 2.0,
                                    title_rect.center().y - galley.size().y * 0.5,
                                );
                                paint_cursive_galley_with_sheen(
                                    ui,
                                    text_pos,
                                    galley,
                                    title_col,
                                    alpha,
                                    false,
                                );

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let dot = if pct >= 1.0 { pal.success } else { pal.accent };
                                    obsidian_status_badge_animated(
                                        ui,
                                        status,
                                        Some(dot),
                                        Some(t),
                                        alpha,
                                    );
                                });
                            });

                            ui.add_space(20.0);

                            // Smooth rounded progress track with animated gliding shimmer
                            let track_w = ui.available_width();
                            let (track_rect, _) =
                                ui.allocate_exact_size(Vec2::new(track_w, 8.0), Sense::hover());
                            {
                                let p = ui.painter();
                                let track_radius = CornerRadius::same(4);
                                p.rect(
                                    track_rect,
                                    track_radius,
                                    scale_alpha(PILL_BADGE_BG, alpha),
                                    Stroke::new(1.0, scale_alpha(PILL_BADGE_STROKE, alpha)),
                                    StrokeKind::Inside,
                                );

                                let shimmer_phase = (t * 0.78).fract();
                                if pct > 0.01 {
                                    let fill_w = (track_rect.width() * pct)
                                        .max(8.0)
                                        .min(track_rect.width());
                                    let fill_rect = Rect::from_min_size(
                                        track_rect.min,
                                        Vec2::new(fill_w, track_rect.height()),
                                    );
                                    p.rect_filled(
                                        fill_rect,
                                        track_radius,
                                        scale_alpha(pal.accent, alpha),
                                    );

                                    // Gliding highlight shimmer clipped inside the filled portion
                                    if pct < 0.999 {
                                        let band_w = (fill_w * 0.36).clamp(28.0, 96.0);
                                        let travel = fill_w + band_w;
                                        let band_x = fill_rect.min.x - band_w + shimmer_phase * travel;
                                        let clipped_p = p.with_clip_rect(fill_rect);
                                        let outer = Rect::from_min_size(
                                            Pos2::new(band_x, fill_rect.min.y),
                                            Vec2::new(band_w, fill_rect.height()),
                                        );
                                        let inner = Rect::from_min_size(
                                            Pos2::new(band_x + band_w * 0.25, fill_rect.min.y),
                                            Vec2::new(band_w * 0.5, fill_rect.height()),
                                        );
                                        clipped_p.rect_filled(
                                            outer,
                                            track_radius,
                                            scale_alpha(Color32::WHITE, 0.20 * alpha),
                                        );
                                        clipped_p.rect_filled(
                                            inner,
                                            track_radius,
                                            scale_alpha(Color32::WHITE, 0.32 * alpha),
                                        );
                                    }
                                } else {
                                    // Indeterminate gliding shimmer across the full rounded track
                                    let band_w = (track_rect.width() * 0.30).clamp(48.0, 140.0);
                                    let travel = track_rect.width() + band_w;
                                    let band_x = track_rect.min.x - band_w + shimmer_phase * travel;
                                    let clipped_p = p.with_clip_rect(track_rect.shrink(1.0));
                                    let outer = Rect::from_min_size(
                                        Pos2::new(band_x, track_rect.min.y),
                                        Vec2::new(band_w, track_rect.height()),
                                    );
                                    let core = Rect::from_min_size(
                                        Pos2::new(band_x + band_w * 0.22, track_rect.min.y),
                                        Vec2::new(band_w * 0.56, track_rect.height()),
                                    );
                                    clipped_p.rect_filled(
                                        outer,
                                        track_radius,
                                        scale_alpha(pal.accent, 0.34 * alpha),
                                    );
                                    clipped_p.rect_filled(
                                        core,
                                        track_radius,
                                        scale_alpha(pal.accent, 0.85 * alpha),
                                    );
                                }
                            }

                            ui.add_space(10.0);

                            // Footer metadata row
                            let pct_label = if pct <= 0.01 {
                                "Loading...".to_string()
                            } else {
                                format!("{}%", (pct * 100.0).round() as u32)
                            };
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
                                    scale_alpha(pal.text_dim, alpha),
                                );
                                p.text(
                                    Pos2::new(footer_rect.max.x, footer_rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    pct_label,
                                    FontId::new(11.5, FontFamily::Name("medium".into())),
                                    scale_alpha(pal.text_muted, alpha),
                                );
                            }
                        });
                },
            );
        });
}

// ---------------------------------------------------------------------------
// Live Screen-Awareness Bridge (egui -> registered accessibility sink)
// ---------------------------------------------------------------------------

/// A semantic UI node extracted from the live `egui` frame for Android
/// screen-awareness / accessibility services.
///
/// Field layout mirrors `rostudio_android::accessibility::ScreenNode` 1-to-1
/// without introducing a circular crate dependency (`rostudio-android` depends
/// on `rostudio`, so `rostudio-android` registers a sink via
/// [`register_screen_nodes_hook`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenNodeInfo {
    pub id: i32,
    pub parent_id: i32,
    pub role: String,
    pub label: String,
    pub value: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub clickable: bool,
    pub editable: bool,
    pub focused: bool,
    pub checked: Option<bool>,
}

/// Optional snapshot of active Studio state passed alongside `egui::Context`
/// when collecting semantic screen nodes.
#[derive(Debug, Clone, Default)]
pub struct StudioScreenContext {
    pub screen_title: String,
    pub active_mode: String,
    pub active_tab: String,
    pub focused_textbox: bool,
    pub loading_status: Option<String>,
    pub panel_rects: Vec<(String, Rect)>,
}

/// Callback sink registered by platform frontends (e.g. `rostudio-android`) to
/// receive per-frame semantic screen-node snapshots.
pub type ScreenNodesHook = Box<dyn Fn(&[ScreenNodeInfo]) + Send + Sync>;

static SCREEN_NODES_HOOK: LazyLock<RwLock<Option<ScreenNodesHook>>> =
    LazyLock::new(|| RwLock::new(None));

/// Registers a global sink that receives live [`ScreenNodeInfo`] snapshots
/// collected from `egui` on each frame.
pub fn register_screen_nodes_hook(hook: ScreenNodesHook) {
    let mut guard = SCREEN_NODES_HOOK.write().unwrap_or_else(|e| e.into_inner());
    *guard = Some(hook);
}

/// Clears any previously registered screen-nodes sink.
pub fn clear_screen_nodes_hook() {
    let mut guard = SCREEN_NODES_HOOK.write().unwrap_or_else(|e| e.into_inner());
    *guard = None;
}

/// Fast check returning `true` when a screen-awareness sink is currently registered.
pub fn has_screen_nodes_hook() -> bool {
    SCREEN_NODES_HOOK
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
}

#[inline]
fn rect_to_px(rect: Rect, ppp: f32) -> (i32, i32, i32, i32) {
    if !rect.is_positive() {
        return (0, 0, 0, 0);
    }
    let x = (rect.min.x * ppp).round() as i32;
    let y = (rect.min.y * ppp).round() as i32;
    let w = (rect.width() * ppp).round().max(0.0) as i32;
    let h = (rect.height() * ppp).round().max(0.0) as i32;
    (x, y, w, h)
}

/// Extracts visible top-level panels, focused inputs, and active studio state
/// from `egui` into a flat parent-linked list of [`ScreenNodeInfo`] items.
pub fn collect_screen_nodes(ctx: &egui::Context) -> Vec<ScreenNodeInfo> {
    collect_screen_nodes_with_context(ctx, None)
}

/// Extracts visible top-level panels, focused inputs, and optional Studio state
/// metadata from `egui` into a flat parent-linked list of [`ScreenNodeInfo`] items.
pub fn collect_screen_nodes_with_context(
    ctx: &egui::Context,
    studio: Option<&StudioScreenContext>,
) -> Vec<ScreenNodeInfo> {
    let ppp = ctx.pixels_per_point().max(0.5);
    let viewport = ctx.viewport_rect();
    let (vx, vy, vw, vh) = rect_to_px(viewport, ppp);

    let root_label = studio
        .filter(|s| !s.screen_title.is_empty())
        .map(|s| s.screen_title.clone())
        .unwrap_or_else(|| "Ro-Studio".to_string());
    let root_value = studio
        .filter(|s| !s.active_mode.is_empty())
        .map(|s| s.active_mode.clone())
        .unwrap_or_else(|| "Edit".to_string());

    let mut nodes = Vec::with_capacity(16);
    let mut next_id: i32 = 1;

    // Node 1: Root window container
    let root_id = next_id;
    next_id += 1;
    nodes.push(ScreenNodeInfo {
        id: root_id,
        parent_id: -1,
        role: "window".to_string(),
        label: root_label,
        value: root_value,
        x: vx,
        y: vy,
        w: vw,
        h: vh,
        clickable: false,
        editable: false,
        focused: false,
        checked: None,
    });

    // Optional active loading status node
    if let Some(status) = studio.and_then(|s| s.loading_status.as_deref()) {
        if !status.is_empty() {
            nodes.push(ScreenNodeInfo {
                id: next_id,
                parent_id: root_id,
                role: "progressbar".to_string(),
                label: "Loading".to_string(),
                value: status.to_string(),
                x: vx,
                y: vy,
                w: vw,
                h: vh,
                clickable: false,
                editable: false,
                focused: false,
                checked: None,
            });
            next_id += 1;
        }
    }

    // Active ribbon tab / studio mode indicator
    if let Some(tab) = studio.filter(|s| !s.active_tab.is_empty()) {
        nodes.push(ScreenNodeInfo {
            id: next_id,
            parent_id: root_id,
            role: "tab".to_string(),
            label: tab.active_tab.clone(),
            value: tab.active_mode.clone(),
            x: vx,
            y: vy,
            w: vw,
            h: (32.0 * ppp).round() as i32,
            clickable: true,
            editable: false,
            focused: false,
            checked: Some(true),
        });
        next_id += 1;
    }

    // Named studio panel rects supplied by the editor (menu, ribbon, viewport, start page, etc.)
    if let Some(s) = studio {
        for (name, rect) in &s.panel_rects {
            if !rect.is_positive() {
                continue;
            }
            let (px, py, pw, ph) = rect_to_px(*rect, ppp);
            nodes.push(ScreenNodeInfo {
                id: next_id,
                parent_id: root_id,
                role: "panel".to_string(),
                label: name.clone(),
                value: String::new(),
                x: px,
                y: py,
                w: pw,
                h: ph,
                clickable: false,
                editable: false,
                focused: false,
                checked: None,
            });
            next_id += 1;
        }
    }

    // Visible top-level egui areas/layers (windows, popups, panels)
    let (layer_rects, focused_id) = ctx.memory(|m| {
        let mut rects: Vec<(Order, u64, Rect)> = Vec::new();
        for layer_id in m.areas().visible_layer_ids() {
            if let Some(rect) = m.area_rect(layer_id.id) {
                if rect.is_positive() {
                    rects.push((layer_id.order, layer_id.id.value(), rect));
                }
            }
        }
        rects.sort_by_key(|(order, id_val, _)| (*order, *id_val));
        (rects, m.focused())
    });

    for (order, id_val, rect) in layer_rects {
        let (ax, ay, aw, ah) = rect_to_px(rect, ppp);
        let role = match order {
            Order::Tooltip => "tooltip",
            Order::Foreground | Order::Middle => "dialog",
            _ => "panel",
        };
        nodes.push(ScreenNodeInfo {
            id: next_id,
            parent_id: root_id,
            role: role.to_string(),
            label: format!("egui_layer_{id_val:x}"),
            value: String::new(),
            x: ax,
            y: ay,
            w: aw,
            h: ah,
            clickable: false,
            editable: false,
            focused: false,
            checked: None,
        });
        next_id += 1;
    }

    // Focused widget / active text input node
    let wants_kb = ctx.egui_wants_keyboard_input();
    let studio_textbox = studio.is_some_and(|s| s.focused_textbox);
    if focused_id.is_some() || wants_kb || studio_textbox {
        let editable = wants_kb || studio_textbox;
        let label = if let Some(fid) = focused_id {
            format!("focused_{:x}", fid.value())
        } else {
            "focused_input".to_string()
        };
        nodes.push(ScreenNodeInfo {
            id: next_id,
            parent_id: root_id,
            role: if editable { "textfield" } else { "focus" }.to_string(),
            label,
            value: String::new(),
            x: vx,
            y: vy,
            w: vw,
            h: vh,
            clickable: true,
            editable,
            focused: true,
            checked: None,
        });
    }

    nodes
}

/// Collects live screen nodes from `egui` and forwards them to the registered
/// platform hook (no-op when no hook is registered).
pub fn publish_screen_nodes(ctx: &egui::Context, studio: Option<&StudioScreenContext>) {
    let guard = SCREEN_NODES_HOOK.read().unwrap_or_else(|e| e.into_inner());
    let Some(hook) = guard.as_ref() else {
        return;
    };
    let nodes = collect_screen_nodes_with_context(ctx, studio);
    hook(&nodes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    static HOOK_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn splash_anim_state_fades_out_smoothly() {
        let mut splash = SplashAnimState::new();
        assert!(splash.is_visible());
        assert_eq!(splash.alpha(), 1.0);

        // While loading, stays fully opaque.
        assert_eq!(splash.update(true, 1.0, "Downloading assets...", 0.4), 1.0);
        assert!(splash.is_visible());

        // Start fade-out at t = 2.0s.
        let a0 = splash.update(false, 2.0, "Ready", 1.0);
        assert!((a0 - 1.0).abs() < 1e-4);

        // Mid-fade (~0.225s elapsed): strictly between 0 and 1.
        let amid = splash.update(false, 2.225, "Ready", 1.0);
        assert!(amid > 0.01 && amid < 0.99, "expected mid-fade alpha, got {amid}");
        assert!(splash.is_visible());

        // After FADE_OUT_DURATION (0.45s): fully invisible.
        let aend = splash.update(false, 2.5, "Ready", 1.0);
        assert_eq!(aend, 0.0);
        assert!(!splash.is_visible());
    }

    #[test]
    fn collect_screen_nodes_and_hook_forwarding() {
        let _lock = HOOK_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_screen_nodes_hook();
        assert!(!has_screen_nodes_hook());

        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0))),
            ..Default::default()
        };
        let mut text = String::from("hello");
        let mut out = ctx.run_ui(raw, |ui| {
            egui::Panel::top("test_top_panel").show(ui, |ui| {
                ui.label("Ro-Studio");
                let resp = ui.text_edit_singleline(&mut text);
                resp.request_focus();
            });
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label("Viewport");
            });
        });
        out.textures_delta.clear();

        let studio = StudioScreenContext {
            screen_title: "Ro-Studio".to_string(),
            active_mode: "Edit".to_string(),
            active_tab: "Home".to_string(),
            focused_textbox: true,
            loading_status: None,
            panel_rects: vec![(
                "Viewport".to_string(),
                Rect::from_min_size(Pos2::new(0.0, 40.0), Vec2::new(1280.0, 680.0)),
            )],
        };

        let captured: Arc<Mutex<Vec<ScreenNodeInfo>>> = Arc::new(Mutex::new(Vec::new()));
        let captured_clone = Arc::clone(&captured);
        register_screen_nodes_hook(Box::new(move |nodes| {
            *captured_clone.lock().unwrap() = nodes.to_vec();
        }));
        assert!(has_screen_nodes_hook());

        publish_screen_nodes(&ctx, Some(&studio));

        let nodes = captured.lock().unwrap().clone();
        assert!(nodes.len() >= 3, "expected root, tab, panel, and focus nodes; got {}", nodes.len());
        assert_eq!(nodes[0].role, "window");
        assert_eq!(nodes[0].label, "Ro-Studio");
        assert_eq!(nodes[0].value, "Edit");
        assert!(nodes.iter().any(|n| n.role == "panel" && n.label == "Viewport"));
        assert!(nodes.iter().any(|n| n.role == "textfield" && n.editable && n.focused));

        clear_screen_nodes_hook();
        assert!(!has_screen_nodes_hook());
    }
}
