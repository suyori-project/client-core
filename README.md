# Suyori Client Core

Shared Rust primitives for Suyori desktop and Android clients. The desktop client uses Rust directly. Android calls a separate [UniFFI adapter](bindings/android) from Kotlin. The web client uses TypeScript.

This library is pre-alpha. Follow [issue #1](https://github.com/suyori-project/client-core/issues/1) for native integration status and the [deploy test](https://github.com/suyori-project/deploy/issues/5) for cross-component verification.

## Desktop sign-in

The default `native-http` feature provides typed [ConnectRPC clients](https://github.com/suyori-project/sdk-rust) and a session manager. `connect_https` uses system trust roots. For an internal certificate authority, use `connect_https_with_ca` with a trusted PEM bundle. This replaces the set of roots for that client.

```rust
use suyori_client_core::client::SuyoriClient;
use suyori_client_core::native::{MemoryStore, NativeSession};

let client = SuyoriClient::connect_https("https://media.example.org")?;
let mut session = NativeSession::new(client, MemoryStore::default())?;
let url = session.begin_login("identity_oidc", "org.example.app:/callback").await?;
```

Validate the authorization URL against your configured identity provider and open it in the system browser. At the registered callback, pass the authorization code and state to `session.finish_login(&code, &state).await?`. Each attempt has a single-use S256 verifier. The app must keep the session object alive across the callback.

Call `session.authenticated().await?` before an operation to get a bearer client. It rotates credentials when expiry is within 60 seconds. Call `session.refresh().await?` on an early authentication rejection. Share one session owner across requests to serialize rotation. `session.logout().await` attempts remote revocation and clears local credentials even on network failure.

`MemoryStore` keeps credentials for this process. For persistent sign-in, implement `SessionStore` using the system credential manager or use `EncryptedFileStore` with a dedicated random key retrieved from it. Keep the file in private app data. Use separate storage per server and account. Do not log bearer headers, OAuth callback URLs or store records.

## Choosing a stream

Use a `playback::PlaybackTarget` with the active profile, canonical media ID, optional episode ID and actual device capabilities. Pass `None` for a standalone movie. Build capabilities with `ClientCapabilitiesBuilder` and advertise only formats and decoding limits available to the player.

Read `playback::stream_selection_mode(&profile.playback_preferences)` on a Play, Resume or episode action. The default is `AutoBest`. For `AlwaysChoose` or an explicit Versions action, call `client.list_playback_options(&target, false).await?` and show the options in server order. Listing opens no playback session. To persist a choice of mode, call `client.update_stream_selection_mode(&profile, mode)` with a freshly fetched profile so the rest of the settings are preserved.

```rust
use suyori_client_core::playback::{PlaybackAttempt, StreamChoice};

let mut attempt = PlaybackAttempt::new(target, 2);
let choice = StreamChoice::Preferred(&selected.option_id);
let playback = client.resolve_playback(&mut attempt, choice, false).await?;
```

Use `StreamChoice::AutoBest` for one-click playback. Keep the attempt until teardown. When a player fails, call `client.report_playback_failure_and_failover` with the mutable attempt, failed stream's session ID and a `PlaybackFailureReason`. Replace the player input and use the new session for subsequent progress. The example permits two replacements. A local limit or exhausted server choices return `FailoverExhausted`. Start a fresh attempt for a new episode.

Offer `StreamChoice::CacheAndPlay(&selected.option_id)` only on explicit request when `selected.acquisition_allowed` is true. While queued or caching, schedule `client.poll_cache_progress(&mut attempt)` using `attempt.poll_window()`. Wait until the first instant and stop before the second. A progress hint from listing cannot start a poll. Ready responses carry the playable stream. Failure ends the reservation. On cancellation, playback end or error, call `client.stop_playback_session(&mut attempt)`. A failed stop can be retried. Keep stream URLs, headers and session IDs out of logs.

## Airing calendar and sequels

Use `catalog::AiringSchedule::new(start, end, domain, profile_id)` with an inclusive start and exclusive end. Request Anime, Show or both. Pass a profile to include its library status and progress for titles already in the library. Fetch pages with `client.get_airing_schedule(&schedule, page)`.

Create `catalog::SequelsYouMissed::new(profile_id, view_id)` with the configured SmartView ID for the `sequels_you_missed` builtin. Fetch results with `client.sequels_you_missed(&view, page)` and preserve the server's ordering and degraded flag. For either query use `None` on the first page, then a `PageRequest` with the returned cursor until `next_page_token` is empty.

## Offline writes

Use a separate `OfflineProgressQueue` for each server, user and profile. Persist its JSON in protected app storage after every change, then call `flush_offline_queue` on the authenticated client when the network returns. Retries retain the same idempotency key and recording time. A newer position supersedes a pending one. Permanent rejections are counted in the drain report.

Partial episode positions use `ReportPlaybackProgress`. At Core's 85% completion threshold, an explicitly unwatched episode uses `MarkEpisodeWatched` with the flag set to false so a seek to the credits cannot complete it. Standalone movies use an empty episode identifier in the queue. Core applies its playback completion policy to those reports.

The transport-independent `--no-default-features` build provides the request builders, playback state, catalog validation, queue, capability builders, PKCE, session expiry tracking and Watch Together clock synchronization.

## Build and verify

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --no-default-features --locked
cargo deny check
bash bindings/android/test-kotlin.sh
```

The [native socket test](examples/native_gate) needs an isolated [Suyori deployment](https://github.com/suyori-project/deploy) with its test identity provider, a private TLS CA, short-lived bearer authentication and the native playback fixtures. It signs in as a test user and writes playback progress.

```sh
cargo run --locked --example native_gate -- \
  https://127.0.0.1:8443 /path/to/ca.pem http://127.0.0.1:4000 \
  desktop-capabilities.json android-capabilities.json
```

The last two paths are protobuf JSON capability exports from the applications. Omit both to exercise the library presets. The test waits for real bearer expiry and checks that the original credential is rejected before refreshing.

For wire definitions, see [Suyori contracts](https://github.com/suyori-project/contracts). See [third-party notices](THIRD_PARTY_NOTICES.md) for dependency licenses.
