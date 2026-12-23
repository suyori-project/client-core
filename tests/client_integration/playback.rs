//! Wire fixtures for both the Rust client and Android transport.
use super::*;
use suyori_contracts::suyori::api::v1::{
    ListPlaybackOptionsRequest, ListPlaybackOptionsResponse, RankedStreamOption,
    ReportPlaybackFailureRequest, ReportPlaybackFailureResponse, StopPlaybackSessionRequest,
    StopPlaybackSessionResponse,
};
use suyori_contracts::suyori::common::v1::{CacheProgress, CacheState, DolbyVisionProfile};
use suyori_contracts::suyori::plugin::v1::{AvailabilityState, SubtitleTrack};

fn stream(choice: &str, mode: DeliveryMode) -> ResolvePlaybackResponse {
    ResolvePlaybackResponse {
        selected_option_id: choice.to_owned(),
        primary_stream: MessageField::some(MediaStreamDescriptor {
            session_id: format!("session-{choice}"),
            stream_url: format!("/media/streams/session-{choice}"),
            container: "mkv".into(),
            delivery_mode: mode.into(),
            ..Default::default()
        }),
        subtitles: vec![SubtitleTrack {
            track_id: format!("sub-{choice}"),
            url: Some(format!("/media/assets/sub-{choice}.ass")),
            font_urls: vec![format!("/media/assets/font-{choice}.ttf")],
            ..Default::default()
        }],
        font_urls: vec!["/media/assets/shared.ttf".into()],
        trace: MessageField::some(FallbackTrace {
            trace_id: "trace-1".into(),
            selected_mode: mode.into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

impl PlaybackService for MockPublicApi {
    unsupported_rpc!(fetch_subtitle, FetchSubtitleRequest, FetchSubtitleResponse);

    async fn list_playback_options<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListPlaybackOptionsRequest>,
    ) -> ServiceResult<impl Encodable<ListPlaybackOptionsResponse> + Send + use<'a>> {
        self.record_auth(&ctx);
        self.calls
            .lock()
            .expect("calls")
            .lists
            .push(request.to_owned_message());
        Ok(Response::new(ListPlaybackOptionsResponse {
            options: vec![
                RankedStreamOption {
                    option_id: "a".into(),
                    release_title: "Episode 5".into(),
                    predicted_mode: DeliveryMode::DirectStream.into(),
                    availability: AvailabilityState::InstantCached.into(),
                    audio_languages: vec!["ja".into(), "en".into()],
                    subtitle_languages: vec!["en".into()],
                    dolby_vision_profile: Some(DolbyVisionProfile::DvHdr10.into()),
                    per_episode_size_bytes: Some(5_000_000_001),
                    is_season_pack: Some(true),
                    merged_indexer_ids: vec!["i1".into(), "i2".into()],
                    ..Default::default()
                },
                RankedStreamOption {
                    option_id: "later".into(),
                    availability: AvailabilityState::UncachedDownloadRequired.into(),
                    acquisition_allowed: true,
                    cache_progress: MessageField::some(CacheProgress {
                        state: CacheState::Caching.into(),
                        progress_percent: Some(12),
                        retry_after_seconds: 1,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }))
    }

    async fn stop_playback_session<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, StopPlaybackSessionRequest>,
    ) -> ServiceResult<impl Encodable<StopPlaybackSessionResponse> + Send + use<'a>> {
        self.record_auth(&ctx);
        let req = request.to_owned_message();
        let mut calls = self.calls.lock().expect("calls");
        let reject = req.playback_session_id == "session-flaky"
            && !calls
                .stops
                .iter()
                .any(|s| s.playback_session_id == req.playback_session_id);
        calls.stops.push(req);
        if reject {
            return Err(ConnectError::unavailable("temporary stop failure"));
        }
        Ok(Response::new(StopPlaybackSessionResponse {
            released: true,
            ..Default::default()
        }))
    }

    async fn resolve_playback<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ResolvePlaybackRequest>,
    ) -> ServiceResult<impl Encodable<ResolvePlaybackResponse> + Send + use<'a>> {
        self.record_auth(&ctx);
        let req = request.to_owned_message();
        self.calls.lock().expect("calls").resolves.push(req.clone());
        let mode = if req.client.player_engine == "libmpv" {
            DeliveryMode::DirectStream
        } else {
            DeliveryMode::LosslessRemux
        };
        let id = req.preferred_option_id.as_deref().unwrap_or("a");
        let playback = if req.acquire_uncached {
            ResolvePlaybackResponse {
                cache_progress: MessageField::some(CacheProgress {
                    state: CacheState::Queued.into(),
                    retry_after_seconds: 1,
                    ..Default::default()
                }),
                acquisition_session_id: Some("reservation".into()),
                acquisition_expires_at: MessageField::some(Timestamp {
                    seconds: OffsetDateTime::now_utc().unix_timestamp() + 300,
                    ..Default::default()
                }),
                ..Default::default()
            }
        } else if req.acquisition_session_id.as_deref() == Some("reservation") {
            ResolvePlaybackResponse {
                cache_progress: MessageField::some(CacheProgress {
                    state: CacheState::Ready.into(),
                    progress_percent: Some(100),
                    ..Default::default()
                }),
                ..stream(id, mode)
            }
        } else {
            stream(id, mode)
        };
        Ok(Response::new(playback))
    }

    async fn report_playback_failure<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ReportPlaybackFailureRequest>,
    ) -> ServiceResult<impl Encodable<ReportPlaybackFailureResponse> + Send + use<'a>> {
        self.record_auth(&ctx);
        let req = request.to_owned_message();
        self.calls.lock().expect("calls").reports.push(req.clone());
        let next = match req.playback_session_id.as_str() {
            "session-a" => "b",
            "session-b" if req.exclude_option_ids == ["a"] => "c",
            _ => return Err(ConnectError::failed_precondition("no remaining option")),
        };
        Ok(Response::new(ReportPlaybackFailureResponse {
            playback: MessageField::some(stream(next, DeliveryMode::DirectStream)),
            ..Default::default()
        }))
    }

    async fn report_playback_progress<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ReportPlaybackProgressRequest>,
    ) -> ServiceResult<impl Encodable<ReportPlaybackProgressResponse> + Send + use<'a>> {
        self.calls.lock().expect("calls").progress += 1;
        Ok(Response::new(ReportPlaybackProgressResponse {
            auto_marked_watched: true,
            ..Default::default()
        }))
    }
}
