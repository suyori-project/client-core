//! Identity and profile fixtures.
use super::*;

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
        ctx: RequestContext,
        request: ServiceRequest<'_, UpdatePlaybackPreferencesRequest>,
    ) -> ServiceResult<impl Encodable<UpdatePlaybackPreferencesResponse> + Send + use<'a>> {
        self.record_auth(&ctx);
        let request = request.to_owned_message();
        Ok(Response::new(UpdatePlaybackPreferencesResponse {
            profile: MessageField::some(Profile {
                profile_id: request.profile_id,
                playback_preferences: request.preferences,
                ..Default::default()
            }),
            ..Default::default()
        }))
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
