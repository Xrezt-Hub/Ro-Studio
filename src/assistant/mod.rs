//! Built-in dockable AI Assistant panel (Roblox Studio Assistant style).
//!
//! Streams responses from Gemini, OpenAI, Claude, OpenRouter, or any custom
//! OpenAI-compatible endpoint, executes DataModel build/script tools directly
//! in-process via `Editor::mcp_call`, supports collapsible thinking blocks,
//! live API-key model auto-detection, Claude-style inline model switching,
//! instant mid-generation Stop, and one-click Undo per AI turn.

pub mod client;
pub mod settings;

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use egui::{
    Align, Color32, CornerRadius, FontId, Layout, Margin, Popup, PopupCloseBehavior, PopupKind,
    Rect, RichText, Sense, Stroke, Vec2,
};
use rostudio_engine::ti;

use crate::app::Editor;
use crate::mcp::{Op, Step};
use crate::studio_ui::theme;

use client::{
    DiscoveredModel, ModelFetchHandle, StreamEvent, StreamHandle, ToolCallRequest, WireMessage,
    SYSTEM_PROMPT,
};
use settings::{AssistantSettings, Provider};

const OBS_CARD_BG: Color32 = Color32::from_rgb(0x12, 0x13, 0x19);
const OBS_CARD_BORDER: Color32 = Color32::from_rgb(0x23, 0x25, 0x31);
const OBS_POPUP_BG: Color32 = Color32::from_rgb(0x0E, 0x0F, 0x14);
const OBS_PILL_BG: Color32 = Color32::from_rgb(0x1A, 0x1C, 0x26);
const OBS_PILL_HOVER: Color32 = Color32::from_rgb(0x24, 0x27, 0x36);
const OBS_SEND_BG: Color32 = Color32::from_rgb(0xF4, 0xF5, 0xF8);
const OBS_SEND_FG: Color32 = Color32::from_rgb(0x0B, 0x0C, 0x10);
const OBS_GREEN: Color32 = Color32::from_rgb(0x4A, 0xDE, 0x80);
const OBS_RED: Color32 = Color32::from_rgb(0xE0, 0x52, 0x52);

const STARTER_PROMPTS: &[(&str, &str)] = &[
    ("Campfire", "Build a cozy campfire model in Workspace with charred logs, stones around it, a glowing neon fire core, a PointLight, and a Fire effect."),
    ("Kill Brick", "Create a red neon KillBrick part in Workspace with a Server Script inside it that kills any player Humanoid that touches it."),
    ("Leaderstats", "Create a Script in ServerScriptService named Leaderstats that gives every joining player a leaderstats folder with Coins and Level IntValues."),
    ("Inspect Selection", "Inspect my currently selected instances and explain what they are and how they are configured."),
];

#[derive(Clone, Debug)]
pub struct ToolRun {
    pub name: String,
    pub summary: String,
    pub output: String,
    pub is_error: bool,
    pub done: bool,
}

#[derive(Clone, Debug)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub role: Role,
    pub text: String,
    pub thinking: String,
    pub tool_runs: Vec<ToolRun>,
    pub error: Option<String>,
    pub stopped: bool,
    /// Number of document undo steps created during this assistant turn.
    pub undo_steps: usize,
}

struct PendingToolOp {
    call: ToolCallRequest,
    run_index: usize,
    op: Op,
    deadline: Instant,
}

pub struct AssistantState {
    pub settings: AssistantSettings,
    loaded: bool,
    pub settings_open: bool,
    pub fullscreen: bool,
    show_api_key: bool,
    settings_status: Option<(String, bool)>,
    model_fetch: Option<ModelFetchHandle>,
    model_fetch_provider: Option<Provider>,
    discovered_models: BTreeMap<Provider, Vec<DiscoveredModel>>,
    model_fetch_status: Option<(Provider, String, bool)>,
    model_search: String,
    custom_model_draft: String,
    pub input: String,
    pub messages: Vec<ChatMessage>,
    wire_history: Vec<WireMessage>,
    stream: Option<StreamHandle>,
    /// Current round's streamed text before tool calls arrive.
    round_text: String,
    /// Queued tool calls returned by the model waiting to execute on the UI thread.
    tool_queue: VecDeque<ToolCallRequest>,
    /// Currently running async tool (`run_luau`, etc.).
    pending_op: Option<PendingToolOp>,
    /// Tool results collected for the current round to send back to the model.
    round_tool_results: Vec<WireMessage>,
    /// Tool rounds executed in the current user turn.
    rounds_in_turn: usize,
    /// Document undo stack depth at the start of the active assistant turn.
    turn_start_undo_len: usize,
    /// Auto-scroll chat feed to bottom when new tokens/messages arrive.
    scroll_to_bottom: bool,
}

impl Default for AssistantState {
    fn default() -> Self {
        Self {
            settings: AssistantSettings::default(),
            loaded: false,
            settings_open: false,
            fullscreen: false,
            show_api_key: false,
            settings_status: None,
            model_fetch: None,
            model_fetch_provider: None,
            discovered_models: BTreeMap::new(),
            model_fetch_status: None,
            model_search: String::new(),
            custom_model_draft: String::new(),
            input: String::new(),
            messages: Vec::new(),
            wire_history: Vec::new(),
            stream: None,
            round_text: String::new(),
            tool_queue: VecDeque::new(),
            pending_op: None,
            round_tool_results: Vec::new(),
            rounds_in_turn: 0,
            turn_start_undo_len: 0,
            scroll_to_bottom: false,
        }
    }
}

impl AssistantState {
    fn ensure_loaded(&mut self) {
        if !self.loaded {
            self.settings = AssistantSettings::load();
            self.loaded = true;
        }
    }

    pub fn is_busy(&self) -> bool {
        self.stream.is_some() || !self.tool_queue.is_empty() || self.pending_op.is_some()
    }

    pub fn stop(&mut self) {
        if let Some(handle) = self.stream.take() {
            handle.stop();
        }
        self.tool_queue.clear();
        self.pending_op = None;
        self.round_tool_results.clear();
        if let Some(last) = self.messages.last_mut() {
            if matches!(last.role, Role::Assistant) {
                last.stopped = true;
                for run in &mut last.tool_runs {
                    if !run.done {
                        run.done = true;
                        run.is_error = true;
                        run.output = "Stopped by user".into();
                    }
                }
            }
        }
    }

    pub fn clear_chat(&mut self) {
        self.stop();
        self.messages.clear();
        self.wire_history.clear();
        self.round_text.clear();
        self.rounds_in_turn = 0;
    }
}

