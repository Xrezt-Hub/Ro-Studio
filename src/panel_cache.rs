//! Keep the paint and hit-test data of inactive docked panels across viewport
//! redraws. A panel runs its normal widgets as soon as it needs input or has
//! something new to display.

use std::sync::Arc;

use egui::{Context, Event, Id, Rect, Style, Ui, UiSnapshot, Vec2};
use rbx_dom_weak::types::Ref;
use rostudio_core::doc::Mark;
use rostudio_engine::runtime::{RunMode, Side};

use crate::app::{Editor, Tab};

#[derive(Default)]
pub(crate) struct Panels {
    explorer: Option<Panel>,
    properties: Option<Panel>,
    output: Option<Panel>,
    /// Font-atlas fingerprint at the time any panel snapshot was replayed
    /// during the current pass. If a later widget (e.g. a Viewport TextLabel
    /// changing FontSize) grows or recreates the font atlas before the pass
    /// ends, `validate_panel_cache` invalidates all cached snapshots and
    /// discards the stale pass so pre-tessellated UVs are never rendered
    /// against a resized/replaced atlas.
    replayed_fonts: Option<Fonts>,
}

impl Panels {
    pub(crate) fn invalidate(&mut self) {
        self.explorer = None;
        self.properties = None;
        self.output = None;
        self.replayed_fonts = None;
    }

    fn note_replay(&mut self, fonts: Fonts) {
        self.replayed_fonts.get_or_insert(fonts);
    }

    fn validate_after_frame(&mut self, ctx: &Context) -> bool {
        let Some(replayed) = self.replayed_fonts.take() else {
            return false;
        };
        let now = Fonts::current(ctx);
        if !replayed.reusable(&now) {
            self.invalidate();
            ctx.request_discard("panel_cache invalidated by font atlas change");
            ctx.request_repaint();
            return true;
        }
        false
    }
}

struct Panel {
    state: State,
    geometry: Geometry,
    fonts: Fonts,
    style: Arc<Style>,
    content: Rect,
    paint: UiSnapshot,
    rows: usize,
}

#[derive(PartialEq)]
enum State {
    Explorer {
        doc: u64,
        tree: u64,
        selection: Vec<Ref>,
        expanded: u64,
        filter: String,
        play_view: Option<(RunMode, Side)>,
    },
    Properties {
        doc: u64,
        tree: u64,
        selection: Vec<Ref>,
        filter: String,
        viewport: Vec2,
        title: String,
        journal: u64,
    },
    Output {
        lines: usize,
        generation: u64,
        row_height: f32,
    },
}

#[derive(PartialEq)]
struct Geometry {
    id: Id,
    layer: egui::LayerId,
    area: Rect,
    clip: Rect,
    enabled: bool,
    focus: Option<Id>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Fonts {
    epoch: u64,
    scale: f32,
    size: [usize; 2],
    fill: f32,
    defs: (usize, usize),
}

impl Fonts {
    fn current(ctx: &Context) -> Self {
        let (epoch, size, fill, defs) = ctx.fonts(|f| {
            let d = f.definitions();
            (
                f.font_atlas_epoch(),
                f.font_image_size(),
                f.font_atlas_fill_ratio(),
                (d.font_data.len(), d.families.len()),
            )
        });
        Self {
            epoch,
            scale: ctx.pixels_per_point(),
            size,
            fill,
            defs,
        }
    }

