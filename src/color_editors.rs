//! Studio's two colour editors in the Properties panel, as the Studio
//! an offline Studio runs show them (checks/ui/studio/brickcolor-popup.png,
//! color-dialog.png):
//!
//! - BrickColor: the `ColorPickerPopup` (368 × 400): Studio's palette as a
//!   honeycomb of pointy-top hexagons (26 × 29 px, 27.75 px apart, rows
//!   24 px apart, every row half a cell in from the one above), rows of 7, 8,
//!   … 13 … 8, 7 cells holding `BrickColor.palette(0 … 126)` in order, then
//!   a row of 12 greys, then a "More Colors" button. The current colour has a
//!   2-px red ring outside a 2-px yellow one. The hovered colour's name shows
//!   beside the pointer (Studio's names, Studio.App.RobloxCustomWidgets.
//!   BrickColor<n>).
//! - Color3: Qt's `QColorDialog` "Select Color" (522 × 399): 48 basic colours
//!   (Qt's fixed set), Pick Screen Color, 16 custom colours, Add to Custom
//!   Colors, the hue × saturation field (220 × 200, drawn at value 200, hue
//!   falling left to right, saturation falling downwards), the value strip
//!   with its arrow, the current colour's swatch, Hue / Sat / Val and Red /
//!   Green / Blue spin boxes, the Hex field, OK and Cancel. Studio applies
//!   the colour to the part live while the dialog is open; OK keeps it as
//!   one undo step, Cancel puts the old colour back (measured).

