//! Calendar and sequel projections, with profile overlays.

use std::sync::Arc;

use client::catalog;
use client::suyori_contracts::buffa_types::google::protobuf::Timestamp;
use client::suyori_contracts::suyori::{api::v1 as api, common::v1 as common};
use time::OffsetDateTime;

use super::{BridgeError, ConnectRequest, decode};

pub(crate) fn millis(time: &Timestamp) -> i64 {
    time.seconds
        .saturating_mul(1000)
        .saturating_add(i64::from(time.nanos / 1_000_000))
}

fn instant(ms: i64) -> Result<OffsetDateTime, BridgeError> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .map_err(|_| BridgeError::Protocol)
}

fn page(cursor: Option<String>, size: u32) -> Option<common::PageRequest> {
    (cursor.is_some() || size != 0).then(|| common::PageRequest {
        page_token: cursor.unwrap_or_default(),
        page_size: size,
        ..Default::default()
    })
}

/// Canonical title domain. Only Anime and Show can have scheduled episodes.
#[derive(uniffi::Enum)]
pub enum MediaDomain {
    /// Anime entry.
    Anime,
    /// Non-anime series.
    Show,
    /// Non-anime film.
    Movie,
}

/// Owner's current watch state, distinct from absence in the library.
#[derive(uniffi::Enum)]
pub enum WatchStatus {
    /// Status not supplied.
    Unknown,
    /// Currently watching.
    Watching,
    /// Watching again.
    Rewatching,
    /// On hold.
    Paused,
    /// Finished.
    Completed,
    /// On the watch list.
    PlanToWatch,
    /// Stopped watching.
    Dropped,
}

/// A title belonging to the requested profile's library.
#[derive(uniffi::Record)]
pub struct Membership {
    /// Owner-scoped profile.
    pub profile_id: String,
    /// Watch state.
    pub status: WatchStatus,
    /// Number of watched episodes.
    pub progress_count: u32,
}

/// One localized title.
#[derive(uniffi::Record)]
pub struct LocalizedTitle {
    /// Language tag.
    pub language: String,
    /// Title text.
    pub value: String,
}

fn titles(values: &[common::LocalizedText]) -> Vec<LocalizedTitle> {
    values
        .iter()
        .map(|v| LocalizedTitle {
            language: v.language.clone(),
            value: v.value.clone(),
        })
        .collect()
}

/// Navigable title in an airing or sequel result.
#[derive(uniffi::Record)]
pub struct CatalogTitle {
    /// Canonical media identifier.
    pub media_id: String,
    /// Distinct media domain.
    pub domain: MediaDomain,
    /// Localized names in server order.
    pub titles: Vec<LocalizedTitle>,
    /// Preferred landscape artwork.
    pub backdrop_url: Option<String>,
    /// Number of the next airing episode, if announced.
    pub next_airing_episode: Option<u32>,
    /// UTC next airing in Unix milliseconds.
    pub next_airing_at_ms: Option<i64>,
    /// Absent if unadded or requested without a profile.
    pub membership: Option<Membership>,
}

impl TryFrom<&api::CanonicalMedia> for CatalogTitle {
    type Error = BridgeError;
    fn try_from(item: &api::CanonicalMedia) -> Result<Self, Self::Error> {
        Ok(Self {
            media_id: item.r#ref.canonical_id.clone(),
            domain: match item.r#ref.domain.as_known() {
                Some(common::MediaDomain::Anime) => MediaDomain::Anime,
                Some(common::MediaDomain::Show) => MediaDomain::Show,
                Some(common::MediaDomain::Movie) => MediaDomain::Movie,
                _ => return Err(BridgeError::Protocol),
            },
            titles: titles(&item.metadata.titles),
            backdrop_url: item.metadata.backdrop_url.clone(),
            next_airing_episode: item.metadata.next_airing_episode,
            next_airing_at_ms: item.metadata.next_airing_at.as_option().map(millis),
            membership: item.profile_entry.as_option().map(|entry| Membership {
                profile_id: entry.profile_id.clone(),
                status: match entry.status.as_known() {
                    Some(common::WatchStatus::Watching) => WatchStatus::Watching,
                    Some(common::WatchStatus::Rewatching) => WatchStatus::Rewatching,
                    Some(common::WatchStatus::Paused) => WatchStatus::Paused,
                    Some(common::WatchStatus::Completed) => WatchStatus::Completed,
                    Some(common::WatchStatus::PlanToWatch) => WatchStatus::PlanToWatch,
                    Some(common::WatchStatus::Dropped) => WatchStatus::Dropped,
                    _ => WatchStatus::Unknown,
                },
                progress_count: entry.progress_count,
            }),
        })
    }
}

