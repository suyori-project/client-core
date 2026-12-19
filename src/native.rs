//! Native OIDC sign-in, bearer rotation and protected session storage.
//!
//! A session has a single owner. Hold it behind a lock in concurrent apps so
//! only one caller can rotate a refresh token. Keep the anonymous client free
//! of cookies and obtain a fresh authenticated client before each operation.

mod store;
#[cfg(test)]
mod tests;

pub use store::{EncryptedFileStore, MemoryStore, SessionStore};
pub use zeroize::Zeroizing;

use http::Uri;
use serde::{Deserialize, Serialize};
use suyori_contracts::connectrpc::{ConnectError, ErrorCode, client::HttpClient};
use suyori_contracts::suyori::api::v1::{
    BeginLoginRequest, FinishLoginRequest, LogoutRequest, RefreshSessionRequest, SessionTokens,
};
use time::{Duration, OffsetDateTime};

use crate::ClientCoreError;
use crate::client::SuyoriClient;
use crate::session::{PkcePair, SessionTracker};

struct Login {
    plugin_id: String,
    redirect_uri: String,
    state: String,
    pkce: PkcePair,
    expires_at: OffsetDateTime,
}

#[derive(Serialize, Deserialize)]
struct Stored<'a> {
    endpoint: &'a str,
    access: &'a str,
    refresh: &'a str,
    #[serde(with = "time::serde::rfc3339")]
    expires_at: OffsetDateTime,
}

/// One native OIDC login and session, bound to a specific HTTPS API endpoint.
pub struct NativeSession<S> {
    client: SuyoriClient<HttpClient>,
    store: S,
    pending: Option<Login>,
    tokens: Option<SessionTracker>,
}

impl<S: SessionStore> NativeSession<S> {
    /// Load a protected session. Reject credentials saved for another server.
    pub fn new(client: SuyoriClient<HttpClient>, store: S) -> Result<Self, ClientCoreError> {
        let config = client.config();
        if config.base_uri().scheme_str() != Some("https")
            || config
                .default_headers()
                .contains_key(http::header::AUTHORIZATION)
            || config.default_headers().contains_key(http::header::COOKIE)
        {
            return Err(ClientCoreError::InvalidUri(
                "expected anonymous HTTPS client".into(),
            ));
        }
        let tokens = if let Some(record) = store.load()? {
            let stored: Stored<'_> =
                serde_json::from_slice(&record).map_err(|_| ClientCoreError::Storage)?;
            if stored.endpoint != config.base_uri()
                || stored.access.trim().is_empty()
                || stored.refresh.trim().is_empty()
            {
                return Err(ClientCoreError::Storage);
            }
            Some(SessionTracker::new(
                stored.access,
                Some(stored.refresh.to_owned()),
                stored.expires_at,
            ))
        } else {
            None
        };
        Ok(Self {
            client,
            store,
            pending: None,
            tokens,
        })
    }

    /// Start S256 authorization. Validate the returned URL against the expected
    /// identity provider before opening it in the system browser. The client does
    /// not follow it. Starting again invalidates the previous pending callback.
    pub async fn begin_login(
        &mut self,
        plugin_id: &str,
        redirect_uri: &str,
    ) -> Result<String, ClientCoreError> {
        self.pending = None;
        if redirect_uri.trim().is_empty() {
            return Err(ClientCoreError::Login);
        }
        let pkce = PkcePair::generate()?;
        let response = self
            .client
            .auth()
            .begin_login(BeginLoginRequest {
                plugin_id: plugin_id.to_owned(),
                redirect_uri: redirect_uri.to_owned(),
                code_challenge: pkce.challenge().to_owned(),
                code_challenge_method: pkce.method().to_owned(),
                ..Default::default()
            })
            .await
            .map_err(rpc_error)?
            .into_view()
            .to_owned_message();
        let uri: Uri = response
            .authorization_url
            .parse()
            .map_err(|_| ClientCoreError::Login)?;
        if response.state.trim().is_empty()
            || !matches!(uri.scheme_str(), Some("https" | "http"))
            || uri.authority().is_none_or(|a| a.as_str().contains('@'))
        {
            return Err(ClientCoreError::Login);
        }
        self.pending = Some(Login {
            plugin_id: plugin_id.to_owned(),
            redirect_uri: redirect_uri.to_owned(),
            state: response.state,
            pkce,
            expires_at: OffsetDateTime::now_utc() + Duration::minutes(10),
        });
        Ok(response.authorization_url)
    }