impl Editor {
    /// Returns true when the AI Assistant should take over the screen in
    /// exclusive portrait fullscreen mode (disabled while Play testing).
    pub fn is_assistant_fullscreen(&self) -> bool {
        self.assistant.fullscreen && self.game.play.is_none()
    }

    fn trigger_assistant_model_fetch(&mut self, ctx: &egui::Context) {
        let provider = self.assistant.settings.provider;
        let handle = client::spawn_fetch_models(self.assistant.settings.clone(), ctx.clone());
        self.assistant.model_fetch = Some(handle);
        self.assistant.model_fetch_provider = Some(provider);
        self.assistant.model_fetch_status = None;
        ctx.request_repaint();
    }

    fn poll_assistant_model_fetch(&mut self) {
        let outcome = if let Some(handle) = self.assistant.model_fetch.as_ref() {
            match handle.rx.try_recv() {
                Ok(res) => Some(Some(res)),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(None),
            }
        } else {
            None
        };
        if let Some(maybe_res) = outcome {
            self.assistant.model_fetch = None;
            let provider = self
                .assistant
                .model_fetch_provider
                .take()
                .unwrap_or(self.assistant.settings.provider);
            if let Some(res) = maybe_res {
                match res {
                    Ok(models) => {
                        let avail_count = models.iter().filter(|m| m.available).count();
                        self.assistant.discovered_models.insert(provider, models);
                        let msg = format!(
                            "{avail_count} available model{} detected",
                            if avail_count == 1 { "" } else { "s" }
                        );
                        self.assistant.model_fetch_status = Some((provider, msg, false));
                    }
                    Err(err) => {
                        self.assistant.model_fetch_status = Some((provider, err, true));
                    }
                }
            }
        }
    }

    /// Drives active AI Assistant streaming, model discovery, and in-process tool execution every frame.
    pub fn assistant_tick(&mut self, ctx: &egui::Context) {
        self.assistant.ensure_loaded();
        self.poll_assistant_model_fetch();

        // 1. Poll active HTTP SSE stream.
        let mut finished_stream = false;
        let mut received_calls: Option<Vec<ToolCallRequest>> = None;
        let mut stream_err: Option<String> = None;

        if let Some(handle) = self.assistant.stream.as_ref() {
            loop {
                match handle.rx.try_recv() {
                    Ok(StreamEvent::ThinkingDelta(delta)) => {
                        if let Some(msg) = self.assistant.messages.last_mut() {
                            msg.thinking.push_str(&delta);
                        }
                        self.assistant.scroll_to_bottom = true;
                    }
                    Ok(StreamEvent::TextDelta(delta)) => {
                        self.assistant.round_text.push_str(&delta);
                        if let Some(msg) = self.assistant.messages.last_mut() {
                            msg.text.push_str(&delta);
                        }
                        self.assistant.scroll_to_bottom = true;
                    }
                    Ok(StreamEvent::ToolCalls(calls)) => {
                        received_calls = Some(calls);
                        finished_stream = true;
                        break;
                    }
                    Ok(StreamEvent::Done) => {
                        finished_stream = true;
                        break;
                    }
                    Ok(StreamEvent::Error(e)) => {
                        stream_err = Some(e);
                        finished_stream = true;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        finished_stream = true;
                        break;
                    }
                }
            }
        }

        if finished_stream {
            self.assistant.stream = None;
            let round_text = std::mem::take(&mut self.assistant.round_text);
            if let Some(err) = stream_err {
                if let Some(msg) = self.assistant.messages.last_mut() {
                    msg.error = Some(err);
                }
                self.finish_assistant_turn_undo_count();
            } else if let Some(calls) = received_calls {
                self.assistant.wire_history.push(WireMessage::Assistant {
                    text: round_text,
                    tool_calls: calls.clone(),
                });
                for call in calls {
                    self.assistant.tool_queue.push_back(call);
                }
                self.assistant.scroll_to_bottom = true;
            } else {
                if !round_text.is_empty() {
                    self.assistant.wire_history.push(WireMessage::Assistant {
                        text: round_text,
                        tool_calls: Vec::new(),
                    });
                }
                self.finish_assistant_turn_undo_count();
            }
        }

        // 2. Poll any currently running async tool (`run_luau`, etc.).
        if let Some(mut pending) = self.assistant.pending_op.take() {
            match self.mcp_poll(&mut pending.op, ctx) {
                Some(res) => {
                    self.record_assistant_tool_result(&pending.call, pending.run_index, res);
                }
                None if Instant::now() > pending.deadline => {
                    let res = self.mcp_timeout(&pending.op);
                    self.record_assistant_tool_result(&pending.call, pending.run_index, res);
                }
                None => {
                    self.assistant.pending_op = Some(pending);
                }
            }
        }

        // 3. Execute next queued tool call on the UI thread if no async op is running.
        while self.assistant.pending_op.is_none() {
            let Some(call) = self.assistant.tool_queue.pop_front() else {
                break;
            };
            let run_index = {
                let Some(msg) = self.assistant.messages.last_mut() else {
                    break;
                };
                let summary = summarize_tool_call(&call);
                msg.tool_runs.push(ToolRun {
                    name: call.name.clone(),
                    summary,
                    output: String::new(),
                    is_error: false,
                    done: false,
                });
                msg.tool_runs.len() - 1
            };
            self.assistant.scroll_to_bottom = true;

            if !client::ASSISTANT_TOOL_NAMES.contains(&call.name.as_str()) {
                let res = crate::mcp::server::ToolResult::error(format!(
                    "Tool `{}` is not available in the built-in Assistant.",
                    call.name
                ));
                self.record_assistant_tool_result(&call, run_index, res);
                continue;
            }

            match self.mcp_call(&call.name, &call.arguments) {
                Step::Done(res) => {
                    self.record_assistant_tool_result(&call, run_index, res);
                }
                Step::Wait(op, limit) => {
                    self.assistant.pending_op = Some(PendingToolOp {
                        call,
                        run_index,
                        op,
                        deadline: Instant::now() + limit,
                    });
                    break;
                }
            }
        }

        // 4. If all tool calls for this round completed, send results back to the model.
        if self.assistant.stream.is_none()
            && self.assistant.pending_op.is_none()
            && self.assistant.tool_queue.is_empty()
            && !self.assistant.round_tool_results.is_empty()
        {
            let results = std::mem::take(&mut self.assistant.round_tool_results);
            self.assistant.wire_history.extend(results);
            self.assistant.rounds_in_turn += 1;
            let max_rounds = self.assistant.settings.max_tool_rounds.clamp(1, 24);
            if self.assistant.rounds_in_turn >= max_rounds {
                if let Some(msg) = self.assistant.messages.last_mut() {
                    msg.error = Some(format!(
                        "Reached tool-call limit ({max_rounds} rounds) for this turn."
                    ));
                }
                self.finish_assistant_turn_undo_count();
            } else {
                if let Some(msg) = self.assistant.messages.last_mut() {
                    if !msg.text.is_empty() && !msg.text.ends_with('\n') {
                        msg.text.push('\n');
                    }
                }
                self.start_assistant_stream(ctx);
            }
        }

        if self.assistant.is_busy() || self.assistant.model_fetch.is_some() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }

