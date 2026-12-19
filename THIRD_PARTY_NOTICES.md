# Third-Party Notices

Suyori Client Core and its Android adapter are dual-licensed under `MIT OR Apache-2.0`. Their dependencies retain their own licenses. The root and Android manifests each include a lockfile and a cargo-deny policy.

## Rust library

- `suyori-contracts` and the client primitives `aes-gcm`, `base64`, `getrandom`, `http`, `serde`, `serde_json`, `sha2`, `tempfile`, `thiserror`, `time`, `uuid` and `zeroize` use MIT or Apache-2.0.
- `connectrpc`, `buffa` and `buffa-types` use Apache-2.0.
- `rustls`, `rustls-native-certs` and `hyper-rustls` offer Apache-2.0, ISC or MIT. `rustls-webpki` and `untrusted` use ISC. `subtle` uses BSD-3-Clause.
- The TLS provider includes [AWS-LC](https://github.com/aws/aws-lc-rs). Its Rust and native dependencies include ISC, Apache-2.0, MIT and BSD-3-Clause components. Preserve their upstream copyright and license notices in binary distributions.

## Android adapter

The separate Kotlin adapter and its generator use [Mozilla UniFFI 0.33.0](https://github.com/mozilla/uniffi-rs/tree/98a29231317036ab3c228a8e4c05b88e40d6e439) under the [Mozilla Public License 2.0](https://www.mozilla.org/MPL/2.0/). The unmodified UniFFI source is available from that release and the versions pinned in [the adapter lockfile](bindings/android/Cargo.lock). Keep this notice and source information with distributions of the adapter.

The Kotlin test uses an externally supplied [JNA](https://github.com/java-native-access/jna) runtime, available under the Apache-2.0 license option. Applications bundling JNA must retain its notices.
