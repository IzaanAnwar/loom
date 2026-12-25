//! The reader's side of `search.sock`: a query's vector from the keeper (the app or `loom serve`), whose model is
//! already loaded; with no keeper, search is words only and says so.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::Duration;

use super::embed::{DIMS, Semantic, from_blob};

pub const NAME: &str = "search.sock";
pub const MAX_LINE: usize = 16 * 1024;
/// The first query after a start loads the model (about a second cold).
const READ_TIMEOUT: Duration = Duration::from_secs(3);

/// `<data dir>/search.sock`, next to loom.db.
pub fn path(db: &Path) -> std::path::PathBuf {
    db.parent().map(|d| d.join(NAME)).unwrap_or_else(|| std::path::PathBuf::from(NAME))
}

/// The meaning leg for a search on `db`: this process's model when it is the keeper, else the keeper's over the
/// socket. A process that is not the keeper never loads a model of its own.
pub fn embed_for(db: &Path) -> super::engine::Embed {
    let sock = path(db);
    let db = db.to_path_buf();
    super::engine::Embed(std::sync::Arc::new(move |q: &str| {
        if super::fresh::keeps(&db) {
            return (super::fresh::local_embed(super::fresh::embedder(&db)).0)(q);
        }
        query_vector(&sock, q)
    }))
}

/// What the meaning leg can do for a search on `db`: no model installed says so (opening the app would not help),
/// else this process's model when it keeps the index, else on when a keeper answers the socket, else off.
pub fn status_for(db: &Path) -> Semantic {
    if let Err(missing) = super::embed::installed(&super::embed::models_dir(db)) {
        return missing;
    }
    if super::fresh::keeps(db) {
        return super::fresh::embedder(db).status();
    }
    if connect(&path(db)).is_ok() { Semantic::On } else { Semantic::NoServe }
}

pub fn encode_err(state: Semantic, why: &str) -> String {
    let state = serde_json::to_value(state).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    format!("err {state} {}\n", why.replace('\n', " "))
}

fn parse_state(s: &str) -> Semantic {
    serde_json::from_value(serde_json::Value::String(s.to_string())).unwrap_or(Semantic::Failed)
}

/// Parses one reply line.
pub fn decode(line: &str) -> Result<Vec<f32>, Semantic> {
    let line = line.trim_end();
    if let Some(hex) = line.strip_prefix("ok ") {
        let bytes: Option<Vec<u8>> =
            (0..hex.len()).step_by(2).map(|i| hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
        return bytes.as_deref().and_then(from_blob).filter(|v| v.len() == DIMS).ok_or(Semantic::Failed);
    }
    let state = line.strip_prefix("err ").and_then(|r| r.split_whitespace().next()).map(parse_state);
    Err(state.unwrap_or(Semantic::Failed))
}

/// The serve's end: the Unix socket itself, or on Windows the loopback port and secret its file names.
#[cfg(unix)]
pub fn connect(sock: &Path) -> std::io::Result<std::os::unix::net::UnixStream> {
    std::os::unix::net::UnixStream::connect(sock)
}

/// Windows has no Unix sockets in Rust's standard library: `search.sock` is a private file naming a loopback port
/// and a secret the serve wrote, and the secret is the first line on the connection.
#[cfg(not(unix))]
pub fn connect(sock: &Path) -> std::io::Result<std::net::TcpStream> {
    let text = std::fs::read_to_string(sock)?;
    let (port, secret) = parse_endpoint(&text).ok_or_else(|| std::io::Error::other("not a loom search endpoint"))?;
    let mut s = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        std::time::Duration::from_secs(1),
    )?;
    s.write_all(format!("{secret}\n").as_bytes())?;
    Ok(s)
}

/// `tcp <port> <secret>`: what the serve writes into `search.sock` on Windows.
pub fn endpoint(port: u16, secret: &str) -> String {
    format!("tcp {port} {secret}\n")
}

pub fn parse_endpoint(text: &str) -> Option<(u16, String)> {
    let mut w = text.split_whitespace();
    (w.next()? == "tcp").then_some(())?;
    let port = w.next()?.parse().ok()?;
    let secret = w.next()?.to_string();
    (secret.len() >= 32).then_some((port, secret))
}

/// The query's vector from the keeper listening on `sock`.
pub fn query_vector(sock: &Path, q: &str) -> Result<Vec<f32>, Semantic> {
    let mut s = connect(sock).map_err(|_| Semantic::NoServe)?;
    let _ = s.set_read_timeout(Some(READ_TIMEOUT));
    let _ = s.set_write_timeout(Some(READ_TIMEOUT));
    let text: String = q.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).take(MAX_LINE / 4).collect();
    s.write_all(format!("embed {text}\n").as_bytes()).map_err(|_| Semantic::NoServe)?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(|_| Semantic::Loading)?;
    decode(&line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_endpoint_round_trips_and_needs_a_real_secret() {
        let secret = "ab".repeat(16);
        assert_eq!(parse_endpoint(&endpoint(51234, &secret)), Some((51234, secret)));
        assert_eq!(parse_endpoint("tcp 1 short"), None);
        assert_eq!(parse_endpoint("unix /x"), None);
    }
    use crate::search::embed::to_blob;

    #[test]
    fn replies_carry_a_vector_or_the_reason() {
        let v: Vec<f32> = (0..DIMS).map(|i| i as f32 / 1000.0).collect();
        let hex: String = to_blob(&v).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(decode(&format!("ok {hex}\n")).unwrap(), v);
        assert_eq!(decode(&encode_err(Semantic::NoModel, "run setup")), Err(Semantic::NoModel));
        assert_eq!(decode("ok 00ff"), Err(Semantic::Failed));
        assert_eq!(decode("garbage"), Err(Semantic::Failed));
    }

    #[test]
    fn without_a_serve_the_cli_is_told_so() {
        let p = std::env::temp_dir().join(format!("loom-nosock-{}.sock", std::process::id()));
        assert_eq!(query_vector(&p, "tld scope"), Err(Semantic::NoServe));
    }
}
