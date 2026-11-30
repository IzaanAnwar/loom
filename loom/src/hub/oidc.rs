//! Sign-in to the team board with any OpenID Connect provider (CER-561): the authorization code flow with PKCE,
//! state and nonce. The hub trades the code at the provider's token endpoint and reads who signed in from its
//! userinfo endpoint, both server to server over TLS from the issuer's own discovery document (OpenID Connect Core
//! 3.1.3.7: TLS server validation stands in for the ID token's signature on that direct channel). Nobody gets in by
//! default: a person the hub admin added (`loom hub person add`) with that verified email, or an email in a domain
//! the hub allows.

use serde_json::Value;

use super::http;
use crate::error::{Error, Result};

#[derive(Clone, Debug, Default)]
pub struct OidcConfig {
    pub issuer: String,
    pub client_id: String,
    /// From the environment (`LOOM_HUB_OIDC_SECRET`); never in a file or a log.
    pub client_secret: Option<String>,
    /// Where the hub is reached, for the redirect back: `https://hub.acme.example`.
    pub public_url: String,
    /// Email domains whose verified addresses may sign in without being added first.
    pub allow_domains: Vec<String>,
    /// The provider sends no `email_verified` claim: its emails count as verified. Single-tenant issuers only.
    pub trust_email: bool,
}

/// An issuer that signs in any organisation's directory, so its emails are whatever that directory says.
pub fn multi_tenant(issuer: &str) -> bool {
    issuer.split('/').any(|seg| matches!(seg.to_ascii_lowercase().as_str(), "common" | "organizations" | "consumers"))
}

/// The provider's `email_verified`; where it sends none, whether the hub was told to trust its emails.
fn email_verified(userinfo: &Value, trust_email: bool) -> bool {
    userinfo.get("email_verified").and_then(Value::as_bool).unwrap_or(trust_email)
}

#[derive(Clone, Debug)]
pub struct Endpoints {
    pub authorization: String,
    pub token: String,
    pub userinfo: String,
}

/// Reads the provider's discovery document and checks it names the configured issuer.
pub fn discover(cfg: &OidcConfig) -> Result<Endpoints> {
    let url = format!("{}/.well-known/openid-configuration", cfg.issuer.trim_end_matches('/'));
    let r = http::call("GET", &url, None, None, &[])?;
    if !r.ok() {
        return Err(Error::internal(format!("the provider's discovery answered {}", r.status)));
    }
    let v = r.json()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    if s("issuer").map(|i| i.trim_end_matches('/').to_string()) != Some(cfg.issuer.trim_end_matches('/').to_string()) {
        return Err(Error::refused("the provider's discovery names another issuer"));
    }
    match (s("authorization_endpoint"), s("token_endpoint"), s("userinfo_endpoint")) {
        (Some(authorization), Some(token), Some(userinfo)) => Ok(Endpoints { authorization, token, userinfo }),
        _ => Err(Error::internal("the provider's discovery lacks the authorization, token or userinfo endpoint")),
    }
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn redirect_uri(cfg: &OidcConfig) -> String {
    format!("{}/hub/callback", cfg.public_url.trim_end_matches('/'))
}

/// The provider URL a browser is sent to, and the PKCE challenge of `verifier`.
pub fn authorize_url(cfg: &OidcConfig, ep: &Endpoints, state: &str, nonce: &str, verifier: &str) -> String {
    use sha2::Digest;
    let challenge = http::b64url(&sha2::Sha256::digest(verifier.as_bytes()));
    let sep = if ep.authorization.contains('?') { '&' } else { '?' };
    format!(
        "{}{sep}response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&nonce={}&code_challenge={}&code_challenge_method=S256",
        ep.authorization,
        pct(&cfg.client_id),
        pct(&redirect_uri(cfg)),
        pct("openid email profile"),
        pct(state),
        pct(nonce),
        challenge
    )
}

/// Who signed in, as the provider's userinfo says.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
}

/// Trades the code for an access token, then reads userinfo with it.
pub fn finish(cfg: &OidcConfig, ep: &Endpoints, code: &str, verifier: &str) -> Result<Identity> {
    let redirect = redirect_uri(cfg);
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", &redirect),
        ("client_id", &cfg.client_id),
        ("code_verifier", verifier),
    ];
    if let Some(s) = cfg.client_secret.as_deref() {
        form.push(("client_secret", s));
    }
    let t = http::call("POST", &ep.token, None, None, &form)?;
    if !t.ok() {
        return Err(Error::refused(format!("the provider refused the sign-in code ({})", t.status)));
    }
    let token = t.json()?.get("access_token").and_then(Value::as_str).map(str::to_string);
    let token = token.ok_or_else(|| Error::refused("the provider sent no access token"))?;
    let u = http::call("GET", &ep.userinfo, Some(&token), None, &[])?;
    if !u.ok() {
        return Err(Error::refused(format!("the provider's userinfo answered {}", u.status)));
    }
    let v = u.json()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    Ok(Identity {
        subject: s("sub").ok_or_else(|| Error::refused("the provider's userinfo has no subject"))?,
        email: s("email").map(|e| e.to_ascii_lowercase()),
        email_verified: email_verified(&v, cfg.trust_email),
        name: s("name"),
    })
}

/// A loom person id from an email: its local part, letters, digits, `-`, `_` and `.` only.
pub fn id_from_email(email: &str) -> Option<String> {
    let local = email.split('@').next()?;
    let id: String =
        local.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c.to_ascii_lowercase() } else { '-' }).collect();
    (!id.is_empty() && id.len() <= 64).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_authorize_url_carries_state_nonce_and_an_s256_challenge() {
        let cfg = OidcConfig {
            issuer: "https://id.acme.example".into(),
            client_id: "loom hub".into(),
            public_url: "https://hub.acme.example/".into(),
            ..Default::default()
        };
        let ep = Endpoints {
            authorization: "https://id.acme.example/auth".into(),
            token: String::new(),
            userinfo: String::new(),
        };
        let u = authorize_url(&cfg, &ep, "st", "no", "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert!(u.starts_with("https://id.acme.example/auth?response_type=code&client_id=loom%20hub"), "{u}");
        assert!(u.contains("redirect_uri=https%3A%2F%2Fhub.acme.example%2Fhub%2Fcallback"), "{u}");
        // RFC 7636 appendix B.
        assert!(u.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256"), "{u}");
        assert_eq!(id_from_email("Ana.Lee+x@acme.example").as_deref(), Some("ana.lee-x"));
    }

    #[test]
    fn trusting_emails_fills_only_a_missing_claim_and_never_for_a_multi_tenant_issuer() {
        let none = serde_json::json!({"sub": "s", "email": "a@acme.example"});
        let no = serde_json::json!({"sub": "s", "email": "a@acme.example", "email_verified": false});
        assert!(!email_verified(&none, false));
        assert!(email_verified(&none, true));
        assert!(!email_verified(&no, true), "a provider's explicit false stands");
        assert!(multi_tenant("https://login.example/common/v2.0"));
        assert!(multi_tenant("https://login.example/organizations/v2.0"));
        assert!(!multi_tenant("https://login.example/0b9a2c1e-5f6d-4c3b-9a8e-7d6c5b4a3f21/v2.0"));
    }
}
