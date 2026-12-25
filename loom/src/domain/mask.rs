//! The one secret masker for anything loom stores from a command line: `tool.bash` subjects, lock
//! commands and `data.command`. Hooks call `mask_command` too, so every surface masks the same way.

pub const MASK: &str = "***";
const SECRET_WORDS: [&str; 7] = ["token", "password", "passwd", "secret", "key", "auth", "credential"];
const TOKEN_PREFIXES: [&str; 15] = [
    crate::domain::ops::guest::TOKEN_PREFIX,
    // OpenAI's and Anthropic's API keys.
    "sk-proj-",
    "sk-ant-",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "xoxb-",
    "xoxp-",
    "glpat-",
];

/// `NAME=***` for every environment assignment; the value of a secret-named flag, property or header;
/// a password glued to `-p` after a mysql-family program in the same command (so also under timeout,
/// docker exec, kubectl exec, xargs and the like); known token prefixes; URL credentials; and the word after
/// `Bearer`. Words follow shell quoting, so a quoted value with spaces is masked whole.
pub fn mask_command(cmd: &str) -> String {
    mask(cmd, false)
}

#[derive(PartialEq)]
enum Pending {
    None,
    /// The next word (after an auth scheme such as Basic) is a secret.
    Word,
    /// The rest of this quoted header is a secret.
    Rest,
    /// The rest was masked; drop what follows.
    Masked,
}

fn mask(cmd: &str, nested: bool) -> String {
    let mut out = String::with_capacity(cmd.len());
    let mut pending = Pending::None;
    let mut after_mysql = false;
    for piece in split_words(cmd) {
        let w = match piece {
            Piece::Space(_) if pending == Pending::Masked => continue,
            Piece::Space(s) => {
                out.push_str(s);
                continue;
            }
            Piece::Word(w) => w,
        };
        match pending {
            Pending::Masked => continue,
            Pending::Word | Pending::Rest if is_auth_scheme(w) => out.push_str(w),
            Pending::Word => {
                out.push_str(MASK);
                pending = Pending::None;
            }
            Pending::Rest => {
                out.push_str(MASK);
                pending = Pending::Masked;
            }
            Pending::None => {
                let glued_scheme = w.split_once(':').is_some_and(|(n, v)| is_auth_scheme(v) && is_secret_header(n));
                if glued_scheme || is_secret_header(w.strip_suffix(':').unwrap_or("")) {
                    out.push_str(w);
                    pending = if nested { Pending::Rest } else { Pending::Word };
                    continue;
                }
                let (masked, next) = if after_mysql && w.starts_with("-p") && w.len() > 2 {
                    (format!("-p{MASK}{}", trailing_punct(w)), false)
                } else {
                    mask_word(w)
                };
                if next {
                    pending = Pending::Word;
                }
                out.push_str(&masked);
                after_mysql |= MYSQL_FAMILY.contains(&w.rsplit('/').next().unwrap_or(w));
            }
        }
        if matches!(w, "|" | "||" | "&&" | "&") || w.ends_with(';') {
            after_mysql = false;
        }
    }
    out
}

const MYSQL_FAMILY: [&str; 9] = [
    "mysql",
    "mysqldump",
    "mysqladmin",
    "mysqlimport",
    "mysqlshow",
    "mysqlcheck",
    "mariadb",
    "mariadb-dump",
    "mariadb-admin",
];

fn is_auth_scheme(w: &str) -> bool {
    ["bearer", "basic", "token", "digest"].iter().any(|s| w.eq_ignore_ascii_case(s))
}

/// `X-Api-Key`, `Authorization`, `Cookie`: a header name whose value is a secret.
fn is_secret_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && (is_secret_name(name) || lower.contains("cookie") || lower.contains("session"))
}

fn trailing_punct(w: &str) -> &str {
    &w[w.trim_end_matches([';', '&', '|', ')']).len()..]
}

enum Piece<'a> {
    Space(&'a str),
    Word(&'a str),
}

/// Splits on whitespace outside quotes; a backslash escapes the next character except inside single quotes.
fn split_words(cmd: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let (mut start, mut quote, mut escaped, mut in_word) = (0, None, false, false);
    for (i, c) in cmd.char_indices() {
        let space = c.is_whitespace() && quote.is_none() && !escaped;
        if space == in_word {
            if i > start {
                pieces.push(if in_word { Piece::Word(&cmd[start..i]) } else { Piece::Space(&cmd[start..i]) });
            }
            start = i;
            in_word = !space;
        }
        if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '\'' | '"') {
            quote = Some(c);
        }
    }
    if cmd.len() > start {
        pieces.push(if in_word { Piece::Word(&cmd[start..]) } else { Piece::Space(&cmd[start..]) });
    }
    pieces
}

