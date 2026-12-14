//! The REST matchmaker for a Team Create join (docs/TEAMCREATE.md §3).
//!
//! The call order is: `GetCanCollaborate` (with a
//! `robloxctx-authenticated-userid` header), then `POST
//! gamejoin.roblox.com/v1/team-create {gameJoinAttemptId, placeId}`, polled
//! until ready, yielding a join script.
//!
//! **Every call here changes server state** (it can start an RCC server), so
//! callers explicitly request a live join. [`Matchmaker::join`] requires
//! [`LiveJoinConsent`]; the live-session entry point supplies it for that request.

use crate::error::{NetError, Result};
use crate::joinscript::JoinScript;
use rostudio_account::Session;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// `POST gamejoin.roblox.com/v1/team-create` — the matchmaker.
pub const GAMEJOIN_TEAM_CREATE: &str = "https://gamejoin.roblox.com/v1/team-create";
/// `POST .../team-create-service/v1/GetCanCollaborate`. Needs a
/// `robloxctx-authenticated-userid` header, supplied by the matchmaker.
pub const CAN_COLLABORATE: &str =
    "https://apis.roblox.com/team-create-service/v1/GetCanCollaborate";

/// The matchmaker request body (`TeamCreateRequest`). Only the two required
/// fields; the optional ones (gamerTag, joinOrigin, …) are omitted.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TeamCreateRequest {
    #[serde(rename = "gameJoinAttemptId")]
    pub game_join_attempt_id: String,
    #[serde(rename = "placeId")]
    pub place_id: u64,
}

impl TeamCreateRequest {
    pub fn new(place_id: u64, game_join_attempt_id: impl Into<String>) -> Self {
        TeamCreateRequest {
            game_join_attempt_id: game_join_attempt_id.into(),
            place_id,
        }
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("TeamCreateRequest serializes")
    }
}

/// Matchmaker response (`GameJoinResponse`). Codes `0`, `1`, and `22` indicate
/// pending server allocation/loading; `2` indicates ready. Either an inline
/// `joinScript` or a `joinScriptUrl` carries the session join parameters.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct GameJoinResponse {
    #[serde(default, rename = "status", alias = "Status")]
    pub status: Option<i64>,
    #[serde(default, rename = "message", alias = "Message")]
    pub message: Option<String>,
    #[serde(default, rename = "jobId", alias = "JobId")]
    pub job_id: Option<String>,
    #[serde(
        default,
        rename = "authenticationTicket",
        alias = "AuthenticationTicket"
    )]
    pub authentication_ticket: Option<String>,
    #[serde(
        default,
        rename = "joinScript",
        alias = "settings",
        alias = "JoinScript",
        alias = "Settings"
    )]
    pub join_script: Option<serde_json::Value>,
    #[serde(default, rename = "joinScriptUrl", alias = "JoinScriptUrl")]
    pub join_script_url: Option<String>,
    #[serde(default, rename = "queuePosition", alias = "QueuePosition")]
    pub queue_position: Option<i64>,
    #[serde(default, rename = "statusData", alias = "StatusData")]
    pub status_data: Option<serde_json::Value>,
}

impl GameJoinResponse {
    fn has_inline_join_script(&self) -> bool {
        match &self.join_script {
            Some(serde_json::Value::String(text)) => !text.trim().is_empty(),
            Some(serde_json::Value::Object(obj)) => !obj.is_empty(),
            _ => false,
        }
    }

