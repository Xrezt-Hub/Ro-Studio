//! Roblox Cloud plugin client over the authenticated session.
//!
//! Covers installed plugin metadata (batch fetch, create, upsert, delete),
//! version info, Creator Store details/search/acquisition, plugin permissions,
//! asset delivery downloads, and plugin publishing.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::session::Session;
use crate::Error;

pub const APIS: &str = "https://apis.roblox.com";
pub const PLUGIN_METADATA_URL: &str = "https://apis.roblox.com/studio-user-data-api/plugin-metadata";
pub const PLUGIN_INFO_URL: &str = "https://apis.roblox.com/studio-plugin-api/v1/plugins";
pub const ITEM_DETAILS_URL: &str = "https://apis.roblox.com/toolbox-service/v1/items/details";
pub const PERMISSIONS_URL: &str = "https://apis.roblox.com/studio-user-settings/plugin-permissions/v2/plugins";
pub const SEARCH_URL: &str = "https://apis.roblox.com/toolbox-service/v2/assets:search";
pub const PURCHASE_URL: &str = "https://apis.roblox.com/marketplace-fiat-service/v1/product/purchase";
pub const UPLOAD_URL: &str = "https://data.roblox.com/Data/Upload.ashx";
pub const USER_AUTH_ASSETS_URL: &str = "https://apis.roblox.com/assets/user-auth/v1/assets";
pub const USER_AUTH_OPERATIONS_URL: &str = "https://apis.roblox.com/assets/user-auth/v1/operations";
/// Asset type id for `Enum.AssetType.Plugin`.
pub const PLUGIN_ASSET_TYPE: u64 = 38;

const BATCH_LIMIT: usize = 50;
const MAX_RETRY_BACKOFF_SECS: u64 = 8;

/// Failure reasons surfaced to the plugin manager UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    SignedOut,
    Offline(String),
    NotOwned,
    Moderated,
    NotAPlugin,
    NotFound,
    Other(String),
}

impl Failure {
    pub fn describe(&self) -> String {
        match self {
            Failure::SignedOut => "You are signed out. Sign in to install or update plugins.".into(),
            Failure::Offline(e) => format!("Roblox can't be reached ({e})."),
            Failure::NotOwned => "This plugin isn't in your inventory. Get it from the Creator Store first.".into(),
            Failure::Moderated => "This plugin was moderated and can't be installed.".into(),
            Failure::NotAPlugin => "That asset isn't a plugin.".into(),
            Failure::NotFound => "No asset with that id.".into(),
            Failure::Other(e) => e.clone(),
        }
    }

    /// Maps an HTTP status code and response body to a structured `Failure`.
    pub fn from_reply(status: u16, body: &str) -> Failure {
        let lower = body.to_ascii_lowercase();
        if status == 401 {
            return Failure::SignedOut;
        }
        if status == 429 {
            return Failure::Other("Roblox is busy (too many requests); try again in a moment.".into());
        }
        if lower.contains("moderat") {
            return Failure::Moderated;
        }
        if status == 404 || lower.contains("not found") || lower.contains("does not exist") {
            return Failure::NotFound;
        }
        if status == 403 || lower.contains("not authorized") || lower.contains("permission") {
            return Failure::NotOwned;
        }
        let msg = serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| {
                v.pointer("/errors/0/message")
                    .or_else(|| v.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| body.chars().take(160).collect());
        Failure::Other(format!("HTTP {status}: {msg}"))
    }
}

impl From<Failure> for Error {
    fn from(f: Failure) -> Error {
        Error(f.describe())
    }
}

fn transport_err(e: Error) -> Failure {
    Failure::Offline(e.0)
}

fn default_true() -> bool {
    true
}

/// One installed plugin entry from `studio-user-data-api/plugin-metadata`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CloudPlugin {
    pub plugin_asset_id: u64,
    #[serde(default)]
    pub asset_version_id: u64,
    #[serde(default)]
    pub latest_version: u64,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub moderated: bool,
    #[serde(default)]
    pub plugin_name: String,
    #[serde(default)]
    pub auto_update_enabled: bool,
}

