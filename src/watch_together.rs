//! Watch Together authoritative clock synchronization and drift-correction controller.
//!
//! [`WatchTogetherClockSync`] projects the authoritative room playback position forward from a
//! server [`WatchTogetherRoom`] snapshot, tracks optional client-to-server clock offset from RTT
//! samples, and recommends whether a local player should stay in sync, apply a gentle playback
//! rate nudge, pause/resume, or execute a hard seek.

use suyori_contracts::suyori::api::v1::WatchTogetherRoom;
use time::{Duration, OffsetDateTime};

use crate::ClientCoreError;
use crate::session::proto_timestamp_to_offset_datetime;

const MIN_ADJUSTED_PLAYBACK_RATE: f64 = 0.25;
const CLOCK_OFFSET_EMA_ALPHA: f64 = 0.25;

/// Thresholds and controller gains governing drift correction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockSyncPolicy {
    /// Absolute drift (seconds) within which no rate adjustment or seek is needed.
    pub deadband_seconds: f64,
    /// Absolute drift (seconds) at or above which a hard seek is issued instead of a rate nudge.
    pub hard_seek_threshold_seconds: f64,
    /// Maximum relative playback-rate nudge fraction (e.g. `0.06` = ±6%).
    pub max_rate_nudge: f64,
    /// Proportional gain converting seconds of drift into a relative rate adjustment.
    pub proportional_gain: f64,
}

impl Default for ClockSyncPolicy {
    fn default() -> Self {
        Self {
            deadband_seconds: 0.15,
            hard_seek_threshold_seconds: 2.0,
            max_rate_nudge: 0.06,
            proportional_gain: 0.10,
        }
    }
}

/// Concrete corrective action recommended to the local player engine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SyncAction {
    /// Local player is within the acceptable deadband; play (or stay paused) at nominal rate.
    InSync {
        /// Nominal room playback rate (`0.0` when paused).
        playback_rate: f64,
    },
    /// Moderate drift detected during playback; adjust playback speed smoothly to converge.
    RateNudge {
        /// Recommended temporary playback rate (`> base_rate` when behind, `< base_rate` when ahead).
        target_rate: f64,
        /// Signed drift (`projected_server_position - local_position`) in seconds.
        drift_seconds: f64,
    },
    /// Large drift detected; seek immediately to the projected authoritative position.
    HardSeek {
        /// Authoritative position in seconds to seek to.
        target_position_seconds: f64,
        /// Nominal playback rate to restore after seeking.
        target_rate: f64,
        /// Whether playback should be running after the seek completes.
        play: bool,
    },
    /// Room is paused while local player is playing or out of position.
    Pause {
        /// Optional exact position to seek to while pausing.
        seek_to_seconds: Option<f64>,
    },
    /// Room is playing while local player is currently paused and within hard-seek bounds.
    Play {
        /// Optional position to seek to before resuming playback.
        seek_to_seconds: Option<f64>,
        /// Nominal room playback rate to apply on resume.
        target_rate: f64,
    },
}

/// Output of evaluating a local player's state against a [`WatchTogetherRoom`] snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyncDecision {
    /// Monotonic room revision evaluated.
    pub room_revision: u64,
    /// Authoritative server playback position projected to the current instant (seconds).
    pub projected_position_seconds: f64,
    /// Reported local player position (seconds).
    pub local_position_seconds: f64,
    /// Signed drift (`projected_position_seconds - local_position_seconds`).
    ///
    /// Positive means the local player is **behind** the room; negative means **ahead**.
    pub drift_seconds: f64,
    /// Recommended player adjustment.
    pub action: SyncAction,
}

/// Client-side Watch Together clock synchronization state.
#[derive(Debug, Clone)]
pub struct WatchTogetherClockSync {
    policy: ClockSyncPolicy,
    clock_offset_seconds: f64,
    has_clock_sample: bool,
    last_revision: Option<u64>,
}

impl Default for WatchTogetherClockSync {
    fn default() -> Self {
        Self::new(ClockSyncPolicy::default())
    }
}

impl WatchTogetherClockSync {
    /// Create a new synchronizer with the supplied [`ClockSyncPolicy`].
    pub const fn new(policy: ClockSyncPolicy) -> Self {
        Self {
            policy,
            clock_offset_seconds: 0.0,
            has_clock_sample: false,
            last_revision: None,
        }
    }

    /// Return the active synchronization policy.
    pub const fn policy(&self) -> ClockSyncPolicy {
        self.policy
    }

    /// Explicitly set the estimated clock offset (`server_time - local_time`) in seconds.
    pub fn set_clock_offset_seconds(&mut self, offset_seconds: f64) -> Result<(), ClientCoreError> {
        if !offset_seconds.is_finite() {
            return Err(ClientCoreError::InvalidWatchTogetherState(
                "clock offset must be finite".to_owned(),
            ));
        }
        self.clock_offset_seconds = offset_seconds;
        self.has_clock_sample = true;
        Ok(())
    }

    /// Return the current estimated clock offset (`server_time - local_time`) in seconds.
    pub const fn clock_offset_seconds(&self) -> f64 {
        self.clock_offset_seconds
    }