    fn trimmed_join_url(&self) -> Option<&str> {
        self.join_script_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// True when either an inline `joinScript` or a non-empty `joinScriptUrl`
    /// is present.
    pub fn has_join_payload(&self) -> bool {
        self.has_inline_join_script() || self.trimmed_join_url().is_some()
    }

    /// True once a usable join payload has arrived, independent of `status`.
    pub fn is_ready(&self) -> bool {
        self.has_join_payload()
    }

    pub fn is_waiting(&self) -> bool {
        !self.is_ready() && matches!(self.status, Some(0 | 1 | 22))
    }

    /// True when `jobId` holds a real (non-empty, non-nil-GUID) server ID.
    pub fn has_allocated_job(&self) -> bool {
        self.job_id.as_deref().map(str::trim).is_some_and(|raw| {
            !raw.is_empty() && raw.bytes().any(|b| b != b'0' && b != b'-')
        })
    }

    /// True when a non-blank `authenticationTicket` field was included.
    pub fn has_authentication_ticket(&self) -> bool {
        self.authentication_ticket
            .as_deref()
            .is_some_and(|tok| !tok.trim().is_empty())
    }

    /// Redacted, bounded summary extracted from `statusData`, if any.
    pub fn status_data_summary(&self) -> Option<String> {
        self.status_data.as_ref().and_then(redact_status_data)
    }

    /// Parse the inner join script, if present inline.
    pub fn parse_join_script(&self) -> Result<JoinScript> {
        let v = self
            .join_script
            .as_ref()
            .ok_or_else(|| NetError::JoinScript("no inline joinScript".into()))?;
        // The joinScript can be an object or a JSON string holding an object.
        let text = match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        JoinScript::parse(&text).map_err(NetError::JoinScript)
    }
}

/// `GetCanCollaborate` request body.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CanCollaborateRequest {
    #[serde(rename = "universeId")]
    pub universe_id: u64,
}

impl CanCollaborateRequest {
    pub fn to_json(universe_id: u64) -> String {
        serde_json::to_string(&CanCollaborateRequest { universe_id })
            .expect("CanCollaborateRequest serializes")
    }
}

/// A capability token proving the caller means to open a live session (which
/// can start an RCC server). Construct it only at a real user action.
pub struct LiveJoinConsent(());
impl LiveJoinConsent {
    /// The caller affirms the user asked to join this live Team Create
    /// session and understands it contacts Roblox and may start a server.
    pub fn user_requested_live_join() -> Self {
        LiveJoinConsent(())
    }
}

/// Polling budget: Studio uses `FIntStudioTeamCreateGamejoinRequestTimeoutMs`
/// = 10000 per attempt (docs/TEAMCREATE.md §3.3).
#[derive(Debug, Clone, Copy)]
pub struct PollBudget {
    pub attempts: u32,
    pub delay_ms: u64,
}
impl Default for PollBudget {
    fn default() -> Self {
        PollBudget {
            // Cold Team Create instances frequently take 30-60 s to initialize;
            // allow up to ~120 s of total polling.
            attempts: 80,
            delay_ms: 1500,
        }
    }
}

/// Matchmaker client bound to an authenticated [`Session`].
pub struct Matchmaker<'a> {
    session: &'a Session,
}

/// `POST gamejoin.roblox.com/v1/team-create-preemptive`: optional server
/// warm-up endpoint (omitted prior to `/v1/team-create` so attempt IDs do not
/// collide).
pub const GAMEJOIN_TEAM_CREATE_PREEMPTIVE: &str =
    "https://gamejoin.roblox.com/v1/team-create-preemptive";

/// The matchmaker result: parsed [`JoinScript`] plus its raw JSON (redacted),
/// which the live-session client keeps in memory for the transport handshake.
pub struct JoinResult {
    pub join: JoinScript,
    pub raw: crate::Redacted,
}

const TOTAL_POLL_WINDOW: Duration = Duration::from_secs(120);
const PER_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const ATTEMPT_ROTATION_THRESHOLD: Duration = Duration::from_secs(60);
const CANCEL_SLEEP_SLICE: Duration = Duration::from_millis(100);

fn build_studio_headers(
    user_id: u64,
    universe_id: u64,
    place_id: Option<u64>,
) -> Vec<(&'static str, String)> {
    let mut out = Vec::with_capacity(5);
    out.push(("robloxctx-authenticated-userid", user_id.to_string()));
    // gamejoin answers a browser user agent with HTTP 500
    // InternalServerError [verified: live 2026-11-05].
    out.push(("User-Agent", "RobloxStudio/WinInet".to_owned()));
    out.push(("Accept", "application/json".to_owned()));
    if let Some(pid) = place_id.filter(|&p| p > 0) {
        out.push(("Roblox-Place-Id", pid.to_string()));
    }
    if universe_id > 0 {
        out.push(("Roblox-Universe-Id", universe_id.to_string()));
    }
    out
}

