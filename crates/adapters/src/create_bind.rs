//! Exchange a pasted login redirect, then create and bind one authenticator.

use crate::battle_net::{self, MAX_BODY, connection_failure, json_depth_is_bounded};
use bnauth_core::{ErrorCode, RecoveryMaterial, Secret};
use serde::Deserialize;
use std::fmt;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const SSO_URL: &str = "https://oauth.battle.net/oauth/sso";
const ATTACH_URL: &str =
    "https://authenticator-rest-api.bnet-identity.blizzard.net/v1/authenticator";
const CLIENT_ID: &str = "baedda12fe054e4abdfc3ad7bdea970a";
const INVALID_URL: &str = "請貼上包含 ST 的完整登入後網址。";
const ACCOUNT_SETUP: &str = "Battle.net 要求完成帳號設定。請先綁定手機號碼並完成簡訊驗證。";

/// A login token kept only until the two requests finish. Never log it.
pub struct SessionToken(Zeroizing<String>);

/// The server creates and binds in the same POST. Keep these credentials until
/// local saving succeeds; retrying a local save must not repeat that POST.
pub struct CreatedAuthenticator {
    pub material: RecoveryMaterial,
    pub secret: Secret,
}

/// Distinguish a request not sent, an explicit account-setup response, and an
/// unconfirmed V1 result. Once V1 sending starts, a transport error cannot prove
/// that the server did not already bind an authenticator.
#[derive(Debug, PartialEq, Eq)]
pub enum CreateBindFailure {
    NotSent(String),
    Uncertain(String),
    AccountSetupRequired(String),
}

impl CreateBindFailure {
    pub fn message(&self) -> &str {
        match self {
            Self::NotSent(message)
            | Self::Uncertain(message)
            | Self::AccountSetupRequired(message) => message,
        }
    }
}

impl fmt::Display for CreateBindFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

/// Extract ST locally. The pasted URL itself is never requested.
pub fn parse_login_url(input: &str) -> Result<SessionToken, String> {
    let input = input.trim();
    if input.is_empty() || !input.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(INVALID_URL.to_owned());
    }
    let (scheme, rest) = input.split_once("://").ok_or(INVALID_URL)?;
    if !matches!(scheme, "http" | "https") {
        return Err(INVALID_URL.to_owned());
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let path_and_query = &rest[authority_end..];
    let path_and_query = path_and_query
        .split_once('#')
        .map_or(path_and_query, |(part, _)| part);
    let (path, query) = path_and_query.split_once('?').ok_or(INVALID_URL)?;
    let local = authority.eq_ignore_ascii_case("localhost");
    let battle_net = authority.eq_ignore_ascii_case("account.battle.net")
        || ["us", "eu", "kr", "tw", "cn"]
            .iter()
            .any(|region| authority.eq_ignore_ascii_case(&format!("{region}.account.battle.net")));
    if !local
        && !(scheme == "https"
            && battle_net
            && (path == "/localhost" || path.starts_with("/localhost/")))
    {
        return Err(INVALID_URL.to_owned());
    }
    let mut token = None;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode_component(key)?;
        if key.as_str() != "ST" {
            continue;
        }
        if token.is_some() {
            return Err(INVALID_URL.to_owned());
        }
        let value = decode_component(value)?;
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(INVALID_URL.to_owned());
        }
        token = Some(SessionToken(value));
    }
    token.ok_or_else(|| INVALID_URL.to_owned())
}

/// Called once on a worker after the user presses 建立並綁定. The UI must keep
/// this operation alive until its reply is received, even if closing is asked.
pub fn create_and_bind(
    token: &SessionToken,
    deadline: Instant,
) -> Result<CreatedAuthenticator, CreateBindFailure> {
    let agent = battle_net::agent();
    let authorization = authorize(&agent, token, deadline).map_err(CreateBindFailure::NotSent)?;
    let timeout = remaining(deadline).map_err(CreateBindFailure::NotSent)?;
    let mut response = agent
        .post(ATTACH_URL)
        .header("Accept", "application/json")
        .header("Authorization", authorization.as_str())
        .header("Cache-Control", "no-store")
        .config()
        .timeout_global(Some(timeout))
        .timeout_resolve(Some(timeout))
        .timeout_connect(Some(timeout))
        .build()
        .send_empty()
        .map_err(|_| uncertain_connection())?;
    drop(authorization);
    read_created_response(response.status().as_u16(), response.body_mut())
}

fn authorize(
    agent: &ureq::Agent,
    token: &SessionToken,
    deadline: Instant,
) -> Result<Zeroizing<String>, String> {
    let form = sso_body(token);
    let timeout = remaining(deadline)?;
    let mut response = agent
        .post(SSO_URL)
        .header("Accept", "application/json")
        .header(
            "Content-Type",
            "application/x-www-form-urlencoded; charset=utf-8",
        )
        .header("Cache-Control", "no-store")
        .config()
        .timeout_global(Some(timeout))
        .timeout_resolve(Some(timeout))
        .timeout_connect(Some(timeout))
        .build()
        .send(form.as_bytes())
        .map_err(|_| connection_failure())?;
    drop(form);
    check_status(response.status().as_u16())?;
    let bytes = battle_net::read_body(response.body_mut(), || remaining(deadline).map(|_| ()))?;
    let bearer = parse_bearer(&bytes)?;
    let mut authorization = Zeroizing::new(String::with_capacity(7 + bearer.len()));
    authorization.push_str("Bearer ");
    authorization.push_str(bearer);
    Ok(authorization)
}