/// Plugin version metadata from `studio-plugin-api/v1/plugins`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginInfo {
    pub id: u64,
    pub name: String,
    pub description: String,
    pub version_id: u64,
    pub updated: String,
}

/// Creator Store / Toolbox item details.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemDetails {
    pub id: u64,
    pub name: String,
    pub description: String,
    pub type_id: u64,
    pub creator_id: u64,
    pub creator_name: String,
    pub creator_type: u64,
    pub updated: String,
    /// `None` when not available for acquisition through the Creator Store.
    pub is_free: Option<bool>,
}

/// A single plugin permission entry (`HttpService` domain or `ScriptInjection`).
#[derive(Debug, Clone, PartialEq)]
pub struct CloudPermission {
    pub plugin_id: u64,
    pub kind: String,
    pub allowed: bool,
    pub domain: Option<String>,
}

/// A Creator Store plugin search hit.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchHit {
    pub id: u64,
    pub name: String,
    pub description: String,
    pub creator_name: String,
    pub verified: bool,
    pub is_free: bool,
    pub up_percent: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchPage {
    pub hits: Vec<SearchHit>,
    pub next: Option<String>,
}

/// RFC 3986 percent-encoding for query parameter values.
pub fn enc(s: &str) -> String {
    let mut encoded = String::with_capacity(s.len());
    for byte in s.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// Retries an authenticated HTTP call on HTTP 429 using doubling backoff up to `max_wait_secs`.
fn retry_on_rate_limit<T>(
    max_wait_secs: u64,
    mut call: impl FnMut() -> std::result::Result<(u16, T), Failure>,
) -> std::result::Result<(u16, T), Failure> {
    let mut delay_secs = 2u64;
    loop {
        let (code, body) = call()?;
        if code != 429 || delay_secs > max_wait_secs {
            return Ok((code, body));
        }
        std::thread::sleep(Duration::from_secs(delay_secs));
        delay_secs = delay_secs.saturating_mul(2);
    }
}

/// Performs a session-authenticated GET and decodes the JSON reply.
fn get_json(s: &Session, url: &str) -> std::result::Result<Value, Failure> {
    let (code, body) = retry_on_rate_limit(MAX_RETRY_BACKOFF_SECS, || {
        s.get(url).map_err(transport_err)
    })?;
    if code != 200 {
        return Err(Failure::from_reply(code, &body));
    }
    serde_json::from_str(&body).map_err(|e| Failure::Other(format!("{url}: {e}")))
}

/// Sends a CSRF-protected JSON mutation with exponential backoff on HTTP 429.
fn send_json_csrf(
    s: &Session,
    method: &str,
    url: &str,
    body: &[u8],
) -> std::result::Result<(u16, String), Failure> {
    retry_on_rate_limit(MAX_RETRY_BACKOFF_SECS, || {
        s.send_csrf(method, url, "application/json", body)
            .map_err(transport_err)
    })
}

/// Serializes a `CloudPlugin` record into the wire JSON expected by `plugin-metadata`.
pub fn metadata_payload(row: &CloudPlugin) -> Value {
    serde_json::json!({
        "pluginAssetId": row.plugin_asset_id,
        "assetVersionId": row.asset_version_id,
        "latestVersion": row.latest_version,
        "enabled": row.enabled,
        "moderated": row.moderated,
        "pluginName": row.plugin_name,
        "autoUpdateEnabled": row.auto_update_enabled,
    })
}

/// Returns the resource URL for deleting a plugin metadata row by asset ID.
pub fn metadata_delete_url(asset_id: u64) -> String {
    format!("{PLUGIN_METADATA_URL}/{asset_id}")
}

/// Fetches the signed-in account's installed cloud plugins, deduplicated by asset ID.
pub fn installed(s: &Session) -> std::result::Result<Vec<CloudPlugin>, Failure> {
    let payload = get_json(s, PLUGIN_METADATA_URL)?;
    let mut seen_ids = HashSet::new();
    Ok(parse_installed(&payload)
        .into_iter()
        .filter(|entry| seen_ids.insert(entry.plugin_asset_id))
        .collect())
}

/// Extracts `CloudPlugin` entries from a `plugin-metadata` response object.
pub fn parse_installed(v: &Value) -> Vec<CloudPlugin> {
    v.get("pluginMetadata")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|node| serde_json::from_value::<CloudPlugin>(node.clone()).ok())
        .collect()
}

