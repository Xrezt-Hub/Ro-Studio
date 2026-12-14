//! Places stored on Roblox, the way Studio opens them (docs/MECHANICS.md, round
//! 27): finding experiences (owned, group, shared with the account, recent),
//! resolving a place to its experience and creator, downloading a version,
//! a local cache so a place reopens offline, the Team Create status, and
//! saving a new version after checking nobody saved in between.
//!
//! Every host goes through [`Endpoints`], so tests point them at a local
//! [`crate::mock::MockServer`]: nothing here writes to Roblox in a test.
//! Creation and place uploads both use the signed-in session.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::VersionType;
use crate::asset_upload::{self, ASSETS_PATH, OPERATIONS_PATH};
use crate::session::Session;
use crate::{Error, Result};

/// The hosts, as base URLs without a trailing slash.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub apis: String,
    pub develop: String,
    pub games: String,
    pub groups: String,
    pub thumbnails: String,
    pub assetdelivery: String,
    pub data: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            apis: "https://apis.roblox.com".into(),
            develop: "https://develop.roblox.com".into(),
            games: "https://games.roblox.com".into(),
            groups: "https://groups.roblox.com".into(),
            thumbnails: "https://thumbnails.roblox.com".into(),
            assetdelivery: "https://assetdelivery.roblox.com".into(),
            data: "https://data.roblox.com".into(),
        }
    }
}

impl Endpoints {
    /// Every host under one local server: `{base}/apis/…`, `{base}/develop/…`.
    pub fn mock(base: &str) -> Endpoints {
        let h = |n: &str| format!("{base}/{n}");
        Endpoints {
            apis: h("apis"),
            develop: h("develop"),
            games: h("games"),
            groups: h("groups"),
            thumbnails: h("thumbnails"),
            assetdelivery: h("assetdelivery"),
            data: h("data"),
        }
    }
}

/// Which experiences a list shows, as the tabs of Studio's Start Page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExperienceSource {
    Mine,
    Shared,
    Group(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CreatorKind {
    #[default]
    User,
    Group,
}

impl CreatorKind {
    pub fn parse(s: &str) -> CreatorKind {
        if s.eq_ignore_ascii_case("group") {
            CreatorKind::Group
        } else {
            CreatorKind::User
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            CreatorKind::User => "User",
            CreatorKind::Group => "Group",
        }
    }

    /// `Enum.CreatorType` value (User 0, Group 1).
    pub fn enum_value(self) -> u32 {
        match self {
            CreatorKind::User => 0,
            CreatorKind::Group => 1,
        }
    }
}

/// Which server-side place an open document is: what Studio knows of a
/// place opened from Roblox, and what Team Create will build on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CloudOrigin {
    pub universe_id: u64,
    pub place_id: u64,
    /// The asset version that was opened (or last saved).
    pub version: u64,
    /// The place's name.
    pub name: String,
    /// The experience's name.
    #[serde(default)]
    pub experience: String,
    #[serde(default)]
    pub root_place_id: u64,
    pub creator_id: u64,
    pub creator_type: CreatorKind,
    #[serde(default)]
    pub creator_name: String,
    /// Team Create on for the universe when it was opened (None: unknown).
    #[serde(default)]
    pub team_create: Option<bool>,
    /// A downloaded copy of a Team Create place, not its live session: it
    /// saves to a file; Save to Roblox only when the person says so.
    #[serde(default)]
    pub local_copy: bool,
}

impl CloudOrigin {
    pub fn creator_label(&self) -> String {
        match (self.creator_type, self.creator_name.is_empty()) {
            (CreatorKind::User, false) => format!("@{}", self.creator_name),
            (CreatorKind::Group, false) => format!("{} (group)", self.creator_name),
            (k, true) => format!("{} {}", k.as_str(), self.creator_id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Experience {
    pub id: u64,
    pub name: String,
    pub root_place_id: Option<u64>,
    pub creator_type: CreatorKind,
    pub creator_id: u64,
    pub creator_name: String,
    /// ISO time of the last update, as Roblox gives it.
    pub updated: String,
    /// apis universes/v1/search says whether Team Create is on.
    pub team_create: Option<bool>,
}

impl Experience {
    fn from_json(v: &serde_json::Value) -> Option<Experience> {
        // develop.roblox.com universes and apis universes/v1/search share
        // this shape; games.roblox.com nests the creator.
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        Some(Experience {
            id: v.get("id")?.as_u64()?,
            name: s("name"),
            root_place_id: v.get("rootPlaceId").and_then(|x| x.as_u64()),
            creator_type: CreatorKind::parse(&s("creatorType")),
            creator_id: v.get("creatorTargetId").and_then(|x| x.as_u64()).unwrap_or(0),
            creator_name: s("creatorName"),
            updated: s("updated"),
            team_create: v.get("isTeamCreateEnabled").and_then(|x| x.as_bool()),
        })
    }
}

/// Most recently updated first, as Studio lists them. `updated` is ISO time,
/// so comparing the strings compares the times.
fn newest_first(mut list: Vec<Experience>) -> Vec<Experience> {
    list.sort_by(|a, b| b.updated.cmp(&a.updated));
    list
}

#[derive(Debug, Clone, PartialEq)]
pub struct CloudPlace {
    pub id: u64,
    pub universe_id: u64,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceConfig {
    pub id: u64,
    pub universe_id: u64,
    pub name: String,
    pub description: String,
    pub max_player_count: u32,
    pub allow_copying: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaceUpdate {
    pub name: Option<String>,
    pub description: Option<String>,
    pub max_player_count: Option<u32>,
    pub allow_copying: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatePlaceOutcome {
    pub place_id: u64,
    pub patch_warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupInfo {
    pub id: u64,
    pub name: String,
    pub role: String,
    /// The role may edit the group's experiences (`manageGroupGames`).
    pub can_edit: Option<bool>,
}

/// One saved version of a place.
#[derive(Debug, Clone, PartialEq)]
pub struct VersionInfo {
    pub version: u64,
    /// ISO time.
    pub created: String,
    pub published: bool,
    /// "Auto", "Manual", "Published" (place-version-history) when known.
    pub kind: String,
}

/// Team Create, as Studio's Start Page finds it for a universe.
/// A collaborator entry returned by Roblox Develop API v2 universe permissions.
/// A Roblox user hit returned by Friends or Users Search autocomplete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserSearchHit {
    pub id: u64,
    pub username: String,
    pub display_name: String,
    pub is_friend: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UniverseCollaborator {
    pub subject_type: String,
    pub subject_id: u64,
    pub name: String,
    pub action: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TeamCreateStatus {
    /// develop `universes/multiget/teamcreate` (None: Roblox shows it only
    /// to people who can edit the experience).
    pub enabled: Option<bool>,
    /// team-create-service `GetCanCollaborate`.
    pub can_collaborate: Option<bool>,
    /// Its `Error` when it says no ("NotAuthorized", …).
    pub reason: Option<String>,
    /// develop `universes/{id}/permissions`.
    pub can_manage: Option<bool>,
    pub can_cloud_edit: Option<bool>,
}

impl TeamCreateStatus {
    /// One line for the Output and the place's info.
    pub fn describe(&self) -> String {
        let tc = match self.enabled {
            Some(true) => "Team Create is on. Open the live session to save with your signed-in account.",
            Some(false) => "Team Create is off: saving to Roblox makes a new version of the place",
            None => "Team Create status unknown (Roblox only shows it to people who can edit this experience)",
        };
        if self.can_edit() == Some(false) {
            format!("{tc}. This account can't edit this experience, so Roblox will refuse a save")
        } else {
            tc.to_string()
        }
    }

    pub fn can_edit(&self) -> Option<bool> {
        match (self.can_manage, self.can_cloud_edit) {
            (Some(a), Some(b)) => Some(a || b),
            (Some(a), None) | (None, Some(a)) => Some(a),
            _ => None,
        }
    }
}

/// How a place opens, as Studio decides: a universe with Team Create on
/// is joined live (its saved file isn't what others are editing); any
/// other place downloads its latest saved version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    Download,
    JoinTeamCreate,
}

pub fn open_mode(team_create: Option<bool>, as_copy: bool) -> OpenMode {
    if team_create == Some(true) && !as_copy {
        OpenMode::JoinTeamCreate
    } else {
        OpenMode::Download
    }
}

/// What saving did.
#[derive(Debug, Clone, PartialEq)]
pub enum SaveOutcome {
    Saved { version: u64 },
    /// Someone saved since the document was opened: nothing was sent.
    Conflict { opened: u64, server: u64 },
}

/// Calls for cloud places over a session (a downloader copy, so long
/// downloads don't hold the account's lock).
pub struct CloudApi {
    pub session: Session,
    pub ep: Endpoints,
}

fn json(text: &str) -> Option<serde_json::Value> {
    serde_json::from_str(text).ok()
}

/// Roblox's error message in a reply body, if it has one.
fn error_message(text: &str) -> Option<String> {
    let v = json(text)?;
    v.pointer("/errors/0/message")
        .or_else(|| v.get("message"))
        .or_else(|| v.get("Message"))
        .and_then(|m| m.as_str())
        .filter(|m| !m.is_empty())
        .map(str::to_string)
}

const BASEPLATE_TEMPLATE_ID: u64 = 95206881;

const PLACE_PATCH_DELAYS_MS: [u64; 4] = [500, 1000, 1500, 2000];

const FULL_PLACE_CONFIG_KEYS: [&str; 6] = [
    "name",
    "description",
    "maxPlayerCount",
    "allowCopying",
    "socialSlotType",
    "customSocialSlotsCount",
];

fn is_retryable_metadata_status(status: Option<u16>) -> bool {
    match status {
        None => true,
        Some(403 | 404 | 429) => true,
        Some(code) if (500..=599).contains(&code) => true,
        _ => false,
    }
}

/// Returns true when a place name looks like Roblox's default placeholder title.
pub fn is_placeholder_place_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("baseplate")
        || trimmed.contains("'s Place")
        || trimmed.contains("\u{2019}s Place")
}

fn send_json_with_backoff(
    session: &Session,
    method: &str,
    url: &str,
    action: &str,
    payload: &Value,
) -> std::result::Result<String, (Option<u16>, Error)> {
    for (idx, delay_ms) in PLACE_PATCH_DELAYS_MS.iter().copied().enumerate() {
        match write_json_status(session, method, url, action, payload) {
            Ok(body) => return Ok(body),
            Err((status, err)) => {
                if !is_retryable_metadata_status(status) {
                    return Err((status, err));
                }
                std::thread::sleep(Duration::from_millis(delay_ms));
                let _ = idx;
            }
        }
    }
    write_json_status(session, method, url, action, payload)
}

/// Applies a partial metadata patch to a place via develop v2 PATCH, falling
/// back to a read-merge-write v2 PATCH on HTTP 400/500 and a v1 POST when
/// only `name`/`description` are being updated.
fn patch_place_metadata(
    session: &Session,
    ep: &Endpoints,
    place_id: u64,
    action: &str,
    patch: &serde_json::Map<String, Value>,
) -> Result<()> {
    if patch.is_empty() {
        return Ok(());
    }

    let mut clean_patch = patch.clone();
    if let Some(raw_name) = clean_patch.get("name") {
        let trimmed = raw_name.as_str().map(str::trim).unwrap_or("");
        if trimmed.is_empty() {
            return Err(Error::new("Enter a name for the place"));
        }
        clean_patch.insert("name".to_owned(), Value::String(trimmed.to_owned()));
    }

    let v2_endpoint = format!("{}/v2/places/{place_id}", ep.develop);
    let patch_obj = Value::Object(clean_patch.clone());
    let (primary_status, primary_err) =
        match send_json_with_backoff(session, "PATCH", &v2_endpoint, action, &patch_obj) {
            Ok(_) => return Ok(()),
            Err(failure) => failure,
        };

    let mut fetched_existing: Option<serde_json::Map<String, Value>> = None;

    if matches!(primary_status, Some(400 | 500)) {
        if let Ok((200, raw)) = session.get(&v2_endpoint) {
            if let Some(Value::Object(current)) = json(&raw) {
                let mut combined = serde_json::Map::new();
                for key in FULL_PLACE_CONFIG_KEYS {
                    if let Some(val) = current.get(key).filter(|v| !v.is_null()) {
                        combined.insert(key.to_owned(), val.clone());
                    }
                }
                for (k, v) in &clean_patch {
                    combined.insert(k.clone(), v.clone());
                }
                if let Some(trimmed) = combined
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    combined.insert("name".to_owned(), Value::String(trimmed.to_owned()));
                }
                fetched_existing = Some(current);
                if write_json_status(
                    session,
                    "PATCH",
                    &v2_endpoint,
                    action,
                    &Value::Object(combined),
                )
                .is_ok()
                {
                    return Ok(());
                }
            }
        }
    }

    let name_desc_only = clean_patch
        .keys()
        .all(|k| k == "name" || k == "description");
    if name_desc_only {
        let resolved_name = clean_patch
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| {
                fetched_existing
                    .as_ref()
                    .and_then(|obj| obj.get("name"))
                    .and_then(Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let resolved_desc = clean_patch
            .get("description")
            .and_then(Value::as_str)
            .or_else(|| {
                fetched_existing
                    .as_ref()
                    .and_then(|obj| obj.get("description"))
                    .and_then(Value::as_str)
            })
            .unwrap_or("");
        if let Some(name) = resolved_name {
            let v1_endpoint = format!("{}/v1/places/{place_id}", ep.develop);
            let v1_body = json!({ "name": name, "description": resolved_desc });
            if write_json_status(session, "POST", &v1_endpoint, action, &v1_body).is_ok() {
                return Ok(());
            }
        }
    }

    Err(primary_err)
}

pub(crate) fn create_experience(
    session: &Session,
    ep: &Endpoints,
    name: &str,
    description: &str,
    group: Option<u64>,
) -> Result<(u64, u64)> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(Error::new("Enter a name for the experience"));
    }

    let mut create_url = format!("{}/universes/v1/universes/create", ep.apis);
    if let Some(gid) = group {
        create_url.push_str(&format!("?groupId={gid}"));
    }
    let body = write_json(
        session,
        "POST",
        &create_url,
        "Create experience",
        json!({ "templatePlaceId": BASEPLATE_TEMPLATE_ID }),
    )?;
    let reply = json(&body).unwrap_or_default();
    let universe = created_id(&reply, "universeId", "Create experience")?;
    let root_place = created_id(&reply, "rootPlaceId", &format!("Create experience {universe}"))?;

    let cfg_url = format!("{}/v2/universes/{universe}/configuration", ep.develop);
    let cfg_action = format!(
        "Experience {universe} (start place {root_place}) was created, but setting its name and description"
    );
    let cfg_payload = json!({ "name": trimmed, "description": description });
    send_json_with_backoff(session, "PATCH", &cfg_url, &cfg_action, &cfg_payload)
        .map_err(|(_, e)| e)?;

    // Best-effort rename of the root place so it mirrors the experience name.
    let mut root_fields = serde_json::Map::new();
    root_fields.insert("name".to_owned(), json!(trimmed));
    if !description.trim().is_empty() {
        root_fields.insert("description".to_owned(), json!(description));
    }
    let rename_label = format!("Experience {universe} root place {root_place} rename");
    if let Err(err) = patch_place_metadata(session, ep, root_place, &rename_label, &root_fields) {
        eprintln!("[rostudio-account] {err}");
    }

    Ok((universe, root_place))
}

pub(crate) fn create_place(
    session: &Session,
    ep: &Endpoints,
    universe: u64,
    name: &str,
) -> Result<u64> {
    let result = create_place_with_description(session, ep, universe, name, "")?;
    if let Some(warning) = result.patch_warning {
        return Err(Error::new(warning));
    }
    Ok(result.place_id)
}

fn create_place_with_description(
    session: &Session,
    ep: &Endpoints,
    universe: u64,
    name: &str,
    description: &str,
) -> Result<CreatePlaceOutcome> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(Error::new("Enter a name for the place"));
    }
    if universe == 0 {
        return Err(Error::new("Select an experience for the new place"));
    }

    let endpoint = format!("{}/universes/v1/user/universes/{universe}/places", ep.apis);
    let raw = write_json(
        session,
        "POST",
        &endpoint,
        "Create place",
        json!({ "templatePlaceId": BASEPLATE_TEMPLATE_ID }),
    )?;
    let reply = json(&raw).unwrap_or_default();
    let place_id = created_id(&reply, "placeId", "Create place")?;

    let mut fields = serde_json::Map::new();
    fields.insert("name".to_owned(), json!(trimmed));
    if !description.trim().is_empty() {
        fields.insert("description".to_owned(), json!(description));
    }
    let action = format!("Place {place_id} was created in experience {universe}, but setting its name");
    let patch_warning = patch_place_metadata(session, ep, place_id, &action, &fields)
        .err()
        .map(|e| e.0);

    Ok(CreatePlaceOutcome {
        place_id,
        patch_warning,
    })
}

fn created_id(reply: &Value, field: &str, action: &str) -> Result<u64> {
    reply
        .get(field)
        .and_then(Value::as_u64)
        .filter(|&id| id != 0)
        .ok_or_else(|| {
            Error::new(format!(
                "{action} succeeded but Roblox did not return a valid {field}"
            ))
        })
}

fn write_json_status(
    session: &Session,
    method: &str,
    url: &str,
    action: &str,
    payload: &Value,
) -> std::result::Result<String, (Option<u16>, Error)> {
    let serialized = payload.to_string();
    let (status, text) = session
        .send_csrf(method, url, "application/json", serialized.as_bytes())
        .map_err(|e| (None, Error::new(format!("{action} failed: {e}"))))?;
    if !(200..300).contains(&status) {
        let suffix = error_message(&text)
            .map(|msg| format!(": {msg}"))
            .unwrap_or_default();
        return Err((
            Some(status),
            Error::new(format!("{action} returned HTTP {status}{suffix}")),
        ));
    }
    Ok(text)
}

fn write_json(
    session: &Session,
    method: &str,
    url: &str,
    action: &str,
    payload: Value,
) -> Result<String> {
    write_json_status(session, method, url, action, &payload).map_err(|(_, e)| e)
}

/// How many group requests go out at once: enough that ~90 groups load
/// in a couple of seconds, few enough to stay clear of Roblox's limits.
pub const GROUP_FANOUT: usize = 8;

/// `f` over `items` on up to [`GROUP_FANOUT`] threads, results in order.
pub fn fan_out<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: Vec<std::sync::Mutex<Option<R>>> = items.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..GROUP_FANOUT.min(items.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                let r = f(item);
                *out[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            });
        }
    });
    out.into_iter()
        .map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).expect("every item ran"))
        .collect()
}

impl CloudApi {
    /// The third argument is retained for existing callers.
    pub fn new(session: Session, ep: Endpoints, _publish_key: Option<String>) -> CloudApi {
        CloudApi { session, ep }
    }