    fn reusable(&self, now: &Self) -> bool {
        self.epoch == now.epoch
            && self.scale == now.scale
            && self.size == now.size
            && self.defs == now.defs
            && self.fill <= now.fill
    }
}

impl Editor {
    pub(crate) fn docked_panel(&mut self, ui: &mut Ui, tab: Tab, draw: fn(&mut Self, &mut Ui)) {
        let mut saved = std::mem::take(self.panel_slot(tab));
        let ctx = ui.ctx().clone();
        let area = ui.max_rect();
        let focus = ctx.memory(|m| m.focused()).filter(|&id| {
            ctx.read_response(id)
                .is_some_and(|response| area.contains(response.rect.center()))
        });
        let geometry = Geometry {
            id: ui.id(),
            layer: ui.layer_id(),
            area,
            clip: ui.clip_rect(),
            enabled: ui.is_enabled(),
            focus,
        };
        let editing_text =
            focus.is_some_and(|id| egui::text_edit::TextEditState::load(&ctx, id).is_some());
        if !editing_text && self.panel_inactive(&ctx, area, tab) {
            let fonts = Fonts::current(&ctx);
            if let Some(panel) = saved.as_mut() {
                if panel.geometry == geometry
                    && panel.fonts.reusable(&fonts)
                    && (Arc::ptr_eq(&panel.style, ui.style()) || panel.style == *ui.style())
                    && self.panel_unchanged(&mut panel.state)
                {
                    let _p = rostudio_core::bench::scope("panel_replay");
                    ctx.replay_ui_snapshot(&panel.paint);
                    self.panel_cache.note_replay(fonts);
                    ui.expand_to_include_rect(panel.content);
                    *self.panel_rows(tab) = panel.rows;
                    *self.panel_slot(tab) = saved;
                    return;
                }
            }
            let style = ui.style().clone();
            let start = ctx.begin_ui_snapshot(ui.layer_id());
            draw(self, ui);
            if let Some(paint) = ctx.end_ui_snapshot(start) {
                *self.panel_slot(tab) = Some(Panel {
                    state: self.panel_state(tab),
                    geometry,
                    fonts: Fonts::current(&ctx),
                    style,
                    content: ui.min_rect(),
                    paint,
                    rows: *self.panel_rows(tab),
                });
            }
        } else {
            draw(self, ui);
        }
    }

    fn panel_inactive(&self, ctx: &Context, area: Rect, tab: Tab) -> bool {
        // A pointer press, keyboard action, or active control can change
        // state even outside the panel. Scroll inertia and animations that
        // continue on their own prevent capture by requesting a repaint.
        !egui::Popup::is_any_open(ctx)
            && !crate::explorer::explorer_drag_active(ctx)
            && ctx.input(|i| {
                let area = area.expand(4.0);
                let latest_inside = i.pointer.latest_pos().is_some_and(|p| area.contains(p));
                let pointer_inside = if cfg!(target_os = "android") {
                    i.pointer.any_down() && latest_inside
                } else {
                    latest_inside
                };
                !pointer_inside
                    && !(i.smooth_scroll_delta != egui::Vec2::ZERO && latest_inside)
                    && !(i.pointer.any_down()
                        && i.pointer.press_origin().is_some_and(|p| area.contains(p)))
                    && i.events.iter().all(|event| match event {
                        Event::PointerMoved(_)
                        | Event::MouseMoved(_)
                        | Event::PointerGone
                        | Event::Screenshot { .. } => true,
                        Event::MouseWheel { .. } => !latest_inside,
                        Event::Touch { pos, .. } => !area.contains(*pos),
                        _ => false,
                    })
            })
            && match tab {
                Tab::Explorer => {
                    self.explorer.renaming.is_none() && self.explorer.scroll_to.is_none()
                }
                Tab::Properties => !self.properties_interacting(),
                Tab::Output => true,
                _ => false,
            }
    }

    fn panel_unchanged(&self, state: &mut State) -> bool {
        let doc = &self.game.doc;
        match state {
            State::Explorer {
                doc: id,
                tree,
                selection,
                expanded,
                filter,
                play_view,
            } => {
                *id == doc.id
                    && *tree == doc.tree_revision
                    && *selection == doc.selection
                    && *filter == self.explorer.filter
                    && *expanded == crate::explorer::expanded_key(&self.explorer)
                    && *play_view == self.play_view()
            }
            State::Properties {
                doc: id,
                tree,
                selection,
                viewport,
                title,
                filter,
                journal,
            } => {
                if *id != doc.id || *selection != doc.selection || *filter != self.props.filter {
                    return false;
                }
                let Some(&first) = selection.first() else {
                    return true;
                };
                if *tree != doc.tree_revision
                    || *viewport != self.game.viewport_rect.size()
                    || *title != doc.title
                {
                    return false;
                }
                let now = doc.journal_end();
                if *journal == now {
                    return true;
                }
                // Models can display the transform of a descendant or their
                // PrimaryPart. Other classes read values from the selection,
                // and resolve reference names using the tree revision above.
                if doc.class_of(first).is_some_and(|class| class == "Model")
                    || !doc.marks_since(*journal).is_some_and(|marks| {
                        !marks.iter().any(|mark| match *mark {
                            Mark::Prop(r, _) => selection.contains(&r),
                            Mark::Tree(_) => true,
                        })
                    })
                {
                    return false;
                }
                *journal = now;
                true
            }
            State::Output {
                lines,
                generation,
                row_height,
            } => {
                *lines == self.game.log.len()
                    && *generation == self.output_view.log_generation
                    && *row_height == crate::output_panel::line_h()
            }
        }
    }

