use std::sync::{Arc, Mutex};

use suyori_client_core::capabilities::desktop_libmpv;
use suyori_client_core::client::SuyoriClient;
use suyori_client_core::offline_queue::{
    EpisodeProgressMutation, LibraryUpdateMutation, OfflineProgressQueue, OfflineWatchStatus,
};
use suyori_client_core::playback::{episode_resume_progress, library_resume_progress};
use suyori_client_core::session::{PkcePair, SessionTracker};
use suyori_client_core::watch_together::{SyncAction, WatchTogetherClockSync};
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::connectrpc::{
    ConnectError, Encodable, RequestContext, Response, Router, ServiceRequest, ServiceResult,
};
use suyori_contracts::suyori::api::v1::{
    AuthProviderInfo, AuthService, AuthServiceExt, BeginDeviceLoginRequest,
    BeginDeviceLoginResponse, BeginLoginRequest, BeginLoginResponse, CanonicalMedia,
    CompleteProfileTrackerOAuthRequest, CompleteProfileTrackerOAuthResponse, CreateProfileRequest,
    CreateProfileResponse, CreateWatchTogetherRoomRequest, CreateWatchTogetherRoomResponse,
    DataPortabilityServiceExt, EvaluateSmartViewRequest, EvaluateSmartViewResponse,
    ExportUserDataRequest, ExportUserDataResponse, FinishLoginRequest, FinishLoginResponse,
    GetLayoutRequest, GetLayoutResponse, GetLibraryEntryRequest, GetLibraryEntryResponse,
    GetMediaRequest, GetMediaResponse, JoinWatchTogetherRoomRequest, JoinWatchTogetherRoomResponse,
    LeaveWatchTogetherRoomRequest, LeaveWatchTogetherRoomResponse, LibraryEntry, LibraryService,
    LibraryServiceExt, ListAuthProvidersRequest, ListAuthProvidersResponse,
    ListLibraryEntriesRequest, ListLibraryEntriesResponse, ListProfilesRequest,
    ListProfilesResponse, MarkEpisodeWatchedRequest, MarkEpisodeWatchedResponse, MediaService,
    MediaServiceExt, PlaybackService, PlaybackServiceExt, PollDeviceLoginRequest,
    PollDeviceLoginResponse, Profile, ProfileService, ProfileServiceExt, RenderedShelf,
    ReportPlaybackProgressRequest, ReportPlaybackProgressResponse, ResolvePlaybackRequest,
    ResolvePlaybackResponse, ResolveSyncConflictRequest, ResolveSyncConflictResponse,
    SearchMediaRequest, SearchMediaResponse, SessionTokens, StartProfileTrackerOAuthRequest,
    StartProfileTrackerOAuthResponse, SyncWatchTogetherStateRequest,
    SyncWatchTogetherStateResponse, UnlinkProfileTrackerRequest, UnlinkProfileTrackerResponse,
    UpdateLibraryEntryRequest, UpdateLibraryEntryResponse, UpdatePlaybackPreferencesRequest,
    UpdatePlaybackPreferencesResponse, UserAccount, ViewService, ViewServiceExt, WatchTogetherRoom,
    WatchTogetherService, WatchTogetherServiceExt,
};
use suyori_contracts::suyori::common::v1::{
    CanonicalRef, DeliveryMode, FallbackTrace, MediaDomain, WatchStatus,
};
use suyori_contracts::suyori::plugin::v1::MediaStreamDescriptor;
use time::{Duration, OffsetDateTime};

#[derive(Default)]
struct MockPublicApi {
    calls: Mutex<wire::Calls>,
    seen_idempotency_keys: Mutex<Vec<String>>,
    seen_auth_headers: Mutex<Vec<Option<String>>>,
}

impl MockPublicApi {
    fn record_auth(&self, ctx: &RequestContext) {
        let header = ctx
            .header(http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        self.seen_auth_headers
            .lock()
            .expect("lock auth headers")
            .push(header);
    }
}

// Keep unused methods explicit when extending the public API exercised by this fixture.
macro_rules! unsupported_rpc {
    ($method:ident, $request:ident, $response:ident) => {
        async fn $method<'a>(
            &'a self,
            _ctx: RequestContext,
            _request: ServiceRequest<'_, suyori_contracts::suyori::api::v1::$request>,
        ) -> ServiceResult<
            impl Encodable<suyori_contracts::suyori::api::v1::$response> + Send + use<'a>,
        > {
            Err::<Response<suyori_contracts::suyori::api::v1::$response>, _>(
                ConnectError::unimplemented(stringify!($method)),
            )
        }
    };
}