    fn get_json(&self, url: &str, what: &str) -> Result<serde_json::Value> {
        // A 429 (rate limited) is retried after 1, 2 and 4 s: the Start Page
        // asks for many group lists at once.
        let mut wait = 1;
        let (status, text) = loop {
            let (status, text) = self.session.get(url)?;
            if status != 429 || wait > 4 {
                break (status, text);
            }
            std::thread::sleep(Duration::from_secs(wait));
            wait *= 2;
        };
        if status != 200 {
            let why = error_message(&text).map(|m| format!(": {m}")).unwrap_or_default();
            return Err(Error(format!("{what} answered HTTP {status}{why}")));
        }
        json(&text).ok_or_else(|| Error(format!("{what}: unexpected reply")))
    }

    /// develop pages (`data` + `nextPageCursor`) until the last.
    fn develop_pages(&self, base: &str, what: &str) -> Result<Vec<serde_json::Value>> {
        let mut out = Vec::new();
        let mut cursor = String::new();
        let mut seen_cursors = HashSet::new();
        for _ in 0..50 {
            let sep = if base.contains('?') { '&' } else { '?' };
            let mut url = format!("{base}{sep}limit=50&sortOrder=Asc");
            if !cursor.is_empty() {
                url.push_str(&format!("&cursor={cursor}"));
            }
            let v = self.get_json(&url, what)?;
            out.extend(v.get("data").and_then(|d| d.as_array()).cloned().unwrap_or_default());
            match v.get("nextPageCursor").and_then(|c| c.as_str()) {
                Some(c) if !c.is_empty() && seen_cursors.insert(c.to_string()) => {
                    cursor = c.to_string();
                }
                _ => break,
            }
        }
        Ok(out)
    }

    /// My Experiences: develop `v1/user/universes` (owned by the account).
    pub fn my_experiences(&self) -> Result<Vec<Experience>> {
        let base = format!("{}/v1/user/universes", self.ep.develop);
        let rows = self.develop_pages(&base, "develop.roblox.com/v1/user/universes")?;
        Ok(newest_first(rows.iter().filter_map(Experience::from_json).collect()))
    }

    /// One page of a list, most recently updated first, as Studio's Start
    /// Page asks for it (apis `universes/v1/search`, docs/TEAMCREATE.md).
    /// Returns the page and whether Roblox has more after it.
    pub fn experiences_page(&self, src: ExperienceSource, page: u32, page_size: u32) -> Result<(Vec<Experience>, bool)> {
        let uid = self.session.profile.id;
        let (creator_type, target) = match src {
            ExperienceSource::Mine => ("User", uid),
            ExperienceSource::Shared => ("Team", uid),
            ExperienceSource::Group(g) => ("Group", g),
        };
        let url = format!(
            "{}/universes/v1/search?creatorType={creator_type}&creatorTargetId={target}&isArchived=false&sortParam=LastUpdated&sortOrder=Desc&pageSize={page_size}&surface=StudioStartPage&PageIndex={page}",
            self.ep.apis
        );
        let v = self.get_json(&url, "apis.roblox.com/universes/v1/search")?;
        let rows: Vec<Experience> = v
            .get("data")
            .and_then(|d| d.as_array())
            .into_iter()
            .flatten()
            .filter_map(Experience::from_json)
            .collect();
        let total = v.get("totalResults").and_then(|t| t.as_u64()).unwrap_or(0);
        let more = !rows.is_empty() && ((page as u64 + 1) * page_size as u64) < total;
        Ok((rows, more))
    }

    /// The account's groups (groups `v2/users/{id}/groups/roles`), in
    /// Roblox's order. One request: `can_edit` is None here (see
    /// [`Self::groups_with_roles`]). The Start Page lists a group whenever
    /// its search ([`Self::experiences_page`]) returns experiences, so it
    /// needs nothing more.
    pub fn groups(&self) -> Result<Vec<GroupInfo>> {
        let uid = self.session.profile.id;
        let v = self.get_json(
            &format!("{}/v2/users/{uid}/groups/roles", self.ep.groups),
            "groups.roblox.com/v2/users/{id}/groups/roles",
        )?;
        Ok(v.get("data")
            .and_then(|d| d.as_array())
            .into_iter()
            .flatten()
            .filter_map(|g| {
                Some(GroupInfo {
                    id: g.pointer("/group/id")?.as_u64()?,
                    name: g.pointer("/group/name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                    role: g.pointer("/role/name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                    can_edit: None,
                })
            })
            .collect())
    }

    /// [`Self::groups`], each with whether its role may edit the group's
    /// experiences: the role's `manageGroupGames` from groups
    /// `v1/groups/{id}/membership` (None when Roblox doesn't say), asked
    /// for [`GROUP_FANOUT`] groups at a time. Editable first, as Studio's
    /// group menu.
    pub fn groups_with_roles(&self) -> Result<Vec<GroupInfo>> {
        let mut groups = self.groups()?;
        let flags = fan_out(&groups, |g| {
            let m = self
                .get_json(&format!("{}/v1/groups/{}/membership", self.ep.groups, g.id), "group membership")
                .ok()?;
            m.pointer("/permissions/groupEconomyPermissions/manageGroupGames").and_then(|b| b.as_bool())
        });
        for (g, f) in groups.iter_mut().zip(flags) {
            g.can_edit = f;
        }
        groups.sort_by_key(|g| g.can_edit != Some(true));
        Ok(groups)
    }

    /// The groups a place can be published into: those whose Start Page
    /// search returns an experience (Roblox grants edit per experience,
    /// so a role without `manageGroupGames` can still have one), and those
    /// whose role may manage the group's experiences (a new experience).
    pub fn publish_groups(&self) -> Result<Vec<GroupInfo>> {
        let groups = self.groups_with_roles()?;
        let has = fan_out(&groups, |g| {
            g.can_edit == Some(true)
                || self
                    .experiences_page(ExperienceSource::Group(g.id), 0, 1)
                    .is_ok_and(|(rows, _)| !rows.is_empty())
        });
        Ok(groups.into_iter().zip(has).filter(|(_, h)| *h).map(|(g, _)| g).collect())
    }

    /// Every experience of a group this account can open, most recently
    /// updated first, as Studio's Start Page finds them (apis
    /// `universes/v1/search`, creatorType Group). Unlike develop
    /// `v1/groups/{id}/universes` it works for a role without
    /// `manageGroupGames` that was given edit on single experiences.
    pub fn group_search_experiences(&self, group_id: u64) -> Result<Vec<Experience>> {
        let mut out = Vec::new();
        for page in 0..20 {
            let (rows, more) = self.experiences_page(ExperienceSource::Group(group_id), page, 50)?;
            out.extend(rows);
            if !more {
                break;
            }
        }
        Ok(out)
    }

    /// A group's experiences: develop `v1/groups/{groupId}/universes`.
    pub fn group_experiences(&self, group_id: u64) -> Result<Vec<Experience>> {
        let base = format!("{}/v1/groups/{group_id}/universes", self.ep.develop);
        let rows = self.develop_pages(&base, "develop.roblox.com/v1/groups/{id}/universes")?;
        Ok(newest_first(rows.iter().filter_map(Experience::from_json).collect()))
    }

    /// Shared with me: experiences the account collaborates on, as Studio's
    /// Start Page asks for them (apis `universes/v1/search`, creatorType
    /// Team with the account's own id).
    pub fn shared_experiences(&self) -> Result<Vec<Experience>> {
        let uid = self.session.profile.id;
        let mut out = Vec::new();
        for page in 0..20 {
            let url = format!(
                "{}/universes/v1/search?creatorType=Team&creatorTargetId={uid}&isArchived=false&sortParam=LastUpdated&sortOrder=Desc&pageSize=50&surface=StudioStartPage&PageIndex={page}",
                self.ep.apis
            );
            let v = self.get_json(&url, "apis.roblox.com/universes/v1/search (shared)")?;
            let rows = v.get("data").and_then(|d| d.as_array()).cloned().unwrap_or_default();
            out.extend(rows.iter().filter_map(Experience::from_json));
            let total = v.get("totalResults").and_then(|t| t.as_u64()).unwrap_or(0);
            if rows.is_empty() || out.len() as u64 >= total {
                break;
            }
        }
        Ok(out)
    }

    /// A universe's places: develop `v1/universes/{id}/places`.
    pub fn places(&self, universe_id: u64) -> Result<Vec<CloudPlace>> {
        let base = format!("{}/v1/universes/{universe_id}/places", self.ep.develop);
        let rows = self.develop_pages(&base, "develop.roblox.com/v1/universes/{id}/places")?;
        let mut seen = HashSet::new();
        Ok(rows
            .iter()
            .filter_map(|p| {
                let id = p.get("id")?.as_u64()?;
                if !seen.insert(id) {
                    return None;
                }
                Some(CloudPlace {
                    id,
                    universe_id,
                    name: p.get("name").and_then(|n| n.as_str()).unwrap_or("Place").to_string(),
                    description: p.get("description").and_then(|d| d.as_str()).unwrap_or("").to_string(),
                })
            })
            .collect())
    }

    /// Creates a subplace in `universe_id` and patches its name/description,
    /// returning the new `place_id` even if the follow-up metadata PATCH warns.
    pub fn create_place(&self, universe_id: u64, name: &str, description: &str) -> Result<u64> {
        let outcome =
            create_place_with_description(&self.session, &self.ep, universe_id, name, description)?;
        if let Some(warning) = outcome.patch_warning {
            eprintln!("[rostudio-account] {warning}");
        }
        Ok(outcome.place_id)
    }

    /// Creates a subplace in `universe_id` and returns both the new `place_id`
    /// and any non-fatal warning from the follow-up metadata PATCH.
    pub fn create_place_with_outcome(
        &self,
        universe_id: u64,
        name: &str,
        description: &str,
    ) -> Result<CreatePlaceOutcome> {
        create_place_with_description(&self.session, &self.ep, universe_id, name, description)
    }

    /// Reads place configuration from develop `GET /v2/places/{place_id}`.
    pub fn get_place_config(&self, place_id: u64) -> Result<PlaceConfig> {
        if place_id == 0 {
            return Err(Error::new("Invalid place ID"));
        }
        let endpoint = format!("{}/v2/places/{place_id}", self.ep.develop);
        let obj = self.get_json(&endpoint, "develop.roblox.com/v2/places/{id}")?;
        Ok(PlaceConfig {
            id: obj.get("id").and_then(Value::as_u64).unwrap_or(place_id),
            universe_id: obj.get("universeId").and_then(Value::as_u64).unwrap_or(0),
            name: obj
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            description: obj
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            max_player_count: obj
                .get("maxPlayerCount")
                .and_then(Value::as_u64)
                .map(|n| n as u32)
                .unwrap_or(50),
            allow_copying: obj
                .get("allowCopying")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// Updates selected place fields via develop `PATCH /v2/places/{place_id}`.
    pub fn update_place(&self, place_id: u64, patch: &PlaceUpdate) -> Result<()> {
        if place_id == 0 {
            return Err(Error::new("Invalid place ID"));
        }
        let mut fields = serde_json::Map::new();
        if let Some(raw_name) = &patch.name {
            let trimmed = raw_name.trim();
            if trimmed.is_empty() {
                return Err(Error::new("Enter a name for the place"));
            }
            fields.insert("name".to_owned(), json!(trimmed));
        }
        if let Some(desc) = &patch.description {
            fields.insert("description".to_owned(), json!(desc));
        }
        if let Some(cap) = patch.max_player_count {
            if !(1..=700).contains(&cap) {
                return Err(Error::new("Max players must be between 1 and 700"));
            }
            fields.insert("maxPlayerCount".to_owned(), json!(cap));
        }
        if let Some(copying) = patch.allow_copying {
            fields.insert("allowCopying".to_owned(), json!(copying));
        }
        if fields.is_empty() {
            return Ok(());
        }
        patch_place_metadata(
            &self.session,
            &self.ep,
            place_id,
            &format!("Update place {place_id}"),
            &fields,
        )
    }

    /// Experience icons (thumbnails `v1/games/icons`, 150x150 PNG URLs).
    pub fn icon_urls(&self, universe_ids: &[u64]) -> Result<Vec<(u64, String)>> {
        let mut out = Vec::new();
        for chunk in universe_ids.chunks(50) {
            let ids: Vec<String> = chunk.iter().map(|i| i.to_string()).collect();
            let v = self.get_json(
                &format!(
                    "{}/v1/games/icons?universeIds={}&size=150x150&format=Png&isCircular=false",
                    self.ep.thumbnails,
                    ids.join(",")
                ),
                "thumbnails.roblox.com/v1/games/icons",
            )?;
            for t in v.get("data").and_then(|d| d.as_array()).into_iter().flatten() {
                if let (Some(id), Some(url)) = (
                    t.get("targetId").and_then(|x| x.as_u64()),
                    t.get("imageUrl").and_then(|x| x.as_str()),
                ) {
                    if t.get("state").and_then(|s| s.as_str()) == Some("Completed") {
                        out.push((id, url.to_string()));
                    }
                }
            }
        }
        Ok(out)
    }

    /// An image from the thumbnail CDN (no cookie).
    pub fn image(&self, url: &str) -> Result<Vec<u8>> {
        let (status, bytes) = self.session.fetch_bytes(url, false)?;
        if status != 200 {
            return Err(Error(format!("thumbnail answered HTTP {status}")));
        }
        Ok(bytes)
    }

    /// Which experience a place belongs to, its name and creator: apis
    /// `universes/v1/places/{id}/universe`, develop `v1/universes/{id}`,
    /// games `v1/games/multiget-place-details` (any place, even private).
    /// `version` is 0 until a download fills it.
    pub fn resolve(&self, place_id: u64) -> Result<CloudOrigin> {
        let (status, text) = self
            .session
            .get(&format!("{}/universes/v1/places/{place_id}/universe", self.ep.apis))?;
        let universe_id = json(&text)
            .and_then(|v| v.get("universeId").and_then(|u| u.as_u64()))
            .filter(|u| *u > 0 && status == 200)
            .ok_or_else(|| Error(format!("Roblox has no place {place_id} (HTTP {status})")))?;
        let u = self.get_json(
            &format!("{}/v1/universes/{universe_id}", self.ep.develop),
            "develop.roblox.com/v1/universes/{id}",
        )?;
        let exp = Experience::from_json(&u).ok_or_else(|| Error("unexpected universe reply".into()))?;
        let mut origin = CloudOrigin {
            universe_id,
            place_id,
            version: 0,
            name: String::new(),
            experience: exp.name.clone(),
            root_place_id: exp.root_place_id.unwrap_or(0),
            creator_id: exp.creator_id,
            creator_type: exp.creator_type,
            creator_name: exp.creator_name,
            team_create: exp.team_create,
            local_copy: false,
        };
        if let Ok((200, text)) = self.session.get(&format!(
            "{}/v1/games/multiget-place-details?placeIds={place_id}",
            self.ep.games
        )) {
            if let Some(n) = json(&text).and_then(|v| v.pointer("/0/name").and_then(|n| n.as_str()).map(str::to_string)) {
                origin.name = n;
            }
        }
        if origin.name.is_empty() {
            origin.name = self
                .places(universe_id)
                .ok()
                .and_then(|ps| ps.into_iter().find(|p| p.id == place_id).map(|p| p.name))
                .unwrap_or_else(|| {
                    if place_id == origin.root_place_id {
                        exp.name.clone()
                    } else {
                        format!("Place {place_id}")
                    }
                });
        }
        if is_placeholder_place_name(&origin.name) || origin.name == format!("Place {place_id}") {
            if let Ok(cfg) = self.get_place_config(place_id) {
                let cfg_name = cfg.name.trim();
                if !is_placeholder_place_name(cfg_name) {
                    origin.name = cfg_name.to_string();
                }
            }
        }
        if place_id == origin.root_place_id {
            if is_placeholder_place_name(&origin.name) && !is_placeholder_place_name(&exp.name) {
                origin.name = exp.name;
            } else if is_placeholder_place_name(&origin.experience) && !is_placeholder_place_name(&origin.name) {
                origin.experience = origin.name.clone();
            }
        }
        Ok(origin)
    }

    /// The asset-delivery descriptor of a place version: (version number,
    /// CDN location). Studio-style errors for places the account can't read.
    fn descriptor(&self, place_id: u64, version: Option<u64>) -> Result<(u64, String)> {
        let url = match version {
            Some(v) => format!("{}/v2/assetId/{place_id}/version/{v}", self.ep.assetdelivery),
            None => format!("{}/v2/assetId/{place_id}", self.ep.assetdelivery),
        };
        let (status, header, text) = self.session.get_with_header(&url, "roblox-assetversionnumber")?;
        let v = json(&text)
            .ok_or_else(|| Error(format!("place {place_id}: asset delivery answered HTTP {status}")))?;
        let Some(location) = v.pointer("/locations/0/location").and_then(|l| l.as_str()) else {
            let why = v
                .pointer("/errors/0/message")
                .and_then(|m| m.as_str())
                .unwrap_or("no download location");
            let code = v.pointer("/errors/0/code").and_then(|c| c.as_u64()).unwrap_or(status as u64);
            let hint = match code {
                401 | 403 | 409 => ": only the owner, the group's editors and collaborators can open a place that isn't uncopylocked",
                404 => ": no such place or version",
                _ => "",
            };
            return Err(Error(format!(
                "Roblox won't give this account place {place_id}{} ({why}){hint}",
                version.map(|v| format!(" version {v}")).unwrap_or_default()
            )));
        };
        let number = header
            .and_then(|h| h.trim().parse().ok())
            .or(version)
            .unwrap_or(0);
        Ok((number, location.to_string()))
    }

    /// The newest version number on Roblox (only the descriptor is fetched,
    /// not the file).
    pub fn latest_version(&self, place_id: u64) -> Result<u64> {
        Ok(self.descriptor(place_id, None)?.0)
    }

    /// A place file: the latest version, or the one asked for. Returns the
    /// bytes and the version they are.
    pub fn download(&self, place_id: u64, version: Option<u64>) -> Result<(Vec<u8>, u64)> {
        let (number, location) = self.descriptor(place_id, version)?;
        let (status, bytes) = self.session.fetch_bytes(&location, false)?;
        if !(200..300).contains(&status) {
            return Err(Error(format!("place {place_id}: download answered HTTP {status}")));
        }
        Ok((bytes, number))
    }

    /// The version list, newest first. Studio's version history
    /// (apis `place-version-history-api/v1/{placeId}/history`), else
    /// develop `v1/assets/{id}/saved-versions`. Both are only for people
    /// who can edit the place; any version still opens by number.
    pub fn versions(&self, place_id: u64) -> Result<Vec<VersionInfo>> {
        let first = self.get_json(
            &format!("{}/place-version-history-api/v1/{place_id}/history?pageSize=50", self.ep.apis),
            "place version history",
        );
        let rows_of = |v: &serde_json::Value, key: &str| -> Vec<VersionInfo> {
            v.get(key)
                .and_then(|d| d.as_array())
                .into_iter()
                .flatten()
                .filter_map(|r| {
                    // place-version-history gives the number as a string ("757").
                    let num = ["version", "assetVersionNumber", "versionNumber"].iter().find_map(|k| {
                        let x = r.get(*k)?;
                        x.as_u64().or_else(|| x.as_str()?.parse().ok())
                    })?;
                    let s = |k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let created = if r.get("createdTime").is_some() { s("createdTime") } else { s("created") };
                    let kind = match r.get("saveType") {
                        Some(x) if x.is_string() => x.as_str().unwrap_or("").to_string(),
                        Some(x) => match x.as_u64() {
                            Some(1) => "Auto".to_string(),
                            Some(2) => "Manual".to_string(),
                            Some(n) => n.to_string(),
                            None => String::new(),
                        },
                        None => String::new(),
                    };
                    let published = r.get("isPublished").and_then(|x| x.as_bool()).unwrap_or(false);
                    Some(VersionInfo {
                        version: num,
                        created,
                        published,
                        kind,
                    })
                })
                .collect()
        };
        let err = match first {
            Ok(v) => return Ok(rows_of(&v, "placeVersions")),
            Err(e) => e,
        };
        match self.get_json(
            &format!("{}/v1/assets/{place_id}/saved-versions?limit=50&sortOrder=Desc", self.ep.develop),
            "develop saved-versions",
        ) {
            Ok(v) => Ok(rows_of(&v, "data")),
            Err(_) => Err(Error(format!(
                "Roblox lists versions only to people who can edit this place ({err}); a version can still be opened by its number"
            ))),
        }
    }

    /// Team Create and edit access for a universe (all read-only):
    /// develop `v1/universes/multiget/teamcreate` (Studio's own call),
    /// team-create-service `GetCanCollaborate` (a POST that only reads),
    /// develop `v1/universes/{id}/permissions`.
    pub fn team_create(&self, universe_id: u64) -> TeamCreateStatus {
        let mut st = TeamCreateStatus::default();
        if let Ok(v) = self.get_json(
            &format!("{}/v1/universes/multiget/teamcreate?ids={universe_id}", self.ep.develop),
            "teamcreate",
        ) {
            st.enabled = v
                .get("data")
                .and_then(|d| d.as_array())
                .into_iter()
                .flatten()
                .find(|r| r.get("id").and_then(|i| i.as_u64()) == Some(universe_id))
                .and_then(|r| r.get("isEnabled").and_then(|b| b.as_bool()));
        }
        if st.enabled.is_none() {
            let url = format!("{}/v1/universes/{universe_id}/teamcreate", self.ep.develop);
            if let Ok(settings) = self.get_json(&url, "teamcreate") {
                st.enabled = settings.get("isEnabled").and_then(|v| v.as_bool());
            }
        }
        let body = format!("{{\"universeId\":{universe_id}}}");
        let uid = self.session.profile.id.to_string();
        if let Ok((200, text)) = self.session.post_csrf_with(
            &format!("{}/team-create-service/v1/GetCanCollaborate", self.ep.apis),
            "application/json",
            body.as_bytes(),
            &[("robloxctx-authenticated-userid", uid.as_str())],
        ) {
            if let Some(v) = json(&text) {
                st.can_collaborate = v.get("CanCollaborate").and_then(|b| b.as_bool());
                st.reason = v
                    .get("Error")
                    .and_then(|e| e.as_str())
                    .filter(|e| !e.is_empty() && *e != "None")
                    .map(str::to_string);
            }
        }
        if let Ok(v) = self.get_json(
            &format!("{}/v1/universes/{universe_id}/permissions", self.ep.develop),
            "permissions",
        ) {
            st.can_manage = v.get("canManage").and_then(|b| b.as_bool());
            st.can_cloud_edit = v.get("canCloudEdit").and_then(|b| b.as_bool());
        }
        st
    }

    /// Toggles Team Create on or off for `universe_id` via develop v1
    /// (`PATCH /v1/universes/{id}/teamcreate`, falling back to `POST`).
    pub fn set_team_create(&self, universe_id: u64, enabled: bool) -> Result<bool> {
        if universe_id == 0 {
            return Err(Error::new("Missing universe ID"));
        }
        let endpoint = format!("{}/v1/universes/{universe_id}/teamcreate", self.ep.develop);
        let payload = serde_json::json!({ "isEnabled": enabled }).to_string();
        let (mut code, mut body) = self
            .session
            .send_csrf("PATCH", &endpoint, "application/json", payload.as_bytes())?;
        if matches!(code, 404 | 405 | 501) {
            if let Ok((alt_code, alt_body)) = self
                .session
                .send_csrf("POST", &endpoint, "application/json", payload.as_bytes())
            {
                code = alt_code;
                body = alt_body;
            }
        }
        if (200..300).contains(&code) {
            Ok(enabled)
        } else {
            let reason = extract_user_facing_error(&body)
                .unwrap_or_else(|| format!("HTTP {code}: {}", body.trim()));
            Err(Error(format!("Could not update Team Create: {reason}")))
        }
    }

    /// Lists collaborators and permission grants on `universe_id`.
    pub fn list_collaborators(&self, universe_id: u64) -> Result<Vec<UniverseCollaborator>> {
        if universe_id == 0 {
            return Err(Error::new("Missing universe ID"));
        }
        let endpoint = format!("{}/v2/universes/{universe_id}/permissions", self.ep.develop);
        let entries = match self.develop_pages(&endpoint, "universe permissions") {
            Ok(pages) => pages,
            Err(_) => self
                .get_json(&endpoint, "universe permissions")?
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        };
        Ok(entries
            .iter()
            .filter_map(parse_collaborator_entry)
            .collect())
    }

    /// Resolves a Roblox username (with optional leading `@`) or numeric ID to `(user_id, username)`.
    pub fn resolve_user(&self, query: &str) -> Result<(u64, String)> {
        let cleaned = query.trim().trim_start_matches('@');
        if cleaned.is_empty() {
            return Err(Error::new("Enter a Roblox username or User ID"));
        }
        if let Ok(uid) = cleaned.parse::<u64>() {
            let endpoint = format!("https://users.roblox.com/v1/users/{uid}");
            let name = self
                .get_json(&endpoint, "user lookup")
                .ok()
                .and_then(|v| v.get("name").and_then(Value::as_str).map(str::to_owned))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("User {uid}"));
            return Ok((uid, name));
        }

        let payload = serde_json::json!({
            "usernames": [cleaned],
            "excludeBannedUsers": true
        })
        .to_string();
        let (code, body) = self.session.post_csrf(
            "https://users.roblox.com/v1/usernames/users",
            "application/json",
            payload.as_bytes(),
        )?;
        if !(200..300).contains(&code) {
            let reason =
                extract_user_facing_error(&body).unwrap_or_else(|| format!("HTTP {code}"));
            return Err(Error(format!("User lookup failed: {reason}")));
        }
        let parsed: Value = serde_json::from_str(&body)
            .map_err(|_| Error::new("Invalid response from Roblox Users API"))?;
        let record = parsed
            .get("data")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .ok_or_else(|| Error(format!("Roblox user '{cleaned}' not found")))?;
        let uid = record
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| Error(format!("Roblox user '{cleaned}' missing ID")))?;
        let name = record
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(cleaned)
            .to_owned();
        Ok((uid, name))
    }

    /// Returns the authenticated user's Roblox friends list for collaborator autocomplete.
    pub fn list_friends(&self, my_user_id: u64) -> Result<Vec<UserSearchHit>> {
        if my_user_id == 0 {
            return Ok(Vec::new());
        }
        let endpoint = format!("https://friends.roblox.com/v1/users/{my_user_id}/friends");
        let parsed = self.get_json(&endpoint, "friends list")?;
        let hits = parsed
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|node| parse_user_search_hit(node, None, |_| true))
            .collect();
        Ok(hits)
    }

    /// Searches Roblox users by numeric ID, exact username, or keyword prefix,
    /// prioritizing friends in the returned top-8 slice.
    pub fn search_users(
        &self,
        keyword: &str,
        friend_ids: &std::collections::HashSet<u64>,
    ) -> Result<Vec<UserSearchHit>> {
        let cleaned = keyword.trim().trim_start_matches('@');
        if cleaned.len() < 2 {
            return Ok(Vec::new());
        }

        let mut results = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();

        if cleaned.parse::<u64>().is_ok() {
            if let Ok((uid, uname)) = self.resolve_user(cleaned) {
                seen_ids.insert(uid);
                results.push(UserSearchHit {
                    id: uid,
                    display_name: uname.clone(),
                    username: uname,
                    is_friend: friend_ids.contains(&uid),
                });
            }
            return Ok(results);
        }

        if !cleaned.contains(' ') {
            let exact_body = serde_json::json!({
                "usernames": [cleaned],
                "excludeBannedUsers": true
            })
            .to_string();
            if let Ok((200..=299, text)) = self.session.post_csrf(
                "https://users.roblox.com/v1/usernames/users",
                "application/json",
                exact_body.as_bytes(),
            ) {
                if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                    for node in parsed
                        .get("data")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(hit) = parse_user_search_hit(node, Some(cleaned), |id| {
                            friend_ids.contains(&id)
                        }) {
                            if seen_ids.insert(hit.id) {
                                results.push(hit);
                            }
                        }
                    }
                }
            }
        }

