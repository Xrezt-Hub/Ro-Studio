//! Sign in through the default browser with Roblox's Quick Sign-in (the
//! "cross-device login" the Roblox app uses): rostudio asks for a short code,
//! the person enters it at [`CONFIRM_URL`] in any browser signed in to
//! Roblox, and once they confirm, the code and its private key are traded for
//! a `.ROBLOSECURITY` session of rostudio's own. The browser's own cookie is
//! never read.
//!
//! The editor may not live through the browser visit: on Android the system
//! can stop the process while the browser is in front. [`QuickLogin::remember`]
//! keeps the pending code in a file next to `account.toml` and
//! [`QuickLogin::pending`] hands it back to the next start, which goes on
//! polling as if nothing happened.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::session::{session_agent, CSRF_MAX_RETRIES, ROBLOX_ORIGIN, ROBLOX_REFERER};
use crate::{AccountConfig, Result};

/// Where the person types the code (roblox.com asks them to log in first if
/// that browser isn't signed in).
pub const CONFIRM_URL: &str = "https://www.roblox.com/crossdevicelogin/ConfirmCode";

const CREATE: &str = "https://apis.roblox.com/auth-token-service/v1/login/create";
const STATUS: &str = "https://apis.roblox.com/auth-token-service/v1/login/status";
const LOGIN: &str = "https://auth.roblox.com/v2/login";
const SESSION_COOKIE_NAME: &str = ".ROBLOSECURITY";

/// Per-flow handshake state carried across unauthenticated Quick Sign-in
/// requests (CSRF token + non-session WAF/guest cookies).
#[derive(Default, Clone)]
struct HandshakeState {
    csrf_token: Option<String>,
    jar: Vec<(String, String)>,
}

impl HandshakeState {
    /// Absorbs non-session `Set-Cookie` headers into the per-flow cookie jar.
    fn absorb_cookies(&mut self, headers: &ureq::http::HeaderMap) {
        for raw in headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|val| val.to_str().ok())
        {
            let Some((raw_name, raw_val)) = raw.split(';').next().and_then(|kv| kv.split_once('='))
            else {
                continue;
            };
            let name = raw_name.trim();
            let value = raw_val.trim();
            if name.is_empty() || name.eq_ignore_ascii_case(SESSION_COOKIE_NAME) {
                continue;
            }
            if let Some(idx) = self.jar.iter().position(|(k, _)| k.eq_ignore_ascii_case(name)) {
                if value.is_empty() {
                    self.jar.remove(idx);
                } else {
                    self.jar[idx].1 = value.to_owned();
                }
            } else if !value.is_empty() {
                self.jar.push((name.to_owned(), value.to_owned()));
            }
        }
    }

    /// Formats the per-flow cookie jar into a single `Cookie` header value.
    fn format_cookie_header(&self) -> Option<String> {
        if self.jar.is_empty() {
            return None;
        }
        let mut out = String::new();
        for (i, (k, v)) in self.jar.iter().enumerate() {
            if i > 0 {
                out.push_str("; ");
            }
            out.push_str(k);
            out.push('=');
            out.push_str(v);
        }
        Some(out)
    }
}

/// A pending Quick Sign-in. `private_key` proves this client asked for the
/// code; it goes nowhere but to Roblox and (while the code is pending) the
/// private file [`QuickLogin::remember`] writes.
pub struct QuickLogin {
    pub code: String,
    private_key: String,
    handshake: Mutex<HandshakeState>,
}

/// Where a pending code waits for the next start, next to `account.toml`.
const PENDING_FILE: &str = "quick-login.json";

/// A pending code older than this isn't resumed; Roblox's codes don't last
/// that long anyway (an unknown code reads as expired).
const PENDING_FOR: Duration = Duration::from_secs(10 * 60);

impl std::fmt::Debug for QuickLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuickLogin")
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}

/// Where the code is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickStatus {
    /// Waiting for someone to enter it.
    Created,
    /// Entered; the browser is asking that account to confirm.
    UserLinked(Option<String>),
    /// Confirmed: [`QuickLogin::finish`] gets the session.
    Validated,
    /// Turned down in the browser.
    Cancelled,
    /// Ran out of time (codes last a few minutes).
    Expired,
}

