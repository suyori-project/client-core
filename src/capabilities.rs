//! Declarative [`ClientCapabilities`] builders and player presets.
//!
//! Clients report their exact container, codec, subtitle, HDR, WebGPU, decoder, and tone-mapping
//! capabilities when calling `PlaybackService.ResolvePlayback`, allowing Suyori Core to select
//! server-mediated direct playback via `/media/` whenever possible and plan minimal server-side
//! transforms only when required.

use suyori_contracts::buffa::EnumValue;
use suyori_contracts::suyori::common::v1::{ClientCapabilities, HdrProfile};

/// Fluent builder for constructing a [`ClientCapabilities`] payload.
#[derive(Debug, Clone)]
pub struct ClientCapabilitiesBuilder {
    inner: ClientCapabilities,
}

impl ClientCapabilitiesBuilder {
    /// Start building capabilities for a specific client instance, platform, and player engine.
    pub fn new(
        client_id: impl Into<String>,
        platform: impl Into<String>,
        player_engine: impl Into<String>,
    ) -> Self {
        Self {
            inner: ClientCapabilities {
                client_id: client_id.into(),
                platform: platform.into(),
                player_engine: player_engine.into(),
                ..Default::default()
            },
        }
    }

    /// Create a builder pre-populated from an existing [`ClientCapabilities`] profile.
    pub fn from_capabilities(capabilities: ClientCapabilities) -> Self {
        Self {
            inner: capabilities,
        }
    }

    /// Set containers playable directly without remuxing (e.g. `"mkv"`, `"mp4"`, `"webm"`).
    pub fn direct_containers(
        mut self,
        containers: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.inner.direct_containers = containers.into_iter().map(Into::into).collect();
        self
    }

    /// Set supported video codecs (e.g. `"av1"`, `"hevc"`, `"h264"`, `"vp9"`).
    pub fn video_codecs(mut self, codecs: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.inner.video_codecs = codecs.into_iter().map(Into::into).collect();
        self
    }

    /// Set supported audio codecs (e.g. `"flac"`, `"opus"`, `"aac"`, `"ac3"`, `"eac3"`).
    pub fn audio_codecs(mut self, codecs: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.inner.audio_codecs = codecs.into_iter().map(Into::into).collect();
        self
    }

    /// Set supported subtitle formats (e.g. `"ass"`, `"ssa"`, `"vtt"`, `"srt"`, `"pgs"`).
    pub fn subtitle_formats(
        mut self,
        formats: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.inner.subtitle_formats = formats.into_iter().map(Into::into).collect();
        self
    }

    /// Set supported HDR output profiles.
    pub fn hdr_profiles(mut self, profiles: impl IntoIterator<Item = HdrProfile>) -> Self {
        self.inner.hdr_profiles = profiles.into_iter().map(EnumValue::from).collect();
        self
    }

    /// Set maximum vertical video resolution in pixels (e.g. `1080`, `2160`).
    pub fn max_height(mut self, max_height: u32) -> Self {
        self.inner.max_height = max_height;
        self
    }

    /// Set the highest reliably decodable video bit depth, such as 8 or 10.
    pub fn max_bit_depth(mut self, max_bit_depth: u32) -> Self {
        self.inner.max_bit_depth = max_bit_depth;
        self
    }

    /// Declare support for per-stream request headers.
    pub fn supports_custom_headers(mut self, supported: bool) -> Self {
        self.inner.supports_custom_headers = supported;
        self
    }

    /// Set maximum audio channel count supported directly (e.g. `2`, `6`, `8`).
    pub fn max_audio_channels(mut self, max_audio_channels: u32) -> Self {
        self.inner.max_audio_channels = max_audio_channels;
        self
    }

    /// Declare whether the player can load and render embedded subtitle font attachments.
    pub fn supports_embedded_fonts(mut self, supported: bool) -> Self {
        self.inner.supports_embedded_fonts = supported;
        self
    }

