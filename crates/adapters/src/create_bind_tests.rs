use super::*;
use crate::battle_net::MAX_JSON_DEPTH;
use std::io::{self, Cursor, Read};

const SEED: &str = "00112233445566778899AABBCCDDEEFF01234567";
const CONNECTION_NOTICE: &str = "E11：連線異常，請重試";
const UNAVAILABLE_CREDENTIALS: &str = "E11：連線異常";

#[test]
fn login_redirect_extracts_one_token_from_localhost_or_battle_net_404_page() {
    for url in [
        "http://localhost/?ST=US-test-token",
        "https://localhost?ST=US-test-token#ignored",
        "https://account.battle.net/localhost?ST=US-test-token",
        "https://eu.account.battle.net/localhost/?other=value&ST=US-test-token",
        " https://us.account.battle.net/localhost?%53T=US%2Dtest-token ",
    ] {
        let token = parse_login_url(url).unwrap();
        assert_eq!(token.0.as_str(), "US-test-token");
    }
}

#[test]
fn login_redirect_rejects_incomplete_or_ambiguous_urls_without_echoing_input() {
    for url in [
        "",
        "US-test-token",
        "ST=US-test-token",
        "/localhost?ST=US-test-token",
        "https://account.battle.net/login/en/?ref=localhost",
        "https://account.battle.net/localhost?ST=",
        "https://account.battle.net/localhost?ST=one&ST=two",
        "https://account.battle.net/localhost?ST=one&%53T=two",
        "https://account.battle.net/localhost?ST=US-%",
        "https://account.battle.net/localhost?ST=US-%GG",
        "https://account.battle.net/localhost?ST=US-%0D%0A",
        "https://account.battle.net/localhost?ST=US+token",
        "https://account.battle.net/localhost?ST=US token",
        "https://example.test/localhost?ST=US-test-token",
        "https://account.battle.net.example.test/localhost?ST=US-test-token",
        "https://account.battle.net@example.test/localhost?ST=US-test-token",
        "http://account.battle.net/localhost?ST=US-test-token",
        "file://localhost/?ST=US-test-token",
    ] {
        assert_eq!(parse_login_url(url).err().as_deref(), Some(INVALID_URL));
    }
}

#[test]
fn sso_form_encodes_only_the_extracted_token() {
    let token =
        parse_login_url("https://account.battle.net/localhost?ST=US-%2B%26%3D%25&ignored=private")
            .unwrap();
    assert_eq!(
        sso_body(&token).as_str(),
        format!(
            "client_id={CLIENT_ID}&grant_type=client_sso&scope=auth.authenticator&token=US-%2B%26%3D%25"
        )
    );
}

