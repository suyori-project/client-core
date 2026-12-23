//! Same-origin `/media/` relay URL validation and resolution.
//!
//! All playback streams, subtitles, fonts, and trickplay assets are mediated by
//! Suyori's `/media/` relay. Error values intentionally omit raw URLs and query
//! strings because they may contain short-lived signed tickets.

use suyori_contracts::suyori::api::v1::ResolvePlaybackResponse;

use crate::ClientCoreError;

/// Required path prefix for server-mediated playback and asset URLs.
pub const RELAY_MEDIA_PREFIX: &str = "/media/";

/// Return `true` if `url` is a safe relative `/media/...` path on the server origin.
pub fn is_relative_media_path(url: &str) -> bool {
    if !url.starts_with(RELAY_MEDIA_PREFIX) || has_unsafe_chars(url) {
        return false;
    }
    let path = strip_query_and_fragment(url);
    path.len() > RELAY_MEDIA_PREFIX.len() && has_safe_path_segments(path)
}

/// Extract the canonical `scheme://authority` origin from an `http` or `https` base URL.
///
/// Any base path suffix is stripped so relative `/media/...` paths always resolve
/// against the authenticated server origin.
pub fn server_origin(base_url: &str) -> Result<String, ClientCoreError> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() || has_unsafe_chars(trimmed) {
        return Err(ClientCoreError::InvalidUri(
            "expected an http or https origin without whitespace or control characters".to_owned(),
        ));
    }
    let (scheme, rest) = split_scheme_and_rest(trimmed)?;
    let (authority, tail) = split_authority_and_tail(rest);
    if authority.is_empty()
        || authority.contains('@')
        || tail.contains('?')
        || tail.contains('#')
        || !has_valid_host(authority)
    {
        return Err(ClientCoreError::InvalidUri(
            "expected an http or https origin without credentials, query or fragment".to_owned(),
        ));
    }
    Ok(format!("{scheme}://{authority}"))
}

/// Resolve a server-mediated `/media/...` URL against `server_base_url`.
///
/// Accepts:
/// - Relative `/media/...` paths, resolving them against the `server_base_url` origin.
/// - Absolute `http://` or `https://` URLs targeting the exact same origin and a `/media/...` path.
///
/// Rejects cross-origin URLs, non-`/media/` paths, protocol-relative URLs, path
/// traversal segments, backslashes, whitespace, and control characters.
pub fn resolve_media_url(server_base_url: &str, url: &str) -> Result<String, ClientCoreError> {
    let origin = server_origin(server_base_url)?;
    if url.is_empty() || has_unsafe_chars(url) || url.starts_with("//") {
        return Err(ClientCoreError::InvalidMediaUrl);
    }
    if url.starts_with('/') {
        if !is_relative_media_path(url) {
            return Err(ClientCoreError::InvalidMediaUrl);
        }
        return Ok(format!("{origin}{url}"));
    }
    let (scheme, rest) =
        split_scheme_and_rest(url).map_err(|_| ClientCoreError::InvalidMediaUrl)?;
    let (authority, path_and_query) = split_authority_and_tail(rest);
    if authority.contains('@')
        || !is_relative_media_path(path_and_query)
        || !same_origin(&origin, scheme, authority)
    {
        return Err(ClientCoreError::InvalidMediaUrl);
    }
    Ok(format!("{scheme}://{authority}{path_and_query}"))
}

/// Atomically resolve every stream, subtitle, font, and trickplay URL inside a
/// [`ResolvePlaybackResponse`] against `server_base_url`.
///
/// If any URL is invalid or points outside the server's `/media/` relay, `response`
/// is left untouched and [`ClientCoreError::InvalidMediaUrl`] is returned.
pub fn resolve_playback_media_urls(
    server_base_url: &str,
    response: &mut ResolvePlaybackResponse,
) -> Result<(), ClientCoreError> {
    let mut resolved = response.clone();
    if let Some(stream) = resolved.primary_stream.as_option_mut() {
        stream.stream_url = resolve_media_url(server_base_url, &stream.stream_url)?;
    }
    for font in &mut resolved.font_urls {
        *font = resolve_media_url(server_base_url, font)?;
    }
    for track in &mut resolved.subtitles {
        if let Some(url) = track.url.as_mut() {
            *url = resolve_media_url(server_base_url, url)?;
        }
        for font in &mut track.font_urls {
            *font = resolve_media_url(server_base_url, font)?;
        }
    }
    if let Some(trickplay) = resolved.trickplay.as_option_mut() {
        for sprite in &mut trickplay.sprite_urls {
            *sprite = resolve_media_url(server_base_url, sprite)?;
        }
        if let Some(vtt) = trickplay.vtt_url.as_mut() {
            *vtt = resolve_media_url(server_base_url, vtt)?;
        }
    }
    *response = resolved;
    Ok(())
}

fn has_unsafe_chars(value: &str) -> bool {
    value
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
}

fn strip_query_and_fragment(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

fn has_safe_path_segments(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
        return false;
    }
    path.split('/').all(|seg| seg != "." && seg != "..")
}

fn split_scheme_and_rest(url: &str) -> Result<(&str, &str), ClientCoreError> {
    let Some((raw_scheme, rest)) = url.split_once("://") else {
        return Err(ClientCoreError::InvalidUri(
            "expected an http or https URL".to_owned(),
        ));
    };
    let scheme = if raw_scheme.eq_ignore_ascii_case("https") {
        "https"
    } else if raw_scheme.eq_ignore_ascii_case("http") {
        "http"
    } else {
        return Err(ClientCoreError::InvalidUri(
            "unsupported URL scheme; expected http or https".to_owned(),
        ));
    };
    Ok((scheme, rest))
}

