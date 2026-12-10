use serde_json::Value;
use std::time::{Duration, Instant};

pub(crate) const ASSETS_PATH: &str = "/assets/user-auth/v1/assets";
pub(crate) const OPERATIONS_PATH: &str = "/assets/user-auth/v1/operations";

/// Threshold above which asset uploads switch to chunked multipart storage upload (7 MiB).
pub(crate) const MULTIPART_THRESHOLD: usize = 7 * 1024 * 1024;
const MULTIPART_CHUNK_SIZE: usize = 7 * 1024 * 1024;
/// Maximum place upload payload size (98 MiB).
pub(crate) const PLACE_SIZE_LIMIT: usize = 98 * 1024 * 1024;

const API_CALL_TIMEOUT: Duration = Duration::from_secs(60);
const S3_RESOLVE_TIMEOUT: Duration = Duration::from_secs(15);
const S3_GLOBAL_TIMEOUT: Duration = Duration::from_secs(120);
const S3_IO_TIMEOUT: Duration = Duration::from_secs(60);
const S3_MAX_ATTEMPTS: usize = 3;
const S3_ERROR_BODY_LIMIT: u64 = 512;

pub(crate) fn multipart(
    request: &Value,
    filename: &str,
    content_type: &str,
    bytes: &[u8],
) -> (String, Vec<u8>) {
    let mut boundary = "----rustudio-asset-upload-7c1f".to_owned();
    while bytes
        .windows(boundary.len())
        .any(|window| window == boundary.as_bytes())
    {
        boundary.push('x');
    }
    let header = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"request\"\r\n\
         Content-Type: application/json\r\n\r\n\
         {request}\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"fileContent\"; filename=\"{filename}\"\r\n\
         Content-Type: {content_type}\r\n\r\n"
    );
    let trailer = format!("\r\n--{boundary}--\r\n");
    let mut body = Vec::with_capacity(header.len() + bytes.len() + trailer.len());
    body.extend_from_slice(header.as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(trailer.as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

pub(crate) fn wait_for_operation<E>(
    initial: &str,
    operations_url: &str,
    mut fetch: impl FnMut(&str) -> Result<String, E>,
    error: impl Fn(String) -> E,
) -> Result<Value, E> {
    let parse_reply = |raw: &str| {
        serde_json::from_str::<Value>(raw)
            .map_err(|e| error(format!("Invalid upload operation reply: {e}")))
    };
    let mut op = parse_reply(initial)?;
    let mut poll_url: Option<String> = None;
    const DELAYS_MS: &[u64] = &[100, 150, 200, 300, 500, 750];
    let deadline = Instant::now() + Duration::from_secs(60);

    for attempt in 0..=80 {
        if let Some(failure) = op.get("error").filter(|v| !v.is_null()) {
            return Err(error(format!("Upload operation failed: {failure}")));
        }
        if op.get("done").and_then(Value::as_bool) == Some(true) {
            return Ok(op);
        }
        if attempt == 80 || Instant::now() >= deadline {
            break;
        }
        if poll_url.is_none() {
            let raw_path = op
                .get("path")
                .or_else(|| op.get("operationId"))
                .and_then(Value::as_str)
                .ok_or_else(|| error("Upload reply is missing its operation ID".into()))?;
            let abs_prefix = format!("{operations_url}/");
            let rel_prefix = format!("{OPERATIONS_PATH}/");
            let op_id = raw_path
                .strip_prefix("operations/")
                .or_else(|| raw_path.strip_prefix(&rel_prefix))
                .or_else(|| raw_path.strip_prefix(&abs_prefix))
                .unwrap_or(raw_path);
            if !is_safe_operation_id(op_id) {
                return Err(error("Upload reply contains an invalid operation path".into()));
            }
            poll_url = Some(format!("{operations_url}/{op_id}"));
        }
        let delay_ms = *DELAYS_MS.get(attempt).unwrap_or(&1000);
        std::thread::sleep(Duration::from_millis(delay_ms));
        op = parse_reply(&fetch(poll_url.as_deref().unwrap())?)?;
    }

    Err(error("Upload operation did not finish within 60 seconds".into()))
}

fn is_safe_operation_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Builds a dedicated HTTP client for presigned S3 chunk PUT requests with
/// explicit resolve/connect/I/O/global timeouts and non-2xx status inspection.
fn build_storage_agent() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_resolve(Some(S3_RESOLVE_TIMEOUT))
            .timeout_connect(Some(crate::http::CONNECT_TIMEOUT))
            .timeout_per_write(Some(S3_IO_TIMEOUT))
            .timeout_recv_response(Some(S3_IO_TIMEOUT))
            .timeout_per_read(Some(S3_IO_TIMEOUT))
            .timeout_global(Some(S3_GLOBAL_TIMEOUT))
            .build(),
    )
}

