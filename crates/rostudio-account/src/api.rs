//! Account calls over the session: who is signed in, the experiences they
//! own, downloading places and assets, and publishing a place version.

use std::io::Read;

use serde::Serialize;

use crate::config::AccountConfig;
use crate::session::{self, Cookie, CookieSource, ProfileCache, Session};
use crate::{Error, Result};

/// Public develop endpoints used for experience and place names.
pub const DEVELOP_URL: &str = "https://develop.roblox.com/v1/universes";

/// Public asset delivery (no authentication; see docs/MATERIALS.md): replies
/// with JSON `locations`, each a CDN URL whose body is often gzip.
pub const PUBLIC_ASSET_DELIVERY_URL: &str = "https://assetdelivery.roblox.com/v2/assetId";
/// Asset delivery's redirecting endpoint: GET `{url}?id={assetId}` answers
/// 302 to the CDN copy (or a JSON refusal: 401 private, 404 unknown).
/// Anonymous requests to it are allowed 3000 a minute per address
/// (`x-ratelimit-limit` in its replies, measured 2026-11) against 20 for
/// the v2 descriptor: a place that preloads its ~2000 animations and sounds
/// exhausts v2 in a second and then waits out 429s for an hour.
pub const PUBLIC_ASSET_V1_URL: &str = "https://assetdelivery.roblox.com/v1/asset/";

/// An asset delivery failure with retry information from the HTTP response.
#[derive(Debug)]
pub enum AssetDownloadError {
    Transient {
        status: u16,
        retry_after: Option<ureq::http::HeaderValue>,
        error: Error,
    },
    /// Asset delivery answered, and said no: private to its owner
    /// ("Authentication required to access Asset."), deleted, moderated.
    /// Asking again this session gets the same answer (and costs a
    /// request); a login session may change it.
    Refused(Error),
    Other(Error),
}

impl AssetDownloadError {
    /// Classifies a transport-level `ureq::Error` into either a retryable
    /// transient error or a terminal download error.
    pub(crate) fn from_ureq(asset_id: u64, stage: &str, err: ureq::Error) -> Self {
        let is_retryable = crate::http::is_transient_ureq_error(&err);
        let detail = Error(format!("asset {asset_id}: {stage}: {err}"));
        if is_retryable {
            Self::Transient {
                status: 0,
                retry_after: None,
                error: detail,
            }
        } else {
            Self::Other(detail)
        }
    }

    pub(crate) fn transient_response(
        asset_id: u64,
        stage: &str,
        response: &ureq::http::Response<ureq::Body>,
    ) -> Option<Self> {
        let code = response.status().as_u16();
        if !crate::http::is_transient_status(code) {
            return None;
        }
        let retry_after = response.headers().get("retry-after").cloned();
        Some(Self::Transient {
            status: code,
            retry_after,
            error: Error(format!("asset {asset_id}: {stage} returned HTTP {code}")),
        })
    }
}

impl std::fmt::Display for AssetDownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transient { error, .. } | Self::Refused(error) | Self::Other(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for AssetDownloadError {}

impl From<Error> for AssetDownloadError {
    fn from(error: Error) -> Self {
        Self::Other(error)
    }
}

impl From<AssetDownloadError> for Error {
    fn from(error: AssetDownloadError) -> Self {
        match error {
            AssetDownloadError::Transient { error, .. }
            | AssetDownloadError::Refused(error)
            | AssetDownloadError::Other(error) => error,
        }
    }
}

/// Downloads a public asset anonymously: GET the v1 redirect (else the v2
/// descriptor), then the CDN location it names; gzip bodies are inflated.
/// No cookie, key or token is sent, so only assets Roblox serves to anyone
/// come back.
pub fn public_asset(asset_id: u64) -> Result<Vec<u8>> {
    public_asset_typed(asset_id).map_err(Error::from)
}

/// Resolved target for an anonymous public asset lookup.
enum ResolvedPublicAsset {
    DirectBytes(Vec<u8>),
    CdnCandidates(Vec<String>),
}

const PUBLIC_ASSET_MAX_BYTES: u64 = 256 << 20;

fn current_place_context() -> Option<String> {
    let id = crate::session::PLACE_CONTEXT.load(std::sync::atomic::Ordering::Relaxed);
    (id != 0).then(|| id.to_string())
}

fn inflate_if_gzip(raw: Vec<u8>) -> std::io::Result<Vec<u8>> {
    if !raw.starts_with(&[0x1f, 0x8b]) {
        return Ok(raw);
    }
    let mut inflated = Vec::new();
    flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut inflated)?;
    Ok(inflated)
}