/// Creates a new cloud plugin metadata row, falling back to `upsert_metadata` on HTTP 409.
pub fn create_metadata(s: &Session, row: &CloudPlugin) -> std::result::Result<(), Failure> {
    let serialized = metadata_payload(row).to_string();
    let (code, body) = send_json_csrf(s, "POST", PLUGIN_METADATA_URL, serialized.as_bytes())?;
    match code {
        200..=299 => Ok(()),
        409 => upsert_metadata(s, row),
        _ => Err(Failure::from_reply(code, &body)),
    }
}

/// Updates an existing cloud plugin metadata row, or inserts it via `POST` if HTTP 404.
pub fn upsert_metadata(s: &Session, row: &CloudPlugin) -> std::result::Result<(), Failure> {
    let serialized = metadata_payload(row).to_string();
    let (code, body) = send_json_csrf(s, "PUT", PLUGIN_METADATA_URL, serialized.as_bytes())?;
    match code {
        200..=299 => Ok(()),
        404 => {
            let (post_code, post_body) =
                send_json_csrf(s, "POST", PLUGIN_METADATA_URL, serialized.as_bytes())?;
            if (200..300).contains(&post_code) {
                Ok(())
            } else {
                Err(Failure::from_reply(post_code, &post_body))
            }
        }
        _ => Err(Failure::from_reply(code, &body)),
    }
}

/// Deletes a cloud plugin metadata row, treating HTTP 404 as idempotent success.
pub fn delete_metadata(s: &Session, asset_id: u64) -> std::result::Result<(), Failure> {
    let endpoint = metadata_delete_url(asset_id);
    let (code, body) = send_json_csrf(s, "DELETE", &endpoint, b"")?;
    match code {
        200..=299 | 404 => Ok(()),
        _ => Err(Failure::from_reply(code, &body)),
    }
}

/// Batch-fetches current plugin version metadata in chunks of 50 IDs.
pub fn plugin_info(s: &Session, ids: &[u64]) -> std::result::Result<HashMap<u64, PluginInfo>, Failure> {
    let mut out = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(BATCH_LIMIT) {
        if chunk.is_empty() {
            continue;
        }
        let joined = chunk.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
        let v = get_json(s, &format!("{PLUGIN_INFO_URL}?pluginIds={joined}"))?;
        for entry in parse_plugin_info(&v) {
            out.insert(entry.id, entry);
        }
    }
    Ok(out)
}

pub fn parse_plugin_info(v: &Value) -> Vec<PluginInfo> {
    v.get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(PluginInfo {
                id: item.get("id")?.as_u64()?,
                name: item.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
                description: item.get("description").and_then(Value::as_str).unwrap_or("").to_owned(),
                version_id: item.get("versionId").and_then(Value::as_u64).unwrap_or(0),
                updated: item.get("updated").and_then(Value::as_str).unwrap_or("").to_owned(),
            })
        })
        .collect()
}

/// Batch-fetches Toolbox / Creator Store item details in chunks of 50 IDs.
pub fn item_details(s: &Session, ids: &[u64]) -> std::result::Result<HashMap<u64, ItemDetails>, Failure> {
    let mut out = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(BATCH_LIMIT) {
        if chunk.is_empty() {
            continue;
        }
        let joined = chunk.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
        let v = get_json(s, &format!("{ITEM_DETAILS_URL}?assetIds={joined}"))?;
        for detail in parse_item_details(&v) {
            out.insert(detail.id, detail);
        }
    }
    Ok(out)
}