/// The masked word, and whether the next word is a secret value.
fn mask_word(word: &str) -> (String, bool) {
    if let Some(q) = word.chars().next().filter(|c| matches!(c, '\'' | '"'))
        && word.len() >= 2
        && word.ends_with(q)
    {
        return (format!("{q}{}{q}", mask(&word[1..word.len() - 1], true)), false);
    }
    if word.eq_ignore_ascii_case("bearer") || is_secret_flag(word) {
        return (word.to_string(), true);
    }
    if let Some((key, value)) = word.split_once('=')
        && !value.is_empty()
        && (is_env_name(key) || is_secret_name(key))
    {
        return (format!("{key}={MASK}{}", trailing_punct(value)), false);
    }
    if let Some((name, value)) = word.split_once(':')
        && !value.is_empty()
        && !value.starts_with("//")
        && is_secret_header(name)
    {
        return (format!("{name}:{MASK}{}", trailing_punct(value)), false);
    }
    (mask_tokens(&mask_url_credentials(word)), false)
}

fn is_env_name(key: &str) -> bool {
    let mut chars = key.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_secret_name(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    SECRET_WORDS.iter().any(|w| k.contains(w))
}

fn is_secret_flag(word: &str) -> bool {
    word.starts_with('-') && !word.contains('=') && is_secret_name(word)
}

fn mask_url_credentials(word: &str) -> String {
    match (word.find("://"), word.find('@')) {
        (Some(scheme), Some(at)) if at > scheme + 3 && word[scheme + 3..at].contains(':') => {
            format!("{}{MASK}{}", &word[..scheme + 3], &word[at..])
        }
        _ => word.to_string(),
    }
}

/// Prefixes that are words in prose too (`sk-learn`, `hf_hub`): a token only with a long run of letters and digits
/// after them, at the start of a word. OpenAI's older and service keys, npm's, Hugging Face's and Google's API keys.
const LONG_TOKEN_PREFIXES: [&str; 4] = ["sk-", "npm_", "hf_", "AIza"];
const LONG_TOKEN_RUN: usize = 20;
/// An AWS secret access key's length, alone as a word.
const AWS_SECRET_LEN: usize = 40;

/// Where `prefix` starts a token in `w`: the byte range of the run after it.
fn long_tokens<'a>(w: &'a str, prefix: &'a str) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
    w.match_indices(prefix).filter_map(move |(at, _)| {
        let free = at == 0 || !w.as_bytes()[at - 1].is_ascii_alphanumeric();
        let start = at + prefix.len();
        let run = &w[start..start + token_run(&w[start..])];
        let mixed = run.chars().any(|c| c.is_ascii_digit()) && run.chars().any(|c| c.is_ascii_alphabetic());
        (free && run.len() >= LONG_TOKEN_RUN && mixed).then(|| start..start + run.len())
    })
}

