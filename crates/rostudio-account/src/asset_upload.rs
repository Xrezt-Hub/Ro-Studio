//! Helpers for single-part and chunked multipart Roblox User-Auth asset uploads.

use std::time::{Duration, Instant};

use md5::{Digest, Md5};
use serde_json::Value;

pub(crate) const ASSETS_PATH: &str = "/assets/user-auth/v1/assets";
pub(crate) const OPERATIONS_PATH: &str = "/assets/user-auth/v1/operations";

/// Payload size above which uploads switch to presigned multipart chunks (7 MiB).
pub(crate) const MULTIPART_THRESHOLD: usize = 7 * 1024 * 1024;
const DEFAULT_CHUNK_BYTES: usize = 7 * 1024 * 1024;
/// Upper bound on place file uploads accepted by Studio endpoints (98 MiB).
pub(crate) const PLACE_SIZE_LIMIT: usize = 98 * 1024 * 1024;

const OPERATION_POLL_BUDGET: Duration = Duration::from_secs(60);
const OPERATION_MAX_POLLS: usize = 80;
const OPERATION_POLL_SCHEDULE_MS: &[u64] = &[100, 150, 200, 300, 500, 750];

const CONTROL_CALL_TIMEOUT: Duration = Duration::from_secs(60);
const STORAGE_DNS_TIMEOUT: Duration = Duration::from_secs(15);
const STORAGE_TRANSFER_TIMEOUT: Duration = Duration::from_secs(60);
const STORAGE_TOTAL_TIMEOUT: Duration = Duration::from_secs(120);
const STORAGE_RETRY_LIMIT: usize = 3;
const STORAGE_ERR_PREVIEW_LIMIT: u64 = 512;

/// Builds a `multipart/form-data` payload with a JSON `request` part and a
/// binary `fileContent` part, picking a boundary that never collides with `bytes`.
pub(crate) fn multipart(
    request: &Value,
    filename: &str,
    content_type: &str,
    bytes: &[u8],
) -> (String, Vec<u8>) {
    let mut boundary = String::from("----rostudio-upload-boundary-9a3e");
    while bytes
        .windows(boundary.len())
        .any(|slice| slice == boundary.as_bytes())
    {
        boundary.push('z');
    }

    let preamble = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"request\"\r\n\
         Content-Type: application/json\r\n\r\n\
         {request}\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"fileContent\"; filename=\"{filename}\"\r\n\
         Content-Type: {content_type}\r\n\r\n"
    );
    let epilogue = format!("\r\n--{boundary}--\r\n");

    let mut payload = Vec::with_capacity(preamble.len() + bytes.len() + epilogue.len());
    payload.extend_from_slice(preamble.as_bytes());
    payload.extend_from_slice(bytes);
    payload.extend_from_slice(epilogue.as_bytes());

    (format!("multipart/form-data; boundary={boundary}"), payload)
}

/// Validates that an operation identifier contains only safe path-segment characters.
fn is_safe_operation_id(candidate: &str) -> bool {
    !candidate.is_empty()
        && candidate
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_')
}

/// Extracts and validates the opaque operation ID from a server operation path.
fn extract_operation_id<'a>(raw_path: &'a str, operations_url: &str) -> Option<&'a str> {
    let abs_prefix = format!("{operations_url}/");
    let rel_prefix = format!("{OPERATIONS_PATH}/");
    let stripped = raw_path
        .strip_prefix("operations/")
        .or_else(|| raw_path.strip_prefix(&rel_prefix))
        .or_else(|| raw_path.strip_prefix(&abs_prefix))
        .unwrap_or(raw_path);
    is_safe_operation_id(stripped).then_some(stripped)
}

/// Polls an asynchronous Roblox asset operation until `done == true`, an
/// explicit `error` field appears, or the 60-second deadline expires.
pub(crate) fn wait_for_operation<E>(
    initial: &str,
    operations_url: &str,
    mut fetch: impl FnMut(&str) -> Result<String, E>,
    error: impl Fn(String) -> E,
) -> Result<Value, E> {
    let decode = |raw: &str| {
        serde_json::from_str::<Value>(raw)
            .map_err(|e| error(format!("Invalid upload operation reply: {e}")))
    };

    let mut state = decode(initial)?;
    let mut poll_endpoint: Option<String> = None;
    let deadline = Instant::now() + OPERATION_POLL_BUDGET;

    for step in 0..=OPERATION_MAX_POLLS {
        if let Some(err_val) = state.get("error").filter(|v| !v.is_null()) {
            return Err(error(format!("Upload operation failed: {err_val}")));
        }
        if state.get("done").and_then(Value::as_bool) == Some(true) {
            return Ok(state);
        }
        if step == OPERATION_MAX_POLLS || Instant::now() >= deadline {
            break;
        }

        let target_url = match poll_endpoint.as_deref() {
            Some(existing) => existing,
            None => {
                let raw_path = state
                    .get("path")
                    .or_else(|| state.get("operationId"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| error("Upload reply is missing its operation ID".to_owned()))?;
                let op_id = extract_operation_id(raw_path, operations_url).ok_or_else(|| {
                    error("Upload reply contains an invalid operation path".to_owned())
                })?;
                poll_endpoint = Some(format!("{operations_url}/{op_id}"));
                poll_endpoint.as_deref().unwrap()
            }
        };

        let wait_ms = OPERATION_POLL_SCHEDULE_MS
            .get(step)
            .copied()
            .unwrap_or(1000);
        std::thread::sleep(Duration::from_millis(wait_ms));
        state = decode(&fetch(target_url)?)?;
    }

    Err(error(
        "Upload operation did not finish within 60 seconds".to_owned(),
    ))
}

/// Validates that a presigned storage URL uses HTTPS (or localhost during tests).
fn allowed_storage_url(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    #[cfg(test)]
    if url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:") {
        return true;
    }
    false
}