        let search_url = format!(
            "https://users.roblox.com/v1/users/search?keyword={}&limit=10",
            url_encode_query(cleaned)
        );
        if let Ok(parsed) = self.get_json(&search_url, "user search") {
            for node in parsed
                .get("data")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(hit) =
                    parse_user_search_hit(node, None, |id| friend_ids.contains(&id))
                {
                    if seen_ids.insert(hit.id) {
                        results.push(hit);
                    }
                }
            }
        }

        results.sort_by_key(|hit| !hit.is_friend);
        results.truncate(8);
        Ok(results)
    }

    /// Sends a permission mutation (`POST` or `DELETE`) against
    /// `/v2/universes/{universe_id}/permissions_batched`, falling back to
    /// `/v2/universes/{universe_id}/permissions`.
    fn mutate_universe_permission(
        &self,
        universe_id: u64,
        method: &str,
        subject_type: &str,
        subject_id: u64,
        action: &str,
        stop_on_non_404: bool,
    ) -> std::result::Result<(), String> {
        let payload = serde_json::json!([{
            "subjectType": subject_type,
            "subjectId": subject_id.to_string(),
            "action": action,
        }])
        .to_string();
        let candidates = [
            format!(
                "{}/v2/universes/{universe_id}/permissions_batched",
                self.ep.develop
            ),
            format!("{}/v2/universes/{universe_id}/permissions", self.ep.develop),
        ];
        let mut last_err = String::new();
        for url in &candidates {
            match self
                .session
                .send_csrf(method, url, "application/json", payload.as_bytes())
            {
                Ok((code, _)) if (200..300).contains(&code) => return Ok(()),
                Ok((code, text)) => {
                    last_err = extract_user_facing_error(&text)
                        .unwrap_or_else(|| format!("HTTP {code}: {}", text.trim()));
                    if stop_on_non_404 && !matches!(code, 404 | 405 | 501) {
                        break;
                    }
                }
                Err(e) => {
                    last_err = e.to_string();
                }
            }
        }
        Err(last_err)
    }

    /// Invites a Roblox user (by username or User ID) to `universe_id` with `"Edit"` or `"Play"` access.
    pub fn invite_collaborator(
        &self,
        universe_id: u64,
        username_or_id: &str,
        action: &str,
    ) -> Result<UniverseCollaborator> {
        if universe_id == 0 {
            return Err(Error::new("Missing universe ID"));
        }
        let (user_id, username) = self.resolve_user(username_or_id)?;
        match self.mutate_universe_permission(universe_id, "POST", "User", user_id, action, true) {
            Ok(()) => Ok(UniverseCollaborator {
                subject_type: "User".to_owned(),
                subject_id: user_id,
                name: username,
                action: action.to_owned(),
            }),
            Err(reason) => {
                let is_edit_restriction = action.eq_ignore_ascii_case("Edit")
                    && (reason.contains("PermissionResolution")
                        || reason.contains("cannot be granted to this subject"));
                if is_edit_restriction {
                    Err(Error(format!(
                        "Roblox blocked Edit access for {username} (on personal games, they must be on your Roblox Friends list and age-eligible — try Play access or add them as a friend first)."
                    )))
                } else {
                    Err(Error(format!("Could not invite {username}: {reason}")))
                }
            }
        }
    }

    /// Changes an existing collaborator's permission action by granting `new_action`
    /// and revoking `old_action`.
    pub fn update_collaborator_role(
        &self,
        universe_id: u64,
        subject_type: &str,
        subject_id: u64,
        old_action: &str,
        new_action: &str,
    ) -> Result<()> {
        if universe_id == 0 {
            return Err(Error::new("Missing universe ID"));
        }
        if old_action.eq_ignore_ascii_case(new_action) {
            return Ok(());
        }
        self.mutate_universe_permission(
            universe_id,
            "POST",
            subject_type,
            subject_id,
            new_action,
            true,
        )
        .map_err(|reason| Error(format!("Could not update collaborator role: {reason}")))?;
        self.remove_collaborator(universe_id, subject_type, subject_id, old_action)
    }

    /// Revokes a collaborator's permission from `universe_id`, falling back to
    /// the Team Create memberships endpoint for user `Edit` removals.
    pub fn remove_collaborator(
        &self,
        universe_id: u64,
        subject_type: &str,
        subject_id: u64,
        action: &str,
    ) -> Result<()> {
        if universe_id == 0 {
            return Err(Error::new("Missing universe ID"));
        }
        let err = match self.mutate_universe_permission(
            universe_id,
            "DELETE",
            subject_type,
            subject_id,
            action,
            false,
        ) {
            Ok(()) => return Ok(()),
            Err(reason) => reason,
        };
        if subject_type == "User" && action.eq_ignore_ascii_case("Edit") {
            let legacy_url = format!(
                "{}/v1/universes/{universe_id}/teamcreate/memberships",
                self.ep.develop
            );
            let legacy_body = serde_json::json!({ "userId": subject_id }).to_string();
            if let Ok((code, _)) = self.session.send_csrf(
                "DELETE",
                &legacy_url,
                "application/json",
                legacy_body.as_bytes(),
            ) {
                if (200..300).contains(&code) {
                    return Ok(());
                }
            }
        }
        Err(Error(format!("Could not remove collaborator: {err}")))
    }

    /// Saves (Saved) or publishes (Published) the place as a new version.
    /// First the server's newest version is compared with the one opened:
    /// if someone saved in between, nothing is sent and the conflict comes
    /// back, unless `overwrite`.
    pub fn save_place(
        &self,
        origin: &CloudOrigin,
        bytes: &[u8],
        is_xml: bool,
        vt: VersionType,
        overwrite: bool,
    ) -> Result<SaveOutcome> {
        let server = self.latest_version(origin.place_id)?;
        if !overwrite && server != origin.version {
            return Ok(SaveOutcome::Conflict {
                opened: origin.version,
                server,
            });
        }
        let version = self.upload_place(origin.universe_id, origin.place_id, bytes, is_xml, vt)?;
        Ok(SaveOutcome::Saved { version })
    }

    fn patch_universe_config_map(
        &self,
        universe_id: u64,
        action: &str,
        mut fields: serde_json::Map<String, Value>,
    ) -> Result<()> {
        if universe_id == 0 {
            return Err(Error::new("Missing universe ID"));
        }
        let endpoint = format!("{}/v2/universes/{universe_id}/configuration", self.ep.develop);
        let injected_engine_avatar = fields.contains_key("universeAvatarType")
            && !fields.contains_key("engineAvatarSettings");
        if injected_engine_avatar {
            fields.insert(
                "engineAvatarSettings".to_owned(),
                Value::String("{}".to_owned()),
            );
        }

        let dispatch = |map: &serde_json::Map<String, Value>| -> Result<(u16, String)> {
            let raw = Value::Object(map.clone()).to_string();
            self.session
                .send_csrf("PATCH", &endpoint, "application/json", raw.as_bytes())
                .map_err(|e| Error::new(format!("{action} failed: {e}")))
        };

        let (code, body) = dispatch(&fields)?;
        if (200..300).contains(&code) {
            return Ok(());
        }
        if injected_engine_avatar
            && code == 400
            && body.to_ascii_lowercase().contains("engineavatarsettings")
        {
            fields.remove("engineAvatarSettings");
            let (retry_code, retry_body) = dispatch(&fields)?;
            if (200..300).contains(&retry_code) {
                return Ok(());
            }
            let suffix = error_message(&retry_body)
                .map(|m| format!(": {m}"))
                .unwrap_or_default();
            return Err(Error::new(format!(
                "{action} returned HTTP {retry_code}{suffix}"
            )));
        }
        let suffix = error_message(&body)
            .map(|m| format!(": {m}"))
            .unwrap_or_default();
        Err(Error::new(format!("{action} returned HTTP {code}{suffix}")))
    }

    /// Updates the universe's avatar rig setting (`0` = R6, `1` = R15, `2` = PlayerChoice)
    /// via `PATCH /v2/universes/{universe_id}/configuration`.
    pub fn set_universe_avatar_type(&self, universe_id: u64, game_avatar_type: u32) -> Result<()> {
        if universe_id == 0 {
            return Err(Error::new("Missing universe ID"));
        }
        let wire_mode = match game_avatar_type {
            0 => "MorphToR6",
            1 => "MorphToR15",
            2 => "PlayerChoice",
            _ => return Ok(()),
        };
        let mut fields = serde_json::Map::new();
        fields.insert(
            "universeAvatarType".to_owned(),
            Value::String(wire_mode.to_owned()),
        );
        self.patch_universe_config_map(
            universe_id,
            &format!("Sync universe {universe_id} avatar type ({wire_mode})"),
            fields,
        )
    }

    /// Fetches universe configuration from develop v1 and backfills `permissions`
    /// from develop v2 when omitted by v1.
    pub fn get_universe_config(&self, universe_id: u64) -> Result<serde_json::Value> {
        let mut config = self.get_json(
            &format!("{}/v1/universes/{universe_id}/configuration", self.ep.develop),
            "universe configuration",
        )?;
        if config.get("permissions").is_none() {
            let v2_url = format!("{}/v2/universes/{universe_id}/configuration", self.ep.develop);
            if let Ok(v2_cfg) = self.get_json(&v2_url, "universe configuration v2") {
                if let (Some(obj), Some(perms)) =
                    (config.as_object_mut(), v2_cfg.get("permissions").cloned())
                {
                    obj.insert("permissions".to_owned(), perms);
                }
            }
        }
        Ok(config)
    }

    /// Patches only the supplied universe configuration fields via develop v2.
    pub fn patch_universe_config(&self, universe_id: u64, patch: serde_json::Value) -> Result<()> {
        if universe_id == 0 {
            return Err(Error::new("Missing universe ID"));
        }
        let mut fields = match patch {
            Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        if let Some(raw_name) = fields.get("name") {
            let trimmed = raw_name.as_str().map(str::trim).unwrap_or("");
            if trimmed.is_empty() {
                return Err(Error::new("Enter a name for the experience"));
            }
            fields.insert("name".to_owned(), Value::String(trimmed.to_owned()));
        }
        self.patch_universe_config_map(
            universe_id,
            &format!("Update universe {universe_id} configuration"),
            fields,
        )
    }

    /// Downloads historical place version `version` and re-uploads it as a new
    /// published version, returning the newly published version number.
    pub fn revert_place_version(
        &self,
        universe_id: u64,
        place_id: u64,
        version: u64,
    ) -> Result<u64> {
        let (bytes, _) = self.download(place_id, Some(version))?;
        self.upload_place(
            universe_id,
            place_id,
            &bytes,
            is_xml(&bytes),
            VersionType::Published,
        )
    }

    /// Uploads to an explicitly selected destination, with the requested
    /// version type. The destination has no opened version to compare.
    pub fn upload_place(
        &self,
        _universe_id: u64,
        place_id: u64,
        bytes: &[u8],
        is_xml: bool,
        vt: VersionType,
    ) -> Result<u64> {
        upload_place(&self.session, &self.ep.apis, place_id, bytes, is_xml, vt)
    }

    /// Creates a new asset (Decal, Audio, Model, etc.) via Roblox's user-auth
    /// assets endpoint and polls the operation until it finishes, returning
    /// the new asset ID.
    ///
    /// For `"Image"` and `"Decal"` uploads, Roblox's Assets API requires
    /// `assetType: "Decal"` and returns the wrapper Decal asset ID; this method
    /// resolves the Decal via AssetDelivery and returns the underlying Image
    /// asset ID required by `Decal.Texture`, `Texture.Texture`,
    /// `ImageLabel.Image`, `MeshPart.TextureID`, and `SurfaceAppearance.*Map`.
    pub fn upload_asset(
        &self,
        asset_type: &str,
        display_name: &str,
        description: &str,
        group_id: Option<u64>,
        filename: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<u64> {
        upload_asset_with_data(
            &self.session,
            &self.ep.apis,
            &self.ep.data,
            &self.ep.assetdelivery,
            asset_type,
            display_name,
            description,
            group_id,
            filename,
            mime,
            bytes,
        )
    }

    /// Uploads an image texture to Roblox as a Decal and resolves the
    /// underlying Image asset ID required by Roblox texture/image properties.
    #[allow(clippy::too_many_arguments)]
    pub fn upload_image(
        &self,
        display_name: &str,
        description: &str,
        group_id: Option<u64>,
        filename: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<u64> {
        self.upload_asset("Image", display_name, description, group_id, filename, mime, bytes)
    }

    pub fn upload_mesh(
        &self,
        display_name: &str,
        description: &str,
        group_id: Option<u64>,
        bytes: &[u8],
    ) -> Result<u64> {
        self.upload_asset(
            "Mesh",
            display_name,
            description,
            group_id,
            "mesh.mesh",
            "application/octet-stream",
            bytes,
        )
    }

    /// Resolves a Roblox Decal asset ID to its underlying Image asset ID by
    /// fetching the Decal payload from AssetDelivery and extracting its inner
    /// `Texture`/`TextureContent` URI. Returns `decal_asset_id` if the asset
    /// is already raw image data.
    pub fn resolve_decal_image_id(&self, decal_asset_id: u64) -> Result<u64> {
        resolve_decal_image_id_at(&self.session, &self.ep.assetdelivery, decal_asset_id)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn upload_asset(
    session: &Session,
    apis: &str,
    asset_type: &str,
    display_name: &str,
    description: &str,
    group_id: Option<u64>,
    filename: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<u64> {
    upload_asset_with_data(
        session,
        apis,
        "https://data.roblox.com",
        "https://assetdelivery.roblox.com",
        asset_type,
        display_name,
        description,
        group_id,
        filename,
        mime,
        bytes,
    )
}

#[allow(clippy::too_many_arguments)]
fn upload_asset_with_data(
    session: &Session,
    apis: &str,
    data_base: &str,
    assetdelivery_base: &str,
    asset_type: &str,
    display_name: &str,
    description: &str,
    group_id: Option<u64>,
    filename: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<u64> {
    if asset_type.eq_ignore_ascii_case("Mesh") {
        return upload_mesh_legacy_at(
            session,
            data_base,
            display_name,
            description,
            group_id,
            bytes,
        );
    }

    let cookie = session.cookie();
    let redact_err = |detail: String| {
        if cookie.appears_in(&detail) || session.cookie().appears_in(&detail) {
            Error::new("Asset upload failed")
        } else {
            let preview: String = detail.chars().take(300).collect();
            Error::new(format!("Asset upload: {preview}"))
        }
    };

    if asset_type == "Model"
        && matches!(
            mime,
            "model/x-rbxm" | "model/x-rbxmx" | "application/octet-stream"
        )
    {
        match upload_model_legacy_at(
            session,
            data_base,
            display_name,
            description,
            group_id,
            bytes,
        ) {
            Ok(id) => return Ok(id),
            Err(err) => {
                let reason = if cookie.appears_in(&err.0) || session.cookie().appears_in(&err.0) {
                    "redacted"
                } else {
                    err.0.as_str()
                };
                eprintln!(
                    "[rostudio-account] Warn: legacy Upload.ashx model upload failed ({reason}); falling back to Open Cloud v1"
                );
            }
        }
    }

    // Open Cloud user-auth rejects assetType "Image"; upload as "Decal" and unwrap the inner Image ID.
    let unwrap_decal =
        asset_type.eq_ignore_ascii_case("Image") || asset_type.eq_ignore_ascii_case("Decal");
    let wire_type = if asset_type.eq_ignore_ascii_case("Image") {
        "Decal"
    } else {
        asset_type
    };
    let creator = match group_id {
        Some(gid) => serde_json::json!({ "groupId": gid.to_string() }),
        None => serde_json::json!({ "userId": session.profile.id.to_string() }),
    };
    let metadata = serde_json::json!({
        "assetType": wire_type,
        "displayName": display_name,
        "description": description,
        "creationContext": {
            "creator": creator,
            "expectedPrice": 0,
        },
    });
    let (content_type, body) = asset_upload::multipart(&metadata, filename, mime, bytes);

    let check_http = |code: u16, reply: String| {
        if (200..300).contains(&code) {
            return Ok(reply);
        }
        let reason = error_message(&reply).unwrap_or(reply);
        Err(redact_err(format!("HTTP {code}: {}", reason.trim())))
    };

    let endpoint = format!("{apis}{ASSETS_PATH}");
    let (status, reply_text) = session
        .send_csrf_with_timeout(
            "POST",
            &endpoint,
            &content_type,
            &body,
            Some(Duration::from_secs(120)),
        )
        .map_err(|e| redact_err(e.0))?;

    if asset_type == "Animation" && (400..500).contains(&status) && status != 401 {
        return upload_animation_legacy_at(
            session,
            data_base,
            display_name,
            description,
            group_id,
            bytes,
        )
        .or_else(|fallback_err| {
            let reason = error_message(&reply_text).unwrap_or(reply_text);
            let short: String = reason.trim().chars().take(140).collect();
            Err(redact_err(format!(
                "HTTP {status}: {short} (legacy fallback failed: {})",
                fallback_err.0
            )))
        });
    }

    let initial = check_http(status, reply_text)?;
    let completed = asset_upload::wait_for_operation(
        &initial,
        &format!("{apis}{OPERATIONS_PATH}"),
        |poll_url| {
            let (st, poll_body) = session
                .get_with_timeout(poll_url, Some(Duration::from_secs(20)))
                .map_err(|e| redact_err(e.0))?;
            check_http(st, poll_body)
        },
        redact_err,
    )?;

    let asset_id = completed
        .pointer("/response/assetId")
        .or_else(|| completed.pointer("/response/id"))
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .filter(|&id| id > 0)
        .ok_or_else(|| Error::new("Asset upload: completed operation has no valid assetId"))?;

    if unwrap_decal {
        if let Ok(image_id) = resolve_decal_image_id_at(session, assetdelivery_base, asset_id) {
            if image_id > 0 {
                return Ok(image_id);
            }
        }
    }
    Ok(asset_id)
}

fn is_raw_image_header(data: &[u8]) -> bool {
    data.starts_with(b"\x89PNG\r\n\x1a\n")
        || (data.len() >= 3 && data[0] == 0xFF && data[1] == 0xD8 && data[2] == 0xFF)
        || (data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP")
        || data.starts_with(b"GIF8")
        || data.starts_with(b"BM")
}

/// Extracts the inner Image asset ID from a Decal XML or binary RBXM payload
/// (inflating gzip and stripping any UTF-8 BOM). Returns `None` if `bytes`
/// already represent raw image data or contain no image reference.
pub fn extract_image_id_from_decal_bytes(bytes: &[u8]) -> Option<u64> {
    let inflated;
    let payload: &[u8] = if bytes.starts_with(&[0x1f, 0x8b]) {
        use std::io::Read;
        let mut out = Vec::new();
        if flate2::read::GzDecoder::new(bytes)
            .read_to_end(&mut out)
            .is_ok()
            && !out.is_empty()
        {
            inflated = out;
            &inflated
        } else {
            bytes
        }
    } else {
        bytes
    };

    let payload = payload.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(payload);
    if is_raw_image_header(payload) {
        return None;
    }

    let text = String::from_utf8_lossy(payload);
    for (open_tag, close_tag) in [("<url>", "</url>"), ("<uri>", "</uri>")] {
        let mut cursor = text.as_ref();
        while let Some(start) = cursor.find(open_tag) {
            let after = &cursor[start + open_tag.len()..];
            let Some(end) = after.find(close_tag) else {
                break;
            };
            if let Some(id) = parse_asset_uri_id(after[..end].trim()) {
                return Some(id);
            }
            cursor = &after[end + close_tag.len()..];
        }
    }

    scan_text_for_asset_id(&text)
}

fn parse_asset_uri_id(uri: &str) -> Option<u64> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(id) = trimmed.parse::<u64>() {
        if id > 0 {
            return Some(id);
        }
    }
    scan_text_for_asset_id(trimmed)
}

fn scan_text_for_asset_id(text: &str) -> Option<u64> {
    let lowered = text.to_ascii_lowercase();
    let leading_id = |slice: &str| -> Option<u64> {
        let digits: String = slice.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse::<u64>().ok().filter(|&id| id > 0)
    };

    if let Some(idx) = lowered.find("rbxassetid://") {
        if let Some(id) = leading_id(&lowered[idx + "rbxassetid://".len()..]) {
            return Some(id);
        }
    }

    for marker in ["asset/?", "asset?"] {
        let mut rest = lowered.as_str();
        while let Some(idx) = rest.find(marker) {
            let tail = &rest[idx + marker.len()..];
            let end = tail
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '"' | '\'' | '\0'))
                .unwrap_or(tail.len());
            let query = tail[..end].replace("&amp;", "&");
            for pair in query.split('&') {
                if let Some(val) = pair.strip_prefix("id=") {
                    if let Some(id) = leading_id(val) {
                        return Some(id);
                    }
                }
            }
            rest = &tail[end..];
        }
    }
    None
}

fn resolve_decal_image_id_at(
    session: &Session,
    assetdelivery_base: &str,
    decal_asset_id: u64,
) -> Result<u64> {
    let descriptor_url = format!("{assetdelivery_base}/v2/assetId/{decal_asset_id}");
    let mut last_failure: Option<Error> = None;

    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(300 * attempt as u64));
        }
        let (code, body) = match session.get_with_timeout(&descriptor_url, Some(Duration::from_secs(15))) {
            Ok(pair) => pair,
            Err(err) => {
                last_failure = Some(err);
                continue;
            }
        };
        if !(200..300).contains(&code) {
            last_failure = Some(Error::new(format!(
                "Decal {decal_asset_id} resolution returned HTTP {code}"
            )));
            if matches!(code, 404 | 409 | 429) || code >= 500 {
                continue;
            }
            break;
        }
        let Some(parsed) = json(&body) else {
            last_failure = Some(Error::new(format!(
                "Decal {decal_asset_id} resolution returned non-JSON"
            )));
            continue;
        };
        let Some(cdn_url) = parsed.pointer("/locations/0/location").and_then(Value::as_str) else {
            last_failure = Some(Error::new(format!(
                "Decal {decal_asset_id} resolution returned no download location"
            )));
            continue;
        };
        let (dl_code, payload) = match session.fetch_bytes(cdn_url, false) {
            Ok(pair) => pair,
            Err(err) => {
                last_failure = Some(err);
                continue;
            }
        };
        if !(200..300).contains(&dl_code) {
            last_failure = Some(Error::new(format!(
                "Decal {decal_asset_id} CDN fetch returned HTTP {dl_code}"
            )));
            continue;
        }
        return Ok(extract_image_id_from_decal_bytes(&payload).unwrap_or(decal_asset_id));
    }

    Err(last_failure
        .unwrap_or_else(|| Error::new(format!("Could not resolve Decal {decal_asset_id}"))))
}

fn url_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn parse_legacy_upload_id(body: &str) -> Option<u64> {
    let trimmed = body.trim();
    if let Ok(id) = trimmed.parse::<u64>() {
        if id > 0 {
            return Some(id);
        }
    }
    let parsed = serde_json::from_str::<Value>(trimmed).ok()?;
    parsed
        .as_u64()
        .or_else(|| {
            ["AssetId", "assetId", "id"].iter().find_map(|key| {
                let node = parsed.get(*key)?;
                node.as_u64().or_else(|| node.as_str()?.parse().ok())
            })
        })
        .filter(|&id| id > 0)
}

/// Legacy fallback for uploading Animation assets via `data.roblox.com/Data/Upload.ashx`.
pub fn upload_animation_legacy(
    session: &Session,
    display_name: &str,
    description: &str,
    group_id: Option<u64>,
    bytes: &[u8],
) -> Result<u64> {
    upload_animation_legacy_at(
        session,
        "https://data.roblox.com",
        display_name,
        description,
        group_id,
        bytes,
    )
}

#[allow(clippy::too_many_arguments)]
fn upload_legacy_asset_at(
    session: &Session,
    data_base: &str,
    legacy_type: &str,
    allow_comments: bool,
    user_agent: Option<&str>,
    display_name: &str,
    description: &str,
    group_id: Option<u64>,
    bytes: &[u8],
) -> Result<u64> {
    let cookie = session.cookie();
    let wrap_err = |detail: String| {
        if cookie.appears_in(&detail) || session.cookie().appears_in(&detail) {
            Error::new(format!("{legacy_type} legacy upload failed"))
        } else {
            let preview: String = detail.chars().take(300).collect();
            Error::new(format!("{legacy_type} legacy upload: {preview}"))
        }
    };

    let comments_flag = if allow_comments { "True" } else { "False" };
    let mut url = format!(
        "{data_base}/Data/Upload.ashx?assetid=0&type={legacy_type}&name={}&description={}&ispublic=False&allowComments={comments_flag}",
        url_encode_query(display_name),
        url_encode_query(description),
    );
    if let Some(gid) = group_id {
        url.push_str(&format!("&groupId={gid}"));
    }

    let (code, body) = session
        .send_csrf_with_timeout_and_user_agent(
            "POST",
            &url,
            "application/octet-stream",
            bytes,
            Some(Duration::from_secs(120)),
            user_agent,
        )
        .map_err(|e| wrap_err(e.0))?;

    if !(200..300).contains(&code) {
        let reason = error_message(&body).unwrap_or(body);
        return Err(wrap_err(format!("HTTP {code}: {}", reason.trim())));
    }

    parse_legacy_upload_id(&body).ok_or_else(|| {
        wrap_err(format!(
            "returned no valid assetId: {}",
            body.trim().chars().take(120).collect::<String>()
        ))
    })
}

fn upload_model_legacy_at(
    session: &Session,
    data_base: &str,
    display_name: &str,
    description: &str,
    group_id: Option<u64>,
    bytes: &[u8],
) -> Result<u64> {
    upload_legacy_asset_at(
        session,
        data_base,
        "Model",
        true,
        Some(crate::session::ROBLOX_WININET_USER_AGENT),
        display_name,
        description,
        group_id,
        bytes,
    )
}

fn upload_mesh_legacy_at(
    session: &Session,
    data_base: &str,
    display_name: &str,
    description: &str,
    group_id: Option<u64>,
    bytes: &[u8],
) -> Result<u64> {
    upload_legacy_asset_at(
        session,
        data_base,
        "Mesh",
        false,
        Some(crate::session::ROBLOX_WININET_USER_AGENT),
        display_name,
        description,
        group_id,
        bytes,
    )
}

fn upload_animation_legacy_at(
    session: &Session,
    data_base: &str,
    display_name: &str,
    description: &str,
    group_id: Option<u64>,
    bytes: &[u8],
) -> Result<u64> {
    upload_legacy_asset_at(
        session,
        data_base,
        "Animation",
        false,
        None,
        display_name,
        description,
        group_id,
        bytes,
    )
}

pub(crate) fn upload_place(
    session: &Session,
    apis: &str,
    place_id: u64,
    bytes: &[u8],
    is_xml: bool,
    vt: VersionType,
) -> Result<u64> {
    let published = vt == VersionType::Published;
    let request = serde_json::json!({
        "assetType": "Place",
        "assetId": place_id,
        "published": published,
        "creationContext": {},
    });
    let (filename, mime) = if is_xml {
        ("place.rbxlx", "application/xml")
    } else {
        ("place.rbxl", "application/octet-stream")
    };
    if bytes.len() > asset_upload::PLACE_SIZE_LIMIT {
        return Err(Error::new(format!(
            "Place Publishing: the place is {:.1} MB; Roblox accepts places up to {} MB",
            bytes.len() as f64 / 1_048_576.0,
            asset_upload::PLACE_SIZE_LIMIT / 1_048_576
        )));
    }
    let cookie = session.cookie();
    let error = |detail: String| {
        if cookie.appears_in(&detail) || session.cookie().appears_in(&detail) {
            Error::new("Place Publishing failed")
        } else {
            let detail: String = detail.chars().take(300).collect();
            Error::new(format!("Place Publishing: {detail}"))
        }
    };
    let check_reply = |status, body: String| {
        if (200..300).contains(&status) {
            return Ok(body);
        }
        let detail = error_message(&body).unwrap_or(body);
        Err(error(format!("HTTP {status}: {}", detail.trim())))
    };
    let url = format!("{apis}{ASSETS_PATH}/{place_id}");
    let initial = if bytes.len() > asset_upload::MULTIPART_THRESHOLD {
        // Over 7 MiB Studio uses the chunked route; the form endpoint
        // refuses bodies over 50 MiB.
        asset_upload::multipart_upload(
            session,
            apis,
            "PATCH",
            &format!("{url}:multipartUpload"),
            request,
            mime,
            bytes,
            error,
            check_reply,
        )?
    } else {
        let (content_type, body) = asset_upload::multipart(&request, filename, mime, bytes);
        let (status, text) = session
            .send_csrf_with_timeout("PATCH", &url, &content_type, &body, Some(Duration::from_secs(120)))
            .map_err(|e| error(e.0))?;
        check_reply(status, text)?
    };
    let operation = asset_upload::wait_for_operation(
        &initial,
        &format!("{apis}{OPERATIONS_PATH}"),
        |url| {
            let (status, body) = session
                .get_with_timeout(url, Some(Duration::from_secs(20)))
                .map_err(|e| error(e.0))?;
            check_reply(status, body)
        },
        error,
    )?;
    let version = operation
        .pointer("/response/revisionId")
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .filter(|v| *v > 0)
        .ok_or_else(|| Error::new("Place Publishing: completed operation has no valid revisionId"))?;
    if operation.pointer("/response/isPublished").and_then(Value::as_bool).unwrap_or(false) != published {
        return Err(Error::new(format!(
            "Place Publishing: revision {version} did not confirm isPublished={published}"
        )));
    }
    Ok(version)
}

/// A place reference typed or pasted by the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceRef {
    pub place_id: u64,
    pub universe_id: Option<u64>,
}