    /// Incorporate an NTP-style RTT clock sample to refine `server_time - local_time`.
    ///
    /// Uses the midpoint of `local_send` and `local_recv` to estimate the local instant matching
    /// `server_time`, then smooths subsequent samples via an exponential moving average.
    pub fn record_clock_sample(
        &mut self,
        local_send: OffsetDateTime,
        server_time: OffsetDateTime,
        local_recv: OffsetDateTime,
    ) -> Result<f64, ClientCoreError> {
        let rtt = (local_recv - local_send).as_seconds_f64();
        if !rtt.is_finite() || rtt < 0.0 {
            return Err(ClientCoreError::InvalidWatchTogetherState(
                "local_recv must not precede local_send".to_owned(),
            ));
        }
        let local_midpoint = local_send + Duration::seconds_f64(rtt / 2.0);
        let sample_offset = (server_time - local_midpoint).as_seconds_f64();

        if self.has_clock_sample {
            self.clock_offset_seconds = CLOCK_OFFSET_EMA_ALPHA * sample_offset
                + (1.0 - CLOCK_OFFSET_EMA_ALPHA) * self.clock_offset_seconds;
        } else {
            self.clock_offset_seconds = sample_offset;
            self.has_clock_sample = true;
        }
        Ok(self.clock_offset_seconds)
    }

    /// Return `true` if `revision` is older than the highest room revision already observed.
    pub fn is_stale_revision(&self, revision: u64) -> bool {
        self.last_revision.is_some_and(|seen| revision < seen)
    }

    /// Record a room revision as observed, advancing the high-water mark monotonically.
    pub fn observe_revision(&mut self, revision: u64) {
        self.last_revision = Some(
            self.last_revision
                .map_or(revision, |prev| prev.max(revision)),
        );
    }

    /// Return the highest room revision observed so far.
    pub const fn last_revision(&self) -> Option<u64> {
        self.last_revision
    }

    /// Project the authoritative server playback position at `local_now`.
    pub fn project_position(
        &self,
        room: &WatchTogetherRoom,
        local_now: OffsetDateTime,
    ) -> Result<f64, ClientCoreError> {
        if !room.position_seconds.is_finite() || room.position_seconds < 0.0 {
            return Err(ClientCoreError::InvalidWatchTogetherState(
                "room position_seconds must be finite and non-negative".to_owned(),
            ));
        }
        if !room.playback_rate.is_finite() || room.playback_rate < 0.0 {
            return Err(ClientCoreError::InvalidWatchTogetherState(
                "room playback_rate must be finite and non-negative".to_owned(),
            ));
        }
        if !room.playing {
            return Ok(room.position_seconds);
        }

        let state_ts = room.state_timestamp.as_option().ok_or_else(|| {
            ClientCoreError::InvalidTimestamp(
                "WatchTogetherRoom missing state_timestamp".to_owned(),
            )
        })?;
        let anchor_server_time = proto_timestamp_to_offset_datetime(state_ts)?;
        let estimated_server_now = local_now + Duration::seconds_f64(self.clock_offset_seconds);
        let elapsed_seconds = (estimated_server_now - anchor_server_time)
            .as_seconds_f64()
            .max(0.0);
        let rate = effective_playback_rate(room.playback_rate);
        Ok((room.position_seconds + elapsed_seconds * rate).max(0.0))
    }

    /// Evaluate the local player against `room` at `local_now` and return a [`SyncDecision`].
    pub fn evaluate(
        &mut self,
        room: &WatchTogetherRoom,
        local_playing: bool,
        local_position_seconds: f64,
        local_now: OffsetDateTime,
    ) -> Result<SyncDecision, ClientCoreError> {
        if !local_position_seconds.is_finite() || local_position_seconds < 0.0 {
            return Err(ClientCoreError::InvalidWatchTogetherState(
                "local_position_seconds must be finite and non-negative".to_owned(),
            ));
        }

        self.observe_revision(room.revision);
        let projected_position_seconds = self.project_position(room, local_now)?;
        let drift_seconds = projected_position_seconds - local_position_seconds;
        let abs_drift = drift_seconds.abs();

        let action = if !room.playing {
            if !local_playing && abs_drift <= self.policy.deadband_seconds {
                SyncAction::InSync { playback_rate: 0.0 }
            } else {
                SyncAction::Pause {
                    seek_to_seconds: (abs_drift > self.policy.deadband_seconds)
                        .then_some(projected_position_seconds),
                }
            }
        } else {
            let base_rate = effective_playback_rate(room.playback_rate);
            if !local_playing {
                if abs_drift >= self.policy.hard_seek_threshold_seconds {
                    SyncAction::HardSeek {
                        target_position_seconds: projected_position_seconds,
                        target_rate: base_rate,
                        play: true,
                    }
                } else {
                    SyncAction::Play {
                        seek_to_seconds: (abs_drift > self.policy.deadband_seconds)
                            .then_some(projected_position_seconds),
                        target_rate: base_rate,
                    }
                }
            } else if abs_drift <= self.policy.deadband_seconds {
                SyncAction::InSync {
                    playback_rate: base_rate,
                }
            } else if abs_drift >= self.policy.hard_seek_threshold_seconds {
                SyncAction::HardSeek {
                    target_position_seconds: projected_position_seconds,
                    target_rate: base_rate,
                    play: true,
                }
            } else {
                let raw_nudge = drift_seconds * self.policy.proportional_gain;
                let clamped_nudge =
                    raw_nudge.clamp(-self.policy.max_rate_nudge, self.policy.max_rate_nudge);
                let target_rate =
                    (base_rate * (1.0 + clamped_nudge)).max(MIN_ADJUSTED_PLAYBACK_RATE);
                SyncAction::RateNudge {
                    target_rate,
                    drift_seconds,
                }
            }
        };

        Ok(SyncDecision {
            room_revision: room.revision,
            projected_position_seconds,
            local_position_seconds,
            drift_seconds,
            action,
        })
    }
}

fn effective_playback_rate(rate: f64) -> f64 {
    if rate == 0.0 { 1.0 } else { rate }
}

#[cfg(test)]
mod tests;