fn err(msg: impl Into<String>) -> crate::Error {
    crate::Error(msg.into())
}

struct QuickReply {
    status: u16,
    body: String,
    challenged: bool,
    session_cookie: Option<String>,
}

fn extract_header_token(headers: &ureq::http::HeaderMap) -> Option<String> {
    headers
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn extract_session_cookie(headers: &ureq::http::HeaderMap) -> Option<String> {
    headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|line| {
            let (name, rest) = line.split_once('=')?;
            let val = rest.split(';').next()?.trim();
            (name.trim().eq_ignore_ascii_case(SESSION_COOKIE_NAME) && !val.is_empty())
                .then(|| val.to_owned())
        })
}

fn send_browser_json_post(
    agent: &ureq::Agent,
    url: &str,
    payload: &str,
    csrf: Option<&str>,
    cookie_header: Option<&str>,
) -> Result<ureq::http::Response<ureq::Body>> {
    let resp = crate::http::retry_stale_socket(None, |_| {
        let mut req = agent
            .post(url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("Origin", ROBLOX_ORIGIN)
            .header("Referer", ROBLOX_REFERER);
        if let Some(tok) = csrf {
            req = req.header("x-csrf-token", tok);
        }
        if let Some(hdr) = cookie_header {
            req = req.header("Cookie", hdr);
        }
        req.send(payload.as_bytes())
    })?;
    Ok(resp)
}

/// Executes a Quick Sign-in JSON POST with automatic `x-csrf-token` 403 retry
/// (up to [`CSRF_MAX_RETRIES`] retries) while maintaining per-flow handshake cookies.
fn post_with_csrf(
    agent: &ureq::Agent,
    url: &str,
    body: &serde_json::Value,
    state: &mut HandshakeState,
    refused_msg: &str,
) -> Result<QuickReply> {
    let payload = body.to_string();
    for _ in 0..=CSRF_MAX_RETRIES {
        let cookie_hdr = state.format_cookie_header();
        let mut resp = send_browser_json_post(
            agent,
            url,
            &payload,
            state.csrf_token.as_deref(),
            cookie_hdr.as_deref(),
        )?;

        state.absorb_cookies(resp.headers());
        let fresh_csrf = extract_header_token(resp.headers());
        let session_cookie = extract_session_cookie(resp.headers());
        let challenged = resp.headers().contains_key("rblx-challenge-id");
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .with_config()
            .limit(1 << 20)
            .read_to_string()
            .unwrap_or_default();

        if session_cookie.is_some() {
            return Ok(QuickReply {
                status,
                body: text,
                challenged,
                session_cookie,
            });
        }

        if status == 403 && !challenged {
            if let Some(next_token) =
                fresh_csrf.filter(|t| state.csrf_token.as_deref() != Some(t.as_str()))
            {
                state.csrf_token = Some(next_token);
                continue;
            }
        }

        return Ok(QuickReply {
            status,
            body: text,
            challenged,
            session_cookie: None,
        });
    }
    Err(err(refused_msg))
}

/// First non-empty message from a Roblox JSON `errors` payload, if present.
fn parse_error_detail(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| {
            v.pointer("/errors/0/message")
                .and_then(|m| m.as_str())
                .filter(|m| !m.is_empty())
                .map(|m| format!(": {m}"))
        })
        .unwrap_or_default()
}

fn format_quick_failure(
    stage_blocked: &str,
    stage_challenge: &str,
    stage_other: &str,
    reply: &QuickReply,
) -> crate::Error {
    let detail = parse_error_detail(&reply.body);
    let status = reply.status;
    if reply.challenged {
        err(format!(
            "{stage_challenge} (HTTP {status}{detail}); paste your .ROBLOSECURITY cookie instead"
        ))
    } else if status == 403 {
        err(format!(
            "{stage_blocked} (HTTP 403{detail}); paste your .ROBLOSECURITY cookie instead"
        ))
    } else {
        err(format!("{stage_other} (HTTP {status}{detail})"))
    }
}

/// Writes `text` to `path` readable by this user only.
fn write_private(path: &std::path::Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(path)?;
    f.write_all(text.as_bytes())?;
    Ok(())
}

impl QuickLogin {
    /// Asks Roblox for a new code.
    pub fn start() -> Result<QuickLogin> {
        Self::start_at(CREATE)
    }