/// Like [`public_asset`], with HTTP retry information for download scheduling.
pub fn public_asset_typed(asset_id: u64) -> std::result::Result<Vec<u8>, AssetDownloadError> {
    let client = agent();
    match resolve_public_asset(&client, asset_id)? {
        ResolvedPublicAsset::DirectBytes(payload) => Ok(payload),
        ResolvedPublicAsset::CdnCandidates(urls) => {
            let mut last_failure: Option<AssetDownloadError> = None;
            for cdn_url in urls {
                match fetch_cdn_payload(&client, asset_id, &cdn_url) {
                    Ok(payload) => return Ok(payload),
                    Err(err) => last_failure = Some(err),
                }
            }
            Err(last_failure.unwrap_or_else(|| {
                Error(format!(
                    "asset {asset_id}: public asset delivery: no download location"
                ))
                .into()
            }))
        }
    }
}

/// Queries asset delivery v1 (redirect or direct payload) and falls back to
/// the v2 descriptor when v1 returns neither a redirect, a refusal, nor a
/// direct non-JSON body.
fn resolve_public_asset(
    client: &ureq::Agent,
    asset_id: u64,
) -> std::result::Result<ResolvedPublicAsset, AssetDownloadError> {
    let endpoint = format!("{PUBLIC_ASSET_V1_URL}?id={asset_id}");
    let place_hdr = current_place_context();
    let mut resp = crate::http::retry_idempotent(
        None,
        |_| {
            let mut builder = client.get(&endpoint);
            if let Some(ref place_id) = place_hdr {
                builder = builder.header("Roblox-Place-Id", place_id);
            }
            builder
                .config()
                .max_redirects(0)
                .max_redirects_will_error(false)
                .build()
                .call()
        },
        |_| None,
    )
    .map_err(|e| AssetDownloadError::from_ureq(asset_id, "public asset delivery", e))?;

    if let Some(transient) =
        AssetDownloadError::transient_response(asset_id, "public asset delivery", &resp)
    {
        return Err(transient);
    }

    if resp.status().is_redirection() {
        if let Some(target) = resp
            .headers()
            .get("location")
            .and_then(|val| val.to_str().ok())
            .filter(|u| !u.is_empty())
        {
            return Ok(ResolvedPublicAsset::CdnCandidates(vec![target.to_owned()]));
        }
    }

    let is_ok = resp.status().is_success();
    let mut raw = Vec::new();
    let _ = resp
        .body_mut()
        .with_config()
        .limit(PUBLIC_ASSET_MAX_BYTES)
        .reader()
        .read_to_end(&mut raw);
    let body = inflate_if_gzip(raw.clone()).unwrap_or(raw);

    if let Ok(as_text) = std::str::from_utf8(&body) {
        if let Some(reason) = refusal(as_text) {
            return Err(AssetDownloadError::Refused(Error(format!(
                "asset {asset_id}: public asset delivery: {reason}"
            ))));
        }
    }

    // Regional proxies may serve the raw asset payload directly on v1 with HTTP 200.
    if is_ok && !body.is_empty() && !body.trim_ascii_start().starts_with(b"{") {
        return Ok(ResolvedPublicAsset::DirectBytes(body));
    }

    resolve_v2_cdn_urls(client, asset_id).map(ResolvedPublicAsset::CdnCandidates)
}

/// The message of a JSON `errors` answer (`{"errors":[{"code":11,"message":"…"}]}`).
fn refusal(text: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    v.pointer("/errors/0/message")
        .and_then(|m| m.as_str())
        .filter(|m| !m.is_empty())
        .map(str::to_string)
}

