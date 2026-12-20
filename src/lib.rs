//! Portable client core library for Suyori.
//!
//! `suyori-client-core` provides platform-neutral client primitives layered directly on top of
//! [`suyori_contracts`].
//!
//! - [`capabilities`] — Declarative [`ClientCapabilities`](suyori_contracts::suyori::common::v1::ClientCapabilities)
//!   builders and target presets (`webgpu_jassub`, `browser_video_fallback`, `desktop_libmpv`,
//!   `android_media3`).
//! - [`offline_queue`] — Serializable [`OfflineProgressQueue`](offline_queue::OfflineProgressQueue)
//!   with UUIDv7 idempotency keys, coalescing, ordered drain/ack, and capped exponential backoff.
//! - [`watch_together`] — [`WatchTogetherClockSync`](watch_together::WatchTogetherClockSync) for
//!   authoritative position projection, RTT clock-offset estimation, and drift correction.
//! - [`session`] — RFC 7636 PKCE S256 generation and redacted session token expiry tracking.
//!
//! The default `native-http` feature adds the typed HTTPS client and a native
//! sign-in manager with protected session storage and automatic bearer rotation.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub use suyori_contracts;

pub mod capabilities;
pub mod catalog;
#[cfg(feature = "native-http")]
pub mod client;
pub mod error;
#[cfg(feature = "native-http")]
pub mod native;
pub mod offline_queue;
pub mod playback;
pub mod session;
pub mod watch_together;

pub use error::ClientCoreError;
