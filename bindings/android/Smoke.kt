import java.security.MessageDigest
import java.util.Base64
import org.suyori.client.core.*

fun main() {
    val capabilities = androidCapabilitiesJson(
        "device", listOf("hevc"), listOf("aac"), 1080u, 10u, 2u, true, false,
    )
    check(capabilities.contains("\"maxBitDepth\":10"))
    check(capabilities.contains("\"hevc\"") && capabilities.contains("\"ass\""))
    check(!capabilities.contains("\"av1\""))
    check(!capabilities.contains("\"supportsEmbeddedFonts\":true"))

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
    println("Kotlin called the native capability, PKCE and offline replay APIs")
}