use egui::{Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use rbx_dom_weak::types::BrickColor;

pub(crate) const UI_FONT: f32 = 12.5;

/// `BrickColor.palette(0 … 127)`, read from Studio.
pub const PALETTE: [u16; 128] = [
    141, 301, 107, 26, 1012, 303, 1011, 304, 28, 1018, 302, 305, 306, 307, 308, 1021, 309, 310, 1019, 135, 102, 23,
    1010, 312, 313, 37, 1022, 1020, 1027, 311, 315, 1023, 1031, 316, 151, 317, 318, 319, 1024, 314, 1013, 1006, 321,
    322, 104, 1008, 119, 323, 324, 325, 320, 11, 1026, 1016, 1032, 1015, 327, 1005, 1009, 29, 328, 1028, 208, 45, 329,
    330, 331, 1004, 21, 332, 333, 24, 334, 226, 1029, 335, 336, 342, 343, 338, 1007, 339, 133, 106, 340, 341, 1001, 1,
    9, 1025, 337, 344, 345, 1014, 105, 346, 347, 348, 349, 1030, 125, 101, 350, 192, 351, 352, 353, 354, 1002, 5, 18,
    217, 355, 356, 153, 357, 358, 359, 360, 38, 361, 362, 199, 194, 363, 364, 365, 1003,
];
/// The grey row under the honeycomb (captured, left to right).
pub const GREY_ROW: [u16; 12] = [1003, 199, 194, 1002, 325, 348, 26, 302, 311, 320, 335, 1001];

pub const POPUP_SIZE: Vec2 = Vec2::new(368.0, 400.0);
const HEX_R: f32 = 14.5;

/// Every cell of the popup: (BrickColor number, centre from the popup's top
/// left). The honeycomb first (palette order), then the grey row.
pub fn popup_cells() -> Vec<(u16, Vec2)> {
    let mut out = Vec::with_capacity(139);
    let mut i = 0;
    for row in 0..13 {
        let k = row.min(12 - row) as f32;
        let n = 7 + row.min(12 - row);
        for c in 0..n {
            out.push((PALETTE[i], Vec2::new(100.5 - 13.875 * k + 27.75 * c as f32, 22.9 + 24.0 * row as f32)));
            i += 1;
        }
    }
    for (c, n) in GREY_ROW.iter().enumerate() {
        out.push((*n, Vec2::new(30.8 + 27.75 * c as f32, 339.5)));
    }
    out
}

fn more_colors_rect(origin: Pos2) -> Rect {
    Rect::from_min_size(origin + Vec2::new(10.0, 365.0), Vec2::new(348.0, 29.0))
}

fn hexagon(c: Pos2, r: f32) -> Vec<Pos2> {
    (0..6)
        .map(|i| {
            let a = std::f32::consts::FRAC_PI_3 * i as f32 - std::f32::consts::FRAC_PI_2;
            Pos2::new(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect()
}

fn rgb_of(n: u16) -> [u8; 3] {
    BrickColor::from_number(n).map(rostudio_render::scene::brick_rgb).unwrap_or([163, 162, 165])
}

pub struct BrickPopup {
    /// The property it edits ("BrickColor", or a BrickColorValue's "Value").
    pub prop: String,
    pub origin: Pos2,
    pub opened_frame: u64,
    pub hovered: Option<u16>,
}

/// Where the popup is drawn: under its cell, kept on screen.
pub fn popup_origin(ctx: &egui::Context, pop: &BrickPopup) -> Pos2 {
    let screen = ctx.content_rect();
    Pos2::new(
        pop.origin.x.min(screen.max.x - POPUP_SIZE.x).max(screen.min.x),
        pop.origin.y.min(screen.max.y - POPUP_SIZE.y).max(screen.min.y),
    )
}

pub enum BrickPick {
    None,
    Picked(BrickColor),
    MoreColors,
    Close,
}

/// Registers a modal draggable control rect in egui temp data so `Touch::filter`
/// routes drags on it immediately as Primary drags instead of scrolling.
pub(crate) fn push_modal_direct_drag(ctx: &egui::Context, rect: Rect) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Rect>>(egui::Id::new("rostudio_modal_direct_drag"))
            .push(rect);
    });
}

/// Draws the BrickColor popup; what the user did with it.
pub fn brick_popup_ui(ctx: &egui::Context, pop: &mut BrickPopup, current: Option<BrickColor>, frame: u64) -> BrickPick {
    let mut out = BrickPick::None;
    let screen = ctx.content_rect();
    let max_h = (screen.height() - 16.0).max(200.0);
    let needs_scroll = POPUP_SIZE.y > max_h;
    let mut origin = popup_origin(ctx, pop);
    if needs_scroll {
        origin.y = (screen.min.y + 8.0).min((screen.max.y - max_h).max(screen.min.y));
    }
    let backdrop = egui::Area::new(egui::Id::new("brickcolor_popup_backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| ui.allocate_exact_size(screen.size(), Sense::click_and_drag()).1);
    let backdrop_layer = backdrop.response.layer_id;
    let area = egui::Area::new(egui::Id::new("brickcolor_popup"))
        .order(egui::Order::Foreground)
        .constrain_to(screen)
        .fixed_pos(origin)
        .show(ctx, |ui| {
            let pal = crate::studio_ui::theme::current();
            let dialog_layer = ui.layer_id();
            ui.ctx().memory_mut(|m| m.areas_mut().set_sublayer(backdrop_layer, dialog_layer));
            let mut draw_cells = |ui: &mut egui::Ui, draw_bg: bool| -> Rect {
                let sense = if draw_bg { Sense::click_and_drag() } else { Sense::click() };
                let (rect, resp) = ui.allocate_exact_size(POPUP_SIZE, sense);
                let painter = ui.painter_at(rect);
                if draw_bg {
                    painter.rect_filled(rect, 8.0, pal.popup_bg);
                    painter.rect_stroke(rect, 8.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
                }
                let hover = resp.interact_pointer_pos().or(resp.hover_pos());
                pop.hovered = None;
                let cur = current.map(|b| b as u16);
                let mut ring_drawn = false;
                for (n, off) in popup_cells() {
                    let c = rect.min + off;
                    let rgb = rgb_of(n);
                    let fill = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    let edge = Color32::from_rgb((rgb[0] as f32 * 0.64) as u8, (rgb[1] as f32 * 0.64) as u8, (rgb[2] as f32 * 0.64) as u8);
                    painter.add(egui::Shape::convex_polygon(hexagon(c, HEX_R), fill, Stroke::new(1.5, edge)));
                    let inside = hover.is_some_and(|h| (h - c).length() < HEX_R * 0.9);
                    if inside {
                        pop.hovered = Some(n);
                    }
                    if Some(n) == cur && !ring_drawn {
                        ring_drawn = true;
                        painter.add(egui::Shape::closed_line(hexagon(c, HEX_R + 0.5), Stroke::new(2.0, pal.warning)));
                        painter.add(egui::Shape::closed_line(hexagon(c, HEX_R + 2.5), Stroke::new(2.0, pal.danger)));
                    } else if inside {
                        let ring = if pal.is_light { pal.border_strong } else { pal.text };
                        painter.add(egui::Shape::closed_line(hexagon(c, HEX_R + 0.5), Stroke::new(2.0, ring)));
                    }
                }
                let mr = more_colors_rect(rect.min);
                let mr_hover = hover.is_some_and(|h| mr.contains(h));
                painter.rect_filled(mr, 5.0, if mr_hover { pal.pill_hover } else { pal.pill_bg });
                painter.rect_stroke(mr, 5.0, Stroke::new(1.0, pal.border_subtle), egui::StrokeKind::Inside);
                painter.text(mr.center(), egui::Align2::CENTER_CENTER, "More Colors", FontId::proportional(UI_FONT), pal.text);
                if resp.clicked() {
                    if let Some(n) = pop.hovered {
                        if let Some(b) = BrickColor::from_number(n) {
                            out = BrickPick::Picked(b);
                        }
                    } else if resp.interact_pointer_pos().is_some_and(|p| mr.contains(p)) {
                        out = BrickPick::MoreColors;
                    }
                }
                if let (Some(n), Some(h)) = (pop.hovered, hover) {
                    let name = BrickColor::from_number(n).map(|b| b.to_string()).unwrap_or_default();
                    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("brickcolor_name"));
                    let p = ctx.layer_painter(layer);
                    let g = p.layout_no_wrap(name, FontId::proportional(UI_FONT), pal.text);
                    let sz = g.size() + Vec2::new(10.0, 6.0);
                    let mut pos = h + Vec2::new(14.0, 18.0);
                    if pos.x + sz.x > screen.max.x - 4.0 {
                        pos.x = (h.x - sz.x - 10.0).max(screen.min.x + 4.0);
                    }
                    if pos.y + sz.y > screen.max.y - 4.0 {
                        pos.y = (h.y - sz.y - 12.0).max(screen.min.y + 4.0);
                    }
                    let r = Rect::from_min_size(pos, sz);
                    p.rect_filled(r, 4.0, pal.popup_bg);
                    p.rect_stroke(r, 4.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
                    p.galley(r.min + Vec2::new(5.0, 3.0), g, pal.text);
                }
                rect
            };
            if needs_scroll {
                egui::Frame::new()
                    .fill(pal.popup_bg)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(8.0)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("brickcolor_popup_scroll")
                            .max_height(max_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                draw_cells(ui, false);
                            });
                    })
                    .response
                    .rect
            } else {
                draw_cells(ui, true)
            }
        });
    let rect = area.inner;
    let (pressed, esc) = ctx.input(|i| (i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten(), i.key_pressed(egui::Key::Escape)));
    let backdrop_dismiss = frame > pop.opened_frame
        && (backdrop.inner.clicked()
            || backdrop.inner.drag_started()
            || pressed.is_some_and(|p| !rect.contains(p)));
    if esc || backdrop_dismiss {
        if matches!(out, BrickPick::None) {
            out = BrickPick::Close;
        }
    }
    out
}

// ------------------------------------------------------------ Select Color

pub const DIALOG_SIZE: Vec2 = Vec2::new(522.0, 399.0);
const TITLE_H: f32 = 26.0;
const FIELD_RECT: (f32, f32, f32, f32) = (248.0, 21.0, 220.0, 200.0);
const STRIP_RECT: (f32, f32, f32, f32) = (486.0, 21.0, 13.0, 200.0);
const SWATCH_RECT: (f32, f32, f32, f32) = (248.0, 244.0, 58.0, 106.0);

fn r(o: Pos2, (x, y, w, h): (f32, f32, f32, f32)) -> Rect {
    Rect::from_min_size(o + Vec2::new(x, y), Vec2::new(w, h))
}

/// Qt's basic colours (QColorDialog's standard set) at row, column.
pub fn basic_color(row: usize, col: usize) -> [u8; 3] {
    let red = if row < 3 { [0, 170] } else { [85, 255] }[col % 2];
    let green = [0, 85, 170, 255][col / 2];
    let blue = [0, 127, 255][row % 3];
    [red, green, blue]
}

/// QColor::getHsv: hue 0–359 (−1 for greys, shown as 0), saturation and value 0–255.
pub fn rgb_to_hsv(c: [u8; 3]) -> (i32, i32, i32) {
    let (r, g, b) = (c[0] as f64, c[1] as f64, c[2] as f64);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let v = max;
    let s = if max > 0.0 { d * 255.0 / max } else { 0.0 };
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    ((h.round() as i32) % 360, s.round() as i32, v.round() as i32)
}

pub fn hsv_to_rgb(h: i32, s: i32, v: i32) -> [u8; 3] {
    let (h, s, v) = ((h.rem_euclid(360)) as f64, s.clamp(0, 255) as f64 / 255.0, v.clamp(0, 255) as f64 / 255.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [((r + m) * 255.0).round() as u8, ((g + m) * 255.0).round() as u8, ((b + m) * 255.0).round() as u8]
}

pub struct ColorDialog {
    pub prop: String,
    /// The objects it edits, with their colour before the dialog opened.
    pub originals: Vec<(rbx_dom_weak::types::Ref, rbx_dom_weak::types::Variant)>,
    pub rgb: [u8; 3],
    pub hsv: (i32, i32, i32),
    /// The spin box or hex field being typed into: (index, text).
    edit: Option<(usize, String)>,
    pub picking: bool,
    pick_at: Option<Pos2>,
    texture: Option<egui::TextureHandle>,
    pub opened_frame: u64,
    /// Last rendered scroll body height so viewport shrinks (e.g. Android soft
    /// keyboard opening) scroll the focused input into view on the same frame.
    last_body_h: f32,
}

pub enum DialogOut {
    None,
    Changed([u8; 3]),
    Ok,
    Cancel,
}

impl ColorDialog {
    pub fn new(prop: &str, originals: Vec<(rbx_dom_weak::types::Ref, rbx_dom_weak::types::Variant)>, rgb: [u8; 3], frame: u64) -> Self {
        ColorDialog {
            prop: prop.to_string(),
            originals,
            rgb,
            hsv: rgb_to_hsv(rgb),
            edit: None,
            picking: false,
            pick_at: None,
            texture: None,
            opened_frame: frame,
            last_body_h: 0.0,
        }
    }

    fn set_rgb(&mut self, c: [u8; 3]) {
        self.rgb = c;
        let (h, s, v) = rgb_to_hsv(c);
        // Greys keep the hue the user had (Qt does the same).
        self.hsv = (if s == 0 { self.hsv.0 } else { h }, s, v);
    }

    fn set_hsv(&mut self, h: i32, s: i32, v: i32) {
        self.hsv = (h.rem_euclid(360), s.clamp(0, 255), v.clamp(0, 255));
        self.rgb = hsv_to_rgb(self.hsv.0, self.hsv.1, self.hsv.2);
    }

    /// Qt's field image: hue across, saturation down, value 200.
    fn field_texture(&mut self, ctx: &egui::Context) -> egui::TextureId {
        if self.texture.is_none() {
            let (w, h) = (FIELD_RECT.2 as usize, FIELD_RECT.3 as usize);
            let mut img = egui::ColorImage::new([w, h], vec![Color32::BLACK; w * h]);
            for y in 0..h {
                for x in 0..w {
                    let hue = 360 - (x as i32) * 360 / (w as i32 - 1);
                    let sat = 255 - (y as i32) * 255 / (h as i32 - 1);
                    let c = hsv_to_rgb(hue, sat, 200);
                    img.pixels[y * w + x] = Color32::from_rgb(c[0], c[1], c[2]);
                }
            }
            self.texture = Some(ctx.load_texture("qt_color_field", img, egui::TextureOptions::NEAREST));
        }
        self.texture.as_ref().map(|t| t.id()).unwrap_or_default()
    }
}

pub(crate) fn button(ui: &mut egui::Ui, rect: Rect, label: &str) -> bool {
    let pal = crate::studio_ui::theme::current();
    let resp = ui.interact(rect, ui.id().with(("qtbtn", label)), Sense::click());
    let fill = if resp.hovered() { pal.pill_hover } else { pal.pill_bg };
    ui.painter().rect_filled(rect, 5.0, fill);
    ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0, pal.border_subtle), egui::StrokeKind::Inside);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, FontId::proportional(UI_FONT), pal.text);
    resp.clicked()
}

