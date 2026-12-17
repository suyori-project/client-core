//! Persistent-friendly offline progress and library mutation queue.
//!
//! [`OfflineProgressQueue`] lets Web, Desktop, and Android clients record episode watch progress
//! and library updates while offline, coalesce repeated updates to the same episode or title into
//! a single latest state, persist the queue as JSON, and replay mutations idempotently with
//! UUIDv7 `idempotency_key` values and capped exponential backoff.

use std::collections::VecDeque;
use std::future::Future;

use serde::{Deserialize, Serialize};
use suyori_contracts::buffa::EnumValue;
use suyori_contracts::suyori::api::v1::{
    MarkEpisodeWatchedRequest, ReportPlaybackProgressRequest, UpdateLibraryEntryRequest,
};
use suyori_contracts::suyori::common::v1::WatchStatus;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::ClientCoreError;

const DEFAULT_BASE_BACKOFF_SECONDS: i64 = 2;
const DEFAULT_MAX_BACKOFF_SECONDS: i64 = 300;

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
    /// Canonical UUIDv7 episode identifier.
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
            canonical_episode_id: Some(self.canonical_episode_id.clone()),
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
        UpdateLibraryEntryRequest {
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

/// Exponential retry backoff policy for [`OfflineProgressQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackoffPolicy {
    /// Initial retry delay in seconds after the first failure.
    pub base_delay_seconds: i64,
    /// Maximum capped retry delay in seconds.
    pub max_delay_seconds: i64,
    /// Optional maximum number of attempts before the entry is dead-lettered/dropped.
    pub max_attempts: Option<u32>,
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self {
            base_delay_seconds: DEFAULT_BASE_BACKOFF_SECONDS,
            max_delay_seconds: DEFAULT_MAX_BACKOFF_SECONDS,
            max_attempts: None,
        }
    }
}

impl BackoffPolicy {
    /// Compute the capped exponential delay for a 1-based failed `attempt` count.
    pub fn delay_for_attempt(&self, attempt: u32) -> Duration {
        let base = self.base_delay_seconds.max(1);
        let max_delay = self.max_delay_seconds.max(base);
        let shift = attempt.saturating_sub(1).min(30);
        let factor = 1_i64.checked_shl(shift).unwrap_or(i64::MAX);
        let secs = base.saturating_mul(factor).min(max_delay);
        Duration::seconds(secs)
    }
}

/// Outcome returned when recording a delivery failure for a queued mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryOutcome {
    /// Entry remains queued and will be retried at `next_retry_at`.
    Scheduled {
        /// Total failed delivery attempts so far.
        attempts: u32,
        /// Next UTC timestamp when the mutation becomes eligible for replay.
        next_retry_at: OffsetDateTime,
    },
    /// Entry exceeded `max_attempts` and was removed from the queue.
    Exhausted {
        /// Total failed delivery attempts before removal.
        attempts: u32,
    },
}

/// Disposition returned by a caller-provided replay callback in [`OfflineProgressQueue::flush_with`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainAction {
    /// Server accepted the mutation; remove it from the queue.
    Ack,
    /// Transient failure; keep the mutation with the same `idempotency_key` and apply backoff.
    Retry(String),
    /// Permanent unrecoverable rejection (e.g. invalid canonical ID); remove from queue.
    Drop(String),
}

/// Summary returned by [`OfflineProgressQueue::flush_with`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrainReport {
    /// Number of mutations acknowledged and removed.
    pub acknowledged: usize,
    /// Number of mutations rescheduled for retry with backoff.
    pub retried: usize,
    /// Number of mutations dropped permanently or exhausted.
    pub dropped: usize,
}

/// Serializable, ordered offline mutation queue with coalescing and retry backoff.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OfflineProgressQueue {
    items: VecDeque<QueuedMutation>,
    #[serde(default)]
    backoff: BackoffPolicy,
    #[serde(default)]
    max_capacity: Option<usize>,
}

impl OfflineProgressQueue {
    /// Create an empty queue with default exponential backoff (`2s` base, `300s` cap).
    pub fn new() -> Self {
        Self::default()
    }

    /// Override the exponential retry backoff policy.
    pub fn with_backoff_policy(mut self, backoff: BackoffPolicy) -> Self {
        self.backoff = backoff;
        self
    }

