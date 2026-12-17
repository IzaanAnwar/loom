//! The `webauthn` format: an assertion whose `clientDataJSON.challenge` is unpadded base64url of the 32-byte weft
//! challenge, with UP=1, UV=1, BE=0 and BS=0, the exact origin, no cross-origin, and a low-S ES256 signature.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::VerifyingKey;
use p256::ecdsa::signature::Verifier;
use sha2::{Digest, Sha256};

use super::UvError;

pub const FLAG_UP: u8 = 0x01;
pub const FLAG_UV: u8 = 0x04;
pub const FLAG_BE: u8 = 0x08;
pub const FLAG_BS: u8 = 0x10;
pub const FLAG_AT: u8 = 0x40;

/// What the directory holds for an enrolled WebAuthn uv key.
#[derive(Debug, Clone)]
pub struct EnrolledCredential {
    pub rp_id: String,
    pub origin: String,
    pub key: VerifyingKey,
}

pub struct Assertion<'a> {
    pub authenticator_data: &'a [u8],
    pub client_data_json: &'a [u8],
    pub signature_der: &'a [u8],
}

#[derive(Debug, PartialEq, Eq)]
pub struct Verified {
    pub flags: u8,
    pub sign_count: u32,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientData {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(default)]
    cross_origin: Option<bool>,
    #[serde(default)]
    top_origin: Option<String>,
}

pub fn verify_assertion(
    credential: &EnrolledCredential,
    challenge: &[u8; 32],
    assertion: &Assertion,
) -> Result<Verified, UvError> {
    let client: ClientData = serde_json::from_slice(assertion.client_data_json)
        .map_err(|_| UvError::BadClientData("json"))?;
    if client.kind != "webauthn.get" {
        return Err(UvError::BadClientData("type"));
    }
    if client.challenge != URL_SAFE_NO_PAD.encode(challenge) {
        return Err(UvError::BadClientData("challenge"));
    }
    if client.origin != credential.origin {
        return Err(UvError::BadClientData("origin"));
    }
    if client.cross_origin == Some(true) || client.top_origin.is_some() {
        return Err(UvError::BadClientData("cross_origin"));
    }

    let data = assertion.authenticator_data;
    if data.len() < 37 {
        return Err(UvError::BadAuthenticatorData("length"));
    }
    if data[..32] != Sha256::digest(credential.rp_id.as_bytes())[..] {
        return Err(UvError::BadAuthenticatorData("rp_id_hash"));
    }
    let flags = data[32];
    require_device_bound_uv(flags)?;

    let signature = p256::ecdsa::Signature::from_der(assertion.signature_der)
        .map_err(|_| UvError::BadSignatureEncoding)?;
    if signature.normalize_s() != signature {
        return Err(UvError::HighS);
    }
    signature_valid(&credential.key, data, assertion.client_data_json, &signature)?;

    let count: [u8; 4] = data[33..37].try_into().map_err(|_| UvError::BadAuthenticatorData("length"))?;
    Ok(Verified { flags, sign_count: u32::from_be_bytes(count) })
}

/// ES256 over `authenticatorData || SHA-256(clientDataJSON)` (WebAuthn §7.2 step 20).
pub fn signature_valid(
    key: &VerifyingKey,
    authenticator_data: &[u8],
    client_data_json: &[u8],
    signature: &p256::ecdsa::Signature,
) -> Result<(), UvError> {
    let mut signed = authenticator_data.to_vec();
    signed.extend_from_slice(&Sha256::digest(client_data_json));
    key.verify(&signed, signature).map_err(|_| UvError::BadSignature)
}

/// Same rule at registration and at every assertion: BE never changes for a
/// credential (WebAuthn L3 §6.1.3), so a BE=1 credential is refused at enrollment.
pub fn require_device_bound_uv(flags: u8) -> Result<(), UvError> {
    if flags & FLAG_UP == 0 {
        return Err(UvError::FlagMissing("UP"));
    }
    if flags & FLAG_UV == 0 {
        return Err(UvError::FlagMissing("UV"));
    }
    if flags & (FLAG_BE | FLAG_BS) != 0 {
        return Err(UvError::BackupEligible);
    }
    Ok(())
}

/// The parts of registration authenticator data that enrollment needs.
#[derive(Debug)]
pub struct AttestedCredential {
    pub flags: u8,
    pub aaguid: [u8; 16],
    pub credential_id: Vec<u8>,
    pub key: VerifyingKey,
}

pub fn parse_registration_auth_data(data: &[u8], rp_id: &str) -> Result<AttestedCredential, UvError> {
    if data.len() < 55 || data[..32] != Sha256::digest(rp_id.as_bytes())[..] {
        return Err(UvError::BadAuthenticatorData("header"));
    }
    let flags = data[32];
    if flags & FLAG_AT == 0 {
        return Err(UvError::BadAuthenticatorData("no attested credential"));
    }
    let aaguid: [u8; 16] = data[37..53].try_into().map_err(|_| UvError::BadAuthenticatorData("header"))?;
    let id_len = u16::from_be_bytes([data[53], data[54]]) as usize;
    let id_end = 55 + id_len;
    let credential_id = data.get(55..id_end).ok_or(UvError::BadAuthenticatorData("id"))?.to_vec();
    let key = cose_es256_key(&data[id_end..])?;
    Ok(AttestedCredential { flags, aaguid, credential_id, key })
}