    /// Declare whether the player natively supports chapter markers.
    pub fn supports_chapters(mut self, supported: bool) -> Self {
        self.inner.supports_chapters = supported;
        self
    }

    /// Declare whether the client can follow direct HTTP redirects to media sources.
    #[deprecated(
        note = "Core exclusively emits DELIVERY_MODE_DIRECT_STREAM via the same-origin /media/ relay"
    )]
    #[allow(deprecated)]
    pub fn supports_direct_redirect(mut self, supported: bool) -> Self {
        self.inner.supports_direct_redirect = supported;
        self
    }

    /// Declare whether the client supports WebGPU rendering and WGSL shader pipelines.
    pub fn supports_webgpu(mut self, supported: bool) -> Self {
        self.inner.supports_webgpu = supported;
        self
    }

    /// Set video codecs decodable client-side via supplemental decoders (e.g. WASM/WGSL).
    pub fn supplemental_video_codecs(
        mut self,
        codecs: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.inner.supplemental_video_codecs = codecs.into_iter().map(Into::into).collect();
        self
    }

    /// Set audio codecs decodable client-side via supplemental decoders (e.g. WASM).
    pub fn supplemental_audio_codecs(
        mut self,
        codecs: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.inner.supplemental_audio_codecs = codecs.into_iter().map(Into::into).collect();
        self
    }

    /// Set available client-side subtitle rendering engines (e.g. `"jassub"`, `"libass"`, `"pgs"`, `"webvtt"`).
    pub fn supported_subtitle_renderers(
        mut self,
        renderers: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.inner.supported_subtitle_renderers = renderers.into_iter().map(Into::into).collect();
        self
    }

    /// Declare whether the client can tone-map HDR/Dolby Vision streams to SDR in real time.
    pub fn supports_tone_mapping(mut self, supported: bool) -> Self {
        self.inner.supports_tone_mapping = supported;
        self
    }

    /// Finalize and return the [`ClientCapabilities`] message.
    pub fn build(self) -> ClientCapabilities {
        self.inner
    }
}

/// Preset for a modern Web client using WebGPU rendering with JASSUB (`libass` WASM) subtitles.
pub fn webgpu_jassub(client_id: impl Into<String>) -> ClientCapabilities {
    ClientCapabilitiesBuilder::new(client_id, "web", "webgpu_jassub")
        .direct_containers(["mp4", "webm", "mkv"])
        .video_codecs(["av1", "vp9", "hevc", "h264"])
        .audio_codecs(["opus", "aac", "flac", "mp3"])
        .subtitle_formats(["ass", "ssa", "vtt", "srt"])
        .hdr_profiles([
            HdrProfile::HDR_PROFILE_SDR,
            HdrProfile::HDR_PROFILE_HDR10,
            HdrProfile::HDR_PROFILE_HLG,
        ])
        .max_height(2160)
        .max_audio_channels(2)
        .supports_embedded_fonts(true)
        .supports_chapters(true)
        .supports_webgpu(true)
        .supported_subtitle_renderers(["jassub", "webvtt"])
        .supports_tone_mapping(true)
        .build()
}

/// Preset for a baseline HTML5 `<video>` browser fallback without `libass` or embedded fonts.
pub fn browser_video_fallback(client_id: impl Into<String>) -> ClientCapabilities {
    ClientCapabilitiesBuilder::new(client_id, "web", "html5_video")
        .direct_containers(["mp4", "webm"])
        .video_codecs(["h264", "vp9", "av1"])
        .audio_codecs(["aac", "opus", "mp3"])
        .subtitle_formats(["vtt"])
        .hdr_profiles([HdrProfile::HDR_PROFILE_SDR])
        .max_height(1080)
        .max_audio_channels(2)
        .supports_embedded_fonts(false)
        .supports_chapters(true)
        .supports_webgpu(false)
        .supported_subtitle_renderers(["webvtt"])
        .supports_tone_mapping(false)
        .build()
}

