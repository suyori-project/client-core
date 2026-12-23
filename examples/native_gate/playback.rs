//! Exercise the same ResolvePlayback and teardown calls as the native apps.

use std::fs::File;

use suyori_client_core::capabilities::{android_media3, desktop_libmpv};
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::suyori::api::v1::{
    GetMediaRequest, ListProfilesRequest, ResolvePlaybackRequest, SearchMediaRequest,
    StopPlaybackSessionRequest,
};
use suyori_contracts::suyori::common::v1::{ClientCapabilities, DeliveryMode};

use super::{Api, Gate};

pub type Capabilities = [ClientCapabilities; 2];

pub struct Media {
    pub profile_id: String,
    pub media_id: String,
    pub first: String,
    fourth: String,
}

pub fn capabilities(paths: &[String]) -> Gate<Capabilities> {
    let read = |path| {
        let file = File::open(path).map_err(|_| "missing capabilities file")?;
        serde_json::from_reader(file).map_err(|_| "invalid client capability JSON")
    };
    let clients = match paths {
        [] => [desktop_libmpv("desktop"), android_media3("android")],
        [desktop, android] => [read(desktop)?, read(android)?],
        _ => return Err("supply two native capability files or neither"),
    };
    for (caps, platform) in clients.iter().zip(["desktop", "android"]) {
        if caps.platform != platform
            || caps.max_bit_depth < 10
            || !caps.direct_containers.iter().any(|s| s == "mkv")
            || !caps.video_codecs.iter().any(|s| s == "hevc")
            || !caps.subtitle_formats.iter().any(|s| s == "ass")
        {
            return Err("missing required native MKV, HEVC Main 10 or ASS capability");
        }
    }
    Ok(clients)
}

pub async fn lookup(api: &Api) -> Gate<Media> {
    let profiles = api
        .profiles()
        .list_profiles(ListProfilesRequest::default())
        .await
        .map_err(|_| "cannot load profile")?
        .into_view()
        .to_owned_message();
    let profile_id = profiles
        .profiles
        .into_iter()
        .find(|p| p.is_default)
        .ok_or("missing default profile")?
        .profile_id;

    let search = api
        .media()
        .search_media(SearchMediaRequest {
            query: "Frieren".into(),
            profile_id: profile_id.clone(),
            ..Default::default()
        })
        .await
        .map_err(|_| "catalog search failed")?
        .into_view()
        .to_owned_message();
    let media_id = search
        .items
        .into_iter()
        .find(|item| {
            item.metadata
                .titles
                .iter()
                .any(|title| title.value.contains("Frieren"))
        })
        .and_then(|item| item.r#ref.into_option())
        .ok_or("fixture series missing")?
        .canonical_id;

    let details = api
        .media()
        .get_media(GetMediaRequest {
            profile_id: profile_id.clone(),
            canonical_media_id: media_id.clone(),
            ..Default::default()
        })
        .await
        .map_err(|_| "media lookup failed")?
        .into_view()
        .to_owned_message();
    let episode = |number| {
        details
            .episodes
            .iter()
            .find(|ep| ep.episode_ref.episode_number == Some(number))
            .map(|ep| ep.episode_ref.canonical_episode_id.clone())
            .ok_or(if number == 1 {
                "missing first fixture episode"
            } else {
                "missing fourth fixture episode"
            })
    };
    Ok(Media {
        profile_id,
        media_id,
        first: episode(1)?,
        fourth: episode(4)?,
    })
}

pub async fn direct(api: &Api, media: &Media, caps: ClientCapabilities) -> Gate<()> {
    let platform = caps.platform.clone();
    let playback = api
        .playback()
        .resolve_playback(ResolvePlaybackRequest {
            profile_id: media.profile_id.clone(),
            canonical_media_id: media.media_id.clone(),
            canonical_episode_id: Some(media.fourth.clone()),
            client: MessageField::some(caps),
            ..Default::default()
        })
        .await
        .map_err(|_| "ResolvePlayback failed")?
        .into_view()
        .to_owned_message();
    let stream = playback
        .primary_stream
        .into_option()
        .ok_or("missing primary stream")?;
    let stopped = api
        .playback()
        .stop_playback_session(StopPlaybackSessionRequest {
            profile_id: media.profile_id.clone(),
            playback_session_id: stream.session_id,
            ..Default::default()
        })
        .await
        .map_err(|_| "stop playback failed")?
        .into_view()
        .to_owned_message();
    if !stopped.released {
        return Err("source session was not released");
    }
    let mode = stream.delivery_mode;
    if mode != EnumValue::from(DeliveryMode::DELIVERY_MODE_DIRECT_REDIRECT)
        && mode != EnumValue::from(DeliveryMode::DELIVERY_MODE_DIRECT_STREAM)
    {
        return Err("Core chose a transform for a direct-play fixture");
    }
    if stream.container != "mkv" || stream.video_codec != "hevc" || stream.stream_url.is_empty() {
        return Err("unexpected source format");
    }
    println!("{platform} negotiated direct HEVC MKV and released the source session");
    Ok(())
}
