//! Read-only discovery and profile preferences.

use client::playback;
use client::suyori_contracts::suyori::{
    api::v1 as api, common::v1 as common, plugin::v1 as plugin,
};

use super::{BridgeError, ConnectRequest, decode};

/// Profile behavior for Play, Resume and episode actions.
#[derive(uniffi::Enum, PartialEq)]
pub enum StreamSelectionMode {
    /// Immediately play the highest-ranked choice.
    AutoBest,
    /// Show the options first.
    AlwaysChoose,
}

/// Read the current Profile JSON, including legacy profiles.
#[uniffi::export]
pub fn stream_selection_mode(profile_json: String) -> Result<StreamSelectionMode, BridgeError> {
    let profile: api::Profile = decode(&profile_json)?;
    Ok(
        match playback::stream_selection_mode(&profile.playback_preferences) {
            api::StreamSelectionMode::AlwaysChoose => StreamSelectionMode::AlwaysChoose,
            _ => StreamSelectionMode::AutoBest,
        },
    )
}

/// Prepare a mode change from a fresh Profile without dropping other preferences.
#[uniffi::export]
pub fn update_stream_selection_mode(
    profile_json: String,
    mode: StreamSelectionMode,
) -> Result<ConnectRequest, BridgeError> {
    let mode = match mode {
        StreamSelectionMode::AlwaysChoose => api::StreamSelectionMode::AlwaysChoose,
        StreamSelectionMode::AutoBest => api::StreamSelectionMode::AutoBest,
    };
    let request = playback::update_stream_selection_mode(&decode(&profile_json)?, mode)?;
    ConnectRequest::new("ProfileService/UpdatePlaybackPreferences", &request)
}

/// State of one acquisition, or a read-only hint in the stream picker.
#[derive(uniffi::Enum)]
pub enum CacheState {
    /// Accepted but waiting for a slot.
    Queued,
    /// Preparation is in progress.
    Caching,
    /// Available to play.
    Ready,
    /// Terminal failure.
    Failed,
}

/// Progress reported by the source. A hint alone never permits polling.
#[derive(uniffi::Record)]
pub struct CacheProgress {
    /// Current state.
    pub state: CacheState,
    /// Percentage from 0 to 100, if reported.
    pub progress_percent: Option<u32>,
    /// Minimum seconds before polling. Zero for terminal states.
    pub retry_after_seconds: u32,
}

impl TryFrom<&common::CacheProgress> for CacheProgress {
    type Error = BridgeError;

    fn try_from(progress: &common::CacheProgress) -> Result<Self, Self::Error> {
        let state = match progress.state.as_known() {
            Some(common::CacheState::Queued) => CacheState::Queued,
            Some(common::CacheState::Caching) => CacheState::Caching,
            Some(common::CacheState::Ready) => CacheState::Ready,
            Some(common::CacheState::Failed) => CacheState::Failed,
            _ => return Err(BridgeError::Protocol),
        };
        if progress.progress_percent.is_some_and(|p| p > 100)
            || matches!(state, CacheState::Queued | CacheState::Caching)
                != (progress.retry_after_seconds > 0)
        {
            return Err(BridgeError::Protocol);
        }
        Ok(Self {
            state,
            progress_percent: progress.progress_percent,
            retry_after_seconds: progress.retry_after_seconds,
        })
    }
}

/// Whether this release is immediately playable.
#[derive(uniffi::Enum)]
pub enum Availability {
    /// No confirmed availability.
    Unknown,
    /// Already cached.
    Cached,
    /// Can be streamed on demand.
    OnDemand,
    /// Must first be acquired.
    Uncached,
    /// Cannot be played.
    Unavailable,
}

/// How Core expects to deliver the media to the device.
#[derive(uniffi::Enum)]
pub enum Delivery {
    /// No prediction.
    Unknown,
    /// Deprecated: Core exclusively emits DirectStream via the `/media/` relay.
    DirectRedirect,
    /// Direct stream.
    DirectStream,
    /// Lossless container change.
    Remux,
    /// Audio conversion.
    AudioTranscode,
    /// Video conversion.
    VideoTranscode,
}

