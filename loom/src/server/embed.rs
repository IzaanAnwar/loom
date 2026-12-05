//! `search.sock`: how the CLI gets query vectors from `loom serve`, which alone holds the model. One verb over a
//! line protocol, `embed <text>`, answered `ok <hex of 384 little-endian f32>` or `err <state> <why>`. The socket is
//! 0600 in the data directory; a stale one (a crash, a re-exec) is unlinked on bind. On Windows (CER-652) it is a
//! private file naming a loopback port and a secret, which every connection sends first.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::search::embed::{Embedder, Semantic, to_blob};
use crate::search::sock::{MAX_LINE, encode_err};

const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

/// Binds the socket and answers on a thread; refuses when another live serve answers on it.
pub fn listen(sock: &Path, embedder: Arc<Embedder>) -> std::io::Result<()> {
    if sock.exists() {
        if crate::search::sock::connect(sock).is_ok() {
            return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "another loom serve answers on it"));
        }
        std::fs::remove_file(sock)?;
    }
    #[cfg(unix)]
    let (listener, secret) = {
        let l = std::os::unix::net::UnixListener::bind(sock)?;
        crate::sys::make_private(sock)?;
        (l, None::<String>)
    };
    #[cfg(not(unix))]
    let (listener, secret) = {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let secret = crate::server::random_hex(16).map_err(|e| std::io::Error::other(e.message))?;
        let mut f = crate::sys::open_private(std::fs::OpenOptions::new().write(true).create_new(true), sock)?;
        f.write_all(crate::search::sock::endpoint(l.local_addr()?.port(), &secret).as_bytes())?;
        (l, Some(secret))
    };
    std::thread::Builder::new().name("loom-search-sock".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let e = embedder.clone();
            let secret = secret.clone();
            let _ = std::thread::Builder::new()
                .name("loom-search-conn".into())
                .spawn(move || answer(stream, secret.as_deref(), &e));
        }
    })?;
    Ok(())
}

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(not(unix))]
type Stream = std::net::TcpStream;

fn answer(stream: Stream, secret: Option<&str>, e: &Embedder) {
    let _ = stream.set_read_timeout(Some(CLIENT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CLIENT_TIMEOUT));
    let mut line = String::new();
    let Ok(read) = stream.try_clone() else { return };
    let mut read = BufReader::new(read.take(MAX_LINE as u64 * 2));
    if let Some(secret) = secret {
        let mut first = String::new();
        // CER-661: compared in constant time, so the answer's timing says nothing of how much of it matched.
        if read.read_line(&mut first).is_err() || !super::auth::same(first.trim_end(), secret) {
            return;
        }
    }
    if read.read_line(&mut line).is_err() {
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