#[test]
fn bearer_reply_requires_a_usable_nonempty_token() {
    assert_eq!(
        parse_bearer(br#"{"access_token":"opaque.valid-token","token_type":"bearer"}"#).unwrap(),
        "opaque.valid-token"
    );
    for input in [
        br#"{}"#.as_slice(),
        br#"{"access_token":""}"#,
        br#"{"access_token":123}"#,
        br#"{"access_token":"private token"}"#,
        br#"{"access_token":"one","access_token":"two"}"#,
        br#"{"access_token":"unterminated"#,
    ] {
        assert_eq!(
            parse_bearer(input).err().as_deref(),
            Some(CONNECTION_NOTICE)
        );
    }
}

#[test]
fn created_reply_preserves_credentials_even_with_an_account_setup_flag() {
    for flag in [false, true] {
        let input = format!(
            "{{\"serial\":\"us-1234-5678-9012\",\"restoreCode\":\"ab12cd34ef\",\"deviceSecret\":\"{SEED}\",\"timeMs\":123,\"requireHealup\":{flag}}}"
        );
        let created = parse_created(input.as_bytes()).unwrap();
        assert_eq!(created.secret, Secret::from_hex(SEED).unwrap());
        assert_eq!(created.material.serial(), "US123456789012");
        assert_eq!(created.material.restore_code(), "AB12CD34EF");
    }
}

#[test]
fn created_reply_rejects_missing_or_invalid_material_without_echoing_response() {
    for input in [
        r#"{"url":"https://account.battle.net/creation/","requireHealup":true}"#,
        r#"{"requireHealup":true,"serial":null,"restoreCode":null,"deviceSecret":null}"#,
        r#"{"requireHealup":true,"serial":"","restoreCode":"","deviceSecret":""}"#,
    ] {
        let mut body = ureq::Body::builder().data(input);
        assert_eq!(
            read_created_response(200, &mut body).err(),
            Some(CreateBindFailure::AccountSetupRequired(
                ErrorCode::ConnectionFailed
                    .with_detail(ACCOUNT_SETUP)
                    .to_string()
            ))
        );
    }
    for input in [
        "{}".to_owned(),
        "{\"serial\":\"US-1234-5678-9012\",\"restoreCode\":\"AB12CD34EF\",\"deviceSecret\":\"1234\"}".to_owned(),
        format!("{{\"serial\":\"invalid\",\"restoreCode\":\"AB12CD34EF\",\"deviceSecret\":\"{SEED}\"}}"),
        format!("{{\"serial\":\"US-1234-5678-9012\",\"restoreCode\":\"AB12CD34E!\",\"deviceSecret\":\"{SEED}\"}}"),
        format!("{{\"serial\":\"US-1234-5678-9012\",\"deviceSecret\":\"{SEED}\"}}"),
        format!("{{\"restoreCode\":\"AB12CD34EF\",\"deviceSecret\":\"{SEED}\"}}"),
        r#"{"requireHealup":true,"serial":"US-1234-5678-9012"}"#.to_owned(),
        r#"{"requireHealup":true,"restoreCode":"AB12CD34EF"}"#.to_owned(),
        r#"{"requireHealup":true,"deviceSecret":"invalid"}"#.to_owned(),
        r#"{"requireHealup":true,"serial":" "}"#.to_owned(),
        r#"{"requireHealup":true,"serial":123}"#.to_owned(),
        format!("{{\"requireHealup\":true,\"deviceSecret\":\"{SEED}\"}}"),
    ] {
        assert_eq!(
            parse_created(input.as_bytes()).err(),
            Some(CreateBindFailure::Uncertain(UNAVAILABLE_CREDENTIALS.to_owned()))
        );
    }
}

#[test]
fn create_bind_replies_share_response_size_and_depth_limits() {
    let too_large = vec![b' '; MAX_BODY + 1];
    let mut body = ureq::Body::builder().reader(Cursor::new(too_large));
    assert_eq!(
        battle_net::read_body(&mut body, || Ok(())).err().as_deref(),
        Some(CONNECTION_NOTICE)
    );
    let deep = format!(
        "{{\"access_token\":\"private-token\",\"future\":{}0{}}}",
        "[".repeat(MAX_JSON_DEPTH),
        "]".repeat(MAX_JSON_DEPTH)
    );
    assert_eq!(
        parse_bearer(deep.as_bytes()).err().as_deref(),
        Some(CONNECTION_NOTICE)
    );
    let deep = format!(
        "{{\"serial\":\"US-1234-5678-9012\",\"restoreCode\":\"AB12CD34EF\",\
         \"deviceSecret\":\"{SEED}\",\"future\":{}0{}}}",
        "[".repeat(MAX_JSON_DEPTH),
        "]".repeat(MAX_JSON_DEPTH)
    );
    assert_eq!(
        parse_created(deep.as_bytes()).err(),
        Some(CreateBindFailure::Uncertain(
            UNAVAILABLE_CREDENTIALS.to_owned()
        ))
    );
}

#[test]
fn create_bind_statuses_use_shared_http_errors_and_expired_jobs_do_not_connect() {
    assert!(check_status(200).is_ok());
    assert!(check_status(201).is_ok());
    assert_eq!(check_status(204).unwrap_err(), CONNECTION_NOTICE);
    for status in [307, 401, 403, 404, 500, 503] {
        assert_eq!(
            check_status(status).unwrap_err(),
            format!("E12：HTTP 錯誤，服務回傳 HTTP {status}。")
        );
    }
    assert_eq!(
        check_status(429).unwrap_err(),
        "E14：請求次數過多，請稍後重試"
    );
    let token = parse_login_url("https://account.battle.net/localhost?ST=US-fake-token").unwrap();
    assert_eq!(
        create_and_bind(&token, Instant::now()).err(),
        Some(CreateBindFailure::NotSent(CONNECTION_NOTICE.to_owned()))
    );
}

#[test]
fn v1_http_failures_preserve_their_codes_without_claiming_binding_did_not_happen() {
    for status in [
        204, 202, 307, 400, 401, 403, 404, 405, 408, 409, 410, 413, 415, 422, 429, 499, 500, 502,
        503, 504,
    ] {
        let error = check_bind_status(status).unwrap_err();
        assert!(matches!(error, CreateBindFailure::Uncertain(_)));
        if (200..=299).contains(&status) {
            assert_eq!(error.message(), UNAVAILABLE_CREDENTIALS);
        } else {
            assert_eq!(error.message(), ErrorCode::http(status).to_string());
        }
        if ErrorCode::ConnectionFailed.matches_message(error.message()) {
            assert!(!error.message().contains("請重試"));
        }
    }
    for status in [200, 201] {
        assert!(check_bind_status(status).is_ok());
    }
}

#[test]
fn v1_partial_or_unusable_success_reply_reports_uncertain_without_retry_notice() {
    struct ConnectionReset;
    impl Read for ConnectionReset {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::ConnectionReset.into())
        }
    }
    let partial = Cursor::new(br#"{"serial":"US-1234-5678-9012","deviceSecret":"00"#.to_vec())
        .chain(ConnectionReset);
    let mut body = ureq::Body::builder().reader(partial);
    assert_eq!(
        read_created_response(200, &mut body).err(),
        Some(CreateBindFailure::Uncertain(
            UNAVAILABLE_CREDENTIALS.to_owned()
        ))
    );
    for reply in ["", "{}", "{\"deviceSecret\":\"not-a-key\"}"] {
        let mut body = ureq::Body::builder().data(reply);
        assert_eq!(
            read_created_response(200, &mut body).err(),
            Some(CreateBindFailure::Uncertain(
                UNAVAILABLE_CREDENTIALS.to_owned()
            ))
        );
    }
}

#[test]
fn v1_full_success_still_returns_all_credentials() {
    let reply = format!(
        "{{\"serial\":\"US-1234-5678-9012\",\"restoreCode\":\"AB12CD34EF\",\"deviceSecret\":\"{SEED}\"}}"
    );
    let mut body = ureq::Body::builder().data(reply);
    let created = read_created_response(200, &mut body).unwrap();
    assert_eq!(created.secret, Secret::from_hex(SEED).unwrap());
    assert_eq!(created.material.serial(), "US123456789012");
    assert_eq!(created.material.restore_code(), "AB12CD34EF");
}
