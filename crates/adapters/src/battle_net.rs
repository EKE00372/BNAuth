//! Shared transport limits for user-requested Battle.net operations.

use bnauth_core::ErrorCode;
use std::io::Read;
use zeroize::Zeroizing;

pub(super) const MAX_BODY: usize = 1024 * 1024;
const MAX_HEADERS: usize = 16 * 1024;
pub(super) const MAX_JSON_DEPTH: usize = 16;

pub(super) fn agent() -> ureq::Agent {
    // Every operation uses fresh connections, follows no redirects, and sends
    // each POST once. In particular, attaching an authenticator is not retried.
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .proxy(None)
        .max_idle_connections(0)
        .max_response_header_size(MAX_HEADERS)
        .build()
        .into()
}

pub(super) fn connection_failure() -> String {
    ErrorCode::retry_connection().to_string()
}

pub(super) fn read_body(
    body: &mut ureq::Body,
    check_active: impl Fn() -> Result<(), String>,
) -> Result<Zeroizing<Vec<u8>>, String> {
    let (capacity, read_limit) = match body.content_length() {
        Some(length) if length > MAX_BODY as u64 => return Err(connection_failure()),
        Some(length) => (length as usize, length as usize),
        None => (1024, MAX_BODY + 1),
    };
    let mut bytes = Zeroizing::new(Vec::with_capacity(capacity));
    let mut reader = body.as_reader();
    loop {
        check_active()?;
        let remaining = (bytes.capacity().min(read_limit) - bytes.len()).min(8192);
        let read = reader
            .by_ref()
            .take(remaining as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| connection_failure())?;
        if read < remaining || bytes.len() == read_limit {
            break;
        }
        if bytes.len() < bytes.capacity() {
            continue;
        }
        // Streamed replies have no declared size. Wipe the old buffer when growing.
        let mut larger = Zeroizing::new(Vec::with_capacity((bytes.len() * 2 + 1).min(read_limit)));
        larger.extend_from_slice(&bytes);
        bytes = larger;
    }
    if bytes.len() > MAX_BODY {
        return Err(connection_failure());
    }
    Ok(bytes)
}

// Serde handles JSON syntax; count nesting in ignored fields as well.
pub(super) fn json_depth_is_bounded(bytes: &[u8]) -> bool {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for &byte in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > MAX_JSON_DEPTH {
                        return false;
                    }
                }
                b'}' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    true
}
