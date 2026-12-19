//! RFC 7636 PKCE S256 generation and redacted session token expiration tracking.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::suyori::api::v1::SessionTokens;
use time::{Duration, OffsetDateTime};

use crate::ClientCoreError;
use zeroize::Zeroize;

const PKCE_MIN_VERIFIER_LEN: usize = 43;
const PKCE_MAX_VERIFIER_LEN: usize = 128;
const PKCE_RANDOM_BYTES: usize = 32;
const DEFAULT_REFRESH_LEEWAY_SECONDS: i64 = 60;

/// RFC 7636 PKCE S256 verifier and derived challenge pair.
///
/// The `Debug` implementation always redacts the secret `verifier` to prevent accidental
/// leakage in logs or telemetry.
#[derive(Clone, PartialEq, Eq)]
pub struct PkcePair {
    verifier: String,
    challenge: String,
}

impl PkcePair {
    /// Generate a fresh PKCE S256 pair using 256 bits of OS CSPRNG entropy.
    pub fn generate() -> Result<Self, ClientCoreError> {
        let mut bytes = [0u8; PKCE_RANDOM_BYTES];
        getrandom::fill(&mut bytes)
            .map_err(|err| ClientCoreError::InvalidPkce(format!("OS CSPRNG error: {err}")))?;
        let verifier = URL_SAFE_NO_PAD.encode(bytes);
        Self::from_verifier(verifier)
    }

    /// Construct a PKCE S256 pair from an explicit RFC 7636 verifier string.
    ///
    /// Enforces RFC 7636 §4.1 length (`43..=128`) and unreserved ASCII character set
    /// (`[A-Za-z0-9\-._~]`).
    pub fn from_verifier(verifier: impl Into<String>) -> Result<Self, ClientCoreError> {
        let verifier = verifier.into();
        let len = verifier.len();
        if !(PKCE_MIN_VERIFIER_LEN..=PKCE_MAX_VERIFIER_LEN).contains(&len) {
            return Err(ClientCoreError::InvalidPkce(format!(
                "code verifier length {len} outside RFC 7636 bounds ({PKCE_MIN_VERIFIER_LEN}..={PKCE_MAX_VERIFIER_LEN})"
            )));
        }
        if !verifier.bytes().all(is_rfc7636_unreserved) {
            return Err(ClientCoreError::InvalidPkce(
                "code verifier contains non-RFC-7636 characters".to_owned(),
            ));
        }

        let digest = Sha256::digest(verifier.as_bytes());
        let challenge = URL_SAFE_NO_PAD.encode(digest);
        Ok(Self {
            verifier,
            challenge,
        })
    }

    /// Return the OAuth 2.0 PKCE challenge method (`"S256"`).
    pub const fn method(&self) -> &'static str {
        "S256"
    }

    /// Return the secret PKCE `code_verifier` for `AuthService.FinishLogin`.
    pub fn verifier(&self) -> &str {
        &self.verifier
    }

    /// Return the derived PKCE `code_challenge` for `AuthService.BeginLogin`.
    pub fn challenge(&self) -> &str {
        &self.challenge
    }
}

impl Drop for PkcePair {
    fn drop(&mut self) {
        self.verifier.zeroize();
    }
}

impl fmt::Debug for PkcePair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PkcePair")
            .field("method", &self.method())
            .field("verifier", &"[REDACTED]")
            .field("challenge", &self.challenge)
            .finish()
    }
}

const fn is_rfc7636_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

/// Client session token state and expiration tracker.
///
/// Both `access_token` and `refresh_token` are permanently redacted in `Debug` output.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionTracker {
    access_token: String,
    refresh_token: Option<String>,
    expires_at: OffsetDateTime,
    refresh_leeway: Duration,
}

impl SessionTracker {
    /// Create a tracker from explicit token strings and expiration time.
    pub fn new(
        access_token: impl Into<String>,
        refresh_token: Option<String>,
        expires_at: OffsetDateTime,
    ) -> Self {
        Self {
            access_token: access_token.into(),
            refresh_token: refresh_token.filter(|tok| !tok.is_empty()),
            expires_at,
            refresh_leeway: Duration::seconds(DEFAULT_REFRESH_LEEWAY_SECONDS),
        }
    }

    /// Create a tracker directly from a Protobuf [`SessionTokens`] message.
    pub fn from_proto(tokens: &SessionTokens) -> Result<Self, ClientCoreError> {
        let ts = tokens
            .expires_at
            .as_option()
            .ok_or_else(|| ClientCoreError::InvalidTimestamp("missing expires_at".to_owned()))?;
        let expires_at = proto_timestamp_to_offset_datetime(ts)?;
        let refresh = if tokens.refresh_token.is_empty() {
            None
        } else {
            Some(tokens.refresh_token.clone())
        };
        Ok(Self::new(tokens.access_token.clone(), refresh, expires_at))
    }

    /// Configure the proactive refresh window before hard expiration (defaults to 60 seconds).
    pub fn with_refresh_leeway(mut self, leeway: Duration) -> Self {
        self.refresh_leeway = if leeway.is_negative() {
            Duration::ZERO
        } else {
            leeway
        };
        self
    }

    /// Replace active tokens after a login or refresh response.
    pub fn update_from_proto(&mut self, tokens: &SessionTokens) -> Result<(), ClientCoreError> {
        let updated = Self::from_proto(tokens)?.with_refresh_leeway(self.refresh_leeway);
        *self = updated;
        Ok(())
    }

    /// Return the active bearer access token.
    pub fn access_token(&self) -> &str {
        &self.access_token
    }

