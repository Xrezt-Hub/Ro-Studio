//! Streaming LLM HTTP client (OpenAI-compatible SSE + Anthropic Messages SSE)
//! built on `ureq` with instant mid-generation cancellation, tool calling, and
//! live API-key model auto-detection.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use serde_json::{json, Value as J};

use super::settings::{AssistantSettings, Provider};

/// In-process DataModel tools exposed to the built-in Assistant.
pub const ASSISTANT_TOOL_NAMES: &[&str] = &[
    "get_tree",
    "get_properties",
    "get_source",
    "grep_scripts",
    "read_output",
    "get_selection",
    "set_selection",
    "get_camera",
    "create_instance",
    "clone_instance",
    "set_properties",
    "set_source",
    "delete_instances",
    "move_instance",
    "run_luau",
];

pub const SYSTEM_PROMPT: &str = "\
You are the built-in AI Assistant inside Ro-Studio, a Roblox-compatible 3D game editor. \
You can directly inspect and build inside the user's open place using the provided tools.\n\
\n\
Guidelines for building and scripting:\n\
- When building 3D objects, structures, props, or UI hierarchies, prefer writing a clean, self-contained Luau builder script and running it with `run_luau` (target=\"edit\") so multi-part models, CFrames, colors, materials, lights, and scripts are created cleanly in one fast step.\n\
- Wrap multi-part builds inside a named `Model` parented to `workspace`, set `Anchored = true` on static/decorative parts, and place new builds near the editor camera or origin (ground Y = 0) so the user sees them immediately.\n\
- For targeted edits (renaming, tweaking a few properties, reading/updating a script), use `get_tree`, `get_properties`, `get_source`, `set_properties`, `set_source`, `create_instance`, `clone_instance`, `move_instance`, or `delete_instances`.\n\
- Always write idiomatic Roblox Luau (use `task.wait`, `task.spawn`, `Color3.fromRGB`, `Enum.Material.*`, `CFrame.new`, `Vector3.new`).\n\
- Be concise and clear: after making changes, briefly summarize what you built or edited and where it lives in the Explorer.";

#[derive(Clone, Debug)]
pub struct DiscoveredModel {
    pub id: String,
    pub display_name: Option<String>,
    pub available: bool,
}

pub struct ModelFetchHandle {
    pub rx: mpsc::Receiver<Result<Vec<DiscoveredModel>, String>>,
}

#[derive(Clone, Debug)]
pub struct ToolCallRequest {
    pub id: String,
    pub name: String,
    pub arguments: J,
}

#[derive(Clone, Debug)]
pub enum WireMessage {
    System(String),
    User(String),
    Assistant {
        text: String,
        tool_calls: Vec<ToolCallRequest>,
    },
    ToolResult {
        call_id: String,
        name: String,
        content: String,
        is_error: bool,
    },
}

#[derive(Debug)]
pub enum StreamEvent {
    ThinkingDelta(String),
    TextDelta(String),
    ToolCalls(Vec<ToolCallRequest>),
    Done,
    Error(String),
}

pub struct StreamHandle {
    pub rx: mpsc::Receiver<StreamEvent>,
    pub cancel: Arc<AtomicBool>,
}