/// Classifies whether an HTTP status from presigned storage is worth retrying.
fn is_retryable_storage_status(status: u16) -> bool {
    status == 408 || status == 429 || (500..600).contains(&status)
}

/// Formats an explicit non-2xx HTTP status error for a chunk upload.
fn format_storage_http_error(chunk: usize, status: u16, body_snippet: &str) -> String {
    let trimmed = body_snippet.trim();
    if trimmed.is_empty() {
        format!("Storage chunk {chunk} upload rejected with HTTP {status}")
    } else {
        let preview: String = trimmed.chars().take(160).collect();
        format!("Storage chunk {chunk} upload rejected with HTTP {status}: {preview}")
    }
}

/// Uploads a single chunk to a presigned storage URL, retrying transient errors
/// and returning explicit HTTP status or timeout diagnostics on failure.
fn put_storage_chunk(
    agent: &ureq::Agent,
    chunk: usize,
    url: &str,
    payload: &[u8],
) -> Result<String, String> {
    let mut last_error: Option<String> = None;
    for attempt in 0..S3_MAX_ATTEMPTS {
        match agent.put(url).send(payload) {
            Ok(mut response) => {
                let status = response.status().as_u16();
                if (200..300).contains(&status) {
                    if let Some(etag) = response
                        .headers()
                        .get("etag")
                        .and_then(|h| h.to_str().ok())
                        .filter(|s| !s.is_empty())
                    {
                        return Ok(etag.to_owned());
                    }
                    last_error = Some(format!(
                        "Storage chunk {chunk} returned HTTP {status} without an ETag header"
                    ));
                } else {
                    let body = response
                        .body_mut()
                        .with_config()
                        .limit(S3_ERROR_BODY_LIMIT)
                        .read_to_string()
                        .unwrap_or_default();
                    let msg = format_storage_http_error(chunk, status, &body);
                    if !is_retryable_storage_status(status) {
                        return Err(msg);
                    }
                    last_error = Some(msg);
                }
            }
            Err(err) => {
                last_error = Some(format!(
                    "Storage chunk {chunk} upload failed (network/timeout): {err}"
                ));
            }
        }
        if attempt + 1 < S3_MAX_ATTEMPTS {
            std::thread::sleep(Duration::from_secs(1u64 << attempt));
        }
    }
    Err(last_error.unwrap_or_else(|| format!("Uploading chunk {chunk} to storage failed")))
}