    /// Return the optional refresh token if present.
    pub fn refresh_token(&self) -> Option<&str> {
        self.refresh_token.as_deref()
    }

    /// Return the UTC expiration instant of the current access token.
    pub const fn expires_at(&self) -> OffsetDateTime {
        self.expires_at
    }

    /// Return the configured proactive refresh leeway window.
    pub const fn refresh_leeway(&self) -> Duration {
        self.refresh_leeway
    }

    /// Return `true` when `now` is at or past `expires_at`.
    pub fn is_expired(&self, now: OffsetDateTime) -> bool {
        now >= self.expires_at
    }

    /// Return `true` when the token is expired or within `refresh_leeway` of expiring.
    pub fn needs_refresh(&self, now: OffsetDateTime) -> bool {
        now + self.refresh_leeway >= self.expires_at
    }

    /// Return remaining validity duration, clamped to [`Duration::ZERO`] when expired.
    pub fn time_remaining(&self, now: OffsetDateTime) -> Duration {
        let remaining = self.expires_at - now;
        if remaining.is_negative() {
            Duration::ZERO
        } else {
            remaining
        }
    }

    /// Format the HTTP `Authorization` header value (`Bearer <token>`).
    pub fn authorization_header(&self) -> String {
        format!("Bearer {}", self.access_token)
    }
}

impl Drop for SessionTracker {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
    }
}

impl fmt::Debug for SessionTracker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionTracker")
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_at", &self.expires_at)
            .field("refresh_leeway", &self.refresh_leeway)
            .finish()
    }
}

/// Convert a Protobuf [`Timestamp`] into a UTC [`OffsetDateTime`].
pub(crate) fn proto_timestamp_to_offset_datetime(
    ts: &Timestamp,
) -> Result<OffsetDateTime, ClientCoreError> {
    if !(0..1_000_000_000).contains(&ts.nanos) {
        return Err(ClientCoreError::InvalidTimestamp(format!(
            "nanos {} outside valid range 0..1_000_000_000",
            ts.nanos
        )));
    }
    let total_nanos = i128::from(ts.seconds)
        .checked_mul(1_000_000_000)
        .and_then(|sec_ns| sec_ns.checked_add(i128::from(ts.nanos)))
        .ok_or_else(|| ClientCoreError::InvalidTimestamp("timestamp overflow".to_owned()))?;
    OffsetDateTime::from_unix_timestamp_nanos(total_nanos)
        .map_err(|err| ClientCoreError::InvalidTimestamp(err.to_string()))
}

#[cfg(test)]
mod tests {
    use suyori_contracts::buffa::MessageField;

    use super::*;

    #[test]
    fn pkce_matches_rfc7636_appendix_b_vector() {
        // RFC 7636 Appendix B test vector:
        // verifier: dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk
        // S256 challenge: E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM
        let pair = PkcePair::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")
            .expect("valid RFC 7636 verifier");
        assert_eq!(pair.method(), "S256");
        assert_eq!(
            pair.challenge(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn pkce_generate_produces_valid_unique_pairs_and_redacts_debug() {
        let a = PkcePair::generate().expect("generate pair A");
        let b = PkcePair::generate().expect("generate pair B");
        assert_eq!(a.verifier().len(), 43);
        assert_eq!(a.challenge().len(), 43);
        assert_ne!(a.verifier(), b.verifier());
        assert_ne!(a.challenge(), b.challenge());

        let dbg = format!("{a:?}");
        assert!(dbg.contains("[REDACTED]"));
        assert!(!dbg.contains(a.verifier()));
        assert!(dbg.contains(a.challenge()));
    }

    #[test]
    fn pkce_rejects_short_or_invalid_verifiers() {
        assert!(PkcePair::from_verifier("too-short").is_err());
        let bad_chars = "a".repeat(42) + "!";
        assert!(PkcePair::from_verifier(bad_chars).is_err());
        let too_long = "a".repeat(129);
        assert!(PkcePair::from_verifier(too_long).is_err());
    }

    #[test]
    fn session_tracker_tracks_expiry_and_redacts_secrets() {
        let expires_at = OffsetDateTime::from_unix_timestamp(1_800_000_600).expect("valid ts");
        let proto = SessionTokens {
            access_token: "suyori_access_secret_value".to_owned(),
            refresh_token: "suyori_refresh_secret_value".to_owned(),
            expires_at: MessageField::some(Timestamp {
                seconds: expires_at.unix_timestamp(),
                nanos: 0,
                ..Default::default()
            }),
            ..Default::default()
        };

        let tracker = SessionTracker::from_proto(&proto)
            .expect("valid tokens")
            .with_refresh_leeway(Duration::seconds(120));

        let early = expires_at - Duration::seconds(300);
        assert!(!tracker.is_expired(early));
        assert!(!tracker.needs_refresh(early));
        assert_eq!(tracker.time_remaining(early), Duration::seconds(300));

        let in_leeway = expires_at - Duration::seconds(90);
        assert!(!tracker.is_expired(in_leeway));
        assert!(tracker.needs_refresh(in_leeway));

        let after = expires_at + Duration::seconds(10);
        assert!(tracker.is_expired(after));
        assert!(tracker.needs_refresh(after));
        assert_eq!(tracker.time_remaining(after), Duration::ZERO);

        let dbg = format!("{tracker:?}");
        assert!(!dbg.contains("suyori_access_secret_value"));
        assert!(!dbg.contains("suyori_refresh_secret_value"));
        assert!(dbg.contains("[REDACTED]"));
    }
}