fn read_created_response(
    status: u16,
    body: &mut ureq::Body,
) -> Result<CreatedAuthenticator, CreateBindFailure> {
    check_bind_status(status)?;
    // Do not discard a completed successful reply merely because the deadline
    // just elapsed: the account may already be bound to these credentials.
    let bytes = battle_net::read_body(body, || Ok(())).map_err(|_| uncertain_connection())?;
    parse_created(&bytes)
}

fn uncertain_connection() -> CreateBindFailure {
    CreateBindFailure::Uncertain(unavailable_credentials())
}

fn unavailable_credentials() -> String {
    ErrorCode::ConnectionFailed.notice().to_string()
}

fn check_bind_status(status: u16) -> Result<(), CreateBindFailure> {
    match status {
        200 | 201 => Ok(()),
        200..=299 => Err(uncertain_connection()),
        _ => Err(CreateBindFailure::Uncertain(
            ErrorCode::http(status).to_string(),
        )),
    }
}

fn remaining(deadline: Instant) -> Result<Duration, String> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(connection_failure)
}

fn check_status(status: u16) -> Result<(), String> {
    if matches!(status, 200 | 201) {
        Ok(())
    } else {
        Err(ErrorCode::http(status).to_string())
    }
}

fn decode_component(text: &str) -> Result<Zeroizing<String>, String> {
    let mut decoded = Zeroizing::new(String::with_capacity(text.len()));
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        let byte = match byte {
            b'%' => {
                let high = bytes.next().and_then(hex_digit).ok_or(INVALID_URL)?;
                let low = bytes.next().and_then(hex_digit).ok_or(INVALID_URL)?;
                (high << 4) | low
            }
            b'+' => b' ',
            byte => byte,
        };
        if !byte.is_ascii_graphic() {
            return Err(INVALID_URL.to_owned());
        }
        decoded.push(char::from(byte));
    }
    Ok(decoded)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn sso_body(token: &SessionToken) -> Zeroizing<String> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut body = Zeroizing::new(format!(
        "client_id={CLIENT_ID}&grant_type=client_sso&scope=auth.authenticator&token="
    ));
    for byte in token.0.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            body.push(char::from(byte));
        } else {
            body.push('%');
            body.push(char::from(HEX[(byte >> 4) as usize]));
            body.push(char::from(HEX[(byte & 15) as usize]));
        }
    }
    body
}

#[derive(Deserialize)]
struct BearerReply<'a> {
    #[serde(borrow)]
    access_token: Option<&'a str>,
}

fn parse_bearer(bytes: &[u8]) -> Result<&str, String> {
    check_json(bytes)?;
    let reply: BearerReply<'_> = serde_json::from_slice(bytes).map_err(|_| connection_failure())?;
    reply
        .access_token
        .filter(|token| !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_graphic()))
        .ok_or_else(connection_failure)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachReply<'a> {
    #[serde(borrow)]
    serial: Option<&'a str>,
    #[serde(borrow)]
    restore_code: Option<&'a str>,
    #[serde(borrow)]
    device_secret: Option<&'a str>,
    #[serde(default)]
    require_healup: bool,
}

fn parse_created(bytes: &[u8]) -> Result<CreatedAuthenticator, CreateBindFailure> {
    check_json(bytes).map_err(|_| uncertain_connection())?;
    let reply: AttachReply<'_> =
        serde_json::from_slice(bytes).map_err(|_| uncertain_connection())?;
    if reply.require_healup
        && [reply.serial, reply.restore_code, reply.device_secret]
            .into_iter()
            .all(|value| value.is_none_or(str::is_empty))
    {
        return Err(CreateBindFailure::AccountSetupRequired(
            ErrorCode::ConnectionFailed
                .with_detail(ACCOUNT_SETUP)
                .to_string(),
        ));
    }
    let encoded = reply
        .device_secret
        .filter(|value| !value.is_empty())
        .ok_or_else(uncertain_connection)?;
    let secret = Secret::from_hex(encoded).map_err(|_| uncertain_connection())?;
    let serial = reply.serial.ok_or_else(uncertain_connection)?;
    let mut restore = Zeroizing::new(
        reply
            .restore_code
            .ok_or_else(uncertain_connection)?
            .to_owned(),
    );
    bnauth_core::submit_restore_input(&mut restore, true).map_err(|_| uncertain_connection())?;
    let material = RecoveryMaterial::new(serial, &restore).map_err(|_| uncertain_connection())?;
    Ok(CreatedAuthenticator { material, secret })
}

fn check_json(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_BODY || !json_depth_is_bounded(bytes) {
        Err(connection_failure())
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "create_bind_tests.rs"]
mod tests;