    /// Configure an optional upper bound on distinct pending entries in the queue.
    pub fn with_max_capacity(mut self, max_capacity: usize) -> Self {
        self.max_capacity = Some(max_capacity);
        self
    }

    /// Serialize the queue into a portable JSON string for local persistence.
    pub fn to_json(&self) -> Result<String, ClientCoreError> {
        Ok(serde_json::to_string(self)?)
    }

    /// Restore a previously persisted queue from JSON.
    pub fn from_json(raw: &str) -> Result<Self, ClientCoreError> {
        Ok(serde_json::from_str(raw)?)
    }

    /// Return the number of pending mutations in the queue.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Return `true` when no mutations are pending.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Iterate over all queued mutations in FIFO order.
    pub fn iter(&self) -> impl Iterator<Item = &QueuedMutation> {
        self.items.iter()
    }

    /// Enqueue or coalesce an episode watch progress mutation.
    ///
    /// Repeated updates for the same `(profile_id, canonical_media_id, canonical_episode_id)` are
    /// coalesced in place into a single entry and assigned a fresh UUIDv7 `idempotency_key` so
    /// superseded states are never deduplicated away on the server. Returns the active
    /// `idempotency_key`.
    pub fn enqueue_episode_progress(
        &mut self,
        mutation: EpisodeProgressMutation,
        now: OffsetDateTime,
    ) -> Result<String, ClientCoreError> {
        if let Some(existing) = self.items.iter_mut().find(|entry| {
            matches!(
                &entry.payload,
                OfflineMutation::EpisodeProgress(prev)
                    if prev.profile_id == mutation.profile_id
                        && prev.canonical_media_id == mutation.canonical_media_id
                        && prev.canonical_episode_id == mutation.canonical_episode_id
            )
        }) {
            let new_key = Uuid::now_v7().to_string();
            existing.idempotency_key = new_key.clone();
            existing.updated_at = now;
            existing.attempts = 0;
            existing.next_retry_at = None;
            existing.last_error = None;
            existing.payload = OfflineMutation::EpisodeProgress(mutation);
            return Ok(new_key);
        }

        self.ensure_capacity()?;
        let key = Uuid::now_v7().to_string();
        self.items.push_back(QueuedMutation {
            idempotency_key: key.clone(),
            enqueued_at: now,
            updated_at: now,
            attempts: 0,
            next_retry_at: None,
            last_error: None,
            payload: OfflineMutation::EpisodeProgress(mutation),
        });
        Ok(key)
    }

    /// Enqueue or coalesce a title-level library entry update.
    ///
    /// Repeated updates for the same `(profile_id, canonical_media_id)` merge optional fields
    /// (new `Some(...)` values override older fields while preserving prior `Some(...)` fields
    /// omitted from the newer update) and mint a fresh UUIDv7 `idempotency_key`.
    pub fn enqueue_library_update(
        &mut self,
        mutation: LibraryUpdateMutation,
        now: OffsetDateTime,
    ) -> Result<String, ClientCoreError> {
        if let Some(existing) = self.items.iter_mut().find(|entry| {
            matches!(
                &entry.payload,
                OfflineMutation::LibraryUpdate(prev)
                    if prev.profile_id == mutation.profile_id
                        && prev.canonical_media_id == mutation.canonical_media_id
            )
        }) {
            if let OfflineMutation::LibraryUpdate(prev) = &mut existing.payload {
                if mutation.status.is_some() {
                    prev.status = mutation.status;
                }
                if mutation.score_normalized.is_some() {
                    prev.score_normalized = mutation.score_normalized;
                }
                if mutation.rewatch_count.is_some() {
                    prev.rewatch_count = mutation.rewatch_count;
                }
                if mutation.notes.is_some() {
                    prev.notes = mutation.notes;
                }
                if mutation.is_private.is_some() {
                    prev.is_private = mutation.is_private;
                }
                if mutation.custom_lists.is_some() {
                    prev.custom_lists = mutation.custom_lists;
                }
            }
            let new_key = Uuid::now_v7().to_string();
            existing.idempotency_key = new_key.clone();
            existing.updated_at = now;
            existing.attempts = 0;
            existing.next_retry_at = None;
            existing.last_error = None;
            return Ok(new_key);
        }

        self.ensure_capacity()?;
        let key = Uuid::now_v7().to_string();
        self.items.push_back(QueuedMutation {
            idempotency_key: key.clone(),
            enqueued_at: now,
            updated_at: now,
            attempts: 0,
            next_retry_at: None,
            last_error: None,
            payload: OfflineMutation::LibraryUpdate(mutation),
        });
        Ok(key)
    }

