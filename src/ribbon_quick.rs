//! Studio's Home / Model ribbon quick pickers: the Material drop-down (a
//! grid of material tiles) and the Color drop-down (the BrickColor
//! honeycomb from crate::color_editors). Both apply to the selected parts.

use egui::{Color32, FontId, Rect, Sense, Stroke, Vec2};
use rbx_dom_weak::types::{Color3uint8, Enum, Variant};
use rbx_dom_weak::ustr;

use crate::app::Editor;
use crate::studio_ribbon::ribbon_button;
use crate::studio_ui::theme;

const TILE: f32 = 56.0;
const LABEL_H: f32 = 16.0;
const COLS: usize = 5;

/// Part materials, in Studio's enum order (no terrain-only ones, no Air /
/// Water).
fn part_materials() -> Vec<(String, u32)> {
    let mut v: Vec<(String, u32)> = rostudio_core::doc::db()
        .enums
        .get("Material")
        .map(|e| e.items.iter().map(|(k, v)| (k.to_string(), *v)).collect())
        .unwrap_or_default();
    v.retain(|(k, n)| rostudio_render::matpack::entry(*n, false).is_some() && !matches!(k.as_str(), "Air" | "Water"));
    v.sort_by_key(|(_, n)| *n);
    v
}

/// A material's tile image: its pack's colour map scaled down (cached in
/// egui's memory), or None while the pack loads / when it has none.
fn thumb(ctx: &egui::Context, material: u32, use2022: bool) -> Option<egui::TextureHandle> {
    let key = egui::Id::new(("mat_thumb", material, use2022, rostudio_render::matpack::generation()));
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(key)) {
        return Some(t);
    }
    let e = rostudio_render::matpack::entry(material, use2022)?;
    // (the preview only: the full maps are not kept for a tile image)
    let rostudio_render::matpack::Lookup::Ready(m) = rostudio_render::matpack::pack_preview(e.pack, e.color) else {
        return None;
    };
    let src = rostudio_render::matpack::PREVIEW_SIZE as usize;
    if m.preview.len() < src * src * 4 {
        return None;
    }
    // Box-filter the preview level down to 64×64, tinted by nothing (the
    // map's own colours, as Studio's tiles show them).
    const N: usize = 64;
    let step = src / N;
    let mut px = Vec::with_capacity(N * N * 4);
    for y in 0..N {
        for x in 0..N {
            let mut acc = [0u32; 3];
            let mut cnt = 0u32;
            for sy in 0..step {
                for sx in 0..step {
                    let i = ((y * step + sy) * src + x * step + sx) * 4;
                    acc[0] += m.preview[i] as u32;
                    acc[1] += m.preview[i + 1] as u32;
                    acc[2] += m.preview[i + 2] as u32;
                    cnt += 1;
                }
            }
            px.extend_from_slice(&[(acc[0] / cnt) as u8, (acc[1] / cnt) as u8, (acc[2] / cnt) as u8, 255]);
        }
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([N, N], &px);
    let t = ctx.load_texture(format!("mat_thumb_{material}_{use2022}"), img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(key, t.clone()));
    Some(t)
}

/// Lists all `MaterialVariant` descendants under `MaterialService` as
/// `(name, base_material_u32)` pairs, deduplicated and sorted by name.
pub(crate) fn list_material_variants(doc: &rostudio_core::doc::Document) -> Vec<(String, u32)> {
    let Some(ms) = doc.find_child(doc.dom.root_ref(), "MaterialService") else {
        return Vec::new();
    };
    let mut out: Vec<(String, u32)> = Vec::new();
    for inst in doc.dom.descendants_of(ms) {
        if inst.class != "MaterialVariant" || inst.name.is_empty() {
            continue;
        }
        let base = match doc.prop(inst.referent(), "BaseMaterial") {
            Some(Variant::Enum(e)) => e.to_u32(),
            Some(Variant::Int32(n)) => n as u32,
            _ => 256,
        };
        let entry = (inst.name.clone(), base);
        if !out.contains(&entry) {
            out.push(entry);
        }
    }
    out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()).then_with(|| a.cmp(b)));
    out
}

impl Editor {
    /// The selection's material, when every selected part shares one.
    fn selection_material(&self) -> Option<u32> {
        self.selected_parts_material()
    }

