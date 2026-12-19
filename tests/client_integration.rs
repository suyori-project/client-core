use std::sync::{Arc, Mutex};

use suyori_client_core::capabilities::desktop_libmpv;
use suyori_client_core::client::SuyoriClient;
use suyori_client_core::offline_queue::{
    EpisodeProgressMutation, LibraryUpdateMutation, OfflineProgressQueue, OfflineWatchStatus,
};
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
    EvaluateSmartViewRequest, EvaluateSmartViewResponse, FinishLoginRequest, FinishLoginResponse,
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

impl AuthService for MockPublicApi {
    unsupported_rpc!(
        refresh_session,
        RefreshSessionRequest,
        RefreshSessionResponse
    );
    unsupported_rpc!(logout, LogoutRequest, LogoutResponse);
    unsupported_rpc!(
        get_current_user,
        GetCurrentUserRequest,
        GetCurrentUserResponse
    );

    async fn list_auth_providers<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ListAuthProvidersRequest>,
    ) -> ServiceResult<impl Encodable<ListAuthProvidersResponse> + Send + use<'a>> {
        Ok(Response::new(ListAuthProvidersResponse {
            providers: vec![AuthProviderInfo {
                plugin_id: "identity_oidc".to_owned(),
                display_name: "OIDC".to_owned(),
                supports_oidc_pkce: true,
                supports_device_flow: true,
                ..Default::default()
            }],
            ..Default::default()
        }))
    }

    async fn begin_login<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, BeginLoginRequest>,
    ) -> ServiceResult<impl Encodable<BeginLoginResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        Ok(Response::new(BeginLoginResponse {
            authorization_url: format!(
                "https://id.example.org/authorize?code_challenge={}",
                req.code_challenge
            ),
            state: "state-123".to_owned(),
            ..Default::default()
        }))
    }

    async fn finish_login<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, FinishLoginRequest>,
    ) -> ServiceResult<impl Encodable<FinishLoginResponse> + Send + use<'a>> {
        Ok(Response::new(FinishLoginResponse {
            tokens: MessageField::some(SessionTokens {
                access_token: "token-abc".to_owned(),
                refresh_token: "refresh-xyz".to_owned(),
                expires_at: MessageField::some(Timestamp {
                    seconds: 1_800_003_600,
                    nanos: 0,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            user: MessageField::some(UserAccount {
                user_id: "user-1".to_owned(),
                username: "alex".to_owned(),
                display_name: "Alex".to_owned(),
                roles: vec!["member".to_owned()],
                can_manage_multiple_profiles: true,
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn begin_device_login<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, BeginDeviceLoginRequest>,
    ) -> ServiceResult<impl Encodable<BeginDeviceLoginResponse> + Send + use<'a>> {
        Err::<Response<BeginDeviceLoginResponse>, _>(ConnectError::unimplemented(
            "not used in test",
        ))
    }

    async fn poll_device_login<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, PollDeviceLoginRequest>,
    ) -> ServiceResult<impl Encodable<PollDeviceLoginResponse> + Send + use<'a>> {
        Err::<Response<PollDeviceLoginResponse>, _>(ConnectError::unimplemented("not used in test"))
    }
}

impl ProfileService for MockPublicApi {
    unsupported_rpc!(update_profile, UpdateProfileRequest, UpdateProfileResponse);
    unsupported_rpc!(delete_profile, DeleteProfileRequest, DeleteProfileResponse);

    async fn list_profiles<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, ListProfilesRequest>,
    ) -> ServiceResult<impl Encodable<ListProfilesResponse> + Send + use<'a>> {
        self.record_auth(&ctx);
        Ok(Response::new(ListProfilesResponse {
            profiles: vec![Profile {
                profile_id: "prof-1".to_owned(),
                user_id: "user-1".to_owned(),
                name: "Default".to_owned(),
                is_default: true,
                ..Default::default()
            }],
            ..Default::default()
        }))
    }

    async fn create_profile<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, CreateProfileRequest>,
    ) -> ServiceResult<impl Encodable<CreateProfileResponse> + Send + use<'a>> {
        Err::<Response<CreateProfileResponse>, _>(ConnectError::unimplemented("not used in test"))
    }

    async fn update_playback_preferences<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, UpdatePlaybackPreferencesRequest>,
    ) -> ServiceResult<impl Encodable<UpdatePlaybackPreferencesResponse> + Send + use<'a>> {
        Err::<Response<UpdatePlaybackPreferencesResponse>, _>(ConnectError::unimplemented(
            "not used in test",
        ))
    }

    async fn start_profile_tracker_o_auth<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, StartProfileTrackerOAuthRequest>,
    ) -> ServiceResult<impl Encodable<StartProfileTrackerOAuthResponse> + Send + use<'a>> {
        Err::<Response<StartProfileTrackerOAuthResponse>, _>(ConnectError::unimplemented(
            "not used in test",
        ))
    }

    async fn complete_profile_tracker_o_auth<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, CompleteProfileTrackerOAuthRequest>,
    ) -> ServiceResult<impl Encodable<CompleteProfileTrackerOAuthResponse> + Send + use<'a>> {
        Err::<Response<CompleteProfileTrackerOAuthResponse>, _>(ConnectError::unimplemented(
            "not used in test",
        ))
    }

    async fn unlink_profile_tracker<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, UnlinkProfileTrackerRequest>,
    ) -> ServiceResult<impl Encodable<UnlinkProfileTrackerResponse> + Send + use<'a>> {
        Err::<Response<UnlinkProfileTrackerResponse>, _>(ConnectError::unimplemented(
            "not used in test",
        ))
    }
}

