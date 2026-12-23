//! A single playback attempt and its resource lifetime.

use suyori_contracts::suyori::api::v1::{
    PlaybackFailureReason, ReportPlaybackFailureRequest, ResolvePlaybackRequest,
    ResolvePlaybackResponse, StopPlaybackSessionRequest,
};
use suyori_contracts::suyori::common::v1::CacheState;
use time::{Duration, OffsetDateTime};

use super::{PlaybackContinuation, PlaybackTarget, StreamChoice};
use crate::ClientCoreError::{self, InvalidPlayback};
use crate::session::proto_timestamp_to_offset_datetime;

struct Reservation {
    option_id: String,
    handle: String,
    expires_at: OffsetDateTime,
    next_poll_at: OffsetDateTime,
    retry_after: Duration,
}

enum State {
    New,
    Resolving { acquire: Option<String> },
    Pending(Reservation),
    Polling(Reservation),
    Playing { session: String, option: String },
    Replacing { session: String },
    Cleanup(String),
    Ended,
}

/// Scope retries to this target and one user action. A new attempt starts
/// without exclusions. This object holds session identifiers, never stream URLs.
pub struct PlaybackAttempt {
    target: PlaybackTarget,
    max_failovers: u8,
    excluded: Vec<String>,
    continuation: PlaybackContinuation,
    state: State,
}

impl PlaybackAttempt {
    /// Allow at most `max_failovers` replacements in addition to initial playback.
    pub fn new(target: PlaybackTarget, max_failovers: u8) -> Self {
        Self {
            target,
            max_failovers,
            excluded: Vec::new(),
            continuation: PlaybackContinuation::default(),
            state: State::New,
        }
    }

    /// Record the latest confirmed playback position to preserve across failover.
    pub fn record_position(&mut self, position_seconds: f64) -> Result<(), ClientCoreError> {
        self.continuation.record_position(position_seconds)
    }

    /// Record the active audio and subtitle selections to preserve across failover.
    pub fn record_tracks(
        &mut self,
        audio_language: Option<&str>,
        subtitle_language: Option<&str>,
        subtitle_track_id: Option<&str>,
    ) {
        self.continuation
            .record_tracks(audio_language, subtitle_language, subtitle_track_id);
    }

    /// Position and track selection context preserved across failover replacements.
    pub fn continuation(&self) -> &PlaybackContinuation {
        &self.continuation
    }

    /// Prepare the initial resolve once. Only explicit Cache & Play may reserve media.
    pub fn resolve_playback(
        &mut self,
        choice: StreamChoice<'_>,
        bypass_discovery_cache: bool,
    ) -> Result<ResolvePlaybackRequest, ClientCoreError> {
        if !matches!(self.state, State::New) {
            return Err(InvalidPlayback);
        }
        let id = match choice {
            StreamChoice::AutoBest => None,
            StreamChoice::Preferred(id) | StreamChoice::CacheAndPlay(id) => {
                if id.trim().is_empty() {
                    return Err(InvalidPlayback);
                }
                Some(id.to_owned())
            }
        };
        let mut request = self.target.resolve_request(id.clone());
        request.acquire_uncached = matches!(choice, StreamChoice::CacheAndPlay(_));
        request.bypass_discovery_cache = bypass_discovery_cache;
        self.state = State::Resolving {
            acquire: id.filter(|_| request.acquire_uncached),
        };
        Ok(request)
    }

    /// Prepare one retry for the current player's session. Duplicate or stale
    /// callbacks cannot skip a candidate. Core adds the failed option itself.
    /// On exhaustion, release the last session via [`Self::stop_playback_session`].
    pub fn report_playback_failure_and_failover(
        &mut self,
        failed_session_id: &str,
        reason: PlaybackFailureReason,
    ) -> Result<ReportPlaybackFailureRequest, ClientCoreError> {
        let State::Playing { session, option } = &self.state else {
            return Err(InvalidPlayback);
        };
        if failed_session_id != session || reason == PlaybackFailureReason::Unspecified {
            return Err(InvalidPlayback);
        }
        if self.excluded.len() >= usize::from(self.max_failovers) {
            return Err(ClientCoreError::FailoverExhausted);
        }
        let request = ReportPlaybackFailureRequest {
            profile_id: self.target.0.profile_id.clone(),
            playback_session_id: session.clone(),
            reason: reason.into(),
            exclude_option_ids: self.excluded.clone(),
            ..Default::default()
        };
        self.excluded.push(option.clone());
        self.state = State::Replacing {
            session: session.clone(),
        };
        Ok(request)
    }

    /// Complete a ReportPlaybackFailure that returned FAILED_PRECONDITION.
    /// The server has already released the old session.
    pub fn no_replacement(&mut self) -> Result<(), ClientCoreError> {
        if !matches!(self.state, State::Replacing { .. }) {
            return Err(InvalidPlayback);
        }
        self.state = State::Ended;
        Ok(())
    }

    /// Earliest permitted retry and reservation expiry, both UTC.
    pub fn poll_window(&self) -> Option<(OffsetDateTime, OffsetDateTime)> {
        match &self.state {
            State::Pending(r) => Some((r.next_poll_at, r.expires_at)),
            _ => None,
        }
    }

    /// Poll once after the minimum delay. Reuse the original option and
    /// device, with a poll handle and without a new acquisition request.
    pub fn poll_cache_progress(
        &mut self,
        now: OffsetDateTime,
    ) -> Result<ResolvePlaybackRequest, ClientCoreError> {
        let State::Pending(reservation) = &self.state else {
            return Err(InvalidPlayback);
        };
        if now >= reservation.expires_at {
            return Err(ClientCoreError::AcquisitionExpired);
        }
        if now < reservation.next_poll_at {
            return Err(ClientCoreError::PollTooSoon);
        }
        let mut request = self
            .target
            .resolve_request(Some(reservation.option_id.clone()));
        request.acquisition_session_id = Some(reservation.handle.clone());
        if let State::Pending(r) = std::mem::replace(&mut self.state, State::Ended) {
            self.state = State::Polling(r);
        }
        Ok(request)
    }