fn sleep_until_or_cancel(duration: Duration, cancel: &AtomicBool) -> bool {
    let deadline = Instant::now() + duration;
    loop {
        if cancel.load(Ordering::Acquire) {
            return true;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(left.min(CANCEL_SLEEP_SLICE));
    }
}

fn sorted_top_level_keys(raw_json: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(raw_json).ok()?;
    let obj = parsed.as_object()?;
    let mut names: Vec<&str> = obj.keys().map(String::as_str).collect();
    names.sort_unstable();
    Some(names.join(","))
}

impl<'a> Matchmaker<'a> {
    pub fn new(session: &'a Session) -> Self {
        Matchmaker { session }
    }

    fn post_json_with_headers(
        &self,
        url: &str,
        body: &str,
        universe_id: u64,
        place_id: Option<u64>,
        timeout: Duration,
    ) -> Result<(u16, String)> {
        let header_pairs = build_studio_headers(self.session.profile.id, universe_id, place_id);
        let refs: Vec<(&str, &str)> = header_pairs
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect();
        Ok(self.session.post_csrf_with_timeout(
            url,
            "application/json",
            body.as_bytes(),
            &refs,
            Some(timeout),
        )?)
    }

    fn fetch_join_url(
        &self,
        url: &str,
        universe_id: u64,
        place_id: u64,
        poll_num: u32,
        cancel: &AtomicBool,
        diag: Option<&crate::live::DiagLog>,
    ) -> Result<JoinResult> {
        if cancel.load(Ordering::Acquire) {
            return Err(NetError::Other("Cancelled".into()));
        }
        let redacted_url = url.split('?').next().unwrap_or(url);
        let t0 = Instant::now();
        if let Some(d) = diag {
            d.log_line(format!(
                "Matchmaker #{poll_num}: GET joinScriptUrl {redacted_url}"
            ));
        }
        let header_pairs =
            build_studio_headers(self.session.profile.id, universe_id, Some(place_id));
        let refs: Vec<(&str, &str)> = header_pairs
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect();
        let (code, body) = self.session.get_with_headers(url, &refs).map_err(|err| {
            if let Some(d) = diag {
                d.log_line(format!(
                    "Matchmaker #{poll_num}: joinScriptUrl error ({}ms): {err}",
                    t0.elapsed().as_millis()
                ));
            }
            err
        })?;
        let elapsed_ms = t0.elapsed().as_millis();
        if cancel.load(Ordering::Acquire) {
            return Err(NetError::Other("Cancelled".into()));
        }
        if code != 200 {
            if let Some(d) = diag {
                d.log_line(format!(
                    "Matchmaker #{poll_num}: joinScriptUrl HTTP {code} ({elapsed_ms}ms)"
                ));
            }
            return Err(NetError::JoinScript(format!(
                "joinScriptUrl returned HTTP {code}"
            )));
        }
        let join = JoinScript::parse(&body).map_err(|err| {
            if let Some(d) = diag {
                d.log_line(format!(
                    "Matchmaker #{poll_num}: joinScriptUrl parse error ({elapsed_ms}ms): {err}"
                ));
            }
            NetError::JoinScript(err)
        })?;
        if let Some(d) = diag {
            d.log_line(format!(
                "Matchmaker #{poll_num}: joinScriptUrl ready ({elapsed_ms}ms)"
            ));
        }
        Ok(JoinResult {
            join,
            raw: crate::Redacted::new(body),
        })
    }

    /// `GetCanCollaborate` for a universe. Read-only on Roblox's side.
    pub fn can_collaborate(&self, universe_id: u64) -> Result<()> {
        let (status, text) = self.post_json_with_headers(
            CAN_COLLABORATE,
            &CanCollaborateRequest::to_json(universe_id),
            universe_id,
            None,
            PER_REQUEST_TIMEOUT,
        )?;
        if status != 200 {
            return Err(NetError::Http {
                what: "GetCanCollaborate".into(),
                status,
            });
        }
        let v: serde_json::Value = serde_json::from_str(&text)?;
        if v.get("canCollaborate").and_then(|x| x.as_bool()) == Some(true) {
            Ok(())
        } else {
            let reason = v
                .get("error")
                .or_else(|| v.get("Error"))
                .and_then(|x| x.as_str())
                .unwrap_or("denied")
                .to_string();
            Err(NetError::CannotCollaborate(reason))
        }
    }

    /// The whole Studio open sequence (docs/TEAMCREATE.md §3): `GetCanCollaborate`,
    /// then `/v1/team-create` polled until ready.
    /// **State-changing** (it can start an RCC): requires [`LiveJoinConsent`].
    pub fn join(
        &self,
        universe_id: u64,
        place_id: u64,
        consent: LiveJoinConsent,
        budget: PollBudget,
    ) -> Result<JoinResult> {
        self.join_with_progress(universe_id, place_id, consent, budget, &mut |_, _| {})
    }

    /// Like [`Self::join`], calling `progress(attempt, status_message)` before each poll.
    pub fn join_with_progress(
        &self,
        universe_id: u64,
        place_id: u64,
        consent: LiveJoinConsent,
        budget: PollBudget,
        progress: &mut dyn FnMut(u32, &str),
    ) -> Result<JoinResult> {
        let never = AtomicBool::new(false);
        self.join_with_progress_cancel(universe_id, place_id, consent, budget, &never, progress)
    }

    /// Cancellable polling join: inspects `cancel` before requests and inside
    /// backoff intervals, retains a single `gameJoinAttemptId` across cold RCC
    /// bootups (rotating once after 60 s if still unallocated), and adapts the
    /// poll cadence across attempts.
    pub fn join_with_progress_cancel(
        &self,
        universe_id: u64,
        place_id: u64,
        consent: LiveJoinConsent,
        budget: PollBudget,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u32, &str),
    ) -> Result<JoinResult> {
        self.join_with_progress_cancel_log(
            universe_id,
            place_id,
            consent,
            budget,
            cancel,
            progress,
            None,
        )
    }

    /// Like [`Self::join_with_progress_cancel`], writing sanitized poll
    /// diagnostics to `diag`.
    pub fn join_with_progress_cancel_log(
        &self,
        universe_id: u64,
        place_id: u64,
        _consent: LiveJoinConsent,
        budget: PollBudget,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u32, &str),
        diag: Option<&crate::live::DiagLog>,
    ) -> Result<JoinResult> {
        let emit = |line: String| {
            if let Some(d) = diag {
                d.log_line(line);
            }
        };
        let poll_start = Instant::now();
        if cancel.load(Ordering::Acquire) {
            return Err(NetError::Other("Cancelled".into()));
        }

        let collab_t0 = Instant::now();
        emit(format!(
            "Matchmaker: GetCanCollaborate universe={universe_id}"
        ));
        if let Err(err) = self.can_collaborate(universe_id) {
            emit(format!(
                "Matchmaker: GetCanCollaborate error ({}ms): {err}",
                collab_t0.elapsed().as_millis()
            ));
            return Err(err);
        }
        emit(format!(
            "Matchmaker: GetCanCollaborate ok ({}ms)",
            collab_t0.elapsed().as_millis()
        ));
        if cancel.load(Ordering::Acquire) {
            return Err(NetError::Other("Cancelled".into()));
        }

        let mut attempt_id = new_attempt_id();
        let mut req_body = TeamCreateRequest::new(place_id, attempt_id.clone()).to_json();
        let mut id_born_at = Instant::now();
        let mut rotated_once = false;
        let mut status_text = String::new();
        let mut prev_status: Option<Option<i64>> = None;
        let mut prev_keys: Option<String> = None;

        emit(format!(
            "Matchmaker: polling place={place_id} attempt={}",
            &attempt_id[..attempt_id.len().min(8)]
        ));

        for idx in 0..budget.attempts {
            if cancel.load(Ordering::Acquire) {
                return Err(NetError::Other("Cancelled".into()));
            }
            let poll_num = idx + 1;
            progress(poll_num, &status_text);

            let time_left = TOTAL_POLL_WINDOW.saturating_sub(poll_start.elapsed());
            if time_left.is_zero() {
                break;
            }

            let req_t0 = Instant::now();
            let outcome = self.post_json_with_headers(
                GAMEJOIN_TEAM_CREATE,
                &req_body,
                universe_id,
                Some(place_id),
                time_left.min(PER_REQUEST_TIMEOUT),
            );
            let req_ms = req_t0.elapsed().as_millis();
            if cancel.load(Ordering::Acquire) {
                return Err(NetError::Other("Cancelled".into()));
            }

            let (http_status, body) = match outcome {
                Ok((code, _)) if retryable_http(code) => {
                    let wait = compute_poll_interval(idx, budget)
                        .min(TOTAL_POLL_WINDOW.saturating_sub(poll_start.elapsed()));
                    status_text = format!("Temporary server error (HTTP {code}); retrying");
                    log::warn!("team-create place {place_id} poll {poll_num}: HTTP {code}");
                    emit(format!(
                        "Matchmaker #{poll_num}: retryable HTTP {code} ({req_ms}ms), wait {}ms",
                        wait.as_millis()
                    ));
                    progress(poll_num, &status_text);
                    if sleep_until_or_cancel(wait, cancel) {
                        return Err(NetError::Other("Cancelled".into()));
                    }
                    continue;
                }
                Ok(pair) => pair,
                Err(err) => {
                    let wait = compute_poll_interval(idx, budget)
                        .min(TOTAL_POLL_WINDOW.saturating_sub(poll_start.elapsed()));
                    status_text = "Request timed out or connection failed; retrying".into();
                    log::warn!(
                        "team-create place {place_id} poll {poll_num}: network error: {err}"
                    );
                    emit(format!(
                        "Matchmaker #{poll_num}: network error ({req_ms}ms): {err}; wait {}ms",
                        wait.as_millis()
                    ));
                    progress(poll_num, &status_text);
                    if sleep_until_or_cancel(wait, cancel) {
                        return Err(NetError::Other("Cancelled".into()));
                    }
                    continue;
                }
            };

            if http_status != 200 {
                emit(format!(
                    "Matchmaker #{poll_num}: non-retryable HTTP {http_status} ({req_ms}ms)"
                ));
                return Err(NetError::Http {
                    what: "Team Create request".into(),
                    status: http_status,
                });
            }

            let resp: GameJoinResponse = match serde_json::from_str(&body) {
                Ok(parsed) => parsed,
                Err(err) => {
                    emit(format!(
                        "Matchmaker #{poll_num}: invalid JSON ({req_ms}ms): {err}"
                    ));
                    return Err(err.into());
                }
            };

            let data_summary = resp.status_data_summary();
            let job_label = if resp.has_allocated_job() {
                let raw = resp.job_id.as_deref().unwrap_or("").trim();
                format!("yes({})", &raw[..raw.len().min(8)])
            } else {
                "none".to_owned()
            };
            let inline_ok = resp.has_inline_join_script();
            let url_ok = resp.trimmed_join_url().is_some();
            let keys_now = sorted_top_level_keys(&body);
            let keys_note = if keys_now != prev_keys {
                prev_keys = keys_now.clone();
                keys_now
                    .as_deref()
                    .map(|k| format!(" keys=[{k}]"))
                    .unwrap_or_default()
            } else {
                String::new()
            };

            emit(format!(
                "Matchmaker #{poll_num}: 200 ({req_ms}ms) status={:?} job={job_label} queue={:?} inline={inline_ok} url={url_ok} msg={:?} data={:?}{keys_note}",
                resp.status,
                resp.queue_position,
                resp.message.as_deref().unwrap_or(""),
                data_summary.as_deref().unwrap_or("")
            ));

            if idx == 0 || prev_status != Some(resp.status) || poll_num % 5 == 0 {
                prev_status = Some(resp.status);
                log::info!(
                    "team-create place {place_id} poll {poll_num}: status={:?} job={} ticket={} queue={:?} inline={inline_ok} url={url_ok} msg={:?} data={:?}",
                    resp.status,
                    resp.has_allocated_job(),
                    resp.has_authentication_ticket(),
                    resp.queue_position,
                    resp.message.as_deref().unwrap_or(""),
                    data_summary.as_deref().unwrap_or("")
                );
            }

            if resp.is_ready() {
                if inline_ok {
                    let raw = match resp.join_script.as_ref() {
                        Some(serde_json::Value::String(s)) => s.clone(),
                        Some(other) => other.to_string(),
                        None => String::new(),
                    };
                    let join = resp.parse_join_script().map_err(|err| {
                        emit(format!(
                            "Matchmaker #{poll_num}: inline joinScript error: {err}"
                        ));
                        err
                    })?;
                    emit(format!("Matchmaker #{poll_num}: inline joinScript ready"));
                    return Ok(JoinResult {
                        join,
                        raw: crate::Redacted::new(raw),
                    });
                }
                if let Some(url) = resp.trimmed_join_url() {
                    return self.fetch_join_url(url, universe_id, place_id, poll_num, cancel, diag);
                }
                return Err(NetError::JoinScript("no inline joinScript".into()));
            }

            let Some(code) = resp.status else {
                let key_list = keys_now.unwrap_or_else(|| "non-object".into());
                log::warn!(
                    "team-create place {place_id} poll {poll_num}: missing status (keys: {key_list})"
                );
                emit(format!(
                    "Matchmaker #{poll_num}: missing status field (keys: {key_list})"
                ));
                return Err(NetError::Other(format!(
                    "Unexpected Team Create response (missing status; keys: {key_list})"
                )));
            };

            if !resp.is_waiting() {
                let reason =
                    format_rejected_status(code, resp.message.as_deref(), data_summary.as_deref());
                emit(format!("Matchmaker #{poll_num}: terminal status -> {reason}"));
                return Err(NetError::Other(reason));
            }

            let stuck_cold = code == 0
                && !resp.has_allocated_job()
                && resp.queue_position.unwrap_or(0) <= 0
                && id_born_at.elapsed() >= ATTEMPT_ROTATION_THRESHOLD
                && !rotated_once;

            if stuck_cold {
                rotated_once = true;
                attempt_id = new_attempt_id();
                req_body = TeamCreateRequest::new(place_id, attempt_id.clone()).to_json();
                id_born_at = Instant::now();
                log::warn!(
                    "team-create place {place_id}: no job allocated after 60s; rotating attempt ID"
                );
                emit(format!(
                    "Matchmaker #{poll_num}: rotating attempt ID -> {}",
                    &attempt_id[..attempt_id.len().min(8)]
                ));
                status_text = "Retrying Team Create server request (attempt 2)".into();
            } else {
                status_text = format_pending_message(code, &resp);
            }

            progress(poll_num, &status_text);
            let wait = compute_poll_interval(idx, budget)
                .min(TOTAL_POLL_WINDOW.saturating_sub(poll_start.elapsed()));
            if sleep_until_or_cancel(wait, cancel) {
                return Err(NetError::Other("Cancelled".into()));
            }
        }

        if !status_text.is_empty() {
            log::warn!("team-create place {place_id} timed out: {status_text}");
        }
        emit(format!(
            "Matchmaker: timed out after {}ms (last={status_text:?})",
            poll_start.elapsed().as_millis()
        ));
        Err(NetError::MatchmakerTimeout(status_text))
    }
}

