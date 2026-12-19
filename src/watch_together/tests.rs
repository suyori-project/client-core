use suyori_contracts::buffa::MessageField;
use suyori_contracts::buffa_types::google::protobuf::Timestamp;

use super::*;

fn make_room(
    playing: bool,
    position_seconds: f64,
    playback_rate: f64,
    revision: u64,
    anchor: OffsetDateTime,
) -> WatchTogetherRoom {
    WatchTogetherRoom {
        room_id: "room-1".to_owned(),
        host_profile_id: "prof-host".to_owned(),
        playing,
        position_seconds,
        playback_rate,
        revision,
        state_timestamp: MessageField::some(Timestamp {
            seconds: anchor.unix_timestamp(),
            nanos: anchor.nanosecond().cast_signed(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn projects_playing_position_with_playback_rate_and_clock_offset() {
    let anchor = OffsetDateTime::from_unix_timestamp(1_800_000_000).expect("ts");
    let room = make_room(true, 100.0, 1.5, 4, anchor);
    let mut sync = WatchTogetherClockSync::default();

    // Client local clock is 0.5s behind server clock -> offset = +0.5s.
    let local_send = anchor + Duration::seconds(10);
    let local_recv = local_send + Duration::milliseconds(200);
    // Server saw the request at midpoint + 0.5s.
    let server_time = local_send + Duration::milliseconds(600);
    let offset = sync
        .record_clock_sample(local_send, server_time, local_recv)
        .expect("clock sample");
    assert!((offset - 0.5).abs() < 1e-6);

    // At local_now = anchor + 10.0s, estimated server time = anchor + 10.5s -> elapsed = 10.5s.
    let projected = sync
        .project_position(&room, anchor + Duration::seconds(10))
        .expect("projected");
    assert!((projected - (100.0 + 10.5 * 1.5)).abs() < 1e-6);
}

#[test]
fn selects_in_sync_soft_rate_nudge_and_hard_seek_appropriately() {
    let anchor = OffsetDateTime::from_unix_timestamp(1_800_000_000).expect("ts");
    let now = anchor + Duration::seconds(10);
    // Projected server position = 200.0 + 10.0 * 1.0 = 210.0s.
    let room = make_room(true, 200.0, 1.0, 7, anchor);
    let mut sync = WatchTogetherClockSync::default();

    // 1. Within deadband (±0.15s) -> InSync.
    let in_sync = sync.evaluate(&room, true, 209.9, now).expect("eval");
    assert_eq!(in_sync.action, SyncAction::InSync { playback_rate: 1.0 });
    assert!((in_sync.drift_seconds - 0.1).abs() < 1e-6);

    // 2. Behind by 0.8s -> soft speedup nudge (1.0 * (1 + 0.8 * 0.10) = 1.08 clamped to 1.06).
    let behind = sync.evaluate(&room, true, 209.2, now).expect("eval");
    match behind.action {
        SyncAction::RateNudge {
            target_rate,
            drift_seconds,
        } => {
            assert!((drift_seconds - 0.8).abs() < 1e-6);
            assert!((target_rate - 1.06).abs() < 1e-6);
        }
        other => panic!("expected RateNudge, got {other:?}"),
    }

    // 3. Ahead by 0.4s -> gentle slowdown nudge (1.0 * (1 - 0.4 * 0.10) = 0.96).
    let ahead = sync.evaluate(&room, true, 210.4, now).expect("eval");
    match ahead.action {
        SyncAction::RateNudge {
            target_rate,
            drift_seconds,
        } => {
            assert!((drift_seconds + 0.4).abs() < 1e-6);
            assert!((target_rate - 0.96).abs() < 1e-6);
        }
        other => panic!("expected RateNudge, got {other:?}"),
    }

    // 4. Behind by 3.5s (>= 2.0s threshold) -> HardSeek.
    let far = sync.evaluate(&room, true, 206.5, now).expect("eval");
    assert_eq!(
        far.action,
        SyncAction::HardSeek {
            target_position_seconds: 210.0,
            target_rate: 1.0,
            play: true,
        }
    );
}

#[test]
fn paused_room_does_not_advance_and_tracks_stale_revisions() {
    let anchor = OffsetDateTime::from_unix_timestamp(1_800_000_000).expect("ts");
    let now = anchor + Duration::seconds(60);
    let room = make_room(false, 42.5, 1.0, 12, anchor);
    let mut sync = WatchTogetherClockSync::default();

    let decision = sync.evaluate(&room, true, 45.0, now).expect("eval");
    assert!((decision.projected_position_seconds - 42.5).abs() < 1e-6);
    assert_eq!(
        decision.action,
        SyncAction::Pause {
            seek_to_seconds: Some(42.5),
        }
    );
    assert_eq!(sync.last_revision(), Some(12));
    assert!(sync.is_stale_revision(11));
    assert!(!sync.is_stale_revision(12));
    assert!(!sync.is_stale_revision(13));
}