/// A bare AWS secret access key in `w`: 40 characters of base64 with capitals, small letters and digits, standing
/// alone (a git hash is all lower case).
fn aws_secrets(w: &str) -> Vec<std::ops::Range<usize>> {
    let key = |c: char| c.is_ascii_alphanumeric() || c == '/' || c == '+';
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in w.char_indices().chain([(w.len(), ' ')]) {
        match (key(c) && i < w.len(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                let run = &w[s..i];
                if run.len() == AWS_SECRET_LEN
                    && run.chars().any(|c| c.is_ascii_uppercase())
                    && run.chars().any(|c| c.is_ascii_lowercase())
                    && run.chars().any(|c| c.is_ascii_digit())
                {
                    out.push(s..i);
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

fn mask_tokens(word: &str) -> String {
    let mut out = word.to_string();
    for prefix in TOKEN_PREFIXES {
        while let Some(at) = out.find(prefix).filter(|&at| !out[at + prefix.len()..].starts_with(MASK)) {
            let start = at + prefix.len();
            let len = out[start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                .unwrap_or(out.len() - start);
            if len == 0 {
                break;
            }
            out.replace_range(start..start + len, MASK);
        }
    }
    if let Some(at) = out.find("AKIA") {
        let id = &out[at + 4..];
        if id.as_bytes().get(..16).is_some_and(|bytes| bytes.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())) {
            out.replace_range(at + 4..at + 20, MASK);
        }
    }
    for prefix in LONG_TOKEN_PREFIXES {
        loop {
            let Some(r) = long_tokens(&out, prefix).next() else { break };
            out.replace_range(r, MASK);
        }
    }
    for r in aws_secrets(&out).into_iter().rev() {
        out.replace_range(r, MASK);
    }
    out
}

/// Words that name a secret in prose. Narrower than `SECRET_WORDS`: "author" and "primary key" are not secrets.
const PROSE_SECRET_WORDS: [&str; 9] =
    ["password", "passwd", "passphrase", "secret", "token", "apikey", "api_key", "api-key", "credential"];

/// What makes `text` look like it carries a credential, if anything: a known token format, a private key, URL
/// credentials, a JWT, or a secret-named key followed by a value that looks generated (`password: Hunter22`).
/// Prose about secrets ("the token is in the Keychain") passes, and so do a workflow expression (`secrets.NPM_TOKEN`)
/// and, beside a login word or arrow, a version ref (`checkout@v3 -> checkout@v4`).
pub fn credential_in(text: &str) -> Option<&'static str> {
    credential_found(text).map(|f| f.what)
}

/// What `credential_found` matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub what: &'static str,
    /// How long the matched value is; nothing of the value itself.
    pub chars: usize,
    /// The shape alone proves a secret (a known token format, a private key, a password in a URL, a JWT, a bearer
    /// token); otherwise it is read from the words around a value, which a person may overrule.
    pub certain: bool,
}

impl Found {
    fn certain(what: &'static str, word: &str) -> Found {
        Found { what, chars: word.chars().count(), certain: true }
    }

    fn guess(what: &'static str, word: &str) -> Found {
        Found { what, chars: word.chars().count(), certain: false }
    }
}

/// What a word's shape alone proves it is: a known token format, an AWS key id, a password in a URL or a JWT, found
/// anywhere in the word (an assignment's value, a URL's query, a quoted string).
fn certain_shape(w: &str) -> Option<&'static str> {
    if TOKEN_PREFIXES.iter().any(|p| w.find(p).is_some_and(|at| token_run(&w[at + p.len()..]) >= 10))
        || LONG_TOKEN_PREFIXES.iter().any(|p| long_tokens(w, p).next().is_some())
        || !aws_secrets(w).is_empty()
        || w.find("AKIA").is_some_and(|at| {
            let id = &w[at + 4..];
            id.as_bytes().get(..16).is_some_and(|bytes| bytes.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
        })
    {
        return Some("an access token");
    }
    if mask_url_credentials(w) != w {
        return Some("a password in a URL");
    }
    jwt_in(w).then_some("a JWT")
}

/// A JWT anywhere in a word, where `eyJ` starts the word or follows a character that is no letter or digit, or an
/// escape of one (`%3D`, `\u0022`): three base64url parts, the first two starting `eyJ`, 40 characters or more.
fn jwt_in(w: &str) -> bool {
    let b = w.as_bytes();
    let hex = |s: &[u8]| s.iter().all(u8::is_ascii_hexdigit);
    w.match_indices("eyJ").any(|(at, _)| {
        let free = at == 0
            || !b[at - 1].is_ascii_alphanumeric()
            || (at >= 3 && b[at - 3] == b'%' && hex(&b[at - 2..at]))
            || (at >= 6 && &b[at - 6..at - 4] == b"\\u" && hex(&b[at - 4..at]));
        let run: &str = w[at..].split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))).next().unwrap_or("");
        let parts: Vec<&str> = run.split('.').collect();
        // A JWT's header and payload are both JSON objects, so both start `eyJ`.
        free && parts.len() == 3 && parts[1].starts_with("eyJ") && run.len() >= 40
    })
}

