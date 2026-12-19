# Repository Instructions (`client-core`)

## Scope
Portable client-side Rust library (`suyori-client-core`) shared by the desktop Rust client and Android via a separate UniFFI adapter.

## Rules
- Preserve `MIT OR Apache-2.0` licensing across the crate and its entire dependency graph; never depend on copyleft (`AGPL-3.0-or-later`, `GPL-*`) crates.
- Maintain `#![forbid(unsafe_code)]`, `#![warn(missing_docs)]`, and zero `.unwrap()` / `.expect()` calls in library code.
- Keep core modules (`capabilities`, `offline_queue`, `watch_together`, `session`) compiling cleanly under `--no-default-features`.
- Never log, format, or expose OAuth/session tokens or PKCE verifiers in `Debug` or error output.
- Remain strictly protocol-generic; never reference private repositories, unofficial scrapers, or commercial debrid providers.

## Validation
- Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked`, `cargo test --no-default-features --locked`, and `cargo-deny check` before pushing. Run `bash bindings/android/test-kotlin.sh` for the Kotlin interface and check both Cargo manifests.
- Sign commits with SSH (`git commit -S`).