pub(crate) fn primary_button(ui: &mut egui::Ui, rect: Rect, label: &str) -> bool {
    let pal = crate::studio_ui::theme::current();
    let resp = ui.interact(rect, ui.id().with(("qtbtn_primary", label)), Sense::click());
    let fill = if resp.hovered() { pal.accent_hover } else { pal.accent };
    ui.painter().rect_filled(rect, 5.0, fill);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, FontId::proportional(UI_FONT), pal.text_on_accent);
    resp.clicked()
}

pub(crate) fn sunken(p: &egui::Painter, rect: Rect) {
    let pal = crate::studio_ui::theme::current();
    // Crisp themed frame around color fields, strips, and canvases.
    p.rect_stroke(rect.expand(1.0), 2.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
}

/// Computed modal geometry clamped strictly inside `screen` (which already
/// excludes the Android soft keyboard via `ctx.content_rect()`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialogLayout {
    pub area_origin: Pos2,
    pub visible_size: Vec2,
    pub body_max_size: Vec2,
    pub needs_scroll: bool,
}

/// Computes the clamped `Select Color` modal rect and scroll body bounds for
/// `screen`, guaranteeing the dialog never overflows behind the Android soft
/// keyboard or off a compact viewport.
pub fn dialog_layout(screen: Rect) -> DialogLayout {
    let total_w = DIALOG_SIZE.x;
    let total_h = DIALOG_SIZE.y + TITLE_H;
    let sw = screen.width().max(1.0);
    let sh = screen.height().max(1.0);
    let pad_x = if sw >= total_w + 16.0 {
        8.0
    } else if sw >= 200.0 {
        4.0
    } else {
        0.0
    };
    let pad_y = if sh >= total_h + 16.0 {
        8.0
    } else if sh >= 120.0 {
        4.0
    } else {
        0.0
    };
    let avail_w = (sw - pad_x * 2.0).max(1.0).min(sw);
    let avail_h = (sh - pad_y * 2.0).max(1.0).min(sh);
    let visible_w = total_w.min(avail_w);
    let visible_h = total_h.min(avail_h);
    let needs_scroll = visible_h < total_h || visible_w < total_w;
    let max_x = (screen.max.x - visible_w).max(screen.min.x);
    let max_y = (screen.max.y - visible_h).max(screen.min.y);
    let x = (screen.center().x - visible_w * 0.5).round().clamp(screen.min.x, max_x);
    let y = if needs_scroll {
        (screen.min.y + pad_y).min(max_y).max(screen.min.y)
    } else {
        (screen.center().y - visible_h * 0.5).round().clamp(screen.min.y, max_y)
    };
    DialogLayout {
        area_origin: Pos2::new(x, y),
        visible_size: Vec2::new(visible_w, visible_h),
        body_max_size: Vec2::new(visible_w.max(1.0), (visible_h - TITLE_H).max(1.0)),
        needs_scroll,
    }
}

/// Where the dialog's content (the 522 × 399 Qt client area) starts,
/// clamped inside the screen rect so it stays reachable on mobile screens.
pub fn dialog_origin(ctx: &egui::Context) -> Pos2 {
    let layout = dialog_layout(ctx.content_rect());
    layout.area_origin + Vec2::new(0.0, TITLE_H)
}

fn surrender_text_focus(ctx: &egui::Context) {
    if let Some(fid) = ctx.memory(|m| m.focused()) {
        if egui::TextEdit::load_state(ctx, fid).is_some() {
            ctx.memory_mut(|m| m.surrender_focus(fid));
        }
    }
}