/// Reads a bare place id, `roblox.com/games/<id>/…` (any locale prefix,
/// `games/start?placeId=<id>`), or `create.roblox.com/…/experiences/<u>/places/<id>/…`.
pub fn parse_place_ref(input: &str) -> std::result::Result<PlaceRef, String> {
    let s = input.trim().trim_matches(|c| c == '<' || c == '>' || c == '"');
    let bad = || {
        format!(
            "{s:?} isn't a place ID or link: paste a roblox.com/games/… or create.roblox.com/…/places/… link, or the number"
        )
    };
    let num = |t: &str| t.parse::<u64>().ok().filter(|n| *n > 0);
    if let Some(n) = num(s) {
        return Ok(PlaceRef {
            place_id: n,
            universe_id: None,
        });
    }
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    // A `#fragment` is never part of the path or query (the game page's
    // tabs add `#!/about`, `#!/store`, ...).
    let rest = rest.split_once('#').map_or(rest, |(r, _)| r);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    if !(host == "roblox.com" || host.ends_with(".roblox.com")) {
        return Err(bad());
    }
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    for kv in query.split('&') {
        if let Some((k, v)) = kv.split_once('=') {
            if k.eq_ignore_ascii_case("placeId") {
                if let Some(n) = num(v) {
                    return Ok(PlaceRef {
                        place_id: n,
                        universe_id: None,
                    });
                }
            }
        }
    }
    let segs: Vec<&str> = path.split('/').filter(|x| !x.is_empty()).collect();
    let after = |name: &str| {
        segs.iter()
            .position(|x| x.eq_ignore_ascii_case(name))
            .and_then(|i| segs.get(i + 1))
            .and_then(|x| num(x))
    };
    if let Some(p) = after("places") {
        return Ok(PlaceRef {
            place_id: p,
            universe_id: after("experiences"),
        });
    }
    if let Some(p) = after("games") {
        return Ok(PlaceRef {
            place_id: p,
            universe_id: None,
        });
    }
    Err(bad())
}

