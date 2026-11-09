//! `search.sock`: how the CLI gets query vectors from `loom serve`, which alone holds the model. One verb over a
//! line protocol, `embed <text>`, answered `ok <hex of 384 little-endian f32>` or `err <state> <why>`. The socket is
//! 0600 in the data directory; a stale one (a crash, a re-exec) is unlinked on bind.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::search::embed::{Embedder, Semantic, to_blob};
use crate::search::sock::{MAX_LINE, encode_err};

const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

/// Binds the socket and answers on a thread; refuses when another live serve answers on it.
pub fn listen(sock: &Path, embedder: Arc<Embedder>) -> std::io::Result<()> {
    if sock.exists() {
        if UnixStream::connect(sock).is_ok() {
            return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "another loom serve answers on it"));
        }
        std::fs::remove_file(sock)?;
    }
    let listener = UnixListener::bind(sock)?;
    std::fs::set_permissions(sock, std::fs::Permissions::from_mode(0o600))?;
    std::thread::Builder::new().name("loom-search-sock".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let e = embedder.clone();
            let _ = std::thread::Builder::new().name("loom-search-conn".into()).spawn(move || answer(stream, &e));
        }
    })?;
    Ok(())
}

fn answer(stream: UnixStream, e: &Embedder) {
    let _ = stream.set_read_timeout(Some(CLIENT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CLIENT_TIMEOUT));
    let mut line = String::new();
    let Ok(read) = stream.try_clone() else { return };
    if BufReader::new(read.take(MAX_LINE as u64)).read_line(&mut line).is_err() {
        return;
    }
    let reply = match line.trim_end_matches('\n').strip_prefix("embed ") {
        None => encode_err(Semantic::Failed, "the one verb is `embed <text>`"),
        Some(text) => match e.status() {
            Semantic::On | Semantic::Loading => match e.query(text) {
                Ok(v) => format!("ok {}\n", to_blob(&v).iter().map(|b| format!("{b:02x}")).collect::<String>()),
                Err(err) => encode_err(e.status(), &err.message),
            },
            other => encode_err(other, other.line()),
        },
    };
    let mut w = stream;
    let _ = w.write_all(reply.as_bytes());
}
