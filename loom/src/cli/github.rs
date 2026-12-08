//! `loom github` (CER-783): Connect GitHub from the terminal, as the app's Settings > GitHub does. Runs without
//! opening the database: signing in needs none, and picking repos changes only the config.

use clap::Subcommand;
use serde_json::json;

use crate::cli::app::Out;
use crate::cli::core::config::{add_repos, is_human};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::gh::host;

#[derive(Debug, Subcommand)]
pub enum GithubCmd {
    /// Sign in to GitHub in the browser (device flow); the token goes to the system's store, never a file.
    Connect,
    /// How loom reaches GitHub (its API with your sign-in, or the gh CLI) and as whom.
    Status,
    /// Your repos and your organizations' repos; `--pick owner/name` adds each to [gh.repos].
    Repos {
        #[arg(long)]
        pick: Vec<String>,
    },
    /// Forget the GitHub sign-in; loom falls back to the gh CLI.
    Disconnect,
}

/// Whether this command may use the system's store, as `App::open` decides it but without opening the database for
/// writing (review round 2, S3 and S4): a database not made yet follows the test switch it would be born with, one on
/// any schema is read through `Db::peek_meta`, and one that can't be read safely denies.
fn keychain_allowed(db: &std::path::Path, birth: Option<&str>) -> bool {
    if !db.is_file() {
        return birth != Some("off");
    }
    crate::store::Db::peek_meta(db, crate::owner::META_KEY).is_ok_and(|marker| marker.as_deref() != Some("off"))
}

pub fn run(cmd: GithubCmd) -> Result<Out> {
    let cfg = Config::load()?;
    let birth = std::env::var(crate::owner::BIRTH_VAR).ok();
    host::configure(&cfg.gh, keychain_allowed(&cfg.store.db_path()?, birth.as_deref()));
    match cmd {
        GithubCmd::Connect => {
            if !is_human(&cfg) {
                return Err(Error::refused("signing loom in to GitHub is the owner's: run `loom github connect` yourself"));
            }
            let (ep, code) = host::connect_start(&cfg.gh)?;
            eprintln!(
                "Open {} and enter the code {} (it expires in {} minutes).",
                code.verification_uri,
                code.user_code,
                code.expires_in / 60
            );
            let token = crate::gh::api::device_wait(&ep, cfg.gh.client_id.trim(), &code, &std::thread::sleep)
                .map_err(Error::refused)?;
            let login = host::connect_finish(&ep, token)?;
            Out::new(
                &json!({"host": ep.host, "login": login}),
                format!("Signed in to {} as {login}. Pick repos with `loom github repos`.", ep.host),
            )
        }
        GithubCmd::Status => {
            let s = host::status(&cfg.gh);
            let how = match (s.via.as_str(), &s.login) {
                ("api", Some(l)) => format!("{} through its API, signed in as {l}", s.host),
                ("gh", Some(l)) => format!("{} through the gh CLI as {l}; `loom github connect` to sign loom in", s.host),
                _ => format!("{} is not reached: {}", s.host, s.error.clone().unwrap_or_default()),
            };
            Out::new(&s, how)
        }
        GithubCmd::Repos { pick } => {
            let listed = host::repos(&cfg.gh)?;
            if pick.is_empty() {
                let text = listed
                    .iter()
                    .map(|r| {
                        let mark = r.key.as_deref().map(|k| format!("  [gh.repos] {k}")).unwrap_or_default();
                        let private = if r.private { " (private)" } else { "" };
                        format!("{}{private}{mark}", r.full_name)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                return Out::new(&listed, text);
            }
            let entries = host::pick_entries(&cfg.gh, &listed, &pick)?;
            if !entries.is_empty() {
                let file = Config::user_file()
                    .ok_or_else(|| Error::usage("no HOME or XDG_CONFIG_HOME: loom can't place a config"))?;
                add_repos(&cfg, &file, &entries)?;
            }
            let added: Vec<_> = entries.iter().map(|(k, r)| json!({"key": k, "repo": r})).collect();
            let text = if entries.is_empty() {
                "Already in [gh.repos]; nothing added.".to_string()
            } else {
                entries.iter().map(|(k, r)| format!("gh.repos.{k} = \"{r}\"")).collect::<Vec<_>>().join("\n")
            };
            Out::new(&json!({"added": added}), text)
        }
        GithubCmd::Disconnect => {
            if !is_human(&cfg) {
                return Err(Error::refused("signing loom out of GitHub is the owner's: run `loom github disconnect` yourself"));
            }
            let removed = host::disconnect(&cfg.gh)?;
            Out::new(
                &json!({"removed": removed}),
                if removed { "Signed out; loom uses the gh CLI again." } else { "loom was not signed in to GitHub." },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review round 2, S3 and S4: the store stays closed to a test database not made yet, to one marked off on an
    /// older schema, and to a file that can't be read; a real one on an older schema awaiting migration may use it.
    #[test]
    fn github_status_decides_the_store_without_opening_the_database() {
        let dir = std::env::temp_dir().join(format!("loom-github-keychain-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.db");
        assert!(!keychain_allowed(&missing, Some("off")));
        assert!(keychain_allowed(&missing, None));
        assert!(!missing.exists(), "nothing is created");

        let old = |name: &str, marker: Option<&str>| {
            let path = dir.join(name);
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT); PRAGMA user_version = 3;").unwrap();
            if let Some(marker) = marker {
                conn.execute("INSERT INTO meta VALUES (?1, ?2)", [crate::owner::META_KEY, marker]).unwrap();
            }
            path
        };
        assert!(!keychain_allowed(&old("test.db", Some("off")), None));
        assert!(keychain_allowed(&old("real.db", None), None));
        let garbage = dir.join("garbage.db");
        std::fs::write(&garbage, b"not a database at all, just some bytes that are long enough").unwrap();
        assert!(!keychain_allowed(&garbage, None));
        let _ = std::fs::remove_dir_all(dir);
    }
}
