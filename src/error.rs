//! Error types for `suyori-client-core`.

use thiserror::Error;

/// Unified error type returned by `suyori-client-core` operations.
#[derive(Debug, Error)]
pub enum ClientCoreError {
    /// Provided endpoint URI could not be parsed or is missing scheme/authority.
    #[error("invalid endpoint URI: {0}")]
    InvalidUri(String),

    /// HTTP header name or value is invalid (never includes secret token values).
    #[error("invalid HTTP header: {0}")]
    InvalidHeader(String),

    /// PKCE verifier validation or OS entropy generation failed.
    #[error("invalid PKCE parameters: {0}")]
    InvalidPkce(String),

    /// Protobuf timestamp could not be converted to a valid UTC timestamp.
    #[error("invalid timestamp: {0}")]
    InvalidTimestamp(String),

    /// Watch Together state contains non-finite or out-of-range timing values.
    #[error("invalid Watch Together state: {0}")]
    InvalidWatchTogetherState(String),

    /// Offline progress queue reached its configured maximum capacity.
    #[error("offline progress queue reached capacity limit ({capacity})")]
    QueueFull {
        /// Configured maximum number of pending mutations.
        capacity: usize,
    },

    /// JSON serialization or deserialization failed.
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// System trust anchors or the supplied CA bundle are unusable.
    #[cfg(feature = "native-http")]
    #[error("unable to configure TLS trust roots")]
    Tls,

    /// Native authorization flow state, verifier or callback was invalid.
    #[cfg(feature = "native-http")]
    #[error("invalid or expired login attempt")]
    Login,

    /// No valid session exists and a new interactive login is needed.
    #[cfg(feature = "native-http")]
    #[error("sign in required")]
    SignInRequired,

    /// The protected session store failed or contained invalid data.
    #[cfg(feature = "native-http")]
    #[error("session storage failed")]
    Storage,

    /// A local queue entry cannot be replayed safely.
    #[error("invalid offline mutation")]
    InvalidMutation,

    /// The action or returned session is inconsistent with this attempt.
    #[error("invalid playback state")]
    InvalidPlayback,

    /// Media stream or asset URL is not a valid same-origin `/media/` relay URL.
    #[error("invalid server-mediated media URL")]
    InvalidMediaUrl,

    /// The current playback attempt has used all permitted retries.
    #[error("playback retry limit reached")]
    FailoverExhausted,

    /// Wait until the server-specified retry interval has passed.
    #[error("acquisition poll is not due yet")]
    PollTooSoon,

    /// The server reservation has expired.
    #[error("acquisition expired")]
    AcquisitionExpired,

    /// A schedule or view does not match its requested scope.
    #[error("invalid catalog request or response")]
    InvalidCatalog,

    /// ConnectRPC client call failed.
    #[cfg(feature = "native-http")]
    #[error("RPC error: {0}")]
    Rpc(String),
}