fn compute_poll_interval(attempt_index: u32, budget: PollBudget) -> Duration {
    let ms = match attempt_index {
        0..=2 => budget.delay_ms.min(1000),
        3..=14 => budget.delay_ms,
        _ => budget.delay_ms.max(2000),
    };
    Duration::from_millis(ms)
}

const REDACTED_KEY_FRAGMENTS: &[&str] = &[
    "token",
    "ticket",
    "secret",
    "cookie",
    "auth",
    "password",
    "signature",
    "key",
];

const PREFERRED_STATUS_KEYS: &[&str] = &[
    "message",
    "Message",
    "creatorMessage",
    "CreatorMessage",
    "statusMessage",
    "StatusMessage",
    "reason",
    "Reason",
    "errorMessage",
    "ErrorMessage",
    "creatorStatus",
    "CreatorStatus",
];

fn key_looks_secret(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    REDACTED_KEY_FRAGMENTS.iter().any(|frag| lower.contains(frag))
}

fn cap_summary_length(text: String) -> String {
    const LIMIT: usize = 120;
    if text.chars().count() <= LIMIT {
        return text;
    }
    let mut clipped: String = text.chars().take(LIMIT - 1).collect();
    clipped.push('…');
    clipped
}

fn redact_status_data(val: &serde_json::Value) -> Option<String> {
    match val {
        serde_json::Value::Null => None,
        serde_json::Value::Bool(b) => Some(b.to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| cap_summary_length(trimmed.to_owned()))
        }
        serde_json::Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .filter_map(redact_status_data)
                .take(3)
                .collect();
            (!parts.is_empty()).then(|| cap_summary_length(parts.join(", ")))
        }
        serde_json::Value::Object(obj) => {
            for &key in PREFERRED_STATUS_KEYS {
                if let Some(text) = obj
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(cap_summary_length(text.to_owned()));
                }
            }
            let mut sorted_keys: Vec<&str> = obj.keys().map(String::as_str).collect();
            sorted_keys.sort_unstable();
            let mut kv_parts = Vec::with_capacity(3);
            for key in sorted_keys {
                if key_looks_secret(key) {
                    continue;
                }
                let formatted = match obj.get(key) {
                    Some(serde_json::Value::String(s)) if !s.trim().is_empty() => {
                        s.trim().to_owned()
                    }
                    Some(serde_json::Value::Bool(b)) => b.to_string(),
                    Some(serde_json::Value::Number(n)) => n.to_string(),
                    _ => continue,
                };
                kv_parts.push(format!("{key}={formatted}"));
                if kv_parts.len() == 3 {
                    break;
                }
            }
            (!kv_parts.is_empty()).then(|| cap_summary_length(kv_parts.join(", ")))
        }
    }
}