/// Resolves all CDN URLs from the v2 asset delivery descriptor.
fn resolve_v2_cdn_urls(
    client: &ureq::Agent,
    asset_id: u64,
) -> std::result::Result<Vec<String>, AssetDownloadError> {
    let endpoint = format!("{PUBLIC_ASSET_DELIVERY_URL}/{asset_id}");
    let place_hdr = current_place_context();

    let (http_code, body_text, maybe_transient) = crate::http::retry_idempotent(
        None,
        |_| {
            let mut builder = client.get(&endpoint);
            if let Some(ref place_id) = place_hdr {
                builder = builder.header("Roblox-Place-Id", place_id);
            }
            let mut resp = builder.call()?;
            if let Some(err) =
                AssetDownloadError::transient_response(asset_id, "public asset delivery", &resp)
            {
                return Ok((resp.status().as_u16(), String::new(), Some(err)));
            }
            let code = resp.status().as_u16();
            let text = resp.body_mut().read_to_string()?;
            Ok((code, text, None))
        },
        |_| None,
    )
    .map_err(|e| AssetDownloadError::from_ureq(asset_id, "public asset delivery", e))?;

    if let Some(err) = maybe_transient {
        return Err(err);
    }

    let parsed: serde_json::Value = serde_json::from_str(&body_text).map_err(|_| {
        Error(format!(
            "asset {asset_id}: public asset delivery returned HTTP {http_code}"
        ))
    })?;

    let mut urls = Vec::new();
    if let Some(entries) = parsed.get("locations").and_then(|v| v.as_array()) {
        for entry in entries {
            if let Some(loc) = entry
                .get("location")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                urls.push(loc.to_owned());
            }
        }
    }

    if urls.is_empty() {
        let reason = parsed.pointer("/errors/0/message").and_then(|m| m.as_str());
        let suffix = if http_code == 200 {
            String::new()
        } else {
            format!(" (HTTP {http_code})")
        };
        let err = Error(format!(
            "asset {asset_id}: public asset delivery: {}{suffix}",
            reason.unwrap_or("no download location")
        ));
        return Err(if reason.is_some() {
            AssetDownloadError::Refused(err)
        } else {
            AssetDownloadError::Other(err)
        });
    }

    Ok(urls)
}

/// Downloads an asset body from a CDN URL with idempotent retry and gzip inflation.
fn fetch_cdn_payload(
    client: &ureq::Agent,
    asset_id: u64,
    cdn_url: &str,
) -> std::result::Result<Vec<u8>, AssetDownloadError> {
    let (http_code, payload, maybe_transient) = crate::http::retry_idempotent(
        None,
        |_| {
            let mut resp = client
                .get(cdn_url)
                .header("Accept-Encoding", "gzip")
                .call()?;
            if let Some(err) = AssetDownloadError::transient_response(asset_id, "download", &resp) {
                return Ok((resp.status().as_u16(), Vec::new(), Some(err)));
            }
            let code = resp.status().as_u16();
            if !resp.status().is_success() {
                return Ok((code, Vec::new(), None));
            }
            let mut raw = Vec::new();
            resp.body_mut()
                .with_config()
                .limit(PUBLIC_ASSET_MAX_BYTES)
                .reader()
                .read_to_end(&mut raw)
                .map_err(ureq::Error::Io)?;
            let inflated = inflate_if_gzip(raw).map_err(ureq::Error::Io)?;
            Ok((code, inflated, None))
        },
        |_| None,
    )
    .map_err(|e| AssetDownloadError::from_ureq(asset_id, "download", e))?;

    if let Some(err) = maybe_transient {
        return Err(err);
    }
    if !(200..300).contains(&http_code) {
        return Err(Error(format!(
            "asset {asset_id}: download returned HTTP {http_code}"
        ))
        .into());
    }
    Ok(payload)
}

#[cfg(test)]
mod asset_tests {
    use super::*;

