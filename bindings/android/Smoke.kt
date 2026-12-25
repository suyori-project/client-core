import java.net.URI
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.time.Duration
import java.security.MessageDigest
import java.util.Base64
import org.suyori.client.core.*

fun main(args: Array<String>) {
    val capabilities = androidCapabilitiesJson(
        "device", listOf("hevc"), listOf("aac"), 1080u, 10u, 2u, true, false,
    )
    check(capabilities.contains("\"maxBitDepth\":10"))
    check(capabilities.contains("\"hevc\"") && capabilities.contains("\"ass\""))
    check(capabilities.contains("\"hls\""))
    check(!capabilities.contains("\"av1\""))
    check(!capabilities.contains("\"supportsEmbeddedFonts\":true"))
    check(!capabilities.contains("\"supportsDirectRedirect\":true"))
    check(capabilities.contains("\"supportedSubtitleRenderers\""))

    val probed = androidCapabilitiesJsonFromProbe(
        AndroidCapabilitiesProbe(
            clientId = "device-v2",
            videoCodecs = listOf("hevc", "av1"),
            audioCodecs = listOf("flac", "opus"),
            maxHeight = 2160u,
            maxBitDepth = 10u,
            maxAudioChannels = 6u,
            supportsAss = true,
            supportsEmbeddedFonts = true,
            supportsWebgpu = false,
            supplementalVideoCodecs = listOf("av1"),
            supplementalAudioCodecs = listOf("flac"),
            supportedSubtitleRenderers = listOf("libass", "pgs"),
            supportsToneMapping = true,
        )
    )
    check(probed.contains("\"supportsToneMapping\":true"))
    check(probed.contains("\"supplementalVideoCodecs\":[\"av1\"]"))
    check(probed.contains("\"hls\""))
    check(resolveMediaUrl("https://suyori.example.org/api", "/media/streams/abc") == "https://suyori.example.org/media/streams/abc")
    check(runCatching { resolveMediaUrl("https://suyori.example.org", "https://cdn.example.org/media/abc") }.exceptionOrNull() is BridgeException.Protocol)

    val link = decodeTrackerLink("""{"pluginId":"p1","pluginDisplayName":"Custom Tracker","accountHandle":"user"}""")
    check(link.pluginDisplayName == "Custom Tracker")
    val conflict = decodeSyncConflict("""{"conflictId":"c1","pluginId":"p1","fieldName":"score","localValue":"8","remoteValue":"9"}""")
    check(conflict.pluginDisplayName == "p1")

    Pkce().use { login ->
        val bytes = MessageDigest.getInstance("SHA-256").digest(login.verifier().toByteArray())
        check(login.challenge() == Base64.getUrlEncoder().withoutPadding().encodeToString(bytes))
    }

    val snapshot = OfflineQueue(null).use { queue ->
        queue.enqueueProgress("p", "m", "e", false, 20.0, 100.0, true, "s")
        queue.snapshot()
    }
    OfflineQueue(snapshot).use { queue ->
        val request = queue.ready().single()
        check(request.procedure == "/suyori.api.v1.PlaybackService/ReportPlaybackProgress")
        check(request.bodyJson.contains(request.idempotencyKey))
        check(request.bodyJson.contains("\"recordedAt\""))
        queue.complete(request.idempotencyKey, "unavailable")
        check(queue.pendingCount() == 1u && queue.ready().isEmpty())
        queue.enqueueProgress("p", "m", "e", false, 95.0, 100.0, true, "s")
        queue.complete(request.idempotencyKey, "")
        val newer = queue.ready().single()
        check(newer.procedure == "/suyori.api.v1.LibraryService/MarkEpisodeWatched")
        check(!newer.bodyJson.contains("\"watched\":true"))
        queue.complete(newer.idempotencyKey, "permission_denied")
        check(queue.pendingCount() == 0u)
        queue.enqueueProgress("p", "film", "", true, 100.0, 100.0, false, "s")
        val movie = queue.ready().single()
        check(movie.procedure.endsWith("/ReportPlaybackProgress"))
        check(!movie.bodyJson.contains("canonicalEpisodeId"))
        queue.complete(movie.idempotencyKey, "")
        check(queue.pendingCount() == 0u)
    }
    val wire = Wire(args.single())
    wire.preferences()
    wire.playback(capabilities)
    wire.acquisition(capabilities)
    wire.catalog()
    println("Kotlin verified capabilities, PKCE, offline replay, stream selection, failover, acquisition and catalog APIs")
}