/// A scheduled or recently aired episode.
#[derive(uniffi::Record)]
pub struct Airing {
    /// Associated canonical title.
    pub media: CatalogTitle,
    /// Episode identifier for navigation.
    pub episode_id: String,
    /// Season if applicable.
    pub season_number: Option<u32>,
    /// Number within the entry or season. Distinguishes episode 0 from unset.
    pub episode_number: Option<u32>,
    /// Localized episode titles.
    pub titles: Vec<LocalizedTitle>,
    /// UTC airing in Unix milliseconds.
    pub aired_at_ms: i64,
    /// Episode artwork.
    pub still_url: Option<String>,
    /// Filler classification if available.
    pub is_filler: Option<bool>,
    /// Recap classification if available.
    pub is_recap: Option<bool>,
}

/// One airing calendar page.
#[derive(uniffi::Record)]
pub struct AiringPage {
    /// Episodes in chronological server order.
    pub entries: Vec<Airing>,
    /// Empty at the end.
    pub next_page_token: String,
    /// Total number in this window if known.
    pub total_size: Option<u64>,
}

/// One immutable set of filters to reuse across pages.
#[derive(uniffi::Object)]
pub struct AiringSchedule(catalog::AiringSchedule);

#[uniffi::export]
impl AiringSchedule {
    /// Include the start and exclude the end. Instants are Unix milliseconds.
    #[uniffi::constructor]
    pub fn new(
        start_ms: i64,
        end_ms: i64,
        domain: Option<MediaDomain>,
        profile_id: Option<String>,
    ) -> Result<Arc<Self>, BridgeError> {
        let domain = match domain {
            Some(MediaDomain::Anime) => Some(common::MediaDomain::Anime),
            Some(MediaDomain::Show) => Some(common::MediaDomain::Show),
            Some(MediaDomain::Movie) => return Err(BridgeError::Protocol),
            None => None,
        };
        Ok(Arc::new(Self(catalog::AiringSchedule::new(
            instant(start_ms)?,
            instant(end_ms)?,
            domain,
            profile_id,
        )?)))
    }

    /// Use null for the first cursor and zero for the server's default page size.
    pub fn get_airing_schedule(
        &self,
        cursor: Option<String>,
        size: u32,
    ) -> Result<ConnectRequest, BridgeError> {
        ConnectRequest::new(
            "MediaService/GetAiringSchedule",
            &self.0.get_airing_schedule(page(cursor, size)),
        )
    }

    /// Validate the response against this schedule and project it for Kotlin.
    pub fn decode_page(&self, body_json: String) -> Result<AiringPage, BridgeError> {
        let response: api::GetAiringScheduleResponse = decode(&body_json)?;
        self.0.validate(&response)?;
        let mut entries = Vec::with_capacity(response.entries.len());
        for entry in response.entries {
            let episode = &entry.episode;
            entries.push(Airing {
                media: CatalogTitle::try_from(&*entry.media)?,
                episode_id: episode.episode_ref.canonical_episode_id.clone(),
                season_number: episode.episode_ref.season_number,
                episode_number: episode.episode_ref.episode_number,
                titles: titles(&episode.titles),
                aired_at_ms: millis(&episode.aired_at),
                still_url: episode.still_url.clone(),
                is_filler: episode.is_filler,
                is_recap: episode.is_recap,
            });
        }
        Ok(AiringPage {
            entries,
            next_page_token: response.page.next_page_token.clone(),
            total_size: response.page.total_size,
        })
    }
}

