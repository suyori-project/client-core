//! Library, catalog, playback and Watch Together fixtures.
use super::*;
use suyori_contracts::connectrpc::{InboundStream, ServiceStream, stream_iter};
use suyori_contracts::suyori::api::v1::{
    AiringScheduleEntry, DataPortabilityService, ExportUserDataRequest, ExportUserDataResponse,
    GetAiringScheduleRequest, GetAiringScheduleResponse, ImportUserDataRequest,
    ImportUserDataResponse, PlaybackResumeState,
};
use suyori_contracts::suyori::common::v1::{EpisodeRef, PageResponse};
use suyori_contracts::suyori::plugin::v1::EpisodeMetadata;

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

fn title(profile_id: Option<String>) -> CanonicalMedia {
    CanonicalMedia {
        r#ref: MessageField::some(CanonicalRef {
            canonical_id: "media".into(),
            domain: MediaDomain::Anime.into(),
            ..Default::default()
        }),
        profile_entry: profile_id
            .map(|profile_id| LibraryEntry {
                profile_id,
                status: WatchStatus::Watching.into(),
                progress_count: 4,
                ..Default::default()
            })
            .into(),
        ..Default::default()
    }
}

impl MediaService for MockPublicApi {
    async fn get_airing_schedule<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, GetAiringScheduleRequest>,
    ) -> ServiceResult<impl Encodable<GetAiringScheduleResponse> + Send + use<'a>> {
        self.record_auth(&ctx);
        let req = request.to_owned_message();
        self.calls
            .lock()
            .expect("calls")
            .schedules
            .push(req.clone());
        let entry = AiringScheduleEntry {
            media: MessageField::some(title(req.profile_id)),
            episode: MessageField::some(EpisodeMetadata {
                episode_ref: MessageField::some(EpisodeRef {
                    canonical_episode_id: "episode".into(),
                    canonical_media_id: "media".into(),
                    episode_number: Some(5),
                    ..Default::default()
                }),
                aired_at: req.start_at,
                is_filler: Some(false),
                is_recap: Some(true),
                still_url: Some("https://example.org/episode.jpg".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        Ok(Response::new(GetAiringScheduleResponse {
            entries: vec![entry],
            page: MessageField::some(PageResponse {
                next_page_token: if req.page.page_token.is_empty() {
                    "cursor".into()
                } else {
                    String::new()
                },
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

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
                profile_entry: MessageField::some(LibraryEntry {
                    profile_id: req.profile_id,
                    resume: MessageField::some(PlaybackResumeState {
                        canonical_episode_id: Some("ep-01".into()),
                        position_seconds: 420.0,
                        duration_seconds: 1440.0,
                        updated_at: Some(Timestamp {
                            seconds: 1_800_000_000,
                            nanos: 0,
                            ..Default::default()
                        })
                        .into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            episode_progress: vec![PlaybackResumeState {
                canonical_episode_id: Some("ep-01".into()),
                position_seconds: 420.0,
                duration_seconds: 1440.0,
                updated_at: Some(Timestamp {
                    seconds: 1_800_000_000,
                    nanos: 0,
                    ..Default::default()
                })
                .into(),
                ..Default::default()
            }],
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
        ctx: RequestContext,
        request: ServiceRequest<'_, EvaluateSmartViewRequest>,
    ) -> ServiceResult<impl Encodable<EvaluateSmartViewResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        self.record_auth(&ctx);
        self.calls.lock().expect("calls").views.push(req.clone());
        Ok(Response::new(EvaluateSmartViewResponse {
            view_id: req.view_id,
            title: "Sequels".into(),
            degraded: true,
            items: vec![title(None)],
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

impl DataPortabilityService for MockPublicApi {
    async fn export_user_data(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ExportUserDataRequest>,
    ) -> ServiceResult<ServiceStream<impl Encodable<ExportUserDataResponse> + Send + use<>>> {
        self.record_auth(&ctx);
        let scope = request
            .to_owned_message()
            .profile_id
            .unwrap_or_else(|| "user".to_owned());
        let payload = format!("archive:{scope}").into_bytes();
        Ok(Response::new(Box::pin(stream_iter([Ok(
            ExportUserDataResponse {
                archive_chunk: payload,
                ..Default::default()
            },
        )]))))
    }

    async fn import_user_data<'a>(
        &'a self,
        ctx: RequestContext,
        _requests: InboundStream<ImportUserDataRequest>,
    ) -> ServiceResult<impl Encodable<ImportUserDataResponse> + Send + use<'a>> {
        self.record_auth(&ctx);
        Ok(Response::new(ImportUserDataResponse {
            archive_id: "arch-01".to_owned(),
            dry_run: true,
            inserted_records: 3,
            ..Default::default()
        }))
    }
}
