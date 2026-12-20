# Kotlin bindings

This standalone Android adapter links the Rust library with its default transport disabled. Android owns the HTTPS client, browser callback, Keystore and per-account storage. The Kotlin and Rust APIs share the same capability model and offline replay decisions.

Build the host library and use the matching UniFFI generator in this directory.

```sh
cargo build --locked --no-default-features --features uniffi --lib
cargo run --locked --no-default-features --features bindgen --bin uniffi-bindgen -- \
  generate --library target/debug/libsuyori_client_core.so --metadata-no-deps \
  --no-format --language kotlin --out-dir target/kotlin
```

`--metadata-no-deps` keeps the package configuration scoped to the adapter. Use the generated `org.suyori.client.core` Kotlin sources with the JNA Android AAR. Cross-compile the library with your Android NDK toolchain for each supported ABI and package `libsuyori_client_core.so` under the corresponding `jniLibs` directory. The host library is only for generating and testing the interface.

- Pass probed codec lists, audio channel count, height, bit depth and subtitle support to `androidCapabilitiesJson`. Use the returned JSON object for `ResolvePlayback.client`.
- Keep a `Pkce` instance through one browser sign-in. Pass `challenge()` and method `S256` to `BeginLogin`. Verify the callback state, use `verifier()` in `FinishLogin` and close the instance.
- Create `OfflineQueue(null)` or restore an account's protected snapshot. After `enqueueProgress`, persist `snapshot()`. For each `ready()` request, POST `bodyJson` to `procedure` on the authenticated endpoint and call `complete(idempotencyKey, code)`. Use an empty code on success, the Connect error code for rejection or `unavailable` on disconnection. Persist the snapshot again. `pendingCount()` includes delayed retries.

## Stream selection and playback

Each `ConnectRequest` provides a procedure and a ProtoJSON body. POST `bodyJson` to `procedure` on the app's authenticated HTTPS origin, using `Content-Type: application/json` and `Connect-Protocol-Version: 1`. Pass only successful response bodies to the matching decoder. Keep requests, responses and player credentials out of logs.

Read `streamSelectionMode(profileJson)` from one Profile. To change the setting, send `updateStreamSelectionMode(profileJson, mode)` with the latest copy of that profile.

Create a `PlaybackAttempt(profileId, mediaId, episodeId, capabilitiesJson, maxFailovers)` for one user action. Use null for the episode on movies. Serialize operations on the object and keep it alive through cleanup.

- For Versions or `ALWAYS_CHOOSE`, send `listPlaybackOptions(false)` and decode with `playbackOptions`. A listing never starts acquisition or playback.
- Send `resolvePlayback(optionId, false, false)` for a selection or pass null as the option for `AUTO_BEST`. Use `acceptPlayback` on the response. Call `playbackJson()` on the result for the existing player and retain `sessionId()` for player events. Close each result after use.
- For an explicit Cache & Play action on a permitted option, set the second argument to true. Observe `cacheProgress()` on each result. For `QUEUED` or `CACHING`, wait at least `retryAfterSeconds` and send `pollCacheProgress()` before `acquisitionExpiresAtMs()`. Apply the response with `acceptPlayback`. On a transient poll error, call `pollFailed()` and wait again. Stop polling on `READY`, `FAILED` or expiry.
- After a player failure, send `reportPlaybackFailureAndFailover(sessionId, reason)` and apply `acceptFailover` to the replacement. On a server `failed_precondition` response, call `noReplacement()`. On a local `BridgeException.FailoverExhausted`, release the final stream.
- For release or cancellation, send the request returned by `stopPlaybackSession()` when non-null. Keep that request available for retry until cleanup succeeds. Closing a UniFFI object alone sends no HTTP request.

## Calendar and discovery

Use `AiringSchedule(startMs, endMs, domain, profileId)` with UTC Unix milliseconds and an exclusive end. A null domain includes Anime and Show. A null profile omits library overlays. Use `SequelsYouMissed(profileId, viewId)` with the configured SmartView ID. Send `getAiringSchedule(null, 0u)` or `sequelsYouMissed(null, 0u)` on the corresponding object and call its `decodePage`. Reuse the object with each nonempty `nextPageToken`.

## Verification

Run `bash test-kotlin.sh` on Linux with a JDK, Kotlin compiler and JNA. It builds the native library, generates the bindings, and calls an ephemeral loopback ConnectRPC test server from the Kotlin consumer. Set `JNA_JAR` if the jar is outside `/usr/share/java/jna.jar`. Run `cargo deny --all-features check` here to check the adapter and generator.