/// A configured SmartView whose builtin is sequels_you_missed.
#[derive(uniffi::Object)]
pub struct SequelsYouMissed(catalog::SequelsYouMissed);

/// One page of server-ranked sequel recommendations.
#[derive(uniffi::Record)]
pub struct SequelPage {
    /// Configured view ID.
    pub view_id: String,
    /// Display title.
    pub title: String,
    /// Whether an upstream outage affected this page.
    pub degraded: bool,
    /// Titles in server order.
    pub items: Vec<CatalogTitle>,
    /// Empty at the end.
    pub next_page_token: String,
    /// Total number if known.
    pub total_size: Option<u64>,
}

#[uniffi::export]
impl SequelsYouMissed {
    /// Use the configured view ID, which may differ from the builtin name.
    #[uniffi::constructor]
    pub fn new(profile_id: String, view_id: String) -> Result<Arc<Self>, BridgeError> {
        Ok(Arc::new(Self(catalog::SequelsYouMissed::new(
            profile_id, view_id,
        )?)))
    }

    /// Use null for the first cursor and zero for the server's default page size.
    pub fn sequels_you_missed(
        &self,
        cursor: Option<String>,
        size: u32,
    ) -> Result<ConnectRequest, BridgeError> {
        ConnectRequest::new(
            "ViewService/EvaluateSmartView",
            &self.0.sequels_you_missed(page(cursor, size)),
        )
    }

    /// Decode a response for this view and profile.
    pub fn decode_page(&self, body_json: String) -> Result<SequelPage, BridgeError> {
        let response: api::EvaluateSmartViewResponse = decode(&body_json)?;
        self.0.validate(&response)?;
        Ok(SequelPage {
            view_id: response.view_id,
            title: response.title,
            degraded: response.degraded,
            items: response
                .items
                .iter()
                .map(CatalogTitle::try_from)
                .collect::<Result<_, _>>()?,
            next_page_token: response.page.next_page_token.clone(),
            total_size: response.page.total_size,
        })
    }
}

/// Plugin identity and display label for a linked tracker account.
#[derive(uniffi::Record)]
pub struct TrackerLinkInfo {
    /// Plugin identifier.
    pub plugin_id: String,
    /// Human-readable display name (falls back to `plugin_id` when omitted).
    pub plugin_display_name: String,
    /// Linked account handle.
    pub account_handle: String,
}

/// Plugin identity and display label for a library synchronization conflict.
#[derive(uniffi::Record)]
pub struct SyncConflictInfo {
    /// Conflict identifier.
    pub conflict_id: String,
    /// Plugin identifier.
    pub plugin_id: String,
    /// Human-readable display name (falls back to `plugin_id` when omitted).
    pub plugin_display_name: String,
    /// Conflicting field name.
    pub field_name: String,
    /// Local value.
    pub local_value: String,
    /// Remote value.
    pub remote_value: String,
}

/// Decode a `TrackerLinkSummary` JSON payload exposing `plugin_display_name`.
#[uniffi::export]
pub fn decode_tracker_link(link_json: String) -> Result<TrackerLinkInfo, BridgeError> {
    let link: api::TrackerLinkSummary = decode(&link_json)?;
    Ok(TrackerLinkInfo {
        plugin_display_name: catalog::tracker_link_display_name(&link).to_owned(),
        plugin_id: link.plugin_id,
        account_handle: link.account_handle,
    })
}

/// Decode a `SyncConflict` JSON payload exposing `plugin_display_name`.
#[uniffi::export]
pub fn decode_sync_conflict(conflict_json: String) -> Result<SyncConflictInfo, BridgeError> {
    let conflict: api::SyncConflict = decode(&conflict_json)?;
    Ok(SyncConflictInfo {
        plugin_display_name: catalog::sync_conflict_display_name(&conflict).to_owned(),
        conflict_id: conflict.conflict_id,
        plugin_id: conflict.plugin_id,
        field_name: conflict.field_name,
        local_value: conflict.local_value,
        remote_value: conflict.remote_value,
    })
}