/// Preset for a Desktop client backed by `libmpv` with full container, HDR, and ASS fidelity.
pub fn desktop_libmpv(client_id: impl Into<String>) -> ClientCapabilities {
    ClientCapabilitiesBuilder::new(client_id, "desktop", "libmpv")
        .direct_containers(["mkv", "mp4", "webm", "ts", "m2ts", "avi", "mov", "hls"])
        .video_codecs(["av1", "hevc", "h264", "vp9", "mpeg2"])
        .audio_codecs([
            "flac", "opus", "aac", "ac3", "eac3", "dts", "truehd", "pcm", "vorbis", "mp3",
        ])
        .subtitle_formats(["ass", "ssa", "srt", "vtt", "pgs", "vobsub"])
        .hdr_profiles([
            HdrProfile::HDR_PROFILE_SDR,
            HdrProfile::HDR_PROFILE_HDR10,
            HdrProfile::HDR_PROFILE_HDR10_PLUS,
            HdrProfile::HDR_PROFILE_DOLBY_VISION,
            HdrProfile::HDR_PROFILE_HLG,
        ])
        .max_height(2160)
        .max_audio_channels(8)
        .max_bit_depth(10)
        .supports_custom_headers(true)
        .supports_embedded_fonts(true)
        .supports_chapters(true)
        .supports_webgpu(false)
        .supported_subtitle_renderers(["libass", "pgs", "vobsub", "webvtt"])
        .supports_tone_mapping(true)
        .build()
}

/// Preset for an Android / Android TV client backed by Jetpack Media3 ExoPlayer.
pub fn android_media3(client_id: impl Into<String>) -> ClientCapabilities {
    ClientCapabilitiesBuilder::new(client_id, "android", "media3_exoplayer")
        .direct_containers(["mkv", "mp4", "webm", "ts", "hls"])
        .video_codecs(["av1", "hevc", "h264", "vp9"])
        .audio_codecs(["aac", "opus", "ac3", "eac3", "flac", "mp3"])
        .subtitle_formats(["ass", "ssa", "srt", "vtt", "pgs"])
        .hdr_profiles([
            HdrProfile::HDR_PROFILE_SDR,
            HdrProfile::HDR_PROFILE_HDR10,
            HdrProfile::HDR_PROFILE_HDR10_PLUS,
            HdrProfile::HDR_PROFILE_DOLBY_VISION,
            HdrProfile::HDR_PROFILE_HLG,
        ])
        .max_height(2160)
        .max_audio_channels(6)
        .max_bit_depth(10)
        .supports_custom_headers(true)
        .supports_embedded_fonts(false)
        .supports_chapters(true)
        .supports_webgpu(false)
        .supported_subtitle_renderers(["pgs", "webvtt"])
        .supports_tone_mapping(false)
        .build()
}

