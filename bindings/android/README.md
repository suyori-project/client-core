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

Run `bash test-kotlin.sh` on Linux with a JDK, Kotlin compiler and JNA to build the library and exercise the generated interface. Set `JNA_JAR` if the jar is outside `/usr/share/java/jna.jar`. The adapter has its own lockfile and license policy. Run `cargo deny check` here to check its runtime and generator.