    fn start_at(url: &str) -> Result<QuickLogin> {
        let mut state = HandshakeState::default();
        let reply = post_with_csrf(
            &session_agent(),
            url,
            &serde_json::json!({}),
            &mut state,
            "Roblox kept refusing the CSRF token for browser sign-in",
        )?;
        if reply.status != 200 {
            return Err(format_quick_failure(
                "Roblox blocked the browser sign-in request",
                "Roblox wants an extra verification step before creating a sign-in code",
                "Roblox didn't give a sign-in code",
                &reply,
            ));
        }
        let v: serde_json::Value = serde_json::from_str(&reply.body)?;
        let field = |k: &str| {
            v.get(k)
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        match (field("code"), field("privateKey")) {
            (Some(code), Some(private_key)) => Ok(QuickLogin {
                code,
                private_key,
                handshake: Mutex::new(state),
            }),
            _ => Err(err("Roblox's sign-in code reply had no code")),
        }
    }

    /// A code from an earlier [`QuickLogin::start`] (resuming after a
    /// restart; see [`QuickLogin::pending`]).
    pub fn from_parts(code: String, private_key: String) -> QuickLogin {
        QuickLogin {
            code,
            private_key,
            handshake: Mutex::new(HandshakeState::default()),
        }
    }

    fn body(&self) -> serde_json::Value {
        serde_json::json!({ "code": self.code, "privateKey": self.private_key })
    }

    /// The pending-code file (`ROSTUDIO_ACCOUNT_CONFIG` moves it with the
    /// config).
    pub fn pending_path() -> PathBuf {
        AccountConfig::path().with_file_name(PENDING_FILE)
    }

    /// Keeps this code for a later start ([`QuickLogin::pending`]): the
    /// editor may be stopped while the browser is in front. The file is
    /// private to the user and [`QuickLogin::forget`] removes it once the
    /// sign-in ends either way.
    pub fn remember(&self) -> Result<()> {
        let path = Self::pending_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let text = serde_json::json!({
            "code": self.code,
            "privateKey": self.private_key,
            "started": started
        })
        .to_string();
        write_private(&path, &text)
    }

    /// Removes the pending-code file, if any.
    pub fn forget() {
        let _ = std::fs::remove_file(Self::pending_path());
    }

    /// The code an earlier run was waiting on, if it is recent enough to
    /// still be valid. A stale or unreadable file is removed.
    pub fn pending() -> Option<QuickLogin> {
        let text = std::fs::read_to_string(Self::pending_path()).ok()?;
        let parsed = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| {
                let field = |k: &str| {
                    v.get(k)
                        .and_then(|x| x.as_str())
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                };
                let started = v.get("started").and_then(|x| x.as_u64())?;
                Some((field("code")?, field("privateKey")?, started))
            });
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        match parsed {
            Some((code, private_key, started))
                if now.saturating_sub(started) <= PENDING_FOR.as_secs() =>
            {
                Some(Self::from_parts(code, private_key))
            }
            _ => {
                Self::forget();
                None
            }
        }
    }

    /// Where the code is now.
    pub fn status(&self) -> Result<QuickStatus> {
        self.status_at(STATUS)
    }

    fn status_at(&self, url: &str) -> Result<QuickStatus> {
        let mut state = self.handshake.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let outcome = post_with_csrf(
            &session_agent(),
            url,
            &self.body(),
            &mut state,
            "Roblox kept refusing the CSRF token for browser sign-in",
        );
        *self.handshake.lock().unwrap_or_else(|e| e.into_inner()) = state;
        let reply = outcome?;
        if reply.status == 400 || reply.status == 404 {
            // An unknown code is an expired one.
            return Ok(QuickStatus::Expired);
        }
        if reply.status != 200 {
            return Err(format_quick_failure(
                "Roblox blocked the sign-in status check",
                "Roblox wants an extra verification step for browser sign-in",
                "Roblox's sign-in check failed",
                &reply,
            ));
        }
        let v: serde_json::Value = serde_json::from_str(&reply.body)?;
        Ok(match v.get("status").and_then(|s| s.as_str()).unwrap_or("") {
            "UserLinked" => QuickStatus::UserLinked(
                v.get("accountName")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            ),
            "Validated" => QuickStatus::Validated,
            "Cancelled" => QuickStatus::Cancelled,
            "CodeInvalid" => QuickStatus::Expired,
            _ => QuickStatus::Created,
        })
    }

