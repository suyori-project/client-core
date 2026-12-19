//! Transport-independent requests shared by Rust and Kotlin replay.

use suyori_contracts::buffa::MessageField;
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::connectrpc::ErrorCode;
use suyori_contracts::suyori::api::v1::{
    MarkEpisodeWatchedRequest, ReportPlaybackProgressRequest, UpdateLibraryEntryRequest,
};

use super::{DrainAction, OfflineMutation, QueuedMutation};
use crate::ClientCoreError;

/// At or above this fraction Core auto-completes a progress report. An explicit
/// unwatched value must survive replay, including a seek directly to credits.
const AUTO_WATCH_RATIO: f64 = 0.85;

/// One typed RPC to send with the authenticated user's credentials.
pub enum Replay {
    /// Carry a playback position without changing watched status.
    Progress(ReportPlaybackProgressRequest),
    /// Set the explicit watched flag, including false for a late seek.
    Watched(MarkEpisodeWatchedRequest),
    /// Apply updates to the user's library entry.
    Library(UpdateLibraryEntryRequest),
}

impl QueuedMutation {
    /// Build a stable replay from the original mutation time and UUIDv7 key.
    /// A fresh request after a disconnect has identical deduplication metadata.
    pub fn request(&self) -> Result<Replay, ClientCoreError> {
        if self.idempotency_key.trim().is_empty() {
            return Err(ClientCoreError::InvalidMutation);
        }
        let stamp = MessageField::some(Timestamp {
            seconds: self.updated_at.unix_timestamp(),
            nanos: self.updated_at.nanosecond().cast_signed(),
            ..Default::default()
        });
        let key = &self.idempotency_key;
        match &self.payload {
            OfflineMutation::LibraryUpdate(update) => {
                Ok(Replay::Library(update.to_update_library_entry_request(key)))
            }
            OfflineMutation::EpisodeProgress(ep) => {
                ep.validate()?;
                // Movies have no episode to mark. Core determines their completion
                // from the reported position and duration.
                if let Some(mut progress) = ep.to_report_playback_progress_request()
                    && (progress.canonical_episode_id.is_none()
                        || (!ep.watched
                            && (progress.duration_seconds == 0.0
                                || progress.position_seconds / progress.duration_seconds
                                    < AUTO_WATCH_RATIO)))
                {
                    progress.idempotency_key = key.clone();
                    progress.recorded_at = stamp;
                    return Ok(Replay::Progress(progress));
                }
                let mut watched = ep.to_mark_episode_watched_request(key);
                watched.watched_at = stamp;
                Ok(Replay::Watched(watched))
            }
        }
    }
}

impl DrainAction {
    /// Classify a Connect failure without retaining server text in queue snapshots.
    /// An expired sign-in can be renewed before the next attempt.
    pub fn for_error(code: ErrorCode) -> Self {
        let name = code.as_str().to_owned();
        match code {
            ErrorCode::InvalidArgument
            | ErrorCode::OutOfRange
            | ErrorCode::PermissionDenied
            | ErrorCode::NotFound
            | ErrorCode::AlreadyExists
            | ErrorCode::FailedPrecondition
            | ErrorCode::Unimplemented
            | ErrorCode::DataLoss => Self::Drop(name),
            _ => Self::Retry(name),
        }
    }
}
