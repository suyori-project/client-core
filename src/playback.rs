//! Transport-independent stream selection, failover and acquisition requests.
//!
//! Keep one [`PlaybackAttempt`] per playback action, scoped to one server and
//! account. Use its request and response methods in pairs. The native HTTP
//! client provides async wrappers for these pairs.

use suyori_contracts::buffa::MessageField;
use suyori_contracts::suyori::api::v1::{
    ListPlaybackOptionsRequest, PlaybackPreferences, Profile, ResolvePlaybackRequest,
    StreamSelectionMode, UpdatePlaybackPreferencesRequest,
};
use suyori_contracts::suyori::common::v1::ClientCapabilities;

use crate::ClientCoreError;

mod attempt;
mod continuation;
mod media_url;
mod resume;
pub use attempt::PlaybackAttempt;
pub use continuation::PlaybackContinuation;
pub use media_url::{
    RELAY_MEDIA_PREFIX, is_relative_media_path, resolve_media_url, resolve_playback_media_urls,
    server_origin,
};
pub use resume::{
    ResumeProgress, episode_resume_map, episode_resume_progress, library_resume_progress,
    resume_progress,
};
#[cfg(test)]
mod resume_tests;
#[cfg(test)]
mod tests;

/// Read legacy or unspecified preferences as one-click playback.
pub fn stream_selection_mode(preferences: &PlaybackPreferences) -> StreamSelectionMode {
    match preferences
        .stream_selection_mode
        .and_then(|mode| mode.as_known())
    {
        Some(StreamSelectionMode::AlwaysChoose) => StreamSelectionMode::AlwaysChoose,
        _ => StreamSelectionMode::AutoBest,
    }
}

/// Replace only the selection mode on a fresh copy of the same profile's settings.
/// Send `AutoBest` to reset. Omission would leave the current setting unchanged.
pub fn update_stream_selection_mode(
    profile: &Profile,
    mode: StreamSelectionMode,
) -> Result<UpdatePlaybackPreferencesRequest, ClientCoreError> {
    if profile.profile_id.trim().is_empty() || mode == StreamSelectionMode::Unspecified {
        return Err(ClientCoreError::InvalidPlayback);
    }
    let mut preferences = profile
        .playback_preferences
        .clone()
        .into_option()
        .unwrap_or_default();
    preferences.stream_selection_mode = Some(mode.into());
    Ok(UpdatePlaybackPreferencesRequest {
        profile_id: profile.profile_id.clone(),
        preferences: MessageField::some(preferences),
        ..Default::default()
    })
}

/// User intent for a new playback. Acquisition always requires an explicit option.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StreamChoice<'a> {
    /// Resolve the highest-ranked compatible choice.
    AutoBest,
    /// Request a specific option selected in the player or picker.
    Preferred(&'a str),
    /// Start asynchronous acquisition for an option advertising `acquisition_allowed`.
    /// The server always re-checks profile and source policy.
    CacheAndPlay(&'a str),
}

/// A profile, title, optional episode, and the actual device's capabilities.
#[derive(Clone)]
pub struct PlaybackTarget(ListPlaybackOptionsRequest);

impl PlaybackTarget {
    /// Use `None` for a movie or the title's default episode.
    pub fn new(
        profile_id: String,
        canonical_media_id: String,
        canonical_episode_id: Option<String>,
        client: ClientCapabilities,
    ) -> Result<Self, ClientCoreError> {
        if profile_id.trim().is_empty()
            || canonical_media_id.trim().is_empty()
            || canonical_episode_id
                .as_ref()
                .is_some_and(|id| id.trim().is_empty())
            || client.client_id.trim().is_empty()
        {
            return Err(ClientCoreError::InvalidPlayback);
        }
        Ok(Self(ListPlaybackOptionsRequest {
            profile_id,
            canonical_media_id,
            canonical_episode_id,
            client: MessageField::some(client),
            ..Default::default()
        }))
    }

    /// Inspect ranked options, including cache hints, without opening a session.
    pub fn list_playback_options(
        &self,
        bypass_discovery_cache: bool,
    ) -> ListPlaybackOptionsRequest {
        ListPlaybackOptionsRequest {
            bypass_discovery_cache,
            ..self.0.clone()
        }
    }

    fn resolve_request(&self, option_id: Option<String>) -> ResolvePlaybackRequest {
        ResolvePlaybackRequest {
            profile_id: self.0.profile_id.clone(),
            canonical_media_id: self.0.canonical_media_id.clone(),
            canonical_episode_id: self.0.canonical_episode_id.clone(),
            client: self.0.client.clone(),
            preferred_option_id: option_id,
            ..Default::default()
        }
    }
}