/// Returns true when a presigned-storage HTTP status warrants retrying the chunk.
fn is_retryable_storage_status(code: u16) -> bool {
    matches!(code, 408 | 429 | 500..=599)
}

/// Builds a bounded HTTP client for presigned S3 chunk PUT uploads.
fn storage_http_client() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_resolve(Some(STORAGE_DNS_TIMEOUT))
        .timeout_connect(Some(crate::http::CONNECT_TIMEOUT))
        .timeout_per_write(Some(STORAGE_TRANSFER_TIMEOUT))
        .timeout_recv_response(Some(STORAGE_TRANSFER_TIMEOUT))
        .timeout_per_read(Some(STORAGE_TRANSFER_TIMEOUT))
        .timeout_global(Some(STORAGE_TOTAL_TIMEOUT))
        .max_idle_connections_per_host(crate::http::MAX_IDLE_CONNECTIONS_PER_HOST)
        .max_idle_connections(crate::http::MAX_IDLE_CONNECTIONS)
        .build();
    crate::http::agent(config)
}

fn describe_storage_rejection(chunk_index: usize, status: u16, body: &str) -> String {
    let snippet = body.trim();
    if snippet.is_empty() {
        format!("Storage chunk {chunk_index} upload rejected with HTTP {status}")
    } else {
        let preview: String = snippet.chars().take(160).collect();
        format!("Storage chunk {chunk_index} upload rejected with HTTP {status}: {preview}")
    }
}

/// Uploads one chunk to its presigned storage URL with bounded retries.
fn upload_chunk_with_retries(
    client: &ureq::Agent,
    chunk_index: usize,
    presigned_url: &str,
    data: &[u8],
) -> Result<String, String> {
    let mut failure: Option<String> = None;

    for attempt in 0..STORAGE_RETRY_LIMIT {
        match client.put(presigned_url).send(data) {
            Ok(mut resp) => {
                let code = resp.status().as_u16();
                if (200..300).contains(&code) {
                    if let Some(etag) = resp
                        .headers()
                        .get("etag")
                        .and_then(|v| v.to_str().ok())
                        .filter(|v| !v.is_empty())
                    {
                        return Ok(etag.to_owned());
                    }
                    failure = Some(format!(
                        "Storage chunk {chunk_index} returned HTTP {code} without an ETag header"
                    ));
                } else {
                    let snippet = resp
                        .body_mut()
                        .with_config()
                        .limit(STORAGE_ERR_PREVIEW_LIMIT)
                        .read_to_string()
                        .unwrap_or_default();
                    let msg = describe_storage_rejection(chunk_index, code, &snippet);
                    if !is_retryable_storage_status(code) {
                        return Err(msg);
                    }
                    failure = Some(msg);
                }
            }
            Err(err) => {
                failure = Some(format!(
                    "Storage chunk {chunk_index} upload failed (network/timeout): {err}"
                ));
            }
        }

        if attempt + 1 < STORAGE_RETRY_LIMIT {
            std::thread::sleep(Duration::from_secs(1u64 << attempt));
        }
    }

    Err(failure.unwrap_or_else(|| format!("Uploading chunk {chunk_index} to storage failed")))
}

fn json_usize(value: Option<&Value>) -> Option<usize> {
    value.and_then(|v| {
        v.as_u64()
            .map(|n| n as usize)
            .or_else(|| v.as_str()?.parse::<usize>().ok())
    })
}

/// Runs a chunked multipart asset upload using the standard 7 MiB chunk size.
#[allow(clippy::too_many_arguments)]
pub(crate) fn multipart_upload<E>(
    session: &crate::session::Session,
    apis: &str,
    method: &str,
    start_url: &str,
    asset: Value,
    content_type: &str,
    bytes: &[u8],
    error: impl Fn(String) -> E,
    check_reply: impl Fn(u16, String) -> Result<String, E>,
) -> Result<String, E> {
    multipart_upload_chunks(
        session,
        apis,
        method,
        start_url,
        asset,
        content_type,
        bytes,
        DEFAULT_CHUNK_BYTES,
        error,
        check_reply,
    )
}