impl StreamHandle {
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// Builds OpenAI-format tool schemas from `crate::mcp::tools::list()`.
pub fn openai_tool_schemas() -> Vec<J> {
    let mut out = Vec::new();
    for entry in crate::mcp::tools::list() {
        let Some(name) = entry.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        if !ASSISTANT_TOOL_NAMES.contains(&name) {
            continue;
        }
        let desc = entry
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let schema = entry
            .get("inputSchema")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
        out.push(json!({
            "type": "function",
            "function": {
                "name": name,
                "description": desc,
                "parameters": schema,
            }
        }));
    }
    out
}

/// Builds Anthropic-format tool schemas from `crate::mcp::tools::list()`.
pub fn anthropic_tool_schemas() -> Vec<J> {
    let mut out = Vec::new();
    for entry in crate::mcp::tools::list() {
        let Some(name) = entry.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        if !ASSISTANT_TOOL_NAMES.contains(&name) {
            continue;
        }
        let desc = entry
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let schema = entry
            .get("inputSchema")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
        out.push(json!({
            "name": name,
            "description": desc,
            "input_schema": schema,
        }));
    }
    out
}

pub fn spawn_stream(
    settings: AssistantSettings,
    messages: Vec<WireMessage>,
    ctx: egui::Context,
) -> StreamHandle {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = cancel.clone();
    std::thread::Builder::new()
        .name("rostudio-assistant-http".into())
        .spawn(move || {
            let res = match settings.provider {
                Provider::Claude => run_anthropic(&settings, &messages, &tx, &cancel_worker, &ctx),
                _ => run_openai_compat(&settings, &messages, &tx, &cancel_worker, &ctx),
            };
            if let Err(err) = res {
                if !cancel_worker.load(Ordering::Acquire) {
                    let _ = tx.send(StreamEvent::Error(err));
                    ctx.request_repaint();
                }
            }
        })
        .ok();
    StreamHandle { rx, cancel }
}

/// Queries the configured provider's `/models` endpoint on a background thread
/// and cross-checks results against curated known models.
pub fn spawn_fetch_models(settings: AssistantSettings, ctx: egui::Context) -> ModelFetchHandle {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("rostudio-assistant-models".into())
        .spawn(move || {
            let res = fetch_models_blocking(&settings);
            let _ = tx.send(res);
            ctx.request_repaint();
        })
        .ok();
    ModelFetchHandle { rx }
}

fn build_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .http_status_as_error(false)
        .build()
        .into()
}

fn build_models_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(25)))
        .http_status_as_error(false)
        .build()
        .into()
}

fn derive_custom_models_url(custom_endpoint: &str) -> String {
    let trimmed = custom_endpoint.trim();
    let base = if trimmed.is_empty() {
        Provider::Custom.default_endpoint()
    } else {
        trimmed
    };
    if let Some(prefix) = base.strip_suffix("/chat/completions") {
        format!("{prefix}/models")
    } else if let Some(prefix) = base.strip_suffix("/messages") {
        format!("{prefix}/models")
    } else if base.ends_with("/models") {
        base.to_string()
    } else {
        format!("{}/models", base.trim_end_matches('/'))
    }
}

fn is_openai_chat_model(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    lower.starts_with("gpt-")
        || lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
        || lower.starts_with("chatgpt-")
}

fn merge_with_known_models(
    provider: Provider,
    mut fetched: BTreeMap<String, Option<String>>,
    extra_limit: Option<usize>,
) -> Vec<DiscoveredModel> {
    let mut available_known = Vec::new();
    let mut unavailable_known = Vec::new();

    for &known in provider.known_models() {
        if let Some(display_name) = fetched.remove(known) {
            available_known.push(DiscoveredModel {
                id: known.to_string(),
                display_name,
                available: true,
            });
        } else {
            unavailable_known.push(DiscoveredModel {
                id: known.to_string(),
                display_name: None,
                available: false,
            });
        }
    }

    let mut extra_available: Vec<DiscoveredModel> = fetched
        .into_iter()
        .map(|(id, display_name)| DiscoveredModel {
            id,
            display_name,
            available: true,
        })
        .collect();
    if let Some(limit) = extra_limit {
        let cap = limit.saturating_sub(available_known.len());
        extra_available.truncate(cap);
    }

    let mut out =
        Vec::with_capacity(available_known.len() + extra_available.len() + unavailable_known.len());
    out.extend(available_known);
    out.extend(extra_available);
    out.extend(unavailable_known);
    out
}