fn format_pending_message(code: i64, resp: &GameJoinResponse) -> String {
    let extra = resp.status_data_summary();
    if let Some(msg) = resp
        .message
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return match extra {
            Some(detail) if !msg.contains(&detail) => format!("{msg} (status {code}: {detail})"),
            _ => msg.to_owned(),
        };
    }
    let headline = match (code, resp.queue_position) {
        (_, Some(pos)) if pos > 0 => format!("Queued for server (position {pos})"),
        (22, _) => "Waiting in Roblox server queue".into(),
        (1, _) => "Roblox server is loading the place".into(),
        (0, _) if resp.has_allocated_job() => {
            "Server allocated; waiting for startup to complete".into()
        }
        (0, _) if resp.has_authentication_ticket() => {
            "Auth ticket received; waiting for join details".into()
        }
        _ => "Waiting for Roblox to start the server".into(),
    };
    match extra {
        Some(detail) => format!("{headline} (status {code}: {detail})"),
        None => headline,
    }
}

fn retryable_http(status: u16) -> bool {
    matches!(status, 408 | 429 | 500..=599)
}

fn format_rejected_status(status: i64, msg: Option<&str>, data: Option<&str>) -> String {
    let summary = match status {
        2 => "Team Create reported ready without join info",
        3 => "Team Create is disabled for this place",
        4 => "Server error while starting Team Create",
        5 => "Team Create session ended",
        6 => "Team Create server is full",
        10 => "Disconnected before join completed",
        11 => "Place access is restricted",
        12 => "Account lacks edit permission for this place",
        18 => "Rate-limited on join requests; try again shortly",
        _ => "Matchmaker rejected Team Create join",
    };
    let clean_msg = msg.map(str::trim).filter(|s| !s.is_empty());
    let clean_data = data.map(str::trim).filter(|s| !s.is_empty());
    match (clean_msg, clean_data) {
        (Some(m), Some(d)) if !m.contains(d) => format!("{summary} (status {status}: {m}; {d})"),
        (Some(m), _) => format!("{summary} (status {status}: {m})"),
        (None, Some(d)) => format!("{summary} (status {status}: {d})"),
        (None, None) => format!("{summary} (status {status})"),
    }
}