/// Runs a chunked multipart asset upload with a caller-specified chunk size.
#[allow(clippy::too_many_arguments)]
pub(crate) fn multipart_upload_chunks<E>(
    session: &crate::session::Session,
    apis: &str,
    method: &str,
    start_url: &str,
    asset: Value,
    content_type: &str,
    bytes: &[u8],
    chunk_size: usize,
    error: impl Fn(String) -> E,
    check_reply: impl Fn(u16, String) -> Result<String, E>,
) -> Result<String, E> {
    let checksum_hex: String = Md5::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let plan: Vec<usize> = bytes.chunks(chunk_size.max(1)).map(<[u8]>::len).collect();

    let start_body = serde_json::json!({
        "asset": asset,
        "file": {
            "contentType": content_type,
            "filesize": bytes.len(),
            "md5Checksum": checksum_hex,
            "chunkPlan": plan,
        },
    });

    let control_post = |verb: &str, endpoint: &str, payload: &[u8]| -> Result<String, E> {
        let (status, text) = session
            .send_csrf_with_timeout(
                verb,
                endpoint,
                "application/json",
                payload,
                Some(CONTROL_CALL_TIMEOUT),
            )
            .map_err(|e| error(e.0))?;
        check_reply(status, text)
    };

    let init_text = control_post(method, start_url, start_body.to_string().as_bytes())?;
    let init_json: Value = serde_json::from_str(&init_text)
        .map_err(|e| error(format!("Invalid multipart upload reply: {e}")))?;

    let op_id = init_json
        .get("operationPath")
        .and_then(Value::as_str)
        .and_then(|path| path.strip_prefix("operations/"))
        .filter(|id| is_safe_operation_id(id))
        .ok_or_else(|| error("Multipart upload reply has no valid operationPath".to_owned()))?;
    let op_endpoint = format!("{apis}{OPERATIONS_PATH}/{op_id}");

    let parts = init_json
        .get("uploadUrls")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
        .ok_or_else(|| error("Multipart upload reply has no uploadUrls".to_owned()))?;

    let s3_client = storage_http_client();
    for part in parts {
        let chunk_id = json_usize(part.get("chunkNum"))
            .ok_or_else(|| error("Multipart upload URL has no chunkNum".to_owned()))?;
        let start = json_usize(part.get("contentStart")).unwrap_or(0);
        let len = json_usize(part.get("contentLength"))
            .ok_or_else(|| error(format!("Multipart chunk {chunk_id} has no contentLength")))?;
        let chunk_bytes = start
            .checked_add(len)
            .and_then(|end| bytes.get(start..end))
            .ok_or_else(|| error(format!("Multipart chunk {chunk_id} is outside the file")))?;

        let target = part
            .get("url")
            .and_then(Value::as_str)
            .filter(|u| allowed_storage_url(u))
            .ok_or_else(|| error(format!("Multipart chunk {chunk_id} has no https upload URL")))?;
        let verb = part.get("httpVerb").and_then(Value::as_str).unwrap_or("PUT");
        if verb != "PUT" {
            return Err(error(format!("Multipart chunk {chunk_id} wants HTTP {verb}")));
        }

        let etag =
            upload_chunk_with_retries(&s3_client, chunk_id, target, chunk_bytes).map_err(&error)?;
        let chunk_done = serde_json::json!({ "chunkNum": chunk_id, "etag": etag });
        control_post(
            "POST",
            &format!("{op_endpoint}:multipartUploadChunkComplete"),
            chunk_done.to_string().as_bytes(),
        )?;
    }

    control_post(
        "POST",
        &format!("{op_endpoint}:multipartUploadComplete"),
        b"{}",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_id_validation() {
        assert!(is_safe_operation_id("abc-123_XYZ"));
        assert!(!is_safe_operation_id(""));
        assert!(!is_safe_operation_id("../escape"));
        assert!(!is_safe_operation_id("op/nested"));
    }

    #[test]
    fn storage_url_scheme_guard() {
        assert!(allowed_storage_url("https://s3.amazonaws.com/bucket/key"));
        assert!(allowed_storage_url("http://127.0.0.1:9000/chunk"));
        assert!(!allowed_storage_url("http://example.com/chunk"));
    }

    #[test]
    fn retryable_storage_statuses() {
        for status in [408, 429, 500, 502, 503, 504] {
            assert!(is_retryable_storage_status(status));
        }
        for status in [200, 400, 401, 403, 404] {
            assert!(!is_retryable_storage_status(status));
        }
    }

    #[test]
    fn rejection_formatting() {
        assert_eq!(
            describe_storage_rejection(3, 403, "   "),
            "Storage chunk 3 upload rejected with HTTP 403"
        );
        assert_eq!(
            describe_storage_rejection(1, 503, "SlowDown"),
            "Storage chunk 1 upload rejected with HTTP 503: SlowDown"
        );
    }
}
