//! Studio panels and popups: Avatar Settings (File > Avatar Settings,
//! Avatar tab > Settings), the Insert Object popup (an Explorer row's "+",
//! Window > Insert Object, Ctrl+I) and View > Screenshot.
//!
//! Insert Object lists classes the way Studio's does: grouped by Studio's
//! own ReflectionMetadata ClassCategory (read at run time from the Studio
//! install, like the other Studio files in CREDITS.md), searchable, with
//! each class's icon. The Explorer also orders siblings by its ExplorerOrder.

use std::collections::HashMap;
use std::sync::OnceLock;

use egui::{RichText, Sense, Vec2};
use rbx_dom_weak::types::{Enum, Ref, Variant};

use crate::app::Editor;
use crate::studio_ui::InsertPopup;

#[path = "studio_tools_panels.rs"]
pub mod studio_tools_panels;

#[path = "anim_editor.rs"]
pub mod anim_editor;

#[derive(Default, Clone)]
pub struct ClassMeta {
    pub category: String,
    pub explorer_order: Option<i32>,
    /// ServiceVisibility (Always 0, Off 1, WithChildren 2), when set.
    pub service_visibility: Option<i32>,
}

/// Cooldown-throttled cache that retries loading until a non-empty map is available,
/// preventing an empty initial read before assets unpack from latching permanently.
struct RetryableMapCache<K, V> {
    ready: OnceLock<HashMap<K, V>>,
    fallback_empty: OnceLock<HashMap<K, V>>,
    last_attempt: std::sync::Mutex<Option<std::time::Instant>>,
}

impl<K, V> RetryableMapCache<K, V> {
    const fn new() -> Self {
        Self {
            ready: OnceLock::new(),
            fallback_empty: OnceLock::new(),
            last_attempt: std::sync::Mutex::new(None),
        }
    }

    fn get_or_retry(&self, load: impl FnOnce() -> HashMap<K, V>) -> &HashMap<K, V> {
        if let Some(map) = self.ready.get() {
            return map;
        }
        let mut attempt = self.last_attempt.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = self.ready.get() {
            return map;
        }
        let retry_cooldown = std::time::Duration::from_secs(2);
        if attempt.is_some_and(|prev| prev.elapsed() < retry_cooldown) {
            return self.fallback_empty.get_or_init(HashMap::new);
        }
        *attempt = Some(std::time::Instant::now());
        let parsed = load();
        if !parsed.is_empty() {
            let _ = self.ready.set(parsed);
            if let Some(map) = self.ready.get() {
                return map;
            }
        }
        self.fallback_empty.get_or_init(HashMap::new)
    }
}

fn read_reflection_metadata_xml() -> Option<String> {
    let dir = rostudio_core::default_scripts::studio_dir()?;
    std::fs::read_to_string(dir.join("ReflectionMetadata.xml")).ok()
}

fn extract_xml_prop<'a>(props_block: &'a str, tag: &str, name: &str) -> Option<&'a str> {
    let open = format!("<{tag} name=\"{name}\">");
    let start = props_block.find(&open)? + open.len();
    let tail = &props_block[start..];
    let end = tail.find('<')?;
    Some(&tail[..end])
}

/// Loads class-level entries from `ReflectionMetadata.xml`, retrying periodically until available.
pub fn class_meta() -> &'static HashMap<String, ClassMeta> {
    static CACHE: RetryableMapCache<String, ClassMeta> = RetryableMapCache::new();
    CACHE.get_or_retry(|| {
        let mut table = HashMap::new();
        let Some(xml) = read_reflection_metadata_xml() else {
            return table;
        };
        for section in xml.split("<Item class=\"ReflectionMetadataClass\"").skip(1) {
            let props = section.split("</Properties>").next().unwrap_or("");
            let Some(class_name) = extract_xml_prop(props, "string", "Name") else {
                continue;
            };
            table.insert(
                class_name.to_owned(),
                ClassMeta {
                    category: extract_xml_prop(props, "string", "ClassCategory")
                        .unwrap_or_default()
                        .to_owned(),
                    explorer_order: extract_xml_prop(props, "string", "ExplorerOrder")
                        .and_then(|raw| raw.trim().parse().ok()),
                    service_visibility: extract_xml_prop(props, "token", "ServiceVisibility")
                        .and_then(|raw| raw.trim().parse().ok()),
                },
            );
        }
        table
    })
}

