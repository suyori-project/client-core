use super::*;
use suyori_contracts::connectrpc::ErrorCode;

fn recorded() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_800_000_000).expect("valid fixture time")
}

fn mutation(watched: bool, position: f64) -> EpisodeProgressMutation {
    EpisodeProgressMutation {
        profile_id: "profile".into(),
        canonical_media_id: "series".into(),
        canonical_episode_id: "episode".into(),
        watched,
        position_seconds: Some(position),
        duration_seconds: Some(100.0),
        paused: true,
        playback_session_id: Some("playback".into()),
    }
}

fn item(mutation: EpisodeProgressMutation) -> QueuedMutation {
    let mut queue = OfflineProgressQueue::new();
    queue
        .enqueue_episode_progress(mutation, recorded())
        .expect("enqueue");
    queue.next_ready(recorded()).expect("ready").clone()
}

#[test]
fn incomplete_playback_and_explicit_completion_take_different_routes() {
    let partial = item(mutation(false, 84.99));
    let Replay::Progress(progress) = partial.request().expect("progress") else {
        panic!("partial progress must use ReportPlaybackProgress");
    };
    assert_eq!(progress.idempotency_key, partial.idempotency_key);
    assert_eq!(progress.recorded_at.seconds, recorded().unix_timestamp());
    assert_eq!(progress.position_seconds, 84.99);
    assert!(progress.paused);
    assert_eq!(progress.playback_session_id, "playback");

    for (watched, position) in [(true, 10.0), (false, 85.0), (false, 99.0)] {
        let explicit = item(mutation(watched, position));
        let Replay::Watched(request) = explicit.request().expect("explicit state") else {
            panic!("auto-completion would replace an explicit watched state");
        };
        assert_eq!(request.watched, watched);
        assert_eq!(request.idempotency_key, explicit.idempotency_key);
        assert_eq!(request.watched_at.seconds, recorded().unix_timestamp());
        assert_eq!(request.position_seconds, Some(position));
    }
}

#[test]
fn standalone_movies_do_not_send_an_empty_episode_reference() {
    let mut movie = mutation(true, 99.0);
    movie.canonical_episode_id.clear();
    let Replay::Progress(progress) = item(movie).request().expect("progress") else {
        panic!("movies do not have episodes to mark");
    };
    assert!(progress.canonical_episode_id.is_none());
}

#[test]
fn a_corrupt_position_cannot_replace_good_queued_progress() {
    let mut queue = OfflineProgressQueue::new();
    let first = queue
        .enqueue_episode_progress(mutation(false, 32.0), recorded())
        .expect("valid");
    for p in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(
            queue
                .enqueue_episode_progress(mutation(false, p), recorded())
                .is_err()
        );
    }
    assert_eq!(
        queue
            .next_ready(recorded())
            .expect("still present")
            .idempotency_key,
        first
    );
}

#[test]
fn replay_only_retries_failures_that_can_recover() {
    use ErrorCode::*;
    for code in [
        InvalidArgument,
        NotFound,
        AlreadyExists,
        PermissionDenied,
        FailedPrecondition,
        OutOfRange,
        Unimplemented,
        DataLoss,
    ] {
        assert!(matches!(DrainAction::for_error(code), DrainAction::Drop(_)));
    }
    for code in [
        Unavailable,
        ResourceExhausted,
        Unauthenticated,
        Aborted,
        Internal,
        Canceled,
        DeadlineExceeded,
        Unknown,
    ] {
        assert!(matches!(
            DrainAction::for_error(code),
            DrainAction::Retry(_)
        ));
    }
}

#[test]
fn empty_list_update_clears_only_the_specified_field() {
    let mutation = LibraryUpdateMutation {
        profile_id: "profile".into(),
        canonical_media_id: "series".into(),
        custom_lists: Some(Vec::new()),
        status: None,
        score_normalized: None,
        rewatch_count: None,
        notes: None,
        is_private: None,
    };
    let request = mutation.to_update_library_entry_request("key");
    assert_eq!(request.update_mask.paths, vec!["custom_lists"]);
    assert!(request.custom_lists.is_empty());
}