    /// Resume scheduling after a transient poll error. The next poll honors
    /// the same delay, expiry and handle. Never retry the initial acquisition.
    pub fn poll_failed(&mut self, now: OffsetDateTime) -> Result<(), ClientCoreError> {
        let State::Polling(r) = &mut self.state else {
            return Err(InvalidPlayback);
        };
        r.next_poll_at = now.checked_add(r.retry_after).ok_or(InvalidPlayback)?;
        if let State::Polling(r) = std::mem::replace(&mut self.state, State::Ended) {
            self.state = State::Pending(r);
        }
        Ok(())
    }

    /// Consume a successful ResolvePlayback response or the nested playback
    /// of a ReportPlaybackFailure response. Inspect the original response for
    /// the stream descriptor, optional percentage and track metadata.
    pub fn accept_playback(
        &mut self,
        playback: &ResolvePlaybackResponse,
        now: OffsetDateTime,
    ) -> Result<(), ClientCoreError> {
        if !matches!(
            self.state,
            State::Resolving { .. } | State::Polling(_) | State::Replacing { .. }
        ) {
            return Err(InvalidPlayback);
        }
        let result = self.apply(playback, now);
        // A malformed success can still carry a newly allocated resource.
        // Keep its handle for teardown but never hand it to the player.
        if result.is_err() {
            let handle = playback
                .primary_stream
                .as_option()
                .map(|s| &s.session_id)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    playback
                        .acquisition_session_id
                        .as_ref()
                        .filter(|s| !s.trim().is_empty())
                });
            if let Some(id) = handle {
                self.state = State::Cleanup(id.clone());
            }
        }
        result
    }

    fn apply(
        &mut self,
        playback: &ResolvePlaybackResponse,
        now: OffsetDateTime,
    ) -> Result<(), ClientCoreError> {
        let acquiring = match &self.state {
            State::Resolving { acquire } => acquire.as_deref(),
            State::Polling(r) => Some(r.option_id.as_str()),
            State::Replacing { .. } => None,
            _ => return Err(InvalidPlayback),
        };
        if let Some(progress) = playback.cache_progress.as_option() {
            let option = acquiring.ok_or(InvalidPlayback)?;
            if progress.progress_percent.is_some_and(|n| n > 100)
                || (!playback.selected_option_id.is_empty()
                    && playback.selected_option_id != option)
            {
                return Err(InvalidPlayback);
            }
            match progress.state.as_known() {
                Some(CacheState::Queued | CacheState::Caching) => {
                    let handle = playback
                        .acquisition_session_id
                        .as_ref()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or(InvalidPlayback)?;
                    let expires_at = proto_timestamp_to_offset_datetime(
                        playback
                            .acquisition_expires_at
                            .as_option()
                            .ok_or(InvalidPlayback)?,
                    )?;
                    if playback.primary_stream.is_set() || progress.retry_after_seconds == 0 {
                        return Err(InvalidPlayback);
                    }
                    if expires_at <= now {
                        return Err(ClientCoreError::AcquisitionExpired);
                    }
                    let retry_after = Duration::seconds(i64::from(progress.retry_after_seconds));
                    self.state = State::Pending(Reservation {
                        option_id: option.to_owned(),
                        handle: handle.clone(),
                        expires_at,
                        next_poll_at: now.checked_add(retry_after).ok_or(InvalidPlayback)?,
                        retry_after,
                    });
                    return Ok(());
                }
                Some(CacheState::Failed | CacheState::Ready)
                    if progress.retry_after_seconds == 0 => {}
                _ => return Err(InvalidPlayback),
            }
        } else if acquiring.is_some() {
            return Err(InvalidPlayback);
        }
        if playback.acquisition_session_id.is_some() || playback.acquisition_expires_at.is_set() {
            return Err(InvalidPlayback);
        }
        if playback.cache_progress.state.as_known() == Some(CacheState::Failed) {
            if playback.primary_stream.is_set() {
                return Err(InvalidPlayback);
            }
            self.state = State::Ended;
            return Ok(());
        }
        let stream = playback.primary_stream.as_option().ok_or(InvalidPlayback)?;
        if stream.session_id.trim().is_empty()
            || stream.stream_url.trim().is_empty()
            || playback.selected_option_id.trim().is_empty()
            || self.excluded.contains(&playback.selected_option_id)
            || matches!(&self.state, State::Replacing { session } if *session == stream.session_id)
        {
            return Err(InvalidPlayback);
        }
        self.state = State::Playing {
            session: stream.session_id.clone(),
            option: playback.selected_option_id.clone(),
        };
        Ok(())
    }

    #[cfg(feature = "native-http")]
    pub(crate) fn retain_stop(&mut self, session: String) {
        self.state = State::Cleanup(session);
    }

    /// Prepare a stop for the live stream or a cancellation for a reservation.
    /// On transport failure retain the returned request for cleanup.
    pub fn stop_playback_session(&mut self) -> Option<StopPlaybackSessionRequest> {
        let playback_session_id = match std::mem::replace(&mut self.state, State::Ended) {
            State::Pending(r) | State::Polling(r) => r.handle,
            State::Playing { session, .. }
            | State::Replacing { session }
            | State::Cleanup(session) => session,
            _ => return None,
        };
        Some(StopPlaybackSessionRequest {
            profile_id: self.target.0.profile_id.clone(),
            playback_session_id,
            ..Default::default()
        })
    }
}