pub fn parse_item_details(v: &Value) -> Vec<ItemDetails> {
    v.get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let asset = entry.get("asset")?;
            let creator = entry.get("creator");
            let str_field = |obj: Option<&Value>, key: &str| {
                obj.and_then(|o| o.get(key))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            };
            let u64_field = |obj: Option<&Value>, key: &str| {
                obj.and_then(|o| o.get(key))
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
            };
            Some(ItemDetails {
                id: asset.get("id")?.as_u64()?,
                name: str_field(Some(asset), "name"),
                description: str_field(Some(asset), "description"),
                type_id: u64_field(Some(asset), "typeId"),
                creator_id: u64_field(creator, "id"),
                creator_name: str_field(creator, "name"),
                creator_type: u64_field(creator, "type"),
                updated: str_field(Some(asset), "updatedUtc"),
                is_free: entry.pointer("/fiatProduct/isFree").and_then(Value::as_bool),
            })
        })
        .collect()
}

/// Fetches all cloud plugin permissions (`HttpService` and `ScriptInjection`),
/// paginating via `nextCursor`.
pub fn permissions(s: &Session) -> std::result::Result<Vec<CloudPermission>, Failure> {
    let mut out = Vec::new();
    for kind in ["HttpService", "ScriptInjection"] {
        let mut cursor: Option<String> = None;
        for _ in 0..200 {
            let mut url = format!("{PERMISSIONS_URL}?permissionType={kind}");
            if let Some(ref c) = cursor {
                url.push_str("&cursor=");
                url.push_str(&enc(c));
            }
            let page = get_json(s, &url)?;
            out.extend(parse_permissions(&page));
            match page.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() && Some(next) != cursor.as_deref() => {
                    cursor = Some(next.to_owned());
                }
                _ => break,
            }
        }
    }
    Ok(out)
}

pub fn parse_permissions(v: &Value) -> Vec<CloudPermission> {
    let mut out = Vec::new();
    for plugin in v.get("data").and_then(Value::as_array).into_iter().flatten() {
        let Some(plugin_id) = plugin.get("pluginId").and_then(Value::as_u64) else {
            continue;
        };
        for row in plugin
            .get("permissions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            out.push(CloudPermission {
                plugin_id,
                kind: row.get("type").and_then(Value::as_str).unwrap_or("").to_owned(),
                allowed: row.get("isAllowed").and_then(Value::as_bool).unwrap_or(false),
                domain: row.get("domain").and_then(Value::as_str).map(str::to_owned),
            });
        }
    }
    out
}

/// Downloads a plugin asset payload (specific version or latest), verifying `Plugin` asset type.
pub fn download(s: &Session, asset_id: u64, version_id: Option<u64>) -> std::result::Result<Vec<u8>, Failure> {
    let url = match version_id {
        Some(ver) if ver != 0 => format!("https://assetdelivery.roblox.com/v2/assetVersionId/{ver}"),
        _ => format!("https://assetdelivery.roblox.com/v2/assetId/{asset_id}"),
    };
    let mut backoff = 2u64;
    let (status, body) = loop {
        let (st, raw) = s.fetch_bytes(&url, true).map_err(transport_err)?;
        if st != 429 || backoff > 4 {
            break (st, raw);
        }
        std::thread::sleep(Duration::from_secs(backoff));
        backoff *= 2;
    };

    // Fallback to v1 redirect when a specific older version fails on v2.
    if status != 200 {
        if let Some(ver) = version_id.filter(|&v| v != 0) {
            let v1_url = format!("https://assetdelivery.roblox.com/v1/asset/?assetversionid={ver}");
            let (st1, loc, _) = s.get_with_header(&v1_url, "location").map_err(transport_err)?;
            if let (300..=399, Some(redirect_url)) = (st1, loc) {
                let (st2, payload) = s.fetch_bytes(&redirect_url, false).map_err(transport_err)?;
                if (200..300).contains(&st2) {
                    return Ok(payload);
                }
            }
        }
    }

    let text = String::from_utf8_lossy(&body);
    let json: Value = serde_json::from_str(&text).map_err(|_| Failure::from_reply(status, &text))?;
    if let Some(asset_type) = json.get("assetTypeId").and_then(Value::as_u64) {
        if asset_type != PLUGIN_ASSET_TYPE {
            return Err(Failure::NotAPlugin);
        }
    }
    let Some(location) = json.pointer("/locations/0/location").and_then(Value::as_str) else {
        let msg = json.pointer("/errors/0/message").and_then(Value::as_str).unwrap_or("");
        let code = json
            .pointer("/errors/0/code")
            .and_then(Value::as_u64)
            .unwrap_or(status as u64) as u16;
        return Err(Failure::from_reply(if status == 200 { code } else { status }, msg));
    };
    let (dl_status, payload) = s.fetch_bytes(location, false).map_err(transport_err)?;
    if !(200..300).contains(&dl_status) {
        return Err(Failure::Other(format!("plugin {asset_id}: download returned HTTP {dl_status}")));
    }
    Ok(payload)
}