/// Studio's Explorer order for a class (lower first; classes without one last).
pub fn explorer_order(class: &str) -> i32 {
    class_meta()
        .get(class)
        .and_then(|m| m.explorer_order)
        .or_else(|| crate::service_visibility::builtin_service_meta(class).and_then(|m| m.explorer_order))
        .unwrap_or(i32::MAX)
}

/// Loads per-member `(PropertyOrder, Browsable)` entries from `ReflectionMetadata.xml`,
/// retrying periodically until assets are unpacked.
pub fn member_meta() -> &'static HashMap<(String, String), (Option<i32>, bool)> {
    static CACHE: RetryableMapCache<(String, String), (Option<i32>, bool)> = RetryableMapCache::new();
    CACHE.get_or_retry(|| {
        let mut table = HashMap::new();
        let Some(xml) = read_reflection_metadata_xml() else {
            return table;
        };
        for class_block in xml.split("<Item class=\"ReflectionMetadataClass\"").skip(1) {
            let class_props = class_block.split("</Properties>").next().unwrap_or("");
            let Some(class_name) = extract_xml_prop(class_props, "string", "Name") else {
                continue;
            };
            for member_block in class_block.split("<Item class=\"ReflectionMetadataMember\"").skip(1) {
                let member_props = member_block.split("</Properties>").next().unwrap_or("");
                let Some(member_name) = extract_xml_prop(member_props, "string", "Name") else {
                    continue;
                };
                let order = extract_xml_prop(member_props, "string", "PropertyOrder")
                    .and_then(|raw| raw.trim().parse().ok());
                let browsable = extract_xml_prop(member_props, "bool", "Browsable")
                    .or_else(|| extract_xml_prop(member_props, "string", "Browsable"))
                    .is_none_or(|raw| !raw.trim().eq_ignore_ascii_case("false"));
                table.insert((class_name.to_owned(), member_name.to_owned()), (order, browsable));
            }
        }
        table
    })
}

const PANEL_ANIM_SECS: f32 = 0.155;

#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

#[inline]
fn lerp_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let lerp = |u: u8, v: u8| -> u8 { (u as f32 + (v as f32 - u as f32) * t).round() as u8 };
    egui::Color32::from_rgba_unmultiplied(
        lerp(a.r(), b.r()),
        lerp(a.g(), b.g()),
        lerp(a.b(), b.b()),
        lerp(a.a(), b.a()),
    )
}

#[inline]
fn ascii_starts_with_ci(text: &str, prefix: &str) -> bool {
    text.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

#[inline]
fn ascii_contains_ci(text: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return true;
    }
    let pat = pattern.as_bytes();
    text.as_bytes()
        .windows(pat.len())
        .any(|slice| slice.eq_ignore_ascii_case(pat))
}

#[derive(Default)]
struct InsertClassCache {
    last_query: String,
    last_meta_count: usize,
    last_api_loaded: bool,
    populated: bool,
    /// Filtered and sorted `(class_name, category)` pairs for `last_query`.
    items: Vec<(&'static str, &'static str)>,
}

impl InsertClassCache {
    fn sync(
        &mut self,
        query: &str,
        meta: &'static HashMap<String, ClassMeta>,
        api: Option<&'static rostudio_core::api::Api>,
    ) {
        let meta_count = meta.len();
        let api_loaded = api.is_some();
        if self.populated
            && self.last_query == query
            && self.last_meta_count == meta_count
            && self.last_api_loaded == api_loaded
        {
            return;
        }
        self.last_query.clear();
        self.last_query.push_str(query);
        self.last_meta_count = meta_count;
        self.last_api_loaded = api_loaded;
        self.populated = true;
        self.items.clear();

        let category_for = |name: &str| -> &'static str {
            meta.get(name)
                .map(|m| m.category.as_str())
                .filter(|cat| !cat.is_empty())
                .unwrap_or("Other")
        };

        let mut dedup: std::collections::HashSet<&'static str> =
            std::collections::HashSet::with_capacity(256);
        let db_names = rostudio_core::doc::db().classes.keys().copied();
        let api_names = api
            .into_iter()
            .flat_map(|dump| dump.classes.keys().map(String::as_str));

