//! Client-side playback position and track selection state preserved across failover.

use crate::ClientCoreError;

/// Position and selected track context preserved when failing over to a replacement stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlaybackContinuation {
    /// Last confirmed playback position in seconds (finite and non-negative).
    pub position_seconds: f64,
    /// Selected audio language tag before failover, if any.
    pub audio_language: Option<String>,
    /// Selected subtitle language tag before failover, if any.
    pub subtitle_language: Option<String>,
    /// Selected subtitle track identifier before failover, if any.
    pub subtitle_track_id: Option<String>,
}

impl PlaybackContinuation {
    /// Record the latest confirmed playback position in seconds.
    pub fn record_position(&mut self, position_seconds: f64) -> Result<(), ClientCoreError> {
        if !position_seconds.is_finite() || position_seconds < 0.0 {
            return Err(ClientCoreError::InvalidPlayback);
        }
        self.position_seconds = position_seconds;
        Ok(())
    }

    /// Record the active audio and subtitle selections, normalizing blank values to `None`.
    pub fn record_tracks(
        &mut self,
        audio_language: Option<&str>,
        subtitle_language: Option<&str>,
        subtitle_track_id: Option<&str>,
    ) {
        self.audio_language = normalize(audio_language);
        self.subtitle_language = normalize(subtitle_language);
        self.subtitle_track_id = normalize(subtitle_track_id);
    }
}

fn normalize(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}
