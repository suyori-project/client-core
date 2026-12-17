//! Typed ConnectRPC client facade wrapping all Suyori public API services.
//!
//! Enabled by the `native-http` feature (on by default). [`SuyoriClient`] is generic over any
//! [`ClientTransport`] + [`Clone`], allowing production callers to connect over [`HttpClient`]
//! while tests and embedded callers can exercise the exact same typed client against an in-memory
//! [`ServiceTransport`].

use std::time::Duration;

use http::header::{AUTHORIZATION, HeaderValue};
use http::{HeaderMap, Uri};
use suyori_contracts::connectrpc::client::{
    ClientConfig, ClientTransport, HttpClient, ServiceTransport,
};
use suyori_contracts::connectrpc::{ConnectRpcService, Protocol, Router};
use suyori_contracts::suyori::api::v1::{
    AuthServiceClient, LibraryServiceClient, MediaServiceClient, PlaybackServiceClient,
    ProfileServiceClient, ViewServiceClient, WatchTogetherServiceClient,
};
use time::OffsetDateTime;

use crate::ClientCoreError;
use crate::offline_queue::{DrainAction, DrainReport, OfflineMutation, OfflineProgressQueue};

/// Typed ConnectRPC client facade for the Suyori public client API (`suyori.api.v1`).
#[derive(Clone)]
pub struct SuyoriClient<T> {
    transport: T,
    config: ClientConfig,
    auth: AuthServiceClient<T>,
    profiles: ProfileServiceClient<T>,
    library: LibraryServiceClient<T>,
    media: MediaServiceClient<T>,
    views: ViewServiceClient<T>,
    playback: PlaybackServiceClient<T>,
    watch_together: WatchTogetherServiceClient<T>,
}

impl SuyoriClient<HttpClient> {
    /// Construct a plaintext HTTP ConnectRPC client targeting `base_url` (e.g. `http://127.0.0.1:8080`).
    pub fn connect_plaintext(base_url: &str) -> Result<Self, ClientCoreError> {
        let base_uri = parse_base_uri(base_url)?;
        let config = ClientConfig::new(base_uri).with_protocol(Protocol::Connect);
        Ok(Self::new(HttpClient::plaintext(), config))
    }
}

impl SuyoriClient<ServiceTransport<ConnectRpcService<Router>>> {
    /// Construct an in-memory ConnectRPC client backed directly by a [`Router`] with zero sockets.
    pub fn in_memory(router: Router) -> Result<Self, ClientCoreError> {
        let base_uri = parse_base_uri("http://localhost")?;
        let config = ClientConfig::new(base_uri).with_protocol(Protocol::Connect);
        let transport = ServiceTransport::new(ConnectRpcService::new(router));
        Ok(Self::new(transport, config))
    }
}

impl<T> SuyoriClient<T>
where
    T: ClientTransport + Clone,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    /// Create a new [`SuyoriClient`] from any ConnectRPC [`ClientTransport`] and [`ClientConfig`].
    pub fn new(transport: T, config: ClientConfig) -> Self {
        Self {
            auth: AuthServiceClient::new(transport.clone(), config.clone()),
            profiles: ProfileServiceClient::new(transport.clone(), config.clone()),
            library: LibraryServiceClient::new(transport.clone(), config.clone()),
            media: MediaServiceClient::new(transport.clone(), config.clone()),
            views: ViewServiceClient::new(transport.clone(), config.clone()),
            playback: PlaybackServiceClient::new(transport.clone(), config.clone()),
            watch_together: WatchTogetherServiceClient::new(transport.clone(), config.clone()),
            transport,
            config,
        }
    }

    /// Return a cloned client configured with an `Authorization: Bearer <access_token>` header.
    ///
    /// Token values are marked sensitive on the underlying HTTP header and are never included in
    /// error messages.
    pub fn with_bearer_token(&self, access_token: &str) -> Result<Self, ClientCoreError> {
        if access_token.trim().is_empty() {
            return Err(ClientCoreError::InvalidHeader(
                "bearer access token must not be empty".to_owned(),
            ));
        }
        let mut header_value =
            HeaderValue::from_str(&format!("Bearer {access_token}")).map_err(|_| {
                ClientCoreError::InvalidHeader(
                    "authorization header contains invalid bytes".to_owned(),
                )
            })?;
        header_value.set_sensitive(true);

        let mut headers: HeaderMap = self.config.default_headers().clone();
        headers.insert(AUTHORIZATION, header_value);
        let next_config = self.config.clone().with_default_headers(headers);
        Ok(Self::new(self.transport.clone(), next_config))
    }

    /// Return a cloned client configured with a default per-RPC timeout.
    pub fn with_default_timeout(&self, timeout: Duration) -> Self {
        let next_config = self.config.clone().with_default_timeout(timeout);
        Self::new(self.transport.clone(), next_config)
    }

    /// Return the active ConnectRPC [`ClientConfig`].
    pub fn config(&self) -> &ClientConfig {
        &self.config
    }

    /// Access the typed `suyori.api.v1.AuthService` client.
    pub fn auth(&self) -> &AuthServiceClient<T> {
        &self.auth
    }

    /// Access the typed `suyori.api.v1.ProfileService` client.
    pub fn profiles(&self) -> &ProfileServiceClient<T> {
        &self.profiles
    }

    /// Access the typed `suyori.api.v1.LibraryService` client.
    pub fn library(&self) -> &LibraryServiceClient<T> {
        &self.library
    }

    /// Access the typed `suyori.api.v1.MediaService` client.
    pub fn media(&self) -> &MediaServiceClient<T> {
        &self.media
    }

    /// Access the typed `suyori.api.v1.ViewService` client.
    pub fn views(&self) -> &ViewServiceClient<T> {
        &self.views
    }

    /// Access the typed `suyori.api.v1.PlaybackService` client.
    pub fn playback(&self) -> &PlaybackServiceClient<T> {
        &self.playback
    }

    /// Access the typed `suyori.api.v1.WatchTogetherService` client.
    pub fn watch_together(&self) -> &WatchTogetherServiceClient<T> {
        &self.watch_together
    }

    /// Replay every ready mutation in an [`OfflineProgressQueue`] against `LibraryService`.
    pub async fn flush_offline_queue(
        &self,
        queue: &mut OfflineProgressQueue,
        now: OffsetDateTime,
    ) -> DrainReport {
        queue
            .flush_with(now, |item| async move {
                let result = match item.payload {
                    OfflineMutation::EpisodeProgress(ep) => self
                        .library
                        .mark_episode_watched(
                            ep.to_mark_episode_watched_request(item.idempotency_key),
                        )
                        .await
                        .map(|_| ()),
                    OfflineMutation::LibraryUpdate(upd) => self
                        .library
                        .update_library_entry(
                            upd.to_update_library_entry_request(item.idempotency_key),
                        )
                        .await
                        .map(|_| ()),
                };

                match result {
                    Ok(()) => DrainAction::Ack,
                    Err(err) => DrainAction::Retry(err.to_string()),
                }
            })
            .await
    }
}

fn parse_base_uri(base_url: &str) -> Result<Uri, ClientCoreError> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let uri: Uri = trimmed
        .parse()
        .map_err(|err| ClientCoreError::InvalidUri(format!("{err}")))?;
    if uri.scheme().is_none() || uri.authority().is_none() {
        return Err(ClientCoreError::InvalidUri(
            "URI must include scheme and host (e.g. http://127.0.0.1:8080)".to_owned(),
        ));
    }
    Ok(uri)
}
