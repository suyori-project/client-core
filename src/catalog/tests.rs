use super::*;
use suyori_contracts::suyori::api::v1::{AiringScheduleEntry, LibraryEntry};
use suyori_contracts::suyori::common::v1::{CanonicalRef, EpisodeRef};
use suyori_contracts::suyori::plugin::v1::EpisodeMetadata;
use time::Duration;

const START: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

fn title(domain: MediaDomain, profile: Option<&str>) -> CanonicalMedia {
    CanonicalMedia {
        r#ref: MessageField::some(CanonicalRef {
            canonical_id: "series".into(),
            domain: domain.into(),
            ..Default::default()
        }),
        profile_entry: profile
            .map(|id| LibraryEntry {
                profile_id: id.to_owned(),
                ..Default::default()
            })
            .into(),
        ..Default::default()
    }
}

fn response(
    media: CanonicalMedia,
    title_id: &str,
    aired_at: OffsetDateTime,
) -> GetAiringScheduleResponse {
    GetAiringScheduleResponse {
        entries: vec![AiringScheduleEntry {
            media: MessageField::some(media),
            episode: MessageField::some(EpisodeMetadata {
                episode_ref: MessageField::some(EpisodeRef {
                    canonical_episode_id: "e".into(),
                    canonical_media_id: title_id.into(),
                    ..Default::default()
                }),
                aired_at: MessageField::some(timestamp(aired_at)),
                ..Default::default()
            }),
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[test]
fn window_is_half_open_and_only_allows_scheduled_domains() {
    let end = START + Duration::days(1);
    assert!(AiringSchedule::new(START, START, None, None).is_err());
    assert!(AiringSchedule::new(end, START, None, None).is_err());
    assert!(AiringSchedule::new(START, end, Some(MediaDomain::Movie), None).is_err());
    assert!(AiringSchedule::new(START, end, None, Some(" ".into())).is_err());
    let window = AiringSchedule::new(START, end, Some(MediaDomain::Show), None).expect("window");
    let series = title(MediaDomain::Show, None);
    assert!(
        window
            .validate(&response(series.clone(), "series", START))
            .is_ok()
    );
    assert!(
        window
            .validate(&response(series.clone(), "series", end))
            .is_err()
    );
    assert!(
        window
            .validate(&response(series, "another", START))
            .is_err()
    );
    assert!(
        window
            .validate(&response(title(MediaDomain::Anime, None), "series", START))
            .is_err()
    );
    let both = AiringSchedule::new(START, end, None, None).expect("both");
    assert!(
        both.validate(&response(title(MediaDomain::Movie, None), "series", START))
            .is_err()
    );
}

#[test]
fn unexpected_profile_overlays_and_foreign_views_are_rejected() {
    let end = START + Duration::days(1);
    let calendar = AiringSchedule::new(START, end, None, Some("p".into())).expect("window");
    let unscoped = AiringSchedule::new(START, end, None, None).expect("no overlay");
    let mine = response(title(MediaDomain::Anime, Some("p")), "series", START);
    let foreign = response(title(MediaDomain::Anime, Some("q")), "series", START);
    assert!(calendar.validate(&mine).is_ok());
    assert!(unscoped.validate(&mine).is_err());
    assert!(calendar.validate(&foreign).is_err());
    let view = SequelsYouMissed::new("p".into(), "view".into()).expect("sequel view");
    assert!(
        view.validate(&EvaluateSmartViewResponse {
            view_id: "other".into(),
            ..Default::default()
        })
        .is_err()
    );
    assert!(
        view.validate(&EvaluateSmartViewResponse {
            view_id: "view".into(),
            items: vec![title(MediaDomain::Show, Some("q"))],
            ..Default::default()
        })
        .is_err()
    );
}

#[test]
fn airing_schedule_preserves_episode_zero_distinct_from_unset() {
    let end = START + Duration::days(1);
    let window = AiringSchedule::new(START, end, Some(MediaDomain::Anime), None).expect("window");
    let mut ep_zero = response(title(MediaDomain::Anime, None), "series", START);
    ep_zero.entries[0]
        .episode
        .as_option_mut()
        .expect("episode")
        .episode_ref
        .as_option_mut()
        .expect("ref")
        .episode_number = Some(0);
    let ep_unset = response(title(MediaDomain::Anime, None), "series", START);

    assert!(window.validate(&ep_zero).is_ok());
    assert!(window.validate(&ep_unset).is_ok());
    assert_eq!(
        ep_zero.entries[0].episode.episode_ref.episode_number,
        Some(0)
    );
    assert_eq!(ep_unset.entries[0].episode.episode_ref.episode_number, None);
}
