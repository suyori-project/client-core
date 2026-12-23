//! Serve generated ConnectRPC handlers on loopback for desktop and Android.
use super::*;
use std::process::Command;
use suyori_client_core::ClientCoreError;
use suyori_client_core::catalog::{AiringSchedule, SequelsYouMissed};
use suyori_client_core::playback::{
    PlaybackAttempt, PlaybackTarget, StreamChoice, stream_selection_mode,
};
use suyori_contracts::connectrpc::{Server, client::HttpClient};
use suyori_contracts::suyori::api::v1::{
    GetAiringScheduleRequest, ListPlaybackOptionsRequest, PlaybackFailureReason,
    PlaybackPreferences, ReportPlaybackFailureRequest, StopPlaybackSessionRequest,
    StreamSelectionMode,
};
use suyori_contracts::suyori::common::v1::{CacheState, PageRequest};

#[derive(Default)]
pub(super) struct Calls {
    pub lists: Vec<ListPlaybackOptionsRequest>,
    pub resolves: Vec<ResolvePlaybackRequest>,
    pub reports: Vec<ReportPlaybackFailureRequest>,
    pub stops: Vec<StopPlaybackSessionRequest>,
    pub progress: usize,
    pub schedules: Vec<GetAiringScheduleRequest>,
    pub views: Vec<EvaluateSmartViewRequest>,
}

#[tokio::test]
async fn discovery_over_http() {
    let mock = Arc::new(MockPublicApi::default());
    let router = ProfileServiceExt::register(mock.clone(), Router::new());
    let router = MediaServiceExt::register(mock.clone(), router);
    let router = ViewServiceExt::register(mock.clone(), router);
    let router = PlaybackServiceExt::register(mock.clone(), router);
    let listener = Server::bind("127.0.0.1:0").await.expect("bind loopback");
    let origin = format!("http://{}", listener.local_addr().expect("address"));
    let (shutdown, signal) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(listener.serve_with_graceful_shutdown(router, async {
        let _ = signal.await;
    }));
    let client = SuyoriClient::connect_plaintext(&origin)
        .expect("HTTP client")
        .with_bearer_token("wire-fixture")
        .expect("test auth")
        .with_default_timeout(std::time::Duration::from_secs(10));
    exercise_playback(&client, &mock).await;
    exercise_catalog(&client, &mock).await;
    exercise_errors(&client, &mock).await;
    if let Some(dir) = std::env::var_os("SUYORI_KOTLIN_SMOKE_DIR") {
        // test-kotlin.sh builds the cdylib and Kotlin consumer before running this test.
        let dir = std::path::PathBuf::from(dir);
        let jna = std::env::var_os("JNA_JAR").expect("JNA path");
        let status = tokio::task::spawn_blocking(move || {
            Command::new("java")
                .arg(format!(
                    "-Djna.library.path={}",
                    dir.join("debug").display()
                ))
                .arg("-cp")
                .arg(std::env::join_paths([dir.join("smoke.jar"), jna.into()]).expect("classpath"))
                .args(["SmokeKt", &origin])
                .status()
                .expect("launch Kotlin")
        })
        .await
        .expect("Kotlin process");
        assert!(status.success());
    }
    assert!(
        mock.seen_auth_headers
            .lock()
            .expect("headers")
            .iter()
            .all(Option::is_some)
    );
    drop(client);
    shutdown.send(()).expect("stop server");
    server.await.expect("join server").expect("serve");
}