fn split_authority_and_tail(rest: &str) -> (&str, &str) {
    match rest.find(['/', '?', '#']) {
        Some(idx) => rest.split_at(idx),
        None => (rest, ""),
    }
}

fn has_valid_host(authority: &str) -> bool {
    if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6, rest)) = after_open.split_once(']') else {
            return false;
        };
        if ipv6.is_empty() {
            return false;
        }
        return rest.is_empty()
            || rest
                .strip_prefix(':')
                .is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    }
    match authority.split_once(':') {
        Some((host, port)) => {
            !host.is_empty() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
        }
        None => !authority.is_empty(),
    }
}

fn same_origin(expected_origin: &str, scheme: &str, authority: &str) -> bool {
    let Some((expected_scheme, expected_authority)) = expected_origin.split_once("://") else {
        return false;
    };
    expected_scheme == scheme
        && normalize_authority(expected_scheme, expected_authority)
            .eq_ignore_ascii_case(&normalize_authority(scheme, authority))
}

fn normalize_authority(scheme: &str, authority: &str) -> String {
    let default_port = if scheme == "https" { ":443" } else { ":80" };
    authority
        .strip_suffix(default_port)
        .unwrap_or(authority)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use suyori_contracts::buffa::MessageField;
    use suyori_contracts::suyori::plugin::v1::{
        MediaStreamDescriptor, SubtitleTrack, TrickplaySheet,
    };

    #[test]
    fn resolves_relative_and_same_origin_media_urls() {
        assert_eq!(
            resolve_media_url(
                "https://suyori.example.org:8443/api/",
                "/media/streams/ticket.sig?exp=123",
            )
            .expect("relative"),
            "https://suyori.example.org:8443/media/streams/ticket.sig?exp=123"
        );
        assert_eq!(
            resolve_media_url(
                "https://suyori.example.org",
                "https://SUYORI.EXAMPLE.ORG:443/media/assets/sub.ass",
            )
            .expect("same origin default port"),
            "https://SUYORI.EXAMPLE.ORG:443/media/assets/sub.ass"
        );
    }

    #[test]
    fn rejects_cross_origin_non_media_and_traversal_urls() {
        let origin = "https://suyori.example.org";
        for bad in [
            "",
            "//cdn.example.org/media/stream",
            "https://cdn.example.org/media/stream",
            "http://suyori.example.org/media/stream",
            "https://suyori.example.org/other/stream",
            "/other/stream",
            "/media/",
            "/media/../secrets",
            "/media/./stream",
            "/media/%2e%2e/secrets",
            "/media/stream\\bad",
            "/media/stream with space",
            "javascript:alert(1)",
            "file:///media/local.mkv",
            "stream.mkv",
        ] {
            let err = resolve_media_url(origin, bad).expect_err("should reject");
            assert!(matches!(err, ClientCoreError::InvalidMediaUrl));
            assert!(!err.to_string().contains(bad) || bad.is_empty());
        }
    }

    #[test]
    fn resolves_all_response_urls_atomically() {
        let mut response = ResolvePlaybackResponse {
            primary_stream: MessageField::some(MediaStreamDescriptor {
                session_id: "s1".into(),
                stream_url: "/media/streams/main".into(),
                ..Default::default()
            }),
            font_urls: vec!["/media/assets/font-1.ttf".into()],
            subtitles: vec![SubtitleTrack {
                track_id: "t1".into(),
                url: Some("/media/assets/sub-1.ass".into()),
                font_urls: vec!["/media/assets/font-2.otf".into()],
                ..Default::default()
            }],
            trickplay: MessageField::some(TrickplaySheet {
                sprite_urls: vec!["/media/assets/sprite-0.jpg".into()],
                vtt_url: Some("/media/assets/index.vtt".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        resolve_playback_media_urls("https://suyori.example.org", &mut response).expect("resolve");
        assert_eq!(
            response.primary_stream.stream_url,
            "https://suyori.example.org/media/streams/main"
        );
        assert_eq!(
            response.font_urls,
            vec!["https://suyori.example.org/media/assets/font-1.ttf"]
        );
        assert_eq!(
            response.subtitles[0].url.as_deref(),
            Some("https://suyori.example.org/media/assets/sub-1.ass")
        );
        assert_eq!(
            response.subtitles[0].font_urls,
            vec!["https://suyori.example.org/media/assets/font-2.otf"]
        );
        assert_eq!(
            response.trickplay.sprite_urls,
            vec!["https://suyori.example.org/media/assets/sprite-0.jpg"]
        );
        assert_eq!(
            response.trickplay.vtt_url.as_deref(),
            Some("https://suyori.example.org/media/assets/index.vtt")
        );

        let mut bad = response.clone();
        bad.subtitles[0].url = Some("https://cdn.example.org/leaked.ass".into());
        bad.primary_stream
            .as_option_mut()
            .expect("stream")
            .stream_url = "/media/streams/new".into();
        let before = bad.clone();
        assert!(matches!(
            resolve_playback_media_urls("https://suyori.example.org", &mut bad),
            Err(ClientCoreError::InvalidMediaUrl)
        ));
        assert_eq!(bad, before);
    }
}
