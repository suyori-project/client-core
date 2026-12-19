//! Persistent-friendly offline progress and library mutation queue.
//!
//! [`OfflineProgressQueue`] lets desktop and Android clients record episode watch progress
//! and library updates while offline, coalesce repeated updates to the same episode or title into
//! a single latest state, persist the queue as JSON, and replay mutations idempotently with
//! UUIDv7 `idempotency_key` values and capped exponential backoff.

use std::collections::VecDeque;
use std::future::Future;

use serde::{Deserialize, Serialize};

mod mutation;
mod replay;
pub use mutation::*;
pub use replay::*;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::ClientCoreError;

const DEFAULT_BASE_BACKOFF_SECONDS: i64 = 2;
const DEFAULT_MAX_BACKOFF_SECONDS: i64 = 300;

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
        let queue: Self = serde_json::from_str(raw)?;
        let mut keys = std::collections::HashSet::new();
        for item in &queue.items {
            if !keys.insert(&item.idempotency_key) {
                return Err(ClientCoreError::InvalidMutation);
            }
            item.request()?;
        }
        Ok(queue)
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
        mutation.validate()?;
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
        let next_retry_at = now.saturating_add(delay);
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
mod replay_tests;
#[cfg(test)]
mod tests;