        for name in db_names.chain(api_names) {
            if rostudio_core::doc::is_creatable(name)
                && ascii_contains_ci(name, query)
                && dedup.insert(name)
            {
                self.items.push((name, category_for(name)));
            }
        }

        if query.is_empty() {
            self.items
                .sort_unstable_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0)));
        } else {
            self.items.sort_unstable_by(|a, b| {
                let a_prefix = ascii_starts_with_ci(a.0, query);
                let b_prefix = ascii_starts_with_ci(b.0, query);
                b_prefix
                    .cmp(&a_prefix)
                    .then_with(|| a.0.len().cmp(&b.0.len()))
                    .then_with(|| a.0.cmp(b.0))
            });
        }
    }
}

fn suggested_classes_for_parent(parent_class: Option<&str>) -> &'static [&'static str] {
    match parent_class {
        Some("Lighting") => &[
            "Sky", "Atmosphere", "BloomEffect", "BlurEffect",
            "ColorCorrectionEffect", "DepthOfFieldEffect",
            "SunRaysEffect", "ColorGradingEffect", "Clouds",
        ],
        Some("Terrain") => &["Clouds"],
        Some("Attachment") => &[
            "PointLight", "SpotLight", "SurfaceLight", "ParticleEmitter",
            "BillboardGui", "Sound", "ProximityPrompt", "Beam", "Trail",
            "Fire", "Smoke", "Sparkles",
        ],
        Some(cls) if rostudio_core::doc::is_a(cls, "BasePart") => &[
            "PointLight", "SpotLight", "SurfaceLight", "ParticleEmitter",
            "Attachment", "Decal", "Texture", "SurfaceGui",
            "BillboardGui", "Sound", "ClickDetector", "ProximityPrompt",
        ],
        _ => &[],
    }
}

fn paint_insert_class_row(
    ui: &mut egui::Ui,
    pal: &crate::studio_ui::theme::ThemePalette,
    class_name: &str,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(230.0, 22.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, pal.hover);
    }
    let icon_rect = egui::Rect::from_min_size(rect.min + Vec2::new(2.0, 3.0), Vec2::splat(16.0));
    crate::icons::paint_class_icon(ui.painter(), icon_rect, class_name);
    ui.painter().text(
        egui::pos2(rect.min.x + 24.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        class_name,
        egui::FontId::proportional(13.0),
        pal.text,
    );
    resp.clicked()
}

/// StarterPlayer.GameSettingsAvatar (Enum.GameAvatarType): R6 0, R15 1, PlayerChoice 2.
const AVATAR_TYPES: [(&str, u32, &str); 3] = [
    ("R15", 1, "Characters use the R15 body (15 parts)."),
    ("R6", 0, "Characters use the classic R6 body (6 parts)."),
    ("Player Choice", 2, "Each player's own avatar decides (rostudio: your avatar when signed in, else R15)."),
];

impl Editor {
    fn starter_player(&self) -> Option<Ref> {
        let root = self.game.doc.dom.root_ref();
        self.game.doc.find_child(root, "StarterPlayer")
    }

    fn avatar_body_rules(&self) -> Option<Ref> {
        self.game.doc.find_avatar_body_rules()
    }

    /// Reads the place's configured avatar type from `StarterPlayer` or `AvatarBodyRules`, defaulting to R15 (`1`).
    pub fn avatar_type(&self) -> u32 {
        let from_sp = self
            .starter_player()
            .and_then(|sp| rostudio_render::scene::enum_u32(self.game.doc.prop(sp, "GameSettingsAvatar")));
        from_sp
            .or_else(|| {
                self.avatar_body_rules()
                    .and_then(|rules| rostudio_render::scene::enum_u32(self.game.doc.prop(rules, "AvatarType")))
            })
            .unwrap_or(1)
    }