    fn record_assistant_tool_result(
        &mut self,
        call: &ToolCallRequest,
        run_index: usize,
        res: crate::mcp::server::ToolResult,
    ) {
        let mut text = res.summary();
        const MAX_TOOL_OUTPUT_CHARS: usize = 12_000;
        if text.chars().count() > MAX_TOOL_OUTPUT_CHARS {
            let truncated: String = text.chars().take(MAX_TOOL_OUTPUT_CHARS).collect();
            text = format!("{truncated}\n…(truncated)");
        }
        if let Some(msg) = self.assistant.messages.last_mut() {
            if let Some(run) = msg.tool_runs.get_mut(run_index) {
                run.done = true;
                run.is_error = res.is_error;
                run.output = text.clone();
            }
        }
        self.assistant
            .round_tool_results
            .push(WireMessage::ToolResult {
                call_id: call.id.clone(),
                name: call.name.clone(),
                content: text,
                is_error: res.is_error,
            });
        self.assistant.scroll_to_bottom = true;
    }

    fn finish_assistant_turn_undo_count(&mut self) {
        let now_len = self.game.doc.undo_len();
        let added = now_len.saturating_sub(self.assistant.turn_start_undo_len);
        if let Some(msg) = self.assistant.messages.last_mut() {
            if matches!(msg.role, Role::Assistant) {
                msg.undo_steps = added;
            }
        }
    }

    fn build_context_preamble(&self) -> String {
        let mut parts = Vec::new();
        parts.push(format!(
            "Open place: \"{}\" ({} instances)",
            self.game.doc.title,
            self.game.doc.dom.descendants().count()
        ));
        if self.assistant.settings.include_selection && !self.game.doc.selection.is_empty() {
            let sel: Vec<String> = self
                .game
                .doc
                .selection
                .iter()
                .take(12)
                .map(|r| {
                    let cls = self
                        .game
                        .doc
                        .dom
                        .get_by_ref(*r)
                        .map(|i| i.class.as_str())
                        .unwrap_or("Instance");
                    format!("{} ({cls})", crate::live_sync::path(&self.game.doc, *r))
                })
                .collect();
            parts.push(format!("Selected instances: {}", sel.join(", ")));
        }
        let cam = &self.game.cam;
        parts.push(format!(
            "Editor camera position: [{:.1}, {:.1}, {:.1}]",
            cam.pos.x, cam.pos.y, cam.pos.z
        ));
        parts.join("\n")
    }

    fn submit_assistant_prompt(&mut self, ctx: &egui::Context, prompt: String) {
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() || self.assistant.is_busy() {
            return;
        }
        if !self.assistant.settings.is_configured() {
            self.assistant.settings_open = true;
            self.assistant.settings_status = Some((
                format!(
                    "Add your {} API key below (or switch to Custom) to start chatting.",
                    self.assistant.settings.provider.label()
                ),
                true,
            ));
            return;
        }
        if self.assistant.wire_history.is_empty() {
            let custom = self.assistant.settings.custom_instructions.trim();
            let sys = if custom.is_empty() {
                SYSTEM_PROMPT.to_string()
            } else {
                format!("{SYSTEM_PROMPT}\n\n[User Custom Instructions]\n{custom}")
            };
            self.assistant
                .wire_history
                .push(WireMessage::System(sys));
        }
        let ctx_note = self.build_context_preamble();
        let wire_user = format!("[Studio Context]\n{ctx_note}\n\n[User Request]\n{prompt}");
        self.assistant
            .wire_history
            .push(WireMessage::User(wire_user));
        self.assistant.messages.push(ChatMessage {
            role: Role::User,
            text: prompt,
            thinking: String::new(),
            tool_runs: Vec::new(),
            error: None,
            stopped: false,
            undo_steps: 0,
        });
        self.assistant.messages.push(ChatMessage {
            role: Role::Assistant,
            text: String::new(),
            thinking: String::new(),
            tool_runs: Vec::new(),
            error: None,
            stopped: false,
            undo_steps: 0,
        });
        self.assistant.rounds_in_turn = 0;
        self.assistant.round_text.clear();
        self.assistant.turn_start_undo_len = self.game.doc.undo_len();
        self.assistant.scroll_to_bottom = true;
        self.start_assistant_stream(ctx);
    }

    fn start_assistant_stream(&mut self, ctx: &egui::Context) {
        let handle = client::spawn_stream(
            self.assistant.settings.clone(),
            self.assistant.wire_history.clone(),
            ctx.clone(),
        );
        self.assistant.stream = Some(handle);
        ctx.request_repaint();
    }

