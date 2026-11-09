//! One-time login codes. `loom ui` stores the hash of a fresh code (valid 60 s, bound to the port it
//! opens) and sends the browser to `/login?c=<code>`. The server accepts it once, on that port only, and
//! sets the cookie; the long-lived token never appears on a command line, in history or at a squatter.
//! Only the hash is in the database, so reading the database doesn't yield a usable code.

use std::time::Duration;

use sha2::{Digest, Sha256};

use super::auth::same;
use super::token::random_hex;
use crate::clock::Ts;
use crate::error::Result;
use crate::store::Tx;

pub const TTL: Duration = Duration::from_secs(60);

fn key(port: u16) -> String {
    format!("login_code.{port}")
}

fn digest(code: &str) -> String {
    Sha256::digest(code.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// HMAC-SHA256(token, "nonce:host:port") as hex: a server proves it holds the token, for the address it was
/// asked on, without sending it. `loom ui` checks this before it issues a code, so a squatter gets nothing.
pub fn proof(token: &str, nonce: &str, host: &str) -> String {
    hmac(token.as_bytes(), format!("{nonce}:{host}").as_bytes())
}

/// HMAC-SHA256 (RFC 2104) as hex.
fn hmac(key: &[u8], msg: &[u8]) -> String {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |x: u8| block.map(|b| b ^ x);
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(msg).finalize();
    let outer = Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
}

/// A fresh code for the server on `port`; it replaces any unused earlier one.
pub fn issue(tx: &mut dyn Tx, port: u16, now: Ts) -> Result<String> {
    let code = random_hex(16)?;
    tx.set_meta(&key(port), &format!("{} {}", digest(&code), now.plus(TTL).unix_ms()))?;
    Ok(code)
}

/// True exactly once for an unexpired code issued for `port`.
pub fn redeem(tx: &mut dyn Tx, port: u16, code: &str, now: Ts) -> Result<bool> {
    let Some(stored) = tx.meta(&key(port))? else { return Ok(false) };
    let Some((hash, until)) = stored.split_once(' ') else { return Ok(false) };
    if now.unix_ms() >= until.parse::<i64>().unwrap_or(0) {
        tx.set_meta(&key(port), "")?;
        return Ok(false);
    }
    if !same(&digest(code), hash) {
        return Ok(false);
    }
    tx.set_meta(&key(port), "")?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Db, Store};

    fn db(name: &str) -> (Db, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("loom-login-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (Db::open(&dir.join("loom.db")).unwrap(), dir)
    }

    #[test]
    fn proof_is_hmac_sha256_bound_to_token_and_port() {
        let rfc_4231_case_2 = hmac(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(rfc_4231_case_2, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        let long_key = hmac(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First");
        assert_eq!(long_key, "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54", "RFC 4231 case 6");
        let at = "127.0.0.1:7878";
        assert_eq!(proof("t", "n", at), hmac(b"t", b"n:127.0.0.1:7878"));
        assert_ne!(proof("t", "n", at), proof("t", "n", "127.0.0.1:7879"), "bound to the port");
        assert_ne!(proof("t", "n", at), proof("t", "n", "localhost:7878"), "bound to the host");
        assert_ne!(proof("t", "n", at), proof("u", "n", at), "bound to the token");
    }

    #[test]
    fn a_code_works_once_on_its_port_until_it_expires() {
        let (mut db, dir) = db("once");
        let t0: Ts = "2026-11-03T12:00:00Z".parse().unwrap();
        let code = db.write(|tx| issue(tx, 7878, t0)).unwrap();
        assert!(!db.read(|r| r.meta("login_code.7878")).unwrap().unwrap().contains(&code), "only the hash is stored");
        assert!(!db.write(|tx| redeem(tx, 7879, &code, t0)).unwrap(), "another port");
        assert!(!db.write(|tx| redeem(tx, 7878, "0".repeat(32).as_str(), t0)).unwrap(), "a wrong code");
        assert!(db.write(|tx| redeem(tx, 7878, &code, t0.plus(Duration::from_secs(59)))).unwrap());
        assert!(!db.write(|tx| redeem(tx, 7878, &code, t0)).unwrap(), "used once");

        let late = db.write(|tx| issue(tx, 7878, t0)).unwrap();
        assert!(!db.write(|tx| redeem(tx, 7878, &late, t0.plus(TTL))).unwrap(), "expired at 60 s");
        let _ = std::fs::remove_dir_all(dir);
    }
}