    /// Updates both `StarterPlayer.GameSettingsAvatar` and `AvatarSettings/DefaultAvatarRules/AvatarBodyRules.AvatarType`
    /// in a single undoable edit, skipping no-op updates.
    pub fn set_avatar_type(&mut self, v: u32) {
        if v > 2 {
            return;
        }
        let root = self.game.doc.dom.root_ref();
        let starter_player = self.starter_player();
        let sp_synced = starter_player.is_none_or(|sp| {
            rostudio_render::scene::enum_u32(self.game.doc.prop(sp, "GameSettingsAvatar")) == Some(v)
        });

        let existing_settings = self.game.doc.find_child(root, "AvatarSettings");
        let has_orphan_rules = existing_settings
            .and_then(|s| self.game.doc.find_child(s, "AvatarBodyRules"))
            .is_some();
        let existing_body_rules = existing_settings
            .and_then(|s| self.game.doc.find_child(s, "AvatarRules"))
            .and_then(|r| self.game.doc.find_child(r, "AvatarBodyRules"));
        let rules_synced = !has_orphan_rules
            && existing_body_rules.is_some_and(|body| {
                rostudio_render::scene::enum_u32(self.game.doc.prop(body, "AvatarType")) == Some(v)
            });

        if sp_synced && rules_synced {
            return;
        }

        let settings_ref = existing_settings.unwrap_or_else(|| {
            self.game.doc.insert(
                root,
                rbx_dom_weak::InstanceBuilder::new("AvatarSettings").with_name("AvatarSettings"),
            )
        });
        // Clean up any legacy direct `AvatarSettings/AvatarBodyRules` child before writing the nested hierarchy.
        while let Some(orphan) = self.game.doc.find_child(settings_ref, "AvatarBodyRules") {
            if self.game.doc.remove(&[orphan]) == 0 {
                break;
            }
        }
        let rules_ref = self
            .game
            .doc
            .find_child(settings_ref, "AvatarRules")
            .unwrap_or_else(|| {
                self.game.doc.insert(
                    settings_ref,
                    rbx_dom_weak::InstanceBuilder::new("AvatarRules").with_name("DefaultAvatarRules"),
                )
            });
        let body_ref = self
            .game
            .doc
            .find_child(rules_ref, "AvatarBodyRules")
            .unwrap_or_else(|| {
                self.game.doc.insert(
                    rules_ref,
                    rbx_dom_weak::InstanceBuilder::new("AvatarBodyRules").with_name("AvatarBodyRules"),
                )
            });

        let enum_val = Variant::Enum(Enum::from_u32(v));
        let mut changes = Vec::with_capacity(2);
        if let Some(sp) = starter_player {
            changes.push((sp, rbx_dom_weak::ustr("GameSettingsAvatar"), enum_val.clone()));
        }
        changes.push((body_ref, rbx_dom_weak::ustr("AvatarType"), enum_val));
        self.game.doc.set_props("Avatar Type", changes, None);
    }