/// Searches Creator Store plugins with optional pagination token.
pub fn search(s: &Session, query: &str, page: Option<&str>) -> std::result::Result<SearchPage, Failure> {
    let mut url = format!("{SEARCH_URL}?searchCategoryType=Plugin&maxPageSize=30&query={}", enc(query));
    if let Some(token) = page {
        url.push_str("&pageToken=");
        url.push_str(&enc(token));
    }
    let json = get_json(s, &url)?;
    Ok(parse_search(&json))
}

pub fn parse_search(v: &Value) -> SearchPage {
    let hits = v
        .get("creatorStoreAssets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let asset = entry.get("asset")?;
            let price = entry
                .pointer("/creatorStoreProduct/purchasePrice/quantity/significand")
                .and_then(Value::as_i64);
            Some(SearchHit {
                id: asset.get("id")?.as_u64()?,
                name: asset.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
                description: asset.get("description").and_then(Value::as_str).unwrap_or("").to_owned(),
                creator_name: entry.pointer("/creator/name").and_then(Value::as_str).unwrap_or("").to_owned(),
                verified: entry.pointer("/creator/verified").and_then(Value::as_bool).unwrap_or(false),
                is_free: price.unwrap_or(0) == 0,
                up_percent: entry.pointer("/voting/upVotePercent").and_then(Value::as_u64),
            })
        })
        .collect();
    let next = v
        .get("nextPageToken")
        .and_then(Value::as_str)
        .filter(|tok| !tok.is_empty())
        .map(str::to_owned);
    SearchPage { hits, next }
}

/// Checks whether the given user owns an asset.
pub fn owns(s: &Session, user_id: u64, asset_id: u64) -> std::result::Result<bool, Failure> {
    let url = format!("https://inventory.roblox.com/v1/users/{user_id}/items/Asset/{asset_id}/is-owned");
    let (status, text) = s.get(&url).map_err(transport_err)?;
    match status {
        200 => Ok(text.trim() == "true"),
        _ => Err(Failure::from_reply(status, &text)),
    }
}

/// Outcome of acquiring a free plugin from the Creator Store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Acquired {
    Now,
    AlreadyOwned,
}

/// Builds the purchase request body for a free Creator Store plugin.
pub fn purchase_body(asset_id: u64) -> Value {
    serde_json::json!({
        "expectedPrice": {
            "currencyCode": "USD",
            "quantity": {"significand": 0, "exponent": 0}
        },
        "productKey": {
            "productNamespace": "PRODUCT_NAMESPACE_CREATOR_MARKETPLACE_ASSET",
            "productType": "PRODUCT_TYPE_PLUGIN",
            "productTargetId": asset_id.to_string(),
        }
    })
}