fn fetch_models_blocking(settings: &AssistantSettings) -> Result<Vec<DiscoveredModel>, String> {
    let agent = build_models_agent();
    let key = settings.api_key.trim();

    if settings.provider != Provider::Custom && key.is_empty() {
        return Err(format!(
            "Enter a {} API key first.",
            settings.provider.label()
        ));
    }

    let mut resp = match settings.provider {
        Provider::Gemini => {
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models?key={key}"
            );
            agent
                .get(&url)
                .header("Accept", "application/json")
                .call()
                .map_err(|e| format!("Failed to reach Gemini API: {e}"))?
        }
        Provider::OpenAi => agent
            .get("https://api.openai.com/v1/models")
            .header("Accept", "application/json")
            .header("Authorization", &format!("Bearer {key}"))
            .call()
            .map_err(|e| format!("Failed to reach OpenAI API: {e}"))?,
        Provider::Claude => agent
            .get("https://api.anthropic.com/v1/models")
            .header("Accept", "application/json")
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
            .call()
            .map_err(|e| format!("Failed to reach Anthropic API: {e}"))?,
        Provider::OpenRouter => agent
            .get("https://openrouter.ai/api/v1/models")
            .header("Accept", "application/json")
            .header("Authorization", &format!("Bearer {key}"))
            .call()
            .map_err(|e| format!("Failed to reach OpenRouter API: {e}"))?,
        Provider::Custom => {
            let url = derive_custom_models_url(&settings.custom_endpoint);
            let mut req = agent.get(&url).header("Accept", "application/json");
            if !key.is_empty() {
                req = req.header("Authorization", &format!("Bearer {key}"));
            }
            req.call()
                .map_err(|e| format!("Failed to reach custom /models endpoint: {e}"))?
        }
    };

    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed to read models response: {e}"))?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}: {}", summarize_api_error(&body)));
    }

    let val: J =
        serde_json::from_str(&body).map_err(|e| format!("Invalid JSON from models API: {e}"))?;

    let mut fetched: BTreeMap<String, Option<String>> = BTreeMap::new();

    match settings.provider {
        Provider::Gemini => {
            if let Some(arr) = val.get("models").and_then(|m| m.as_array()) {
                for item in arr {
                    let supports_gen = item
                        .get("supportedGenerationMethods")
                        .and_then(|m| m.as_array())
                        .map(|methods| {
                            methods
                                .iter()
                                .any(|v| v.as_str() == Some("generateContent"))
                        })
                        .unwrap_or(false);
                    if !supports_gen {
                        continue;
                    }
                    let Some(raw_name) = item.get("name").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let id = raw_name.strip_prefix("models/").unwrap_or(raw_name).trim();
                    if id.is_empty() {
                        continue;
                    }
                    let display_name = item
                        .get("displayName")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    fetched.insert(id.to_string(), display_name);
                }
            }
            Ok(merge_with_known_models(Provider::Gemini, fetched, None))
        }
        Provider::OpenAi => {
            if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
                for item in arr {
                    let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let id = id.trim();
                    if is_openai_chat_model(id) {
                        fetched.insert(id.to_string(), None);
                    }
                }
            }
            Ok(merge_with_known_models(Provider::OpenAi, fetched, None))
        }
        Provider::Claude => {
            if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
                for item in arr {
                    let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let id = id.trim();
                    if id.is_empty() {
                        continue;
                    }
                    let display_name = item
                        .get("display_name")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    fetched.insert(id.to_string(), display_name);
                }
            }
            Ok(merge_with_known_models(Provider::Claude, fetched, None))
        }
        Provider::OpenRouter => {
            if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
                for item in arr {
                    let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let id = id.trim();
                    if id.is_empty() {
                        continue;
                    }
                    let display_name = item
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    fetched.insert(id.to_string(), display_name);
                }
            }
            Ok(merge_with_known_models(
                Provider::OpenRouter,
                fetched,
                Some(200),
            ))
        }
        Provider::Custom => {
            if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
                for item in arr {
                    let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let id = id.trim();
                    if id.is_empty() {
                        continue;
                    }
                    let display_name = item
                        .get("display_name")
                        .or_else(|| item.get("name"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    fetched.insert(id.to_string(), display_name);
                }
            }
            Ok(merge_with_known_models(Provider::Custom, fetched, Some(200)))
        }
    }
}

