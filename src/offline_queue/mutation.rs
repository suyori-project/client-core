//! Portable queue payloads and library updates.
use serde::{Deserialize, Serialize};
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::buffa_types::google::protobuf::FieldMask;
use suyori_contracts::suyori::api::v1::{
    MarkEpisodeWatchedRequest, ReportPlaybackProgressRequest, UpdateLibraryEntryRequest,
};
use suyori_contracts::suyori::common::v1::WatchStatus;
use time::OffsetDateTime;

/// Portable watch-status representation for serializable offline library updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfflineWatchStatus {
    /// Currently watching.
    Watching,
    /// Rewatching a previously completed title.
    Rewatching,
    /// Temporarily paused.
    Paused,
    /// Completed.
    Completed,
    /// Planned for later viewing.
    PlanToWatch,
    /// Dropped.
    Dropped,
}

impl OfflineWatchStatus {
    /// Convert into the canonical Protobuf [`WatchStatus`] enum.
    pub const fn into_proto(self) -> WatchStatus {
        match self {
            Self::Watching => WatchStatus::WATCH_STATUS_WATCHING,
            Self::Rewatching => WatchStatus::WATCH_STATUS_REWATCHING,
            Self::Paused => WatchStatus::WATCH_STATUS_PAUSED,
            Self::Completed => WatchStatus::WATCH_STATUS_COMPLETED,
            Self::PlanToWatch => WatchStatus::WATCH_STATUS_PLAN_TO_WATCH,
            Self::Dropped => WatchStatus::WATCH_STATUS_DROPPED,
        }
    }
}

/// Episode watch progress mutation coalesced by `(profile_id, canonical_media_id, canonical_episode_id)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodeProgressMutation {
    /// Target user profile identifier.
    pub profile_id: String,
    /// Canonical UUIDv7 media identifier.
    pub canonical_media_id: String,
    /// Canonical UUIDv7 episode identifier, or empty for a standalone movie.
    pub canonical_episode_id: String,
    /// Whether the episode should be marked watched.
    pub watched: bool,
    /// Optional playback position in seconds.
    pub position_seconds: Option<f64>,
    /// Optional media duration in seconds.
    pub duration_seconds: Option<f64>,
    /// Whether playback was paused when this update was captured.
    #[serde(default)]
    pub paused: bool,
    /// Optional client playback session identifier.
    #[serde(default)]
    pub playback_session_id: Option<String>,
}

impl EpisodeProgressMutation {
    pub(super) fn validate(&self) -> Result<(), crate::ClientCoreError> {
        if self.profile_id.trim().is_empty()
            || self.canonical_media_id.trim().is_empty()
            || [self.position_seconds, self.duration_seconds]
                .into_iter()
                .flatten()
                .any(|n| !n.is_finite() || n < 0.0)
            || (self.canonical_episode_id.is_empty()
                && (self.position_seconds.is_none() || self.duration_seconds.is_none()))
        {
            return Err(crate::ClientCoreError::InvalidMutation);
        }
        Ok(())
    }

    /// Convert this mutation into a `LibraryService.MarkEpisodeWatched` request using the provided
    /// `idempotency_key`.
    pub fn to_mark_episode_watched_request(
        &self,
        idempotency_key: impl Into<String>,
    ) -> MarkEpisodeWatchedRequest {
        MarkEpisodeWatchedRequest {
            profile_id: self.profile_id.clone(),
            canonical_media_id: self.canonical_media_id.clone(),
            canonical_episode_id: self.canonical_episode_id.clone(),
            watched: self.watched,
            position_seconds: self.position_seconds,
            duration_seconds: self.duration_seconds,
            idempotency_key: idempotency_key.into(),
            ..Default::default()
        }
    }