async fn exercise_playback(client: &SuyoriClient<HttpClient>, mock: &MockPublicApi) {
    let profile = Profile {
        profile_id: "viewer".into(),
        playback_preferences: MessageField::some(PlaybackPreferences {
            preferred_audio_languages: vec!["ja".into()],
            auto_skip_intro: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let updated = client
        .update_stream_selection_mode(&profile, StreamSelectionMode::AlwaysChoose)
        .await
        .expect("change selection");
    assert_eq!(
        stream_selection_mode(&updated.playback_preferences),
        StreamSelectionMode::AlwaysChoose
    );
    assert_eq!(
        updated.playback_preferences.preferred_audio_languages,
        ["ja"]
    );
    assert!(updated.playback_preferences.auto_skip_intro);
    let target = PlaybackTarget::new(
        "viewer".into(),
        "media".into(),
        Some("episode".into()),
        desktop_libmpv("desktop"),
    )
    .expect("target");
    let options = client
        .list_playback_options(&target, true)
        .await
        .expect("list")
        .options;
    assert_eq!(options.len(), 2);
    assert_eq!(options[0].per_episode_size_bytes, Some(5_000_000_001));
    assert_eq!(options[0].merged_indexer_ids, ["i1", "i2"]);
    assert!(options[1].acquisition_allowed);
    assert_eq!(options[1].cache_progress.progress_percent, Some(12));
    {
        let calls = mock.calls.lock().expect("calls");
        assert_eq!(calls.lists.len(), 1);
        assert!(calls.lists[0].bypass_discovery_cache);
        assert!(calls.resolves.is_empty() && calls.reports.is_empty() && calls.stops.is_empty());
        assert_eq!(calls.progress, 0);
    }

    let mut attempt = PlaybackAttempt::new(target.clone(), 2);
    let first = client
        .resolve_playback(
            &mut attempt,
            StreamChoice::Preferred(&options[0].option_id),
            false,
        )
        .await
        .expect("selected");
    assert_eq!(first.selected_option_id, "a");
    let expected_origin = client.config().base_uri().to_string();
    let expected_prefix = format!(
        "{}/media/streams/session-a",
        expected_origin.trim_end_matches('/')
    );
    assert_eq!(first.primary_stream.stream_url, expected_prefix);
    assert_eq!(
        first.subtitles[0].url.as_deref(),
        Some(
            format!(
                "{}/media/assets/sub-a.ass",
                expected_origin.trim_end_matches('/')
            )
            .as_str()
        )
    );
    assert_eq!(
        first.font_urls,
        vec![format!(
            "{}/media/assets/shared.ttf",
            expected_origin.trim_end_matches('/')
        )]
    );
    attempt.record_position(142.0).expect("record position");
    attempt.record_tracks(Some("ja"), Some("en"), Some("sub-a"));
    let second = client
        .report_playback_failure_and_failover(
            &mut attempt,
            &first.primary_stream.session_id,
            PlaybackFailureReason::Decode,
        )
        .await
        .expect("first retry");
    assert_eq!(second.selected_option_id, "b");
    assert_eq!(
        second.primary_stream.stream_url,
        format!(
            "{}/media/streams/session-b",
            expected_origin.trim_end_matches('/')
        )
    );
    assert_eq!(attempt.continuation().position_seconds, 142.0);
    assert_eq!(attempt.continuation().audio_language.as_deref(), Some("ja"));
    assert_eq!(
        attempt.continuation().subtitle_track_id.as_deref(),
        Some("sub-a")
    );
    let last = client
        .report_playback_failure_and_failover(
            &mut attempt,
            &second.primary_stream.session_id,
            PlaybackFailureReason::Transport,
        )
        .await
        .expect("second retry");
    assert_eq!(last.selected_option_id, "c");
    assert!(matches!(
        client
            .report_playback_failure_and_failover(
                &mut attempt,
                &last.primary_stream.session_id,
                PlaybackFailureReason::Timeout,
            )
            .await,
        Err(ClientCoreError::FailoverExhausted)
    ));

    let mut cached = PlaybackAttempt::new(target, 1);
    let pending = client
        .resolve_playback(
            &mut cached,
            StreamChoice::CacheAndPlay(&options[1].option_id),
            false,
        )
        .await
        .expect("reserve");
    assert_eq!(
        pending.cache_progress.state.as_known(),
        Some(CacheState::Queued)
    );
    assert!(!pending.primary_stream.is_set());
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let playable = client.poll_cache_progress(&mut cached).await.expect("poll");
    assert_eq!(
        playable.cache_progress.state.as_known(),
        Some(CacheState::Ready)
    );
    assert!(
        client
            .stop_playback_session(&mut cached)
            .await
            .expect("release")
    );
    let calls = mock.calls.lock().expect("calls");
    assert_eq!(calls.reports.len(), 2);
    assert!(calls.reports[0].exclude_option_ids.is_empty());
    assert_eq!(calls.reports[1].exclude_option_ids, ["a"]);
    assert_eq!(
        calls.reports[1].reason.as_known(),
        Some(PlaybackFailureReason::Transport)
    );
    assert_eq!(calls.stops[0].playback_session_id, "session-c");
    assert_eq!(calls.stops[1].playback_session_id, "session-later");
    assert_eq!(calls.resolves.len(), 3);
    assert!(calls.resolves[1].acquire_uncached);
    assert!(!calls.resolves[2].acquire_uncached);
    assert_eq!(
        calls.resolves[2].acquisition_session_id.as_deref(),
        Some("reservation")
    );
    for req in &calls.resolves {
        assert_eq!(req.profile_id, "viewer");
        assert_eq!(req.canonical_media_id, "media");
        assert_eq!(req.canonical_episode_id.as_deref(), Some("episode"));
        assert_eq!(req.client, calls.lists[0].client);
    }
}

async fn exercise_catalog(client: &SuyoriClient<HttpClient>, mock: &MockPublicApi) {
    let start = OffsetDateTime::UNIX_EPOCH + Duration::milliseconds(123);
    let window = AiringSchedule::new(
        start,
        start + Duration::days(1),
        Some(MediaDomain::Anime),
        Some("viewer".into()),
    )
    .expect("window");
    let first = client
        .get_airing_schedule(&window, None)
        .await
        .expect("schedule");
    let entry = &first.entries[0];
    assert_eq!(entry.episode.is_filler, Some(false));
    assert_eq!(entry.episode.is_recap, Some(true));
    assert_eq!(entry.media.profile_entry.progress_count, 4);
    let next = PageRequest {
        page_token: first.page.next_page_token.clone(),
        page_size: 1,
        ..Default::default()
    };
    let second = client
        .get_airing_schedule(&window, Some(next.clone()))
        .await
        .expect("cursor");
    assert!(second.page.next_page_token.is_empty());
    let unscoped = AiringSchedule::new(start, start + Duration::days(1), None, None).expect("both");
    let entries = client
        .get_airing_schedule(&unscoped, None)
        .await
        .expect("public calendar")
        .entries;
    assert!(!entries[0].media.profile_entry.is_set());
    let view = SequelsYouMissed::new("viewer".into(), "local-sequels".into()).expect("view");
    let result = client
        .sequels_you_missed(&view, Some(next))
        .await
        .expect("sequels");
    assert!(result.degraded);
    assert_eq!(result.items[0].r#ref.canonical_id, "media");
    let calls = mock.calls.lock().expect("calls");
    assert_eq!(calls.schedules[0].start_at.nanos, 123_000_000);
    assert_eq!(calls.schedules[1].page.page_token, "cursor");
    assert_eq!(calls.schedules[1].domain, Some(MediaDomain::Anime.into()));
    assert_eq!(calls.schedules[1].profile_id.as_deref(), Some("viewer"));
    assert_eq!(calls.views[0].view_id, "local-sequels");
    assert_eq!(calls.views[0].profile_id, "viewer");
    assert_eq!(calls.views[0].page.page_size, 1);
}

async fn exercise_errors(client: &SuyoriClient<HttpClient>, mock: &MockPublicApi) {
    let target = PlaybackTarget::new(
        "viewer".into(),
        "movie".into(),
        None,
        desktop_libmpv("desktop"),
    )
    .expect("movie");
    let mut depleted = PlaybackAttempt::new(target.clone(), 1);
    let first = client
        .resolve_playback(&mut depleted, StreamChoice::Preferred("final"), false)
        .await
        .expect("resolve");
    assert!(matches!(
        client
            .report_playback_failure_and_failover(
                &mut depleted,
                &first.primary_stream.session_id,
                PlaybackFailureReason::Unsupported
            )
            .await,
        Err(ClientCoreError::FailoverExhausted)
    ));
    assert!(
        !client
            .stop_playback_session(&mut depleted)
            .await
            .expect("already released")
    );

    let mut retry = PlaybackAttempt::new(target, 0);
    client
        .resolve_playback(&mut retry, StreamChoice::Preferred("flaky"), false)
        .await
        .expect("resolve");
    let error = client
        .stop_playback_session(&mut retry)
        .await
        .expect_err("first stop");
    assert!(matches!(error, ClientCoreError::Rpc(ref code) if code == "unavailable"));
    assert!(
        client
            .stop_playback_session(&mut retry)
            .await
            .expect("retry teardown")
    );
    let calls = mock.calls.lock().expect("calls");
    assert_eq!(calls.stops.len(), 4);
    assert_eq!(calls.stops[2], calls.stops[3]);
    assert_eq!(calls.stops[2].playback_session_id, "session-flaky");
}
