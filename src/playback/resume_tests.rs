use suyori_contracts::buffa::MessageField;
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::suyori::api::v1::{
    CanonicalMedia, GetMediaResponse, LibraryEntry, PlaybackResumeState,
};
use suyori_contracts::suyori::common::v1::EpisodeRef;
use time::OffsetDateTime;

use super::{
    ResumeProgress, episode_resume_map, episode_resume_progress, library_resume_progress,
    resume_progress,
};

fn ts(seconds: i64) -> Timestamp {
    Timestamp {
        seconds,
        nanos: 0,
        ..Default::default()
    }
}

fn resume_state(
    episode_id: Option<&str>,
    position_seconds: f64,
    duration_seconds: f64,
    updated_at: Option<i64>,
) -> PlaybackResumeState {
    PlaybackResumeState {
        canonical_episode_id: episode_id.map(ToOwned::to_owned),
        position_seconds,
        duration_seconds,
        updated_at: updated_at.map(ts).into(),
        ..Default::default()
    }
}

#[test]
fn resume_progress_computes_ratio_percentage_and_remaining_safely() {
    let state = resume_state(Some("ep-01"), 720.0, 1440.0, Some(1_800_000_000));
    let progress = resume_progress(&state).expect("valid resume");
    assert_eq!(progress.canonical_episode_id.as_deref(), Some("ep-01"));
    assert_eq!(progress.position_seconds, 720.0);
    assert_eq!(progress.duration_seconds, 1440.0);
    assert!(!progress.is_title_level());
    assert_eq!(progress.completion_ratio(), Some(0.5));
    assert_eq!(progress.progress_percent(), Some(50.0));
    assert_eq!(progress.remaining_seconds(), Some(720.0));
    assert_eq!(
        progress.updated_at,
        Some(OffsetDateTime::from_unix_timestamp(1_800_000_000).expect("ts"))
    );

    // Position exceeding duration clamps ratio/percent to 1.0/100.0 and remaining to 0.0.
    let overshoot = resume_progress(&resume_state(None, 1500.0, 1440.0, None)).expect("overshoot");
    assert!(overshoot.is_title_level());
    assert_eq!(overshoot.completion_ratio(), Some(1.0));
    assert_eq!(overshoot.progress_percent(), Some(100.0));
    assert_eq!(overshoot.remaining_seconds(), Some(0.0));

    // Unknown duration (0.0) retains position while omitting ratio/percent/remaining.
    let unknown_dur = resume_progress(&resume_state(None, 42.5, 0.0, None)).expect("unknown dur");
    assert_eq!(unknown_dur.position_seconds, 42.5);
    assert_eq!(unknown_dur.completion_ratio(), None);
    assert_eq!(unknown_dur.progress_percent(), None);
    assert_eq!(unknown_dur.remaining_seconds(), None);
}

#[test]
fn resume_progress_rejects_default_invalid_non_finite_and_blank_episode_states() {
    for invalid in [
        PlaybackResumeState::default(),
        resume_state(None, 0.0, 1440.0, None),
        resume_state(None, -5.0, 1440.0, None),
        resume_state(None, f64::NAN, 1440.0, None),
        resume_state(None, f64::INFINITY, 1440.0, None),
        resume_state(None, 120.0, -1.0, None),
        resume_state(None, 120.0, f64::NAN, None),
        resume_state(Some("   "), 120.0, 1440.0, None),
    ] {
        assert_eq!(ResumeProgress::from_proto(&invalid), None);
    }
}

#[test]
fn library_and_media_lookup_helpers_resolve_episodes_movies_and_newest_timestamps() {
    let entry = LibraryEntry {
        profile_id: "prof-1".into(),
        resume: MessageField::some(resume_state(
            Some("ep-02"),
            300.0,
            1200.0,
            Some(1_800_000_200),
        )),
        ..Default::default()
    };
    let lib_resume = library_resume_progress(&entry).expect("library resume");
    assert_eq!(lib_resume.canonical_episode_id.as_deref(), Some("ep-02"));
    assert_eq!(lib_resume.progress_percent(), Some(25.0));

    let response = GetMediaResponse {
        media: MessageField::some(CanonicalMedia {
            profile_entry: MessageField::some(entry),
            ..Default::default()
        }),
        episode_progress: vec![
            resume_state(Some("ep-01"), 100.0, 1000.0, Some(1_800_000_010)),
            resume_state(Some("ep-01"), 600.0, 1000.0, Some(1_800_000_050)),
            resume_state(Some("ep-02"), 150.0, 1200.0, Some(1_800_000_100)),
            resume_state(None, 900.0, 3600.0, Some(1_800_000_300)),
        ],
        ..Default::default()
    };

    // Latest timestamp wins among duplicates in episode_progress.
    let ep1 = episode_resume_progress(&response, Some("ep-01")).expect("ep-01");
    assert_eq!(ep1.position_seconds, 600.0);
    assert_eq!(ep1.progress_percent(), Some(60.0));

    // Newer LibraryEntry.resume supersedes older episode_progress entry.
    let ep2 = episode_resume_progress(&response, Some("ep-02")).expect("ep-02");
    assert_eq!(ep2.position_seconds, 300.0);

    // Title-level lookup (`None`) finds movie/title progress cleanly.
    let movie = episode_resume_progress(&response, None).expect("movie resume");
    assert!(movie.is_title_level());
    assert_eq!(movie.position_seconds, 900.0);
    assert_eq!(movie.progress_percent(), Some(25.0));

    // Unknown or blank episode ID returns None.
    assert_eq!(episode_resume_progress(&response, Some("ep-99")), None);
    assert_eq!(episode_resume_progress(&response, Some("  ")), None);

    let map = episode_resume_map(&response);
    assert_eq!(map.len(), 2);
    assert_eq!(map["ep-01"].position_seconds, 600.0);
    assert_eq!(map["ep-02"].position_seconds, 300.0);
}

#[test]
fn episode_ref_distinguishes_episode_zero_from_unset_in_json_roundtrip() {
    let ep_zero = EpisodeRef {
        canonical_episode_id: "ep-00".into(),
        canonical_media_id: "media-01".into(),
        season_number: Some(0),
        episode_number: Some(0),
        ..Default::default()
    };
    let ep_unset = EpisodeRef {
        canonical_episode_id: "ep-unset".into(),
        canonical_media_id: "media-01".into(),
        season_number: None,
        episode_number: None,
        ..Default::default()
    };

    let zero_json = serde_json::to_string(&ep_zero).expect("serialize ep 0");
    let unset_json = serde_json::to_string(&ep_unset).expect("serialize unset");
    assert!(zero_json.contains("\"episodeNumber\":0"));
    assert!(!unset_json.contains("episodeNumber"));

    let decoded_zero: EpisodeRef = serde_json::from_str(&zero_json).expect("decode ep 0");
    let decoded_unset: EpisodeRef = serde_json::from_str(&unset_json).expect("decode unset");
    assert_eq!(decoded_zero.episode_number, Some(0));
    assert_eq!(decoded_zero.season_number, Some(0));
    assert_eq!(decoded_unset.episode_number, None);
    assert_eq!(decoded_unset.season_number, None);
}
