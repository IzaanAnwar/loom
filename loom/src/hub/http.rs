//! Authenticated HTTP calls to the team hub and the configured identity provider.

use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value;

use crate::error::{Error, Result};

/// One response: its status and body.
#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub body: String,
    /// Seconds from a `Retry-After: <seconds>` header, when the server sent one.
    pub retry_after: Option<u64>,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Result<Value> {
        serde_json::from_str(&self.body).map_err(|e| Error::internal(format!("the reply is not JSON: {e}")))
    }
}

const MAX_RESPONSE: u64 = 32 * 1024 * 1024;
static CLIENT: OnceLock<std::result::Result<reqwest::blocking::Client, reqwest::Error>> = OnceLock::new();

/// A transport failure is an error. Any HTTP status is a reply.
pub fn call(method: &str, url: &str, bearer: Option<&str>, json: Option<&Value>, form: &[(&str, &str)]) -> Result<Reply> {
    check_url(url)?;
    let client = CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
    }).as_ref().map_err(|_| Error::internal("could not initialize HTTPS"))?;
    let method = method.parse::<reqwest::Method>().map_err(|_| Error::usage("invalid HTTP method"))?;
    let mut request = client.request(method, url).header(reqwest::header::ACCEPT, "application/json");
    if let Some(token) = bearer {
        request = request.bearer_auth(token);
    }
    let seconds = 30 + json.map_or(0, |value| (value.to_string().len() as u64 / (64 * 1024)).min(570));
    request = request.timeout(Duration::from_secs(seconds));
    if let Some(body) = json {
        request = request.json(body);
    } else if !form.is_empty() {
        request = request.form(form);
    }
    let response = request.send().map_err(|e| {
        Error::internal(format!("the hub or provider is out of reach: {}", e.without_url()))
    })?;
    let status = response.status().as_u16();
    let retry_after = response.headers().get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok()).and_then(|value| value.parse().ok());
    let mut body = String::new();
    response.take(MAX_RESPONSE + 1).read_to_string(&mut body)?;
    if body.len() as u64 > MAX_RESPONSE {
        return Err(Error::internal("the hub or provider response is too large"));
    }
    Ok(Reply { status, body, retry_after })
}

/// F-72: https anywhere; plain http only when the URL's real host is a loopback address. The authority is parsed,
/// so `http://127.0.0.1@elsewhere/` (userinfo) or `http://127.0.0.1.elsewhere/` is not loopback. A URL with
/// userinfo is refused outright: loom never puts credentials in a URL.
pub fn check_url(url: &str) -> Result<()> {
    let refuse = || Error::refused(format!("{url}: loom calls a hub or provider over https only (plain http on loopback)"));
    let (scheme, rest) = url.split_once("://").ok_or_else(refuse)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.chars().any(|c| c.is_whitespace() || c == '\\') {
        return Err(refuse());
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.rsplit_once(':').map_or(authority, |(h, port)| {
            if port.chars().all(|c| c.is_ascii_digit()) { h } else { authority }
        }),
    };
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
    match scheme.to_ascii_lowercase().as_str() {
        "https" => Ok(()),
        "http" if loopback => Ok(()),
        _ => Err(refuse()),
    }
}

/// base64url without padding (PKCE's code challenge, random state).
pub fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let take = chunk.len() + 1;
        for i in 0..take {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// SHA-256 as lowercase hex: how the hub keeps a token.
pub fn sha256_hex(s: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b64url_matches_the_rfc_vectors() {
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(b"foobar"), "Zm9vYmFy");
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn plain_http_only_on_loopback() {
        assert!(call("GET", "http://acme.example/x", None, None, &[]).is_err());
        // F-72: a userinfo part makes the real host the one after `@`; 127.0.0.2:9 refuses, so nothing leaves.
        for url in ["http://127.0.0.1@127.0.0.2:9/x", "http://localhost.acme.example/x", "http://127.0.0.1.acme.example/x"] {
            let e = call("GET", url, Some("lhub_x"), None, &[]).unwrap_err();
            assert!(e.message.contains("https only"), "{url}: {}", e.message);
        }
        for ok in ["https://hub.acme.example/x", "http://127.0.0.1:7979/hub", "http://[::1]:80/", "http://localhost/x"] {
            assert!(check_url(ok).is_ok(), "{ok}");
        }
        assert!(check_url("https://user:pw@hub.acme.example/").is_err(), "no credentials in a URL");
    }
}