/// COSE_Key with kty=2 (EC2), alg=-7 (ES256), crv=1 (P-256).
fn cose_es256_key(cbor: &[u8]) -> Result<VerifyingKey, UvError> {
    use ciborium::value::{Integer, Value};
    let value: Value = ciborium::de::from_reader(cbor).map_err(|_| UvError::BadKey)?;
    let map = value.as_map().ok_or(UvError::BadKey)?;
    let field = |label: i64| {
        map.iter()
            .find(|(k, _)| k.as_integer() == Some(Integer::from(label)))
            .map(|(_, v)| v)
    };
    let int = |label: i64| field(label).and_then(Value::as_integer).map(i128::from);
    if int(1) != Some(2) || int(3) != Some(-7) || int(-1) != Some(1) {
        return Err(UvError::BadKey);
    }
    let x = field(-2).and_then(Value::as_bytes).ok_or(UvError::BadKey)?;
    let y = field(-3).and_then(Value::as_bytes).ok_or(UvError::BadKey)?;
    if x.len() != 32 || y.len() != 32 {
        return Err(UvError::BadKey);
    }
    let mut sec1 = vec![0x04];
    sec1.extend_from_slice(x);
    sec1.extend_from_slice(y);
    VerifyingKey::from_sec1_bytes(&sec1).map_err(|_| UvError::BadKey)
}

#[cfg(test)]
pub(crate) mod tests {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use p256::ecdsa::signature::Signer;
    use p256::ecdsa::{Signature, SigningKey};
    use sha2::{Digest, Sha256};

    use super::*;

    pub const RP: &str = "weft.example.org";
    pub const ORIGIN: &str = "https://weft.example.org";

    pub fn test_key() -> SigningKey {
        SigningKey::from_slice(&Sha256::digest(b"weft test webauthn key")).unwrap()
    }

    pub fn credential() -> EnrolledCredential {
        EnrolledCredential { rp_id: RP.into(), origin: ORIGIN.into(), key: *test_key().verifying_key() }
    }

    /// An assertion over `challenge`: `(authenticator_data, client_data_json, signature_der)`, low S.
    pub fn assert_over(challenge: &[u8; 32], flags: u8, client: Option<String>) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let mut data = Sha256::digest(RP.as_bytes()).to_vec();
        data.push(flags);
        data.extend_from_slice(&7u32.to_be_bytes());
        let client = client.unwrap_or_else(|| {
            format!(
                r#"{{"challenge":"{}","crossOrigin":false,"origin":"{ORIGIN}","type":"webauthn.get"}}"#,
                URL_SAFE_NO_PAD.encode(challenge)
            )
        });
        let mut signed = data.clone();
        signed.extend_from_slice(&Sha256::digest(client.as_bytes()));
        let sig: Signature = test_key().sign(&signed);
        (data, client.into_bytes(), sig.normalize_s().to_der().as_bytes().to_vec())
    }

    fn check(challenge: &[u8; 32], parts: &(Vec<u8>, Vec<u8>, Vec<u8>)) -> Result<Verified, UvError> {
        let a = Assertion { authenticator_data: &parts.0, client_data_json: &parts.1, signature_der: &parts.2 };
        verify_assertion(&credential(), challenge, &a)
    }

    #[test]
    fn a_device_bound_assertion_verifies_and_every_policy_breach_is_refused() {
        let challenge = [0x5a; 32];
        let ok = assert_over(&challenge, FLAG_UP | FLAG_UV, None);
        assert_eq!(check(&challenge, &ok).map(|v| v.sign_count), Ok(7));
        assert_eq!(check(&[0x5b; 32], &ok), Err(UvError::BadClientData("challenge")), "another challenge");
        for (flags, err) in [
            (FLAG_UP | FLAG_UV | FLAG_BE | FLAG_BS, UvError::BackupEligible),
            (FLAG_UP | FLAG_UV | FLAG_BE, UvError::BackupEligible),
            (FLAG_UP | FLAG_UV | FLAG_BS, UvError::BackupEligible),
            (FLAG_UP, UvError::FlagMissing("UV")),
            (FLAG_UV, UvError::FlagMissing("UP")),
        ] {
            assert_eq!(check(&challenge, &assert_over(&challenge, flags, None)), Err(err), "flags {flags:#x}");
        }
        let c = URL_SAFE_NO_PAD.encode(challenge);
        for (client, why) in [
            (format!(r#"{{"challenge":"{c}","origin":"{ORIGIN}","type":"webauthn.create"}}"#), "type"),
            (format!(r#"{{"challenge":"{c}","origin":"https://evil.example.org","type":"webauthn.get"}}"#), "origin"),
            (format!(r#"{{"challenge":"{c}","crossOrigin":true,"origin":"{ORIGIN}","type":"webauthn.get"}}"#), "cross_origin"),
            (
                format!(r#"{{"challenge":"{c}","origin":"{ORIGIN}","topOrigin":"https://x.example","type":"webauthn.get"}}"#),
                "cross_origin",
            ),
            (format!(r#"{{"challenge":"{c}=","origin":"{ORIGIN}","type":"webauthn.get"}}"#), "challenge"),
        ] {
            let parts = assert_over(&challenge, FLAG_UP | FLAG_UV, Some(client));
            assert_eq!(check(&challenge, &parts), Err(UvError::BadClientData(why)), "{why}");
        }
        // A flag bit flipped after signing breaks the signature.
        let mut flipped = ok.clone();
        flipped.0[32] |= 0x02;
        assert_eq!(check(&challenge, &flipped), Err(UvError::BadSignature));
        // Another rp id.
        let mut other_rp = ok.clone();
        other_rp.0[0] ^= 1;
        assert_eq!(check(&challenge, &other_rp), Err(UvError::BadAuthenticatorData("rp_id_hash")));
    }
}
