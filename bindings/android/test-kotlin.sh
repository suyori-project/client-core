#!/usr/bin/env bash
# Compile the generated Kotlin and invoke the actual native library on Linux.
set -euo pipefail
cd "$(dirname "$0")"
jna="${JNA_JAR:-/usr/share/java/jna.jar}"
target="${CARGO_TARGET_DIR:-target}"
cargo build --locked --no-default-features --features uniffi --lib
cargo run --locked --no-default-features --features bindgen --bin uniffi-bindgen -- \
    generate --library "$target/debug/libsuyori_client_core.so" --metadata-no-deps \
    --no-format --language kotlin --out-dir "$target/kotlin"
kotlinc -cp "$jna" "$target/kotlin/org/suyori/client/core/suyori_client_core.kt" \
    Smoke.kt -include-runtime -d "$target/smoke.jar"
java -Djna.library.path="$target/debug" -cp "$target/smoke.jar:$jna" SmokeKt
