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

pub fn run(cmd: GithubCmd) -> Result<Out> {
    let cfg = Config::load()?;
    // As `App::open` decides it, without opening the database for writing: a test database keeps no sign-in.
    let db = cfg.store.db_path()?;
    let keychain = !db.is_file() || crate::cli::app::proves_owner(&mut crate::store::Db::open_reader(&db)?)?;
    host::configure(&cfg.gh, keychain);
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