    /// Return all pending entries ready to send at `now`, preserving FIFO order.
    pub fn ready_items(&self, now: OffsetDateTime) -> Vec<&QueuedMutation> {
        self.items
            .iter()
            .filter(|item| item.next_retry_at.is_none_or(|retry_at| retry_at <= now))
            .collect()
    }

    /// Peek at the next pending entry ready to send at `now`.
    pub fn next_ready(&self, now: OffsetDateTime) -> Option<&QueuedMutation> {
        self.items
            .iter()
            .find(|item| item.next_retry_at.is_none_or(|retry_at| retry_at <= now))
    }

    /// Acknowledge and remove a mutation by its `idempotency_key`.
    ///
    /// Returns `true` if a matching entry existed and was removed.
    pub fn ack(&mut self, idempotency_key: &str) -> bool {
        if let Some(idx) = self
            .items
            .iter()
            .position(|item| item.idempotency_key == idempotency_key)
        {
            self.items.remove(idx);
            true
        } else {
            false
        }
    }

    /// Record a failed delivery attempt for `idempotency_key`, keeping the same `idempotency_key`
    /// intact for idempotent retry and scheduling exponential backoff.
    pub fn record_failure(
        &mut self,
        idempotency_key: &str,
        now: OffsetDateTime,
        error: impl Into<String>,
    ) -> Option<RetryOutcome> {
        let idx = self
            .items
            .iter()
            .position(|item| item.idempotency_key == idempotency_key)?;
        let attempts = self.items[idx].attempts.saturating_add(1);
        if let Some(max_attempts) = self.backoff.max_attempts
            && attempts >= max_attempts
        {
            self.items.remove(idx);
            return Some(RetryOutcome::Exhausted { attempts });
        }

        let delay = self.backoff.delay_for_attempt(attempts);
        let next_retry_at = now + delay;
        let item = &mut self.items[idx];
        item.attempts = attempts;
        item.next_retry_at = Some(next_retry_at);
        item.last_error = Some(error.into());
        Some(RetryOutcome::Scheduled {
            attempts,
            next_retry_at,
        })
    }

    /// Replay every ready mutation in FIFO order using an asynchronous delivery callback.
    ///
    /// Works identically with or without the `native-http` feature enabled.
    pub async fn flush_with<F, Fut>(&mut self, now: OffsetDateTime, mut send: F) -> DrainReport
    where
        F: FnMut(QueuedMutation) -> Fut,
        Fut: Future<Output = DrainAction>,
    {
        let ready: Vec<QueuedMutation> = self.ready_items(now).into_iter().cloned().collect();
        let mut report = DrainReport::default();

        for item in ready {
            let key = item.idempotency_key.clone();
            match send(item).await {
                DrainAction::Ack => {
                    if self.ack(&key) {
                        report.acknowledged += 1;
                    }
                }
                DrainAction::Retry(reason) => match self.record_failure(&key, now, reason) {
                    Some(RetryOutcome::Scheduled { .. }) => report.retried += 1,
                    Some(RetryOutcome::Exhausted { .. }) => report.dropped += 1,
                    None => {}
                },
                DrainAction::Drop(_reason) => {
                    if self.ack(&key) {
                        report.dropped += 1;
                    }
                }
            }
        }

        report
    }

