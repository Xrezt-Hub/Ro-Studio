//! Installs Studio's plugin API, settings, gap telemetry and Output limit.
//! Call [`install`] before constructing a Game or creating an engine runtime
//! for Studio. Engine-only hosts use the built-in domain tables.

use std::sync::Once;

/// Installs every studio hook in the engine (idempotent).
pub fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // The plugin API domain (src/plugin_host/api.rs).
        crate::plugin_host::api::install_domain();
        crate::studio_settings::install_hooks();
        rostudio_core::telemetry::install_engine_tables(
            crate::engine_tables::ENGINE_READS,
            crate::engine_tables::ENGINE_FIRES,
        );
        crate::game::install_output_limit(|| crate::studio_settings::studio("Maximum Output Lines", 5000.0));
    });
}

/// Creates an engine runtime with Studio's services installed.
pub fn new_runtime() -> Result<Runtime, String> {
    install();
    Runtime::new()
}

use std::collections::{HashMap, HashSet};

use rbx_dom_weak::types::Ref;
use rostudio_core::{doc::Document, log::LogLine};
use rostudio_engine::{gui::GuiBox, runtime::{RunMode, Runtime, Side}};

use crate::{
    app::{Editor, Harness},
    explorer::ExplorerState,
    game::GameHost,
    plugin_host::{PlaytestCompletion, PluginHost},
    viewport::GizmoDrag,
};

/// Borrows the Studio state a Game transition can affect.
struct StudioGameHost<'a> {
    plugins: &'a mut PluginHost,
    explorer: &'a mut ExplorerState,
    drag: &'a mut Option<GizmoDrag>,
    harness: &'a mut Harness,
}

impl GameHost for StudioGameHost<'_> {
    fn play_worker_host(&self) -> Box<dyn GameHost + Send> {
        Box::new(self.plugins.play_worker_plugins())
    }

    fn document_changed(&mut self, doc: &Document) {
        self.explorer.expand_defaults(doc);
        *self.drag = None;
    }

    fn load_plugins(&mut self, runtime: &Runtime) {
        if let Some((args, _)) = &self.plugins.playtest {
            if let Err(err) = rostudio_engine::runtime::domains::testing::set_test_args(&runtime.lua, args) {
                if let Some(mut world) = runtime.world_mut() {
                    world.output.push((rostudio_core::log::Level::Error, err.to_string()));
                }
            }
        }
        self.plugins.load_into_play(runtime);
    }

    fn unload_plugins(&mut self, runtime: &Runtime) {
        self.plugins.unload_from_play(runtime);
    }

    fn plugin_pins(&self, lua: &mlua::Lua) -> HashSet<Ref> {
        crate::plugin_host::vm::pinned(lua)
    }

    fn keep_play_layout(&self, old: &HashMap<Ref, GuiBox>, new: &mut HashMap<Ref, GuiBox>) {
        crate::plugin_host::widgets_ui::keep_play_layout(old, new);
    }

    fn end_test(&mut self, value: String, log: &[LogLine]) {
        if let Some((_, completion)) = self.plugins.playtest.take() {
            let _ = completion.set(Ok(value));
            return;
        }
        if self.harness.run.ends_on_end_test() {
            self.harness.run.end_value = Some(value);
        } else {
            rostudio_engine::runtime::domains::testing::report_test_run(&value, log);
        }
    }
}

impl Editor {
    fn with_game_host(&mut self, play: impl FnOnce(&mut crate::game::Game, &mut dyn GameHost)) {
        let mut host = StudioGameHost {
            plugins: &mut self.plugins,
            explorer: &mut self.explorer,
            drag: &mut self.drag,
            harness: &mut self.harness,
        };
        play(&mut self.game, &mut host);
        self.flush_output_changes();
    }

    /// Begins a single-client playtest session using `mode`.
    pub fn start_play(&mut self, mode: RunMode) {
        self.start_play_with_clients(mode, 1);
    }

    /// Begins a playtest session with `client_count` simulated local clients (clamped to `1..=4`).
    pub fn start_play_with_clients(&mut self, mode: RunMode, client_count: u8) {
        if self.game.is_playing() || self.defer_play_until_loaded(mode) {
            return;
        }
        // Reset any prior fullscreen-play override so each new session honors `ui.play_full`.
        self.play_full_exit = false;

        let teleport_place = self.game.teleport_to.as_ref().map(|t| t.place_id);
        let should_clear_output = teleport_place.is_none()
            && self.harness.plain()
            && rostudio_core::rostudio_settings::studio_flag("Studio", "Clear Output On Start", true);
        if let Some(place_id) = teleport_place {
            rostudio_account::session::set_place_context(place_id);
        }

        let live_ids = self.live_team_create_ids();
        self.game.keep_game_settings = self.harness.keeps_game_settings();

        // Seed the viewport dimensions before scripts initialize when playtest fills the window,
        // so early viewport queries observe the unscaled fullscreen area rather than the docked pane.
        if self.ui.play_full {
            if let Some(ctx) = self.plugins.repaint_context() {
                let full_extent = ctx.content_rect().size() * ctx.zoom_factor();
                if full_extent.x > 0.0 && full_extent.y > 0.0 {
                    self.game.viewport_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, full_extent);
                }
            }
        }

