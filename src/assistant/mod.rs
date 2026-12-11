//! Built-in dockable AI Assistant panel (Roblox Studio Assistant style).
//!
//! Streams responses from Gemini, OpenAI, Claude, OpenRouter, or any custom
//! OpenAI-compatible endpoint, executes DataModel build/script tools directly
//! in-process via `Editor::mcp_call`, supports collapsible thinking blocks,
//! instant mid-generation Stop, and one-click Undo per AI turn.

pub mod client;
pub mod settings;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use egui::{Color32, CornerRadius, Margin, RichText, Stroke, Vec2};

use crate::app::Editor;
use crate::mcp::{Op, Step};
use crate::studio_ui::theme;

use client::{StreamEvent, StreamHandle, ToolCallRequest, WireMessage, SYSTEM_PROMPT};
use settings::{AssistantSettings, Provider};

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
    show_api_key: bool,
    settings_status: Option<(String, bool)>,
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
            show_api_key: false,
            settings_status: None,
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
    /// Drives active AI Assistant streaming and in-process tool execution every frame.
    pub fn assistant_tick(&mut self, ctx: &egui::Context) {
        self.assistant.ensure_loaded();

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

        if self.assistant.is_busy() {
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
        self.assistant.round_tool_results.push(WireMessage::ToolResult {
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
            self.assistant
                .wire_history
                .push(WireMessage::System(SYSTEM_PROMPT.to_string()));
        }
        let ctx_note = self.build_context_preamble();
        let wire_user = format!("[Studio Context]\n{ctx_note}\n\n[User Request]\n{prompt}");
        self.assistant.wire_history.push(WireMessage::User(wire_user));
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

    /// Renders the dockable Roblox-Studio-style AI Assistant window.
    pub fn assistant_ui(&mut self, ui: &mut egui::Ui) {
        self.assistant.ensure_loaded();
        let p = theme::current();
        let ctx = ui.ctx().clone();
        let mut prompt_to_send: Option<String> = None;
        let mut undo_count_requested: usize = 0;

        // Top header bar
        egui::Frame::new()
            .fill(p.bar)
            .inner_margin(Margin::symmetric(10, 6))
            .stroke(Stroke::new(1.0, p.border))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Assistant")
                            .strong()
                            .size(13.0)
                            .color(p.text),
                    );
                    let model_badge = format!(
                        "{} · {}",
                        self.assistant.settings.provider.label(),
                        self.assistant.settings.effective_model()
                    );
                    ui.label(
                        RichText::new(model_badge)
                            .small()
                            .color(p.text_muted),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let gear_label = if self.assistant.settings_open {
                            "Close Settings"
                        } else {
                            "Settings"
                        };
                        if ui.small_button(gear_label).clicked() {
                            self.assistant.settings_open = !self.assistant.settings_open;
                        }
                        if ui
                            .add_enabled(!self.assistant.messages.is_empty(), egui::Button::new("New Chat").small())
                            .clicked()
                        {
                            self.assistant.clear_chat();
                        }
                    });
                });
            });

        // Inline BYOK Settings drawer
        if self.assistant.settings_open || !self.assistant.settings.is_configured() {
            egui::Frame::new()
                .fill(p.panel)
                .inner_margin(Margin::symmetric(10, 8))
                .stroke(Stroke::new(1.0, p.border))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Provider:").small().color(p.text_muted));
                        let prev = self.assistant.settings.provider;
                        egui::ComboBox::from_id_salt("assistant_provider_combo")
                            .selected_text(self.assistant.settings.provider.label())
                            .show_ui(ui, |ui| {
                                for prov in Provider::ALL {
                                    ui.selectable_value(
                                        &mut self.assistant.settings.provider,
                                        prov,
                                        prov.label(),
                                    );
                                }
                            });
                        if self.assistant.settings.provider != prev {
                            self.assistant.settings.model =
                                self.assistant.settings.provider.default_model().to_string();
                        }
                    });

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("API Key:").small().color(p.text_muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.assistant.settings.api_key)
                                .password(!self.assistant.show_api_key)
                                .hint_text(self.assistant.settings.provider.key_hint())
                                .desired_width(ui.available_width() - 56.0),
                        );
                        if ui
                            .small_button(if self.assistant.show_api_key { "Hide" } else { "Show" })
                            .clicked()
                        {
                            self.assistant.show_api_key = !self.assistant.show_api_key;
                        }
                    });

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Model:").small().color(p.text_muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.assistant.settings.model)
                                .hint_text(self.assistant.settings.provider.default_model())
                                .desired_width(ui.available_width() - 8.0),
                        );
                    });

                    if self.assistant.settings.provider == Provider::Custom {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Endpoint:").small().color(p.text_muted));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.assistant.settings.custom_endpoint)
                                    .hint_text(Provider::Custom.default_endpoint())
                                    .desired_width(ui.available_width() - 8.0),
                            );
                        });
                    }

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.checkbox(
                            &mut self.assistant.settings.include_selection,
                            RichText::new("Include selection context").small(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Save").clicked() {
                                match self.assistant.settings.save() {
                                    Ok(()) => {
                                        self.assistant.settings_status = Some(("Saved".into(), false));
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
                    if let Some((msg, is_err)) = &self.assistant.settings_status {
                        let col = if *is_err {
                            Color32::from_rgb(235, 100, 100)
                        } else {
                            Color32::from_rgb(100, 200, 130)
                        };
                        ui.label(RichText::new(msg).small().color(col));
                    }
                });
        }

        // Reserve bottom space for the composer bar
        let composer_height = 96.0;
        let feed_height = (ui.available_height() - composer_height).max(80.0);

        // Scrollable conversation feed
        egui::ScrollArea::vertical()
            .id_salt("assistant_chat_scroll")
            .max_height(feed_height)
            .auto_shrink([false, false])
            .stick_to_bottom(self.assistant.scroll_to_bottom)
            .show(ui, |ui| {
                ui.add_space(8.0);
                if self.assistant.messages.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(16.0);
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
                        ui.push_id(idx, |ui| {
                            match msg.role {
                                Role::User => {
                                    egui::Frame::new()
                                        .fill(p.accent.gamma_multiply(0.20))
                                        .stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.45)))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            ui.set_width((ui.available_width() - 12.0).max(80.0));
                                            ui.label(RichText::new("You").small().strong().color(p.accent));
                                            ui.label(RichText::new(&msg.text).color(p.text));
                                        });
                                }
                                Role::Assistant => {
                                    egui::Frame::new()
                                        .fill(p.panel)
                                        .stroke(Stroke::new(1.0, p.border))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            ui.set_width((ui.available_width() - 12.0).max(80.0));
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("Assistant").small().strong().color(p.text));
                                                if is_last && busy {
                                                    ui.spinner();
                                                }
                                                if msg.undo_steps > 0 && !(is_last && busy) {
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                        |ui| {
                                                            let label = format!(
                                                                "Undo ({} step{})",
                                                                msg.undo_steps,
                                                                if msg.undo_steps == 1 { "" } else { "s" }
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
                                                    RichText::new("Thinking").small().color(p.text_muted),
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
                                                    ("✗", Color32::from_rgb(235, 100, 100))
                                                } else {
                                                    ("✓", Color32::from_rgb(100, 200, 130))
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
                                                        .color(Color32::from_rgb(235, 100, 100)),
                                                );
                                            }
                                        });
                                }
                            }
                        });
                        ui.add_space(6.0);
                    }
                }
            });
        self.assistant.scroll_to_bottom = false;

        // Bottom composer bar
        ui.separator();
        egui::Frame::new()
            .fill(p.bar)
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let sel_count = self.game.doc.selection.len();
                    if sel_count > 0 {
                        let label = format!("{sel_count} selected");
                        ui.selectable_label(
                            self.assistant.settings.include_selection,
                            RichText::new(label).small(),
                        )
                        .clicked()
                        .then(|| {
                            self.assistant.settings.include_selection =
                                !self.assistant.settings.include_selection;
                        });
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.assistant.is_busy() {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("■ Stop").strong().color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(200, 60, 60)),
                                )
                                .clicked()
                            {
                                self.assistant.stop();
                            }
                        } else if ui
                            .add_enabled(
                                !self.assistant.input.trim().is_empty(),
                                egui::Button::new(
                                    RichText::new("Send").strong().color(Color32::WHITE),
                                )
                                .fill(p.accent),
                            )
                            .clicked()
                        {
                            prompt_to_send = Some(std::mem::take(&mut self.assistant.input));
                        }
                    });
                });
                ui.add_space(4.0);
                let resp = ui.add_sized(
                    Vec2::new(ui.available_width(), 50.0),
                    egui::TextEdit::multiline(&mut self.assistant.input)
                        .hint_text("Ask Assistant to build, edit, or script… (Enter to send, Shift+Enter for newline)")
                        .lock_focus(false),
                );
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
            });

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
}

fn summarize_tool_call(call: &ToolCallRequest) -> String {
    match call.name.as_str() {
        "create_instance" => {
            let cls = call.arguments.get("class").and_then(|v| v.as_str()).unwrap_or("Instance");
            let parent = call.arguments.get("parent").and_then(|v| v.as_str()).unwrap_or("game");
            format!("Create {cls} in {parent}")
        }
        "set_properties" => {
            let path = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or("instance");
            format!("Edit properties on {path}")
        }
        "set_source" => {
            let path = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or("script");
            format!("Write script {path}")
        }
        "delete_instances" => "Delete instances".into(),
        "run_luau" => "Run Luau builder script".into(),
        "get_tree" => {
            let path = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or("game");
            format!("Inspect tree at {path}")
        }
        "get_properties" => {
            let path = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or("instance");
            format!("Read properties of {path}")
        }
        "get_source" => {
            let path = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or("script");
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
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
