//! The GitHub organisations a login belongs to, private memberships included when `gh` is signed in to that login.

use std::time::Duration;

use super::cmd::{self, Failure, Output};

/// How long one lookup may take.
pub const DEADLINE: Duration = Duration::from_secs(15);

/// One `gh` call with extra environment, as `cmd::run_on_env` makes it.
pub type Run<'a> = &'a dyn Fn(&[&str], &[(&str, &str)]) -> Result<Output, Failure>;

/// Whether this process may ask GitHub as the owner: never for a test database, whose suite must not reach the real
/// GitHub with his sign-in.
pub fn may_ask() -> bool {
    super::host::keychain_allowed()
}

/// A GitHub login's shape: letters, digits and single inner hyphens, so it never reads as a flag or a path.
pub fn is_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 39
        && !login.starts_with('-')
        && !login.ends_with('-')
        && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// `login`'s organisations on `host`: with that login's own token from `gh` (`user/orgs`, private memberships too),
/// else its public ones (`users/<login>/orgs`).
pub fn of_login(host: &str, login: &str) -> Result<Vec<String>, String> {
    let run = |args: &[&str], env: &[(&str, &str)]| cmd::run_on_env(host, env, args, None, DEADLINE);
    of_login_with(&run, host, login)
}

pub fn of_login_with(run: Run, host: &str, login: &str) -> Result<Vec<String>, String> {
    if !is_login(login) {
        return Err(format!("{login:?} is not a GitHub login"));
    }
    let host = if host.is_empty() { "github.com" } else { host };
    let token = run(&["auth", "token", "--hostname", host, "--user", login], &[])
        .ok()
        .filter(|o| o.success)
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|t| !t.is_empty());
    let public = format!("users/{login}/orgs");
    let (path, env): (&str, Vec<(&str, &str)>) = match &token {
        Some(t) => ("user/orgs", vec![("GH_TOKEN", t.as_str())]),
        None => (&public, Vec::new()),
    };
    let what = format!("gh api {path}");
    let out = run(&["api", "--paginate", path, "--jq", ".[].login"], &env).map_err(|f| f.text(&what))?;
    if !out.success {
        return Err(format!("{what}: {}", out.stderr.trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.lines().map(str::trim).filter(|l| is_login(l)).map(str::to_string).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(stdout: &str) -> Result<Output, Failure> {
        Ok(Output { stdout: stdout.as_bytes().to_vec(), stderr: String::new(), success: true })
    }

    /// With gh signed in to the login, its own token reads its private memberships; without, its public ones.
    #[test]
    fn a_login_s_own_token_reads_its_private_orgs() {
        let signed_in = |args: &[&str], env: &[(&str, &str)]| match args {
            ["auth", "token", .., "sam"] => ok("tok-sam\n"),
            ["api", _, "user/orgs", ..] if env == [("GH_TOKEN", "tok-sam")] => ok("acme\nwidgets\n"),
            _ => ok(""),
        };
        assert_eq!(of_login_with(&signed_in, "", "sam").unwrap(), ["acme", "widgets"]);
        let public = |args: &[&str], env: &[(&str, &str)]| match args {
            ["auth", ..] => Err(Failure::Exit("no account".into())),
            ["api", _, "users/sam/orgs", ..] if env.is_empty() => ok("open-org\n"),
            _ => ok("wrong\n"),
        };
        assert_eq!(of_login_with(&public, "", "sam").unwrap(), ["open-org"]);
        assert!(of_login_with(&public, "", "--help").is_err(), "a flag is never a login");
    }
}
