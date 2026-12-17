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

    /// ConnectRPC client call failed.
    #[cfg(feature = "native-http")]
    #[error("RPC error: {0}")]
    Rpc(String),
}