/// Generates an RFC 4122 version-4 UUID for `gameJoinAttemptId`.
fn new_attempt_id() -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut raw = [0u8; 16];
    if SystemRandom::new().fill(&mut raw).is_err() {
        use std::sync::atomic::AtomicU64;
        use std::time::{SystemTime, UNIX_EPOCH};
        static FALLBACK_SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = FALLBACK_SEQ.fetch_add(1, Ordering::Relaxed);
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        raw[..8].copy_from_slice(&(ns as u64 ^ seq.rotate_left(17)).to_be_bytes());
        raw[8..].copy_from_slice(&(((ns >> 64) as u64) ^ seq.wrapping_mul(0x517c_c1b7_2722_0a95)).to_be_bytes());
    }
    // Set RFC 4122 version (4) and variant (10xx).
    raw[6] = (raw[6] & 0x0f) | 0x40;
    raw[8] = (raw[8] & 0x3f) | 0x80;

    let mut hex = String::with_capacity(36);
    for (idx, byte) in raw.iter().enumerate() {
        if matches!(idx, 4 | 6 | 8 | 10) {
            hex.push('-');
        }
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_temporary_failures_but_not_permission_denials() {
        for status in [408, 429, 500, 502, 503, 504] {
            assert!(retryable_http(status));
        }
        for status in [200, 400, 401, 403, 404] {
            assert!(!retryable_http(status));
        }
    }

    #[test]
    fn request_body_shape() {
        let r = TeamCreateRequest::new(100000000000004, "ABC-123");
        let v: serde_json::Value = serde_json::from_str(&r.to_json()).unwrap();
        assert_eq!(v["placeId"], 100000000000004u64);
        assert_eq!(v["gameJoinAttemptId"], "ABC-123");
        assert_eq!(v.as_object().unwrap().len(), 2);
    }

    #[test]
    fn studio_headers_attach_context_ids() {
        let with_place = build_studio_headers(7, 55, Some(999));
        assert!(with_place.iter().any(|(k, v)| *k == "User-Agent" && v == "RobloxStudio/WinInet"));
        assert!(with_place.iter().any(|(k, v)| *k == "Roblox-Place-Id" && v == "999"));
        assert!(with_place.iter().any(|(k, v)| *k == "Roblox-Universe-Id" && v == "55"));

        let no_place = build_studio_headers(7, 55, None);
        assert!(no_place.iter().all(|(k, _)| *k != "Roblox-Place-Id"));
    }

    #[test]
    fn can_collaborate_body() {
        let v: serde_json::Value =
            serde_json::from_str(&CanCollaborateRequest::to_json(10000000003)).unwrap();
        assert_eq!(v["universeId"], 10000000003u64);
    }

    #[test]
    fn response_readiness_and_redaction() {
        let ready: GameJoinResponse = serde_json::from_str(
            r#"{"status":0,"joinScript":{"MachineAddress":"1.2.3.4","ServerPort":5}}"#,
        )
        .unwrap();
        assert!(ready.is_ready() && !ready.is_waiting());

        let blank: GameJoinResponse =
            serde_json::from_str(r#"{"status":0,"joinScript":{},"joinScriptUrl":"  "}"#).unwrap();
        assert!(!blank.is_ready() && blank.is_waiting());

        let redacted: GameJoinResponse = serde_json::from_str(
            r#"{"status":0,"statusData":{"authToken":"nope","stage":"booting"}}"#,
        )
        .unwrap();
        let summary = redacted.status_data_summary().unwrap();
        assert!(summary.contains("stage=booting"));
        assert!(!summary.contains("nope"));
    }

    #[test]
    fn poll_cadence_scales_with_attempts() {
        let b = PollBudget::default();
        assert_eq!(compute_poll_interval(0, b), Duration::from_millis(1000));
        assert_eq!(compute_poll_interval(5, b), Duration::from_millis(1500));
        assert_eq!(compute_poll_interval(20, b), Duration::from_millis(2000));
    }

    #[test]
    fn uuid_v4_attempt_ids_are_unique_and_valid() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..64 {
            let id = new_attempt_id();
            assert_eq!(id.len(), 36);
            assert_eq!(id.as_bytes()[14], b'4');
            assert!(matches!(id.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
            assert!(seen.insert(id));
        }
    }
}