    fn panel_state(&self, tab: Tab) -> State {
        let doc = &self.game.doc;
        match tab {
            Tab::Explorer => State::Explorer {
                doc: doc.id,
                tree: doc.tree_revision,
                selection: doc.selection.clone(),
                expanded: crate::explorer::expanded_key(&self.explorer),
                filter: self.explorer.filter.clone(),
                play_view: self.play_view(),
            },
            Tab::Properties => State::Properties {
                doc: doc.id,
                tree: doc.tree_revision,
                selection: doc.selection.clone(),
                filter: self.props.filter.clone(),
                viewport: self.game.viewport_rect.size(),
                title: doc.title.clone(),
                journal: doc.journal_end(),
            },
            Tab::Output => State::Output {
                lines: self.game.log.len(),
                generation: self.output_view.log_generation,
                row_height: crate::output_panel::line_h(),
            },
            _ => unreachable!("only Explorer, Properties and Output are retained"),
        }
    }

    fn play_view(&self) -> Option<(RunMode, Side)> {
        self.game
            .play
            .as_ref()
            .map(|play| (play.mode, play.showing))
    }

    fn panel_slot(&mut self, tab: Tab) -> &mut Option<Panel> {
        match tab {
            Tab::Explorer => &mut self.panel_cache.explorer,
            Tab::Properties => &mut self.panel_cache.properties,
            Tab::Output => &mut self.panel_cache.output,
            _ => unreachable!("only Explorer, Properties and Output are retained"),
        }
    }

    pub(crate) fn validate_panel_cache(&mut self, ctx: &Context) {
        self.panel_cache.validate_after_frame(ctx);
    }

    fn panel_rows(&mut self, tab: Tab) -> &mut usize {
        match tab {
            Tab::Explorer => &mut self.hud.explorer_rows,
            Tab::Properties => &mut self.hud.property_rows,
            Tab::Output => &mut self.hud.output_lines,
            _ => unreachable!("only Explorer, Properties and Output are retained"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_snapshot_preserves_hit_targets_until_the_first_click() {
        let ctx = Context::default();
        let target = Rect::from_min_size(egui::pos2(40.0, 40.0), egui::vec2(80.0, 24.0));
        let mut cache = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let start = ctx.begin_ui_snapshot(ui.layer_id());
            ui.put(target, egui::Button::new("Select"));
            cache = ctx.end_ui_snapshot(start);
        })
        .textures_delta
        .clear();
        let cache = cache.expect("inactive button should be captured");
        ctx.run_ui(egui::RawInput::default(), |_| {
            ctx.replay_ui_snapshot(&cache);
        })
        .textures_delta
        .clear();

        let pos = target.center();
        let events = [
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let mut clicked = false;
        ctx.run_ui(
            egui::RawInput {
                events: events.to_vec(),
                ..Default::default()
            },
            |ui| {
                clicked |= ui.put(target, egui::Button::new("Select")).clicked();
            },
        )
        .textures_delta
        .clear();
        assert!(clicked);
    }

    #[test]
    fn fonts_reusable_rejects_add_font_recreation_even_with_same_size_and_higher_fill() {
        let ctx = Context::default();
        let mut before = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("Explorer");
            before = Some(Fonts::current(&ctx));
        })
        .textures_delta
        .clear();
        let before = before.expect("fonts captured on frame 1");

        // Simulate changing Font / FontStyle on a TextLabel: add a new font
        // family to egui, which recreates the font atlas on the next frame with
        // the same initial dimensions.
        let existing_bytes = ctx.fonts(|f| {
            f.definitions()
                .font_data
                .values()
                .next()
                .expect("default font data")
                .font
                .to_vec()
        });
        ctx.add_font(egui::epaint::text::FontInsert::new(
            "rbx:TestFace",
            egui::FontData::from_owned(existing_bytes),
            vec![egui::epaint::text::InsertFontFamily {
                family: egui::FontFamily::Name("rbx:TestFace".into()),
                priority: egui::epaint::text::FontPriority::Highest,
            }],
        ));

        let mut after = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            // Draw more glyphs (including larger text) before checking
            // panel_cache so the recreated atlas reaches at least the previous
            // fill ratio with the exact same dimensions.
            ui.label("Explorer Properties Output Ribbon Viewport Baseplate");
            ui.label(
                egui::RichText::new("LEAVE QUEUE 0123456789 ABCDEFGHIJKLMNOPQRSTUVWXYZ")
                    .font(egui::FontId::new(48.0, egui::FontFamily::Name("rbx:TestFace".into()))),
            );
            after = Some(Fonts::current(&ctx));
        })
        .textures_delta
        .clear();
        let after = after.expect("fonts captured on frame 2");