        // Self-tests step the VM synchronously so they can assert intermediate state.
        let use_worker = self.game.use_gameplay_worker() && self.harness.selftest.is_none();
        let clients = client_count.clamp(1, 4);
        self.plugins.stop_edit_audio_vm_state();
        self.with_game_host(|game, host| {
            if use_worker {
                game.start_play_threaded_with_clients(mode, host, should_clear_output, live_ids, clients);
            } else {
                game.start_play_with_clients(mode, host, should_clear_output, live_ids, clients);
            }
        });
    }

    pub(crate) fn start_plugin_playtest(&mut self, mode: RunMode, args: String, completion: PlaytestCompletion) {
        if self.game.is_playing() || self.plugins.playtest.is_some() {
            let _ = completion.set(Err("A playtest is already running".into()));
            return;
        }
        if self.place_loading() {
            let _ = completion.set(Err("The place is still loading".into()));
            return;
        }
        self.plugins.playtest = Some((args, completion));
        self.start_play(mode);
        if !self.game.is_playing() && !self.game.is_starting_play() {
            if let Some((_, completion)) = self.plugins.playtest.take() {
                let _ = completion.set(Err("Could not start the playtest".into()));
            }
        }
    }

    fn finish_stopped_plugin_playtest(&mut self) {
        if !self.game.is_playing() && !self.game.is_starting_play() {
            if let Some((_, completion)) = self.plugins.playtest.take() {
                let _ = completion.set(Ok("null".into()));
            }
        }
    }

    /// Ends the active playtest session and resets transient viewport and multi-client UI state.
    pub fn stop_play(&mut self) {
        self.with_game_host(|game, host| game.stop_play(host));
        self.drag = None;
        self.part_drag = None;
        self.marquee = None;
        self.editor_joystick.reset();
        self.touch_look.reset();
        self.plugins.stop_edit_audio_vm_state();
        self.ui.multi_client_split_view = false;
        self.ui.multi_client_bar_rect = None;
        self.finish_stopped_plugin_playtest();
        self.restore_place_context();
    }

    /// After a teleported session: asset delivery answers for the open place again.
    fn restore_place_context(&self) {
        if let Some(o) = self.game.doc.cloud.as_ref() {
            rostudio_account::session::set_place_context(o.place_id);
        }
    }

    /// A play-testing teleport whose destination is ready: this session
    /// ends and Play starts on the destination (rostudio-player play_teleport.rs).
    fn teleport_tick(&mut self) {
        if !self.game.poll_teleport() {
            return;
        }
        let Some(mode) = self.game.play.as_ref().map(|p| p.mode) else { return };
        self.with_game_host(|game, host| game.stop_play(host));
        self.start_play(mode);
    }

    pub fn show_play_side(&mut self, side: Side) {
        self.with_game_host(|game, host| game.show_play_side(side, host));
    }

    /// Focuses the playtest viewport and Explorer view on a specific server or client target.
    pub fn show_play_target(&mut self, target: rostudio_player::PlayViewTarget) {
        self.with_game_host(|game, host| game.show_play_target(target, host));
    }

    /// Adds a local simulated client to an active playtest session and reveals the multi-client bar.
    pub fn add_play_client(&mut self) -> bool {
        let mut added = false;
        self.with_game_host(|game, host| {
            added = game.add_play_client(host);
        });
        if added {
            self.ui.multi_client_split_view = true;
        }
        added
    }

    /// Advances asynchronous playtest startup and schedules another frame poll while booting.
    pub fn poll_pending_play_start(&mut self, ctx: &egui::Context) {
        self.with_game_host(|game, host| {
            let _ = game.poll_pending_play_start(host);
        });
        if self.game.is_starting_play() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }

    pub fn play_tick(&mut self, ctx: &egui::Context, dt: f32) {
        let (no_ui, shift) = (self.harness.run.no_ui, self.harness.run.input.shift);
        self.game.keep_game_settings = self.harness.keeps_game_settings();
        self.with_game_host(|game, host| game.play_tick(ctx, dt, host, no_ui, shift));
        self.teleport_tick();
        self.finish_stopped_plugin_playtest();
    }

    /// play_tick for a window the compositor isn't drawing (app.rs background_tick).
    pub fn play_tick_hidden(&mut self, dt: f32) {
        let no_ui = self.harness.run.no_ui;
        self.game.keep_game_settings = self.harness.keeps_game_settings();
        self.with_game_host(|game, host| game.play_tick_hidden(dt, host, no_ui));
        self.teleport_tick();
        self.finish_stopped_plugin_playtest();
    }
}