/// Executes a chunked multipart asset upload using default 7 MiB chunks.
#[allow(clippy::too_many_arguments)]
pub(crate) fn multipart_upload<E>(
    session: &crate::session::Session,
    apis: &str,
    method: &str,
    start_url: &str,
    asset: &Value,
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
        MULTIPART_CHUNK_SIZE,
        error,
        check_reply,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn multipart_upload_chunks<E>(
    session: &crate::session::Session,
    apis: &str,
    method: &str,
    start_url: &str,
    asset: &Value,
    content_type: &str,
    bytes: &[u8],
    chunk_size: usize,
    error: impl Fn(String) -> E,
    check_reply: impl Fn(u16, String) -> Result<String, E>,
) -> Result<String, E> {
    use md5::{Digest, Md5};

    let md5_hex: String = Md5::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    let chunk_plan: Vec<usize> = bytes.chunks(chunk_size.max(1)).map(<[u8]>::len).collect();
    let init_payload = serde_json::json!({
        "asset": asset,
        "file": {
            "contentType": content_type,
            "filesize": bytes.len(),
            "md5Checksum": md5_hex,
            "chunkPlan": chunk_plan,
        },
    });

    let api_call = |verb: &str, url: &str, body: &[u8]| -> Result<String, E> {
        let (status, text) = session
            .send_csrf_with_timeout(verb, url, "application/json", body, Some(API_CALL_TIMEOUT))
            .map_err(|e| error(e.0))?;
        check_reply(status, text)
    };

    let raw_init = api_call(method, start_url, init_payload.to_string().as_bytes())?;
    let init_reply: Value = serde_json::from_str(&raw_init)
        .map_err(|e| error(format!("Invalid multipart upload reply: {e}")))?;

    let op_id = init_reply
        .get("operationPath")
        .and_then(Value::as_str)
        .and_then(|p| p.strip_prefix("operations/"))
        .filter(|id| is_safe_operation_id(id))
        .ok_or_else(|| error("Multipart upload reply has no valid operationPath".into()))?;
    let op_base = format!("{apis}{OPERATIONS_PATH}/{op_id}");

    let upload_urls = init_reply
        .get("uploadUrls")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
        .ok_or_else(|| error("Multipart upload reply has no uploadUrls".into()))?;

    let parse_usize = |v: Option<&Value>| -> Option<usize> {
        v.and_then(|val| {
            val.as_u64()
                .map(|n| n as usize)
                .or_else(|| val.as_str()?.parse().ok())
        })
    };

    let storage_agent = build_storage_agent();
    for entry in upload_urls {
        let chunk_num = parse_usize(entry.get("chunkNum"))
            .ok_or_else(|| error("Multipart upload URL has no chunkNum".into()))?;
        let offset = parse_usize(entry.get("contentStart")).unwrap_or(0);
        let length = parse_usize(entry.get("contentLength"))
            .ok_or_else(|| error(format!("Multipart chunk {chunk_num} has no contentLength")))?;
        let slice = offset
            .checked_add(length)
            .and_then(|end| bytes.get(offset..end))
            .ok_or_else(|| error(format!("Multipart chunk {chunk_num} is outside the file")))?;
        let target_url = entry
            .get("url")
            .and_then(Value::as_str)
            .filter(|u| allowed_storage_url(u))
            .ok_or_else(|| error(format!("Multipart chunk {chunk_num} has no https upload URL")))?;
        let verb = entry.get("httpVerb").and_then(Value::as_str).unwrap_or("PUT");
        if verb != "PUT" {
            return Err(error(format!("Multipart chunk {chunk_num} wants HTTP {verb}")));
        }

        let etag = put_storage_chunk(&storage_agent, chunk_num, target_url, slice).map_err(&error)?;
        let ack = serde_json::json!({ "chunkNum": chunk_num, "etag": etag });
        api_call(
            "POST",
            &format!("{op_base}:multipartUploadChunkComplete"),
            ack.to_string().as_bytes(),
        )?;
    }

    api_call("POST", &format!("{op_base}:multipartUploadComplete"), b"{}")
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retryable_status_classification() {
        assert!(!is_retryable_storage_status(400));
        assert!(!is_retryable_storage_status(403));
        assert!(!is_retryable_storage_status(404));
        assert!(is_retryable_storage_status(408));
        assert!(is_retryable_storage_status(429));
        assert!(is_retryable_storage_status(500));
        assert!(is_retryable_storage_status(503));
    }

    #[test]
    fn storage_http_error_formatting() {
        assert_eq!(
            format_storage_http_error(2, 403, ""),
            "Storage chunk 2 upload rejected with HTTP 403"
        );
        assert_eq!(
            format_storage_http_error(1, 500, "  InternalError  "),
            "Storage chunk 1 upload rejected with HTTP 500: InternalError"
        );
    }
}