        assert_eq!(before.size, after.size, "recreated atlas keeps initial dimensions");
        assert!(
            before.fill <= after.fill,
            "recreated atlas reached >= previous fill ({} <= {})",
            before.fill,
            after.fill
        );
        assert_ne!(before.epoch, after.epoch, "atlas epoch must advance on add_font");
        assert!(
            !before.reusable(&after),
            "cached panel snapshot must be invalidated after add_font atlas recreation"
        );
    }

    #[test]
    fn fonts_reusable_rejects_set_fonts_replacement() {
        let ctx = Context::default();
        let mut before = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("Properties");
            before = Some(Fonts::current(&ctx));
        })
        .textures_delta
        .clear();
        let before = before.unwrap();

        let mut defs = ctx.fonts(|f| f.definitions().clone());
        let first_key = defs.font_data.keys().next().unwrap().clone();
        let first_data = defs.font_data[&first_key].clone();
        defs.font_data.insert("custom_replacement".into(), first_data);
        ctx.set_fonts(defs);

        let mut after = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("Properties");
            after = Some(Fonts::current(&ctx));
        })
        .textures_delta
        .clear();
        let after = after.unwrap();

        assert_ne!(before.epoch, after.epoch);
        assert!(!before.reusable(&after));
    }

    #[test]
    fn fonts_reusable_rejects_atlas_height_growth_and_discards_stale_same_frame_replay() {
        let ctx = Context::default();
        // Use a 16384-wide atlas so initial_height = 512, allowing vertical
        // doubling when large FontSize glyphs are rasterized mid-frame.
        let raw = || egui::RawInput {
            max_texture_side: Some(16384),
            ..Default::default()
        };

        let mut snapshot = None;
        let mut before = None;
        ctx.run_ui(raw(), |ui| {
            let start = ctx.begin_ui_snapshot(ui.layer_id());
            ui.label("Explorer");
            snapshot = ctx.end_ui_snapshot(start);
            before = Some(Fonts::current(&ctx));
        })
        .textures_delta
        .clear();
        let snapshot = snapshot.expect("snapshot captured");
        let before = before.unwrap();
        assert_eq!(before.size, [16384, 512]);

        // Simulate Explorer replaying its cached snapshot BEFORE Viewport draws
        // a TextLabel whose large FontSize doubles the font atlas in the same
        // pass. `validate_after_frame` must invalidate the cache and request a
        // discard so the stale pre-tessellated UVs are never presented.
        let mut panels = Panels::default();
        let mut invalidated = false;
        let mut after = None;
        let mut pass_count = 0usize;
        ctx.run_ui(raw(), |ui| {
            pass_count += 1;
            if pass_count == 1 {
                let replay_fonts = Fonts::current(&ctx);
                assert!(before.reusable(&replay_fonts));
                ctx.replay_ui_snapshot(&snapshot);
                panels.note_replay(replay_fonts);

                // Rasterize large glyphs later in the same pass to double atlas height.
                ui.label(egui::RichText::new("LEAVE QUEUE").size(720.0));
                after = Some(Fonts::current(&ctx));
                invalidated = panels.validate_after_frame(&ctx);
            } else {
                // Second pass after request_discard: panel re-renders fresh.
                ui.label("Explorer");
                ui.label(egui::RichText::new("LEAVE QUEUE").size(720.0));
                assert!(!panels.validate_after_frame(&ctx));
            }
        })
        .textures_delta
        .clear();
        let after = after.unwrap();

        assert!(
            after.size[1] > before.size[1],
            "expected atlas height to grow ({:?} -> {:?})",
            before.size,
            after.size
        );
        assert!(!before.reusable(&after));
        assert!(invalidated, "same-frame atlas growth after replay must invalidate");
        assert!(
            pass_count >= 2,
            "egui should immediately re-run pass after request_discard (passes={pass_count})"
        );
    }
}
