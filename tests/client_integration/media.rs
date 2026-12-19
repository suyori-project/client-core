//! Library, catalog, playback and Watch Together fixtures.
use super::*;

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