    /// The selection's `MaterialVariant`, when every selected part shares one.
    fn selection_material_variant(&self) -> Option<String> {
        let parts = self.selected_parts();
        let first = *parts.first()?;
        let read = |r| match self.game.doc.prop(r, "MaterialVariant") {
            Some(Variant::String(s)) => s,
            _ => String::new(),
        };
        let want = read(first);
        parts.iter().all(|&r| read(r) == want).then_some(want)
    }

    /// Ribbon "Material": Roblox's built-in MaterialPicker plugin when chosen,
    /// otherwise rostudio's native drop-down grid of part materials and MaterialVariants.
    pub fn material_quick_button(&mut self, ui: &mut egui::Ui, act: &mut Option<String>) {
        if self.builtin_tools.use_roblox(rostudio_core::rostudio_settings::BuiltinTool::MaterialPicker) {
            let active = self.action_state("material").1 == Some(true);
            let r = self.rb(ui, "texture", "Material", "material", active, act);
            self.ui_rects.insert("home.material", r);
            return;
        }
        let (enabled, _) = self.action_state("material");
        let resp = ribbon_button(ui, "texture", "Material", false, enabled);
        self.ui_rects.insert("home.material", resp.rect);
        if !enabled {
            resp.on_hover_text("Material: select parts first");
            return;
        }
        let ctx = ui.ctx().clone();
        let use2022 = rostudio_render::scene::use_2022_materials(&self.game.doc);
        let pal = theme::current();
        let cur = self.selection_material();
        let cur_variant = self.selection_material_variant();
        let mats = part_materials();
        let variants = list_material_variants(&self.game.doc);
        let mut picked: Option<(u32, String)> = None;
        let mut create_variant = false;
        egui::Popup::menu(&resp)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                let mut loading = false;
                if !variants.is_empty() {
                    ui.label(egui::RichText::new("Material Variants").size(11.0).strong().color(pal.text_muted));
                    for (vname, base_mat) in &variants {
                        let base_label = rostudio_core::doc::enum_item_name("Material", *base_mat).unwrap_or_else(|| "Plastic".to_string());
                        let is_active = cur == Some(*base_mat) && cur_variant.as_deref() == Some(vname.as_str());
                        let (r, t) = ui.allocate_exact_size(Vec2::new((TILE + 4.0) * COLS as f32 - 4.0, 22.0), Sense::click());
                        let p = ui.painter();
                        if is_active {
                            p.rect_filled(r, 4.0, pal.selection);
                        } else if t.hovered() {
                            p.rect_filled(r, 4.0, pal.hover);
                        }
                        p.text(
                            egui::pos2(r.min.x + 8.0, r.center().y),
                            egui::Align2::LEFT_CENTER,
                            vname,
                            FontId::proportional(11.5),
                            pal.text,
                        );
                        p.text(
                            egui::pos2(r.max.x - 8.0, r.center().y),
                            egui::Align2::RIGHT_CENTER,
                            base_label,
                            FontId::proportional(10.5),
                            pal.text_muted,
                        );
                        if t.clicked() {
                            picked = Some((*base_mat, vname.clone()));
                        }
                    }
                    ui.separator();
                }
                egui::Grid::new("mat_quick_grid").spacing(Vec2::new(4.0, 4.0)).show(ui, |ui| {
                    for (i, (name, n)) in mats.iter().enumerate() {
                        let (r, t) = ui.allocate_exact_size(Vec2::new(TILE, TILE + LABEL_H), Sense::click());
                        let img_r = Rect::from_min_size(r.min, Vec2::splat(TILE));
                        let p = ui.painter();
                        if t.hovered() {
                            p.rect_filled(r.expand(2.0), 6.0, pal.hover);
                        }
                        match thumb(&ctx, *n, use2022) {
                            Some(tex) => {
                                p.image(tex.id(), img_r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                            }
                            None => {
                                if rostudio_render::matpack::entry(*n, use2022).is_some_and(|e| e.pack != 0) && rostudio_render::matpack::enabled() {
                                    loading = true;
                                }
                                let c = rostudio_render::matpack::entry(*n, use2022).map(|e| rostudio_render::matpack::rgb(e.color)).unwrap_or([200; 3]);
                                // Flat materials: the default part grey times the table colour.
                                let f = |c: u8| ((c as f32 / 255.0) * 163.0) as u8;
                                p.rect_filled(img_r, 0.0, Color32::from_rgb(f(c[0]), f(c[1]), f(c[2])));
                            }
                        }
                        if cur == Some(*n) && cur_variant.as_deref().unwrap_or("").is_empty() {
                            p.rect_stroke(img_r, 6.0, Stroke::new(2.0, pal.accent), egui::StrokeKind::Inside);
                        }
                        let label = ui.painter().layout(name.clone(), FontId::proportional(10.5), pal.text, TILE + 6.0);
                        let lp = egui::pos2(r.center().x - label.size().x / 2.0, img_r.max.y + 2.0);
                        ui.painter().with_clip_rect(r.expand2(Vec2::new(2.0, 0.0))).galley(lp, label, pal.text);
                        if t.clicked() {
                            picked = Some((*n, String::new()));
                        }
                        if i % COLS == COLS - 1 {
                            ui.end_row();
                        }
                    }
                });
                ui.separator();
                if ui.button("+ New MaterialVariant").clicked() {
                    create_variant = true;
                }
                if loading {
                    // Packs download in the background; redraw until they land.
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                }
            });
        if create_variant {
            let base = cur.unwrap_or(256);
            let mv = crate::properties::create_material_variant_doc(&mut self.game.doc, base);
            self.select(vec![mv]);
            self.ui.panel_requests.push((crate::app::Tab::Properties, Some(true)));
            let mat_label = rostudio_core::doc::enum_item_name("Material", base).unwrap_or_else(|| "Plastic".to_string());
            self.info(&format!("Created MaterialVariant for {mat_label} in MaterialService"));
        } else if let Some((n, variant_name)) = picked {
            let label = if variant_name.is_empty() { "Set Material" } else { "Set MaterialVariant" };
            let edits = self
                .selected_parts()
                .into_iter()
                .flat_map(|r| {
                    [
                        (r, ustr("Material"), Variant::Enum(Enum::from_u32(n))),
                        (r, ustr("MaterialVariant"), Variant::String(variant_name.clone())),
                    ]
                })
                .collect();
            self.game.doc.set_props(label, edits, None);
        }
    }

    /// Ribbon "Color": Studio's BrickColor honeycomb under the button.
    pub fn color_quick_button(&mut self, ui: &mut egui::Ui) {
        let (enabled, _) = self.action_state("color");
        let resp = ribbon_button(ui, "palette", "Color", self.props.ribbon_brick.is_some(), enabled);
        self.ui_rects.insert("home.color", resp.rect);
        if !enabled {
            resp.on_hover_text("Color: select parts first");
            return;
        }
        if resp.clicked() && self.props.ribbon_brick.is_none() {
            self.props.ribbon_brick = Some(crate::color_editors::BrickPopup {
                prop: "BrickColor".into(),
                origin: resp.rect.left_bottom() + Vec2::new(0.0, 2.0),
                opened_frame: self.game.frame_no,
                hovered: None,
            });
        }
    }

    /// Draws the ribbon's BrickColor popup when open; applies the pick.
    pub fn ribbon_color_popup(&mut self, ctx: &egui::Context) {
        use crate::color_editors::{brick_popup_ui, BrickPick};
        let Some(mut pop) = self.props.ribbon_brick.take() else {
            return;
        };
        let parts = self.selected_parts();
        if parts.is_empty() {
            return;
        }
        let current = match self.game.doc.prop(parts[0], "Color") {
            Some(Variant::Color3uint8(c)) => Some(crate::properties::nearest_brick([c.r, c.g, c.b])),
            _ => None,
        };
        match brick_popup_ui(ctx, &mut pop, current, self.game.frame_no) {
            BrickPick::None => self.props.ribbon_brick = Some(pop),
            BrickPick::Close => {}
            BrickPick::Picked(b) => {
                apply_ribbon_color_doc(&mut self.game.doc, &parts, b);
            }
            BrickPick::MoreColors => {
                let rgb = current.map(rostudio_render::scene::brick_rgb).unwrap_or([163, 162, 165]);
                self.open_color_dialog("Color", rgb);
            }
        }
    }
}