/// Return `true` if the capability profile supports native ASS/SSA subtitle rendering.
pub fn supports_ass_subtitles(capabilities: &ClientCapabilities) -> bool {
    capabilities
        .subtitle_formats
        .iter()
        .any(|fmt| fmt.eq_ignore_ascii_case("ass") || fmt.eq_ignore_ascii_case("ssa"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(deprecated)]
    fn presets_declare_expected_profiles() {
        let webgpu = webgpu_jassub("web-1");
        assert_eq!(webgpu.client_id, "web-1");
        assert_eq!(webgpu.platform, "web");
        assert_eq!(webgpu.player_engine, "webgpu_jassub");
        assert!(supports_ass_subtitles(&webgpu));
        assert!(webgpu.supports_embedded_fonts);
        assert!(webgpu.supports_webgpu);
        assert!(webgpu.supports_tone_mapping);
        assert!(!webgpu.supports_direct_redirect);
        assert_eq!(
            webgpu.supported_subtitle_renderers,
            vec!["jassub", "webvtt"]
        );
        assert_eq!(webgpu.max_height, 2160);

        let fallback = browser_video_fallback("web-fallback");
        assert_eq!(fallback.player_engine, "html5_video");
        assert!(!supports_ass_subtitles(&fallback));
        assert!(!fallback.supports_embedded_fonts);
        assert!(!fallback.supports_webgpu);
        assert!(!fallback.supports_tone_mapping);
        assert!(!fallback.supports_direct_redirect);
        assert_eq!(fallback.supported_subtitle_renderers, vec!["webvtt"]);
        assert_eq!(fallback.max_height, 1080);
        assert_eq!(
            fallback.hdr_profiles,
            vec![EnumValue::from(HdrProfile::HDR_PROFILE_SDR)]
        );

        let desktop = desktop_libmpv("desktop-1");
        assert_eq!(desktop.platform, "desktop");
        assert_eq!(desktop.player_engine, "libmpv");
        assert!(desktop.direct_containers.contains(&"mkv".to_owned()));
        assert!(desktop.direct_containers.contains(&"hls".to_owned()));
        assert!(supports_ass_subtitles(&desktop));
        assert!(!desktop.supports_webgpu);
        assert!(desktop.supports_tone_mapping);
        assert!(!desktop.supports_direct_redirect);
        assert_eq!(
            desktop.supported_subtitle_renderers,
            vec!["libass", "pgs", "vobsub", "webvtt"]
        );
        assert_eq!(desktop.max_audio_channels, 8);
        assert_eq!(desktop.max_bit_depth, 10);
        assert!(
            desktop
                .hdr_profiles
                .contains(&EnumValue::from(HdrProfile::HDR_PROFILE_DOLBY_VISION))
        );

        let android = android_media3("android-tv-1");
        assert_eq!(android.platform, "android");
        assert_eq!(android.player_engine, "media3_exoplayer");
        assert!(android.direct_containers.contains(&"mkv".to_owned()));
        assert!(android.direct_containers.contains(&"hls".to_owned()));
        assert!(supports_ass_subtitles(&android));
        assert!(!android.supports_webgpu);
        assert!(!android.supports_tone_mapping);
        assert!(!android.supports_direct_redirect);
        assert_eq!(android.supported_subtitle_renderers, vec!["pgs", "webvtt"]);
        assert_eq!(android.max_audio_channels, 6);
        assert_eq!(android.max_bit_depth, 10);
        assert!(!android.supports_embedded_fonts);
    }

    #[test]
    #[allow(deprecated)]
    fn builder_customizes_existing_preset() {
        let custom = ClientCapabilitiesBuilder::from_capabilities(browser_video_fallback("kiosk"))
            .max_height(720)
            .supports_webgpu(true)
            .supplemental_video_codecs(["hevc", "av1"])
            .supplemental_audio_codecs(["flac", "ac3"])
            .supported_subtitle_renderers(["jassub", "pgs"])
            .supports_tone_mapping(true)
            .supports_direct_redirect(false)
            .build();

        assert_eq!(custom.client_id, "kiosk");
        assert_eq!(custom.max_height, 720);
        assert!(custom.supports_webgpu);
        assert_eq!(custom.supplemental_video_codecs, vec!["hevc", "av1"]);
        assert_eq!(custom.supplemental_audio_codecs, vec!["flac", "ac3"]);
        assert_eq!(custom.supported_subtitle_renderers, vec!["jassub", "pgs"]);
        assert!(custom.supports_tone_mapping);
        assert!(!custom.supports_direct_redirect);
        assert_eq!(custom.subtitle_formats, vec!["vtt"]);
    }

    #[test]
    fn native_presets_advertise_hls_without_duplicates() {
        for (name, caps) in [
            ("desktop_libmpv", desktop_libmpv("desktop-hls")),
            ("android_media3", android_media3("android-hls")),
        ] {
            let hls_count = caps
                .direct_containers
                .iter()
                .filter(|container| container.as_str() == "hls")
                .count();
            assert_eq!(hls_count, 1, "{name} should advertise hls exactly once");

            let unique: std::collections::BTreeSet<&str> =
                caps.direct_containers.iter().map(String::as_str).collect();
            assert_eq!(
                unique.len(),
                caps.direct_containers.len(),
                "{name} direct_containers must not contain duplicates"
            );
        }
    }
}