/// `credential_in`, with what matched.
pub fn credential_found(text: &str) -> Option<Found> {
    if text.contains("PRIVATE KEY-----") {
        return Some(Found::certain("a private key", "-----BEGIN PRIVATE KEY-----"));
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    for (i, raw) in words.iter().enumerate() {
        let w = raw.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | ',' | ';' | '(' | ')'));
        if let Some(what) = certain_shape(w) {
            return Some(Found::certain(what, w));
        }
        if raw.eq_ignore_ascii_case("bearer")
            && let Some(v) = words.get(i + 1).filter(|v| generated(v))
        {
            return Some(Found::certain("a bearer token", v));
        }
    }
    // Only once no word is a secret by its shape: a guess must never hide a certain match after it.
    for (i, raw) in words.iter().enumerate() {
        let w = raw.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | ',' | ';' | '(' | ')'));
        let lower = w.to_ascii_lowercase();
        let value = if let Some((key, value)) = w.split_once(['=', ':']) {
            prose_secret(key)
                .then_some(value)
                .filter(|v| !v.is_empty())
                .or_else(|| (prose_secret(key) && value.is_empty()).then(|| words.get(i + 1).copied()).flatten())
        } else if prose_secret(&lower) {
            match words.get(i + 1) {
                Some(&"is" | &"was" | &"=") => words.get(i + 2).copied(),
                _ => None,
            }
        } else {
            None
        };
        let key = w.split_once(['=', ':']).map(|(k, _)| k).unwrap_or(w);
        let short = SHORT_SECRET_KEYS.contains(&key.to_ascii_lowercase().as_str());
        // `PASS: <path>` is a test verdict; a short key needs a password-looking value and not upper case.
        // In a secret's own field a reference also names its secret the way references do: in capitals, or in
        // lower-case words with no digits (`secrets.NPM_TOKEN`, `steps.auth.outputs.token`).
        let named = |v: &str| {
            expression(v)
                && v.rsplit('.').next().is_some_and(|n| {
                    n.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                        || n.chars().all(|c| c.is_ascii_lowercase() || matches!(c, '_' | '-'))
                })
        };
        let looks = |v: &str| {
            !named(v) && if short { key != key.to_ascii_uppercase() && pair_secret(v) } else { generated(v) }
        };
        if let Some(v) = value.filter(|v| looks(v)) {
            return Some(Found::guess("a secret-named value", v));
        }
    }
    text.lines().find_map(credential_pair).or_else(|| stacked_login(text))
}

/// A value written as a reference no secret can be mistaken for: a workflow expression, `secrets.NAME`,
/// `vars.NAME`, `env.NAME`, `inputs.NAME` or `steps.ID.outputs.NAME` (names of letters, digits, `_` and `-`), whole.
/// A bare name or version in a secret's field stays under the usual checks.
fn expression(v: &str) -> bool {
    let v = v.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | ',' | ';' | '(' | ')'));
    let Some((scope, path)) = v.split_once('.') else { return false };
    let name = |n: &str| {
        n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    };
    ["secrets", "vars", "env", "inputs", "steps"].contains(&scope) && path.split('.').all(name)
}

/// `name@version` with a lower-case name (a package, an action, `owner/action`): the version a `v` and a number
/// (`v4`, `v4.2.1`), a dotted number (`18.3.1`) or a commit (7 to 40 hex digits). `Summer@2024` is no ref.
fn version_ref(v: &str) -> bool {
    let Some((name, version)) = v.rsplit_once('@') else { return false };
    let named = !name.is_empty()
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_./".contains(c));
    let number = |s: &str| !s.is_empty() && s.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    let commit = (7..=40).contains(&version.len()) && version.chars().all(|c| c.is_ascii_hexdigit());
    named && (version.strip_prefix('v').is_some_and(number) || (version.contains('.') && number(version)) || commit)
}

const PAIR_ARROWS: [&str; 3] = ["->", "→", "/"];
const PAIR_WORDS: [&str; 6] = ["login", "creds", "credentials", "user", "username", "admin"];

/// A login pasted as a pair: `<name> -> <value>`, `<name> / <value>`, or a login word followed later on the
/// line by a value. The value must look like a password (`pair_secret`), so `main -> release` passes.
fn credential_pair(line: &str) -> Option<Found> {
    let words: Vec<&str> = line.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        if i > 0
            && PAIR_ARROWS.contains(w)
            && let Some(v) = words.get(i + 1).filter(|v| loose_secret(v))
        {
            return Some(Found::guess("a login and password", v));
        }
    }
    let login = words.iter().position(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric()).to_ascii_lowercase();
        PAIR_WORDS.contains(&w.as_str())
    })?;
    words[login + 1..].iter().find(|v| loose_secret(v)).map(|v| Found::guess("a login and password", v))
}