/// Draws the Select Color dialog (modal); what changed.
pub fn color_dialog_ui(ctx: &egui::Context, d: &mut ColorDialog, custom: &mut [Option<[u8; 3]>; 16], frame: u64) -> DialogOut {
    let mut out = DialogOut::None;
    let tex = d.field_texture(ctx);
    // A screen pick in flight: the screenshot arrives a frame later.
    if let Some(at) = d.pick_at {
        let shot = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            let ppp = ctx.pixels_per_point();
            let (x, y) = ((at.x * ppp) as usize, (at.y * ppp) as usize);
            if x < img.size[0] && y < img.size[1] {
                let c = img.pixels[y * img.size[0] + x];
                d.set_rgb([c.r(), c.g(), c.b()]);
                d.edit = None;
                surrender_text_focus(ctx);
                out = DialogOut::Changed(d.rgb);
            }
            d.pick_at = None;
        }
    }
    let screen = ctx.content_rect();
    let layout = dialog_layout(screen);
    let reveal_focus = {
        let shrunk = d.last_body_h > 0.0 && (layout.body_max_size.y - d.last_body_h).abs() > 1.0;
        #[cfg(target_os = "android")]
        {
            shrunk || crate::android::keyboard::reveal()
        }
        #[cfg(not(target_os = "android"))]
        {
            shrunk
        }
    };
    d.last_body_h = layout.body_max_size.y;

    let backdrop = egui::Area::new(egui::Id::new("color_dialog_block"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| ui.allocate_exact_size(screen.size(), Sense::click_and_drag()).1);
    let backdrop_layer = backdrop.response.layer_id;
    if d.picking && backdrop.inner.clicked() {
        if let Some(p) = backdrop.inner.interact_pointer_pos() {
            d.pick_at = Some(p);
            d.picking = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
    }

    let was_editing = d.edit.is_some();
    let mut key_consumed = false;

    egui::Area::new(egui::Id::new("color_dialog"))
        .order(egui::Order::Foreground)
        .constrain_to(screen)
        .fixed_pos(layout.area_origin)
        .show(ctx, |ui| {
            let pal = crate::studio_ui::theme::current();
            let dialog_layer = ui.layer_id();
            ui.ctx().memory_mut(|m| m.areas_mut().set_sublayer(backdrop_layer, dialog_layer));
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let full = Rect::from_min_size(layout.area_origin, layout.visible_size);
            let p_outer = ui.painter().clone();
            p_outer.rect_filled(full, 8.0, pal.popup_bg);
            let (title, _) = ui.allocate_exact_size(Vec2::new(layout.visible_size.x, TITLE_H), Sense::hover());
            let top_round = egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
            p_outer.rect_filled(title, top_round, pal.bar);
            p_outer.line_segment([title.left_bottom(), title.right_bottom()], Stroke::new(1.0, pal.divider));
            p_outer.text(title.center(), egui::Align2::CENTER_CENTER, "Select Color", FontId::proportional(UI_FONT), pal.text);
            let close = Rect::from_center_size(Pos2::new(title.max.x - 14.0, title.center().y), Vec2::splat(16.0));
            let close_resp = ui.interact(close, ui.id().with("close"), Sense::click());
            rostudio_engine::ti::paint(&p_outer, close, "x", if close_resp.hovered() { pal.text } else { pal.text_muted });
            if close_resp.clicked() {
                out = DialogOut::Cancel;
            }

            // Always wrap the dialog body in a persistent ScrollArea so widget IDs
            // never change when the Android soft keyboard shrinks `content_rect()`
            // (previously switching between non-scroll and ScrollArea changed every
            // TextEdit's parent ID and immediately dropped focus + dismissed IME).
            egui::ScrollArea::both()
                .id_salt("color_dialog_body_scroll")
                .min_scrolled_width(layout.body_max_size.x)
                .min_scrolled_height(layout.body_max_size.y)
                .max_width(layout.body_max_size.x)
                .max_height(layout.body_max_size.y)
                .auto_shrink([false, false])
                .animated(false)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    let (body_rect, _) = ui.allocate_exact_size(DIALOG_SIZE, Sense::hover());
                    let o = body_rect.min;
                    let p = ui.painter().clone();
                    let font = FontId::proportional(UI_FONT);
                    p.text(o + Vec2::new(11.0, 18.0), egui::Align2::LEFT_CENTER, "Basic colors", font.clone(), pal.text);
                    p.text(o + Vec2::new(11.0, 258.0), egui::Align2::LEFT_CENTER, "Custom colors", font.clone(), pal.text);
                    // Basic and custom colour cells (18 × 14 on a 28 × 24 pitch).
                    let mut picked: Option<[u8; 3]> = None;
                    for row in 0..8 {
                        for col in 0..8 {
                            let (y0, c) = if row < 6 {
                                (37.0 + 24.0 * row as f32, Some(basic_color(row, col)))
                            } else {
                                (277.0 + 24.0 * (row - 6) as f32, custom[(row - 6) * 8 + col].or(Some([255, 255, 255])))
                            };
                            let cell = Rect::from_min_size(o + Vec2::new(16.0 + 28.0 * col as f32, y0), Vec2::new(18.0, 14.0));
                            p.rect_stroke(cell.expand(2.0), 3.0, Stroke::new(1.0, pal.border_subtle), egui::StrokeKind::Inside);
                            let c = c.unwrap_or([255, 255, 255]);
                            p.rect_filled(cell, 2.0, Color32::from_rgb(c[0], c[1], c[2]));
                            if ui.interact(cell.expand(2.0), ui.id().with(("cell", row, col)), Sense::click()).clicked() {
                                picked = Some(c);
                            }
                        }
                    }
                    if let Some(c) = picked {
                        d.set_rgb(c);
                        d.edit = None;
                        surrender_text_focus(ctx);
                        out = DialogOut::Changed(d.rgb);
                    }
                    if button(ui, Rect::from_min_size(o + Vec2::new(11.0, 182.0), Vec2::new(224.0, 25.0)), "Pick Screen Color") {
                        d.picking = true;
                    }
                    if button(ui, Rect::from_min_size(o + Vec2::new(11.0, 326.0), Vec2::new(224.0, 25.0)), "Add to Custom Colors") {
                        // Qt fills the next slot column by column (two rows).
                        let n = custom.iter().position(|c| c.is_none()).unwrap_or(0);
                        let slot = (n % 2) * 8 + n / 2;
                        custom[slot.min(15)] = Some(d.rgb);
                        if custom.iter().all(|c| c.is_some()) && n == 0 {
                            custom.iter_mut().for_each(|c| *c = None);
                            custom[0] = Some(d.rgb);
                        }
                    }
                    // The hue × saturation field and its crosshair.
                    let field = r(o, FIELD_RECT);
                    let field_vis = field.intersect(ui.clip_rect());
                    if field_vis.width() > 0.0 && field_vis.height() > 0.0 {
                        push_modal_direct_drag(ctx, field_vis);
                    }
                    sunken(&p, field);
                    p.image(tex, field, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                    let fresp = ui.interact(field, ui.id().with("field"), Sense::click_and_drag());
                    if let Some(q) = fresp.interact_pointer_pos().filter(|_| fresp.is_pointer_button_down_on() || fresp.clicked()) {
                        let prev = d.rgb;
                        let x = (q.x - field.min.x).clamp(0.0, field.width() - 1.0) as i32;
                        let y = (q.y - field.min.y).clamp(0.0, field.height() - 1.0) as i32;
                        let hue = 360 - x * 360 / (field.width() as i32 - 1);
                        let sat = 255 - y * 255 / (field.height() as i32 - 1);
                        let val = if d.hsv.2 == 0 { 255 } else { d.hsv.2 };
                        d.set_hsv(hue, sat, val);
                        d.edit = None;
                        surrender_text_focus(ctx);
                        if d.rgb != prev {
                            out = DialogOut::Changed(d.rgb);
                        }
                    }
                    let cx = field.min.x + ((360 - d.hsv.0) * (field.width() as i32 - 1) / 360) as f32;
                    let cy = field.min.y + ((255 - d.hsv.1) * (field.height() as i32 - 1) / 255) as f32;
                    let fp = ui.painter_at(field);
                    fp.rect_filled(Rect::from_min_size(Pos2::new(cx - 9.0, cy - 0.5), Vec2::new(20.0, 3.0)), 0.0, Color32::BLACK);
                    fp.rect_filled(Rect::from_min_size(Pos2::new(cx - 0.5, cy - 9.0), Vec2::new(3.0, 20.0)), 0.0, Color32::BLACK);
                    fp.rect_filled(Rect::from_min_size(Pos2::new(cx - 8.0, cy + 0.5), Vec2::new(18.0, 1.0)), 0.0, Color32::WHITE);
                    fp.rect_filled(Rect::from_min_size(Pos2::new(cx + 0.5, cy - 8.0), Vec2::new(1.0, 18.0)), 0.0, Color32::WHITE);
                    // The value strip: this hue and saturation from value 255 to 0.
                    let strip = r(o, STRIP_RECT);
                    sunken(&p, strip);
                    let top = hsv_to_rgb(d.hsv.0, d.hsv.1, 255);
                    let mut mesh = egui::Mesh::default();
                    let tc = Color32::from_rgb(top[0], top[1], top[2]);
                    mesh.colored_vertex(strip.left_top(), tc);
                    mesh.colored_vertex(strip.right_top(), tc);
                    mesh.colored_vertex(strip.right_bottom(), Color32::BLACK);
                    mesh.colored_vertex(strip.left_bottom(), Color32::BLACK);
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    p.add(mesh);
                    let strip_hit = strip.expand2(Vec2::new(0.0, 0.0)).with_max_x(strip.max.x + 8.0);
                    let strip_vis = strip_hit.intersect(ui.clip_rect());
                    if strip_vis.width() > 0.0 && strip_vis.height() > 0.0 {
                        push_modal_direct_drag(ctx, strip_vis);
                    }
                    let sresp = ui.interact(strip_hit, ui.id().with("strip"), Sense::click_and_drag());
                    if let Some(q) = sresp.interact_pointer_pos().filter(|_| sresp.is_pointer_button_down_on() || sresp.clicked()) {
                        let prev = d.rgb;
                        let y = (q.y - strip.min.y).clamp(0.0, strip.height() - 1.0) as i32;
                        let val = 255 - y * 255 / (strip.height() as i32 - 1);
                        d.set_hsv(d.hsv.0, d.hsv.1, val);
                        d.edit = None;
                        surrender_text_focus(ctx);
                        if d.rgb != prev {
                            out = DialogOut::Changed(d.rgb);
                        }
                    }
                    let ay = strip.min.y + ((255 - d.hsv.2) * (strip.height() as i32 - 1) / 255) as f32;
                    p.add(egui::Shape::convex_polygon(
                        vec![Pos2::new(strip.max.x + 1.5, ay), Pos2::new(strip.max.x + 6.5, ay - 5.0), Pos2::new(strip.max.x + 6.5, ay + 5.0)],
                        pal.text,
                        Stroke::NONE,
                    ));
                    // The swatch.
                    let sw = r(o, SWATCH_RECT);
                    sunken(&p, sw);
                    p.rect_filled(sw, 0.0, Color32::from_rgb(d.rgb[0], d.rgb[1], d.rgb[2]));
                    // Snapshot `d.edit` before drawing inputs so switching focus from a
                    // later field (e.g. Hex) directly to an earlier field (e.g. Red) in
                    // one click does not lose the previous field's uncommitted buffer.
                    let prev_edit = d.edit.clone();
                    // Spin boxes and the hex field.
                    let spins: [(&str, f32, f32, i32, i32); 6] = [
                        ("Hue:", 363.0, 243.0, d.hsv.0, 359),
                        ("Sat:", 363.0, 270.0, d.hsv.1, 255),
                        ("Val:", 363.0, 297.0, d.hsv.2, 255),
                        ("Red:", 462.0, 243.0, d.rgb[0] as i32, 255),
                        ("Green:", 462.0, 270.0, d.rgb[1] as i32, 255),
                        ("Blue:", 462.0, 297.0, d.rgb[2] as i32, 255),
                    ];
                    let mut changed: Option<(usize, i32)> = None;
                    for (i, (label, x, y, value, max)) in spins.iter().enumerate() {
                        let rect = Rect::from_min_size(o + Vec2::new(*x, *y), Vec2::new(43.0, 21.0));
                        p.text(Pos2::new(rect.min.x - 5.0, rect.center().y), egui::Align2::RIGHT_CENTER, *label, font.clone(), pal.text);
                        let res = spin_box_ex(ui, rect, i, *value, *max, &mut d.edit, &prev_edit, reveal_focus);
                        key_consumed |= res.key_consumed;
                        if let Some(v) = res.changed {
                            changed = Some((i, v));
                        }
                    }
                    if let Some((i, v)) = changed {
                        match i {
                            0 => d.set_hsv(v, d.hsv.1, d.hsv.2),
                            1 => d.set_hsv(d.hsv.0, v, d.hsv.2),
                            2 => d.set_hsv(d.hsv.0, d.hsv.1, v),
                            _ => {
                                let mut c = d.rgb;
                                c[i - 3] = v.clamp(0, 255) as u8;
                                d.set_rgb(c);
                            }
                        }
                        out = DialogOut::Changed(d.rgb);
                    }
                    let hex = Rect::from_min_size(o + Vec2::new(363.0, 329.0), Vec2::new(93.0, 21.0));
                    let hex_id = ui.make_persistent_id("color_dialog_hex_input");
                    let hex_focused_before = ui.memory(|m| m.has_focus(hex_id));
                    p.text(Pos2::new(hex.min.x - 5.0, hex.center().y), egui::Align2::RIGHT_CENTER, "Hex:", font.clone(), pal.text);
                    p.rect_filled(hex, 4.0, pal.input_bg);
                    p.rect_stroke(
                        hex,
                        4.0,
                        Stroke::new(1.0, if hex_focused_before { pal.accent } else { pal.border_subtle }),
                        egui::StrokeKind::Inside,
                    );
                    let shown = format!("#{:02x}{:02x}{:02x}", d.rgb[0], d.rgb[1], d.rgb[2]);
                    let mut text = match &d.edit {
                        Some((6, t)) => t.clone(),
                        _ => match &prev_edit {
                            Some((6, t)) => t.clone(),
                            _ => shown.clone(),
                        },
                    };
                    let resp = {
                        let mut child_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(hex)
                                .layout(egui::Layout::centered_and_justified(egui::Direction::TopDown)),
                        );
                        child_ui.spacing_mut().interact_size.y = hex.height();
                        child_ui.set_clip_rect(child_ui.clip_rect().intersect(hex));
                        egui::TextEdit::singleline(&mut text)
                            .id(hex_id)
                            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2)))
                            .font(font.clone())
                            .desired_width((hex.width() - 8.0).max(8.0))
                            .clip_text(true)
                            .text_color(pal.text)
                            .show(&mut child_ui)
                            .response
                    };
                    if resp.gained_focus() || resp.changed() || (resp.has_focus() && reveal_focus) {
                        ui.scroll_to_rect(hex.expand2(Vec2::new(8.0, 20.0)), Some(egui::Align::Center));
                    }
                    let (enter_k, esc_k) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
                    if resp.has_focus() {
                        d.edit = Some((6, text.clone()));
                        if resp.changed() {
                            if let Some(c) = parse_hex(&text) {
                                if c != d.rgb {
                                    d.set_rgb(c);
                                    out = DialogOut::Changed(d.rgb);
                                }
                            }
                        }
                        if enter_k {
                            if let Some(c) = parse_hex(&text) {
                                if c != d.rgb {
                                    d.set_rgb(c);
                                    out = DialogOut::Changed(d.rgb);
                                }
                            }
                            d.edit = None;
                            resp.surrender_focus();
                            key_consumed = true;
                        } else if esc_k {
                            d.edit = None;
                            resp.surrender_focus();
                            key_consumed = true;
                        }
                    } else if resp.lost_focus() {
                        if esc_k {
                            key_consumed = true;
                        } else {
                            if let Some(c) = parse_hex(&text) {
                                if c != d.rgb {
                                    d.set_rgb(c);
                                    out = DialogOut::Changed(d.rgb);
                                }
                            }
                            if enter_k {
                                key_consumed = true;
                            }
                        }
                        if matches!(d.edit, Some((6, _))) {
                            d.edit = None;
                        }
                    }
                    if primary_button(ui, Rect::from_min_size(o + Vec2::new(355.0, 363.0), Vec2::new(75.0, 25.0)), "OK") {
                        if let Some((idx, ref t)) = d.edit {
                            if idx == 6 {
                                if let Some(c) = parse_hex(t) {
                                    d.set_rgb(c);
                                }
                            } else if let Ok(v) = t.trim().parse::<i32>() {
                                match idx {
                                    0 => d.set_hsv(v.clamp(0, 359), d.hsv.1, d.hsv.2),
                                    1 => d.set_hsv(d.hsv.0, v.clamp(0, 255), d.hsv.2),
                                    2 => d.set_hsv(d.hsv.0, d.hsv.1, v.clamp(0, 255)),
                                    3..=5 => {
                                        let mut c = d.rgb;
                                        c[idx - 3] = v.clamp(0, 255) as u8;
                                        d.set_rgb(c);
                                    }
                                    _ => {}
                                }
                            }
                        }
                        d.edit = None;
                        out = DialogOut::Ok;
                    }
                    if button(ui, Rect::from_min_size(o + Vec2::new(436.0, 363.0), Vec2::new(75.0, 25.0)), "Cancel") {
                        out = DialogOut::Cancel;
                    }
                    if d.picking {
                        p.text(o + Vec2::new(123.0, 216.0), egui::Align2::CENTER_CENTER, "Click anywhere to pick", font.clone(), pal.accent);
                    }
                });
            p_outer.rect_stroke(full, 8.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
        });
    let (esc, enter) = ctx.input(|i| (i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::Enter)));
    if frame > d.opened_frame && !was_editing && !key_consumed && d.edit.is_none() {
        if esc {
            out = DialogOut::Cancel;
        } else if enter {
            out = DialogOut::Ok;
        }
    }
    out
}

pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if s.len() == 3 {
        let v = u32::from_str_radix(s, 16).ok()?;
        let r = ((v >> 8) & 0xf) as u8;
        let g = ((v >> 4) & 0xf) as u8;
        let b = (v & 0xf) as u8;
        return Some([r * 17, g * 17, b * 17]);
    }
    (s.len() == 6).then_some(())?;
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

struct SpinResult {
    changed: Option<i32>,
    key_consumed: bool,
}

fn spin_box_ex(
    ui: &mut egui::Ui,
    rect: Rect,
    idx: usize,
    value: i32,
    max: i32,
    edit: &mut Option<(usize, String)>,
    prev_edit: &Option<(usize, String)>,
    reveal_focus: bool,
) -> SpinResult {
    let pal = crate::studio_ui::theme::current();
    let p = ui.painter().clone();
    let field_id = ui.make_persistent_id(("color_spin_input", idx));
    let focused_before = ui.memory(|m| m.has_focus(field_id));
    p.rect_filled(rect, 4.0, pal.input_bg);
    p.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, if focused_before { pal.accent } else { pal.border_subtle }),
        egui::StrokeKind::Inside,
    );
    let arrows = Rect::from_min_max(Pos2::new(rect.max.x - 12.0, rect.min.y), rect.max);
    let up = Rect::from_min_max(arrows.min, Pos2::new(arrows.max.x, arrows.center().y));
    let down = Rect::from_min_max(Pos2::new(arrows.min.x, arrows.center().y), arrows.max);
    rostudio_engine::ti::paint(&p, Rect::from_center_size(up.center() + Vec2::new(0.0, 1.5), Vec2::splat(9.0)), "chevron-up", pal.text_muted);
    rostudio_engine::ti::paint(&p, Rect::from_center_size(down.center() - Vec2::new(0.0, 1.5), Vec2::splat(9.0)), "chevron-down", pal.text_muted);
    let mut out = None;
    let mut arrow_clicked = false;
    let current_base = match edit {
        Some((i, t)) if *i == idx => t.trim().parse::<i32>().ok().unwrap_or(value),
        _ => value,
    };
    if ui.interact(up, ui.id().with(("spin_up", idx)), Sense::click()).clicked() {
        let next = if idx == 0 { (current_base + 1).rem_euclid(360) } else { (current_base + 1).clamp(0, max) };
        out = Some(next);
        arrow_clicked = true;
    }
    if ui.interact(down, ui.id().with(("spin_down", idx)), Sense::click()).clicked() {
        let next = if idx == 0 { (current_base - 1).rem_euclid(360) } else { (current_base - 1).clamp(0, max) };
        out = Some(next);
        arrow_clicked = true;
    }
    if arrow_clicked {
        if let Some(next) = out {
            if focused_before {
                *edit = Some((idx, next.to_string()));
            } else if matches!(edit, Some((i, _)) if *i == idx) {
                *edit = None;
            }
        }
    }
    let mut text = match edit {
        Some((i, t)) if *i == idx => t.clone(),
        _ => match prev_edit {
            Some((i, t)) if *i == idx => t.clone(),
            _ => value.to_string(),
        },
    };
    let input_rect = Rect::from_min_max(rect.min, Pos2::new(arrows.min.x, rect.max.y));
    let resp = {
        let mut child_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(input_rect)
                .layout(egui::Layout::centered_and_justified(egui::Direction::TopDown)),
        );
        child_ui.spacing_mut().interact_size.y = input_rect.height();
        child_ui.set_clip_rect(child_ui.clip_rect().intersect(input_rect));
        egui::TextEdit::singleline(&mut text)
            .id(field_id)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(3, 2)))
            .font(FontId::proportional(UI_FONT))
            .desired_width((input_rect.width() - 6.0).max(8.0))
            .clip_text(true)
            .text_color(pal.text)
            .show(&mut child_ui)
            .response
    };
    if resp.gained_focus() || resp.changed() || (resp.has_focus() && reveal_focus) {
        ui.scroll_to_rect(rect.expand2(Vec2::new(8.0, 20.0)), Some(egui::Align::Center));
    }
    let (wheel, enter, esc) = ui.input(|i| (i.smooth_scroll_delta.y, i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
    let mut key_consumed = false;
    if resp.has_focus() {
        if !arrow_clicked {
            *edit = Some((idx, text.clone()));
            if resp.changed() {
                if let Ok(v) = text.trim().parse::<i32>() {
                    out = Some(v.clamp(0, max));
                }
            }
        }
        if wheel != 0.0 {
            let base = text.trim().parse::<i32>().ok().unwrap_or(value);
            let next = if idx == 0 {
                (base + wheel.signum() as i32).rem_euclid(360)
            } else {
                (base + wheel.signum() as i32).clamp(0, max)
            };
            out = Some(next);
            *edit = Some((idx, next.to_string()));
        }
        if enter {
            if let Ok(v) = text.trim().parse::<i32>() {
                out = Some(v.clamp(0, max));
            }
            *edit = None;
            resp.surrender_focus();
            key_consumed = true;
        } else if esc {
            *edit = None;
            resp.surrender_focus();
            key_consumed = true;
        }
    } else if resp.lost_focus() {
        if esc {
            key_consumed = true;
        } else {
            if out.is_none() {
                out = text.trim().parse::<i32>().ok().map(|v| v.clamp(0, max));
            }
            if enter {
                key_consumed = true;
            }
        }
        if matches!(edit, Some((i, _)) if *i == idx) {
            *edit = None;
        }
    }
    SpinResult {
        changed: out.filter(|v| *v != value),
        key_consumed,
    }
}

/// A Qt spin box: the number (typed into when clicked) and up / down arrows.
pub(crate) fn spin_box(ui: &mut egui::Ui, rect: Rect, idx: usize, value: i32, max: i32, edit: &mut Option<(usize, String)>) -> Option<i32> {
    spin_box_ex(ui, rect, idx, value, max, edit, &None, false).changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        rostudio_engine::ti::install(&ctx);
        ctx
    }

    fn run_dialog_frame(
        ctx: &egui::Context,
        d: &mut ColorDialog,
        custom: &mut [Option<[u8; 3]>; 16],
        screen: Rect,
        events: Vec<egui::Event>,
        frame: u64,
    ) -> DialogOut {
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(screen);
        raw.events = events;
        let mut res = DialogOut::None;
        let mut full_out = ctx.run_ui(raw, |ui| {
            res = color_dialog_ui(ui.ctx(), d, custom, frame);
        });
        full_out.textures_delta.clear();
        res
    }

    fn click_at(
        ctx: &egui::Context,
        d: &mut ColorDialog,
        custom: &mut [Option<[u8; 3]>; 16],
        screen: Rect,
        pos: Pos2,
        frame: &mut u64,
    ) -> DialogOut {
        run_dialog_frame(
            ctx,
            d,
            custom,
            screen,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            *frame,
        );
        *frame += 1;
        let out = run_dialog_frame(
            ctx,
            d,
            custom,
            screen,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            *frame,
        );
        *frame += 1;
        out
    }

    fn key_press(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn select_all_and_type(text: &str) -> Vec<egui::Event> {
        vec![
            egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
            egui::Event::Text(text.to_string()),
        ]
    }

    /// Studio's palette fills the honeycomb in order; Qt's basic colours and
    /// HSV match the captured dialog (grey 163, 162, 165 is hue 260, sat 5).
    #[test]
    fn studio_layouts() {
        let cells = popup_cells();
        assert_eq!(cells.len(), 139);
        assert_eq!(cells[0].0, 141);
        assert!((cells[57].1.x - 17.0).abs() < 0.5 && (cells[57].1.y - 166.9).abs() < 0.5);
        assert_eq!(cells[126].0, 365);
        assert_eq!(basic_color(0, 1), [170, 0, 0]);
        assert_eq!(basic_color(4, 3), [255, 85, 127]);
        assert_eq!(rgb_to_hsv([163, 162, 165]), (260, 5, 165));
        assert_eq!(hsv_to_rgb(0, 255, 255), [255, 0, 0]);
        assert_eq!(parse_hex("#a3a2a5"), Some([163, 162, 165]));
        assert_eq!(parse_hex("ff00aa"), Some([255, 0, 170]));
        assert_eq!(parse_hex("#f0a"), Some([255, 0, 170]));
        assert_eq!(parse_hex("#ff"), None);
        assert_eq!(parse_hex("+12"), None);
    }

    #[test]
    fn hex_input_accepts_partial_prefixed_and_unprefixed_without_clobbering() {
        let ctx = test_ctx();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        let mut d = ColorDialog::new("BackgroundColor3", Vec::new(), [163, 162, 165], 1);
        let mut custom = [None; 16];

        // Two initial layout frames (egui Area's first frame is a non-interactable sizing pass).
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, vec![], 2);
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, vec![], 3);
        let body_origin = dialog_origin(&ctx);
        let hex_center = body_origin + Vec2::new(363.0 + 40.0, 329.0 + 10.0);

        // Click Hex input to focus.
        let mut f = 4;
        click_at(&ctx, &mut d, &mut custom, screen, hex_center, &mut f);
        assert!(matches!(d.edit, Some((6, _))), "Hex field should be focused");

        // Type partial `#ff`: buffer must NOT be clobbered and RGB stays unchanged.
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, select_all_and_type("#ff"), f); f += 1;
        assert_eq!(d.edit.as_ref().map(|(i, s)| (*i, s.as_str())), Some((6, "#ff")));
        assert_eq!(d.rgb, [163, 162, 165]);

        // Finish typing `00aa` -> `#ff00aa` applies live without clobbering buffer.
        let out = run_dialog_frame(&ctx, &mut d, &mut custom, screen, vec![egui::Event::Text("00aa".into())], f); f += 1;
        assert!(matches!(out, DialogOut::Changed([255, 0, 170])));
        assert_eq!(d.rgb, [255, 0, 170]);
        assert_eq!(d.edit.as_ref().map(|(i, s)| (*i, s.as_str())), Some((6, "#ff00aa")));

        // Replace with unprefixed `00cc88` and press Enter: commits without closing dialog.
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, select_all_and_type("00cc88"), f); f += 1;
        assert_eq!(d.rgb, [0, 204, 136]);
        let enter_out = run_dialog_frame(&ctx, &mut d, &mut custom, screen, vec![key_press(egui::Key::Enter)], f);
        assert!(!matches!(enter_out, DialogOut::Ok | DialogOut::Cancel), "Enter in Hex must not close dialog");
        assert_eq!(d.rgb, [0, 204, 136]);
        assert!(d.edit.is_none());
    }

    #[test]
    fn rgb_and_hsv_spin_boxes_preserve_mid_edit_text_and_apply_live() {
        let ctx = test_ctx();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        let mut d = ColorDialog::new("BackgroundColor3", Vec::new(), [100, 120, 140], 1);
        let mut custom = [None; 16];

        run_dialog_frame(&ctx, &mut d, &mut custom, screen, vec![], 2);
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, vec![], 3);
        let body_origin = dialog_origin(&ctx);

        // Edit Red (index 3, x=462, y=243).
        let mut f = 4;
        let red_center = body_origin + Vec2::new(462.0 + 12.0, 243.0 + 10.0);
        click_at(&ctx, &mut d, &mut custom, screen, red_center, &mut f);
        assert!(matches!(d.edit, Some((3, _))));

        // Select all + Backspace leaves empty buffer without clobbering or resetting RGB.
        run_dialog_frame(
            &ctx,
            &mut d,
            &mut custom,
            screen,
            vec![
                egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
                key_press(egui::Key::Backspace),
            ],
            f,
        ); f += 1;
        assert_eq!(d.edit.as_ref().map(|(i, s)| (*i, s.as_str())), Some((3, "")));
        assert_eq!(d.rgb, [100, 120, 140]);

        // Type `2`, then `4`, then `0` -> updates live to 2, 24, 240 without clobbering.
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, vec![egui::Event::Text("2".into())], f); f += 1;
        assert_eq!(d.rgb[0], 2);
        assert_eq!(d.edit.as_ref().map(|(i, s)| (*i, s.as_str())), Some((3, "2")));

        run_dialog_frame(&ctx, &mut d, &mut custom, screen, vec![egui::Event::Text("40".into())], f); f += 1;
        assert_eq!(d.rgb[0], 240);
        assert_eq!(d.edit.as_ref().map(|(i, s)| (*i, s.as_str())), Some((3, "240")));

        // Edit Green (index 4, x=462, y=270).
        let green_center = body_origin + Vec2::new(462.0 + 12.0, 270.0 + 10.0);
        click_at(&ctx, &mut d, &mut custom, screen, green_center, &mut f);
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, select_all_and_type("50"), f); f += 1;
        assert_eq!(d.rgb, [240, 50, 140]);

        // Edit Blue (index 5, x=462, y=297).
        let blue_center = body_origin + Vec2::new(462.0 + 12.0, 297.0 + 10.0);
        click_at(&ctx, &mut d, &mut custom, screen, blue_center, &mut f);
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, select_all_and_type("10"), f); f += 1;
        assert_eq!(d.rgb, [240, 50, 10]);

        // Edit Hue (index 0, x=363, y=243), Sat (index 1, y=270), Val (index 2, y=297).
        let hue_center = body_origin + Vec2::new(363.0 + 12.0, 243.0 + 10.0);
        click_at(&ctx, &mut d, &mut custom, screen, hue_center, &mut f);
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, select_all_and_type("120"), f); f += 1;
        assert_eq!(d.hsv.0, 120);

        let sat_center = body_origin + Vec2::new(363.0 + 12.0, 270.0 + 10.0);
        click_at(&ctx, &mut d, &mut custom, screen, sat_center, &mut f);
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, select_all_and_type("255"), f); f += 1;
        assert_eq!(d.hsv.1, 255);

        let val_center = body_origin + Vec2::new(363.0 + 12.0, 297.0 + 10.0);
        click_at(&ctx, &mut d, &mut custom, screen, val_center, &mut f);
        run_dialog_frame(&ctx, &mut d, &mut custom, screen, select_all_and_type("255"), f);
        assert_eq!(d.hsv, (120, 255, 255));
        assert_eq!(d.rgb, [0, 255, 0]);
    }

    #[test]
    fn keyboard_shrunk_viewport_clamps_modal_preserves_focus_and_scrolls_input_into_view() {
        // Check pure layout clamping on Android landscape keyboard-open viewports.
        for (w, h) in [(900.0, 260.0), (900.0, 160.0), (390.0, 240.0)] {
            let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            let layout = dialog_layout(screen);
            assert!(layout.needs_scroll, "expected scroll for {w}x{h}");
            assert!(layout.area_origin.x >= screen.min.x);
            assert!(layout.area_origin.y >= screen.min.y);
            assert!(
                layout.area_origin.x + layout.visible_size.x <= screen.max.x + 0.01,
                "dialog overflowed width on {w}x{h}: {layout:?}"
            );
            assert!(
                layout.area_origin.y + layout.visible_size.y <= screen.max.y + 0.01,
                "dialog overflowed height on {w}x{h}: {layout:?}"
            );
            assert!((layout.body_max_size.y - (layout.visible_size.y - TITLE_H).max(1.0)).abs() < 0.01);
        }

        // Simulate full landscape -> focus Hex -> Android soft keyboard shrinks
        // content_rect to 900x260 -> focus must survive and typing must still work.
        let ctx = test_ctx();
        let full_screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 500.0));
        let kb_screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 260.0));
        let mut d = ColorDialog::new("BackgroundColor3", Vec::new(), [255, 255, 255], 1);
        let mut custom = [None; 16];

        run_dialog_frame(&ctx, &mut d, &mut custom, full_screen, vec![], 2);
        run_dialog_frame(&ctx, &mut d, &mut custom, full_screen, vec![], 3);
        let body_origin = dialog_origin(&ctx);
        let hex_center = body_origin + Vec2::new(363.0 + 40.0, 329.0 + 10.0);

        // Tap Hex while full screen is visible.
        let mut f = 4;
        click_at(&ctx, &mut d, &mut custom, full_screen, hex_center, &mut f);
        let focused_before = ctx.memory(|m| m.focused());
        assert!(focused_before.is_some(), "Hex input must have focus before keyboard opens");
        assert!(matches!(d.edit, Some((6, _))));

        // Soft keyboard opens: screen shrinks vertically to 900x260.
        run_dialog_frame(&ctx, &mut d, &mut custom, kb_screen, vec![], f); f += 1;
        run_dialog_frame(&ctx, &mut d, &mut custom, kb_screen, vec![], f); f += 1;

        // Focus MUST remain on the exact same widget ID (no ScrollArea ID shift!).
        assert_eq!(
            ctx.memory(|m| m.focused()),
            focused_before,
            "Hex input lost focus when Android keyboard shrank viewport"
        );
        assert!(matches!(d.edit, Some((6, _))));

        // Typing into Hex while keyboard-shrunk viewport is active must update RGB.
        let out = run_dialog_frame(&ctx, &mut d, &mut custom, kb_screen, select_all_and_type("#123456"), f);
        assert!(matches!(out, DialogOut::Changed([0x12, 0x34, 0x56])));
        assert_eq!(d.rgb, [0x12, 0x34, 0x56]);

        // ScrollArea must have scrolled down so Hex (body y=329) is visible & unclipped
        // inside the 900x260 keyboard-shrunk viewport.
        let hex_resp = ctx
            .read_response(focused_before.unwrap())
            .expect("focused Hex TextEdit response should exist");
        assert!(
            hex_resp.rect.min.y >= kb_screen.min.y && hex_resp.rect.max.y <= kb_screen.max.y,
            "expected focused Hex input to be scrolled inside 900x260 viewport, got rect={:?}",
            hex_resp.rect
        );
        assert!(
            hex_resp.interact_rect.height() >= 18.0,
            "expected focused Hex input not to be clipped by ScrollArea, got interact_rect={:?}",
            hex_resp.interact_rect
        );
    }
}
