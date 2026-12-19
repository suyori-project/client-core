//! Socket test for an isolated Suyori stack. Takes only endpoint URLs, a CA
//! bundle path and optionally two client capability files. No bearer or OAuth
//! data is read from arguments, environment variables or printed diagnostics.
#![forbid(unsafe_code)]

mod playback;
mod progress;

use std::env;
use std::fs;
use std::time::Duration;

use http::{Request, StatusCode, Uri, header};
use http_body_util::Full;
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use suyori_client_core::client::SuyoriClient;
use suyori_client_core::native::{EncryptedFileStore, NativeSession, Zeroizing};
use suyori_contracts::connectrpc::{ErrorCode, client::HttpClient};
use suyori_contracts::suyori::api::v1::{GetCurrentUserRequest, ListAuthProvidersRequest};
use time::OffsetDateTime;

type Api = SuyoriClient<HttpClient>;
type Session = NativeSession<EncryptedFileStore>;
type Gate<T> = Result<T, &'static str>;

const CALLBACK: &str = "http://127.0.0.1:49051/callback";

#[tokio::main]
async fn main() -> Gate<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [endpoint, ca_path, fixture, capabilities @ ..] = &args[..] else {
        return Err("usage: native_gate HTTPS_API CA_PEM OIDC_FIXTURE [DESKTOP_JSON ANDROID_JSON]");
    };
    let clients = playback::capabilities(capabilities)?;
    let ca = fs::read(ca_path).map_err(|_| "cannot read fixture CA")?;
    let untrusted = Api::connect_https(endpoint)
        .map_err(|_| "cannot load operating system roots")?
        .with_default_timeout(Duration::from_secs(5));
    if untrusted
        .auth()
        .list_auth_providers(ListAuthProvidersRequest::default())
        .await
        .is_ok()
    {
        return Err("private fixture certificate accepted by system trust roots");
    }
    let api = Api::connect_https_with_ca(endpoint, &ca)
        .map_err(|_| "invalid TLS fixture")?
        .with_default_timeout(Duration::from_secs(45));
    let dir = tempfile::tempdir().map_err(|_| "cannot create private store")?;
    let file = dir.path().join("session");
    let mut key = Zeroizing::new([0_u8; 32]);
    getrandom::fill(&mut *key).map_err(|_| "no system entropy")?;
    let load = || {
        Session::new(api.clone(), EncryptedFileStore::new(&file, key.clone()))
            .map_err(|_| "cannot open protected session")
    };
    let mut session = load()?;
    sign_in(&mut session, fixture).await?;
    let before = session
        .authenticated()
        .await
        .map_err(|_| "login did not authenticate")?;
    let owner = user_id(&before).await?;
    drop(session);
    let mut session = load()?;
    let restored = session
        .authenticated()
        .await
        .map_err(|_| "restore failed")?;
    if user_id(&restored).await? != owner {
        return Err("restored account mismatch");
    }
    println!("TLS, OIDC S256, bearer authentication and protected restore passed");

    let result = exercise(&mut session, &before, &ca, &owner, clients).await;
    let logout = session.logout().await;
    let rotated = result?;
    logout.map_err(|_| "logout failed")?;
    if file.exists() || load()?.expires_at().is_some() {
        return Err("logout retained credentials");
    }
    assert_rejected(&rotated).await?;
    println!("Native session revoked and local credentials removed");
    Ok(())
}

async fn exercise(
    session: &mut Session,
    before: &Api,
    ca: &[u8],
    owner: &str,
    clients: playback::Capabilities,
) -> Gate<Api> {
    let media = playback::lookup(before).await?;
    progress::check(before, &media, ca).await?;
    for caps in clients {
        playback::direct(before, &media, caps).await?;
    }

    let expires_at = session.expires_at().ok_or("missing bearer expiry")?;
    let delay = (expires_at - OffsetDateTime::now_utc()).max(time::Duration::ZERO);
    if delay > time::Duration::seconds(165) {
        return Err("configure the fixture for a bearer lifetime of at most 165 seconds");
    }
    println!("Waiting for server-side bearer expiry");
    tokio::time::sleep(delay.unsigned_abs() + Duration::from_secs(1)).await;
    assert_rejected(before).await?;
    let rotated = session
        .authenticated()
        .await
        .map_err(|_| "expired bearer refresh failed")?;
    if user_id(&rotated).await? != owner || session.expires_at() <= Some(expires_at) {
        return Err("session rotation failed");
    }
    println!("Expired bearer rejected and refreshed for the original account");
    Ok(rotated)
}

async fn assert_rejected(api: &Api) -> Gate<()> {
    match api
        .auth()
        .get_current_user(GetCurrentUserRequest::default())
        .await
    {
        Err(error) if error.code == ErrorCode::Unauthenticated => Ok(()),
        _ => Err("expected rejection of an expired or revoked bearer"),
    }
}

async fn user_id(api: &Api) -> Gate<String> {
    let user = api
        .auth()
        .get_current_user(GetCurrentUserRequest::default())
        .await
        .map_err(|_| "get current user failed")?
        .into_view()
        .to_owned_message()
        .user
        .into_option()
        .ok_or("missing current user")?;
    if user.user_id.is_empty() {
        return Err("empty user id");
    }
    Ok(user.user_id)
}

// Act as the browser for the isolated OIDC fixture. The test submits only
// BeginLogin parameters to the configured fixture, never the PKCE verifier.
async fn sign_in(session: &mut Session, fixture: &str) -> Gate<()> {
    let url = session
        .begin_login("identity_oidc", CALLBACK)
        .await
        .map_err(|_| "begin login failed")?;
    let uri: Uri = url.parse().map_err(|_| "invalid authorization URL")?;
    let params = uri.query().ok_or("missing authorization parameters")?;
    let parameter = |name| {
        form_urlencoded::parse(params.as_bytes())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    };
    if uri.path() != "/oidc/authorize"
        || parameter("code_challenge_method").as_deref() != Some("S256")
        || parameter("code_challenge").is_none_or(|s| s.len() != 43)
        || parameter("redirect_uri").as_deref() != Some(CALLBACK)
    {
        return Err("unexpected authorization request");
    }
    let body: Full<suyori_contracts::buffa::bytes::Bytes> =
        Full::from(format!("{params}&user=alice"));
    let req = Request::post(format!("{fixture}/oidc/authorize"))
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .map_err(|_| "invalid fixture URL")?;
    let browser = Client::builder(TokioExecutor::new()).build_http();
    let response = tokio::time::timeout(Duration::from_secs(10), browser.request(req))
        .await
        .map_err(|_| "OIDC fixture timeout")?
        .map_err(|_| "OIDC fixture unreachable")?;
    if response.status() != StatusCode::FOUND {
        return Err("fixture authorization rejected");
    }
    let redirect = response
        .headers()
        .get(header::LOCATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix(CALLBACK))
        .and_then(|s| s.strip_prefix('?'))
        .ok_or("unexpected callback origin")?;
    let mut code = None;
    let mut state = None;
    for (key, value) in form_urlencoded::parse(redirect.as_bytes()) {
        match key.as_ref() {
            "code" if code.is_none() => code = Some(value),
            "state" if state.is_none() => state = Some(value),
            _ => return Err("unexpected callback parameter"),
        }
    }
    session
        .finish_login(&code.ok_or("missing code")?, &state.ok_or("missing state")?)
        .await
        .map_err(|_| "finish login failed")
}
