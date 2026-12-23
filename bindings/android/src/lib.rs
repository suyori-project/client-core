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

/// Probed Media3 device capabilities including v1.1.0 WebGPU, decoder, and subtitle fields.
#[derive(uniffi::Record)]
pub struct AndroidCapabilitiesProbe {
    /// Stable client identifier.
    pub client_id: String,
    /// Directly decodable video codecs.
    pub video_codecs: Vec<String>,
    /// Directly decodable audio codecs.
    pub audio_codecs: Vec<String>,
    /// Maximum vertical video resolution in pixels.
    pub max_height: u32,
    /// Highest reliably decodable video bit depth.
    pub max_bit_depth: u32,
    /// Maximum directly supported audio channel count.
    pub max_audio_channels: u32,
    /// Whether ASS/SSA subtitles are supported.
    pub supports_ass: bool,
    /// Whether embedded subtitle font attachments are supported.
    pub supports_embedded_fonts: bool,
    /// Whether WebGPU rendering and WGSL shader pipelines are available.
    pub supports_webgpu: bool,
    /// Supplemental video codecs decodable client-side.
    pub supplemental_video_codecs: Vec<String>,
    /// Supplemental audio codecs decodable client-side.
    pub supplemental_audio_codecs: Vec<String>,
    /// Available client-side subtitle rendering engines.
    pub supported_subtitle_renderers: Vec<String>,
    /// Whether real-time HDR/Dolby Vision tone mapping to SDR is supported.
    pub supports_tone_mapping: bool,
}

/// Encode the client field of ResolvePlayback from full v1.1.0 Media3 probe results.
/// No HDR profiles beyond SDR are advertised until the display is probed.
#[uniffi::export]
pub fn android_capabilities_json_from_probe(
    probe: AndroidCapabilitiesProbe,
) -> Result<String, BridgeError> {
    if probe.client_id.trim().is_empty()
        || probe.video_codecs.is_empty()
        || probe.audio_codecs.is_empty()
        || probe
            .video_codecs
            .iter()
            .chain(&probe.audio_codecs)
            .chain(&probe.supplemental_video_codecs)
            .chain(&probe.supplemental_audio_codecs)
            .chain(&probe.supported_subtitle_renderers)
            .any(|s| s.trim().is_empty())
        || probe.max_height == 0
        || probe.max_audio_channels == 0
        || probe.max_bit_depth == 0
    {
        return Err(BridgeError::Capabilities);
    }
    let mut formats = vec!["srt", "vtt"];
    if probe.supports_ass {
        formats.extend(["ass", "ssa"]);
    }
    let capabilities =
        ClientCapabilitiesBuilder::from_capabilities(android_media3(probe.client_id))
            .video_codecs(probe.video_codecs)
            .audio_codecs(probe.audio_codecs)
            .max_height(probe.max_height)
            .max_bit_depth(probe.max_bit_depth)
            .max_audio_channels(probe.max_audio_channels)
            .subtitle_formats(formats)
            .hdr_profiles([HdrProfile::HDR_PROFILE_SDR])
            .supports_embedded_fonts(probe.supports_embedded_fonts && probe.supports_ass)
            .supports_webgpu(probe.supports_webgpu)
            .supplemental_video_codecs(probe.supplemental_video_codecs)
            .supplemental_audio_codecs(probe.supplemental_audio_codecs)
            .supported_subtitle_renderers(probe.supported_subtitle_renderers)
            .supports_tone_mapping(probe.supports_tone_mapping)
            .build();
    serde_json::to_string(&capabilities).map_err(|_| BridgeError::Capabilities)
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
    let mut renderers = vec!["webvtt".to_owned()];
    if supports_ass {
        renderers.push("libass".to_owned());
    }
    android_capabilities_json_from_probe(AndroidCapabilitiesProbe {
        client_id,
        video_codecs,
        audio_codecs,
        max_height,
        max_bit_depth,
        max_audio_channels,
        supports_ass,
        supports_embedded_fonts,
        supports_webgpu: false,
        supplemental_video_codecs: Vec::new(),
        supplemental_audio_codecs: Vec::new(),
        supported_subtitle_renderers: renderers,
        supports_tone_mapping: false,
    })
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
