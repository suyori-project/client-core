use super::*;
use std::fs;

use suyori_contracts::buffa::MessageField;
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use tempfile::tempdir;

fn credentials() -> SessionTracker {
    SessionTracker::new(
        "fixture-access",
        Some("fixture-refresh".into()),
        OffsetDateTime::now_utc() + Duration::hours(1),
    )
}

fn client(endpoint: &str) -> SuyoriClient<HttpClient> {
    SuyoriClient::connect_https(endpoint).expect("system trust roots")
}

#[test]
fn invalid_endpoints_empty_roots_and_plaintext_sessions_fail_closed() {
    for bad in [
        "http://example.test",
        "https://user:private@example.test",
        "https://example.test/?private",
        "https://example.test/#private",
    ] {
        let err = SuyoriClient::connect_https(bad)
            .err()
            .expect("rejected endpoint");
        assert!(!err.to_string().contains("private"));
    }
    assert!(SuyoriClient::connect_https_with_ca("https://example.test", b"").is_err());
    assert!(
        SuyoriClient::connect_https_with_ca("https://example.test", b"not a certificate").is_err()
    );
    assert!(SuyoriClient::connect_plaintext("https://example.test").is_err());
    let plain = SuyoriClient::connect_plaintext("http://127.0.0.1").expect("test endpoint");
    assert!(NativeSession::new(plain, MemoryStore::default()).is_err());
}

#[test]
fn authenticated_headers_are_sensitive_and_cannot_seed_an_anonymous_client() {
    let api = client("https://example.test")
        .with_bearer_token(credentials().access_token())
        .expect("valid header");
    let headers = api.config().default_headers();
    assert!(headers[http::header::AUTHORIZATION].is_sensitive());
    assert!(!format!("{headers:?}").contains(credentials().access_token()));
    assert!(NativeSession::new(api, MemoryStore::default()).is_err());
}

#[test]
fn encrypted_store_requires_the_correct_key_and_rejects_tampering() {
    let dir = tempdir().expect("private directory");
    let path = dir.path().join("session");
    let mut store = EncryptedFileStore::new(&path, Zeroizing::new([3; 32]));
    let record = b"fixture record";
    assert!(store.load().expect("new store").is_none());
    store.save(record).expect("write");
    let first = fs::read(&path).expect("ciphertext");
    assert!(!first.windows(record.len()).any(|bytes| bytes == record));
    store.save(record).expect("second write");
    let mut second = fs::read(&path).expect("ciphertext");
    assert!(first != second);
    assert!(
        store
            .load()
            .expect("read")
            .is_some_and(|plain| plain.as_slice() == record)
    );

    let wrong = EncryptedFileStore::new(&path, Zeroizing::new([4; 32]));
    assert!(matches!(wrong.load(), Err(ClientCoreError::Storage)));
    second[0] ^= 1;
    fs::write(&path, second).expect("alter record");
    assert!(matches!(store.load(), Err(ClientCoreError::Storage)));
    fs::write(&path, [0; 3]).expect("truncate record");
    assert!(matches!(store.load(), Err(ClientCoreError::Storage)));
    store.clear().expect("remove");
    store.clear().expect("idempotent clear");
    assert!(!path.exists());
}

#[test]
fn stored_credentials_are_scoped_to_the_endpoint_and_replaced_on_rotation() {
    let api = client("https://example.test");
    let mut session = NativeSession::new(api.clone(), MemoryStore::default()).expect("new session");
    session.persist(credentials()).expect("persist");
    let mut restored = NativeSession::new(api, session.store).expect("restore");
    assert!(restored.current().is_ok());
    let new_expiry = OffsetDateTime::now_utc() + Duration::hours(2);
    restored
        .replace(Some(SessionTokens {
            access_token: "rotated-fixture".into(),
            refresh_token: "rotated-refresh-fixture".into(),
            expires_at: MessageField::some(Timestamp {
                seconds: new_expiry.unix_timestamp(),
                ..Default::default()
            }),
            ..Default::default()
        }))
        .expect("rotate");
    assert!(
        restored
            .current()
            .is_ok_and(|tokens| tokens.access_token() != credentials().access_token())
    );
    let other = client("https://other.example.test");
    assert!(matches!(
        NativeSession::new(other, restored.store),
        Err(ClientCoreError::Storage)
    ));
}

#[test]
fn malformed_or_expired_rotation_erases_revoked_credentials() {
    let mut session = NativeSession::new(client("https://example.test"), MemoryStore::default())
        .expect("new session");
    session.persist(credentials()).expect("persist");
    let expired = SessionTokens {
        access_token: "stale-fixture".into(),
        refresh_token: "stale-refresh-fixture".into(),
        expires_at: MessageField::some(Timestamp::default()),
        ..Default::default()
    };
    assert!(matches!(
        session.replace(Some(expired)),
        Err(ClientCoreError::Login)
    ));
    assert!(session.expires_at().is_none());
    assert!(session.store.load().expect("store").is_none());
}

#[tokio::test]
async fn mismatched_callback_is_rejected_before_network_and_consumed_once() {
    let mut session = NativeSession::new(client("https://example.test"), MemoryStore::default())
        .expect("new session");
    session.pending = Some(Login {
        plugin_id: "fixture".into(),
        redirect_uri: "app://callback".into(),
        state: "original".into(),
        pkce: PkcePair::generate().expect("generate"),
        expires_at: OffsetDateTime::now_utc() + Duration::minutes(1),
    });
    for state in ["other", "original"] {
        assert!(matches!(
            session.finish_login("code", state).await,
            Err(ClientCoreError::Login)
        ));
    }
    assert!(matches!(
        session.authenticated().await,
        Err(ClientCoreError::SignInRequired)
    ));
}

#[test]
fn rpc_errors_never_echo_upstream_debug_data() {
    let rendered = rpc_error(ConnectError::unauthenticated("sensitive fixture detail"));
    assert!(!format!("{rendered} {rendered:?}").contains("sensitive"));
}