    /// Trades a confirmed code for a session: the `.ROBLOSECURITY` value.
    pub fn finish(&self) -> Result<String> {
        self.finish_at(LOGIN)
    }

    fn finish_at(&self, url: &str) -> Result<String> {
        let payload = serde_json::json!({
            "ctype": "AuthToken",
            "cvalue": self.code,
            "password": self.private_key
        });
        let mut state = self.handshake.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let outcome = post_with_csrf(
            &session_agent(),
            url,
            &payload,
            &mut state,
            "Roblox kept refusing the sign-in token",
        );
        *self.handshake.lock().unwrap_or_else(|e| e.into_inner()) = state;
        let reply = outcome?;
        if let Some(cookie) = reply.session_cookie {
            return Ok(cookie);
        }
        Err(format_quick_failure(
            "Roblox blocked the sign-in token exchange",
            "Roblox wants an extra verification step for this sign-in",
            "Roblox didn't sign in",
            &reply,
        ))
    }

    /// Polls until the browser confirms, the code ends, or `stop()` is true.
    /// `Ok(Some(cookie))` is a confirmed session; `Ok(None)` is cancelled/expired
    /// (the reason went to `on_status`).
    pub fn wait(
        &self,
        stop: &dyn Fn() -> bool,
        on_status: &mut dyn FnMut(&QuickStatus),
    ) -> Result<Option<String>> {
        let mut last = QuickStatus::Created;
        // A check that fails to reach Roblox (the phone's connection
        // changing while the browser is in front, a moment without
        // network) is no verdict on the code: a few are let pass, the
        // code being good for minutes; only failing on end on gives up.
        const PATIENCE: u32 = 6;
        let mut failures = 0u32;
        loop {
            if stop() {
                return Ok(None);
            }
            let now = match self.status() {
                Ok(s) => {
                    failures = 0;
                    s
                }
                Err(e) if failures + 1 < PATIENCE && !e.0.contains("extra verification") => {
                    failures += 1;
                    eprintln!(
                        "[Info] Roblox: browser sign-in: check {failures} of {PATIENCE} failed ({e}); trying again"
                    );
                    std::thread::sleep(Duration::from_secs(3));
                    continue;
                }
                Err(e) => return Err(e),
            };
            if now != last {
                on_status(&now);
                last = now.clone();
            }
            match now {
                QuickStatus::Validated => {
                    // The exchange is one POST; a connection that fails
                    // under it gets two more goes (the token is good
                    // until it is used).
                    let mut tries = 0u32;
                    loop {
                        match self.finish() {
                            Ok(c) => return Ok(Some(c)),
                            Err(e) if tries < 2 && !e.0.starts_with("Roblox") => {
                                tries += 1;
                                eprintln!(
                                    "[Info] Roblox: browser sign-in: the token exchange failed ({e}); trying again"
                                );
                                std::thread::sleep(Duration::from_secs(3));
                            }
                            Err(e) => return Err(e),
                        }
                    }
                }
                QuickStatus::Cancelled | QuickStatus::Expired => return Ok(None),
                _ => {}
            }
            for _ in 0..15 {
                if stop() {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use crate::mock::{MockReply, MockRequest, MockServer};
    use crate::session::BROWSER_USER_AGENT;

    /// `ROSTUDIO_ACCOUNT_CONFIG` is process-wide: one test owns it.
    #[test]
    fn pending_code_round_trip() {
        let dir = std::env::temp_dir().join(format!("rostudio-quick-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("ROSTUDIO_ACCOUNT_CONFIG", dir.join("account.toml"));
        assert!(QuickLogin::pending().is_none());
        let q = QuickLogin::from_parts("ABC123".into(), "secret".into());
        q.remember().unwrap();
        assert_eq!(QuickLogin::pending_path(), dir.join("quick-login.json"));
        let back = QuickLogin::pending().expect("fresh code resumes");
        assert_eq!(
            (back.code.as_str(), back.private_key.as_str()),
            ("ABC123", "secret")
        );
        assert!(QuickLogin::pending_path().exists());
        let old =
            serde_json::json!({ "code": "OLD", "privateKey": "k", "started": 1_000 }).to_string();
        std::fs::write(QuickLogin::pending_path(), old).unwrap();
        assert!(QuickLogin::pending().is_none());
        assert!(!QuickLogin::pending_path().exists());
        std::fs::write(QuickLogin::pending_path(), "{").unwrap();
        assert!(QuickLogin::pending().is_none());
        assert!(!QuickLogin::pending_path().exists());
        QuickLogin::forget();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handshake_csrf_retry_and_cookie_jar() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| match req.path.as_str() {
            "/create" => {
                if req.header("x-csrf-token") != Some("tok-a") {
                    return MockReply::json(
                        403,
                        r#"{"errors":[{"code":0,"message":"Token Validation Failed"}]}"#,
                    )
                    .with_header("x-csrf-token", "tok-a")
                    .with_header("Set-Cookie", "GuestData=UserID=-1; Path=/")
                    .with_header("Set-Cookie", "__cf_bm=edge1; Path=/; HttpOnly");
                }
                let jar = req.header("cookie").unwrap_or("");
                if !jar.contains("GuestData=UserID=-1") || !jar.contains("__cf_bm=edge1") {
                    return MockReply::json(403, r#"{"errors":[{"code":0,"message":"No cookie"}]}"#);
                }
                MockReply::json(200, r#"{"code":"QWE456","privateKey":"k-priv"}"#)
            }
            "/status" => {
                if req.header("x-csrf-token") != Some("tok-b") {
                    return MockReply::json(403, r#"{"errors":[{"code":0,"message":"Rotated"}]}"#)
                        .with_header("x-csrf-token", "tok-b");
                }
                MockReply::json(200, r#"{"status":"Validated"}"#)
            }
            "/login" => {
                if req.header("x-csrf-token") != Some("tok-b") {
                    return MockReply::json(403, "{}").with_header("x-csrf-token", "tok-b");
                }
                MockReply::json(200, r#"{"user":{"id":7}}"#)
                    .with_header("Set-Cookie", ".ROBLOSECURITY=_|WARNING:-tok; Path=/; HttpOnly")
            }
            _ => MockReply::json(404, "{}"),
        }))
        .unwrap();

        let flow = QuickLogin::start_at(&format!("{}/create", server.base)).unwrap();
        assert_eq!(flow.code, "QWE456");
        assert_eq!(
            flow.status_at(&format!("{}/status", server.base)).unwrap(),
            QuickStatus::Validated
        );
        let cookie = flow.finish_at(&format!("{}/login", server.base)).unwrap();
        assert_eq!(cookie, "_|WARNING:-tok");

        let log = server.requests();
        assert_eq!(log.len(), 5);
        assert_eq!(log[0].header("origin"), Some(ROBLOX_ORIGIN));
        assert_eq!(log[0].header("referer"), Some(ROBLOX_REFERER));
        assert_eq!(log[0].header("user-agent"), Some(BROWSER_USER_AGENT));
        assert_eq!(log[1].header("x-csrf-token"), Some("tok-a"));
        assert_eq!(log[4].header("x-csrf-token"), Some("tok-b"));
    }

    #[test]
    fn challenge_and_blocked_errors_guide_user_to_cookie() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| match req.path.as_str() {
            "/deny" => MockReply::json(403, r#"{"errors":[{"code":0,"message":"Denied"}]}"#),
            "/chal" => MockReply::json(403, r#"{"errors":[{"code":0,"message":"Verify"}]}"#)
                .with_header("rblx-challenge-id", "c-1")
                .with_header("x-csrf-token", "unused"),
            _ => MockReply::json(404, "{}"),
        }))
        .unwrap();

        let flow = QuickLogin::from_parts("ABC123".into(), "priv".into());
        let deny = flow.status_at(&format!("{}/deny", server.base)).unwrap_err().0;
        assert!(deny.contains("HTTP 403") && deny.contains(".ROBLOSECURITY"));

        let chal = flow.status_at(&format!("{}/chal", server.base)).unwrap_err().0;
        assert!(chal.contains("extra verification") && chal.contains(".ROBLOSECURITY"));
        assert_eq!(server.requests().iter().filter(|r| r.path == "/chal").count(), 1);
    }
}
