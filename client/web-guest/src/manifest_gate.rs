//! Browser/JWKS boundary for adopting the attested Host key.

use alchemy_protocol::frame_delta::parse_host_pub;
use alchemy_protocol::generation_gate::{decide_gen_rev, GenRev, GenRevDecision};
use alchemy_protocol::wire_crypto::{manifest_seal_blake3_hex, VerifyingKey, PUBLIC_KEY_LENGTH};
use alchemy_protocol::{protocol_pin_matches, SceneManifest};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{de::DeserializeOwned, Deserialize};

use crate::guest_session::GuestWireError;

const ISSUER: &str = "alchemy-world";

pub(super) struct ManifestCandidate {
    host: AcceptedHost,
    body_hash: String,
    world_seal: String,
    host_attestation: String,
}

#[derive(Clone, Copy)]
pub(super) struct AcceptedHost {
    pub(super) pubkey: [u8; PUBLIC_KEY_LENGTH],
    pub(super) verifying_key: VerifyingKey,
    pub(super) gen_rev: GenRev,
}

impl ManifestCandidate {
    pub(super) fn new(
        manifest: SceneManifest,
        expected_room: &str,
    ) -> Result<Self, GuestWireError> {
        if !protocol_pin_matches(&manifest.protocol_pin) || manifest.room_id != expected_room {
            return Err(GuestWireError("manifest_identity"));
        }
        let pubkey: [u8; PUBLIC_KEY_LENGTH] = manifest
            .host_pub
            .as_slice()
            .try_into()
            .map_err(|_| GuestWireError("manifest_host_pub"))?;
        let verifying_key =
            parse_host_pub(&pubkey).map_err(|_| GuestWireError("manifest_host_pub"))?;
        if manifest.world_seal.is_empty() || manifest.host_attestation.is_empty() {
            return Err(GuestWireError("manifest_missing_jwt"));
        }
        Ok(Self {
            host: AcceptedHost {
                pubkey,
                verifying_key,
                gen_rev: GenRev {
                    host_generation: manifest.host_generation,
                    revision: manifest.revision,
                },
            },
            body_hash: manifest_seal_blake3_hex(&manifest),
            world_seal: manifest.world_seal,
            host_attestation: manifest.host_attestation,
        })
    }

    pub(super) fn jwts_json(&self) -> Result<String, GuestWireError> {
        #[derive(serde::Serialize)]
        struct ManifestJwts<'a> {
            world_seal: &'a str,
            host_attestation: &'a str,
        }
        serde_json::to_string(&ManifestJwts {
            world_seal: &self.world_seal,
            host_attestation: &self.host_attestation,
        })
        .map_err(|_| GuestWireError("manifest_json"))
    }

    pub(super) fn verify_claims(
        &self,
        expected_room: &str,
        world_seal: VerifiedJwt<'_>,
        host_attestation: VerifiedJwt<'_>,
        now_unix_secs: u64,
        known: Option<AcceptedHost>,
    ) -> Result<(AcceptedHost, bool), GuestWireError> {
        let seal: SealClaims = world_seal
            .bound_claims(&self.world_seal)
            .ok_or(GuestWireError("manifest_world_seal"))?;
        let attest: AttestationClaims = host_attestation
            .bound_claims(&self.host_attestation)
            .ok_or(GuestWireError("manifest_host_attestation"))?;
        let incoming = self.host.gen_rev;
        if !seal.jwt.matches(
            "manifest_seal",
            "alchemy-manifest-seal",
            expected_room,
            incoming.host_generation,
            now_unix_secs,
        ) || seal.revision != incoming.revision
            || !seal.manifest_blake3.eq_ignore_ascii_case(&self.body_hash)
        {
            return Err(GuestWireError("manifest_world_seal"));
        }
        if !attest.jwt.matches(
            "host_attestation",
            "alchemy-host-attestation",
            expected_room,
            incoming.host_generation,
            now_unix_secs,
        ) || !host_pub_matches(&attest.host_pub, &self.host.pubkey)
        {
            return Err(GuestWireError("manifest_host_attestation"));
        }
        let generation_changed = match decide_gen_rev(known.map(|host| host.gen_rev), incoming) {
            GenRevDecision::AcceptFirst => false,
            GenRevDecision::AcceptNewGeneration => true,
            GenRevDecision::AcceptSameOrForward
                if known.is_some_and(|host| host.pubkey == self.host.pubkey) =>
            {
                false
            }
            _ => return Err(GuestWireError("manifest_gen_rev")),
        };
        Ok((self.host, generation_changed))
    }
}

fn host_pub_matches(encoded: &str, expected: &[u8; PUBLIC_KEY_LENGTH]) -> bool {
    let mut decoded = [0; PUBLIC_KEY_LENGTH];
    matches!(
        URL_SAFE_NO_PAD.decode_slice(encoded, &mut decoded),
        Ok(PUBLIC_KEY_LENGTH) if &decoded == expected
    )
}

/// Exact JWT and its original claims JSON after browser WebCrypto verification.
pub(super) struct VerifiedJwt<'a> {
    pub(super) compact: &'a str,
    pub(super) claims_json: &'a str,
}

impl VerifiedJwt<'_> {
    fn bound_claims<T: DeserializeOwned>(&self, expected_jwt: &str) -> Option<T> {
        // The JWT has already passed protocol string limits. Checking identity before
        // decoding binds the asynchronous JS result to this exact Manifest candidate.
        if self.compact != expected_jwt {
            return None;
        }
        let (header, remaining) = self.compact.split_once('.')?;
        let (payload, signature) = remaining.split_once('.')?;
        if signature.is_empty() || signature.contains('.') || self.claims_json.len() > payload.len()
        {
            return None;
        }
        #[derive(Deserialize)]
        struct Header {
            alg: String,
            kid: String,
        }
        let header: Header = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()?;
        if header.alg != "RS256" || header.kid.is_empty() {
            return None;
        }
        let payload = URL_SAFE_NO_PAD.decode(payload).ok()?;
        // Exact bytes also preserve unsigned 64-bit claims across the JS boundary.
        if payload != self.claims_json.as_bytes() {
            return None;
        }
        serde_json::from_slice(&payload).ok()
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct JwtClaims {
    iss: String,
    aud: Audience,
    typ: String,
    // Native requires a string subject; host identity is bound by the attested public key.
    #[serde(rename = "sub")]
    _sub: String,
    room_id: String,
    host_generation: u64,
    exp: i64,
    nbf: Option<u64>,
}

impl JwtClaims {
    fn matches(
        &self,
        typ: &str,
        aud: &str,
        room_id: &str,
        host_generation: u64,
        now_unix_secs: u64,
    ) -> bool {
        self.iss == ISSUER
            && match &self.aud {
                Audience::One(value) => value == aud,
                Audience::Many(values) => values.iter().any(|value| value == aud),
            }
            && self.typ == typ
            && self.room_id == room_id
            && self.host_generation == host_generation
            && u64::try_from(self.exp).is_ok_and(|exp| exp > now_unix_secs)
            && self.nbf.is_none_or(|nbf| nbf <= now_unix_secs)
    }
}

#[derive(Deserialize)]
struct SealClaims {
    #[serde(flatten)]
    jwt: JwtClaims,
    revision: u64,
    manifest_blake3: String,
}

#[derive(Deserialize)]
struct AttestationClaims {
    #[serde(flatten)]
    jwt: JwtClaims,
    host_pub: String,
}