/// `text` with each line that carries a credential replaced by `[withheld: looks like …]`: what `credential_in`
/// flags on the line itself, and a password stacked under its login (`stacked_login`).
pub fn withhold_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        let stacked = || {
            let t = line.trim();
            !t.is_empty() && !t.contains(char::is_whitespace) && loose_secret(t) && {
                let above = lines[..i].iter().rev().filter(|l| !l.trim().is_empty()).take(3).copied();
                let window: Vec<&str> = above.collect::<Vec<_>>().into_iter().rev().chain([*line]).collect();
                stacked_login(&window.join("\n")).is_some()
            }
        };
        match credential_in(line) {
            Some(what) => out.push(format!("[withheld: looks like {what}]")),
            None if stacked() => out.push("[withheld: looks like a login and password]".to_string()),
            None => out.push(line.to_string()),
        }
    }
    out.join("\n")
}

/// A password alone on its line under a login: one of the 3 lines above is a single word (the user name) or
/// names a login or a secret.
fn stacked_login(text: &str) -> Option<Found> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.iter().enumerate().find_map(|(i, line)| {
        let alone = !line.contains(char::is_whitespace) && loose_secret(line);
        let under_login = lines[i.saturating_sub(3)..i].iter().any(|above| {
            !above.contains(char::is_whitespace)
                || above.split_whitespace().any(|w| {
                    let w = w.trim_matches(|c: char| !c.is_alphanumeric()).to_ascii_lowercase();
                    PAIR_WORDS.contains(&w.as_str()) || prose_secret(&w)
                })
        });
        (alone && under_login).then(|| Found::guess("a login and password", line))
    })
}

/// A price such as `$12.36` or `US$9`.
fn price(v: &str) -> bool {
    v.split_once('$').is_some_and(|(cur, amount)| {
        cur.len() <= 3
            && cur.chars().all(|c| c.is_ascii_uppercase())
            && amount.starts_with(|c: char| c.is_ascii_digit())
            && amount.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',')
    })
}

/// `generated` plus one of `!@#$%^&*` inside it; not Markdown emphasis, an email, a path, a shell expansion,
/// a price or a `repo#123` ref.
fn pair_secret(v: &str) -> bool {
    let v = v.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | ',' | ';' | ':' | '.' | '(' | ')' | '*' | '_'));
    if !generated(v) || v.contains('/') || v.contains("${") || v.contains("$(") || price(v) || expression(v) {
        return false;
    }
    if v.split_once('@').is_some_and(|(user, host)| !user.is_empty() && host.contains('.')) {
        return false;
    }
    if v.split_once('#').is_some_and(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
        return false;
    }
    let inner: Vec<char> = v.chars().collect();
    inner[1..inner.len() - 1].iter().any(|c| "!@#$%^&*".contains(*c))
}

/// `pair_secret` for a word found beside a login word or an arrow, not in a secret's own field: a version ref there
/// (`checkout@v3 -> checkout@v4`) is no password.
fn loose_secret(v: &str) -> bool {
    let bare = v.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | ',' | ';' | ':' | '.' | '(' | ')' | '*' | '_'));
    pair_secret(v) && !version_ref(bare)
}

/// Short names a password goes by, matched whole (`pass` inside "bypass" or "passed" is not one).
const SHORT_SECRET_KEYS: [&str; 4] = ["pass", "pwd", "pw", "pin"];

fn prose_secret(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    !k.is_empty() && (PROSE_SECRET_WORDS.iter().any(|w| k.contains(w)) || SHORT_SECRET_KEYS.contains(&k.as_str()))
}

fn token_run(s: &str) -> usize {
    s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')).unwrap_or(s.len())
}

/// A value that looks generated rather than a word: 8+ characters, no placeholder, letters mixed with digits,
/// symbols or capitals inside it.
fn generated(v: &str) -> bool {
    let v = v.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | ',' | ';' | '.' | '(' | ')'));
    if v.chars().count() < 8 || v.starts_with(['$', '<', '*', '{', '[']) || v.contains("***") {
        return false;
    }
    let letters = v.chars().any(|c| c.is_alphabetic());
    let digits = v.chars().any(|c| c.is_ascii_digit());
    let symbols = v.chars().any(|c| !c.is_alphanumeric());
    let inner_caps = v.chars().skip(1).any(|c| c.is_uppercase());
    letters && (digits || symbols || inner_caps)
}