private class Wire(private val origin: String) {
    private val client = HttpClient.newBuilder().version(HttpClient.Version.HTTP_1_1).build()

    private fun post(request: ConnectRequest): String {
        check(URI.create(origin).host == "127.0.0.1")
        val message = HttpRequest.newBuilder(URI.create(origin + request.procedure))
            .timeout(Duration.ofSeconds(10))
            .header("Content-Type", "application/json")
            .header("Connect-Protocol-Version", "1")
            .header("Authorization", "Bearer wire-fixture")
            .POST(HttpRequest.BodyPublishers.ofString(request.bodyJson))
            .build()
        val result = client.send(message, HttpResponse.BodyHandlers.ofString())
        check(result.statusCode() == 200)
        return result.body()
    }

    fun preferences() {
        val legacy = """{"profileId":"viewer","playbackPreferences":{"autoSkipIntro":true}}"""
        check(streamSelectionMode(legacy) == StreamSelectionMode.AUTO_BEST)
        val change = updateStreamSelectionMode(legacy, StreamSelectionMode.ALWAYS_CHOOSE)
        val result = post(change)
        check(result.contains("STREAM_SELECTION_MODE_ALWAYS_CHOOSE"))
        check(result.contains("\"autoSkipIntro\":true"))
        val choose = """{"profileId":"viewer","playbackPreferences":{
            "streamSelectionMode":"STREAM_SELECTION_MODE_ALWAYS_CHOOSE"}}"""
        check(streamSelectionMode(choose) == StreamSelectionMode.ALWAYS_CHOOSE)
        check(post(updateStreamSelectionMode(choose, StreamSelectionMode.AUTO_BEST))
            .contains("STREAM_SELECTION_MODE_AUTO_BEST"))
    }

    fun playback(capabilities: String) {
        PlaybackAttempt("viewer", "media", "episode", capabilities, 2u).use { attempt ->
            val list = attempt.listPlaybackOptions(true)
            check(list.procedure.endsWith("/ListPlaybackOptions"))
            check(list.bodyJson.contains("\"bypassDiscoveryCache\":true"))
            val options = playbackOptions(post(list))
            val first = options.first()
            check(first.predictedMode == Delivery.DIRECT_STREAM)
            check(first.perEpisodeSizeBytes == 5_000_000_001uL && first.isSeasonPack == true)
            check(first.dolbyVisionHdr10Fallback == true && first.audioLanguages == listOf("ja", "en"))
            check(first.mergedIndexerIds == listOf("i1", "i2"))
            check(options.last().acquisitionAllowed && options.last().cacheProgress?.progressPercent == 12u)
            check(runCatching { attempt.pollCacheProgress() }.exceptionOrNull() is BridgeException.Protocol)
            val resolve = attempt.resolvePlayback(first.optionId, false, false)
            check(resolve.bodyJson.contains("\"preferredOptionId\":\"a\""))
            check(resolve.bodyJson.contains("\"maxBitDepth\":10"))
            val session = attempt.acceptPlayback(post(resolve)).use { result ->
                check(result.cacheProgress() == null && result.selectedOptionId() == "a")
                check(result.playbackJson()?.contains("\"container\":\"mkv\"") == true)
                check(result.resolvedPlaybackJson(origin)?.contains("$origin/media/streams/session-a") == true)
                checkNotNull(result.sessionId())
            }
            attempt.recordPosition(321.5)
            attempt.recordTracks("ja", "en", "sub-1")
            val retry = attempt.reportPlaybackFailureAndFailover(session, PlaybackFailureReason.DECODE)
            check(retry.bodyJson.contains("PLAYBACK_FAILURE_REASON_DECODE"))
            val second = attempt.acceptFailover(post(retry)).use { checkNotNull(it.sessionId()) }
            val preserved = attempt.continuation()
            check(preserved.positionSeconds == 321.5 && preserved.audioLanguage == "ja" && preserved.subtitleTrackId == "sub-1")
            val last = attempt.reportPlaybackFailureAndFailover(second, PlaybackFailureReason.TIMEOUT)
            check(last.bodyJson.contains("\"excludeOptionIds\":[\"a\"]"))
            val third = attempt.acceptFailover(post(last)).use { checkNotNull(it.sessionId()) }
            val exhausted = runCatching {
                attempt.reportPlaybackFailureAndFailover(third, PlaybackFailureReason.UNSUPPORTED)
            }
            check(exhausted.exceptionOrNull() is BridgeException.FailoverExhausted)
            check(post(checkNotNull(attempt.stopPlaybackSession())).contains("\"released\":true"))
            check(attempt.stopPlaybackSession() == null)
        }
    }

