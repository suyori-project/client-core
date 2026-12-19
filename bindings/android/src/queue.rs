//! Idempotent offline playback replay over a Kotlin-owned transport.

use std::sync::{Arc, Mutex, MutexGuard};

use client::offline_queue::{
    DrainAction, EpisodeProgressMutation, OfflineProgressQueue, QueuedMutation, Replay,
};
use client::suyori_contracts::connectrpc::ErrorCode;
use time::OffsetDateTime;

use super::BridgeError;

/// A ready-to-send Connect JSON request.
#[derive(uniffi::Record)]
pub struct ReplayRequest {
    /// Pass this key to complete after the RPC.
    pub idempotency_key: String,
    /// Absolute path relative to the configured API origin.
    pub procedure: String,
    /// Protobuf JSON payload including the idempotency key.
    pub body_json: String,
}

impl TryFrom<&QueuedMutation> for ReplayRequest {
    type Error = BridgeError;

    fn try_from(item: &QueuedMutation) -> Result<Self, Self::Error> {
        let (procedure, body) = match item.request().map_err(|_| BridgeError::Queue)? {
            Replay::Progress(r) => (
                "/suyori.api.v1.PlaybackService/ReportPlaybackProgress",
                serde_json::to_string(&r),
            ),
            Replay::Watched(r) => (
                "/suyori.api.v1.LibraryService/MarkEpisodeWatched",
                serde_json::to_string(&r),
            ),
            Replay::Library(r) => (
                "/suyori.api.v1.LibraryService/UpdateLibraryEntry",
                serde_json::to_string(&r),
            ),
        };
        Ok(Self {
            idempotency_key: item.idempotency_key.clone(),
            procedure: procedure.to_owned(),
            body_json: body.map_err(|_| BridgeError::Queue)?,
        })
    }
}

/// A queue for exactly one endpoint, user and profile.
#[derive(uniffi::Object)]
pub struct OfflineQueue(Mutex<OfflineProgressQueue>);

impl OfflineQueue {
    fn queue(&self) -> Result<MutexGuard<'_, OfflineProgressQueue>, BridgeError> {
        self.0.lock().map_err(|_| BridgeError::Queue)
    }
}

#[uniffi::export]
impl OfflineQueue {
    /// Restore a protected snapshot, or start empty when absent.
    #[uniffi::constructor]
    pub fn new(snapshot: Option<String>) -> Result<Arc<Self>, BridgeError> {
        let queue = match snapshot {
            None => OfflineProgressQueue::new(),
            Some(s) => OfflineProgressQueue::from_json(&s).map_err(|_| BridgeError::Queue)?,
        };
        Ok(Arc::new(Self(Mutex::new(queue))))
    }

    /// Coalesce the latest known position, assigning a new idempotency key.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_progress(
        &self,
        profile_id: String,
        media_id: String,
        episode_id: String,
        watched: bool,
        position: f64,
        duration: f64,
        paused: bool,
        session_id: String,
    ) -> Result<(), BridgeError> {
        self.queue()?
            .enqueue_episode_progress(
                EpisodeProgressMutation {
                    profile_id,
                    canonical_media_id: media_id,
                    canonical_episode_id: episode_id,
                    watched,
                    position_seconds: Some(position),
                    duration_seconds: Some(duration),
                    paused,
                    playback_session_id: Some(session_id),
                },
                OffsetDateTime::now_utc(),
            )
            .map(|_| ())
            .map_err(|_| BridgeError::Queue)
    }

    /// Number of pending writes, including those waiting for retry.
    pub fn pending_count(&self) -> Result<u32, BridgeError> {
        self.queue()?
            .len()
            .try_into()
            .map_err(|_| BridgeError::Queue)
    }

    /// Serialize pending writes for the application's private profile store.
    pub fn snapshot(&self) -> Result<String, BridgeError> {
        self.queue()?.to_json().map_err(|_| BridgeError::Queue)
    }

    /// Take a copy of eligible writes without holding the lock during networking.
    pub fn ready(&self) -> Result<Vec<ReplayRequest>, BridgeError> {
        self.queue()?
            .ready_items(OffsetDateTime::now_utc())
            .into_iter()
            .map(ReplayRequest::try_from)
            .collect()
    }

    /// Supply an empty code for success or a Connect error code for a failure.
    /// An acknowledgement for a superseded write cannot erase a newer position.
    pub fn complete(&self, idempotency_key: String, code: String) -> Result<(), BridgeError> {
        let mut queue = self.queue()?;
        let result = if code.is_empty() {
            DrainAction::Ack
        } else {
            DrainAction::for_error(code.parse().unwrap_or(ErrorCode::Unknown))
        };
        match result {
            DrainAction::Ack | DrainAction::Drop(_) => {
                queue.ack(&idempotency_key);
            }
            DrainAction::Retry(reason) => {
                queue.record_failure(&idempotency_key, OffsetDateTime::now_utc(), reason);
            }
        }
        Ok(())
    }
}