/// Splits inline `<think>...</think>` tags out of plain text deltas.
struct ThinkTagSplitter {
    in_think: bool,
    pending: String,
}

impl ThinkTagSplitter {
    fn new() -> Self {
        Self {
            in_think: false,
            pending: String::new(),
        }
    }

    fn push(&mut self, chunk: &str, mut emit: impl FnMut(bool, String)) {
        self.pending.push_str(chunk);
        loop {
            if !self.in_think {
                if let Some(pos) = self.pending.find("<think>") {
                    if pos > 0 {
                        emit(false, self.pending[..pos].to_string());
                    }
                    self.pending.drain(..pos + "<think>".len());
                    self.in_think = true;
                } else {
                    let keep = partial_tag_suffix(&self.pending, "<think>");
                    let flush_len = self.pending.len().saturating_sub(keep);
                    if flush_len > 0 {
                        emit(false, self.pending[..flush_len].to_string());
                        self.pending.drain(..flush_len);
                    }
                    break;
                }
            } else if let Some(pos) = self.pending.find("</think>") {
                if pos > 0 {
                    emit(true, self.pending[..pos].to_string());
                }
                self.pending.drain(..pos + "</think>".len());
                self.in_think = false;
            } else {
                let keep = partial_tag_suffix(&self.pending, "</think>");
                let flush_len = self.pending.len().saturating_sub(keep);
                if flush_len > 0 {
                    emit(true, self.pending[..flush_len].to_string());
                    self.pending.drain(..flush_len);
                }
                break;
            }
        }
    }

    fn finish(&mut self, mut emit: impl FnMut(bool, String)) {
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            emit(self.in_think, rest);
        }
    }
}

fn partial_tag_suffix(s: &str, tag: &str) -> usize {
    let max_k = s.len().min(tag.len().saturating_sub(1));
    for k in (1..=max_k).rev() {
        if s.is_char_boundary(s.len() - k) && tag.starts_with(&s[s.len() - k..]) {
            return k;
        }
    }
    0
}

fn wire_to_openai_messages(messages: &[WireMessage]) -> Vec<J> {
    let mut out = Vec::with_capacity(messages.len());
    for m in messages {
        match m {
            WireMessage::System(s) => out.push(json!({ "role": "system", "content": s })),
            WireMessage::User(s) => out.push(json!({ "role": "user", "content": s })),
            WireMessage::Assistant { text, tool_calls } => {
                let mut obj = serde_json::Map::new();
                obj.insert("role".into(), json!("assistant"));
                if !text.is_empty() || tool_calls.is_empty() {
                    obj.insert("content".into(), json!(text));
                } else {
                    obj.insert("content".into(), J::Null);
                }
                if !tool_calls.is_empty() {
                    let calls: Vec<J> = tool_calls
                        .iter()
                        .map(|tc| {
                            json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": tc.arguments.to_string(),
                                }
                            })
                        })
                        .collect();
                    obj.insert("tool_calls".into(), J::Array(calls));
                }
                out.push(J::Object(obj));
            }
            WireMessage::ToolResult {
                call_id,
                name,
                content,
                ..
            } => {
                out.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "name": name,
                    "content": content,
                }));
            }
        }
    }
    out
}

