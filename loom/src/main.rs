use std::io::Write;
use std::process::ExitCode;

use clap::Parser;

use loom::cli::{self, Cli, app::App};
use loom::error::ErrorBody;

fn main() -> ExitCode {
    if cli::core::cargo_shim::invoked_as_cargo() {
        return ExitCode::from(cli::core::cargo_shim::run().clamp(0, 255) as u8);
    }
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let args = std::env::args().skip(1).collect::<Vec<_>>();
            let hint = cli::usage_hint(&args, e.kind());
            let _ = e.print();
            if let Some(h) = hint {
                loom::errln!("\nhint: {h}");
            }
            if let Some(h) = cli::flag_hint(&args, &e).or_else(|| cli::subcommand_hint(&args, &e)) {
                loom::errln!("hint: {h}");
            }
            return ExitCode::from(if e.use_stderr() { 2 } else { 0 });
        }
    };
    let json = cli.json;
    let result = match cli.cmd {
        // Neither creates a database. A config command before the config is in place would make an empty
        // one at the default path; a hook with no database fails open.
        cli::Command::Config(c) => cli::core::config::run(c),
        // Signing in and picking repos touch the system's store and the config, never the database.
        cli::Command::Github(c) => cli::github::run(c),
        // Never opens the database the config names: it seeds and times scratch ones.
        cli::Command::Bench(c) => cli::bench::run(c, json),
        // The hub runs on its own database, never the laptop's.
        cli::Command::Hub(c) if !c.on_laptop() => loom::hub::run(c),
        // Opens its database read-only, never through `App::open` (which may create, migrate or write it).
        cli::Command::Replay(c) => cli::replay::run(c),
        // Reads loom's database read-only, never through `App::open` (which may create, migrate or write it).
        cli::Command::Skills(cli::skills::SkillsCmd::Audit(a)) => cli::skills::audit(a),
        cli::Command::Hook(_) if !App::db_exists() || legacy_hook() => Ok(cli::app::Out::silent()),
        cmd => App::open(json).and_then(|mut app| {
            let labels = cli::item_labels(&mut app)?;
            let out = cli::dispatch(&mut app, cmd).map(|out| out.labeled(&labels)).map_err(|mut e| {
                e.message = labels.text(&e.message).into_owned();
                e
            });
            let words = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
            cli::core::blocked::record_busy(&mut app, &words);
            out
        }),
    };
    cli::core::owner::record_proofs();
    let mut stdout = std::io::stdout().lock();
    match result {
        Ok(out) => {
            if out.raw {
                if !out.text.is_empty() {
                    let _ = writeln!(stdout, "{}", out.text.trim_end());
                }
            } else if json {
                if !out.json.is_null() {
                    let _ = writeln!(stdout, "{}", out.json);
                }
            } else if !out.text.is_empty() {
                let _ = writeln!(stdout, "{}", out.text.trim_end());
            }
            ExitCode::from(out.exit as u8)
        }
        Err(e) => {
            if json {
                let _ = writeln!(stdout, "{}", serde_json::json!(ErrorBody { error: e.clone() }));
            }
            loom::errln!("loom: {}", e.message);
            ExitCode::from(e.exit as u8)
        }
    }
}

fn legacy_hook() -> bool {
    loom::config::Config::load().is_ok_and(|c| loom::cli::core::plugin::legacy_stands_down(&c))
}