    fn ensure_capacity(&self) -> Result<(), ClientCoreError> {
        if let Some(capacity) = self.max_capacity
            && self.items.len() >= capacity
        {
            return Err(ClientCoreError::QueueFull { capacity });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_time(offset_secs: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_800_000_000 + offset_secs).expect("valid timestamp")
    }

    #[test]
    fn coalesces_repeated_episode_progress_updates_and_rotates_uuidv7_key() {
        let mut queue = OfflineProgressQueue::new();
        let t0 = sample_time(0);
        let t1 = sample_time(30);

        let key1 = queue
            .enqueue_episode_progress(
                EpisodeProgressMutation {
                    profile_id: "prof-1".to_owned(),
                    canonical_media_id: "media-1".to_owned(),
                    canonical_episode_id: "ep-1".to_owned(),
                    watched: false,
                    position_seconds: Some(120.0),
                    duration_seconds: Some(1440.0),
                    paused: false,
                    playback_session_id: Some("sess-1".to_owned()),
                },
                t0,
            )
            .expect("enqueue first");

        let key2 = queue
            .enqueue_episode_progress(
                EpisodeProgressMutation {
                    profile_id: "prof-1".to_owned(),
                    canonical_media_id: "media-1".to_owned(),
                    canonical_episode_id: "ep-1".to_owned(),
                    watched: true,
                    position_seconds: Some(1380.0),
                    duration_seconds: Some(1440.0),
                    paused: true,
                    playback_session_id: Some("sess-1".to_owned()),
                },
                t1,
            )
            .expect("coalesce second");

        assert_eq!(queue.len(), 1);
        assert_ne!(key1, key2);
        let parsed_uuid = Uuid::parse_str(&key2).expect("valid uuid");
        assert_eq!(parsed_uuid.get_version_num(), 7);

        let item = queue.next_ready(t1).expect("item ready");
        assert_eq!(item.idempotency_key, key2);
        assert_eq!(item.enqueued_at, t0);
        assert_eq!(item.updated_at, t1);
        match &item.payload {
            OfflineMutation::EpisodeProgress(p) => {
                assert!(p.watched);
                assert_eq!(p.position_seconds, Some(1380.0));
                let req = p.to_mark_episode_watched_request(&item.idempotency_key);
                assert_eq!(req.idempotency_key, key2);
                assert!(req.watched);
            }
            OfflineMutation::LibraryUpdate(_) => panic!("expected episode progress"),
        }
    }

    #[test]
    fn preserves_distinct_episodes_in_order_and_merges_library_updates() {
        let mut queue = OfflineProgressQueue::new();
        let t0 = sample_time(0);

        let k_ep1 = queue
            .enqueue_episode_progress(
                EpisodeProgressMutation {
                    profile_id: "prof-1".to_owned(),
                    canonical_media_id: "media-1".to_owned(),
                    canonical_episode_id: "ep-1".to_owned(),
                    watched: true,
                    position_seconds: None,
                    duration_seconds: None,
                    paused: false,
                    playback_session_id: None,
                },
                t0,
            )
            .expect("ep1");

        let k_ep2 = queue
            .enqueue_episode_progress(
                EpisodeProgressMutation {
                    profile_id: "prof-1".to_owned(),
                    canonical_media_id: "media-1".to_owned(),
                    canonical_episode_id: "ep-2".to_owned(),
                    watched: false,
                    position_seconds: Some(60.0),
                    duration_seconds: Some(1440.0),
                    paused: true,
                    playback_session_id: None,
                },
                t0,
            )
            .expect("ep2");

        let _k_lib1 = queue
            .enqueue_library_update(
                LibraryUpdateMutation {
                    profile_id: "prof-1".to_owned(),
                    canonical_media_id: "media-1".to_owned(),
                    status: Some(OfflineWatchStatus::Watching),
                    score_normalized: None,
                    rewatch_count: None,
                    notes: None,
                    is_private: None,
                    custom_lists: None,
                },
                t0,
            )
            .expect("lib1");

        let k_lib2 = queue
            .enqueue_library_update(
                LibraryUpdateMutation {
                    profile_id: "prof-1".to_owned(),
                    canonical_media_id: "media-1".to_owned(),
                    status: None,
                    score_normalized: Some(90),
                    rewatch_count: None,
                    notes: Some("great pacing".to_owned()),
                    is_private: None,
                    custom_lists: None,
                },
                sample_time(5),
            )
            .expect("lib2");

        assert_eq!(queue.len(), 3);
        let keys: Vec<&str> = queue
            .ready_items(sample_time(10))
            .into_iter()
            .map(|i| i.idempotency_key.as_str())
            .collect();
        assert_eq!(keys, vec![k_ep1.as_str(), k_ep2.as_str(), k_lib2.as_str()]);

        if let OfflineMutation::LibraryUpdate(merged) = &queue.iter().nth(2).expect("3rd").payload {
            assert_eq!(merged.status, Some(OfflineWatchStatus::Watching));
            assert_eq!(merged.score_normalized, Some(90));
            assert_eq!(merged.notes.as_deref(), Some("great pacing"));
        } else {
            panic!("expected library update");
        }
    }

    #[test]
    fn retry_backoff_and_json_persistence_roundtrip() {
        let mut queue = OfflineProgressQueue::new().with_backoff_policy(BackoffPolicy {
            base_delay_seconds: 5,
            max_delay_seconds: 20,
            max_attempts: Some(3),
        });
        let t0 = sample_time(0);

        let key = queue
            .enqueue_episode_progress(
                EpisodeProgressMutation {
                    profile_id: "prof-1".to_owned(),
                    canonical_media_id: "media-1".to_owned(),
                    canonical_episode_id: "ep-1".to_owned(),
                    watched: true,
                    position_seconds: Some(1400.0),
                    duration_seconds: Some(1440.0),
                    paused: false,
                    playback_session_id: None,
                },
                t0,
            )
            .expect("enqueue");

        // Attempt 1 fails -> backoff 5s (same idempotency key preserved!)
        let r1 = queue
            .record_failure(&key, t0, "network timeout")
            .expect("record failure 1");
        assert_eq!(
            r1,
            RetryOutcome::Scheduled {
                attempts: 1,
                next_retry_at: sample_time(5),
            }
        );
        assert!(queue.next_ready(sample_time(4)).is_none());
        assert_eq!(
            queue
                .next_ready(sample_time(5))
                .expect("ready at t+5")
                .idempotency_key,
            key
        );

        // Round-trip through JSON persistence.
        let persisted = queue.to_json().expect("serialize");
        let mut restored = OfflineProgressQueue::from_json(&persisted).expect("deserialize");
        assert_eq!(restored, queue);

        // Attempt 2 fails -> backoff 10s.
        let r2 = restored
            .record_failure(&key, sample_time(5), "503 unavailable")
            .expect("record failure 2");
        assert_eq!(
            r2,
            RetryOutcome::Scheduled {
                attempts: 2,
                next_retry_at: sample_time(15),
            }
        );

        // Attempt 3 hits max_attempts=3 -> exhausted and dropped.
        let r3 = restored
            .record_failure(&key, sample_time(15), "still failing")
            .expect("record failure 3");
        assert_eq!(r3, RetryOutcome::Exhausted { attempts: 3 });
        assert!(restored.is_empty());
    }

    #[test]
    fn enforces_max_capacity_for_new_entries_while_allowing_coalescing() {
        let mut queue = OfflineProgressQueue::new().with_max_capacity(1);
        let t0 = sample_time(0);

        queue
            .enqueue_episode_progress(
                EpisodeProgressMutation {
                    profile_id: "p1".to_owned(),
                    canonical_media_id: "m1".to_owned(),
                    canonical_episode_id: "e1".to_owned(),
                    watched: false,
                    position_seconds: Some(10.0),
                    duration_seconds: Some(100.0),
                    paused: false,
                    playback_session_id: None,
                },
                t0,
            )
            .expect("first fits");

        // Coalescing same episode still succeeds at capacity!
        queue
            .enqueue_episode_progress(
                EpisodeProgressMutation {
                    profile_id: "p1".to_owned(),
                    canonical_media_id: "m1".to_owned(),
                    canonical_episode_id: "e1".to_owned(),
                    watched: true,
                    position_seconds: Some(95.0),
                    duration_seconds: Some(100.0),
                    paused: true,
                    playback_session_id: None,
                },
                sample_time(10),
            )
            .expect("coalesce at capacity");

        // Distinct episode fails with QueueFull.
        let err = queue
            .enqueue_episode_progress(
                EpisodeProgressMutation {
                    profile_id: "p1".to_owned(),
                    canonical_media_id: "m1".to_owned(),
                    canonical_episode_id: "e2".to_owned(),
                    watched: false,
                    position_seconds: Some(5.0),
                    duration_seconds: Some(100.0),
                    paused: false,
                    playback_session_id: None,
                },
                sample_time(11),
            )
            .expect_err("second distinct entry rejected");
        assert!(matches!(err, ClientCoreError::QueueFull { capacity: 1 }));
    }
}