fn build_openai_compat_body(
    settings: &AssistantSettings,
    model: &str,
    messages: &[WireMessage],
    include_tools: bool,
) -> J {
    let mut body = json!({
        "model": model,
        "messages": wire_to_openai_messages(messages),
        "stream": true,
    });
    if include_tools {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("tools".into(), json!(openai_tool_schemas()));
            obj.insert("tool_choice".into(), json!("auto"));
        }
    }
    if settings.provider == Provider::OpenRouter
        && model.ends_with(":free")
        && model != "openrouter/free"
    {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("models".into(), json!([model, "openrouter/free"]));
        }
    }
    let is_openai_reasoning = settings.provider == Provider::OpenAi
        && (model.starts_with("o1") || model.starts_with("o3") || model.starts_with("o4"));
    if !is_openai_reasoning {
        if let Some(obj) = body.as_object_mut() {
            obj.insert(
                "temperature".into(),
                json!(settings.temperature.clamp(0.0, 2.0)),
            );
        }
    }
    body
}

fn run_openai_compat(
    settings: &AssistantSettings,
    messages: &[WireMessage],
    tx: &mpsc::Sender<StreamEvent>,
    cancel: &AtomicBool,
    ctx: &egui::Context,
) -> Result<(), String> {
    let agent = build_agent();
    let endpoint = settings.endpoint();
    let model = settings.effective_model();
    let mut body = build_openai_compat_body(settings, &model, messages, true);

    let send_once = |payload: &J| -> Result<ureq::http::Response<ureq::Body>, String> {
        let mut req = agent
            .post(&endpoint)
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream");
        let key = settings.api_key.trim();
        if !key.is_empty() {
            req = req.header("Authorization", &format!("Bearer {key}"));
        }
        if settings.provider == Provider::OpenRouter {
            req = req
                .header("HTTP-Referer", "https://github.com/ro-stud/Ro-Studio")
                .header("X-Title", "Ro-Studio Assistant");
        }
        req.send_json(payload)
            .map_err(|e| format!("Request failed: {e}"))
    };

    let mut resp = send_once(&body)?;
    let mut status = resp.status().as_u16();

    // OpenRouter upstream free-tier pools (e.g. Google AI Studio for gemma-4-31b-it:free)
    // frequently return HTTP 429/503 or reject tool schemas on certain free endpoints.
    // Automatically retry once with `openrouter/free` (and without tools if the endpoint
    // explicitly rejects tool use) so chat stays responsive instead of dead-ending.
    if !(200..300).contains(&status) && !cancel.load(Ordering::Acquire) {
        let mut err_body = resp.body_mut().read_to_string().unwrap_or_default();
        let is_openrouter = settings.provider == Provider::OpenRouter;
        let err_lower = err_body.to_ascii_lowercase();
        let tool_unsupported = matches!(status, 400 | 404 | 422)
            && (err_lower.contains("tool") || err_lower.contains("function"));

        if tool_unsupported {
            body = build_openai_compat_body(settings, &model, messages, false);
            resp = send_once(&body)?;
            status = resp.status().as_u16();
            if !(200..300).contains(&status) {
                err_body = resp.body_mut().read_to_string().unwrap_or_default();
            }
        } else if matches!(status, 429 | 502 | 503) {
            std::thread::sleep(Duration::from_millis(800));
            if !cancel.load(Ordering::Acquire) {
                if is_openrouter && model != "openrouter/free" && model.ends_with(":free") {
                    body = build_openai_compat_body(settings, "openrouter/free", messages, true);
                }
                resp = send_once(&body)?;
                status = resp.status().as_u16();
                if !(200..300).contains(&status) {
                    err_body = resp.body_mut().read_to_string().unwrap_or_default();
                }
            }
        }

        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}: {}", summarize_api_error(&err_body)));
        }
    }

    let reader = BufReader::new(resp.into_body().into_reader());
    let mut splitter = ThinkTagSplitter::new();
    let mut accum_calls: BTreeMap<usize, (String, String, String)> = BTreeMap::new();

    for line_res in reader.lines() {
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let line = match line_res {
            Ok(l) => l,
            Err(e) => {
                if cancel.load(Ordering::Acquire) {
                    return Ok(());
                }
                return Err(format!("Stream read error: {e}"));
            }
        };
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data == "[DONE]" {
            break;
        }
        if data.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<J>(data) else {
            continue;
        };
        if let Some(err) = val.get("error") {
            return Err(extract_error_object_message(err)
                .unwrap_or_else(|| "Unknown provider error".to_string()));
        }
        let Some(choice) = val.get("choices").and_then(|c| c.get(0)) else {
            continue;
        };
        let Some(delta) = choice.get("delta") else {
            continue;
        };

        for rk in ["reasoning_content", "reasoning"] {
            if let Some(r) = delta.get(rk).and_then(|v| v.as_str()) {
                if !r.is_empty() {
                    let _ = tx.send(StreamEvent::ThinkingDelta(r.to_string()));
                    ctx.request_repaint();
                }
            }
        }
        if let Some(c) = delta.get("content").and_then(|v| v.as_str()) {
            if !c.is_empty() {
                splitter.push(c, |is_think, piece| {
                    let ev = if is_think {
                        StreamEvent::ThinkingDelta(piece)
                    } else {
                        StreamEvent::TextDelta(piece)
                    };
                    let _ = tx.send(ev);
                    ctx.request_repaint();
                });
            }
        }
        if let Some(tcs) = delta.get("tool_calls").and_then(|v| v.as_array()) {
            for tc in tcs {
                let idx = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let entry = accum_calls.entry(idx).or_default();
                if let Some(id) = tc.get("id").and_then(|v| v.as_str()) {
                    if !id.is_empty() {
                        entry.0 = id.to_string();
                    }
                }
                if let Some(func) = tc.get("function") {
                    if let Some(name) = func.get("name").and_then(|v| v.as_str()) {
                        entry.1.push_str(name);
                    }
                    if let Some(args) = func.get("arguments").and_then(|v| v.as_str()) {
                        entry.2.push_str(args);
                    }
                }
            }
        }
    }

    splitter.finish(|is_think, piece| {
        let ev = if is_think {
            StreamEvent::ThinkingDelta(piece)
        } else {
            StreamEvent::TextDelta(piece)
        };
        let _ = tx.send(ev);
    });

    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }

    if !accum_calls.is_empty() {
        let calls = accum_calls
            .into_iter()
            .enumerate()
            .map(|(n, (_, (id, name, raw_args)))| {
                let id = if id.is_empty() {
                    format!("call_{n}")
                } else {
                    id
                };
                let arguments = serde_json::from_str::<J>(&raw_args).unwrap_or_else(|_| json!({}));
                ToolCallRequest {
                    id,
                    name,
                    arguments,
                }
            })
            .collect();
        let _ = tx.send(StreamEvent::ToolCalls(calls));
    } else {
        let _ = tx.send(StreamEvent::Done);
    }
    ctx.request_repaint();
    Ok(())
}