/// A cloud place opened before (File > Open from Roblox > Recent).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentPlace {
    pub origin: CloudOrigin,
    /// Unix seconds.
    pub opened_at: u64,
}

/// Downloaded places: `~/.cache/rostudio/places/<placeId>/v<N>.rbxl` with
/// `origin.json`, and `places/recent.json`. A place reopens from here when
/// Roblox can't be reached.
#[derive(Debug, Clone)]
pub struct PlaceCache {
    pub root: PathBuf,
}

/// Versions kept per place.
const KEEP_VERSIONS: usize = 5;
const KEEP_RECENT: usize = 20;

impl Default for PlaceCache {
    fn default() -> Self {
        let base = std::env::var("ROSTUDIO_CACHE_DIR")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                dirs::cache_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("rostudio")
            });
        PlaceCache {
            root: base.join("places"),
        }
    }
}

fn is_xml(bytes: &[u8]) -> bool {
    let trimmed = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes).trim_ascii_start();
    !bytes.starts_with(b"<roblox!") && !trimmed.starts_with(b"<roblox!")
}

impl PlaceCache {
    pub fn dir(&self, place_id: u64) -> PathBuf {
        self.root.join(place_id.to_string())
    }

    fn file(&self, place_id: u64, version: u64, xml: bool) -> PathBuf {
        self.dir(place_id)
            .join(format!("v{version}.{}", if xml { "rbxlx" } else { "rbxl" }))
    }

    /// Keeps a version's bytes and the origin; returns the file.
    pub fn store(&self, origin: &CloudOrigin, bytes: &[u8]) -> Result<PathBuf> {
        let dir = self.dir(origin.place_id);
        std::fs::create_dir_all(&dir)?;
        let path = self.file(origin.place_id, origin.version, is_xml(bytes));
        std::fs::write(&path, bytes)?;
        std::fs::write(dir.join("origin.json"), serde_json::to_string_pretty(origin)?)?;
        let mut vs = self.cached_versions(origin.place_id);
        while vs.len() > KEEP_VERSIONS {
            let old = vs.remove(vs.len() - 1);
            if old != origin.version {
                for xml in [false, true] {
                    let _ = std::fs::remove_file(self.file(origin.place_id, old, xml));
                }
            }
        }
        Ok(path)
    }

