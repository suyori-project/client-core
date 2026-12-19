//! Disconnect, persist, replay and retry real progress requests.

use std::time::Duration;

use suyori_client_core::offline_queue::{EpisodeProgressMutation, OfflineProgressQueue};
use suyori_contracts::suyori::api::v1::GetLibraryEntryRequest;
use time::OffsetDateTime;
use tokio::net::TcpListener;

use super::{Api, Gate, playback::Media};

pub async fn check(api: &Api, media: &Media, ca: &[u8]) -> Gate<()> {
    let mut queue = OfflineProgressQueue::new();
    let mutation = EpisodeProgressMutation {
        profile_id: media.profile_id.clone(),
        canonical_media_id: media.media_id.clone(),
        canonical_episode_id: media.first.clone(),
        watched: false,
        position_seconds: Some(21.0),
        duration_seconds: Some(100.0),
        paused: true,
        playback_session_id: None,
    };
    let key = queue
        .enqueue_episode_progress(mutation.clone(), OffsetDateTime::now_utc())
        .map_err(|_| "enqueue failed")?;
    let lost_ack = queue
        .to_json()
        .map_err(|_| "cannot persist pending progress")?;

    // Accept TCP and drop the connection before TLS. No credentials leave the
    // host during this step, and the real transport must report a retry.
    let socket = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| "cannot bind outage fixture")?;
    let addr = socket
        .local_addr()
        .map_err(|_| "cannot query outage port")?;
    let disconnect = tokio::spawn(async move {
        drop(socket.accept().await);
    });
    let offline = Api::connect_https_with_ca(&format!("https://{addr}"), ca)
        .map_err(|_| "cannot configure outage client")?
        .with_default_timeout(Duration::from_secs(5));
    let report = offline
        .flush_offline_queue(&mut queue, OffsetDateTime::now_utc())
        .await;
    disconnect.await.map_err(|_| "outage fixture failed")?;
    if report.retried != 1 || queue.len() != 1 {
        return Err("offline mutation was lost");
    }

    let snapshot = queue.to_json().map_err(|_| "cannot serialize retry")?;
    let mut restored =
        OfflineProgressQueue::from_json(&snapshot).map_err(|_| "cannot restore retry")?;
    if !restored.iter().any(|item| item.idempotency_key == key) {
        return Err("retry changed the mutation key");
    }
    tokio::time::sleep(Duration::from_millis(2100)).await;
    flush_one(api, &mut restored).await?;
    let mut duplicate = OfflineProgressQueue::from_json(&lost_ack)
        .map_err(|_| "cannot restore an unacknowledged write")?;
    flush_one(api, &mut duplicate).await?;
    check_unwatched(api, media).await?;

    restored
        .enqueue_episode_progress(
            EpisodeProgressMutation {
                position_seconds: Some(91.0),
                ..mutation.clone()
            },
            OffsetDateTime::now_utc(),
        )
        .map_err(|_| "cannot enqueue unwatched late seek")?;
    flush_one(api, &mut restored).await?;
    check_unwatched(api, media).await?;

    restored
        .enqueue_episode_progress(
            EpisodeProgressMutation {
                canonical_episode_id: "invalid".into(),
                ..mutation
            },
            OffsetDateTime::now_utc(),
        )
        .map_err(|_| "cannot enqueue invalid episode")?;
    let rejected = api
        .flush_offline_queue(&mut restored, OffsetDateTime::now_utc())
        .await;
    if rejected.dropped != 1 || !restored.is_empty() {
        return Err("permanent rejection was not discarded");
    }
    println!(
        "Disconnected replay, duplicate retry, unwatched progress and permanent rejection passed"
    );
    Ok(())
}

async fn flush_one(api: &Api, queue: &mut OfflineProgressQueue) -> Gate<()> {
    let report = api
        .flush_offline_queue(queue, OffsetDateTime::now_utc())
        .await;
    if report.acknowledged != 1 || !queue.is_empty() {
        return Err("progress replay failed");
    }
    Ok(())
}

async fn check_unwatched(api: &Api, media: &Media) -> Gate<()> {
    let entry = api
        .library()
        .get_library_entry(GetLibraryEntryRequest {
            profile_id: media.profile_id.clone(),
            canonical_media_id: media.media_id.clone(),
            ..Default::default()
        })
        .await
        .map_err(|_| "library read failed")?
        .into_view()
        .to_owned_message()
        .entry
        .into_option()
        .ok_or("missing library entry")?;
    if entry.progress_count != 0 || entry.watched_episode_ids.contains(&media.first) {
        return Err("unwatched episode was marked watched");
    }
    Ok(())
}