    fun acquisition(capabilities: String) {
        PlaybackAttempt("viewer", "movie", null, capabilities, 0u).use { attempt ->
            val start = attempt.resolvePlayback("later", true, false)
            check(!start.bodyJson.contains("canonicalEpisodeId"))
            val delay = attempt.acceptPlayback(post(start)).use { result ->
                check(result.playbackJson() == null && result.sessionId() == null)
                check(checkNotNull(result.acquisitionExpiresAtMs()) > System.currentTimeMillis())
                val progress = checkNotNull(result.cacheProgress())
                check(progress.state == CacheState.QUEUED && progress.progressPercent == null)
                progress.retryAfterSeconds
            }
            Thread.sleep(delay.toLong() * 1000L)
            val poll = attempt.pollCacheProgress()
            check(poll.bodyJson.contains("acquisitionSessionId") && !poll.bodyJson.contains("acquireUncached"))
            attempt.acceptPlayback(post(poll)).use { result ->
                check(result.cacheProgress()?.state == CacheState.READY)
                check(result.selectedOptionId() == "later" && result.sessionId() != null)
            }
            post(checkNotNull(attempt.stopPlaybackSession()))
        }
        PlaybackAttempt("viewer", "media", "episode", capabilities, 1u).use { attempt ->
            attempt.acceptPlayback(post(attempt.resolvePlayback("later", true, false))).close()
            val stop = checkNotNull(attempt.stopPlaybackSession())
            check(stop.bodyJson.contains("\"playbackSessionId\":\"reservation\""))
            post(stop)
        }
    }

    fun catalog() {
        AiringSchedule(123L, 86400000L, MediaDomain.ANIME, "viewer").use { window ->
            val first = window.decodePage(post(window.getAiringSchedule(null, 0u)))
            val episode = first.entries.single()
            check(episode.airedAtMs == 123L && episode.episodeId == "episode")
            check(episode.episodeNumber == 5u)
            check(episode.isFiller == false && episode.isRecap == true)
            check(episode.media.domain == MediaDomain.ANIME)
            check(episode.media.membership?.status == WatchStatus.WATCHING)
            check(episode.media.membership?.progressCount == 4u)
            val next = window.getAiringSchedule(first.nextPageToken, 1u)
            check(window.decodePage(post(next)).nextPageToken.isEmpty())
        }
        AiringSchedule(123L, 86400000L, null, null).use { window ->
            val result = window.decodePage(post(window.getAiringSchedule(null, 0u)))
            check(result.entries.single().media.membership == null)
        }
        SequelsYouMissed("viewer", "local-sequels").use { view ->
            val result = view.decodePage(post(view.sequelsYouMissed(null, 20u)))
            check(result.viewId == "local-sequels" && result.degraded)
            check(result.items.single().mediaId == "media")
        }
    }
}
