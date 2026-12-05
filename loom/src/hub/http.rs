//! HTTPS calls from loom (the link to its hub, the hub to an OpenID provider) through the system `curl`, as the
//! GitHub sync goes through `gh`: TLS and proxies are the system's, and loom adds no TLS stack. The request, its
//! token included, goes to curl on stdin as a config file, never on the command line (`ps` shows argv).

use std::io::Write;
use std::process::{Command, Stdio};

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

/// A value inside a curl config file's double quotes.
fn quoted(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    out.push('"');
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Sends one request. `bearer` goes in an Authorization header; `form` sends `application/x-www-form-urlencoded`
/// pairs, else `json` a JSON body. A transport failure (no route, TLS) is an error; any HTTP status is a reply.
pub fn call(method: &str, url: &str, bearer: Option<&str>, json: Option<&Value>, form: &[(&str, &str)]) -> Result<Reply> {
    check_url(url)?;
    // CER-632: a body goes through a private file, never a config line: curl refuses config lines of a few MB, and
    // a sealed file is up to ~14 MB. A big body gets time to cross a slow link.
    let body_file = json.map(|b| BodyFile::write(&b.to_string())).transpose()?;
    let max_time = 30 + body_file.as_ref().map_or(0, |f| f.len / (64 * 1024)).min(570);
    let mut cfg = vec![
        format!("url = {}", quoted(url)),
        format!("request = {}", quoted(method)),
        "silent".to_string(),
        "show-error".to_string(),
        format!("max-time = {max_time}"),
        "proto = \"=https,http\"".to_string(),
        format!("write-out = {}", quoted("\n%{http_code} %header{retry-after}")),
    ];
    if let Some(t) = bearer {
        cfg.push(format!("header = {}", quoted(&format!("Authorization: Bearer {t}"))));
    }
    if let Some(f) = &body_file {
        cfg.push(format!("header = {}", quoted("Content-Type: application/json")));
        cfg.push(format!("data-binary = {}", quoted(&format!("@{}", f.path.display()))));
    }
    for (k, v) in form {
        cfg.push(format!("data-urlencode = {}", quoted(&format!("{k}={v}"))));
    }
    cfg.push(format!("header = {}", quoted("Accept: application/json")));
    let mut child = Command::new("curl")
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::internal(format!("cannot run curl: {e}")))?;
    child
        .stdin
        .take()
        .ok_or_else(|| Error::internal("curl has no stdin"))?
        .write_all(cfg.join("\n").as_bytes())?;
    let out = child.wait_with_output()?;
    drop(body_file);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (body, tail) = text.rsplit_once('\n').unwrap_or(("", text.as_str()));
    let mut tail = tail.split_whitespace();
    let status: u16 = tail.next().and_then(|c| c.parse().ok()).unwrap_or(0);
    let retry_after = tail.next().and_then(|s| s.parse::<u64>().ok());
    if status == 0 {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(Error::internal(format!("{url} is out of reach: {why}")));
    }
    Ok(Reply { status, body: body.to_string(), retry_after })
}

/// A request body in a file only this user reads (0600, in a 0700 folder of its own), removed when dropped.
struct BodyFile {
    dir: std::path::PathBuf,
    path: std::path::PathBuf,
    len: usize,
}

impl BodyFile {
    fn write(body: &str) -> Result<BodyFile> {
        let dir = std::env::temp_dir().join(format!("loom-body-{}-{}", std::process::id(), crate::server::random_hex(8)?));
        crate::sys::private_dir(&mut std::fs::DirBuilder::new()).create(&dir)?;
        let path = dir.join("body.json");
        // Built first, so its Drop removes the folder whatever fails next.
        let f = BodyFile { dir, path, len: body.len() };
        crate::sys::make_private_dir(&f.dir)?;
        crate::sys::open_private(std::fs::OpenOptions::new().write(true).create_new(true), &f.path)?
            .write_all(body.as_bytes())?;
        Ok(f)
    }
}

impl Drop for BodyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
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
    fn config_values_are_quoted() {
        assert_eq!(quoted("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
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