fn wire_to_anthropic(messages: &[WireMessage]) -> (String, Vec<J>) {
    let mut system_parts = Vec::new();
    let mut out: Vec<J> = Vec::new();
    for m in messages {
        match m {
            WireMessage::System(s) => system_parts.push(s.as_str()),
            WireMessage::User(s) => out.push(json!({ "role": "user", "content": s })),
            WireMessage::Assistant { text, tool_calls } => {
                let mut blocks = Vec::new();
                if !text.is_empty() {
                    blocks.push(json!({ "type": "text", "text": text }));
                }
                for tc in tool_calls {
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": tc.id,
                        "name": tc.name,
                        "input": tc.arguments,
                    }));
                }
                if blocks.is_empty() {
                    blocks.push(json!({ "type": "text", "text": "" }));
                }
                out.push(json!({ "role": "assistant", "content": blocks }));
            }
            WireMessage::ToolResult {
                call_id,
                content,
                is_error,
                ..
            } => {
                let block = json!({
                    "type": "tool_result",
                    "tool_use_id": call_id,
                    "content": content,
                    "is_error": is_error,
                });
                // Merge consecutive tool_result messages into one user turn for Anthropic.
                let merged = if let Some(last) = out.last_mut() {
                    if last.get("role").and_then(|r| r.as_str()) == Some("user") {
                        if let Some(arr) = last.get_mut("content").and_then(|c| c.as_array_mut()) {
                            if arr
                                .first()
                                .and_then(|b| b.get("type"))
                                .and_then(|t| t.as_str())
                                == Some("tool_result")
                            {
                                arr.push(block.clone());
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                if !merged {
                    out.push(json!({ "role": "user", "content": [block] }));
                }
            }
        }
    }
    (system_parts.join("\n\n"), out)
}

fn run_anthropic(
    settings: &AssistantSettings,
    messages: &[WireMessage],
    tx: &mpsc::Sender<StreamEvent>,
    cancel: &AtomicBool,
    ctx: &egui::Context,
) -> Result<(), String> {
    let agent = build_agent();
    let (system, msgs) = wire_to_anthropic(messages);
    let body = json!({
        "model": settings.effective_model(),
        "max_tokens": 4096,
        "temperature": settings.temperature.clamp(0.0, 1.0),
        "system": system,
        "messages": msgs,
        "tools": anthropic_tool_schemas(),
        "stream": true,
    });

    let mut resp = agent
        .post(&settings.endpoint())
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream")
        .header("x-api-key", settings.api_key.trim())
        .header("anthropic-version", "2023-06-01")
        .send_json(&body)
        .map_err(|e| format!("Request failed: {e}"))?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let err_body = resp.body_mut().read_to_string().unwrap_or_default();
        return Err(format!("HTTP {status}: {}", summarize_api_error(&err_body)));
    }

    let reader = BufReader::new(resp.into_body().into_reader());
    let mut accum_calls: BTreeMap<usize, (String, String, String)> = BTreeMap::new();

    for line_res in reader.lines() {
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let line = match line_res {
            Ok(l) => l,
            Err(e) => {
                if cancel.load(Ordering::Acquire) {
                    return Ok(());
                }
                return Err(format!("Stream read error: {e}"));
            }
        };
        let Some(data) = line.trim().strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<J>(data) else {
            continue;
        };
        match val.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "content_block_start" => {
                let idx = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                if let Some(cb) = val.get("content_block") {
                    if cb.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                        let id = cb
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let name = cb
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        accum_calls.insert(idx, (id, name, String::new()));
                    }
                }
            }
            "content_block_delta" => {
                let idx = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                if let Some(delta) = val.get("delta") {
                    match delta.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                        "thinking_delta" => {
                            if let Some(t) = delta.get("thinking").and_then(|v| v.as_str()) {
                                let _ = tx.send(StreamEvent::ThinkingDelta(t.to_string()));
                                ctx.request_repaint();
                            }
                        }
                        "text_delta" => {
                            if let Some(t) = delta.get("text").and_then(|v| v.as_str()) {
                                let _ = tx.send(StreamEvent::TextDelta(t.to_string()));
                                ctx.request_repaint();
                            }
                        }
                        "input_json_delta" => {
                            if let Some(part) = delta.get("partial_json").and_then(|v| v.as_str()) {
                                if let Some(entry) = accum_calls.get_mut(&idx) {
                                    entry.2.push_str(part);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "error" => {
                let msg = val
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                    .unwrap_or("Anthropic stream error");
                return Err(msg.to_string());
            }
            "message_stop" => break,
            _ => {}
        }
    }

    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }
    if !accum_calls.is_empty() {
        let calls = accum_calls
            .into_iter()
            .enumerate()
            .map(|(n, (_, (id, name, raw_args)))| {
                let id = if id.is_empty() {
                    format!("toolu_{n}")
                } else {
                    id
                };
                let arguments = serde_json::from_str::<J>(&raw_args).unwrap_or_else(|_| json!({}));
                ToolCallRequest {
                    id,
                    name,
                    arguments,
                }
            })
            .collect();
        let _ = tx.send(StreamEvent::ToolCalls(calls));
    } else {
        let _ = tx.send(StreamEvent::Done);
    }
    ctx.request_repaint();
    Ok(())
}

fn extract_error_object_message(err: &J) -> Option<String> {
    let raw = err
        .get("metadata")
        .and_then(|m| m.get("raw"))
        .and_then(|r| r.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let msg = err
        .get("message")
        .and_then(|m| m.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (msg, raw) {
        (Some(m), Some(r)) if m.eq_ignore_ascii_case("Provider returned error") => {
            Some(r.chars().take(240).collect())
        }
        (Some(m), Some(r)) if !m.contains(r) => {
            Some(format!("{m} — {}", r.chars().take(180).collect::<String>()))
        }
        (Some(m), _) => Some(m.chars().take(240).collect()),
        (None, Some(r)) => Some(r.chars().take(240).collect()),
        (None, None) => None,
    }
}

fn summarize_api_error(body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<J>(body) {
        if let Some(err) = val.get("error") {
            if let Some(msg) = extract_error_object_message(err) {
                return msg;
            }
        }
        if let Some(msg) = val.get("message").and_then(|m| m.as_str()) {
            return msg.to_string();
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "Empty error response".into()
    } else {
        trimmed.chars().take(240).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn think_tag_splitter_handles_split_chunks() {
        let mut s = ThinkTagSplitter::new();
        let mut thinking = String::new();
        let mut text = String::new();
        for chunk in ["Hel", "lo <thi", "nk>plan ", "parts</th", "ink> done!"] {
            s.push(chunk, |is_t, p| {
                if is_t {
                    thinking.push_str(&p);
                } else {
                    text.push_str(&p);
                }
            });
        }
        s.finish(|is_t, p| {
            if is_t {
                thinking.push_str(&p);
            } else {
                text.push_str(&p);
            }
        });
        assert_eq!(thinking, "plan parts");
        assert_eq!(text, "Hello  done!");
    }

    #[test]
    fn custom_models_url_derivation() {
        assert_eq!(
            derive_custom_models_url("http://127.0.0.1:11434/v1/chat/completions"),
            "http://127.0.0.1:11434/v1/models"
        );
        assert_eq!(
            derive_custom_models_url("http://localhost:8000/v1/"),
            "http://localhost:8000/v1/models"
        );
    }

    #[test]
    fn merge_models_marks_available_and_unavailable() {
        let mut fetched = BTreeMap::new();
        fetched.insert("gemini-2.5-flash".to_string(), Some("Gemini 2.5 Flash".into()));
        fetched.insert("gemini-experimental".to_string(), None);
        let merged = merge_with_known_models(Provider::Gemini, fetched, None);
        assert!(merged.iter().any(|m| m.id == "gemini-2.5-flash" && m.available));
        assert!(merged.iter().any(|m| m.id == "gemini-experimental" && m.available));
        assert!(merged.iter().any(|m| m.id == "gemini-2.5-pro" && !m.available));
    }

    #[test]
    fn summarize_api_error_surfaces_openrouter_metadata_raw() {
        let body = r#"{"error":{"message":"Provider returned error","code":429,"metadata":{"raw":"google/gemma-4-31b-it:free is temporarily rate-limited upstream."}}}"#;
        let out = summarize_api_error(body);
        assert!(out.contains("temporarily rate-limited upstream"), "got: {out}");
    }

    #[test]
    fn openrouter_free_model_adds_auto_fallback_chain() {
        let mut s = AssistantSettings::default();
        s.provider = Provider::OpenRouter;
        let body = build_openai_compat_body(&s, "google/gemma-4-31b-it:free", &[], true);
        let models = body
            .get("models")
            .and_then(|v| v.as_array())
            .expect("models fallback array");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].as_str(), Some("google/gemma-4-31b-it:free"));
        assert_eq!(models[1].as_str(), Some("openrouter/free"));
    }
}
