//! Drive the portable playback state machine using Android's HTTPS client.

use std::sync::{Arc, Mutex, MutexGuard};

use client::playback::{self, PlaybackTarget, StreamChoice};
use client::suyori_contracts::suyori::api::v1 as api;
use time::OffsetDateTime;

use super::{BridgeError, CacheProgress, ConnectRequest, decode};

/// Failure observed by the local player. Do not send raw diagnostic text.
#[derive(uniffi::Enum)]
pub enum PlaybackFailureReason {
    /// Connection or media transfer failed.
    Transport,
    /// Media decoding failed.
    Decode,
    /// Required format or track is unsupported.
    Unsupported,
    /// Timed out opening or reading a stream.
    Timeout,
}

/// Playback position and track selections preserved across failover replacements.
#[derive(uniffi::Record)]
pub struct PlaybackContinuation {
    /// Last confirmed playback position in seconds.
    pub position_seconds: f64,
    /// Selected audio language tag before failover, if any.
    pub audio_language: Option<String>,
    /// Selected subtitle language tag before failover, if any.
    pub subtitle_language: Option<String>,
    /// Selected subtitle track identifier before failover, if any.
    pub subtitle_track_id: Option<String>,
}

/// Resolve a server-mediated `/media/...` URL against the authenticated Suyori server origin.
#[uniffi::export]
pub fn resolve_media_url(server_origin: String, url: String) -> Result<String, BridgeError> {
    playback::resolve_media_url(&server_origin, &url).map_err(Into::into)
}

/// One title or episode attempt for a single server, account and profile.
/// Keep the object alive until all HTTP callbacks and cleanup have completed.
#[derive(uniffi::Object)]
pub struct PlaybackAttempt {
    target: PlaybackTarget,
    attempt: Mutex<playback::PlaybackAttempt>,
}

impl PlaybackAttempt {
    fn lock(&self) -> Result<MutexGuard<'_, playback::PlaybackAttempt>, BridgeError> {
        self.attempt.lock().map_err(|_| BridgeError::Protocol)
    }

    fn accept(
        &self,
        response: api::ResolvePlaybackResponse,
    ) -> Result<Arc<PlaybackResult>, BridgeError> {
        let mut attempt = self.lock()?;
        attempt.accept_playback(&response, OffsetDateTime::now_utc())?;
        Ok(Arc::new(PlaybackResult(response)))
    }
}

#[uniffi::export]
impl PlaybackAttempt {
    /// Capture the actual device capabilities once. Omit the episode for movies.
    #[uniffi::constructor]
    pub fn new(
        profile_id: String,
        media_id: String,
        episode_id: Option<String>,
        capabilities_json: String,
        max_failovers: u8,
    ) -> Result<Arc<Self>, BridgeError> {
        let target = PlaybackTarget::new(
            profile_id,
            media_id,
            episode_id,
            decode(&capabilities_json)?,
        )?;
        Ok(Arc::new(Self {
            attempt: Mutex::new(playback::PlaybackAttempt::new(
                target.clone(),
                max_failovers,
            )),
            target,
        }))
    }

    /// Discover choices without allocating a session. Decode with playbackOptions.
    pub fn list_playback_options(
        &self,
        bypass_discovery_cache: bool,
    ) -> Result<ConnectRequest, BridgeError> {
        ConnectRequest::new(
            "PlaybackService/ListPlaybackOptions",
            &self.target.list_playback_options(bypass_discovery_cache),
        )
    }

    /// Start playback. Leave the option absent for automatic selection. Only
    /// explicitly opted-in Cache & Play requests set acquireUncached.
    pub fn resolve_playback(
        &self,
        preferred_option_id: Option<String>,
        acquire_uncached: bool,
        bypass_discovery_cache: bool,
    ) -> Result<ConnectRequest, BridgeError> {
        let choice = match (preferred_option_id.as_deref(), acquire_uncached) {
            (None, false) => StreamChoice::AutoBest,
            (Some(id), false) => StreamChoice::Preferred(id),
            (Some(id), true) => StreamChoice::CacheAndPlay(id),
            (None, true) => return Err(BridgeError::Protocol),
        };
        let request = self
            .lock()?
            .resolve_playback(choice, bypass_discovery_cache)?;
        ConnectRequest::new("PlaybackService/ResolvePlayback", &request)
    }

    /// Apply a successful resolve or acquisition poll.
    pub fn accept_playback(&self, body_json: String) -> Result<Arc<PlaybackResult>, BridgeError> {
        self.accept(decode(&body_json)?)
    }

    /// Poll after the returned minimum delay and before reservation expiry.
    pub fn poll_cache_progress(&self) -> Result<ConnectRequest, BridgeError> {
        let request = self
            .lock()?
            .poll_cache_progress(OffsetDateTime::now_utc())?;
        ConnectRequest::new("PlaybackService/ResolvePlayback", &request)
    }

    /// After a transient poll error, wait the same interval before retrying.
    /// Only use for a failed poll, never an initial acquisition.
    pub fn poll_failed(&self) -> Result<(), BridgeError> {
        Ok(self.lock()?.poll_failed(OffsetDateTime::now_utc())?)
    }

