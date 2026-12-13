use super::*;
use serde_json::{Value, json};
use std::io::Cursor;

const SEED: &str = "00112233445566778899AABBCCDDEEFF01234567";
const CONNECTION_NOTICE: &str = "E11：連線異常，請重試";

#[test]
fn restore_request_uses_only_the_three_fields_with_a_dashed_serial() {
    let mut serial = "US123456789012".to_owned();
    bnauth_core::submit_serial_input(&mut serial, true).unwrap();
    let mut restore = "aB12cd34ef".to_owned();
    bnauth_core::submit_restore_input(&mut restore, true).unwrap();
    let bytes = request_body("owner@example.test", &serial, &restore).unwrap();
    let request: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        request,
        json!({
            "accountIdentifier": "owner@example.test",
            "serial": "US-1234-5678-9012",
            "restoreCode": "AB12CD34EF",
        })
    );
}

#[test]
fn restore_reply_returns_valid_seed_with_or_without_account_setup_flag() {
    let input = format!(
        "{{\"deviceSecret\":\"{SEED}\",\"requireHealup\":true,\"timeMs\":123,\"future\":\"escaped \\\" {{[\"}}"
    );
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    let mut body = ureq::Body::builder().data(input);
    let secret = read_reply(&mut body, deadline, &|| false).unwrap();
    assert_eq!(secret, Secret::from_hex(SEED).unwrap());

    let input = format!("{}{{\"deviceSecret\":\"{SEED}\"}}", " ".repeat(2048));
    let mut body = ureq::Body::builder().reader(Cursor::new(input));
    let secret = read_reply(&mut body, deadline, &|| false).unwrap();
    assert_eq!(secret, Secret::from_hex(SEED).unwrap());
}

#[test]
fn restore_reply_rejects_missing_or_invalid_seed_without_echoing_the_body() {
    let setup = parse_reply(br#"{"requireHealup":true,"deviceSecret":null,"url":"ignored"}"#);
    assert_eq!(setup.err().as_deref(), Some(ACCOUNT_SETUP));

    let missing = parse_reply(br#"{"requireHealup":false,"deviceSecret":""}"#);
    assert_eq!(missing.err().as_deref(), Some(CONNECTION_NOTICE));

    // Either secret alone is valid, so accepting the first or last duplicate would succeed.
    let other = "ab".repeat(20);
    let duplicate = format!(r#"{{"deviceSecret":"{SEED}","deviceSecret":"{other}"}}"#);
    let wrong_flag = format!(r#"{{"requireHealup":"true","deviceSecret":"{SEED}"}}"#);
    let truncated = format!(r#"{{"deviceSecret":"{SEED}"#);
    for input in [
        r#"{"deviceSecret":"1234"}"#,
        r#"{"deviceSecret":"GG112233445566778899AABBCCDDEEFF01234567"}"#,
        r#"{"deviceSecret":1234567890123456789012345678901234567890}"#,
        &duplicate,
        &wrong_flag,
        &truncated,
    ] {
        assert_eq!(
            parse_reply(input.as_bytes()).err().as_deref(),
            Some(CONNECTION_NOTICE)
        );
    }
}

#[test]
fn restore_reply_caps_size_and_depth_without_parsing_unneeded_fields() {
    let mut too_large = format!("{{\"deviceSecret\":\"{SEED}\"}}").into_bytes();
    too_large.resize(MAX_BODY + 1, b' ');
    let mut body = ureq::Body::builder().reader(Cursor::new(too_large));
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    assert_eq!(
        read_reply(&mut body, deadline, &|| false).err().as_deref(),
        Some(CONNECTION_NOTICE)
    );

    let input = format!(
        "{{\"deviceSecret\":\"{SEED}\",\"future\":{}0{}}}",
        "[".repeat(MAX_JSON_DEPTH),
        "]".repeat(MAX_JSON_DEPTH),
    );
    assert_eq!(
        parse_reply(input.as_bytes()).err().as_deref(),
        Some(CONNECTION_NOTICE)
    );
}
