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
