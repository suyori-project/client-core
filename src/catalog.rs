//! Paginated airing calendars and server-evaluated sequel recommendations.

use suyori_contracts::buffa::MessageField;
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::suyori::api::v1::{
    CanonicalMedia, EvaluateSmartViewRequest, EvaluateSmartViewResponse, GetAiringScheduleRequest,
    GetAiringScheduleResponse,
};
use suyori_contracts::suyori::common::v1::{MediaDomain, PageRequest};
use time::OffsetDateTime;

use crate::ClientCoreError::{self, InvalidCatalog};
use crate::session::proto_timestamp_to_offset_datetime;

mod display;
pub use display::{sync_conflict_display_name, tracker_link_display_name};

#[cfg(test)]
mod tests;

// Protobuf timestamps cover UTC calendar years 0001 through 9999.
const MIN_SECONDS: i64 = -62_135_596_800;
const MAX_SECONDS: i64 = 253_402_300_799;

/// A fixed half-open airing window. Reuse the object for subsequent cursors.
pub struct AiringSchedule {
    start: OffsetDateTime,
    end: OffsetDateTime,
    domain: Option<MediaDomain>,
    profile_id: Option<String>,
}

impl AiringSchedule {
    /// Include Anime and Show unless scoped to one of them. Omit the profile
    /// to request no library overlay. All instants are transmitted in UTC.
    pub fn new(
        start: OffsetDateTime,
        end: OffsetDateTime,
        domain: Option<MediaDomain>,
        profile_id: Option<String>,
    ) -> Result<Self, ClientCoreError> {
        if start >= end
            || !matches!(domain, None | Some(MediaDomain::Anime | MediaDomain::Show))
            || profile_id.as_ref().is_some_and(|p| p.trim().is_empty())
            || start.unix_timestamp() < MIN_SECONDS
            || end.unix_timestamp() > MAX_SECONDS
        {
            return Err(InvalidCatalog);
        }
        Ok(Self {
            start,
            end,
            domain,
            profile_id,
        })
    }

    /// Prepare a MediaService.GetAiringSchedule request for a single page.
    pub fn get_airing_schedule(&self, page: Option<PageRequest>) -> GetAiringScheduleRequest {
        GetAiringScheduleRequest {
            start_at: MessageField::some(timestamp(self.start)),
            end_at: MessageField::some(timestamp(self.end)),
            domain: self.domain.map(Into::into),
            profile_id: self.profile_id.clone(),
            page: page.into(),
            ..Default::default()
        }
    }

    /// Reject mixed profiles, domains, titles or episodes outside the window.
    pub fn validate(&self, response: &GetAiringScheduleResponse) -> Result<(), ClientCoreError> {
        for entry in &response.entries {
            let domain = validate_title(&entry.media, self.profile_id.as_deref())?;
            let episode = &entry.episode.episode_ref;
            let aired_at = proto_timestamp_to_offset_datetime(
                entry.episode.aired_at.as_option().ok_or(InvalidCatalog)?,
            )?;
            if !matches!(domain, MediaDomain::Anime | MediaDomain::Show)
                || self.domain.is_some_and(|expected| expected != domain)
                || episode.canonical_episode_id.trim().is_empty()
                || episode.canonical_media_id != entry.media.r#ref.canonical_id
                || !(self.start..self.end).contains(&aired_at)
            {
                return Err(InvalidCatalog);
            }
        }
        Ok(())
    }
}

/// A configured view whose server-side builtin is `sequels_you_missed`.
/// The configured view ID can differ from the builtin name.
pub struct SequelsYouMissed {
    profile_id: String,
    view_id: String,
}

impl SequelsYouMissed {
    /// Use the profile and configured view ID for this discovery surface.
    pub fn new(profile_id: String, view_id: String) -> Result<Self, ClientCoreError> {
        if profile_id.trim().is_empty() || view_id.trim().is_empty() {
            return Err(InvalidCatalog);
        }
        Ok(Self {
            profile_id,
            view_id,
        })
    }

    /// Core evaluates relations and watch history. Keep its ordering and degraded flag.
    pub fn sequels_you_missed(&self, page: Option<PageRequest>) -> EvaluateSmartViewRequest {
        EvaluateSmartViewRequest {
            profile_id: self.profile_id.clone(),
            view_id: self.view_id.clone(),
            page: page.into(),
            ..Default::default()
        }
    }

    /// Check view identity and optional library overlays before rendering.
    pub fn validate(&self, response: &EvaluateSmartViewResponse) -> Result<(), ClientCoreError> {
        if response.view_id != self.view_id {
            return Err(InvalidCatalog);
        }
        for item in &response.items {
            validate_title(item, Some(&self.profile_id))?;
        }
        Ok(())
    }
}

fn validate_title(
    media: &CanonicalMedia,
    profile: Option<&str>,
) -> Result<MediaDomain, ClientCoreError> {
    let id = &media.r#ref.canonical_id;
    let domain = media.r#ref.domain.as_known().ok_or(InvalidCatalog)?;
    if id.trim().is_empty()
        || domain == MediaDomain::Unspecified
        || media
            .metadata
            .domain
            .as_known()
            .is_some_and(|d| d != MediaDomain::Unspecified && d != domain)
    {
        return Err(InvalidCatalog);
    }
    if let Some(entry) = media.profile_entry.as_option()
        && (Some(entry.profile_id.as_str()) != profile
            || entry
                .media
                .as_option()
                .is_some_and(|r| r.canonical_id != *id || r.domain != media.r#ref.domain))
    {
        return Err(InvalidCatalog);
    }
    Ok(domain)
}

fn timestamp(instant: OffsetDateTime) -> Timestamp {
    Timestamp {
        seconds: instant.unix_timestamp(),
        nanos: instant.nanosecond().cast_signed(),
        ..Default::default()
    }
}
