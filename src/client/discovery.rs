//! Native transport for the portable playback and catalog requests.

use suyori_contracts::connectrpc::{ConnectError, ErrorCode, client::ClientTransport};
use suyori_contracts::suyori::api::v1::{
    EvaluateSmartViewResponse, GetAiringScheduleResponse, ListPlaybackOptionsResponse,
    PlaybackFailureReason, Profile, ResolvePlaybackRequest, ResolvePlaybackResponse,
    StreamSelectionMode,
};
use suyori_contracts::suyori::common::v1::PageRequest;
use time::OffsetDateTime;

use super::SuyoriClient;
use crate::ClientCoreError;
use crate::catalog::{AiringSchedule, SequelsYouMissed};
use crate::playback::{
    PlaybackAttempt, PlaybackTarget, StreamChoice, resolve_playback_media_urls,
    update_stream_selection_mode,
};

impl<T> SuyoriClient<T>
where
    T: ClientTransport + Clone,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    /// Inspect options without starting playback or reserving media.
    pub async fn list_playback_options(
        &self,
        target: &PlaybackTarget,
        bypass_discovery_cache: bool,
    ) -> Result<ListPlaybackOptionsResponse, ClientCoreError> {
        Ok(self
            .playback()
            .list_playback_options(target.list_playback_options(bypass_discovery_cache))
            .await
            .map_err(rpc_error)?
            .into_owned())
    }

    /// Update the mode using a fresh copy of the profile's other preferences.
    pub async fn update_stream_selection_mode(
        &self,
        profile: &Profile,
        mode: StreamSelectionMode,
    ) -> Result<Profile, ClientCoreError> {
        self.profiles()
            .update_playback_preferences(update_stream_selection_mode(profile, mode)?)
            .await
            .map_err(rpc_error)?
            .into_owned()
            .profile
            .into_option()
            .filter(|p| p.profile_id == profile.profile_id)
            .ok_or(ClientCoreError::InvalidPlayback)
    }

    /// Open a playback session or start an explicit Cache & Play request.
    pub async fn resolve_playback(
        &self,
        attempt: &mut PlaybackAttempt,
        choice: StreamChoice<'_>,
        bypass_discovery_cache: bool,
    ) -> Result<ResolvePlaybackResponse, ClientCoreError> {
        let request = attempt.resolve_playback(choice, bypass_discovery_cache)?;
        self.resolve(attempt, request).await
    }

    /// Observe a pending reservation once. Schedule using [`PlaybackAttempt::poll_window`].
    pub async fn poll_cache_progress(
        &self,
        attempt: &mut PlaybackAttempt,
    ) -> Result<ResolvePlaybackResponse, ClientCoreError> {
        let request = attempt.poll_cache_progress(OffsetDateTime::now_utc())?;
        self.resolve(attempt, request).await
    }

    async fn resolve(
        &self,
        attempt: &mut PlaybackAttempt,
        request: ResolvePlaybackRequest,
    ) -> Result<ResolvePlaybackResponse, ClientCoreError> {
        let polling = request.acquisition_session_id.is_some();
        let mut playback = match self.playback().resolve_playback(request).await {
            Ok(result) => result.into_owned(),
            Err(error) => {
                if polling
                    && matches!(
                        error.code,
                        ErrorCode::Unavailable
                            | ErrorCode::DeadlineExceeded
                            | ErrorCode::ResourceExhausted
                            | ErrorCode::Aborted
                            | ErrorCode::Unauthenticated
                    )
                {
                    attempt.poll_failed(OffsetDateTime::now_utc())?;
                }
                return Err(rpc_error(error));
            }
        };
        attempt.accept_playback(&playback, OffsetDateTime::now_utc())?;
        self.resolve_response_urls(attempt, &mut playback)?;
        Ok(playback)
    }

    fn resolve_response_urls(
        &self,
        attempt: &mut PlaybackAttempt,
        playback: &mut ResolvePlaybackResponse,
    ) -> Result<(), ClientCoreError> {
        let base_url = self.config.base_uri().to_string();
        if let Err(err) = resolve_playback_media_urls(&base_url, playback) {
            if let Some(session_id) = playback
                .primary_stream
                .as_option()
                .map(|s| s.session_id.clone())
                .filter(|s| !s.trim().is_empty())
            {
                attempt.retain_stop(session_id);
            }
            return Err(err);
        }
        Ok(())
    }

    /// Replace a failed session once per player error. On local exhaustion,
    /// release the last stream without opening another one.
    pub async fn report_playback_failure_and_failover(
        &self,
        attempt: &mut PlaybackAttempt,
        failed_session_id: &str,
        reason: PlaybackFailureReason,
    ) -> Result<ResolvePlaybackResponse, ClientCoreError> {
        let report = match attempt.report_playback_failure_and_failover(failed_session_id, reason) {
            Err(ClientCoreError::FailoverExhausted) => {
                self.stop_playback_session(attempt).await?;
                return Err(ClientCoreError::FailoverExhausted);
            }
            result => result?,
        };
        let mut playback = match self.playback().report_playback_failure(report).await {
            Ok(result) => result
                .into_owned()
                .playback
                .into_option()
                .ok_or(ClientCoreError::InvalidPlayback)?,
            Err(error) if error.code == ErrorCode::FailedPrecondition => {
                attempt.no_replacement()?;
                return Err(ClientCoreError::FailoverExhausted);
            }
            Err(error) => return Err(rpc_error(error)),
        };
        attempt.accept_playback(&playback, OffsetDateTime::now_utc())?;
        self.resolve_response_urls(attempt, &mut playback)?;
        Ok(playback)
    }

    /// Stop a stream or cancel a reservation. Returns false if nothing was released.
    pub async fn stop_playback_session(
        &self,
        attempt: &mut PlaybackAttempt,
    ) -> Result<bool, ClientCoreError> {
        let Some(request) = attempt.stop_playback_session() else {
            return Ok(false);
        };
        let session = request.playback_session_id.clone();
        match self.playback().stop_playback_session(request).await {
            Ok(result) => Ok(result.into_owned().released),
            Err(error) => {
                attempt.retain_stop(session);
                Err(rpc_error(error))
            }
        }
    }

    /// Fetch a page of airings with the requested profile overlay.
    pub async fn get_airing_schedule(
        &self,
        schedule: &AiringSchedule,
        page: Option<PageRequest>,
    ) -> Result<GetAiringScheduleResponse, ClientCoreError> {
        let response = self
            .media()
            .get_airing_schedule(schedule.get_airing_schedule(page))
            .await
            .map_err(rpc_error)?
            .into_owned();
        schedule.validate(&response)?;
        Ok(response)
    }

    /// Fetch a page of Core's configured sequel recommendations.
    pub async fn sequels_you_missed(
        &self,
        view: &SequelsYouMissed,
        page: Option<PageRequest>,
    ) -> Result<EvaluateSmartViewResponse, ClientCoreError> {
        let response = self
            .views()
            .evaluate_smart_view(view.sequels_you_missed(page))
            .await
            .map_err(rpc_error)?
            .into_owned();
        view.validate(&response)?;
        Ok(response)
    }
}

fn rpc_error(error: ConnectError) -> ClientCoreError {
    ClientCoreError::Rpc(error.code.as_str().to_owned())
}
