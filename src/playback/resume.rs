//! Transport-independent read-side playback resume progress helpers.
//!
//! Translates `suyori.api.v1.PlaybackResumeState` fields returned on
//! [`LibraryEntry::resume`] and [`GetMediaResponse::episode_progress`] into
//! validated resume positions, completion ratios, and episode lookup maps.

use std::collections::BTreeMap;

use suyori_contracts::suyori::api::v1::{GetMediaResponse, LibraryEntry, PlaybackResumeState};
use time::OffsetDateTime;

use crate::session::proto_timestamp_to_offset_datetime;

/// Validated playback resume position derived from a [`PlaybackResumeState`].
#[derive(Debug, Clone, PartialEq)]
pub struct ResumeProgress {
    /// Canonical episode identifier for episode-level progress, or `None` for
    /// movie / title-level progress.
    pub canonical_episode_id: Option<String>,
    /// Saved playback position in seconds (finite and strictly positive).
    pub position_seconds: f64,
    /// Known media duration in seconds (finite and non-negative; `0.0` if unknown).
    pub duration_seconds: f64,
    /// UTC timestamp when the resume position was last recorded, if present and valid.
    pub updated_at: Option<OffsetDateTime>,
}

impl ResumeProgress {
    /// Convert a wire [`PlaybackResumeState`] into a validated [`ResumeProgress`].
    ///
    /// Returns `None` when the saved position is missing/zero, non-finite, negative,
    /// when `duration_seconds` is non-finite or negative, or when
    /// `canonical_episode_id` is explicitly present but blank.
    pub fn from_proto(state: &PlaybackResumeState) -> Option<Self> {
        if !state.position_seconds.is_finite()
            || state.position_seconds <= 0.0
            || !state.duration_seconds.is_finite()
            || state.duration_seconds < 0.0
        {
            return None;
        }
        let canonical_episode_id = match state.canonical_episode_id.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return None;
                }
                Some(trimmed.to_owned())
            }
            None => None,
        };
        let updated_at = state
            .updated_at
            .as_option()
            .and_then(|ts| proto_timestamp_to_offset_datetime(ts).ok());

        Some(Self {
            canonical_episode_id,
            position_seconds: state.position_seconds,
            duration_seconds: state.duration_seconds,
            updated_at,
        })
    }

    /// Return the completion ratio clamped to `0.0..=1.0`, or `None` when duration is unknown.
    pub fn completion_ratio(&self) -> Option<f64> {
        (self.duration_seconds > 0.0)
            .then(|| (self.position_seconds / self.duration_seconds).clamp(0.0, 1.0))
    }

    /// Return the completion percentage clamped to `0.0..=100.0`, or `None` when duration is unknown.
    pub fn progress_percent(&self) -> Option<f64> {
        self.completion_ratio().map(|ratio| ratio * 100.0)
    }

    /// Return remaining seconds clamped to `>= 0.0`, or `None` when duration is unknown.
    pub fn remaining_seconds(&self) -> Option<f64> {
        (self.duration_seconds > 0.0)
            .then(|| (self.duration_seconds - self.position_seconds).max(0.0))
    }

    /// Return `true` when this progress applies to a movie or title rather than a specific episode.
    pub const fn is_title_level(&self) -> bool {
        self.canonical_episode_id.is_none()
    }
}

/// Parse a [`PlaybackResumeState`] into a validated [`ResumeProgress`].
pub fn resume_progress(state: &PlaybackResumeState) -> Option<ResumeProgress> {
    ResumeProgress::from_proto(state)
}

/// Extract the validated title-level or most-recent episode resume progress from a [`LibraryEntry`].
pub fn library_resume_progress(entry: &LibraryEntry) -> Option<ResumeProgress> {
    entry
        .resume
        .as_option()
        .and_then(ResumeProgress::from_proto)
}

/// Look up the latest valid resume progress for a specific episode (`Some(id)`) or movie/title
/// (`None`) from [`GetMediaResponse::episode_progress`] and `media.profile_entry.resume`.
pub fn episode_resume_progress(
    response: &GetMediaResponse,
    canonical_episode_id: Option<&str>,
) -> Option<ResumeProgress> {
    let target = match canonical_episode_id {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return None;
            }
            Some(trimmed)
        }
        None => None,
    };

    let mut best: Option<ResumeProgress> = None;
    for candidate in response
        .episode_progress
        .iter()
        .filter_map(ResumeProgress::from_proto)
        .filter(|item| item.canonical_episode_id.as_deref() == target)
    {
        if best
            .as_ref()
            .is_none_or(|current| is_newer(&candidate, current))
        {
            best = Some(candidate);
        }
    }

    if let Some(fallback) = response
        .media
        .as_option()
        .and_then(|media| media.profile_entry.as_option())
        .and_then(library_resume_progress)
        .filter(|item| item.canonical_episode_id.as_deref() == target)
        && best
            .as_ref()
            .is_none_or(|current| is_strictly_newer(&fallback, current))
    {
        best = Some(fallback);
    }

    best
}

/// Build an ordered lookup map of episode-level [`ResumeProgress`] keyed by `canonical_episode_id`.
///
/// Combines [`GetMediaResponse::episode_progress`] with `media.profile_entry.resume` (when
/// episode-scoped), keeping the newest valid timestamp per episode.
pub fn episode_resume_map(response: &GetMediaResponse) -> BTreeMap<String, ResumeProgress> {
    let mut map: BTreeMap<String, ResumeProgress> = BTreeMap::new();
    for candidate in response
        .episode_progress
        .iter()
        .filter_map(ResumeProgress::from_proto)
    {
        let Some(episode_id) = candidate.canonical_episode_id.clone() else {
            continue;
        };
        let replace = map
            .get(&episode_id)
            .is_none_or(|current| is_newer(&candidate, current));
        if replace {
            map.insert(episode_id, candidate);
        }
    }

    if let Some(fallback) = response
        .media
        .as_option()
        .and_then(|media| media.profile_entry.as_option())
        .and_then(library_resume_progress)
        && let Some(episode_id) = fallback.canonical_episode_id.clone()
    {
        let replace = map
            .get(&episode_id)
            .is_none_or(|current| is_strictly_newer(&fallback, current));
        if replace {
            map.insert(episode_id, fallback);
        }
    }

    map
}

fn is_newer(candidate: &ResumeProgress, current: &ResumeProgress) -> bool {
    match (candidate.updated_at, current.updated_at) {
        (Some(a), Some(b)) => a >= b,
        (Some(_), None) => true,
        (None, Some(_)) => false,
        (None, None) => true,
    }
}

fn is_strictly_newer(candidate: &ResumeProgress, current: &ResumeProgress) -> bool {
    match (candidate.updated_at, current.updated_at) {
        (Some(a), Some(b)) => a > b,
        (Some(_), None) => true,
        (None, _) => false,
    }
}