    /// Renders the dockable / fullscreen AI Assistant panel.
    pub fn assistant_ui(&mut self, ui: &mut egui::Ui) {
        self.assistant.ensure_loaded();
        self.poll_assistant_model_fetch();
        let p = theme::current();
        let ctx = ui.ctx().clone();
        let mut prompt_to_send: Option<String> = None;
        let mut undo_count_requested: usize = 0;
        let mut fetch_models_requested = false;

        // Top header bar (clean, non-overlapping: title on left, icon controls on right)
        egui::Frame::new()
            .fill(p.bar)
            .inner_margin(Margin::symmetric(10, 6))
            .stroke(Stroke::new(1.0, p.border))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Assistant")
                            .strong()
                            .size(13.5)
                            .color(p.text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;

                        // 1. Gear icon button (Settings toggle)
                        let gear_resp = header_icon_button(
                            ui,
                            "settings",
                            if self.assistant.settings_open {
                                "Close Settings"
                            } else {
                                "Assistant Settings"
                            },
                            self.assistant.settings_open,
                            true,
                            p,
                        );
                        if gear_resp.clicked() {
                            self.assistant.settings_open = !self.assistant.settings_open;
                            if self.assistant.settings_open {
                                let prov = self.assistant.settings.provider;
                                let has_key = prov == Provider::Custom
                                    || !self.assistant.settings.api_key.trim().is_empty();
                                let no_cache = !self.assistant.discovered_models.contains_key(&prov);
                                if has_key && no_cache && self.assistant.model_fetch.is_none() {
                                    fetch_models_requested = true;
                                }
                            }
                        }

                        // 2. Exclusive Fullscreen toggle button
                        let fs_icon = if self.assistant.fullscreen {
                            "arrows-minimize"
                        } else {
                            "arrows-maximize"
                        };
                        let fs_tip = if self.assistant.fullscreen {
                            "Exit Assistant Fullscreen"
                        } else {
                            "Fullscreen Assistant"
                        };
                        if header_icon_button(
                            ui,
                            fs_icon,
                            fs_tip,
                            self.assistant.fullscreen,
                            true,
                            p,
                        )
                        .clicked()
                        {
                            self.assistant.fullscreen = !self.assistant.fullscreen;
                        }

                        // 3. New Chat icon button
                        let can_clear = !self.assistant.messages.is_empty();
                        if header_icon_button(
                            ui,
                            "message-plus",
                            "New Chat",
                            false,
                            can_clear,
                            p,
                        )
                        .clicked()
                            && can_clear
                        {
                            self.assistant.clear_chat();
                        }
                    });
                });
            });

        // Settings View (ONLY shown when settings_open == true; occupies full panel body in its own ScrollArea)
        if self.assistant.settings_open {
            self.render_assistant_settings(ui, p, &mut fetch_models_requested);
            if fetch_models_requested {
                self.trigger_assistant_model_fetch(&ctx);
            }
            return;
        }

        // Chat-First View: Scrollable conversation feed + Obsidian composer card
        let composer_height = 122.0;
        let feed_height = (ui.available_height() - composer_height).max(80.0);

        egui::ScrollArea::vertical()
            .id_salt("assistant_chat_scroll")
            .max_height(feed_height)
            .auto_shrink([false, false])
            .stick_to_bottom(self.assistant.scroll_to_bottom)
            .show(ui, |ui| {
                ui.add_space(8.0);

                // Sleek Obsidian setup banner when not yet configured
                if !self.assistant.settings.is_configured() {
                    egui::Frame::new()
                        .fill(OBS_CARD_BG)
                        .stroke(Stroke::new(1.0, OBS_CARD_BORDER))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(12, 10))
                        .outer_margin(Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Connect an AI provider to start chatting")
                                        .size(12.5)
                                        .color(p.text),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let cfg_btn = egui::Button::new(
                                        RichText::new("Configure")
                                            .size(11.5)
                                            .strong()
                                            .color(OBS_SEND_FG),
                                    )
                                    .fill(OBS_SEND_BG)
                                    .corner_radius(CornerRadius::same(14))
                                    .min_size(Vec2::new(0.0, 24.0));
                                    if ui.add(cfg_btn).clicked() {
                                        self.assistant.settings_open = true;
                                    }
                                });
                            });
                        });
                    ui.add_space(8.0);
                }

                if self.assistant.messages.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(14.0);
                        ui.label(
                            RichText::new("Build & Script with Assistant")
                                .strong()
                                .size(15.0)
                                .color(p.text),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Describe what you want to build, edit, or script in this place.",
                            )
                            .small()
                            .color(p.text_muted),
                        );
                        ui.add_space(12.0);
                        ui.horizontal_wrapped(|ui| {
                            for (title, prompt) in STARTER_PROMPTS {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(*title).small())
                                            .fill(OBS_PILL_BG)
                                            .stroke(Stroke::new(1.0, OBS_CARD_BORDER))
                                            .corner_radius(CornerRadius::same(12)),
                                    )
                                    .on_hover_text(*prompt)
                                    .clicked()
                                {
                                    prompt_to_send = Some((*prompt).to_string());
                                }
                            }
                        });
                    });
                } else {
                    let msg_count = self.assistant.messages.len();
                    let busy = self.assistant.is_busy();
                    for idx in 0..msg_count {
                        let msg = self.assistant.messages[idx].clone();
                        let is_last = idx + 1 == msg_count;
                        ui.push_id(idx, |ui| match msg.role {
                            Role::User => {
                                egui::Frame::new()
                                    .fill(p.accent.gamma_multiply(0.20))
                                    .stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.45)))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(10, 7))
                                    .outer_margin(Margin::symmetric(8, 0))
                                    .show(ui, |ui| {
                                        ui.set_width((ui.available_width() - 12.0).max(80.0));
                                        ui.label(
                                            RichText::new("You").small().strong().color(p.accent),
                                        );
                                        ui.label(RichText::new(&msg.text).color(p.text));
                                    });
                            }
                            Role::Assistant => {
                                egui::Frame::new()
                                    .fill(OBS_CARD_BG)
                                    .stroke(Stroke::new(1.0, OBS_CARD_BORDER))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(10, 7))
                                    .outer_margin(Margin::symmetric(8, 0))
                                    .show(ui, |ui| {
                                        ui.set_width((ui.available_width() - 12.0).max(80.0));
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Assistant")
                                                    .small()
                                                    .strong()
                                                    .color(p.text),
                                            );
                                            if is_last && busy {
                                                ui.spinner();
                                            }
                                            if msg.undo_steps > 0 && !(is_last && busy) {
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        let label = format!(
                                                            "Undo ({} step{})",
                                                            msg.undo_steps,
                                                            if msg.undo_steps == 1 {
                                                                ""
                                                            } else {
                                                                "s"
                                                            }
                                                        );
                                                        if ui.small_button(label).clicked() {
                                                            undo_count_requested = msg.undo_steps;
                                                        }
                                                    },
                                                );
                                            }
                                        });

                                        if !msg.thinking.is_empty() {
                                            egui::CollapsingHeader::new(
                                                RichText::new("Thinking")
                                                    .small()
                                                    .color(p.text_muted),
                                            )
                                            .id_salt(("assistant_think", idx))
                                            .default_open(is_last && busy && msg.text.is_empty())
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(&msg.thinking)
                                                        .small()
                                                        .italics()
                                                        .color(p.text_muted),
                                                );
                                            });
                                        }

                                        for (r_idx, run) in msg.tool_runs.iter().enumerate() {
                                            let (icon, col) = if !run.done {
                                                ("…", p.accent)
                                            } else if run.is_error {
                                                ("✗", OBS_RED)
                                            } else {
                                                ("✓", OBS_GREEN)
                                            };
                                            let header = format!("{icon} {}", run.summary);
                                            egui::CollapsingHeader::new(
                                                RichText::new(header).small().color(col),
                                            )
                                            .id_salt(("assistant_tool", idx, r_idx))
                                            .default_open(false)
                                            .show(ui, |ui| {
                                                if !run.output.is_empty() {
                                                    ui.label(
                                                        RichText::new(&run.output)
                                                            .small()
                                                            .monospace()
                                                            .color(p.text_muted),
                                                    );
                                                }
                                            });
                                        }

                                        if !msg.text.is_empty() {
                                            render_message_with_code_blocks(ui, &msg.text, p);
                                        }
                                        if msg.stopped {
                                            ui.label(
                                                RichText::new("Stopped.")
                                                    .small()
                                                    .italics()
                                                    .color(p.text_muted),
                                            );
                                        }
                                        if let Some(err) = &msg.error {
                                            ui.label(
                                                RichText::new(format!("Error: {err}"))
                                                    .small()
                                                    .color(OBS_RED),
                                            );
                                        }
                                    });
                            }
                        });
                        ui.add_space(6.0);
                    }
                }
            });
        self.assistant.scroll_to_bottom = false;

        // Bottom Obsidian Composer Card
        egui::Frame::new()
            .fill(OBS_CARD_BG)
            .stroke(Stroke::new(1.0, OBS_CARD_BORDER))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(10, 8))
            .outer_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                let resp = ui.add_sized(
                    Vec2::new(ui.available_width(), 52.0),
                    egui::TextEdit::multiline(&mut self.assistant.input)
                        .frame(egui::Frame::NONE)
                        .hint_text("Ask Assistant to build, edit, or script…")
                        .lock_focus(false),
                );
                if resp.gained_focus() {
                    self.assistant.scroll_to_bottom = true;
                }
                if resp.has_focus()
                    && !self.assistant.is_busy()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift)
                {
                    let cleaned = self.assistant.input.trim().to_string();
                    if !cleaned.is_empty() {
                        self.assistant.input.clear();
                        prompt_to_send = Some(cleaned);
                    }
                }

                ui.add_space(6.0);

                // Action row: Claude-style inline model switcher pill on left, Send/Stop pill on right
                ui.horizontal(|ui| {
                    let max_pill_w = (ui.available_width() - 96.0).clamp(90.0, 210.0);
                    let pill_resp = self.render_model_switcher_pill(ui, max_pill_w, p);
                    self.render_model_switcher_popup(
                        &pill_resp,
                        p,
                        &mut fetch_models_requested,
                    );

                    let sel_count = self.game.doc.selection.len();
                    if sel_count > 0 && ui.available_width() > 140.0 {
                        let label = format!("{sel_count} sel");
                        if ui
                            .selectable_label(
                                self.assistant.settings.include_selection,
                                RichText::new(label).size(11.0).color(p.text_muted),
                            )
                            .on_hover_text("Include selected instances as context")
                            .clicked()
                        {
                            self.assistant.settings.include_selection =
                                !self.assistant.settings.include_selection;
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.assistant.is_busy() {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Stop")
                                            .size(12.0)
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(200, 56, 56))
                                    .corner_radius(CornerRadius::same(14))
                                    .min_size(Vec2::new(60.0, 26.0)),
                                )
                                .clicked()
                            {
                                self.assistant.stop();
                            }
                        } else {
                            let can_send = !self.assistant.input.trim().is_empty();
                            let fill = if can_send {
                                OBS_SEND_BG
                            } else {
                                Color32::from_rgb(0x2A, 0x2D, 0x3A)
                            };
                            let fg = if can_send {
                                OBS_SEND_FG
                            } else {
                                p.text_muted
                            };
                            if ui
                                .add_enabled(
                                    can_send,
                                    egui::Button::new(
                                        RichText::new("Send").size(12.0).strong().color(fg),
                                    )
                                    .fill(fill)
                                    .corner_radius(CornerRadius::same(14))
                                    .min_size(Vec2::new(60.0, 26.0)),
                                )
                                .clicked()
                            {
                                prompt_to_send = Some(std::mem::take(&mut self.assistant.input));
                            }
                        }
                    });
                });
            });

        if fetch_models_requested {
            self.trigger_assistant_model_fetch(&ctx);
        }

        if undo_count_requested > 0 {
            for _ in 0..undo_count_requested {
                if self.game.doc.undo().is_none() {
                    break;
                }
            }
            self.info(format!(
                "Assistant: undid {undo_count_requested} change step(s)"
            ));
        }

        if let Some(prompt) = prompt_to_send {
            self.submit_assistant_prompt(&ctx, prompt);
        }
    }

    fn render_model_switcher_pill(
        &self,
        ui: &mut egui::Ui,
        max_width: f32,
        p: theme::ThemePalette,
    ) -> egui::Response {
        let short = self.assistant.settings.short_model_name();
        let max_chars = ((max_width - 36.0) / 6.8).floor().max(8.0) as usize;
        let display = truncate_label(&short, max_chars);

        let prov = self.assistant.settings.provider;
        let effective = self.assistant.settings.effective_model();
        let avail_dot: Option<Color32> = self
            .assistant
            .discovered_models
            .get(&prov)
            .and_then(|list| list.iter().find(|m| m.id == effective))
            .map(|m| if m.available { OBS_GREEN } else { p.text_muted });

        let font = FontId::proportional(11.5);
        let galley = ui
            .painter()
            .layout_no_wrap(display.clone(), font, p.text);
        let dot_w = if avail_dot.is_some() { 11.0 } else { 0.0 };
        let desired_w = (galley.size().x + dot_w + 30.0).min(max_width).max(76.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(desired_w, 26.0), Sense::click());

        if ui.is_rect_visible(rect) {
            let fill = if resp.hovered() {
                OBS_PILL_HOVER
            } else {
                OBS_PILL_BG
            };
            ui.painter().rect(
                rect,
                CornerRadius::same(13),
                fill,
                Stroke::new(1.0, OBS_CARD_BORDER),
                egui::StrokeKind::Inside,
            );

            let mut x = rect.left() + 9.0;
            if let Some(dot_col) = avail_dot {
                ui.painter()
                    .circle_filled(egui::pos2(x + 3.0, rect.center().y), 3.0, dot_col);
                x += 10.0;
            }

            let text_pos = egui::pos2(x, rect.center().y - galley.size().y * 0.5);
            ui.painter().galley(text_pos, galley, p.text);

            let chev_rect = Rect::from_center_size(
                egui::pos2(rect.right() - 12.0, rect.center().y),
                Vec2::splat(13.0),
            );
            ti::paint(ui.painter(), chev_rect, "chevron-down", p.text_muted);
        }

        resp.on_hover_text(format!(
            "{} · {}\nClick to switch model",
            prov.label(),
            effective
        ))
    }

    fn render_model_switcher_popup(
        &mut self,
        pill_resp: &egui::Response,
        p: theme::ThemePalette,
        fetch_models_requested: &mut bool,
    ) {
        let prov = self.assistant.settings.provider;
        let is_fetching = self.assistant.model_fetch.is_some()
            && self.assistant.model_fetch_provider == Some(prov);
        let current_model = self.assistant.settings.effective_model().to_string();

        Popup::menu(pill_resp)
            .kind(PopupKind::Popup)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(250.0);
                ui.set_max_width(300.0);
                egui::Frame::new()
                    .fill(OBS_POPUP_BG)
                    .stroke(Stroke::new(1.0, OBS_CARD_BORDER))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        // Popup header: Provider label + Refresh button
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(prov.label())
                                    .strong()
                                    .size(12.0)
                                    .color(p.text),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if is_fetching {
                                    ui.spinner();
                                } else if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Refresh").size(11.0).color(p.text),
                                        )
                                        .fill(OBS_PILL_BG)
                                        .stroke(Stroke::new(1.0, OBS_CARD_BORDER))
                                        .corner_radius(CornerRadius::same(6)),
                                    )
                                    .on_hover_text("Detect available models from API key")
                                    .clicked()
                                {
                                    *fetch_models_requested = true;
                                }
                            });
                        });

                        if let Some((st_prov, msg, is_err)) = &self.assistant.model_fetch_status {
                            if *st_prov == prov {
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new(msg)
                                        .size(10.5)
                                        .color(if *is_err { OBS_RED } else { OBS_GREEN }),
                                );
                            }
                        }

                        ui.add_space(6.0);

                        // Scrollable model list (max_height 260)
                        let mut chosen_model: Option<String> = None;
                        let detected = self.assistant.discovered_models.get(&prov).cloned();

                        egui::ScrollArea::vertical()
                            .id_salt("assistant_model_popup_scroll")
                            .max_height(260.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                if let Some(models) = detected {
                                    for m in &models {
                                        let is_selected = current_model == m.id;
                                        if model_popup_row(
                                            ui,
                                            &m.id,
                                            m.display_name.as_deref(),
                                            Some(m.available),
                                            is_selected,
                                            p,
                                        ) {
                                            chosen_model = Some(m.id.clone());
                                        }
                                    }
                                } else {
                                    for &id in prov.known_models() {
                                        let is_selected = current_model == id;
                                        if model_popup_row(ui, id, None, None, is_selected, p) {
                                            chosen_model = Some(id.to_string());
                                        }
                                    }
                                }
                            });

                        if let Some(new_model) = chosen_model {
                            self.assistant.settings.model = new_model;
                            let _ = self.assistant.settings.save();
                            ui.close();
                        }

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        // Custom model ID input + Use button
                        ui.horizontal(|ui| {
                            let te_resp = ui.add(
                                egui::TextEdit::singleline(&mut self.assistant.custom_model_draft)
                                    .hint_text("Custom model ID...")
                                    .desired_width((ui.available_width() - 48.0).max(110.0)),
                            );
                            let enter_submit = te_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let use_clicked = ui
                                .add_enabled(
                                    !self.assistant.custom_model_draft.trim().is_empty(),
                                    egui::Button::new(
                                        RichText::new("Use").size(11.0).strong().color(OBS_SEND_FG),
                                    )
                                    .fill(OBS_SEND_BG)
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .clicked();
                            if (use_clicked || enter_submit)
                                && !self.assistant.custom_model_draft.trim().is_empty()
                            {
                                self.assistant.settings.model =
                                    self.assistant.custom_model_draft.trim().to_string();
                                self.assistant.custom_model_draft.clear();
                                let _ = self.assistant.settings.save();
                                ui.close();
                            }
                        });
                    });
            });
    }

    fn render_assistant_settings(
        &mut self,
        ui: &mut egui::Ui,
        p: theme::ThemePalette,
        fetch_models_requested: &mut bool,
    ) {
        egui::ScrollArea::vertical()
            .id_salt("assistant_settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        // Top Back to Chat bar
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("← Back to Chat")
                                            .size(12.0)
                                            .strong()
                                            .color(p.text),
                                    )
                                    .fill(OBS_PILL_BG)
                                    .stroke(Stroke::new(1.0, OBS_CARD_BORDER))
                                    .corner_radius(CornerRadius::same(8)),
                                )
                                .clicked()
                            {
                                self.assistant.settings_open = false;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new("Settings")
                                        .strong()
                                        .size(12.5)
                                        .color(p.text_muted),
                                );
                            });
                        });

                        ui.add_space(10.0);

                        // Provider selector
                        ui.label(RichText::new("Provider").small().strong().color(p.text_muted));
                        ui.add_space(3.0);
                        let prev = self.assistant.settings.provider;
                        let mut selected_provider = prev;
                        egui::ComboBox::from_id_salt("assistant_provider_combo")
                            .selected_text(selected_provider.label())
                            .width((ui.available_width() - 8.0).max(160.0))
                            .show_ui(ui, |ui| {
                                for prov in Provider::ALL {
                                    ui.selectable_value(&mut selected_provider, prov, prov.label());
                                }
                            });
                        if selected_provider != prev {
                            self.assistant.settings.switch_provider(selected_provider);
                            self.assistant.settings_status = None;
                        }

                        ui.add_space(8.0);

                        // API Key + Show/Hide toggle
                        ui.label(RichText::new("API Key").small().strong().color(p.text_muted));
                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 62.0).max(100.0);
                            if ui
                                .add(
                                    egui::TextEdit::singleline(
                                        &mut self.assistant.settings.api_key,
                                    )
                                    .password(!self.assistant.show_api_key)
                                    .hint_text(self.assistant.settings.provider.key_hint())
                                    .desired_width(w),
                                )
                                .changed()
                            {
                                self.assistant.settings.sync_current_provider_key();
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(if self.assistant.show_api_key {
                                            "Hide"
                                        } else {
                                            "Show"
                                        })
                                        .small(),
                                    )
                                    .fill(OBS_PILL_BG)
                                    .stroke(Stroke::new(1.0, OBS_CARD_BORDER))
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .clicked()
                            {
                                self.assistant.show_api_key = !self.assistant.show_api_key;
                            }
                        });

                        // Custom Endpoint (only for Custom provider)
                        if self.assistant.settings.provider == Provider::Custom {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Custom Endpoint")
                                    .small()
                                    .strong()
                                    .color(p.text_muted),
                            );
                            ui.add_space(3.0);
                            ui.add(
                                egui::TextEdit::singleline(
                                    &mut self.assistant.settings.custom_endpoint,
                                )
                                .hint_text(Provider::Custom.default_endpoint())
                                .desired_width((ui.available_width() - 8.0).max(140.0)),
                            );
                        }

                        ui.add_space(8.0);

                        // Detect Models row
                        let prov = self.assistant.settings.provider;
                        let is_fetching = self.assistant.model_fetch.is_some()
                            && self.assistant.model_fetch_provider == Some(prov);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !is_fetching,
                                    egui::Button::new(
                                        RichText::new("Detect Models").size(12.0).color(p.text),
                                    )
                                    .fill(OBS_PILL_BG)
                                    .stroke(Stroke::new(1.0, OBS_CARD_BORDER))
                                    .corner_radius(CornerRadius::same(8)),
                                )
                                .clicked()
                            {
                                *fetch_models_requested = true;
                            }
                            if is_fetching {
                                ui.spinner();
                                ui.label(
                                    RichText::new("Checking API key…")
                                        .small()
                                        .color(p.text_muted),
                                );
                            } else if let Some((st_prov, msg, is_err)) =
                                &self.assistant.model_fetch_status
                            {
                                if *st_prov == prov {
                                    ui.label(
                                        RichText::new(msg)
                                            .small()
                                            .color(if *is_err { OBS_RED } else { OBS_GREEN }),
                                    );
                                }
                            }
                        });

                        ui.add_space(8.0);

                        // Manual Model ID input (always editable)
                        ui.label(
                            RichText::new("Model ID (manual override)")
                                .small()
                                .strong()
                                .color(p.text_muted),
                        );
                        ui.add_space(3.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.assistant.settings.model)
                                .hint_text(self.assistant.settings.provider.default_model())
                                .desired_width((ui.available_width() - 8.0).max(140.0)),
                        );

                        ui.add_space(8.0);

                        // Searchable detected/known models list
                        ui.label(
                            RichText::new("Available Models")
                                .small()
                                .strong()
                                .color(p.text_muted),
                        );
                        ui.add_space(3.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.assistant.model_search)
                                .hint_text("Search models...")
                                .desired_width((ui.available_width() - 8.0).max(140.0)),
                        );
                        ui.add_space(4.0);

                        let filter = self.assistant.model_search.trim().to_ascii_lowercase();
                        let current_model = self.assistant.settings.effective_model().to_string();
                        let detected = self.assistant.discovered_models.get(&prov).cloned();
                        let mut picked_model: Option<String> = None;

                        egui::Frame::new()
                            .fill(OBS_CARD_BG)
                            .stroke(Stroke::new(1.0, OBS_CARD_BORDER))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(6))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt("assistant_settings_models_scroll")
                                    .max_height(150.0)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        let mut shown = 0usize;
                                        if let Some(models) = detected {
                                            for m in &models {
                                                let matches_filter = filter.is_empty()
                                                    || m.id.to_ascii_lowercase().contains(&filter)
                                                    || m.display_name
                                                        .as_deref()
                                                        .map(|d| {
                                                            d.to_ascii_lowercase().contains(&filter)
                                                        })
                                                        .unwrap_or(false);
                                                if !matches_filter {
                                                    continue;
                                                }
                                                shown += 1;
                                                let is_sel = current_model == m.id;
                                                if model_popup_row(
                                                    ui,
                                                    &m.id,
                                                    m.display_name.as_deref(),
                                                    Some(m.available),
                                                    is_sel,
                                                    p,
                                                ) {
                                                    picked_model = Some(m.id.clone());
                                                }
                                            }
                                        } else {
                                            for &id in prov.known_models() {
                                                if !filter.is_empty()
                                                    && !id.to_ascii_lowercase().contains(&filter)
                                                {
                                                    continue;
                                                }
                                                shown += 1;
                                                let is_sel = current_model == id;
                                                if model_popup_row(ui, id, None, None, is_sel, p) {
                                                    picked_model = Some(id.to_string());
                                                }
                                            }
                                        }
                                        if shown == 0 {
                                            ui.label(
                                                RichText::new("No matching models")
                                                    .small()
                                                    .color(p.text_muted),
                                            );
                                        }
                                    });
                            });

                        if let Some(m) = picked_model {
                            self.assistant.settings.model = m;
                        }

                        ui.add_space(10.0);

                        // Behavior options
                        ui.checkbox(
                            &mut self.assistant.settings.include_selection,
                            RichText::new("Include selection context").small(),
                        );

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Temperature").small().color(p.text_muted));
                            ui.add(
                                egui::Slider::new(
                                    &mut self.assistant.settings.temperature,
                                    0.0..=2.0,
                                )
                                .fixed_decimals(2),
                            );
                        });

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Max tool rounds")
                                    .small()
                                    .color(p.text_muted),
                            );
                            ui.add(egui::Slider::new(
                                &mut self.assistant.settings.max_tool_rounds,
                                1..=24,
                            ));
                        });

                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Custom Instructions")
                                .small()
                                .strong()
                                .color(p.text_muted),
                        );
                        ui.add_space(3.0);
                        ui.add(
                            egui::TextEdit::multiline(
                                &mut self.assistant.settings.custom_instructions,
                            )
                            .desired_rows(3)
                            .desired_width((ui.available_width() - 8.0).max(140.0))
                            .hint_text(
                                "Optional extra rules appended to the system prompt…",
                            ),
                        );

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if let Some((msg, is_err)) = &self.assistant.settings_status {
                                ui.label(
                                    RichText::new(msg)
                                        .small()
                                        .color(if *is_err { OBS_RED } else { OBS_GREEN }),
                                );
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Save")
                                                .size(12.5)
                                                .strong()
                                                .color(OBS_SEND_FG),
                                        )
                                        .fill(OBS_SEND_BG)
                                        .corner_radius(CornerRadius::same(14))
                                        .min_size(Vec2::new(72.0, 28.0)),
                                    )
                                    .clicked()
                                {
                                    self.assistant.settings.sync_current_provider_key();
                                    match self.assistant.settings.save() {
                                        Ok(()) => {
                                            self.assistant.settings_status =
                                                Some(("Saved".into(), false));
                                            if !self.assistant.settings.api_key.trim().is_empty()
                                                || self.assistant.settings.provider
                                                    == Provider::Custom
                                            {
                                                *fetch_models_requested = true;
                                            }
                                            if self.assistant.settings.is_configured() {
                                                self.assistant.settings_open = false;
                                            }
                                        }
                                        Err(e) => {
                                            self.assistant.settings_status = Some((e, true));
                                        }
                                    }
                                }
                            });
                        });
                    });
            });
    }
}

