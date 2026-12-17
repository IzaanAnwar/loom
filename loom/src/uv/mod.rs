//! User verification (spec §9.1, `week1-contracts.md` §3.1): exactly two proof formats in weft/1, both over the one
//! 32-byte challenge encoding of `weft::id` (`uv_challenge` for an op, `approve_challenge` for an approval).
//!
//! - `se-p256`: a Secure Enclave P-256 key on a Mac. ECDSA with SHA-256 over the challenge as the message, strict
//!   DER, low S. Enrolled as SPKI DER.
//! - `webauthn`: an ES256 credential (Windows Hello through `webauthn.dll`, an Android phone's authenticator, a FIDO2
//!   security key) with UP=1, UV=1, BE=0 and BS=0, a `webauthn.get` client data naming the exact origin, the
//!   challenge as unpadded base64url, and a low-S signature over `authData || SHA-256(clientDataJSON)`.
//!
//! The verifier never takes a challenge from the proof: the caller recomputes it from the op (`cid`) or from its own
//! approval record. High S is refused, so one act has one encoding and one `rid`. Proven in the D0 spike
//! (`spike-d0.md`); the surfaces that produce proofs are D1, D3 and C3.

pub mod p256sig;
pub mod webauthn;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use p256::ecdsa::VerifyingKey;
use serde_json::Value;

/// Why a uv proof was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UvError {
    BadKey,
    BadSignatureEncoding,
    HighS,
    BadSignature,
    BadClientData(&'static str),
    BadAuthenticatorData(&'static str),
    FlagMissing(&'static str),
    /// A synced (backup-eligible) credential: never a weft uv key.
    BackupEligible,
    /// The proof's `alg` isn't the enrolled key's format, or a field is missing.
    BadProof(&'static str),
}

/// An enrolled uv key's public half, by format.
#[derive(Debug, Clone)]
pub enum Enrolled {
    SeP256 { key: VerifyingKey },
    Webauthn(webauthn::EnrolledCredential),
}

impl Enrolled {
    /// The format name a proof's `alg` must carry.
    pub fn alg(&self) -> &'static str {
        match self {
            Enrolled::SeP256 { .. } => "se-p256",
            Enrolled::Webauthn(_) => "webauthn",
        }
    }

    /// A Mac key from its SPKI DER (91 bytes).
    pub fn se_p256(spki: &[u8]) -> Result<Enrolled, UvError> {
        Ok(Enrolled::SeP256 { key: p256sig::key_from_spki(spki)? })
    }
}

fn b64(proof: &Value, field: &'static str, url: bool) -> Result<Vec<u8>, UvError> {
    let s = proof.get(field).and_then(Value::as_str).ok_or(UvError::BadProof(field))?;
    let engine = if url { &URL_SAFE_NO_PAD } else { &STANDARD };
    engine.decode(s).map_err(|_| UvError::BadProof(field))
}

/// Verifies a submission's `uv` object against the enrolled key and the challenge the caller recomputed.
/// `se-p256`: `{alg, key, value: base64(DER)}`. `webauthn`: `{alg, key, authenticator_data, client_data_json,
/// signature}`, each unpadded base64url.
pub fn verify(enrolled: &Enrolled, challenge: &[u8; 32], proof: &Value) -> Result<(), UvError> {
    if proof.get("alg").and_then(Value::as_str) != Some(enrolled.alg()) {
        return Err(UvError::BadProof("alg"));
    }
    match enrolled {
        Enrolled::SeP256 { key } => p256sig::verify(key, challenge, &b64(proof, "value", false)?),
        Enrolled::Webauthn(credential) => {
            let authenticator_data = b64(proof, "authenticator_data", true)?;
            let client_data_json = b64(proof, "client_data_json", true)?;
            let signature_der = b64(proof, "signature", true)?;
            let assertion = webauthn::Assertion {
                authenticator_data: &authenticator_data,
                client_data_json: &client_data_json,
                signature_der: &signature_der,
            };
            webauthn::verify_assertion(credential, challenge, &assertion).map(|_| ())
        }
    }
}