    /// Record the latest confirmed playback position to preserve across failover.
    pub fn record_position(&self, position_seconds: f64) -> Result<(), BridgeError> {
        Ok(self.lock()?.record_position(position_seconds)?)
    }

    /// Record active audio and subtitle selections to preserve across failover.
    pub fn record_tracks(
        &self,
        audio_language: Option<String>,
        subtitle_language: Option<String>,
        subtitle_track_id: Option<String>,
    ) -> Result<(), BridgeError> {
        self.lock()?.record_tracks(
            audio_language.as_deref(),
            subtitle_language.as_deref(),
            subtitle_track_id.as_deref(),
        );
        Ok(())
    }

    /// Read the playback position and track selection state preserved across failover.
    pub fn continuation(&self) -> Result<PlaybackContinuation, BridgeError> {
        let guard = self.lock()?;
        let cont = guard.continuation();
        Ok(PlaybackContinuation {
            position_seconds: cont.position_seconds,
            audio_language: cont.audio_language.clone(),
            subtitle_language: cont.subtitle_language.clone(),
            subtitle_track_id: cont.subtitle_track_id.clone(),
        })
    }

    /// Request one replacement, excluding previous failures in this attempt.
    /// On exhaustion call stopPlaybackSession to release the last stream.
    pub fn report_playback_failure_and_failover(
        &self,
        session_id: String,
        reason: PlaybackFailureReason,
    ) -> Result<ConnectRequest, BridgeError> {
        let reason = match reason {
            PlaybackFailureReason::Transport => api::PlaybackFailureReason::Transport,
            PlaybackFailureReason::Decode => api::PlaybackFailureReason::Decode,
            PlaybackFailureReason::Unsupported => api::PlaybackFailureReason::Unsupported,
            PlaybackFailureReason::Timeout => api::PlaybackFailureReason::Timeout,
        };
        let request = self
            .lock()?
            .report_playback_failure_and_failover(&session_id, reason)?;
        ConnectRequest::new("PlaybackService/ReportPlaybackFailure", &request)
    }

    /// Apply a successful ReportPlaybackFailure response.
    pub fn accept_failover(&self, body_json: String) -> Result<Arc<PlaybackResult>, BridgeError> {
        let response: api::ReportPlaybackFailureResponse = decode(&body_json)?;
        self.accept(
            response
                .playback
                .into_option()
                .ok_or(BridgeError::Protocol)?,
        )
    }

    /// Complete a failed_precondition response from ReportPlaybackFailure.
    /// The remote session has already been released.
    pub fn no_replacement(&self) -> Result<(), BridgeError> {
        Ok(self.lock()?.no_replacement()?)
    }

    /// Release the active stream or cancel a pending acquisition. Returns
    /// null when nothing is open. Send before closing the UniFFI object.
    pub fn stop_playback_session(&self) -> Result<Option<ConnectRequest>, BridgeError> {
        self.lock()?
            .stop_playback_session()
            .map(|request| ConnectRequest::new("PlaybackService/StopPlaybackSession", &request))
            .transpose()
    }
}

/// Opaque result so a Kotlin data class cannot print stream URLs or headers.
#[derive(uniffi::Object)]
pub struct PlaybackResult(api::ResolvePlaybackResponse);

#[uniffi::export]
impl PlaybackResult {
    /// Session to associate with this player's progress and failure events.
    pub fn session_id(&self) -> Option<String> {
        self.0
            .primary_stream
            .as_option()
            .map(|s| s.session_id.clone())
    }

    /// Actual ranked option if known.
    pub fn selected_option_id(&self) -> Option<String> {
        (!self.0.selected_option_id.is_empty()).then(|| self.0.selected_option_id.clone())
    }

    /// Absent for synchronous playback.
    pub fn cache_progress(&self) -> Result<Option<CacheProgress>, BridgeError> {
        self.0
            .cache_progress
            .as_option()
            .map(CacheProgress::try_from)
            .transpose()
    }

    /// UTC expiry, in Unix milliseconds, only while a reservation is pending.
    pub fn acquisition_expires_at_ms(&self) -> Option<i64> {
        self.0
            .acquisition_expires_at
            .as_option()
            .map(super::catalog::millis)
    }

    /// Full ResolvePlayback JSON for the existing player, only when playable.
    /// Treat as sensitive, including required headers and signed media URLs.
    pub fn playback_json(&self) -> Result<Option<String>, BridgeError> {
        self.0
            .primary_stream
            .is_set()
            .then(|| serde_json::to_string(&self.0).map_err(|_| BridgeError::Protocol))
            .transpose()
    }

    /// Full ResolvePlayback JSON with relative `/media/...` URLs resolved against
    /// `server_origin`. Rejects cross-origin or non-`/media/` URLs.
    pub fn resolved_playback_json(
        &self,
        server_origin: String,
    ) -> Result<Option<String>, BridgeError> {
        if !self.0.primary_stream.is_set() {
            return Ok(None);
        }
        let mut resolved = self.0.clone();
        playback::resolve_playback_media_urls(&server_origin, &mut resolved)?;
        serde_json::to_string(&resolved)
            .map(Some)
            .map_err(|_| BridgeError::Protocol)
    }
}