    /// Check the callback state and redeem its code once, sending the login's
    /// original redirect URI and verifier directly to the trusted API.
    pub async fn finish_login(&mut self, code: &str, state: &str) -> Result<(), ClientCoreError> {
        let login = self.pending.take().ok_or(ClientCoreError::Login)?;
        if login.state != state
            || code.trim().is_empty()
            || OffsetDateTime::now_utc() >= login.expires_at
        {
            return Err(ClientCoreError::Login);
        }
        let response = self
            .client
            .auth()
            .finish_login(FinishLoginRequest {
                plugin_id: login.plugin_id,
                redirect_uri: login.redirect_uri,
                code: code.to_owned(),
                state: login.state,
                code_verifier: login.pkce.verifier().to_owned(),
                ..Default::default()
            })
            .await
            .map_err(rpc_error)?
            .into_view()
            .to_owned_message();
        self.replace(response.tokens.into_option())
    }

    /// Expiration of the current bearer credential, even if already expired.
    pub fn expires_at(&self) -> Option<OffsetDateTime> {
        self.tokens.as_ref().map(SessionTracker::expires_at)
    }

    /// Obtain a bearer client, rotating credentials at expiry or within 60 seconds.
    pub async fn authenticated(&mut self) -> Result<SuyoriClient<HttpClient>, ClientCoreError> {
        if self.current()?.needs_refresh(OffsetDateTime::now_utc()) {
            self.refresh().await?;
        }
        self.client
            .with_bearer_token(self.current()?.access_token())
    }

    /// Rotate the refresh token, for example after an early bearer rejection.
    /// Transient failures retain the previous session for a later retry.
    pub async fn refresh(&mut self) -> Result<(), ClientCoreError> {
        let refresh_token = self
            .current()?
            .refresh_token()
            .ok_or(ClientCoreError::SignInRequired)?;
        let result = self
            .client
            .auth()
            .refresh_session(RefreshSessionRequest {
                refresh_token: refresh_token.to_owned(),
                ..Default::default()
            })
            .await;
        match result {
            Ok(response) => {
                self.replace(response.into_view().to_owned_message().tokens.into_option())
            }
            Err(err)
                if matches!(
                    err.code,
                    ErrorCode::Unauthenticated | ErrorCode::PermissionDenied
                ) =>
            {
                self.forget()?;
                Err(ClientCoreError::SignInRequired)
            }
            Err(err) => Err(rpc_error(err)),
        }
    }

    /// Revoke the session. Always erase local state, including on network failure.
    /// A returned RPC error means server revocation remains unconfirmed.
    pub async fn logout(&mut self) -> Result<(), ClientCoreError> {
        let result = if self.tokens.is_some() {
            match self.authenticated().await {
                Ok(client) => client
                    .auth()
                    .logout(LogoutRequest::default())
                    .await
                    .map(|_| ())
                    .map_err(rpc_error),
                Err(err) => Err(err),
            }
        } else {
            Ok(())
        };
        self.forget()?;
        result
    }

    fn current(&self) -> Result<&SessionTracker, ClientCoreError> {
        self.tokens.as_ref().ok_or(ClientCoreError::SignInRequired)
    }

    fn forget(&mut self) -> Result<(), ClientCoreError> {
        self.pending = None;
        self.tokens = None;
        self.store.clear()
    }

    fn replace(&mut self, response: Option<SessionTokens>) -> Result<(), ClientCoreError> {
        // Issuance invalidates previous refresh credentials, including when the
        // local write fails. Never fall back to the old account or stale token.
        let result = response
            .as_ref()
            .ok_or(ClientCoreError::Login)
            .and_then(SessionTracker::from_proto)
            .and_then(|tokens| self.persist(tokens));
        if result.is_err() {
            self.forget()?;
        }
        result
    }

    fn persist(&mut self, tokens: SessionTracker) -> Result<(), ClientCoreError> {
        let refresh = tokens
            .refresh_token()
            .filter(|t| !t.trim().is_empty())
            .ok_or(ClientCoreError::Login)?;
        if tokens.is_expired(OffsetDateTime::now_utc()) || tokens.access_token().trim().is_empty() {
            return Err(ClientCoreError::Login);
        }
        let data = Stored {
            endpoint: &self.client.config().base_uri().to_string(),
            access: tokens.access_token(),
            refresh,
            expires_at: tokens.expires_at(),
        };
        let record =
            Zeroizing::new(serde_json::to_vec(&data).map_err(|_| ClientCoreError::Storage)?);
        self.store.save(&record)?;
        self.tokens = Some(tokens);
        Ok(())
    }
}

fn rpc_error(error: ConnectError) -> ClientCoreError {
    ClientCoreError::Rpc(error.code.as_str().to_owned())
}