/// Text loom sends to another system (a Jira card): command-line secrets masked, lines that look like they carry a
/// credential withheld, and paths into a user config directory (`~/.config/...`) replaced, since those name where a
/// login lives.
pub fn for_export(text: &str) -> String {
    let masked: Vec<String> = text.lines().map(mask_command).collect();
    let lines: Vec<String> = withhold_lines(&masked.join("\n"))
        .lines()
        .map(|l| {
            l.split(' ')
                .map(|w| if w.contains(".config/") { "[path withheld]" } else { w })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{credential_found, credential_in, mask_command, withhold_lines};

    #[test]
    fn masks() {
        let cases = [
            ("FOO_TOKEN=abc make e2e", "FOO_TOKEN=*** make e2e"),
            ("export A=1 B=2; cargo test", "export A=*** B=***; cargo test"),
            ("mvn -Ddb.password=hunter2 -Dskip=true test", "mvn -Ddb.password=*** -Dskip=true test"),
            ("gh auth login --with-token ghp_abc123XYZ", "gh auth login --with-token ***"),
            ("git push https://x-access-token:ghs_abc@github.com/o/r", "git push https://***@github.com/o/r"),
            ("echo ghp_abc123XYZ", "echo ghp_***"),
            ("tool --api-key s3cr3t --verbose", "tool --api-key *** --verbose"),
            ("curl -H 'Authorization: Bearer abc.def' x", "curl -H 'Authorization: Bearer ***' x"),
            ("git clone https://me:pw@github.com/o/r", "git clone https://***@github.com/o/r"),
            ("echo AKIAABCDEFGHIJKLMNOP done", "echo AKIA*** done"),
            ("stripe --api-key=sk_live_123 charges", "stripe --api-key=*** charges"),
            ("ls -la /tmp", "ls -la /tmp"),
            ("git commit -m 'a=b and c'", "git commit -m 'a=*** and c'"),
            ("export DB_PASSWORD='p a s s'; psql", "export DB_PASSWORD=***; psql"),
            (r#"TOKEN="a \"b\" c" make"#, "TOKEN=*** make"),
            ("tool --password \"x y\" --verbose", "tool --password *** --verbose"),
            ("a  b\tc", "a  b\tc"),
            ("curl -H \"X-Api-Key: abc\" x", "curl -H \"X-Api-Key: ***\" x"),
            ("curl -H 'Authorization: Basic dXNlcjpw' x", "curl -H 'Authorization: Basic ***' x"),
            ("curl -H \"Cookie: sid=abc; theme=dark\" x", "curl -H \"Cookie: ***\" x"),
            ("curl -H X-Api-Key:abc x", "curl -H X-Api-Key:*** x"),
            ("curl -H \"Authorization:Bearer zzz999\" x", "curl -H \"Authorization:Bearer ***\" x"),
            ("curl -H Authorization:Bearer zzz999 x", "curl -H Authorization:Bearer *** x"),
            ("curl https://example.test/a:b", "curl https://example.test/a:b"),
            ("mysql -uroot -psecret db", "mysql -uroot -p*** db"),
            ("mysqldump -p'se cret' db", "mysqldump -p*** db"),
            ("env MYSQL_PWD=x mysql -pfoo", "env MYSQL_PWD=*** mysql -p***"),
            ("cd x && mysql -ps; mkdir -p d", "cd x && mysql -p***; mkdir -p d"),
            ("timeout 5 mysql -phunter2 db", "timeout 5 mysql -p*** db"),
            ("docker exec -it db mysql -uroot -phunter2", "docker exec -it db mysql -uroot -p***"),
            ("kubectl exec pod -- mysql -p'x y'", "kubectl exec pod -- mysql -p***"),
            ("xargs -n1 mysqldump -phunter2", "xargs -n1 mysqldump -p***"),
            ("caffeinate -i stdbuf -oL /usr/bin/mysql -phunter2", "caffeinate -i stdbuf -oL /usr/bin/mysql -p***"),
            ("mkdir -p dir && mvn -pl domains && ssh -p 22 h", "mkdir -p dir && mvn -pl domains && ssh -p 22 h"),
            ("llm sk-proj-AbC123xyz789QwE456 run", "llm sk-proj-*** run"),
            ("llm sk-ant-api03-AbC123xyz789 run", "llm sk-ant-*** run"),
            ("llm sk-AbCdEf1234567890GhIjKl1234567890MnOp run", "llm sk-*** run"),
            ("llm sk-svcacct-AbCdEf1234567890GhIjKl1234 run", "llm sk-*** run"),
            ("echo npm_AbCdEf1234567890GhIjKl1234567890MnOp", "echo npm_***"),
            ("echo hf_AbCdEf1234567890GhIjKl1234567890MnOp", "echo hf_***"),
            ("echo AIzaSyAbCdEf1234567890GhIjKl1234567890Mn", "echo AIza***"),
            ("aws wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY ok", "aws *** ok"),
            ("pip install sk-learn hf_hub && cd task-board-cleanup-for-release-2", "pip install sk-learn hf_hub && cd task-board-cleanup-for-release-2"),
            ("git show c25129ef72cab30e1e9e5c974d826b50664ab01f", "git show c25129ef72cab30e1e9e5c974d826b50664ab01f"),
        ];
        for (raw, want) in cases {
            assert_eq!(mask_command(raw), want, "{raw}");
        }
    }

    #[test]
    fn credentials_in_messages() {
        for text in [
            "the password: Hunter22!",
            "use token=ab12CD34ef56 for it",
            "password is s3cr3t-value",
            "here: ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "sk-proj-AbC123xyz789QwE456rTy",
            "use sk-ant-api03-AbC123xyz789QwE456 here",
            "sk-AbCdEf1234567890GhIjKl1234567890MnOpQr12345678",
            "the admin key sk-admin-AbCdEf1234567890GhIjKl1234567890",
            "npm_AbCdEf1234567890GhIjKl1234567890MnOp",
            "hf_AbCdEf1234567890GhIjKl1234567890MnOp",
            "maps AIzaSyAbCdEf1234567890GhIjKl1234567890Mn",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "AKIAABCDEFGHIJKLMNOP works",
            "psql postgres://app:pa55word@db/app",
            "Authorization: Bearer abc123DEF456ghi",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "API_KEY=\"sk-proj-Zx81\"",
            "qa-admin@example.test -> Fake9!pass",
            "super admin: owner@example.test / Fake9!pass",
            "login for QA owner@example.test Fake9#pass",
            "creds are below\nqa-user → Fake9!pass",
            "user -> Fake%Value7",
            "the QA super admin is\n\n  qa_owner\n  Fakepass@12345\n",
            "password for staging:\nFake9!pass",
            "user = qa_owner\npass = Fakeco@12345",
            "pwd: Fake9#Pass",
        ] {
            assert!(credential_in(text).is_some(), "{text}");
        }
        for text in [
            "the password reset flow is broken",
            "pip install sk-learn and hf_hub",
            "c25129ef72cab30e1e9e5c974d826b50664ab01f is the head",
            "the token is in the Keychain; ask the owner",
            "author: CyOtherLogin",
            "Primary key: work_id",
            "rotate the secret after the release",
            "password: <ask the owner>",
            "token=$GH_TOKEN in the env",
            "tokens: 12.4M this week",
            "send me the final heads for item-137-loom-room",
            "main -> release -> rel",
            "ITEM-158 -> merged",
            "admin merged acme-engineering#52 today",
            "user code@example.com asked for it",
            "admin -> /Users/owner/Work/acme/briefs",
            "cd loom && make install -> done",
            "the user said Thanks2!",
            "login page / sign-up page",
            "**Owns / touches:** the app's renew flow",
            "* all sessions for the user are **revoked**.",
            "the creds come from 'U=${DB_URL#jdbc:}; psql",
            "admin price is\nUS$12.36",
            "deploy\nmain\nrelease",
            "bypass = Allowed1 for the hook",
            "tests passed: 12/12",
            "pin = 4",
            "PASS: /Users/x/reports/item-1.md",
            "PASS: item-158-search all green",
        ] {
            assert_eq!(credential_in(text), None, "{text}");
        }
    }

    #[test]
    fn withholds_lines() {
        let text = "the QA super admin is\n\n  qa_owner\n  Fakepass@12345\nthen log in\nuser -> Fake9!pass";
        assert_eq!(
            withhold_lines(text),
            "the QA super admin is\n\n  qa_owner\n[withheld: looks like a login and password]\nthen log in\n\
             [withheld: looks like a login and password]"
        );
        assert_eq!(withhold_lines("plain\ntext"), "plain\ntext");
    }

    /// References to a secret are no secret: version refs, variables' names, workflow expressions.
    #[test]
    fn version_refs_and_names_of_secrets_pass() {
        for text in [
            "the Actions outage: checkout@v3 -> checkout@v4 and setup-node@v4.1.0 for the admin user",
            "bumped actions/checkout@v3 / actions/checkout@v4",
            "Pinned:\ncache@v4",
            "the API key is GEMINI_API_KEY in the vault",
            "token: secrets.NPM_TOKEN and secret: ${{ secrets.GH_PAT }}",
            "the login user uses react@18.3.1 and tool@1a2b3c4",
            "password: steps.auth.outputs.token",
            "token: steps.app-token.outputs.token",
            "api_key: inputs.api-key",
            "NPM_TOKEN: secrets.npm_token",
            "see docs.eyJxxxxxxxxxxxxxxxxxxxxxxxxxxx.example.com",
            "https://example.com/a-eyJabcdefghijklmnopqrstuvwxyzabcdefgh.png.v2",
        ] {
            assert_eq!(credential_found(text), None, "{text}");
        }
    }

    /// A value in a secret's own field that only looks like a name or a version may be a literal password:
    /// it stays a guess for every caller (hub ingress, transcript export), never exempt.
    #[test]
    fn a_name_or_version_in_a_secrets_field_is_still_a_guess() {
        for text in [
            "api_key=OPENAI_API_KEY",
            "password: SUPER_SECRET_2",
            "password=tool@v4.2.1",
            "pwd: toolkit@v4",
            "pw=reactdom@v18",
            "token: secrets.NPM_TOKEN!x",
            "password: env.Pr0d-Passw0rd",
            "password: secrets.Hunter2x",
            "password: vars.Pr0dPass",
            "password: secrets.hunter2x",
        ] {
            let f = credential_found(text).unwrap_or_else(|| panic!("{text}"));
            assert!(!f.certain, "{text}: {f:?}");
        }
    }

    /// Real secrets are still found, with the words around them; a match names its kind and length only,
    /// and says whether its shape alone proves it.
    #[test]
    fn real_secrets_are_still_found_and_never_repeated() {
        let token = format!("ghp_{}", "A1b2C3d4e5".repeat(4));
        let jwt = format!("eyJhbGciOiJIUzI1NiJ9.{}.sig", "eyJzdWIiOiIxIn0".repeat(2));
        let certain = [
            format!("here: {token}"),
            "db at postgres://app:pa55word@db.internal/app".to_string(),
            jwt.clone(),
            format!("SESSION_TOKEN={jwt}"),
            format!("SESSION_TOKEN=\"{jwt}\""),
            format!("callback https://app.example.com/cb?access_token={jwt}&x=1"),
            format!("TOKEN=\\\"{jwt}\\\""),
            format!("token='{jwt}'"),
            format!("next=%2Fcb%3Faccess_token%3D{jwt}"),
            format!("\\u0022{jwt}\\u0022"),
            format!("the token is {jwt}"),
            "Authorization: Bearer abcDEF123456789".to_string(),
        ];
        for text in &certain {
            let f = credential_found(text).unwrap_or_else(|| panic!("{text}"));
            assert!(f.certain, "{text}: {f:?}");
        }
        let behind_a_guess = format!("the token is {token}");
        assert!(credential_found(&behind_a_guess).unwrap().certain, "a guess never hides a token after it");
        let guessed = [
            ("password: Hunter22!", "Hunter22!"),
            ("login admin -> S3cr3t!x", "S3cr3t!x"),
            ("creds: deploy / Winter@2024", "Winter@2024"),
            ("api_key=sk-AbC123xyz789QwE", "sk-AbC123xyz789QwE"),
            ("the token is a8F3kL9qZ2", "a8F3kL9qZ2"),
        ];
        for (text, word) in guessed {
            let f = credential_found(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!((f.certain, f.chars), (false, word.chars().count()), "{text}: {f:?}");
        }
    }
}