fn header_icon_button(
    ui: &mut egui::Ui,
    icon: &str,
    tooltip: &str,
    active: bool,
    enabled: bool,
    p: theme::ThemePalette,
) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), sense);
    if ui.is_rect_visible(rect) {
        let fill = if active {
            p.accent.gamma_multiply(0.24)
        } else if enabled && resp.hovered() {
            OBS_PILL_HOVER
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if active {
            Stroke::new(1.0, p.accent.gamma_multiply(0.60))
        } else if enabled && resp.hovered() {
            Stroke::new(1.0, OBS_CARD_BORDER)
        } else {
            Stroke::NONE
        };
        if fill != Color32::TRANSPARENT || stroke != Stroke::NONE {
            ui.painter().rect(
                rect,
                CornerRadius::same(6),
                fill,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        let icon_col = if !enabled {
            p.text_muted.gamma_multiply(0.45)
        } else if active || resp.hovered() {
            p.text
        } else {
            p.text_muted
        };
        ti::paint(ui.painter(), rect.shrink(5.0), icon, icon_col);
    }
    resp.on_hover_text(tooltip)
}

fn model_popup_row(
    ui: &mut egui::Ui,
    id: &str,
    display_name: Option<&str>,
    available: Option<bool>,
    selected: bool,
    p: theme::ThemePalette,
) -> bool {
    let w = ui.available_width().max(180.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::click());
    let is_unavailable = available == Some(false);

    if ui.is_rect_visible(rect) {
        let fill = if selected {
            p.accent.gamma_multiply(0.22)
        } else if resp.hovered() {
            OBS_PILL_HOVER
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), fill);
        }

        let dot_col = match available {
            Some(true) => OBS_GREEN,
            Some(false) => p.text_muted.gamma_multiply(0.45),
            None => p.text_muted.gamma_multiply(0.70),
        };
        ui.painter()
            .circle_filled(egui::pos2(rect.left() + 9.0, rect.center().y), 3.0, dot_col);

        let text_col = if is_unavailable {
            p.text_muted.gamma_multiply(0.65)
        } else if selected {
            p.text
        } else {
            p.text.gamma_multiply(0.92)
        };

        let right_reserve = if selected {
            22.0
        } else if is_unavailable {
            64.0
        } else {
            10.0
        };
        let max_chars = ((rect.width() - 20.0 - right_reserve) / 6.6)
            .floor()
            .max(10.0) as usize;
        let label = truncate_label(id, max_chars);
        let galley = ui
            .painter()
            .layout_no_wrap(label, FontId::proportional(11.5), text_col);
        ui.painter().galley(
            egui::pos2(rect.left() + 18.0, rect.center().y - galley.size().y * 0.5),
            galley,
            text_col,
        );

        if selected {
            let ck_rect = Rect::from_center_size(
                egui::pos2(rect.right() - 12.0, rect.center().y),
                Vec2::splat(13.0),
            );
            ti::paint(ui.painter(), ck_rect, "check", p.accent);
        } else if is_unavailable {
            let tag = ui.painter().layout_no_wrap(
                "Unavailable".to_string(),
                FontId::proportional(9.5),
                p.text_muted.gamma_multiply(0.6),
            );
            ui.painter().galley(
                egui::pos2(
                    rect.right() - tag.size().x - 6.0,
                    rect.center().y - tag.size().y * 0.5,
                ),
                tag,
                p.text_muted.gamma_multiply(0.6),
            );
        }
    }

    let tip = match (display_name, available) {
        (Some(dn), Some(false)) => format!("{dn} ({id}) — not returned by this API key"),
        (Some(dn), _) => format!("{dn} ({id})"),
        (None, Some(false)) => format!("{id} — not returned by this API key"),
        (None, _) => id.to_string(),
    };
    resp.on_hover_text(tip).clicked()
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars || max_chars <= 1 {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn summarize_tool_call(call: &ToolCallRequest) -> String {
    match call.name.as_str() {
        "create_instance" => {
            let cls = call
                .arguments
                .get("class")
                .and_then(|v| v.as_str())
                .unwrap_or("Instance");
            let parent = call
                .arguments
                .get("parent")
                .and_then(|v| v.as_str())
                .unwrap_or("game");
            format!("Create {cls} in {parent}")
        }
        "set_properties" => {
            let path = call
                .arguments
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("instance");
            format!("Edit properties on {path}")
        }
        "set_source" => {
            let path = call
                .arguments
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("script");
            format!("Write script {path}")
        }
        "delete_instances" => "Delete instances".into(),
        "run_luau" => "Run Luau builder script".into(),
        "get_tree" => {
            let path = call
                .arguments
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("game");
            format!("Inspect tree at {path}")
        }
        "get_properties" => {
            let path = call
                .arguments
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("instance");
            format!("Read properties of {path}")
        }
        "get_source" => {
            let path = call
                .arguments
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("script");
            format!("Read script {path}")
        }
        other => other.to_string(),
    }
}

fn render_message_with_code_blocks(ui: &mut egui::Ui, text: &str, p: theme::ThemePalette) {
    let mut in_code = false;
    let mut buf = String::new();
    let flush = |ui: &mut egui::Ui, is_code: bool, block: &str| {
        let trimmed = block.trim_end_matches('\n');
        if trimmed.is_empty() {
            return;
        }
        if is_code {
            egui::Frame::new()
                .fill(p.canvas)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Copy").clicked() {
                                ui.ctx().copy_text(trimmed.to_string());
                            }
                        });
                    });
                    ui.label(RichText::new(trimmed).monospace().small().color(p.text));
                });
        } else {
            ui.label(RichText::new(trimmed).color(p.text));
        }
    };
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            flush(ui, in_code, &buf);
            buf.clear();
            in_code = !in_code;
        } else {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    flush(ui, in_code, &buf);
}
