# Suyori Client Core

> **Status:** Pre-alpha library — paused pending Milestone 1. Core PKCE, offline queue, and Watch Together clock math are unit-tested, while `SuyoriClient` currently supports plaintext HTTP only (no TLS), lacks token storage/refresh, and has no UniFFI or WebAssembly bindings yet. See [issue #1](https://github.com/suyori-project/client-core/issues/1) and the [Suyori Roadmap](https://github.com/orgs/suyori-project/projects/1).

Portable Rust client core library for [Suyori](https://github.com/suyori-project), dual-licensed under `MIT OR Apache-2.0`.

`suyori-client-core` provides shared client-side primitives built on top of [`suyori-contracts`](https://github.com/suyori-project/sdk-rust) and [`suyori-project/contracts`](https://github.com/suyori-project/contracts), designed to run cleanly across Web/WASM, Desktop, and Android targets.

## Modules

- **`capabilities`** — Declarative `ClientCapabilities` builder and device presets (`webgpu_jassub`, `browser_video_fallback`, `desktop_libmpv`, `android_media3`).
- **`offline_queue`** — Serializable `OfflineProgressQueue` with UUIDv7 `idempotency_key` generation, in-place coalescing of repeated episode progress and library updates, ordered drain/ack, and exponential retry backoff.
- **`watch_together`** — `WatchTogetherClockSync` for projecting authoritative room playback position, estimating clock offset, and recommending in-sync, soft playback-rate nudge, pause/play, or hard-seek actions.
- **`session`** — RFC 7636 PKCE S256 verifier/challenge generator and session token expiration tracker with redacted `Debug` output.
- **`client`** *(optional `native-http` feature, enabled by default)* — Typed ConnectRPC facade (`SuyoriClient<T>`) wrapping `AuthService`, `ProfileService`, `LibraryService`, `MediaService`, `ViewService`, `PlaybackService`, and `WatchTogetherService` over either `HttpClient` or in-memory `ServiceTransport`.

## Feature Flags

- `native-http` *(default)* — Enables `SuyoriClient<T>` and ConnectRPC HTTP transport bindings.
- Build with `--no-default-features` for lightweight Web/WASM or custom-transport targets that only need capabilities, PKCE/session tracking, offline queue, Watch Together clock sync, and contract models.

## Quickstart

```rust
use suyori_client_core::capabilities::desktop_libmpv;
use suyori_client_core::session::PkcePair;

let caps = desktop_libmpv("desktop-main");
assert!(caps.supports_embedded_fonts);

let pkce = PkcePair::generate().expect("system CSPRNG");
assert_eq!(pkce.method(), "S256");
```

## Validation

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo check --no-default-features --locked
cargo test --no-default-features --locked
```

## Documentation & Contributing

- Architecture and client documentation: [`suyori-project/docs`](https://github.com/suyori-project/docs).
- Wire contracts and schemas: [`suyori-project/contracts`](https://github.com/suyori-project/contracts).
- Contribution guidelines: [CONTRIBUTING.md](https://github.com/suyori-project/.github/blob/main/CONTRIBUTING.md).