#[path = "client_integration/accounts.rs"]
mod accounts;
#[path = "client_integration/media.rs"]
mod media;

#[path = "client_integration/playback.rs"]
mod playback;
#[path = "client_integration/wire.rs"]
mod wire;

#[tokio::test]
async fn suyori_client_in_memory_exercises_all_seven_services_and_offline_flush() {
    let mock = Arc::new(MockPublicApi::default());
    let router = Router::new();
    let router = AuthServiceExt::register(mock.clone(), router);
    let router = ProfileServiceExt::register(mock.clone(), router);
    let router = LibraryServiceExt::register(mock.clone(), router);
    let router = MediaServiceExt::register(mock.clone(), router);
    let router = ViewServiceExt::register(mock.clone(), router);
    let router = PlaybackServiceExt::register(mock.clone(), router);
    let router = WatchTogetherServiceExt::register(mock.clone(), router);
    let router = DataPortabilityServiceExt::register(mock.clone(), router);

    let anon_client = SuyoriClient::in_memory(router).expect("in-memory client");

    // 1. AuthService + PKCE S256 + SessionTracker
    let providers = anon_client
        .auth()
        .list_auth_providers(ListAuthProvidersRequest::default())
        .await
        .expect("list auth providers")
        .into_owned();
    assert_eq!(providers.providers.len(), 1);
    assert!(providers.providers[0].supports_oidc_pkce);

    let pkce = PkcePair::generate().expect("generate pkce");
    let begin = anon_client
        .auth()
        .begin_login(BeginLoginRequest {
            plugin_id: "identity_oidc".to_owned(),
            redirect_uri: "suyori://callback".to_owned(),
            code_challenge: pkce.challenge().to_owned(),
            ..Default::default()
        })
        .await
        .expect("begin login")
        .into_owned();
    assert!(begin.authorization_url.contains(pkce.challenge()));

    let finish = anon_client
        .auth()
        .finish_login(FinishLoginRequest {
            plugin_id: "identity_oidc".to_owned(),
            code: "auth-code".to_owned(),
            state: begin.state,
            redirect_uri: "suyori://callback".to_owned(),
            code_verifier: pkce.verifier().to_owned(),
            ..Default::default()
        })
        .await
        .expect("finish login")
        .into_owned();
    let session =
        SessionTracker::from_proto(finish.tokens.as_option().expect("tokens")).expect("session");
    let client = anon_client
        .with_bearer_token(session.access_token())
        .expect("attach bearer token");

    // 2. ProfileService (verifies bearer token propagation)
    let profiles = client
        .profiles()
        .list_profiles(ListProfilesRequest::default())
        .await
        .expect("list profiles")
        .into_owned();
    assert_eq!(profiles.profiles[0].profile_id, "prof-1");

    // 3. MediaService & 4. ViewService
    let media = client
        .media()
        .get_media(GetMediaRequest {
            profile_id: "prof-1".to_owned(),
            canonical_media_id: "media-01".to_owned(),
            ..Default::default()
        })
        .await
        .expect("get media")
        .into_owned();
    let ep_resume = episode_resume_progress(&media, Some("ep-01")).expect("episode resume");
    assert_eq!(ep_resume.position_seconds, 420.0);
    let lib_resume = library_resume_progress(
        media
            .media
            .as_option()
            .expect("media")
            .profile_entry
            .as_option()
            .expect("entry"),
    )
    .expect("library resume");
    assert_eq!(lib_resume.position_seconds, 420.0);
    assert_eq!(
        media
            .media
            .into_option()
            .expect("media")
            .r#ref
            .into_option()
            .expect("ref")
            .canonical_id,
        "media-01"
    );

    let layout = client
        .views()
        .get_layout(GetLayoutRequest {
            profile_id: "prof-1".to_owned(),
            placement: "home".to_owned(),
            items_per_shelf: 20,
            ..Default::default()
        })
        .await
        .expect("get layout")
        .into_owned();
    assert_eq!(layout.shelves[0].shelf_id, "home_continue_watching");

    // 5. PlaybackService with declarative desktop_libmpv capabilities
    let resolved = client
        .playback()
        .resolve_playback(ResolvePlaybackRequest {
            profile_id: "prof-1".to_owned(),
            canonical_media_id: "media-01".to_owned(),
            canonical_episode_id: Some("ep-01".to_owned()),
            client: MessageField::some(desktop_libmpv("desktop-1")),
            ..Default::default()
        })
        .await
        .expect("resolve playback")
        .into_owned();
    assert_eq!(
        resolved.trace.into_option().expect("trace").selected_mode,
        EnumValue::from(DeliveryMode::DELIVERY_MODE_DIRECT_REDIRECT)
    );

    // 6. LibraryService via OfflineProgressQueue::flush_offline_queue
    let now = OffsetDateTime::from_unix_timestamp(1_800_000_000).expect("now");
    let mut queue = OfflineProgressQueue::new();
    let ep_key = queue
        .enqueue_episode_progress(
            EpisodeProgressMutation {
                profile_id: "prof-1".to_owned(),
                canonical_media_id: "media-01".to_owned(),
                canonical_episode_id: "ep-01".to_owned(),
                watched: true,
                position_seconds: Some(1380.0),
                duration_seconds: Some(1440.0),
                paused: false,
                playback_session_id: None,
            },
            now,
        )
        .expect("enqueue ep");
    let lib_key = queue
        .enqueue_library_update(
            LibraryUpdateMutation {
                profile_id: "prof-1".to_owned(),
                canonical_media_id: "media-01".to_owned(),
                status: Some(OfflineWatchStatus::Watching),
                score_normalized: Some(85),
                rewatch_count: None,
                notes: None,
                is_private: None,
                custom_lists: None,
            },
            now,
        )
        .expect("enqueue lib");

    let report = client.flush_offline_queue(&mut queue, now).await;
    assert_eq!(report.acknowledged, 2);
    assert_eq!(report.retried, 0);
    assert!(queue.is_empty());
    assert_eq!(
        *mock.seen_idempotency_keys.lock().expect("keys"),
        vec![ep_key, lib_key]
    );
    assert!(
        mock.seen_auth_headers
            .lock()
            .expect("headers")
            .iter()
            .all(|h| h.as_deref() == Some("Bearer token-abc"))
    );

    // 7. WatchTogetherService + WatchTogetherClockSync
    let room = client
        .watch_together()
        .create_watch_together_room(CreateWatchTogetherRoomRequest {
            profile_id: "prof-1".to_owned(),
            canonical_media_id: "media-01".to_owned(),
            canonical_episode_id: Some("ep-01".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create room")
        .into_owned()
        .room
        .into_option()
        .expect("room");
    let mut clock = WatchTogetherClockSync::default();
    let decision = clock
        .evaluate(&room, true, 125.0, now + Duration::seconds(10))
        .expect("evaluate clock");
    // Projected = 130.0s, local = 125.0s -> drift = +5.0s -> HardSeek to 130.0s.
    assert_eq!(
        decision.action,
        SyncAction::HardSeek {
            target_position_seconds: 130.0,
            target_rate: 1.0,
            play: true,
        }
    );

    // 8. DataPortabilityService via SuyoriClient::portability()
    let mut export_stream = client
        .portability()
        .export_user_data(ExportUserDataRequest {
            profile_id: Some("prof-1".to_owned()),
            ..Default::default()
        })
        .await
        .expect("export user data");
    let first_chunk = export_stream
        .message::<ExportUserDataResponse>()
        .await
        .expect("chunk result")
        .expect("chunk")
        .to_owned_message();
    assert_eq!(first_chunk.archive_chunk, b"archive:prof-1");
    assert!(
        export_stream
            .message::<ExportUserDataResponse>()
            .await
            .expect("end result")
            .is_none()
    );
    assert!(
        mock.seen_auth_headers
            .lock()
            .expect("headers")
            .iter()
            .all(|h| h.as_deref() == Some("Bearer token-abc"))
    );
}