    /// Convert this mutation into a `PlaybackService.ReportPlaybackProgress` request if playback
    /// position and duration are both present.
    pub fn to_report_playback_progress_request(&self) -> Option<ReportPlaybackProgressRequest> {
        let position_seconds = self.position_seconds?;
        let duration_seconds = self.duration_seconds?;
        Some(ReportPlaybackProgressRequest {
            profile_id: self.profile_id.clone(),
            canonical_media_id: self.canonical_media_id.clone(),
            canonical_episode_id: (!self.canonical_episode_id.is_empty())
                .then(|| self.canonical_episode_id.clone()),
            position_seconds,
            duration_seconds,
            paused: self.paused,
            playback_session_id: self.playback_session_id.clone().unwrap_or_default(),
            ..Default::default()
        })
    }
}

/// Library entry metadata mutation coalesced by `(profile_id, canonical_media_id)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryUpdateMutation {
    /// Target user profile identifier.
    pub profile_id: String,
    /// Canonical UUIDv7 media identifier.
    pub canonical_media_id: String,
    /// Optional updated watch status.
    pub status: Option<OfflineWatchStatus>,
    /// Optional updated 0..=100 normalized score.
    pub score_normalized: Option<u32>,
    /// Optional updated rewatch counter.
    pub rewatch_count: Option<u32>,
    /// Optional updated user notes.
    pub notes: Option<String>,
    /// Optional updated privacy toggle.
    pub is_private: Option<bool>,
    /// Optional replacement custom lists (when `Some`, replaces prior lists).
    pub custom_lists: Option<Vec<String>>,
}

impl LibraryUpdateMutation {
    /// Convert this mutation into a `LibraryService.UpdateLibraryEntry` request using the provided
    /// `idempotency_key`.
    pub fn to_update_library_entry_request(
        &self,
        idempotency_key: impl Into<String>,
    ) -> UpdateLibraryEntryRequest {
        let paths = [
            ("status", self.status.is_some()),
            ("score_normalized", self.score_normalized.is_some()),
            ("rewatch_count", self.rewatch_count.is_some()),
            ("notes", self.notes.is_some()),
            ("is_private", self.is_private.is_some()),
            ("custom_lists", self.custom_lists.is_some()),
        ]
        .into_iter()
        .filter(|(_, present)| *present)
        .map(|(name, _)| name.to_owned())
        .collect();
        UpdateLibraryEntryRequest {
            update_mask: MessageField::some(FieldMask {
                paths,
                ..Default::default()
            }),
            profile_id: self.profile_id.clone(),
            canonical_media_id: self.canonical_media_id.clone(),
            status: self.status.map(|s| EnumValue::from(s.into_proto())),
            score_normalized: self.score_normalized,
            rewatch_count: self.rewatch_count,
            notes: self.notes.clone(),
            is_private: self.is_private,
            custom_lists: self.custom_lists.clone().unwrap_or_default(),
            idempotency_key: idempotency_key.into(),
            ..Default::default()
        }
    }
}

/// Payload stored in a [`QueuedMutation`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OfflineMutation {
    /// Episode playback progress or watched-state update.
    EpisodeProgress(EpisodeProgressMutation),
    /// Title-level library entry update.
    LibraryUpdate(LibraryUpdateMutation),
}

/// A single queued offline mutation with idempotency and retry metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuedMutation {
    /// UUIDv7 idempotency key sent on every retry of this mutation state.
    pub idempotency_key: String,
    /// UTC timestamp when the entry was first enqueued.
    #[serde(with = "time::serde::rfc3339")]
    pub enqueued_at: OffsetDateTime,
    /// UTC timestamp of the most recent coalesced update.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Number of failed delivery attempts since the last payload update.
    pub attempts: u32,
    /// Earliest UTC timestamp when this entry is eligible for retry (`None` means immediately).
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub next_retry_at: Option<OffsetDateTime>,
    /// Diagnostic message from the last failed attempt.
    #[serde(default)]
    pub last_error: Option<String>,
    /// Typed mutation payload.
    pub payload: OfflineMutation,
}