/// A ranked stream with optional metadata. No playback URL or session exists yet.
#[derive(uniffi::Record)]
pub struct StreamOption {
    /// Opaque choice for ResolvePlayback.
    pub option_id: String,
    /// Release name.
    pub release_title: String,
    /// Server ranking score.
    pub total_score: i32,
    /// Display badges.
    pub badges: Vec<String>,
    /// Normalized filter tags.
    pub tags: Vec<String>,
    /// Observed availability.
    pub availability: Availability,
    /// Expected delivery for the probed device.
    pub predicted_mode: Delivery,
    /// Release size.
    pub size_bytes: u64,
    /// Estimated size for one episode.
    pub per_episode_size_bytes: Option<u64>,
    /// Whether the release covers multiple episodes.
    pub is_season_pack: Option<bool>,
    /// Vertical pixels.
    pub height: Option<u32>,
    /// Encoded video format.
    pub video_codec: Option<String>,
    /// Video bit depth.
    pub bit_depth: Option<u32>,
    /// Per-item bitrate.
    pub bitrate_kbps: Option<u32>,
    /// Dynamic range when identified.
    pub hdr_profile: Option<String>,
    /// HDR10 fallback for a Dolby Vision release. Unknown when absent.
    pub dolby_vision_hdr10_fallback: Option<bool>,
    /// Encoded audio format.
    pub audio_codec: Option<String>,
    /// Channel count.
    pub audio_channels: Option<u32>,
    /// Dual audio indicator.
    pub dual_audio: Option<bool>,
    /// Spoken language tags.
    pub audio_languages: Vec<String>,
    /// Subtitle language tags.
    pub subtitle_languages: Vec<String>,
    /// Release group name.
    pub release_group: Option<String>,
    /// Revision marker.
    pub revision_tag: Option<String>,
    /// Normalized source quality.
    pub source_tier: Option<String>,
    /// Contributing indexer identifiers.
    pub merged_indexer_ids: Vec<String>,
    /// Normalized release identity, distinct from the option ID.
    pub content_identity: Option<String>,
    /// Acquisition permitted for this source and profile.
    pub acquisition_allowed: bool,
    /// Optional progress hint.
    pub cache_progress: Option<CacheProgress>,
}

/// Decode one ListPlaybackOptions response in server order.
#[uniffi::export]
pub fn playback_options(body_json: String) -> Result<Vec<StreamOption>, BridgeError> {
    let response: api::ListPlaybackOptionsResponse = decode(&body_json)?;
    response
        .options
        .into_iter()
        .map(StreamOption::try_from)
        .collect()
}

impl TryFrom<api::RankedStreamOption> for StreamOption {
    type Error = BridgeError;

    fn try_from(item: api::RankedStreamOption) -> Result<Self, Self::Error> {
        if item.option_id.trim().is_empty() {
            return Err(BridgeError::Protocol);
        }
        Ok(Self {
            option_id: item.option_id,
            release_title: item.release_title,
            total_score: item.total_score,
            badges: item.badges,
            tags: item.tags,
            availability: match item.availability.as_known() {
                Some(plugin::AvailabilityState::InstantCached) => Availability::Cached,
                Some(plugin::AvailabilityState::OnDemandStreamable) => Availability::OnDemand,
                Some(plugin::AvailabilityState::UncachedDownloadRequired) => Availability::Uncached,
                Some(plugin::AvailabilityState::Unavailable) => Availability::Unavailable,
                _ => Availability::Unknown,
            },
            predicted_mode: match item.predicted_mode.as_known() {
                #[allow(deprecated)]
                Some(common::DeliveryMode::DirectRedirect) => Delivery::DirectRedirect,
                Some(common::DeliveryMode::DirectStream) => Delivery::DirectStream,
                Some(common::DeliveryMode::LosslessRemux) => Delivery::Remux,
                Some(common::DeliveryMode::AudioTranscode) => Delivery::AudioTranscode,
                Some(common::DeliveryMode::VideoTranscode) => Delivery::VideoTranscode,
                _ => Delivery::Unknown,
            },
            size_bytes: item.size_bytes,
            per_episode_size_bytes: item.per_episode_size_bytes,
            is_season_pack: item.is_season_pack,
            height: item.height,
            video_codec: item.video_codec,
            bit_depth: item.bit_depth,
            bitrate_kbps: item.bitrate_kbps,
            hdr_profile: match item.hdr_profile.and_then(|h| h.as_known()) {
                Some(common::HdrProfile::Sdr) => Some("SDR".into()),
                Some(common::HdrProfile::Hdr10) => Some("HDR10".into()),
                Some(common::HdrProfile::Hdr10Plus) => Some("HDR10+".into()),
                Some(common::HdrProfile::DolbyVision) => Some("Dolby Vision".into()),
                Some(common::HdrProfile::Hlg) => Some("HLG".into()),
                _ => None,
            },
            dolby_vision_hdr10_fallback: match item.dolby_vision_profile.and_then(|d| d.as_known())
            {
                Some(common::DolbyVisionProfile::DvHdr10) => Some(true),
                Some(common::DolbyVisionProfile::DvOnly) => Some(false),
                _ => None,
            },
            audio_codec: item.audio_codec,
            audio_channels: item.audio_channels,
            dual_audio: item.dual_audio,
            audio_languages: item.audio_languages,
            subtitle_languages: item.subtitle_languages,
            release_group: item.release_group,
            revision_tag: item.revision_tag,
            source_tier: item.source_tier,
            merged_indexer_ids: item.merged_indexer_ids,
            content_identity: item.content_identity,
            acquisition_allowed: item.acquisition_allowed,
            cache_progress: item
                .cache_progress
                .as_option()
                .map(CacheProgress::try_from)
                .transpose()?,
        })
    }
}