    /// Cached version numbers, newest first.
    pub fn cached_versions(&self, place_id: u64) -> Vec<u64> {
        let mut out: Vec<u64> = std::fs::read_dir(self.dir(place_id))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let stem = n.strip_suffix(".rbxl").or_else(|| n.strip_suffix(".rbxlx"))?;
                stem.strip_prefix('v')?.parse().ok()
            })
            .collect();
        out.sort_unstable_by(|a, b| b.cmp(a));
        out.dedup();
        out
    }

    /// A cached copy: the version asked for, else the newest. The origin
    /// carries the version of the bytes.
    pub fn load(&self, place_id: u64, version: Option<u64>) -> Option<(CloudOrigin, Vec<u8>, PathBuf)> {
        let text = std::fs::read_to_string(self.dir(place_id).join("origin.json")).ok()?;
        let mut origin: CloudOrigin = serde_json::from_str(&text).ok()?;
        let v = match version {
            Some(v) => v,
            None => *self.cached_versions(place_id).first()?,
        };
        let path = [false, true]
            .into_iter()
            .map(|xml| self.file(place_id, v, xml))
            .find(|p| p.exists())?;
        let bytes = std::fs::read(&path).ok()?;
        origin.version = v;
        Some((origin, bytes, path))
    }

    fn recent_path(&self) -> PathBuf {
        self.root.join("recent.json")
    }

    /// Recently opened cloud places, newest first.
    pub fn recent(&self) -> Vec<RecentPlace> {
        std::fs::read_to_string(self.recent_path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Puts a place at the top of Recent.
    pub fn remember(&self, origin: &CloudOrigin) -> Result<()> {
        let mut list = self.recent();
        list.retain(|r| r.origin.place_id != origin.place_id);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        list.insert(
            0,
            RecentPlace {
                origin: origin.clone(),
                opened_at: now,
            },
        );
        list.truncate(KEEP_RECENT);
        std::fs::create_dir_all(&self.root)?;
        std::fs::write(self.recent_path(), serde_json::to_string_pretty(&list)?)?;
        Ok(())
    }

    pub fn forget(&self, place_id: u64) -> Result<()> {
        let mut list = self.recent();
        list.retain(|r| r.origin.place_id != place_id);
        std::fs::create_dir_all(&self.root)?;
        std::fs::write(self.recent_path(), serde_json::to_string_pretty(&list)?)?;
        Ok(())
    }

    /// Updates cached place and/or experience names in `recent.json` (keeping
    /// existing order and timestamps) and in any matching cached `origin.json`.
    pub fn update_name(
        &self,
        place_id: u64,
        universe_id: u64,
        new_place_name: Option<&str>,
        new_experience_name: Option<&str>,
    ) -> Result<()> {
        let place_name = new_place_name.map(str::trim).filter(|s| !s.is_empty());
        let exp_name = new_experience_name.map(str::trim).filter(|s| !s.is_empty());
        if place_name.is_none() && exp_name.is_none() {
            return Ok(());
        }

        let apply_to_origin = |origin: &mut CloudOrigin| -> bool {
            let mut modified = false;
            if let Some(exp) = exp_name {
                if universe_id > 0 && origin.universe_id == universe_id {
                    if origin.experience != exp {
                        origin.experience = exp.to_owned();
                        modified = true;
                    }
                    if place_name.is_none()
                        && origin.root_place_id > 0
                        && origin.place_id == origin.root_place_id
                        && origin.name != exp
                    {
                        origin.name = exp.to_owned();
                        modified = true;
                    }
                }
            }
            if let Some(pname) = place_name {
                if place_id > 0 && origin.place_id == place_id && origin.name != pname {
                    origin.name = pname.to_owned();
                    modified = true;
                }
            }
            modified
        };

        let mut places_to_update = Vec::new();
        if place_id > 0 {
            places_to_update.push(place_id);
        }

        let mut recent = self.recent();
        let mut recent_dirty = false;
        for item in &mut recent {
            if apply_to_origin(&mut item.origin) {
                recent_dirty = true;
                if item.origin.place_id > 0 && !places_to_update.contains(&item.origin.place_id) {
                    places_to_update.push(item.origin.place_id);
                }
            }
        }

        if recent_dirty {
            std::fs::create_dir_all(&self.root)?;
            std::fs::write(self.recent_path(), serde_json::to_string_pretty(&recent)?)?;
        }

        for pid in places_to_update {
            let origin_file = self.dir(pid).join("origin.json");
            let Ok(raw) = std::fs::read_to_string(&origin_file) else {
                continue;
            };
            let Ok(mut origin) = serde_json::from_str::<CloudOrigin>(&raw) else {
                continue;
            };
            if apply_to_origin(&mut origin) {
                let _ = std::fs::write(&origin_file, serde_json::to_string_pretty(&origin)?);
            }
        }

        Ok(())
    }

    /// Synchronizes cached `recent.json` and matching `origin.json` entries
    /// against freshly fetched [`Experience`] records, backfilling missing
    /// `root_place_id` values and replacing placeholder root-place titles.
    pub fn sync_experience_names(&self, experiences: &[Experience]) -> Result<bool> {
        let lookup: std::collections::HashMap<u64, (&str, Option<u64>)> = experiences
            .iter()
            .filter_map(|exp| {
                let title = exp.name.trim();
                (exp.id > 0 && !title.is_empty()).then_some((exp.id, (title, exp.root_place_id)))
            })
            .collect();
        if lookup.is_empty() {
            return Ok(false);
        }

        let mut recent = self.recent();
        let mut any_changed = false;
        let mut synced_origins: Vec<(u64, String, Option<String>, Option<u64>)> = Vec::new();

        for item in &mut recent {
            let Some(&(exp_title, root_id)) = lookup.get(&item.origin.universe_id) else {
                continue;
            };
            let mut item_changed = false;
            if item.origin.root_place_id == 0 {
                if let Some(rid) = root_id.filter(|&id| id > 0) {
                    item.origin.root_place_id = rid;
                    item_changed = true;
                }
            }
            if item.origin.experience != exp_title {
                item.origin.experience = exp_title.to_owned();
                item_changed = true;
            }
            let is_root = (item.origin.root_place_id > 0
                && item.origin.place_id == item.origin.root_place_id)
                || root_id == Some(item.origin.place_id);
            let mut updated_place_title = None;
            if is_root
                && !is_placeholder_place_name(exp_title)
                && is_placeholder_place_name(&item.origin.name)
                && item.origin.name != exp_title
            {
                item.origin.name = exp_title.to_owned();
                updated_place_title = Some(exp_title.to_owned());
                item_changed = true;
            }
            if item_changed {
                any_changed = true;
                if item.origin.place_id > 0 {
                    synced_origins.push((
                        item.origin.place_id,
                        exp_title.to_owned(),
                        updated_place_title,
                        root_id.filter(|&id| id > 0),
                    ));
                }
            }
        }

        if any_changed {
            std::fs::create_dir_all(&self.root)?;
            std::fs::write(self.recent_path(), serde_json::to_string_pretty(&recent)?)?;
        }

        for (pid, exp_title, place_title, root_id) in synced_origins {
            let origin_file = self.dir(pid).join("origin.json");
            let Ok(raw) = std::fs::read_to_string(&origin_file) else {
                continue;
            };
            let Ok(mut origin) = serde_json::from_str::<CloudOrigin>(&raw) else {
                continue;
            };
            let mut dirty = false;
            if origin.root_place_id == 0 {
                if let Some(rid) = root_id {
                    origin.root_place_id = rid;
                    dirty = true;
                }
            }
            if origin.experience != exp_title {
                origin.experience = exp_title;
                dirty = true;
            }
            if let Some(title) = place_title {
                if origin.name != title {
                    origin.name = title;
                    dirty = true;
                }
            }
            if dirty {
                let _ = std::fs::write(&origin_file, serde_json::to_string_pretty(&origin)?);
            }
        }

        Ok(any_changed)
    }
}

/// Parses a single universe permission row into a `UniverseCollaborator`.
fn parse_collaborator_entry(node: &Value) -> Option<UniverseCollaborator> {
    let pick_str = |keys: &[&str]| -> String {
        for key in keys {
            if let Some(val) = node.get(*key) {
                if let Some(s) = val.as_str().filter(|s| !s.is_empty()) {
                    return s.to_owned();
                }
                if let Some(n) = val.as_u64() {
                    return n.to_string();
                }
            }
        }
        String::new()
    };

    let subject_type = {
        let raw = pick_str(&["subjectType", "SubjectType"]);
        if !raw.is_empty() {
            raw
        } else if node.get("rolesetId").is_some() {
            "Roleset".to_owned()
        } else if node.get("groupId").is_some() {
            "Group".to_owned()
        } else {
            "User".to_owned()
        }
    };

    let id_keys: &[&str] = if subject_type.eq_ignore_ascii_case("Roleset") {
        &["rolesetId", "subjectId", "SubjectId", "groupId", "userId"]
    } else if subject_type.eq_ignore_ascii_case("Group") {
        &["groupId", "subjectId", "SubjectId", "rolesetId", "userId"]
    } else {
        &["userId", "subjectId", "SubjectId", "groupId", "rolesetId"]
    };
    let subject_id = pick_str(id_keys).parse::<u64>().unwrap_or(0);
    if subject_id == 0 {
        return None;
    }

    let name = {
        let raw = pick_str(&[
            "userName",
            "username",
            "subjectName",
            "SubjectName",
            "groupName",
            "rolesetName",
            "name",
        ]);
        if raw.is_empty() {
            format!("{subject_type} #{subject_id}")
        } else {
            raw
        }
    };

    let action = {
        let raw = pick_str(&["action", "Action"]);
        if raw.is_empty() {
            "Play".to_owned()
        } else {
            raw
        }
    };

    Some(UniverseCollaborator {
        subject_type,
        subject_id,
        name,
        action,
    })
}

fn parse_user_search_hit(
    node: &Value,
    fallback_username: Option<&str>,
    is_friend: impl Fn(u64) -> bool,
) -> Option<UserSearchHit> {
    let id = node.get("id").and_then(Value::as_u64)?;
    let username = node
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or(fallback_username)?
        .to_owned();
    let display_name = node
        .get("displayName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&username)
        .to_owned();
    Some(UserSearchHit {
        id,
        username,
        display_name,
        is_friend: is_friend(id),
    })
}

fn extract_user_facing_error(body: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    if let Some(first) = parsed
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
    {
        if let Some(msg) = first
            .get("userFacingMessage")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| first.get("message").and_then(Value::as_str))
        {
            return Some(msg.to_owned());
        }
    }
    parsed
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{MockReply, MockRequest, MockServer};
    use crate::session::{Cookie, Profile};
    use std::sync::{Arc, Mutex};

    #[test]
    fn team_create_places_join_instead_of_downloading() {
        assert_eq!(open_mode(Some(true), false), OpenMode::JoinTeamCreate);
        assert_eq!(open_mode(Some(true), true), OpenMode::Download);
        assert_eq!(open_mode(Some(false), false), OpenMode::Download);
        assert_eq!(open_mode(None, false), OpenMode::Download);
    }

    #[test]
    fn place_links_parse() {
        let p = |s: &str| parse_place_ref(s).map(|r| (r.place_id, r.universe_id));
        assert_eq!(p("95206881"), Ok((95206881, None)));
        assert_eq!(p("  95206881 \n"), Ok((95206881, None)));
        assert_eq!(p("https://www.roblox.com/games/95206881/Baseplate"), Ok((95206881, None)));
        assert_eq!(p("roblox.com/games/95206881"), Ok((95206881, None)));
        assert_eq!(p("https://www.roblox.com/de/games/95206881/Baseplate?privateServerLinkCode=1"), Ok((95206881, None)));
        assert_eq!(p("https://www.roblox.com/games/start?placeId=95206881&launchData=x"), Ok((95206881, None)));
        assert_eq!(
            p("https://create.roblox.com/dashboard/creations/experiences/28220420/places/95206881/configure"),
            Ok((95206881, Some(28220420)))
        );
        assert_eq!(
            p("create.roblox.com/dashboard/creations/experiences/28220420/places/95206881/versions"),
            Ok((95206881, Some(28220420)))
        );
        assert!(p("").is_err());
        assert!(p("0").is_err());
        assert!(p("https://example.com/games/1").is_err());
        assert!(p("https://www.roblox.com/catalog").is_err());
        assert!(p("Baseplate").is_err());
    }

    #[test]
    fn place_links_ignore_the_fragment() {
        let p = |s: &str| parse_place_ref(s).map(|r| (r.place_id, r.universe_id));
        // The game page's tabs (About, Store, Servers) put `#!/...` in the URL.
        assert_eq!(p("https://www.roblox.com/games/95206881#!/about"), Ok((95206881, None)));
        assert_eq!(p("https://www.roblox.com/games/95206881/Baseplate#!/game-instances"), Ok((95206881, None)));
        assert_eq!(p("https://www.roblox.com/games/start?placeId=95206881#top"), Ok((95206881, None)));
        assert_eq!(
            p("https://create.roblox.com/dashboard/creations/experiences/28220420/places/95206881#versions"),
            Ok((95206881, Some(28220420)))
        );
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rostudio-cloud-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn origin(version: u64) -> CloudOrigin {
        CloudOrigin {
            universe_id: 28220420,
            place_id: 95206881,
            version,
            name: "Baseplate".into(),
            experience: "Baseplate".into(),
            root_place_id: 95206881,
            creator_id: 998796,
            creator_type: CreatorKind::User,
            creator_name: "Templates".into(),
            ..Default::default()
        }
    }

    #[test]
    fn cache_keeps_versions_and_recent() {
        let root = tmp("cache");
        let c = PlaceCache { root: root.clone() };
        assert!(c.load(95206881, None).is_none());
        for v in 1..=7 {
            c.store(&origin(v), format!("<roblox!bytes{v}").as_bytes()).unwrap();
        }
        assert_eq!(c.cached_versions(95206881), vec![7, 6, 5, 4, 3]);
        let (o, b, path) = c.load(95206881, None).unwrap();
        assert_eq!((o.version, b), (7, b"<roblox!bytes7".to_vec()));
        assert!(path.ends_with("95206881/v7.rbxl"));
        assert_eq!(c.load(95206881, Some(5)).unwrap().0.version, 5);
        assert!(c.load(95206881, Some(1)).is_none());
        // XML bytes keep their extension.
        c.store(&origin(8), b"<roblox version=\"4\"></roblox>").unwrap();
        assert!(c.load(95206881, Some(8)).unwrap().2.ends_with("v8.rbxlx"));
        let mut other = origin(3);
        other.place_id = 42;
        c.remember(&origin(7)).unwrap();
        c.remember(&other).unwrap();
        c.remember(&origin(8)).unwrap();
        let r: Vec<u64> = c.recent().iter().map(|r| r.origin.place_id).collect();
        assert_eq!(r, vec![95206881, 42]);
        assert_eq!(c.recent()[0].origin.version, 8);
        c.forget(42).unwrap();
        assert_eq!(c.recent().len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    const UPLOAD: &str = "/apis/assets/user-auth/v1/assets/95206881";
    const POLL: &str = "/apis/assets/user-auth/v1/operations/place-upload";

    /// A pretend Roblox where the place is at `server` version.
    fn roblox(server: Arc<Mutex<u64>>) -> MockServer {
        MockServer::start(Arc::new(move |r: &MockRequest| {
            let p = r.path.as_str();
            let v = *server.lock().unwrap();
            if p.starts_with("/assetdelivery/v2/assetId/95206881") {
                let base = p.trim_end_matches(|c: char| c.is_ascii_digit());
                let n = if base.ends_with("/version/") {
                    p.rsplit('/').next().unwrap().parse().unwrap()
                } else {
                    v
                };
                return MockReply::json(
                    200,
                    &format!("{{\"locations\":[{{\"location\":\"http://{}/cdn/{n}\"}}]}}", r.header("host").unwrap_or("")),
                )
                .with_header("roblox-assetversionnumber", &n.to_string());
            }
            if p.starts_with("/assetdelivery/v2/assetId/100000005") {
                return MockReply::json(200, r#"{"errors":[{"code":409,"message":"User is not authorized to access Asset.","customErrorCode":1}]}"#);
            }
            if let Some(n) = p.strip_prefix("/cdn/") {
                return MockReply {
                    status: 200,
                    headers: vec![],
                    body: format!("<roblox!v{n}").into_bytes(),
                };
            }
            if p == UPLOAD && r.method == "PATCH" {
                if r.header("x-csrf-token") != Some("place-csrf") {
                    return MockReply::json(403, "{}").with_header("x-csrf-token", "place-csrf");
                }
                let published = multipart_request(r)["published"].as_bool().unwrap();
                let mut version = server.lock().unwrap();
                *version += 1;
                if published {
                    return MockReply::json(202, r#"{"path":"operations/place-upload"}"#);
                }
                return completed(*version, false);
            }
            if p == POLL && r.method == "GET" {
                return completed(v, true);
            }
            if p == "/apis/universes/v1/places/95206881/universe" {
                return MockReply::json(200, r#"{"universeId":28220420}"#);
            }
            if p == "/develop/v1/universes/28220420" {
                return MockReply::json(200, r#"{"id":28220420,"name":"Baseplate","rootPlaceId":95206881,"creatorType":"User","creatorTargetId":998796,"creatorName":"Templates"}"#);
            }
            if p.starts_with("/games/v1/games/multiget-place-details") {
                return MockReply::json(200, r#"[{"placeId":95206881,"name":"Baseplate","universeId":28220420}]"#);
            }
            if p.starts_with("/develop/v1/universes/multiget/teamcreate") {
                return MockReply::json(200, r#"{"data":[{"id":28220420,"isEnabled":true}]}"#);
            }
            if p == "/apis/team-create-service/v1/GetCanCollaborate" {
                if r.header("x-csrf-token").is_none() {
                    return MockReply::json(403, r#"{"errors":[{"code":0,"message":"XSRF token invalid"}]}"#)
                        .with_header("x-csrf-token", "tok");
                }
                return MockReply::json(200, r#"{"CanCollaborate":true,"Error":"None"}"#);
            }
            if p == "/develop/v1/universes/28220420/permissions" {
                return MockReply::json(200, r#"{"canManage":true,"canCloudEdit":true}"#);
            }
            if p.ends_with("/v1/universes/12345/teamcreate") {
                return MockReply::json(200, r#"{"isEnabled":true}"#);
            }
            if p.starts_with("/apis/universes/v1/search") && r.path.contains("creatorType=Group&creatorTargetId=11&") {
                return MockReply::json(200, r#"{"data":[],"totalResults":0}"#);
            }
            if p.starts_with("/apis/universes/v1/search") {
                return MockReply::json(200, r#"{"data":[{"id":5,"name":"Shared One","rootPlaceId":6,"creatorType":"User","creatorTargetId":7,"creatorName":"friend","updated":"2026-01-01T00:00:00Z","isTeamCreateEnabled":true}],"totalResults":1}"#);
            }
            if p.starts_with("/groups/v2/users/1/groups/roles") {
                return MockReply::json(200, r#"{"data":[{"group":{"id":10,"name":"Builders"},"role":{"name":"Dev","rank":200}},{"group":{"id":11,"name":"Fans"},"role":{"name":"Member","rank":1}},{"group":{"id":12,"name":"Seal"},"role":{"name":"Member","rank":1}}]}"#);
            }
            if p == "/groups/v1/groups/10/membership" {
                return MockReply::json(200, r#"{"permissions":{"groupEconomyPermissions":{"manageGroupGames":true}}}"#);
            }
            if p == "/groups/v1/groups/12/membership" {
                return MockReply::json(200, r#"{"permissions":{"groupEconomyPermissions":{"manageGroupGames":false}}}"#);
            }
            if p == "/groups/v1/groups/11/membership" {
                return MockReply::json(200, r#"{"permissions":{"groupEconomyPermissions":{"manageGroupGames":false}}}"#);
            }
            if p.starts_with("/apis/place-version-history-api/v1/95206881/history") {
                return MockReply::json(200, r#"{"placeVersions":[{"version":"72","createdTime":"2026-11-04T00:00:00Z","saveType":1,"isPublished":false,"publishStatus":0},{"version":"71","createdTime":"2026-11-03T00:00:00Z","saveType":2,"isPublished":true,"publishStatus":1}],"hasMore":false}"#);
            }
            MockReply::json(404, r#"{"errors":[{"code":0,"message":"mock: no route"}]}"#)
        }))
        .unwrap()
    }

    fn api(server: &MockServer, key: Option<&str>) -> CloudApi {
        let session = Session::unchecked(
            Cookie::new("mock-session-not-a-real-cookie").unwrap(),
            Profile {
                id: 1,
                name: "tester".into(),
                display_name: "tester".into(),
            },
        );
        CloudApi::new(session, Endpoints::mock(&server.base), key.map(str::to_string))
    }

    #[test]
    fn creation_configures_metadata_and_reports_partial_failure() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            let body: Value = if req.body.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&req.body).unwrap()
            };
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/apis/universes/v1/universes/create" | "/apis/universes/v1/universes/create?groupId=314") => {
                    assert_eq!(body, json!({ "templatePlaceId": 95206881 }));
                    if req.header("x-csrf-token").is_none() {
                        return MockReply::json(403, "{}").with_header("x-csrf-token", "mock-token");
                    }
                    MockReply::json(200, r#"{"universeId":42,"rootPlaceId":100}"#)
                }
                ("PATCH", "/develop/v2/universes/42/configuration") => {
                    assert_eq!(body, json!({ "name": "New experience", "description": "Test" }));
                    MockReply::json(200, "{}")
                }
                ("PATCH", "/develop/v2/places/100") => {
                    assert_eq!(body, json!({ "name": "New experience", "description": "Test" }));
                    MockReply::json(200, "{}")
                }
                ("POST", "/apis/universes/v1/user/universes/42/places") => {
                    assert_eq!(body, json!({ "templatePlaceId": 95206881 }));
                    MockReply::json(200, r#"{"placeId":101}"#)
                }
                ("PATCH", "/develop/v2/places/101") => {
                    assert_eq!(body, json!({ "name": "New place" }));
                    MockReply::json(400, r#"{"errors":[{"message":"Name rejected"}]}"#)
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();
        let a = api(&server, None);
        assert_eq!(
            create_experience(&a.session, &a.ep, "New experience", "Test", None).unwrap(),
            (42, 100)
        );
        assert_eq!(create_experience(&a.session, &a.ep, "New experience", "Test", Some(314)).unwrap(), (42, 100));
        let err = create_place(&a.session, &a.ep, 42, "New place").unwrap_err();
        assert!(err.0.contains("Place 101 was created in experience 42"));
        assert!(err.0.contains("Name rejected"));
        let requests = server.requests();
        assert_eq!(requests.len(), 11);
        for req in &requests[1..] {
            if req.method != "GET" {
                assert_eq!(req.header("x-csrf-token"), Some("mock-token"));
            }
        }
    }

    #[test]
    fn open_resolves_downloads_and_reads_team_create() {
        let v = Arc::new(Mutex::new(71));
        let s = roblox(v.clone());
        let a = api(&s, None);
        let o = a.resolve(95206881).unwrap();
        assert_eq!((o.universe_id, o.creator_id, o.creator_type), (28220420, 998796, CreatorKind::User));
        assert_eq!((o.name.as_str(), o.experience.as_str(), o.root_place_id), ("Baseplate", "Baseplate", 95206881));
        assert_eq!(a.download(95206881, None).unwrap(), (b"<roblox!v71".to_vec(), 71));
        assert_eq!(a.download(95206881, Some(3)).unwrap(), (b"<roblox!v3".to_vec(), 3));
        assert_eq!(a.latest_version(95206881).unwrap(), 71);
        let e = a.download(100000005, None).unwrap_err().0;
        assert!(e.contains("won't give this account place 100000005") && e.contains("not authorized"), "{e}");
        assert_eq!(a.team_create(12345).enabled, Some(true));
        let tc = a.team_create(28220420);
        assert_eq!((tc.enabled, tc.can_collaborate, tc.can_edit()), (Some(true), Some(true), Some(true)));
        assert!(tc.describe().starts_with("Team Create is on."));
        let vs = a.versions(95206881).unwrap();
        assert_eq!(vs.iter().map(|v| v.version).collect::<Vec<_>>(), vec![72, 71]);
        assert!(vs[1].published && !vs[0].published);
        let shared = a.shared_experiences().unwrap();
        assert_eq!((shared[0].id, shared[0].name.as_str(), shared[0].team_create), (5, "Shared One", Some(true)));
        let groups = a.groups().unwrap();
        assert_eq!(groups.iter().map(|g| (g.id, g.can_edit)).collect::<Vec<_>>(), vec![(10, None), (11, None), (12, None)]);
        let groups = a.groups_with_roles().unwrap();
        assert_eq!(groups.iter().map(|g| (g.id, g.can_edit)).collect::<Vec<_>>(), vec![(10, Some(true)), (11, Some(false)), (12, Some(false))]);
        // Group 12's role can't manage games, but the search finds an
        // experience it may edit; group 11 has neither.
        let publish = a.publish_groups().unwrap();
        assert_eq!(publish.iter().map(|g| g.id).collect::<Vec<_>>(), vec![10, 12]);
        let in_group = a.group_search_experiences(12).unwrap();
        assert_eq!(in_group.iter().map(|e| e.id).collect::<Vec<_>>(), vec![5]);
        assert!(s.requests().iter().any(|r| r.path.contains("creatorType=Group&creatorTargetId=12&") && r.path.contains("surface=StudioStartPage")));
        // The shared search asks as Studio's Start Page does.
        assert!(s.requests().iter().any(|r| r.path.contains("creatorType=Team&creatorTargetId=1&")));
    }

    #[test]
    fn experience_pages_ask_by_source_and_stop_at_the_total() {
        let s = roblox(Arc::new(Mutex::new(71)));
        let a = api(&s, None);
        let (rows, more) = a.experiences_page(ExperienceSource::Mine, 0, 25).unwrap();
        assert_eq!((rows.len(), rows[0].id, more), (1, 5, false));
        a.experiences_page(ExperienceSource::Shared, 0, 25).unwrap();
        a.experiences_page(ExperienceSource::Group(10), 2, 25).unwrap();
        let paths: Vec<String> = s.requests().into_iter().map(|r| r.path).collect();
        for want in [
            "creatorType=User&creatorTargetId=1&",
            "creatorType=Team&creatorTargetId=1&",
            "creatorType=Group&creatorTargetId=10&",
        ] {
            assert!(paths.iter().any(|p| p.contains(want) && p.contains("sortParam=LastUpdated&sortOrder=Desc")), "{want}");
        }
        assert!(paths.iter().any(|p| p.contains("creatorType=Group") && p.contains("PageIndex=2")));
    }

    fn completed(version: u64, published: bool) -> MockReply {
        MockReply::json(200, &serde_json::json!({
            "done": true,
            "response": {"path": "assets/95206881", "revisionId": version.to_string(), "isPublished": published}
        }).to_string())
    }

    fn multipart_request(request: &MockRequest) -> Value {
        let text = String::from_utf8_lossy(&request.body);
        let (_, data) = text.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(data.split_once("\r\n").unwrap().0).unwrap()
    }

    #[test]
    fn destination_upload_uses_session_csrf_and_multipart_for_both_modes() {
        let server = roblox(Arc::new(Mutex::new(71)));
        let a = api(&server, Some("unused-key"));
        let binary = b"<roblox!\x00\xff";
        let xml = b"<roblox version=\"4\"></roblox>";
        assert_eq!(a.upload_place(28220420, 95206881, binary, false, VersionType::Saved).unwrap(), 72);
        assert_eq!(a.upload_place(28220420, 95206881, xml, true, VersionType::Published).unwrap(), 73);

        let requests = server.requests();
        assert_eq!(requests.iter().map(|r| (r.method.as_str(), r.path.as_str())).collect::<Vec<_>>(),
            [("PATCH", UPLOAD), ("PATCH", UPLOAD), ("PATCH", UPLOAD), ("GET", POLL)]);
        for r in &requests {
            assert_eq!(r.header("cookie"), Some(".ROBLOSECURITY=mock-session-not-a-real-cookie"));
            assert_eq!(r.header("x-api-key"), None);
        }
        assert_eq!(requests[0].header("x-csrf-token"), None);
        assert_eq!(requests[0].body, requests[1].body);
        for (r, published, filename, mime, bytes) in [
            (&requests[1], false, "place.rbxl", "application/octet-stream", binary.as_slice()),
            (&requests[2], true, "place.rbxlx", "application/xml", xml.as_slice()),
        ] {
            assert_eq!(r.header("x-csrf-token"), Some("place-csrf"));
            assert_eq!(multipart_request(r), serde_json::json!({
                "assetType": "Place", "assetId": 95206881, "published": published, "creationContext": {}
            }));
            let boundary = r.header("content-type").unwrap().strip_prefix("multipart/form-data; boundary=").unwrap();
            let header = format!("Content-Disposition: form-data; name=\"fileContent\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n");
            let mut suffix = header.into_bytes();
            suffix.extend_from_slice(bytes);
            suffix.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            assert!(r.body.ends_with(&suffix));
        }
    }

    #[test]
    fn save_checks_the_server_version_first() {
        let v = Arc::new(Mutex::new(71));
        let s = roblox(v.clone());
        let a = api(&s, None);
        let out = a.save_place(&origin(71), b"<roblox!x", false, VersionType::Saved, false).unwrap();
        assert_eq!(out, SaveOutcome::Saved { version: 72 });
        assert_eq!(s.requests()[0].method, "GET");
        assert!(s.requests()[0].path.starts_with("/assetdelivery/"));

        *v.lock().unwrap() = 73;
        let before_conflict = s.requests().len();
        let out = a.save_place(&origin(72), b"<roblox!y", false, VersionType::Saved, false).unwrap();
        assert_eq!(out, SaveOutcome::Conflict { opened: 72, server: 73 });
        let requests = s.requests();
        assert_eq!(requests.len(), before_conflict + 1);
        assert!(requests[before_conflict].path.starts_with("/assetdelivery/"));

        let out = a.save_place(&origin(72), b"<roblox!y", false, VersionType::Published, true).unwrap();
        assert_eq!(out, SaveOutcome::Saved { version: 74 });
    }

    #[test]
    fn upload_requires_a_successful_operation_with_a_confirmed_revision() {
        for (status, body, expected) in [
            (409, r#"{"errors":[{"message":"Place is locked"}]}"#, "HTTP 409: Place is locked"),
            (200, r#"{"done":true,"error":{"code":7,"message":"Permission denied"}}"#, "Permission denied"),
            (200, r#"{"done":true,"response":{"assetId":95206881,"isPublished":true}}"#, "no valid revisionId"),
            (200, r#"{"done":true,"response":{"revisionId":"0","isPublished":true}}"#, "no valid revisionId"),
            (200, r#"{"done":true,"response":{"revisionId":72,"isPublished":false}}"#, "did not confirm isPublished=true"),
            (200, r#"{"done":true,"response":{"revisionId":72}}"#, "did not confirm isPublished=true"),
            (200, r#"{"done":false,"response":{"revisionId":"72","isPublished":true}}"#, "missing its operation ID"),
        ] {
            let s = MockServer::start(Arc::new(move |_| MockReply::json(status, body))).unwrap();
            let error = api(&s, None).upload_place(28220420, 95206881, b"place", false, VersionType::Published).unwrap_err();
            assert!(error.0.contains(expected), "{error}");
            assert_eq!(s.requests().len(), 1);
        }
    }

    #[test]
    fn operation_poll_reuses_the_original_id_and_reports_terminal_failure() {
        let polls = std::sync::atomic::AtomicUsize::new(0);
        let s = MockServer::start(Arc::new(move |r| {
            match (r.method.as_str(), r.path.as_str()) {
                ("PATCH", UPLOAD) => MockReply::json(202, r#"{"operationId":"place-upload"}"#),
                ("GET", POLL) if polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 => {
                    MockReply::json(200, r#"{"done":false}"#)
                }
                ("GET", POLL) => {
                    MockReply::json(200, r#"{"done":true,"error":{"code":7,"message":"Permission denied"}}"#)
                }
                _ => MockReply::json(404, "{}"),
            }
        })).unwrap();
        let error = api(&s, None)
            .upload_place(28220420, 95206881, b"place", false, VersionType::Published)
            .unwrap_err();
        assert!(error.0.contains("Permission denied"), "{error}");
        assert!(error.0.contains(r#""code":7"#), "{error}");
        assert_eq!(s.requests().iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), [UPLOAD, POLL, POLL]);
    }

    #[test]
    fn upload_does_not_follow_foreign_operation_paths_or_redirects() {
        let foreign = MockServer::start(Arc::new(|_| completed(72, true))).unwrap();
        let url = format!("{}/assets/user-auth/v1/operations/place-upload", foreign.base);
        for redirect in [false, true] {
            let url = url.clone();
            let s = MockServer::start(Arc::new(move |r| {
                if r.method == "GET" {
                    return MockReply::json(302, "{}").with_header("Location", &url);
                }
                let path = if redirect { "operations/place-upload" } else { &url };
                MockReply::json(202, &serde_json::json!({"path": path}).to_string())
            })).unwrap();
            let error = api(&s, None).upload_place(28220420, 95206881, b"place", false, VersionType::Published).unwrap_err();
            let expected = if redirect { "HTTP 302" } else { "invalid operation path" };
            assert!(error.0.contains(expected), "{error}");
            assert_eq!(s.requests().len(), if redirect { 2 } else { 1 });
        }
        assert!(foreign.requests().is_empty());
    }

    #[test]
    fn set_universe_avatar_type_sends_minimal_patch_and_retries_on_engine_avatar_settings_400() {
        let s = MockServer::start(Arc::new(|r| {
            assert_eq!(r.method, "PATCH");
            assert_eq!(r.path, "/develop/v2/universes/28220420/configuration");
            let body: Value = serde_json::from_slice(&r.body).expect("json body");
            if body.get("engineAvatarSettings").is_some() {
                assert_eq!(body, json!({ "universeAvatarType": "MorphToR6", "engineAvatarSettings": "{}" }));
                MockReply::json(400, r#"{"errors":[{"code":1,"message":"Invalid engineAvatarSettings"}]}"#)
            } else {
                assert_eq!(body, json!({ "universeAvatarType": "MorphToR6" }));
                MockReply::json(200, "{}")
            }
        })).unwrap();
        let a = api(&s, None);
        assert!(a.set_universe_avatar_type(0, 0).is_err());
        assert!(s.requests().is_empty());
        a.set_universe_avatar_type(28220420, 0).expect("retry without engineAvatarSettings");
        assert_eq!(s.requests().len(), 2);
    }

    #[test]
    fn patch_universe_config_sends_only_patch_fields_without_v1_get() {
        let s = MockServer::start(Arc::new(|r| {
            assert_eq!(r.method, "PATCH");
            assert_eq!(r.path, "/develop/v2/universes/28220420/configuration");
            let body: Value = serde_json::from_slice(&r.body).expect("json body");
            assert_eq!(
                body,
                json!({
                    "name": "My Game",
                    "universeAvatarType": "MorphToR6",
                    "engineAvatarSettings": "{}",
                }),
            );
            MockReply::json(200, "{}")
        })).unwrap();
        api(&s, None)
            .patch_universe_config(28220420, json!({ "name": "My Game", "universeAvatarType": "MorphToR6" }))
            .expect("minimal patch");
        assert_eq!(s.requests().len(), 1);
    }

    #[test]
    fn cloud_api_create_place_posts_and_patches_name_and_optional_description() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            let body: Value = serde_json::from_slice(&req.body).unwrap();
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/apis/universes/v1/user/universes/42/places") => {
                    assert_eq!(body, json!({ "templatePlaceId": 95206881 }));
                    if req.header("x-csrf-token").is_none() {
                        return MockReply::json(403, "{}").with_header("x-csrf-token", "tok-place");
                    }
                    MockReply::json(200, r#"{"placeId":555}"#)
                }
                ("PATCH", "/develop/v2/places/555") => {
                    assert_eq!(req.header("x-csrf-token"), Some("tok-place"));
                    MockReply::json(200, "{}")
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();
        let a = api(&server, None);

        assert!(a.create_place(42, "   ", "desc").is_err());
        assert!(a.create_place(0, "Lobby", "desc").is_err());
        assert!(server.requests().is_empty());

        let id1 = a.create_place(42, "Lobby", "Main hub area").unwrap();
        assert_eq!(id1, 555);
        let id2 = a.create_place(42, "Arena", "   ").unwrap();
        assert_eq!(id2, 555);

        let reqs = server.requests();
        let patches: Vec<Value> = reqs
            .iter()
            .filter(|r| r.method == "PATCH" && r.path == "/develop/v2/places/555")
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        assert_eq!(patches.len(), 2);
        assert_eq!(patches[0], json!({ "name": "Lobby", "description": "Main hub area" }));
        assert_eq!(patches[1], json!({ "name": "Arena" }));
    }

    #[test]
    fn cloud_api_get_place_config_and_places_parse_description() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                ("GET", "/develop/v2/places/777") => MockReply::json(
                    200,
                    r#"{"id":777,"universeId":42,"name":"Boss Room","description":"Final stage","maxPlayerCount":24,"allowCopying":true}"#,
                ),
                ("GET", p) if p.starts_with("/develop/v1/universes/42/places") => MockReply::json(
                    200,
                    r#"{"data":[{"id":777,"name":"Boss Room","description":"Final stage"},{"id":778,"name":"No Desc"}],"nextPageCursor":null}"#,
                ),
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();
        let a = api(&server, None);

        assert!(a.get_place_config(0).is_err());
        let cfg = a.get_place_config(777).unwrap();
        assert_eq!(
            cfg,
            PlaceConfig {
                id: 777,
                universe_id: 42,
                name: "Boss Room".into(),
                description: "Final stage".into(),
                max_player_count: 24,
                allow_copying: true,
            }
        );

        let list = a.places(42).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].description, "Final stage");
        assert_eq!(list[1].description, "");
    }

    #[test]
    fn cloud_api_update_place_patches_selected_fields_and_validates() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            assert_eq!(req.method, "PATCH");
            assert_eq!(req.path, "/develop/v2/places/777");
            if req.header("x-csrf-token").is_none() {
                return MockReply::json(403, "{}").with_header("x-csrf-token", "tok-upd");
            }
            MockReply::json(200, "{}")
        }))
        .unwrap();
        let a = api(&server, None);

        assert!(a.update_place(0, &PlaceUpdate { name: Some("X".into()), ..Default::default() }).is_err());
        assert!(a.update_place(777, &PlaceUpdate { name: Some("  ".into()), ..Default::default() }).is_err());
        assert!(a.update_place(777, &PlaceUpdate { max_player_count: Some(0), ..Default::default() }).is_err());
        assert!(a.update_place(777, &PlaceUpdate { max_player_count: Some(701), ..Default::default() }).is_err());
        a.update_place(777, &PlaceUpdate::default()).unwrap();
        assert!(server.requests().is_empty());

        a.update_place(
            777,
            &PlaceUpdate {
                name: Some("Updated Room".into()),
                description: Some("New desc".into()),
                max_player_count: Some(100),
                allow_copying: Some(true),
            },
        )
        .unwrap();

        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        let body: Value = serde_json::from_slice(&reqs[1].body).unwrap();
        assert_eq!(
            body,
            json!({
                "name": "Updated Room",
                "description": "New desc",
                "maxPlayerCount": 100,
                "allowCopying": true,
            })
        );
    }

    #[test]
    fn cloud_api_places_deduplicates_ids_and_guards_repeated_cursors() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                ("GET", p) if p.starts_with("/develop/v1/universes/42/places") && !p.contains("cursor=") => {
                    MockReply::json(
                        200,
                        r#"{"data":[{"id":10,"name":"Start","description":"Root"},{"id":20,"name":"Lobby","description":""},{"id":10,"name":"Start Dup","description":"Dup"}],"nextPageCursor":"cur1"}"#,
                    )
                }
                ("GET", p) if p.starts_with("/develop/v1/universes/42/places") && p.contains("cursor=cur1") => {
                    // Repeated cursor "cur1" plus overlapping place ID 20 must not loop or duplicate.
                    MockReply::json(
                        200,
                        r#"{"data":[{"id":20,"name":"Lobby Dup","description":""},{"id":30,"name":"Arena","description":"PvP"}],"nextPageCursor":"cur1"}"#,
                    )
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();
        let a = api(&server, None);

        let list = a.places(42).unwrap();
        assert_eq!(
            list.iter().map(|p| (p.id, p.name.as_str())).collect::<Vec<_>>(),
            vec![(10, "Start"), (20, "Lobby"), (30, "Arena")]
        );
        // Only 2 pages fetched; repeated "cur1" broke the pagination loop immediately.
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn create_place_retries_transient_patch_and_preserves_created_id_on_failure() {
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let server = MockServer::start(Arc::new(move |req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/apis/universes/v1/user/universes/42/places") => {
                    MockReply::json(200, r#"{"placeId":901}"#)
                }
                ("PATCH", "/develop/v2/places/901") => {
                    let n = attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if n == 0 {
                        MockReply::json(404, r#"{"errors":[{"message":"Not found yet"}]}"#)
                    } else {
                        MockReply::json(200, "{}")
                    }
                }
                ("POST", "/apis/universes/v1/user/universes/43/places") => {
                    MockReply::json(200, r#"{"placeId":902}"#)
                }
                ("PATCH", "/develop/v2/places/902") => {
                    MockReply::json(503, r#"{"errors":[{"message":"Service unavailable"}]}"#)
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();
        let a = api(&server, None);

        let ok = a.create_place_with_outcome(42, "Retry Room", "").unwrap();
        assert_eq!(ok.place_id, 901);
        assert_eq!(ok.patch_warning, None);

        let partial = a.create_place_with_outcome(43, "Still Created", "").unwrap();
        assert_eq!(partial.place_id, 902);
        assert!(partial.patch_warning.as_deref().unwrap_or("").contains("HTTP 503"));
    }

    #[test]
    fn create_experience_retries_universe_patch_and_renames_root_place() {
        let universe_patch_attempts = std::sync::atomic::AtomicUsize::new(0);
        let root_place_patched = Arc::new(Mutex::new(None::<String>));
        let root_place_patched_srv = root_place_patched.clone();
        let server = MockServer::start(Arc::new(move |req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/apis/universes/v1/universes/create") => {
                    MockReply::json(200, r#"{"universeId":555,"rootPlaceId":777}"#)
                }
                ("PATCH", "/develop/v2/universes/555/configuration") => {
                    let n = universe_patch_attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if n == 0 {
                        MockReply::json(403, r#"{"errors":[{"message":"Forbidden while propagating"}]}"#)
                    } else {
                        MockReply::json(200, "{}")
                    }
                }
                ("PATCH", "/develop/v2/places/777") => {
                    *root_place_patched_srv.lock().unwrap() = Some(String::from_utf8_lossy(&req.body).into_owned());
                    MockReply::json(200, "{}")
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();
        let a = api(&server, None);

        let (u, p) = create_experience(&a.session, &a.ep, "My Adventure", "Cool game", None).unwrap();
        assert_eq!((u, p), (555, 777));
        let patched_body = root_place_patched.lock().unwrap().clone().expect("root place patched");
        let parsed: Value = serde_json::from_str(&patched_body).unwrap();
        assert_eq!(parsed.get("name").and_then(Value::as_str), Some("My Adventure"));
        assert_eq!(parsed.get("description").and_then(Value::as_str), Some("Cool game"));
    }

    #[test]
    fn create_place_retries_403_falls_back_to_full_patch_on_400_and_v1_post() {
        let p1_attempts = std::sync::atomic::AtomicUsize::new(0);
        let p2_patch_bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
        let p2_patch_bodies_srv = p2_patch_bodies.clone();
        let p3_v1_body = Arc::new(Mutex::new(None::<Value>));
        let p3_v1_body_srv = p3_v1_body.clone();

        let server = MockServer::start(Arc::new(move |req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                // Case 1: 403 propagation lag then 200.
                ("POST", "/apis/universes/v1/user/universes/10/places") => {
                    MockReply::json(200, r#"{"placeId":1001}"#)
                }
                ("PATCH", "/develop/v2/places/1001") => {
                    let n = p1_attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if n == 0 {
                        MockReply::json(403, r#"{"errors":[{"message":"Auth lag"}]}"#)
                    } else {
                        MockReply::json(200, "{}")
                    }
                }
                // Case 2: partial PATCH returns 400 -> GET existing -> full merged PATCH succeeds.
                ("POST", "/apis/universes/v1/user/universes/11/places") => {
                    MockReply::json(200, r#"{"placeId":1002}"#)
                }
                ("GET", "/develop/v2/places/1002") => {
                    MockReply::json(
                        200,
                        r#"{"id":1002,"name":"Baseplate","description":"","maxPlayerCount":50,"allowCopying":false,"socialSlotType":"Automatic"}"#,
                    )
                }
                ("PATCH", "/develop/v2/places/1002") => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
                    let mut bodies = p2_patch_bodies_srv.lock().unwrap();
                    bodies.push(body.clone());
                    if body.get("maxPlayerCount").is_none() {
                        MockReply::json(400, r#"{"errors":[{"message":"Missing required fields"}]}"#)
                    } else {
                        MockReply::json(200, "{}")
                    }
                }
                // Case 3: v2 PATCH fails with 400 and GET fails -> fallback to POST /v1/places/{id}.
                ("POST", "/apis/universes/v1/user/universes/12/places") => {
                    MockReply::json(200, r#"{"placeId":1003}"#)
                }
                ("PATCH", "/develop/v2/places/1003") => {
                    MockReply::json(400, r#"{"errors":[{"message":"Bad request"}]}"#)
                }
                ("GET", "/develop/v2/places/1003") => {
                    MockReply::json(500, r#"{"errors":[{"message":"Internal error"}]}"#)
                }
                ("POST", "/develop/v1/places/1003") => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
                    *p3_v1_body_srv.lock().unwrap() = Some(body);
                    MockReply::json(200, "{}")
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();
        let a = api(&server, None);

        let r1 = a.create_place_with_outcome(10, "Arena", "").unwrap();
        assert_eq!(r1.place_id, 1001);
        assert_eq!(r1.patch_warning, None);

        let r2 = a.create_place_with_outcome(11, "Castle", "Fortress").unwrap();
        assert_eq!(r2.place_id, 1002);
        assert_eq!(r2.patch_warning, None);
        let bodies = p2_patch_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[1].get("name").and_then(Value::as_str), Some("Castle"));
        assert_eq!(bodies[1].get("description").and_then(Value::as_str), Some("Fortress"));
        assert_eq!(bodies[1].get("maxPlayerCount").and_then(Value::as_u64), Some(50));
        assert_eq!(bodies[1].get("socialSlotType").and_then(Value::as_str), Some("Automatic"));

        let r3 = a.create_place_with_outcome(12, "Harbor", "Docks").unwrap();
        assert_eq!(r3.place_id, 1003);
        assert_eq!(r3.patch_warning, None);
        let v1 = p3_v1_body.lock().unwrap().clone().expect("v1 fallback called");
        assert_eq!(v1.get("name").and_then(Value::as_str), Some("Harbor"));
        assert_eq!(v1.get("description").and_then(Value::as_str), Some("Docks"));
    }

    #[test]
    fn resolve_prefers_custom_experience_name_over_placeholder_root_place_name() {
        let server = MockServer::start(Arc::new(move |req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                ("GET", "/apis/universes/v1/places/301/universe") => {
                    MockReply::json(200, r#"{"universeId":801}"#)
                }
                ("GET", "/develop/v1/universes/801") => {
                    MockReply::json(
                        200,
                        r#"{"id":801,"name":"Starlight Quest","rootPlaceId":301,"creatorType":"User","creatorTargetId":7,"creatorName":"goy_dev"}"#,
                    )
                }
                ("GET", "/games/v1/games/multiget-place-details?placeIds=301") => {
                    MockReply::json(200, r#"[{"placeId":301,"name":"goy_dev's Place: 12022"}]"#)
                }
                ("GET", "/apis/universes/v1/places/302/universe") => {
                    MockReply::json(200, r#"{"universeId":802}"#)
                }
                ("GET", "/develop/v1/universes/802") => {
                    MockReply::json(
                        200,
                        r#"{"id":802,"name":"Sky Island","rootPlaceId":302,"creatorType":"User","creatorTargetId":7,"creatorName":"goy_dev"}"#,
                    )
                }
                ("GET", "/games/v1/games/multiget-place-details?placeIds=302") => {
                    MockReply::json(200, r#"[{"placeId":302,"name":"Baseplate"}]"#)
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();
        let a = api(&server, None);

        let o1 = a.resolve(301).unwrap();
        assert_eq!(o1.name, "Starlight Quest");
        assert_eq!(o1.experience, "Starlight Quest");

        let o2 = a.resolve(302).unwrap();
        assert_eq!(o2.name, "Sky Island");
        assert_eq!(o2.experience, "Sky Island");
    }

    #[test]
    fn place_cache_update_name_updates_recent_and_origin_without_reordering() {
        let root = std::env::temp_dir().join(format!(
            "rostudio-place-cache-rename-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cache = PlaceCache { root: root.clone() };
        let o1 = CloudOrigin {
            universe_id: 100,
            place_id: 101,
            version: 1,
            name: "goy_dev's Place: 101".into(),
            experience: "Baseplate".into(),
            root_place_id: 101,
            creator_id: 7,
            creator_type: CreatorKind::User,
            creator_name: "goy_dev".into(),
            team_create: None,
            local_copy: false,
        };
        let o2 = CloudOrigin {
            universe_id: 200,
            place_id: 202,
            version: 1,
            name: "Subplace Old".into(),
            experience: "Other Game".into(),
            root_place_id: 201,
            creator_id: 7,
            creator_type: CreatorKind::User,
            creator_name: "goy_dev".into(),
            team_create: None,
            local_copy: false,
        };
        cache.store(&o1, b"<roblox!dummy").unwrap();
        cache.remember(&o1).unwrap();
        cache.remember(&o2).unwrap();
        let before = cache.recent();
        assert_eq!(before.iter().map(|r| r.origin.place_id).collect::<Vec<_>>(), vec![202, 101]);
        let before_times: Vec<u64> = before.iter().map(|r| r.opened_at).collect();

        cache.update_name(101, 100, Some("Renamed Game"), Some("Renamed Game")).unwrap();
        let after = cache.recent();
        assert_eq!(after.iter().map(|r| r.origin.place_id).collect::<Vec<_>>(), vec![202, 101]);
        assert_eq!(after.iter().map(|r| r.opened_at).collect::<Vec<_>>(), before_times);
        assert_eq!(after[1].origin.name, "Renamed Game");
        assert_eq!(after[1].origin.experience, "Renamed Game");

        let (loaded, _, _) = cache.load(101, None).unwrap();
        assert_eq!(loaded.name, "Renamed Game");
        assert_eq!(loaded.experience, "Renamed Game");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn patch_place_metadata_trims_and_rejects_empty_names_and_guards_v1_fallback() {
        let seen_v2 = Arc::new(Mutex::new(Vec::<Value>::new()));
        let seen_v2_srv = seen_v2.clone();
        let seen_v1 = Arc::new(Mutex::new(Vec::<Value>::new()));
        let seen_v1_srv = seen_v1.clone();

        let server = MockServer::start(Arc::new(move |req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                ("PATCH", "/develop/v2/places/501") => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
                    seen_v2_srv.lock().unwrap().push(body);
                    MockReply::json(200, "{}")
                }
                ("PATCH", "/develop/v2/places/502") => {
                    MockReply::json(400, r#"{"errors":[{"message":"Bad request"}]}"#)
                }
                ("GET", "/develop/v2/places/502") => MockReply::json(500, "{}"),
                ("POST", "/develop/v1/places/502") => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
                    seen_v1_srv.lock().unwrap().push(body);
                    MockReply::json(200, "{}")
                }
                ("PATCH", "/develop/v2/places/503") => {
                    MockReply::json(400, r#"{"errors":[{"message":"Invalid maxPlayerCount"}]}"#)
                }
                ("GET", "/develop/v2/places/503") => MockReply::json(500, "{}"),
                ("POST", "/develop/v1/places/503") => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
                    seen_v1_srv.lock().unwrap().push(body);
                    MockReply::json(200, "{}")
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();
        let a = api(&server, None);

        // Whitespace-only name is rejected before any network call.
        let mut empty_patch = serde_json::Map::new();
        empty_patch.insert("name".into(), json!("   "));
        assert!(patch_place_metadata(&a.session, &a.ep, 501, "Rename", &empty_patch).is_err());

        // Leading/trailing whitespace is trimmed on v2 PATCH.
        a.update_place(
            501,
            &PlaceUpdate {
                name: Some("  Trimmed Lobby  ".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(seen_v2.lock().unwrap().as_slice(), &[json!({ "name": "Trimmed Lobby" })]);

        // v1 POST fallback trims name and succeeds when patch only has name/description.
        a.update_place(
            502,
            &PlaceUpdate {
                name: Some("  Harbor Bay  ".into()),
                description: Some("Docks".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            seen_v1.lock().unwrap().as_slice(),
            &[json!({ "name": "Harbor Bay", "description": "Docks" })]
        );

        // When patch also includes maxPlayerCount, v1 POST must NOT silently succeed and drop it.
        let err = a.update_place(
            503,
            &PlaceUpdate {
                name: Some("Arena".into()),
                max_player_count: Some(20),
                ..Default::default()
            },
        );
        assert!(err.is_err());
        assert_eq!(seen_v1.lock().unwrap().len(), 1);
    }

    #[test]
    fn resolve_falls_back_to_develop_v2_place_when_multiget_is_placeholder() {
        let server = MockServer::start(Arc::new(move |req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                ("GET", "/apis/universes/v1/places/402/universe") => {
                    MockReply::json(200, r#"{"universeId":900}"#)
                }
                ("GET", "/develop/v1/universes/900") => {
                    MockReply::json(
                        200,
                        r#"{"id":900,"name":"Main Experience","rootPlaceId":401,"creatorType":"User","creatorTargetId":7,"creatorName":"goy_dev"}"#,
                    )
                }
                ("GET", "/games/v1/games/multiget-place-details?placeIds=402") => {
                    MockReply::json(200, r#"[{"placeId":402,"name":"goy_dev's Place: 113020"}]"#)
                }
                ("GET", "/develop/v2/places/402") => {
                    MockReply::json(
                        200,
                        r#"{"id":402,"universeId":900,"name":"Boss Arena","description":"","maxPlayerCount":20,"allowCopying":false}"#,
                    )
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();
        let a = api(&server, None);
        let resolved = a.resolve(402).unwrap();
        assert_eq!(resolved.name, "Boss Arena");
        assert_eq!(resolved.experience, "Main Experience");
    }

    #[test]
    fn place_cache_sync_experience_names_updates_legacy_recent_and_origin() {
        let root = tmp("sync-exp-names");
        let cache = PlaceCache { root: root.clone() };
        // Legacy root-place entry with root_place_id == 0 and stale placeholder names.
        let legacy_root = CloudOrigin {
            universe_id: 700,
            place_id: 701,
            version: 2,
            name: "goy_dev's Place: 113020".into(),
            experience: "Baseplate".into(),
            root_place_id: 0,
            creator_id: 7,
            creator_type: CreatorKind::User,
            creator_name: "goy_dev".into(),
            team_create: None,
            local_copy: false,
        };
        // Subplace entry under the same universe: should keep its own subplace name while updating experience.
        let subplace = CloudOrigin {
            universe_id: 700,
            place_id: 702,
            version: 1,
            name: "Boss Arena".into(),
            experience: "Baseplate".into(),
            root_place_id: 701,
            creator_id: 7,
            creator_type: CreatorKind::User,
            creator_name: "goy_dev".into(),
            team_create: None,
            local_copy: false,
        };
        cache.store(&legacy_root, b"<roblox!root").unwrap();
        cache.remember(&legacy_root).unwrap();
        cache.remember(&subplace).unwrap();
        let before_times: Vec<u64> = cache.recent().iter().map(|r| r.opened_at).collect();

        let changed = cache
            .sync_experience_names(&[Experience {
                id: 700,
                name: "  EXFIL [Release]  ".into(),
                root_place_id: Some(701),
                creator_type: CreatorKind::User,
                creator_id: 7,
                creator_name: "goy_dev".into(),
                updated: "2026-12-02T00:00:00Z".into(),
                team_create: Some(true),
            }])
            .unwrap();
        assert!(changed);

        let after = cache.recent();
        assert_eq!(after.iter().map(|r| r.opened_at).collect::<Vec<_>>(), before_times);
        assert_eq!(after[0].origin.place_id, 702);
        assert_eq!(after[0].origin.name, "Boss Arena");
        assert_eq!(after[0].origin.experience, "EXFIL [Release]");
        assert_eq!(after[1].origin.place_id, 701);
        assert_eq!(after[1].origin.root_place_id, 701);
        assert_eq!(after[1].origin.name, "EXFIL [Release]");
        assert_eq!(after[1].origin.experience, "EXFIL [Release]");

        let (loaded, _, _) = cache.load(701, None).unwrap();
        assert_eq!(loaded.name, "EXFIL [Release]");
        assert_eq!(loaded.experience, "EXFIL [Release]");
        assert_eq!(loaded.root_place_id, 701);

        // Second sync with identical data is a no-op.
        let changed_again = cache
            .sync_experience_names(&[Experience {
                id: 700,
                name: "EXFIL [Release]".into(),
                root_place_id: Some(701),
                creator_type: CreatorKind::User,
                creator_id: 7,
                creator_name: "goy_dev".into(),
                updated: "2026-12-02T00:00:00Z".into(),
                team_create: Some(true),
            }])
            .unwrap();
        assert!(!changed_again);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upload_asset_sends_expected_price_zero_and_group_id_creator() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            assert_eq!(req.method, "POST");
            assert_eq!(req.path, "/apis/assets/user-auth/v1/assets");
            let body_str = String::from_utf8_lossy(&req.body);
            let json_start = body_str
                .find("Content-Type: application/json\r\n\r\n")
                .expect("multipart request part")
                + "Content-Type: application/json\r\n\r\n".len();
            let json_end = body_str[json_start..]
                .find("\r\n--")
                .map(|i| json_start + i)
                .expect("multipart boundary");
            let payload: Value = serde_json::from_str(&body_str[json_start..json_end]).expect("request json");
            assert_eq!(payload["assetType"], "Animation");
            assert_eq!(payload["displayName"], "Walk Cycle");
            assert_eq!(payload["description"], "Published from RoStudio");
            assert_eq!(payload["creationContext"]["expectedPrice"], 0);
            if body_str.contains("group_clip.rbxm") {
                assert_eq!(payload["creationContext"]["creator"], json!({ "groupId": "98765" }));
                MockReply::json(200, r#"{"done":true,"response":{"assetId":"777001"}}"#)
            } else {
                assert_eq!(payload["creationContext"]["creator"], json!({ "userId": "1" }));
                MockReply::json(200, r#"{"done":true,"response":{"assetId":"777002"}}"#)
            }
        }))
        .unwrap();

        let a = api(&server, None);
        let group_asset_id = a
            .upload_asset(
                "Animation",
                "Walk Cycle",
                "Published from RoStudio",
                Some(98765),
                "group_clip.rbxm",
                "model/x-rbxm",
                b"<roblox!anim>",
            )
            .expect("group animation upload");
        assert_eq!(group_asset_id, 777001);

        let user_asset_id = a
            .upload_asset(
                "Animation",
                "Walk Cycle",
                "Published from RoStudio",
                None,
                "user_clip.rbxm",
                "model/x-rbxm",
                b"<roblox!anim>",
            )
            .expect("personal animation upload");
        assert_eq!(user_asset_id, 777002);
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn upload_animation_falls_back_to_legacy_upload_ashx_with_group_id() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/apis/assets/user-auth/v1/assets") => {
                    MockReply::json(400, r#"{"message":"InvalidRequest"}"#)
                }
                ("POST", p) if p.starts_with("/data/Data/Upload.ashx?") => {
                    assert!(p.contains("assetid=0"));
                    assert!(p.contains("type=Animation"));
                    assert!(p.contains("name=Run%20Fast"));
                    assert!(p.contains("description=From%20RuANIMATOR"));
                    assert!(p.contains("ispublic=False"));
                    assert!(p.contains("allowComments=False"));
                    assert!(p.contains("groupId=4242"));
                    assert_eq!(req.header("content-type"), Some("application/octet-stream"));
                    assert_eq!(req.body.as_slice(), b"<roblox!legacy>");
                    MockReply {
                        status: 200,
                        headers: vec![("Content-Type".into(), "text/plain".into())],
                        body: b"99887766".to_vec(),
                    }
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();

        let a = api(&server, None);
        let id = a
            .upload_asset(
                "Animation",
                "Run Fast",
                "From RuANIMATOR",
                Some(4242),
                "Run_Fast.rbxm",
                "model/x-rbxm",
                b"<roblox!legacy>",
            )
            .expect("legacy Upload.ashx fallback");
        assert_eq!(id, 99887766);
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn upload_animation_401_does_not_trigger_legacy_fallback() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            assert_eq!(req.path, "/apis/assets/user-auth/v1/assets");
            MockReply::json(401, r#"{"message":"Unauthorized"}"#)
        }))
        .unwrap();

        let err = api(&server, None)
            .upload_asset(
                "Animation",
                "Idle",
                "Desc",
                None,
                "Idle.rbxm",
                "model/x-rbxm",
                b"<roblox!>",
            )
            .expect_err("401 must fail without legacy fallback");
        assert!(err.0.contains("401"));
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn patch_universe_config_studio_access_to_apis_only() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            assert_eq!(req.method, "PATCH");
            assert_eq!(req.path, "/develop/v2/universes/555123/configuration");
            let body: Value = serde_json::from_slice(&req.body).expect("json body");
            assert_eq!(body, json!({ "studioAccessToApisAllowed": true }));
            MockReply::json(200, "{}")
        }))
        .unwrap();

        api(&server, None)
            .patch_universe_config(555123, json!({ "studioAccessToApisAllowed": true }))
            .expect("studioAccessToApisAllowed patch");
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn extract_image_id_from_decal_xml_gzip_binary_and_raw_png() {
        let xml_url = br#"<roblox version="4"><Item class="Decal"><Properties><Content name="Texture"><url>http://www.roblox.com/asset/?id=88112233</url></Content></Properties></Item></roblox>"#;
        assert_eq!(extract_image_id_from_decal_bytes(xml_url), Some(88112233));

        let xml_uri = br#"<roblox version="4"><Item class="Decal"><Properties><Content name="TextureContent"><uri>rbxassetid://99445566</uri></Content></Properties></Item></roblox>"#;
        assert_eq!(extract_image_id_from_decal_bytes(xml_uri), Some(99445566));

        let xml_query = br#"<roblox><Content name="Texture"><url>https://www.roblox.com/asset/?version=1&amp;id=77331100</url></Content></roblox>"#;
        assert_eq!(extract_image_id_from_decal_bytes(xml_query), Some(77331100));

        // Gzipped Decal XML
        use std::io::Write;
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(xml_url).unwrap();
        let gz_bytes = gz.finish().unwrap();
        assert_eq!(extract_image_id_from_decal_bytes(&gz_bytes), Some(88112233));

        // Binary RBXM payload containing rbxassetid://
        let binary_decal = b"<roblox!\x89\xff\x0d\x0a\x1a\x0a\x00\x00rbxassetid://55667788\x00";
        assert_eq!(extract_image_id_from_decal_bytes(binary_decal), Some(55667788));

        // Raw PNG bytes are already an image, not a Decal wrapper
        let raw_png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        assert_eq!(extract_image_id_from_decal_bytes(raw_png), None);
    }

    #[test]
    fn upload_image_sends_decal_polls_operation_and_resolves_image_id() {
        let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let polls_srv = polls.clone();
        let server = MockServer::start(Arc::new(move |req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/apis/assets/user-auth/v1/assets") => {
                    let body_str = String::from_utf8_lossy(&req.body);
                    let json_start = body_str
                        .find("Content-Type: application/json\r\n\r\n")
                        .expect("multipart request part")
                        + "Content-Type: application/json\r\n\r\n".len();
                    let json_end = body_str[json_start..]
                        .find("\r\n--")
                        .map(|i| json_start + i)
                        .expect("multipart boundary");
                    let payload: Value =
                        serde_json::from_str(&body_str[json_start..json_end]).expect("request json");
                    // Must normalize "Image" -> "Decal" on the wire
                    assert_eq!(payload["assetType"], "Decal");
                    assert_eq!(payload["displayName"], "HeroAlbedo");
                    MockReply::json(200, r#"{"path":"operations/img-op-42","done":false}"#)
                }
                ("GET", "/apis/assets/user-auth/v1/operations/img-op-42") => {
                    polls_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    MockReply::json(
                        200,
                        r#"{"path":"operations/img-op-42","done":true,"response":{"assetId":"1000001"}}"#,
                    )
                }
                ("GET", "/assetdelivery/v2/assetId/1000001") => {
                    let host = req.header("host").unwrap_or("");
                    MockReply::json(
                        200,
                        &format!(r#"{{"locations":[{{"location":"http://{host}/cdn/decal-1000001"}}]}}"#),
                    )
                }
                ("GET", "/cdn/decal-1000001") => MockReply {
                    status: 200,
                    headers: vec![("Content-Type".into(), "application/xml".into())],
                    body: br#"<roblox version="4"><Item class="Decal"><Properties><Content name="Texture"><url>http://www.roblox.com/asset/?id=2000002</url></Content></Properties></Item></roblox>"#.to_vec(),
                },
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();

        let a = api(&server, None);
        let image_id = a
            .upload_image(
                "HeroAlbedo",
                "Uploaded from RoStudio",
                None,
                "texture.png",
                "image/png",
                b"\x89PNG\r\n\x1a\n",
            )
            .expect("upload_image should resolve decal to image id");
        assert_eq!(image_id, 2000002);
        assert_eq!(polls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn upload_decal_falls_back_to_decal_id_when_assetdelivery_unavailable() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/apis/assets/user-auth/v1/assets") => {
                    MockReply::json(200, r#"{"done":true,"response":{"assetId":"333444"}}"#)
                }
                ("GET", "/assetdelivery/v2/assetId/333444") => {
                    MockReply::json(403, r#"{"errors":[{"message":"Forbidden"}]}"#)
                }
                _ => MockReply::json(404, "{}"),
            }
        }))
        .unwrap();

        let a = api(&server, None);
        let id = a
            .upload_asset("Decal", "Icon", "", None, "icon.png", "image/png", b"\x89PNG\r\n\x1a\n")
            .expect("should still succeed with fallback decal id");
        assert_eq!(id, 333444);
    }

    #[test]
    fn upload_model_uses_legacy_upload_ashx_with_roblox_wininet_user_agent() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            assert_eq!(req.method, "POST");
            assert!(req.path.starts_with("/data/Data/Upload.ashx?"));
            assert!(req.path.contains("type=Model"));
            assert!(req.path.contains("name=Starter%20Kit"));
            assert!(req.path.contains("groupId=1234"));
            assert_eq!(req.header("user-agent"), Some("Roblox/WinInet"));
            assert_eq!(req.header("content-type"), Some("application/octet-stream"));
            assert_eq!(req.body.as_slice(), b"<roblox!model>");
            MockReply {
                status: 200,
                headers: vec![("Content-Type".into(), "text/plain".into())],
                body: b"44556677".to_vec(),
            }
        }))
        .unwrap();

        let a = api(&server, None);
        let id = a
            .upload_asset(
                "Model",
                "Starter Kit",
                "Published model",
                Some(1234),
                "Starter_Kit.rbxm",
                "model/x-rbxm",
                b"<roblox!model>",
            )
            .expect("legacy model upload should succeed");
        assert_eq!(id, 44556677);
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn upload_mesh_uses_legacy_upload_ashx_with_roblox_wininet_user_agent() {
        let server = MockServer::start(Arc::new(|req: &MockRequest| {
            assert_eq!(req.method, "POST");
            assert!(req.path.starts_with("/data/Data/Upload.ashx?"));
            assert!(req.path.contains("type=Mesh"));
            assert!(req.path.contains("name=CubeMesh"));
            assert_eq!(req.header("user-agent"), Some("Roblox/WinInet"));
            assert_eq!(req.header("content-type"), Some("application/octet-stream"));
            assert_eq!(req.body.as_slice(), b"version 2.00\n");
            MockReply {
                status: 200,
                headers: vec![("Content-Type".into(), "text/plain".into())],
                body: b"88990011".to_vec(),
            }
        }))
        .unwrap();

        let a = api(&server, None);
        let id = a
            .upload_mesh("CubeMesh", "Uploaded from RoStudio", None, b"version 2.00\n")
            .expect("legacy mesh upload should succeed");
        assert_eq!(id, 88990011);
        assert_eq!(server.requests().len(), 1);
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use crate::session::{load_cookie, Session};

    /// Read-only probe of every cloud call with the person's session
    /// (`cargo test -p rostudio-account -- --ignored cloud::live`). Nothing
    /// is saved: `save_place` is never called. Prints names and numbers only.
    #[test]
    #[ignore]
    fn probe_cloud_places() {
        let Some((c, _)) = load_cookie(false).expect("cookie") else {
            println!("no session");
            return;
        };
        let s = Session::validate(c).expect("session");
        println!("signed in as {} ({})", s.profile.display(), s.profile.id);
        let a = CloudApi::new(s, Endpoints::default(), None);
        let show = |what: &str, r: Result<Vec<Experience>>| match r {
            Ok(v) => println!("{what}: {:?}", v.iter().map(|e| (e.id, e.name.as_str(), e.root_place_id, e.team_create)).collect::<Vec<_>>()),
            Err(e) => println!("{what}: {e}"),
        };
        show("my experiences", a.my_experiences());
        match a.groups() {
            Ok(g) => {
                println!("groups: {:?}", g.iter().map(|g| (g.id, &g.name, &g.role, g.can_edit)).collect::<Vec<_>>());
                for g in g {
                    show(&format!("group {}", g.id), a.group_experiences(g.id));
                }
            }
            Err(e) => println!("groups: {e}"),
        }
        let shared = a.shared_experiences();
        show("shared with me", shared.clone());
        let o = a.resolve(95206881).expect("Baseplate");
        println!("Baseplate: {o:?}, latest version {:?}", a.latest_version(95206881));
        println!("Baseplate versions: {:?}", a.versions(95206881).map(|v| v.len()));
        println!("Baseplate v1: {:?}", a.download(95206881, Some(1)).map(|(b, v)| (b.len(), v)));
        println!("Baseplate team create: {:?}", a.team_create(28220420));
        println!("icons: {:?}", a.icon_urls(&[28220420]).map(|v| v.len()));
        println!("no access: {:?}", a.download(100000005, None).map(|(b, _)| b.len()));
        println!("no such place: {:?}", a.resolve(1).map(|o| o.universe_id));
        for e in shared.unwrap_or_default() {
            let Some(root) = e.root_place_id else { continue };
            println!("{} places: {:?}", e.name, a.places(e.id).map(|p| p.len()));
            println!("{} latest version: {:?}", e.name, a.latest_version(root));
            match a.versions(root) {
                Ok(v) => println!("{} versions: {} listed, newest {:?}", e.name, v.len(), v.first()),
                Err(err) => println!("{} versions: {err}", e.name),
            }
            println!("{} team create: {:?}", e.name, a.team_create(e.id));
        }
    }
}