    /// The Avatar Settings panel (Studio: File > Avatar Settings).
    pub fn avatar_settings_ui(&mut self, ui: &mut egui::Ui) {
        let pal = crate::studio_ui::theme::current();
        ui.spacing_mut().interact_size.y = ui.spacing().interact_size.y.max(26.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.label(RichText::new("Avatar Settings").strong().size(14.5).color(pal.text));
                ui.label(
                    RichText::new(
                        "Saved with the place (StarterPlayer.GameSettingsAvatar), so Play uses it here and in Roblox.",
                    )
                    .color(pal.text_muted)
                    .small(),
                );
                ui.add_space(10.0);

                // Section card: Avatar Type
                let cur = self.avatar_type();
                egui::Frame::new()
                    .fill(pal.card)
                    .stroke(egui::Stroke::new(1.0, pal.border))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("Avatar Type").strong().color(pal.text));
                        ui.add_space(6.0);
                        ui.add_enabled_ui(self.game.play.is_none(), |ui| {
                            for (idx, (label, v, tip)) in AVATAR_TYPES.iter().enumerate() {
                                if idx > 0 {
                                    ui.add_space(6.0);
                                }
                                let selected = cur == *v;
                                let sel_t = ease_out_cubic(ui.ctx().animate_bool_with_time(
                                    ui.id().with(("avatar_sel", *v)),
                                    selected,
                                    0.15,
                                ));
                                let row_fill = lerp_color(pal.panel_alt, pal.selection, sel_t);
                                let row_stroke = lerp_color(pal.border, pal.accent, sel_t);
                                egui::Frame::new()
                                    .fill(row_fill)
                                    .stroke(egui::Stroke::new(1.0, row_stroke))
                                    .corner_radius(6.0)
                                    .inner_margin(egui::Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        let r = ui
                                            .radio(selected, RichText::new(*label).strong().color(if selected { pal.selection_text } else { pal.text }))
                                            .on_hover_text(*tip);
                                        self.ui_rects.insert(avatar_type_key(*v), r.rect);
                                        if r.clicked() {
                                            self.set_avatar_type(*v);
                                        }
                                        ui.label(RichText::new(*tip).color(pal.text_muted).small());
                                    });
                            }
                        });
                        if self.game.play.is_some() {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Stop Play mode to change Avatar Type.")
                                    .color(pal.warning)
                                    .small(),
                            );
                        }
                    });

                ui.add_space(10.0);

                // Section card: Active Play Rig
                let (rig, source) = self.game.rig_choice();
                let name = if rig == rostudio_engine::rig::RigType::R15 { "R15" } else { "R6" };
                egui::Frame::new()
                    .fill(pal.card)
                    .stroke(egui::Stroke::new(1.0, pal.border))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Next Play Rig:").strong().color(pal.text));
                            egui::Frame::new()
                                .fill(pal.accent)
                                .corner_radius(4.0)
                                .inner_margin(egui::Margin::symmetric(8, 2))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(name).strong().color(pal.text_on_accent).small());
                                });
                            ui.label(
                                RichText::new(format!("(from the {})", source.label()))
                                    .color(pal.text_muted)
                                    .small(),
                            );
                        });
                    });
                ui.add_space(6.0);
            });
    }

    /// Opens Insert Object for `parent` at `at` (Studio's popup).
    pub fn open_insert_popup(&mut self, parent: Ref, at: egui::Pos2) {
        self.ui.insert_popup = Some(InsertPopup {
            parent,
            at,
            query: String::new(),
            opened_frame: self.game.frame_no,
        });
    }

    /// The Insert Object popup: a search field, then the classes that can
    /// be made, by Studio's category; Enter or a click inserts into the parent.
    pub fn insert_popup_ui(&mut self, ctx: &egui::Context) {
        self.studio_tools_windows_ui(ctx);
        self.anim_and_avatar_windows_ui(ctx);
        let anim_id = egui::Id::new("insert_object_popup_appear");
        let Some(mut pop) = self.ui.insert_popup.take() else {
            // Reset to 0.0 with duration 0.0 (zero idle repaints).
            let _ = ctx.animate_bool_with_time(anim_id, false, 0.0);
            return;
        };
        let appear_ease = ease_out_cubic(ctx.animate_bool_with_time(anim_id, true, PANEL_ANIM_SECS));
        let mut chosen: Option<String> = None;
        let mut close = false;
        let screen = ctx.content_rect().shrink(8.0);
        let popup_w = 240.0_f32.min(screen.width().max(180.0));
        let max_list_h = (screen.height() - 48.0).clamp(120.0, 400.0);
        let clamped_pos = egui::pos2(
            pop.at.x.clamp(screen.min.x, (screen.max.x - popup_w - 16.0).max(screen.min.x)),
            pop.at.y.clamp(screen.min.y, (screen.max.y - (max_list_h + 44.0).min(screen.height())).max(screen.min.y)),
        );
        let anim_pos = egui::pos2(clamped_pos.x, clamped_pos.y - (1.0 - appear_ease) * 6.0);
        let full_screen = ctx.content_rect();
        let backdrop = egui::Area::new(egui::Id::new("insert_object_popup_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(full_screen.min)
            .show(ctx, |ui| {
                ui.allocate_exact_size(full_screen.size(), Sense::click_and_drag()).1
            });
        let backdrop_layer = backdrop.response.layer_id;
        let area = egui::Area::new(egui::Id::new("insert_object_popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(anim_pos)
            .show(ctx, |ui| {
                let popup_layer = ui.layer_id();
                ui.ctx().memory_mut(|m| m.areas_mut().set_sublayer(backdrop_layer, popup_layer));
                if appear_ease < 0.999 {
                    ui.multiply_opacity(0.25 + 0.75 * appear_ease);
                }
                let pal = crate::studio_ui::theme::current();
                egui::Frame::popup(ui.style())
                    .fill(pal.popup_bg)
                    .stroke(egui::Stroke::new(1.0, pal.border))
                    .corner_radius(8.0)
                    .show(ui, |ui| {
                    ui.set_width(popup_w);
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut pop.query)
                            .hint_text("Search object")
                            .desired_width((popup_w - 10.0).max(120.0)),
                    );
                    self.ui_rects.insert("insert.search", r.rect);
                    #[cfg(not(target_os = "android"))]
                    if pop.opened_frame + 1 >= self.game.frame_no {
                        r.request_focus();
                    }
                    let meta = class_meta();
                    let api = rostudio_core::api::get();
                    let empty_query = pop.query.is_empty();
                    let suggested = if empty_query {
                        suggested_classes_for_parent(self.game.doc.class_of(pop.parent).as_deref())
                    } else {
                        &[]
                    };
                    thread_local! {
                        static CLASS_CACHE: std::cell::RefCell<InsertClassCache> =
                            std::cell::RefCell::new(InsertClassCache::default());
                    }
                    CLASS_CACHE.with(|cell| {
                        let mut cache = cell.borrow_mut();
                        cache.sync(&pop.query, meta, api);

                        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            chosen = suggested
                                .first()
                                .copied()
                                .or_else(|| cache.items.first().map(|(cls, _)| *cls))
                                .map(str::to_owned);
                        }

                        egui::ScrollArea::vertical().max_height(max_list_h).show(ui, |ui| {
                            if !suggested.is_empty() {
                                ui.label(RichText::new("Suggested").color(pal.text_muted));
                                for &cls in suggested {
                                    if paint_insert_class_row(ui, &pal, cls) {
                                        chosen = Some(cls.to_owned());
                                    }
                                }
                                ui.add_space(4.0);
                            }

                            let mut active_cat = "";
                            for &(cls, cat) in cache.items.iter().take(400) {
                                if !suggested.is_empty() && suggested.contains(&cls) {
                                    continue;
                                }
                                if empty_query && cat != active_cat {
                                    ui.label(RichText::new(cat).color(pal.text_muted));
                                    active_cat = cat;
                                }
                                if paint_insert_class_row(ui, &pal, cls) {
                                    chosen = Some(cls.to_owned());
                                }
                            }
                        });
                    });
                });
            });
        let can_dismiss = pop.opened_frame + 1 < self.game.frame_no;
        let outside = can_dismiss
            && (backdrop.inner.clicked()
                || backdrop.inner.drag_started()
                || (ctx.input(|i| i.pointer.any_pressed())
                    && !ctx.pointer_interact_pos().is_some_and(|p| area.response.rect.contains(p))));
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || outside {
            close = true;
        }
        if let Some(c) = chosen {
            self.insert_class(&c, pop.parent);
        } else if !close {
            self.ui.insert_popup = Some(pop);
        }
    }

    /// View > Screenshot: the window as a PNG in ~/Pictures.
    pub fn user_screenshot_tick(&mut self, ctx: &egui::Context) {
        if self.pending_user_shot.is_none() {
            return;
        }
        let shot = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let (Some(image), Some(path)) = (shot, self.pending_user_shot.clone()) {
            self.pending_user_shot = None;
            match crate::app::save_png(&image, &path) {
                Ok(()) => self.info(format!("Screenshot saved to {}", path.display())),
                Err(e) => self.warn(format!("Screenshot failed: {e}")),
            }
        }
    }
}

pub fn avatar_type_key(v: u32) -> &'static str {
    match v {
        0 => "avatar.R6",
        1 => "avatar.R15",
        _ => "avatar.PlayerChoice",
    }
}

#[cfg(test)]
mod tests {
    /// Studio's metadata, when the install is there: services order like
    /// its Explorer (Workspace, Players, Lighting… before the rest).
    #[test]
    fn explorer_order_from_studio() {
        if super::class_meta().is_empty() {
            return;
        }
        let o = super::explorer_order;
        assert!(o("Workspace") < o("Players") && o("Players") < o("Lighting"));
        assert!(o("Camera") < o("Part"));
        assert_eq!(super::class_meta()["ClickDetector"].category, "3D Interfaces");
    }
}