impl LibraryService for MockPublicApi {
    unsupported_rpc!(
        delete_library_entry,
        DeleteLibraryEntryRequest,
        DeleteLibraryEntryResponse
    );
    unsupported_rpc!(
        list_sync_conflicts,
        ListSyncConflictsRequest,
        ListSyncConflictsResponse
    );
    unsupported_rpc!(
        trigger_library_sync,
        TriggerLibrarySyncRequest,
        TriggerLibrarySyncResponse
    );

    async fn get_library_entry<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetLibraryEntryRequest>,
    ) -> ServiceResult<impl Encodable<GetLibraryEntryResponse> + Send + use<'a>> {
        Ok(Response::new(GetLibraryEntryResponse::default()))
    }

    async fn list_library_entries<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ListLibraryEntriesRequest>,
    ) -> ServiceResult<impl Encodable<ListLibraryEntriesResponse> + Send + use<'a>> {
        Ok(Response::new(ListLibraryEntriesResponse::default()))
    }

    async fn update_library_entry<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, UpdateLibraryEntryRequest>,
    ) -> ServiceResult<impl Encodable<UpdateLibraryEntryResponse> + Send + use<'a>> {
        self.record_auth(&ctx);
        let req = request.to_owned_message();
        self.seen_idempotency_keys
            .lock()
            .expect("lock keys")
            .push(req.idempotency_key);
        Ok(Response::new(UpdateLibraryEntryResponse {
            entry: MessageField::some(LibraryEntry {
                profile_id: req.profile_id,
                status: req
                    .status
                    .unwrap_or_else(|| EnumValue::from(WatchStatus::WATCH_STATUS_WATCHING)),
                score_normalized: req.score_normalized,
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn mark_episode_watched<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, MarkEpisodeWatchedRequest>,
    ) -> ServiceResult<impl Encodable<MarkEpisodeWatchedResponse> + Send + use<'a>> {
        self.record_auth(&ctx);
        let req = request.to_owned_message();
        self.seen_idempotency_keys
            .lock()
            .expect("lock keys")
            .push(req.idempotency_key);
        Ok(Response::new(MarkEpisodeWatchedResponse {
            entry: MessageField::some(LibraryEntry {
                profile_id: req.profile_id,
                progress_count: 1,
                watched_episode_ids: vec![req.canonical_episode_id],
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn resolve_sync_conflict<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ResolveSyncConflictRequest>,
    ) -> ServiceResult<impl Encodable<ResolveSyncConflictResponse> + Send + use<'a>> {
        Err::<Response<ResolveSyncConflictResponse>, _>(ConnectError::unimplemented(
            "not used in test",
        ))
    }
}

impl MediaService for MockPublicApi {
    async fn get_media<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, GetMediaRequest>,
    ) -> ServiceResult<impl Encodable<GetMediaResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        Ok(Response::new(GetMediaResponse {
            media: MessageField::some(CanonicalMedia {
                r#ref: MessageField::some(CanonicalRef {
                    canonical_id: req.canonical_media_id,
                    domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn search_media<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, SearchMediaRequest>,
    ) -> ServiceResult<impl Encodable<SearchMediaResponse> + Send + use<'a>> {
        Ok(Response::new(SearchMediaResponse::default()))
    }
}

impl ViewService for MockPublicApi {
    async fn get_layout<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, GetLayoutRequest>,
    ) -> ServiceResult<impl Encodable<GetLayoutResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        Ok(Response::new(GetLayoutResponse {
            shelves: vec![RenderedShelf {
                shelf_id: "home_continue_watching".to_owned(),
                title: "Continue Watching".to_owned(),
                placement: req.placement,
                ..Default::default()
            }],
            profile_customization_allowed: true,
            ..Default::default()
        }))
    }

    async fn evaluate_smart_view<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, EvaluateSmartViewRequest>,
    ) -> ServiceResult<impl Encodable<EvaluateSmartViewResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        Ok(Response::new(EvaluateSmartViewResponse {
            view_id: req.view_id,
            title: "Next Up".to_owned(),
            ..Default::default()
        }))
    }
}

impl PlaybackService for MockPublicApi {
    unsupported_rpc!(fetch_subtitle, FetchSubtitleRequest, FetchSubtitleResponse);
    unsupported_rpc!(
        stop_playback_session,
        StopPlaybackSessionRequest,
        StopPlaybackSessionResponse
    );

    async fn resolve_playback<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, ResolvePlaybackRequest>,
    ) -> ServiceResult<impl Encodable<ResolvePlaybackResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        let client = req.client.into_option().expect("client capabilities");
        let mode = if client.player_engine == "libmpv" {
            DeliveryMode::DELIVERY_MODE_DIRECT_REDIRECT
        } else {
            DeliveryMode::DELIVERY_MODE_LOSSLESS_REMUX
        };
        Ok(Response::new(ResolvePlaybackResponse {
            primary_stream: MessageField::some(MediaStreamDescriptor {
                stream_url: "https://media.example.org/stream.mkv".to_owned(),
                container: "mkv".to_owned(),
                ..Default::default()
            }),
            trace: MessageField::some(FallbackTrace {
                trace_id: "trace-1".to_owned(),
                selected_mode: EnumValue::from(mode),
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn report_playback_progress<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ReportPlaybackProgressRequest>,
    ) -> ServiceResult<impl Encodable<ReportPlaybackProgressResponse> + Send + use<'a>> {
        Ok(Response::new(ReportPlaybackProgressResponse {
            auto_marked_watched: true,
            ..Default::default()
        }))
    }
}

impl WatchTogetherService for MockPublicApi {
    unsupported_rpc!(get_server_time, GetServerTimeRequest, GetServerTimeResponse);

    async fn create_watch_together_room<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, CreateWatchTogetherRoomRequest>,
    ) -> ServiceResult<impl Encodable<CreateWatchTogetherRoomResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        Ok(Response::new(CreateWatchTogetherRoomResponse {
            room: MessageField::some(WatchTogetherRoom {
                room_id: "room-42".to_owned(),
                host_profile_id: req.profile_id,
                playing: true,
                position_seconds: 120.0,
                playback_rate: 1.0,
                revision: 1,
                state_timestamp: MessageField::some(Timestamp {
                    seconds: 1_800_000_000,
                    nanos: 0,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn join_watch_together_room<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, JoinWatchTogetherRoomRequest>,
    ) -> ServiceResult<impl Encodable<JoinWatchTogetherRoomResponse> + Send + use<'a>> {
        Err::<Response<JoinWatchTogetherRoomResponse>, _>(ConnectError::unimplemented(
            "not used in test",
        ))
    }

    async fn sync_watch_together_state<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, SyncWatchTogetherStateRequest>,
    ) -> ServiceResult<impl Encodable<SyncWatchTogetherStateResponse> + Send + use<'a>> {
        Err::<Response<SyncWatchTogetherStateResponse>, _>(ConnectError::unimplemented(
            "not used in test",
        ))
    }

    async fn leave_watch_together_room<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, LeaveWatchTogetherRoomRequest>,
    ) -> ServiceResult<impl Encodable<LeaveWatchTogetherRoomResponse> + Send + use<'a>> {
        Ok(Response::new(LeaveWatchTogetherRoomResponse::default()))
    }
}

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
}