    #[test]
    fn asset_delivery_refusals_are_the_json_error_message() {
        assert_eq!(
            refusal(r#"{"errors":[{"code":11,"message":"Authentication required to access Asset."}]}"#).as_deref(),
            Some("Authentication required to access Asset.")
        );
        assert_eq!(refusal(r#"{"errors":[{"code":0,"message":""}]}"#), None);
        assert_eq!(refusal("<html>"), None);
        assert_eq!(refusal(r#"{"locations":[]}"#), None);
    }

    #[test]
    fn asset_delivery_classifies_transient_http_responses() {
        for status in [401, 404, 429, 502, 503] {
            let response = ureq::http::Response::builder()
                .status(status)
                .header("retry-after", "9")
                .body(ureq::Body::builder().data(Vec::new()))
                .unwrap();
            let error = AssetDownloadError::transient_response(42, "asset delivery", &response);
            if matches!(status, 429 | 502 | 503) {
                assert!(matches!(
                    error,
                    Some(AssetDownloadError::Transient {
                        status: code,
                        retry_after: Some(header),
                        ..
                    }) if code == status && header == "9"
                ));
            } else {
                assert!(error.is_none());
            }
        }
    }
}

/// The anonymous agent, one for the process: an agent is its connection
/// pool, and a fresh one per asset paid DNS, TCP and TLS twice per asset
/// (descriptor, then CDN) — most of an asset's time on a long-latency
/// mobile link. Clones share the pool.
pub fn agent() -> ureq::Agent {
    static AGENT: std::sync::LazyLock<ureq::Agent> = std::sync::LazyLock::new(|| {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_resolve(Some(std::time::Duration::from_secs(15)))
            .timeout_connect(Some(crate::http::CONNECT_TIMEOUT))
            .timeout_recv_response(Some(std::time::Duration::from_secs(60)))
            .timeout_per_read(Some(std::time::Duration::from_secs(60)))
            .max_idle_connections_per_host(crate::http::MAX_IDLE_CONNECTIONS_PER_HOST)
            .max_idle_connections(crate::http::MAX_IDLE_CONNECTIONS)
            .user_agent(concat!("rostudio/", env!("CARGO_PKG_VERSION")))
            .build();
        crate::http::agent(config)
    });
    AGENT.clone()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionType {
    Saved,
    Published,
}

impl VersionType {
    pub fn as_str(self) -> &'static str {
        match self {
            VersionType::Saved => "Saved",
            VersionType::Published => "Published",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PlaceInfo {
    pub id: u64,
    pub name: String,
    pub is_root: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UniverseInfo {
    pub id: u64,
    pub name: String,
    pub root_place_id: Option<u64>,
    pub places: Vec<PlaceInfo>,
}

#[derive(Debug, Clone)]
pub struct PublishResult {
    pub version_number: u64,
    /// The authentication method used ("session").
    pub via: &'static str,
}

/// Why there is no session (always shown as "signed out").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignedOut {
    /// No cookie in the keyring or the import file (or the person signed out).
    NoCookie,
    /// Roblox didn't accept the cookie, or couldn't be asked.
    Rejected(String),
}

impl SignedOut {
    pub fn describe(&self) -> String {
        match self {
            SignedOut::NoCookie => format!(
                "signed out (no session: put the .ROBLOSECURITY value in {} with mode 600)",
                session::cookie_file().display()
            ),
            SignedOut::Rejected(why) => why.clone(),
        }
    }
}

/// The signed-in account: one session cookie, validated with Roblox.
pub struct Client {
    pub config: AccountConfig,
    pub session: Session,
    pub source: CookieSource,
}

impl Client {
    /// Opens the session: the cookie from the keyring (or the import file
    /// unless the person signed out), validated against
    /// users.roblox.com/v1/users/authenticated. The profile and the avatar
    /// description are cached for display, keyed to the cookie.
    pub fn open(config: AccountConfig) -> std::result::Result<Client, SignedOut> {
        let loaded = session::load_cookie(!config.signed_out)
            .map_err(|e| SignedOut::Rejected(format!("{} ({e})", session::SIGNED_OUT)))?;
        let Some((cookie, source)) = loaded else {
            return Err(SignedOut::NoCookie);
        };
        Self::open_with(config, cookie, source)
    }

    /// Validates a given cookie (tests use a made-up one).
    pub fn open_with(
        config: AccountConfig,
        cookie: Cookie,
        source: CookieSource,
    ) -> std::result::Result<Client, SignedOut> {
        let session = Session::validate(cookie).map_err(|e| SignedOut::Rejected(e.0))?;
        let avatar = session.avatar_json().ok();
        let _ = ProfileCache {
            key: session.cookie().cache_key(),
            profile: session.profile.clone(),
            avatar,
        }
        .save();
        Ok(Client {
            config,
            session,
            source,
        })
    }

    /// The display cache of the cookie the keyring holds now, if it is the
    /// cached one (shown while the session is being checked).
    pub fn cached_profile() -> Option<ProfileCache> {
        ProfileCache::load(&session::keyring_cookie()?)
    }

    pub fn who(&self) -> String {
        self.session.profile.display()
    }

    pub fn user_id(&self) -> u64 {
        self.session.profile.id
    }

    /// The signed-in person's avatar description (avatar.roblox.com/v1/avatar),
    /// from the cache when it belongs to this cookie.
    pub fn avatar_json(&self) -> Result<serde_json::Value> {
        if let Some(v) = ProfileCache::load(&self.session.cookie()).and_then(|c| c.avatar) {
            return Ok(v);
        }
        self.session.avatar_json()
    }

    /// The experiences the account owns, plus bookmarked ones.
    pub fn list_universes(&self) -> Result<Vec<UniverseInfo>> {
        let mut ids: Vec<u64> = self
            .session
            .my_universe_ids()?
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        for b in &self.config.bookmarks {
            if !ids.contains(&b.universe_id) {
                ids.push(b.universe_id);
            }
        }
        let mut out = Vec::new();
        for id in ids {
            out.push(self.universe(id)?);
        }
        Ok(out)
    }

    /// Name and places of one universe (develop endpoints, with the session).
    pub fn universe(&self, universe_id: u64) -> Result<UniverseInfo> {
        let mut info = UniverseInfo {
            id: universe_id,
            name: format!("Experience {universe_id}"),
            root_place_id: None,
            places: Vec::new(),
        };
        let (status, text) = self.session.get(&format!("{DEVELOP_URL}/{universe_id}"))?;
        if status == 200 {
            let v: serde_json::Value = serde_json::from_str(&text)?;
            if let Some(n) = v.get("name").and_then(|v| v.as_str()) {
                info.name = n.to_string();
            }
            info.root_place_id = v.get("rootPlaceId").and_then(|v| v.as_u64());
        }
        let mut cursor = String::new();
        loop {
            let mut url = format!("{DEVELOP_URL}/{universe_id}/places?limit=100&sortOrder=Asc");
            if !cursor.is_empty() {
                url.push_str(&format!("&cursor={cursor}"));
            }
            let (status, text) = self.session.get(&url)?;
            if status != 200 {
                break;
            }
            let v: serde_json::Value = serde_json::from_str(&text)?;
            for p in v
                .get("data")
                .and_then(|d| d.as_array())
                .into_iter()
                .flatten()
            {
                let Some(id) = p.get("id").and_then(|v| v.as_u64()) else {
                    continue;
                };
                info.places.push(PlaceInfo {
                    id,
                    name: p
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Place")
                        .to_string(),
                    is_root: Some(id) == info.root_place_id,
                });
            }
            match v.get("nextPageCursor").and_then(|c| c.as_str()) {
                Some(c) if !c.is_empty() => cursor = c.to_string(),
                _ => break,
            }
        }
        if info.places.is_empty() {
            if let Some(root) = info.root_place_id {
                info.places.push(PlaceInfo {
                    id: root,
                    name: info.name.clone(),
                    is_root: true,
                });
            }
        }
        for b in self
            .config
            .bookmarks
            .iter()
            .filter(|b| b.universe_id == universe_id)
        {
            if !info.places.iter().any(|p| p.id == b.place_id) {
                info.places.push(PlaceInfo {
                    id: b.place_id,
                    name: if b.name.is_empty() {
                        format!("Place {}", b.place_id)
                    } else {
                        b.name.clone()
                    },
                    is_root: Some(b.place_id) == info.root_place_id,
                });
            }
        }
        Ok(info)
    }

    /// The latest version of a place (`.rbxl` bytes) through asset delivery
    /// with the session.
    pub fn download_place(&self, place_id: u64) -> Result<Vec<u8>> {
        self.session.download_asset(place_id, None)
    }

    /// Any asset the account may read (meshes, images, clothing, accessory
    /// and dynamic-head models) through asset delivery with the session.
    pub fn download_asset(&self, asset_id: u64, version: Option<u64>) -> Result<Vec<u8>> {
        self.session.download_asset(asset_id, version)
    }

    /// Creates a personal or group experience and returns its universe
    /// ID and start place ID.
    /// A configuration error after creation includes both IDs.
    pub fn create_experience(&self, name: &str, description: &str, group: Option<u64>) -> Result<(u64, u64)> {
        crate::cloud::create_experience(
            &self.session,
            &crate::Endpoints::default(),
            name,
            description,
            group,
        )
    }

    /// Adds a place to an experience this account can edit and returns its ID.
    /// A configuration error after creation includes the new place ID.
    pub fn create_place(&self, universe: u64, name: &str) -> Result<u64> {
        crate::cloud::create_place(&self.session, &crate::Endpoints::default(), universe, name)
    }

    /// Saves or publishes a place through the signed-in session and returns
    /// the confirmed revision number. The place ID identifies the upload target.
    pub fn publish_place(
        &self,
        _universe_id: u64,
        place_id: u64,
        version_type: VersionType,
        rbxl: &[u8],
        is_xml: bool,
    ) -> Result<PublishResult> {
        let version_number = crate::cloud::upload_place(
            &self.session,
            &crate::Endpoints::default().apis,
            place_id,
            rbxl,
            is_xml,
            version_type,
        )?;
        Ok(PublishResult { version_number, via: "session" })
    }

    /// Keeps this session as a saved account (account switching).
    pub fn remember_account(&self) -> Result<()> {
        session::account_store(self.session.profile.id, &self.session.cookie())
    }

    /// Signs in with a pasted `.ROBLOSECURITY` value: validated first, then
    /// made the active session and saved for switching.
    pub fn sign_in_with(config: AccountConfig, raw: &str) -> std::result::Result<Client, SignedOut> {
        let cookie = Cookie::new(raw).ok_or(SignedOut::NoCookie)?;
        let c = Self::open_with(config, cookie, CookieSource::Keyring)?;
        session::mark_file_seen();
        if let Err(e) = session::keyring_store(&c.session.cookie()) {
            // Android: the Keystore-backed store failing mustn't lose a
            // session Roblox just accepted; it lasts until the app closes
            // and the report says why it won't be there next time.
            #[cfg(target_os = "android")]
            eprintln!("[Warn] Roblox: signed in, but {e}; the session isn't kept for next time");
            #[cfg(not(target_os = "android"))]
            return Err(SignedOut::Rejected(format!("signed in, but {e}")));
        }
        let _ = c.remember_account();
        Ok(c)
    }

    /// Switches to a saved account: its session becomes the active one and
    /// is checked with Roblox.
    pub fn switch_to(config: AccountConfig, user_id: u64) -> std::result::Result<Client, SignedOut> {
        let cookie = session::account_cookie(user_id).ok_or_else(|| {
            SignedOut::Rejected("that account's saved session is gone from the login keyring; sign in to it again".into())
        })?;
        let c = Self::open_with(config, cookie, CookieSource::Keyring)?;
        if c.session.profile.id != user_id {
            return Err(SignedOut::Rejected("the saved session belongs to another account".into()));
        }
        session::mark_file_seen();
        session::keyring_store(&c.session.cookie())
            .map_err(|e| SignedOut::Rejected(format!("signed in, but {e}")))?;
        Ok(c)
    }

    /// Removes a saved account (its keyring entry).
    pub fn forget_account(user_id: u64) {
        session::account_forget(user_id);
    }

    /// Signs out: the keyring copy and the display cache go, and the import
    /// file isn't read again until the person signs in.
    pub fn sign_out(mut config: AccountConfig) -> Result<()> {
        session::keyring_clear()?;
        ProfileCache::clear();
        config.signed_out = true;
        config.save()
    }
}

/// Avatar headshots (thumbnails `v1/users/avatar-headshot`, 150x150 PNG) for
/// the account list. Public: no cookie is sent.
pub fn headshots(user_ids: &[u64]) -> Result<Vec<(u64, Vec<u8>)>> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    let client = session::session_agent();
    let id_param = user_ids
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let batch_url = format!(
        "https://thumbnails.roblox.com/v1/users/avatar-headshot?userIds={id_param}&size=150x150&format=Png&isCircular=false"
    );
    let (_, manifest_text) = crate::http::retry_idempotent(
        None,
        |_| {
            let mut resp = client.get(&batch_url).call()?;
            let code = resp.status().as_u16();
            let body = resp.body_mut().read_to_string()?;
            Ok((code, body))
        },
        |(code, _)| Some(*code),
    )?;
    let parsed: serde_json::Value = serde_json::from_str(&manifest_text)?;
    let mut images = Vec::new();
    for entry in parsed
        .get("data")
        .and_then(|d| d.as_array())
        .into_iter()
        .flatten()
    {
        let (Some(uid), Some(img_url)) = (
            entry.get("targetId").and_then(|x| x.as_u64()),
            entry.get("imageUrl").and_then(|x| x.as_str()),
        ) else {
            continue;
        };
        let fetched = crate::http::retry_idempotent(
            None,
            |_| {
                let mut resp = client.get(img_url).call()?;
                let code = resp.status().as_u16();
                if code != 200 {
                    return Ok((code, Vec::new()));
                }
                let png = resp.body_mut().with_config().limit(4 << 20).read_to_vec()?;
                Ok((code, png))
            },
            |(code, _)| Some(*code),
        );
        if let Ok((200, png)) = fetched {
            images.push((uid, png));
        }
    }
    Ok(images)
}
