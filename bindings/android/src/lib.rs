//! Kotlin bridge to the transport-independent native client primitives.
//!
//! The app owns Android Keystore, profile-specific persistence and networking.
//! Kotlin calls these methods before making Connect requests and after receiving
//! their status. Session tokens never cross this bridge.
#![cfg(feature = "uniffi")]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::sync::Arc;

use client::capabilities::{ClientCapabilitiesBuilder, android_media3};
use client::session::PkcePair;
use client::suyori_contracts::suyori::common::v1::HdrProfile;

mod catalog;
mod discovery;
mod playback;
mod queue;
pub use catalog::*;
pub use discovery::*;
pub use playback::*;
pub use queue::{OfflineQueue, ReplayRequest};

uniffi::setup_scaffolding!();

/// Errors contain no user or credential data.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum BridgeError {
    /// OS randomness unavailable.
    #[error("cannot start sign-in")]
    Random,
    /// Device probe supplied unusable values.
    #[error("invalid playback capabilities")]
    Capabilities,
    /// Offline queue snapshot or mutation is invalid.
    #[error("invalid offline queue")]
    Queue,
    /// Invalid request, response or playback state.
    #[error("invalid RPC data or state")]
    Protocol,
    /// Release the last session and stop automatic retries.
    #[error("playback retry limit reached")]
    FailoverExhausted,
    /// The pending acquisition has expired.
    #[error("reservation expired")]
    AcquisitionExpired,
    /// Wait for the minimum server retry interval.
    #[error("poll is not due yet")]
    PollTooSoon,
}

/// A single OAuth login attempt. Keep this object in memory through the callback.
#[derive(uniffi::Object)]
pub struct Pkce(PkcePair);

#[uniffi::export]
impl Pkce {
    /// Generate an independent verifier using the OS random source.
    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, BridgeError> {
        PkcePair::generate()
            .map(|pair| Arc::new(Self(pair)))
            .map_err(|_| BridgeError::Random)
    }

    /// S256 challenge for BeginLogin.
    pub fn challenge(&self) -> String {
        self.0.challenge().to_owned()
    }

    /// Secret for FinishLogin. Pass directly to the TLS client and close this object.
    pub fn verifier(&self) -> String {
        self.0.verifier().to_owned()
    }
}

/// Encode the client field of ResolvePlayback from actual Media3 probe results.
/// No HDR profiles beyond SDR are advertised until the display is probed.
#[uniffi::export]
#[allow(clippy::too_many_arguments)]
pub fn android_capabilities_json(
    client_id: String,
    video_codecs: Vec<String>,
    audio_codecs: Vec<String>,
    max_height: u32,
    max_bit_depth: u32,
    max_audio_channels: u32,
    supports_ass: bool,
    supports_embedded_fonts: bool,
) -> Result<String, BridgeError> {
    if client_id.trim().is_empty()
        || video_codecs.is_empty()
        || audio_codecs.is_empty()
        || video_codecs
            .iter()
            .chain(&audio_codecs)
            .any(|s| s.trim().is_empty())
        || max_height == 0
        || max_audio_channels == 0
        || max_bit_depth == 0
    {
        return Err(BridgeError::Capabilities);
    }
    let mut formats = vec!["srt", "vtt"];
    if supports_ass {
        formats.extend(["ass", "ssa"]);
    }
    let capabilities = ClientCapabilitiesBuilder::from_capabilities(android_media3(client_id))
        .video_codecs(video_codecs)
        .audio_codecs(audio_codecs)
        .max_height(max_height)
        .max_bit_depth(max_bit_depth)
        .max_audio_channels(max_audio_channels)
        .subtitle_formats(formats)
        .hdr_profiles([HdrProfile::HDR_PROFILE_SDR])
        .supports_embedded_fonts(supports_embedded_fonts && supports_ass)
        .build();
    serde_json::to_string(&capabilities).map_err(|_| BridgeError::Capabilities)
}

/// A unary Connect request for the app's authenticated HTTPS transport.
/// Never log the request body. It may contain an opaque session identifier.
#[derive(uniffi::Record)]
pub struct ConnectRequest {
    /// Absolute path on the trusted API origin.
    pub procedure: String,
    /// Protobuf JSON serialized by the Rust SDK.
    pub body_json: String,
}

impl ConnectRequest {
    fn new(procedure: &str, body: &impl serde::Serialize) -> Result<Self, BridgeError> {
        Ok(Self {
            procedure: format!("/suyori.api.v1.{procedure}"),
            body_json: serde_json::to_string(body).map_err(|_| BridgeError::Protocol)?,
        })
    }
}

fn decode<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, BridgeError> {
    serde_json::from_str(body).map_err(|_| BridgeError::Protocol)
}

impl From<client::ClientCoreError> for BridgeError {
    fn from(error: client::ClientCoreError) -> Self {
        match error {
            client::ClientCoreError::FailoverExhausted => Self::FailoverExhausted,
            client::ClientCoreError::AcquisitionExpired => Self::AcquisitionExpired,
            client::ClientCoreError::PollTooSoon => Self::PollTooSoon,
            _ => Self::Protocol,
        }
    }
}