/// Acquires a free plugin into the user's inventory (refuses paid plugins).
pub fn acquire_free(s: &Session, asset_id: u64) -> std::result::Result<Acquired, Failure> {
    let details = item_details(s, &[asset_id])?;
    let Some(item) = details.get(&asset_id) else {
        return Err(Failure::NotFound);
    };
    if item.type_id != PLUGIN_ASSET_TYPE {
        return Err(Failure::NotAPlugin);
    }
    if item.is_free != Some(true) {
        return Err(Failure::Other("This plugin isn't free; buy it on the Creator Store website.".into()));
    }
    let payload = purchase_body(asset_id).to_string();
    let (status, text) = s
        .post_csrf(PURCHASE_URL, "application/json", payload.as_bytes())
        .map_err(transport_err)?;
    let reply: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let tx_status = reply
        .get("purchaseTransactionStatus")
        .and_then(Value::as_str)
        .unwrap_or("");
    match (status, tx_status) {
        (_, "PURCHASE_TRANSACTION_STATUS_SUCCESS") => Ok(Acquired::Now),
        (_, "PURCHASE_TRANSACTION_STATUS_ALREADY_OWNED") => Ok(Acquired::AlreadyOwned),
        (200, _) if reply.get("purchased").and_then(Value::as_bool) == Some(true) => Ok(Acquired::Now),
        (_, code) if !code.is_empty() => Err(Failure::Other(format!("Purchase refused: {code}"))),
        _ => Err(Failure::from_reply(status, &text)),
    }
}

/// Request parameters for publishing a new plugin or overwriting an existing one.
#[derive(Debug, Clone, PartialEq)]
pub struct PublishRequest {
    /// Existing plugin asset ID to overwrite, or `None` to create a new asset.
    pub overwrite: Option<u64>,
    pub name: String,
    pub description: String,
    /// Optional group ID to publish under (`None` publishes under the signed-in user).
    pub group_id: Option<u64>,
}

impl PublishRequest {
    /// HTTP method and target URL (`POST` for new, `PATCH` for overwrite).
    pub fn target(&self) -> (&'static str, String) {
        match self.overwrite {
            Some(id) => ("PATCH", format!("{USER_AUTH_ASSETS_URL}/{id}")),
            None => ("POST", USER_AUTH_ASSETS_URL.to_owned()),
        }
    }

    /// JSON metadata part for the multipart plugin upload.
    pub fn request_json(&self, user_id: u64) -> Value {
        let creator = match self.group_id {
            Some(group_id) => serde_json::json!({"groupId": group_id.to_string()}),
            None => serde_json::json!({"userId": user_id.to_string()}),
        };
        let mut req = serde_json::json!({
            "assetType": "Plugin",
            "displayName": self.name,
            "description": self.description,
            "creationContext": {"creator": creator, "expectedPrice": 0},
        });
        if let Some(id) = self.overwrite {
            req["assetId"] = serde_json::json!(id.to_string());
        }
        req
    }

    /// Multipart form-data payload containing `request` JSON and `fileContent` `.rbxm`.
    pub fn body(&self, user_id: u64, rbxm: &[u8]) -> (String, Vec<u8>) {
        crate::asset_upload::multipart(&self.request_json(user_id), "asset.rbxm", "model/x-rbxm", rbxm)
    }
}

/// Uploads a binary plugin model and polls the async operation until completion.
pub fn publish(s: &Session, req: &PublishRequest, rbxm: &[u8]) -> std::result::Result<u64, Failure> {
    if req.name.trim().is_empty() {
        return Err(Failure::Other("A plugin needs a name.".into()));
    }
    let (method, url) = req.target();
    let (content_type, body) = req.body(s.profile.id, rbxm);
    let (status, text) = s
        .send_csrf(method, &url, &content_type, &body)
        .map_err(transport_err)?;
    if !(200..300).contains(&status) {
        return Err(Failure::from_reply(status, &text));
    }
    let op = crate::asset_upload::wait_for_operation(
        &text,
        USER_AUTH_OPERATIONS_URL,
        |poll_url| {
            let (st, reply) = s.get(poll_url).map_err(transport_err)?;
            if st != 200 {
                return Err(Failure::from_reply(st, &reply));
            }
            Ok(reply)
        },
        Failure::Other,
    )?;
    let asset_id = op
        .pointer("/response/assetId")
        .and_then(|v| v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_u64()))
        .or(req.overwrite);
    asset_id.ok_or_else(|| {
        Failure::Other(format!(
            "upload finished without an asset id: {}",
            op.to_string().chars().take(200).collect::<String>()
        ))
    })
}

