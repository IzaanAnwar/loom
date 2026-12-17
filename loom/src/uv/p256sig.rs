//! The `se-p256` format: ECDSA P-256 with SHA-256, the message being the 32-byte challenge, the signature strict DER
//! with low S.

use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::pkcs8::DecodePublicKey;

use super::UvError;

/// Enrolled keys are stored as SubjectPublicKeyInfo DER.
pub fn key_from_spki(spki: &[u8]) -> Result<VerifyingKey, UvError> {
    VerifyingKey::from_public_key_der(spki).map_err(|_| UvError::BadKey)
}

/// Secure Enclave signatures come out high S about half the time; the device normalises before submitting so one
/// proof has exactly one encoding.
pub fn normalize_der(der: &[u8]) -> Result<Vec<u8>, UvError> {
    let signature = Signature::from_der(der).map_err(|_| UvError::BadSignatureEncoding)?;
    Ok(signature.normalize_s().to_der().as_bytes().to_vec())
}

/// Strict DER, low S, and a valid signature over `challenge`.
pub fn verify(key: &VerifyingKey, challenge: &[u8; 32], der: &[u8]) -> Result<(), UvError> {
    let signature = Signature::from_der(der).map_err(|_| UvError::BadSignatureEncoding)?;
    if signature.normalize_s() != signature {
        return Err(UvError::HighS);
    }
    key.verify(challenge, &signature).map_err(|_| UvError::BadSignature)
}

/// For platforms whose API returns IEEE P1363 `r || s` (CNG): converted once on the device, so the wire stays DER.
pub fn p1363_to_der(raw: &[u8]) -> Result<Vec<u8>, UvError> {
    let signature = Signature::from_slice(raw).map_err(|_| UvError::BadSignatureEncoding)?;
    Ok(signature.to_der().as_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// Recorded on a real M4 Secure Enclave in the D0 spike (`spike-d0.md` §3.5): the approval challenge of the
    /// spike's intent, signed by a key whose private half was deleted after the spike.
    const SE_SPKI: &str = "3059301306072a8648ce3d020106082a8648ce3d03010703420004916df4181ef8e33217f86cccb2f060ff83f246bdc9f320d0f15c8a3e1730178446380f5cc9a92212dc9ae652dfa4cfe2982516b16aa6fe3cbe5caaeb5672e9d4";
    const SE_CHALLENGE: &str = "8889e5aeb9d00a1f3f8bc21fec267296c9ecd3b3f27b6f7dabaa6ca0d7406b0a";
    const SE_SIG: &str = "304402204b7881d1b8de206c4254abb911e1591cc35d33e5e5048a105b1fe9687bcf6ba10220778f0200d68f9239d840ccc02d38a57cb07da79a922d4fa49104e8ea31fd3f59";

    #[test]
    fn a_real_secure_enclave_signature_verifies_and_any_change_fails() {
        let key = key_from_spki(&unhex(SE_SPKI)).unwrap();
        let challenge: [u8; 32] = unhex(SE_CHALLENGE).try_into().unwrap();
        let sig = unhex(SE_SIG);
        assert_eq!(verify(&key, &challenge, &sig), Ok(()));
        let mut other = challenge;
        other[31] ^= 1;
        assert_eq!(verify(&key, &other, &sig), Err(UvError::BadSignature));
        // The same signature with S negated: valid ECDSA, but high S, so refused until normalised.
        let s = Signature::from_der(&sig).unwrap();
        let (r, low) = s.split_scalars();
        let high = Signature::from_scalars(r.to_bytes(), (-*low).to_bytes()).unwrap();
        let high_der = high.to_der().as_bytes().to_vec();
        assert_eq!(verify(&key, &challenge, &high_der), Err(UvError::HighS));
        assert_eq!(verify(&key, &challenge, &normalize_der(&high_der).unwrap()), Ok(()));
        assert_eq!(verify(&key, &challenge, &sig[..sig.len() - 1]), Err(UvError::BadSignatureEncoding));
    }
}
