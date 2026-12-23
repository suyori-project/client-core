use super::*;
use crate::capabilities::android_media3;
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::suyori::api::v1::{PlaybackFailureReason, ResolvePlaybackResponse};
use suyori_contracts::suyori::common::v1::{CacheProgress, CacheState};
use suyori_contracts::suyori::plugin::v1::MediaStreamDescriptor;
use time::{Duration, OffsetDateTime};

const NOW: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

fn attempt(episode_id: Option<&str>) -> PlaybackAttempt {
    PlaybackAttempt::new(
        PlaybackTarget::new(
            "p".into(),
            "m".into(),
            episode_id.map(str::to_owned),
            android_media3("device"),
        )
        .expect("target"),
        2,
    )
}

fn playback(id: &str, session: &str) -> ResolvePlaybackResponse {
    ResolvePlaybackResponse {
        selected_option_id: id.to_owned(),
        primary_stream: MessageField::some(MediaStreamDescriptor {
            session_id: session.into(),
            stream_url: "https://example.test/stream".into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn progress(state: CacheState, delay: u32, percent: Option<u32>) -> CacheProgress {
    CacheProgress {
        state: state.into(),
        retry_after_seconds: delay,
        progress_percent: percent,
        ..Default::default()
    }
}

fn pending() -> ResolvePlaybackResponse {
    ResolvePlaybackResponse {
        cache_progress: MessageField::some(progress(CacheState::Queued, 5, None)),
        acquisition_expires_at: MessageField::some(Timestamp {
            seconds: 60,
            ..Default::default()
        }),
        acquisition_session_id: Some("reservation".into()),
        ..Default::default()
    }
}

fn starting() -> PlaybackAttempt {
    let mut action = attempt(None);
    let request = action
        .resolve_playback(StreamChoice::CacheAndPlay("a"), true)
        .expect("reserve");
    assert!(request.acquire_uncached && request.bypass_discovery_cache);
    assert!(request.acquisition_session_id.is_none());
    assert!(request.canonical_episode_id.is_none());
    action
}

#[test]
fn mode_update_preserves_preferences_and_explicitly_resets_legacy_profiles() {
    let mut profile = Profile {
        profile_id: "p".into(),
        playback_preferences: MessageField::some(PlaybackPreferences {
            presence_plugin_id: Some("presence".into()),
            preferred_subtitle_languages: vec!["ja".into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    for previous in [None, Some(StreamSelectionMode::Unspecified.into())] {
        profile
            .playback_preferences
            .as_option_mut()
            .expect("preferences")
            .stream_selection_mode = previous;
        assert_eq!(
            stream_selection_mode(&profile.playback_preferences),
            StreamSelectionMode::AutoBest
        );
    }
    let updated =
        update_stream_selection_mode(&profile, StreamSelectionMode::AlwaysChoose).expect("set");
    assert_eq!(updated.profile_id, "p");
    assert_eq!(
        updated.preferences.presence_plugin_id.as_deref(),
        Some("presence")
    );
    assert_eq!(updated.preferences.preferred_subtitle_languages, ["ja"]);
    assert_eq!(
        stream_selection_mode(&updated.preferences),
        StreamSelectionMode::AlwaysChoose
    );
    profile.playback_preferences = updated.preferences;
    let reset =
        update_stream_selection_mode(&profile, StreamSelectionMode::AutoBest).expect("reset");
    assert_eq!(
        reset.preferences.stream_selection_mode,
        Some(StreamSelectionMode::AutoBest.into())
    );
    assert!(update_stream_selection_mode(&profile, StreamSelectionMode::Unspecified).is_err());
}

#[test]
fn rejects_missing_target_identifiers_and_blank_option() {
    assert!(PlaybackTarget::new("p".into(), " ".into(), None, android_media3("device")).is_err());
    assert!(
        PlaybackTarget::new(
            "p".into(),
            "m".into(),
            Some("".into()),
            android_media3("device")
        )
        .is_err()
    );
    assert!(PlaybackTarget::new("p".into(), "m".into(), None, android_media3("")).is_err());
    assert!(
        attempt(None)
            .resolve_playback(StreamChoice::CacheAndPlay(""), false)
            .is_err()
    );
}

#[test]
fn stale_callbacks_do_not_consume_budget_or_reintroduce_failed_options() {
    let mut action = attempt(Some("e"));
    let request = action
        .resolve_playback(StreamChoice::AutoBest, false)
        .expect("first");
    assert!(!request.acquire_uncached && request.preferred_option_id.is_none());
    assert!(request.exclude_option_ids.is_empty());
    action
        .accept_playback(&playback("a", "s1"), NOW)
        .expect("first");
    let fail = PlaybackFailureReason::Decode;
    assert!(
        action
            .report_playback_failure_and_failover("old", fail)
            .is_err()
    );
    assert!(
        action
            .report_playback_failure_and_failover("s1", PlaybackFailureReason::Unspecified)
            .is_err()
    );
    let r = action
        .report_playback_failure_and_failover("s1", fail)
        .expect("retry");
    assert!(r.exclude_option_ids.is_empty());
    assert!(
        action
            .report_playback_failure_and_failover("s1", fail)
            .is_err()
    );
    action
        .accept_playback(&playback("b", "s2"), NOW)
        .expect("next");
    assert!(
        action
            .report_playback_failure_and_failover("s1", fail)
            .is_err()
    );
    let r = action
        .report_playback_failure_and_failover("s2", fail)
        .expect("retry");
    assert_eq!(r.exclude_option_ids, ["a"]);
    assert!(
        action
            .accept_playback(&playback("a", "invalid-replacement"), NOW)
            .is_err()
    );
    assert_eq!(
        action
            .stop_playback_session()
            .expect("cleanup")
            .playback_session_id,
        "invalid-replacement"
    );

    let mut next = attempt(Some("e2"));
    next.resolve_playback(StreamChoice::AutoBest, false)
        .expect("new");
    next.accept_playback(&playback("a", "s3"), NOW)
        .expect("new");
    assert!(
        next.report_playback_failure_and_failover("s3", fail)
            .expect("fresh")
            .exclude_option_ids
            .is_empty()
    );
}

#[test]
fn acquisition_reuses_device_and_reservation_across_transient_failure() {
    let mut action = starting();
    action.accept_playback(&pending(), NOW).expect("queued");
    let due = NOW + Duration::seconds(5);
    assert_eq!(
        action.poll_window(),
        Some((due, NOW + Duration::seconds(60)))
    );
    assert!(matches!(
        action.poll_cache_progress(NOW),
        Err(ClientCoreError::PollTooSoon)
    ));
    let poll = action.poll_cache_progress(due).expect("poll");
    assert_eq!(poll.client.client_id, "device");
    assert_eq!(poll.preferred_option_id.as_deref(), Some("a"));
    assert_eq!(poll.acquisition_session_id.as_deref(), Some("reservation"));
    assert!(!poll.acquire_uncached && !poll.bypass_discovery_cache);
    assert!(action.poll_cache_progress(due).is_err());
    assert!(
        action
            .resolve_playback(StreamChoice::AutoBest, false)
            .is_err()
    );
    action.poll_failed(due).expect("transport failure");
    assert!(matches!(
        action.poll_cache_progress(due),
        Err(ClientCoreError::PollTooSoon)
    ));
    let retry = due + Duration::seconds(5);
    assert_eq!(action.poll_cache_progress(retry).expect("retry"), poll);
    let caching = ResolvePlaybackResponse {
        cache_progress: MessageField::some(progress(CacheState::Caching, 2, Some(45))),
        ..pending()
    };
    action.accept_playback(&caching, retry).expect("caching");
    let end = retry + Duration::seconds(2);
    action.poll_cache_progress(end).expect("final poll");
    action
        .accept_playback(
            &ResolvePlaybackResponse {
                cache_progress: MessageField::some(progress(CacheState::Ready, 0, Some(100))),
                ..playback("a", "live")
            },
            end,
        )
        .expect("ready");
    assert!(action.poll_window().is_none());
    assert_eq!(
        action
            .stop_playback_session()
            .expect("release")
            .playback_session_id,
        "live"
    );
    assert!(action.stop_playback_session().is_none());
}

#[test]
fn failed_cancelled_or_expired_reservation_cannot_open_a_stream() {
    let mut failed = starting();
    failed
        .accept_playback(
            &ResolvePlaybackResponse {
                cache_progress: MessageField::some(progress(CacheState::Failed, 0, None)),
                ..Default::default()
            },
            NOW,
        )
        .expect("failure");
    assert!(failed.poll_cache_progress(NOW).is_err());
    assert!(failed.stop_playback_session().is_none());
    let mut action = starting();
    action.accept_playback(&pending(), NOW).expect("queued");
    assert!(matches!(
        action.poll_cache_progress(NOW + Duration::minutes(1)),
        Err(ClientCoreError::AcquisitionExpired)
    ));
    assert_eq!(
        action
            .stop_playback_session()
            .expect("cancel")
            .playback_session_id,
        "reservation"
    );
    assert!(action.accept_playback(&playback("a", "s"), NOW).is_err());
}

#[test]
fn inconsistent_cache_responses_are_never_playable() {
    for invalid in [
        ResolvePlaybackResponse {
            acquisition_expires_at: MessageField::none(),
            ..pending()
        },
        ResolvePlaybackResponse {
            acquisition_session_id: None,
            ..pending()
        },
        ResolvePlaybackResponse {
            primary_stream: playback("a", "s").primary_stream,
            ..pending()
        },
        ResolvePlaybackResponse {
            cache_progress: MessageField::some(progress(CacheState::Queued, 0, None)),
            ..pending()
        },
        ResolvePlaybackResponse {
            cache_progress: MessageField::some(progress(CacheState::Caching, 1, Some(101))),
            ..pending()
        },
        ResolvePlaybackResponse {
            cache_progress: MessageField::some(progress(CacheState::Ready, 0, Some(100))),
            ..playback("wrong", "s")
        },
        ResolvePlaybackResponse {
            cache_progress: MessageField::some(progress(CacheState::Ready, 0, None)),
            ..Default::default()
        },
        ResolvePlaybackResponse {
            cache_progress: MessageField::some(progress(CacheState::Failed, 0, None)),
            ..playback("a", "s")
        },
        playback("a", "s"),
    ] {
        let mut action = starting();
        assert!(action.accept_playback(&invalid, NOW).is_err());
        assert!(action.poll_window().is_none());
        assert!(
            action
                .report_playback_failure_and_failover("s", PlaybackFailureReason::Timeout)
                .is_err()
        );
    }
}

#[test]
fn preserves_position_and_track_selection_across_failover() {
    let mut action = attempt(Some("e"));
    action
        .resolve_playback(StreamChoice::AutoBest, false)
        .expect("start");
    action
        .accept_playback(&playback("a", "s1"), NOW)
        .expect("playing");
    assert!(action.record_position(-1.0).is_err());
    assert!(action.record_position(f64::NAN).is_err());
    assert!(action.record_position(f64::INFINITY).is_err());
    action.record_position(742.5).expect("position");
    action.record_tracks(Some("ja"), Some(" en "), Some("sub-7"));

    action
        .report_playback_failure_and_failover("s1", PlaybackFailureReason::Transport)
        .expect("failover");
    action
        .accept_playback(&playback("b", "s2"), NOW)
        .expect("replaced");

    let cont = action.continuation();
    assert_eq!(cont.position_seconds, 742.5);
    assert_eq!(cont.audio_language.as_deref(), Some("ja"));
    assert_eq!(cont.subtitle_language.as_deref(), Some("en"));
    assert_eq!(cont.subtitle_track_id.as_deref(), Some("sub-7"));

    action.record_tracks(Some(" "), None, Some(""));
    assert_eq!(action.continuation().audio_language, None);
    assert_eq!(action.continuation().subtitle_language, None);
    assert_eq!(action.continuation().subtitle_track_id, None);
}