/// Returns true when a newer plugin version is available.
pub fn has_update(installed_version: u64, current_version: u64) -> bool {
    current_version != 0 && installed_version != current_version
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cloud_metadata_info_and_permissions() {
        let meta: Value = serde_json::from_str(
            r#"{"pluginMetadata":[{"pluginAssetId":2268520847,"assetVersionId":12672462458357,"latestVersion":0,"enabled":true,"moderated":false,"pluginName":"Brushtool 2.1","autoUpdateEnabled":false},{"pluginAssetId":8290961982,"assetVersionId":29068666629,"latestVersion":29068666629,"enabled":false,"moderated":false,"pluginName":"Curves [Splines]","autoUpdateEnabled":false}],"cursor":""}"#,
        )
        .unwrap();
        let rows = parse_installed(&meta);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].plugin_asset_id, 8290961982);
        assert!(!rows[1].enabled);

        let payload = metadata_payload(&rows[0]);
        assert_eq!(payload["pluginAssetId"], 2268520847u64);
        assert_eq!(payload["enabled"], true);
        assert_eq!(
            metadata_delete_url(8290961982),
            "https://apis.roblox.com/studio-user-data-api/plugin-metadata/8290961982"
        );

        let info_json: Value = serde_json::from_str(
            r#"{"data":[{"id":10035824259,"name":"Time Tracker","description":"x","versionId":14475959943,"updated":"2022-10-29T19:20:14.087Z"}]}"#,
        )
        .unwrap();
        assert_eq!(parse_plugin_info(&info_json)[0].version_id, 14475959943);

        let perms_json: Value = serde_json::from_str(
            r#"{"data":[{"pluginId":4596373254,"permissions":[{"id":1,"type":"ScriptInjection","isAllowed":true,"domain":null},{"id":2,"type":"HttpService","isAllowed":false,"domain":"example.com"}]}]}"#,
        )
        .unwrap();
        let perms = parse_permissions(&perms_json);
        assert_eq!(perms.len(), 2);
        assert_eq!(perms[1].domain.as_deref(), Some("example.com"));
        assert!(has_update(1, 2) && !has_update(2, 2) && !has_update(2, 0));
    }

    #[test]
    fn publish_request_and_purchase_body() {
        let req = PublishRequest {
            overwrite: None,
            name: "rostudio publish test".into(),
            description: "a & b".into(),
            group_id: None,
        };
        assert_eq!(req.target(), ("POST", USER_AUTH_ASSETS_URL.to_owned()));
        let json = req.request_json(7);
        assert_eq!(json["assetType"], "Plugin");
        assert_eq!(json.pointer("/creationContext/creator/userId").unwrap(), "7");

        let (ct, body) = req.body(7, b"<roblox!xyz");
        assert!(ct.starts_with("multipart/form-data; boundary="));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"fileContent\"; filename=\"asset.rbxm\""));
        assert!(text.contains("<roblox!xyz"));

        let overwrite = PublishRequest { overwrite: Some(99), ..req };
        assert_eq!(overwrite.target().0, "PATCH");
        assert_eq!(overwrite.request_json(7)["assetId"], "99");

        let purchase = purchase_body(5);
        assert_eq!(purchase.pointer("/productKey/productType").unwrap(), "PRODUCT_TYPE_PLUGIN");
        assert_eq!(purchase.pointer("/productKey/productTargetId").unwrap(), "5");
    }

    #[test]
    fn failure_classification() {
        assert_eq!(Failure::from_reply(401, ""), Failure::SignedOut);
        assert_eq!(
            Failure::from_reply(403, r#"{"errors":[{"code":0,"message":"User is not authorized to access Asset."}]}"#),
            Failure::NotOwned
        );
        assert_eq!(Failure::from_reply(409, "Asset is moderated"), Failure::Moderated);
    }
}
