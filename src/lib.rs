//! Portable client core library for Suyori.
//!
//! `suyori-client-core` provides platform-neutral client primitives layered directly on top of
//! [`suyori_contracts`]:
//!
//! - [`capabilities`] — Declarative [`ClientCapabilities`](suyori_contracts::suyori::common::v1::ClientCapabilities)
//!   builders and target presets (`webgpu_jassub`, `browser_video_fallback`, `desktop_libmpv`,
//!   `android_media3`).
//! - [`offline_queue`] — Serializable [`OfflineProgressQueue`](offline_queue::OfflineProgressQueue)
//!   with UUIDv7 idempotency keys, coalescing, ordered drain/ack, and capped exponential backoff.
//! - [`watch_together`] — [`WatchTogetherClockSync`](watch_together::WatchTogetherClockSync) for
//!   authoritative position projection, RTT clock-offset estimation, and drift correction.
//! - [`session`] — RFC 7636 PKCE S256 generation and redacted session token expiry tracking.
//! - [`client`] *(feature `native-http`, enabled by default)* — Typed ConnectRPC facade
//!   [`SuyoriClient`](client::SuyoriClient) wrapping all seven Suyori public API services.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub use suyori_contracts;

pub mod capabilities;
#[cfg(feature = "native-http")]
pub mod client;
pub mod error;
pub mod offline_queue;
pub mod session;
pub mod watch_together;

pub use error::ClientCoreError;