/// Applies a ribbon BrickColor pick to `parts`, syncing `Color` (`Color3uint8`),
/// `BrickColor`, and enabling `UsePartColor = true` on `PartOperation`s
/// (`UnionOperation` / `IntersectOperation` / `NegateOperation`) so painting a
/// union immediately overrides its per-child CSG vertex colors in one undoable step.
pub(crate) fn apply_ribbon_color_doc(
    doc: &mut rostudio_core::doc::Document,
    parts: &[rbx_dom_weak::types::Ref],
    b: rbx_dom_weak::types::BrickColor,
) {
    let rgb = rostudio_render::scene::brick_rgb(b);
    let col = Variant::Color3uint8(Color3uint8::new(rgb[0], rgb[1], rgb[2]));
    let mut edits = Vec::with_capacity(parts.len() * 3);
    for &r in parts {
        edits.push((r, ustr("Color"), col.clone()));
        edits.push((r, ustr("BrickColor"), Variant::BrickColor(b)));
        if doc
            .class_of(r)
            .is_some_and(|c| rostudio_core::doc::is_a(c.as_str(), "PartOperation"))
            && !matches!(doc.prop(r, "UsePartColor"), Some(Variant::Bool(true)))
        {
            edits.push((r, ustr("UsePartColor"), Variant::Bool(true)));
        }
    }
    if !edits.is_empty() {
        doc.set_props("Set Color", edits, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom_weak::InstanceBuilder;
    use rbx_dom_weak::types::{BrickColor, SharedString, Variant};
    use rostudio_core::doc::Document;

    #[test]
    fn list_material_variants_discovers_nested_and_sorts() {
        let mut doc = rostudio_core::doc::Document::new_place();
        let root = doc.dom.root_ref();
        let ms = doc.find_child(root, "MaterialService").unwrap_or_else(|| {
            doc.insert(root, InstanceBuilder::new("MaterialService").with_name("MaterialService"))
        });
        doc.insert(
            ms,
            InstanceBuilder::new("MaterialVariant")
                .with_name("ZebraPlastic")
                .with_property("BaseMaterial", Variant::Enum(Enum::from_u32(256))),
        );
        let folder = doc.insert(ms, InstanceBuilder::new("Folder").with_name("Pack"));
        doc.insert(
            folder,
            InstanceBuilder::new("MaterialVariant")
                .with_name("AlphaBrick")
                .with_property("BaseMaterial", Variant::Enum(Enum::from_u32(848))),
        );
        let list = list_material_variants(&doc);
        assert_eq!(
            list,
            vec![("AlphaBrick".to_string(), 848), ("ZebraPlastic".to_string(), 256)]
        );
    }

    #[test]
    fn ribbon_color_enables_use_part_color_on_union_and_reverts_on_undo() {
        let mut doc = Document::empty();
        let root = doc.dom.root_ref();
        let ws = doc.insert(root, InstanceBuilder::new("Workspace"));
        let tri = ([glam::Vec3::ZERO, glam::Vec3::X, glam::Vec3::Y], [1.0, 0.0, 0.0]);
        let blob = rostudio_engine::runtime::domains::geometry::csg::csgmdl(&[tri]).expect("csgmdl");
        let u = doc.insert(
            ws,
            InstanceBuilder::new("UnionOperation")
                .with_name("Union")
                .with_property("UsePartColor", Variant::Bool(false))
                .with_property("MeshData2", Variant::SharedString(SharedString::new(blob))),
        );
        let before_mesh = rostudio_core::mesh::union_mesh(&doc, u).expect("union_mesh before");
        assert!(!before_mesh.id.ends_with("#partcolor"));

        apply_ribbon_color_doc(&mut doc, &[u], BrickColor::BrightGreen);

        assert_eq!(doc.prop(u, "UsePartColor"), Some(Variant::Bool(true)));
        assert_eq!(doc.prop(u, "BrickColor"), Some(Variant::BrickColor(BrickColor::BrightGreen)));
        let green = rostudio_render::scene::brick_rgb(BrickColor::BrightGreen);
        assert_eq!(doc.prop(u, "Color"), Some(Variant::Color3uint8(Color3uint8::new(green[0], green[1], green[2]))));
        let after_mesh = rostudio_core::mesh::union_mesh(&doc, u).expect("union_mesh after");
        assert!(after_mesh.id.ends_with("#partcolor"), "expected #partcolor mesh id, got {}", after_mesh.id);

        assert!(doc.undo().is_some());
        assert_eq!(doc.prop(u, "UsePartColor"), Some(Variant::Bool(false)));
        let undone_mesh = rostudio_core::mesh::union_mesh(&doc, u).expect("union_mesh undone");
        assert!(!undone_mesh.id.ends_with("#partcolor"));
    }
}
