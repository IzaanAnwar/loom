//! Just enough shell to read a Bash tool command: simple commands, their words, the program each runs and the
//! scripts it hands to `bash -c` or `eval`. Anything it can't follow (`$(…)`, a script file) stays one word, so a
//! check on it does not match.

const MAX_DEPTH: usize = 4;

/// The simple commands of `line`, split on `;`, `&`, `&&`, `||`, `|`, newlines and parentheses, quotes removed and
/// heredoc bodies skipped.
pub fn commands(line: &str) -> Vec<Vec<String>> {
    pieces(line).into_iter().map(|p| p.words).collect()
}

/// One simple command of a line and the separators on either side of it (`&&`, `|`, `(`; empty at the line's ends).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub before: String,
    pub words: Vec<String>,
    pub after: String,
}

/// `commands`, with the separators around each command.
pub fn pieces(line: &str) -> Vec<Piece> {
    let chars: Vec<char> = line.chars().collect();
    let mut out: Vec<Piece> = Vec::new();
    let mut ops = String::new();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut heredocs: Vec<(String, bool)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '\'' => {
                in_word = true;
                while i < chars.len() && chars[i] != '\'' {
                    word.push(chars[i]);
                    i += 1;
                }
                i += 1;
            }
            '"' => {
                in_word = true;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                    }
                    word.push(chars[i]);
                    i += 1;
                }
                i += 1;
            }
            '\\' => {
                in_word = true;
                if i < chars.len() {
                    if chars[i] != '\n' {
                        word.push(chars[i]);
                    }
                    i += 1;
                }
            }
            '<' if chars.get(i) == Some(&'<') && chars.get(i + 1) != Some(&'<') => {
                flush(&mut words, &mut word, &mut in_word);
                i += 1;
                let strip_tabs = chars.get(i) == Some(&'-');
                if strip_tabs {
                    i += 1;
                }
                while chars.get(i).is_some_and(|c| *c == ' ' || *c == '\t') {
                    i += 1;
                }
                let mut delim = String::new();
                while let Some(&d) = chars.get(i) {
                    if d.is_whitespace() || ";&|()<>".contains(d) {
                        break;
                    }
                    if d != '\'' && d != '"' && d != '\\' {
                        delim.push(d);
                    }
                    i += 1;
                }
                heredocs.push((delim, strip_tabs));
            }
            // A redirect's `&` (`2>&1`, `<&3`, `&>log`) is part of the word, not a command separator: `cargo test 2>&1`
            // is one command, never `cargo test 2>` and a program named `1`.
            '&' if in_word && word.ends_with(['>', '<']) || chars.get(i) == Some(&'>') => {
                in_word = true;
                word.push('&');
            }
            ';' | '&' | '|' | '\n' | '(' | ')' => {
                flush(&mut words, &mut word, &mut in_word);
                if !words.is_empty() {
                    out.push(Piece {
                        before: std::mem::take(&mut ops),
                        words: std::mem::take(&mut words),
                        after: String::new(),
                    });
                }
                ops.push(c);
                if c == '\n' {
                    i = skip_heredocs(&chars, i, &mut heredocs);
                }
            }
            c if c.is_whitespace() => flush(&mut words, &mut word, &mut in_word),
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    flush(&mut words, &mut word, &mut in_word);
    if !words.is_empty() {
        out.push(Piece { before: std::mem::take(&mut ops), words, after: String::new() });
    }
    for i in 1..out.len() {
        out[i - 1].after = out[i].before.clone();
    }
    if let Some(last) = out.last_mut() {
        last.after = ops;
    }
    out
}

fn flush(words: &mut Vec<String>, word: &mut String, in_word: &mut bool) {
    if *in_word {
        words.push(std::mem::take(word));
        *in_word = false;
    }
}

/// Past the bodies of the heredocs opened on the line that just ended.
fn skip_heredocs(chars: &[char], mut i: usize, heredocs: &mut Vec<(String, bool)>) -> usize {
    for (delim, strip_tabs) in heredocs.drain(..) {
        while i < chars.len() {
            let end = chars[i..].iter().position(|c| *c == '\n').map_or(chars.len(), |n| i + n);
            let line: String = chars[i..end].iter().collect();
            i = end + 1;
            let line = if strip_tabs { line.trim_start_matches('\t') } else { line.as_str() };
            if line == delim {
                break;
            }
        }
    }
    i.min(chars.len())
}

/// A program that runs the rest of its words as a command: its flags that take a value, and how many plain
/// words it takes before the command (`timeout`'s duration).
struct Wrapper {
    name: &'static str,
    value_flags: &'static [&'static str],
    leading_words: usize,
}

const WRAPPERS: &[Wrapper] = &[
    Wrapper { name: "env", value_flags: &["-u", "-C", "-S", "--unset", "--chdir", "--split-string"], leading_words: 0 },
    Wrapper { name: "time", value_flags: &["-f", "-o"], leading_words: 0 },
    Wrapper { name: "nice", value_flags: &["-n"], leading_words: 0 },
    Wrapper { name: "nohup", value_flags: &[], leading_words: 0 },
    Wrapper { name: "command", value_flags: &[], leading_words: 0 },
    Wrapper { name: "exec", value_flags: &["-a"], leading_words: 0 },
    Wrapper { name: "npx", value_flags: &["-p", "--package"], leading_words: 0 },
    Wrapper { name: "bunx", value_flags: &[], leading_words: 0 },
    Wrapper { name: "timeout", value_flags: &["-s", "-k", "--signal", "--kill-after"], leading_words: 1 },
    Wrapper {
        name: "xargs",
        value_flags: &["-I", "-n", "-P", "-L", "-d", "-E", "-s", "-a", "-J", "-R"],
        leading_words: 0,
    },
    Wrapper { name: "caffeinate", value_flags: &["-t", "-w"], leading_words: 0 },
    Wrapper { name: "stdbuf", value_flags: &["-i", "-o", "-e"], leading_words: 0 },
    // `lockf [-kns] [-t secs] file command` and `flock [opts] file command`: the file is no program.
    Wrapper { name: "lockf", value_flags: &["-t"], leading_words: 1 },
    Wrapper { name: "flock", value_flags: &["-w", "--timeout", "-E", "--conflict-exit-code"], leading_words: 1 },
];
const SHELLS: &[&str] = &["bash", "sh", "zsh", "dash", "ksh"];
/// Shell words that open a compound command; the program comes after them (`if git push …`, `{ git push …; }`).
const RESERVED: &[&str] = &["{", "!", "if", "then", "elif", "else", "do", "while", "until"];
const CLEAR_ENV: &[&str] = &["-i", "-", "--ignore-environment"];

fn is_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            let name = name.strip_suffix('+').unwrap_or(name);
            !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit())
        }
        None => false,
    }
}

/// A `NAME=value` word as its name and value; `NAME+=…` (an append) and a bare `NAME` have no value of their own.
pub fn assignment(word: &str) -> (&str, Option<&str>) {
    match word.split_once('=') {
        Some((name, _)) if name.ends_with('+') => (name.trim_end_matches('+'), None),
        Some((name, value)) => (name, Some(value)),
        None => (word, None),
    }
}

pub fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// What comes before a simple command's program: the variables it assigns (leading `NAME=` words, also after
/// `env`) with their values (`assignment`), the ones `env -u` unsets, whether `env -i` clears them all, and the
/// program and its arguments.
pub struct Prefix<'a> {
    pub assigned: Vec<(&'a str, Option<&'a str>)>,
    pub unset: Vec<&'a str>,
    pub clears_env: bool,
    /// A wrapper runs the program in another folder (`env -C`) or many times over (`xargs`).
    pub moves: bool,
    pub program: &'a [String],
}

pub fn prefix(cmd: &[String]) -> Prefix<'_> {
    let mut p = Prefix { assigned: Vec::new(), unset: Vec::new(), clears_env: false, moves: false, program: &[] };
    let mut i = 0;
    while i < cmd.len() {
        let w = cmd[i].as_str();
        if RESERVED.contains(&w) {
            i += 1;
            continue;
        }
        if is_assignment(w) {
            p.assigned.push(assignment(w));
            i += 1;
            continue;
        }
        let Some(wrapper) = WRAPPERS.iter().find(|wr| wr.name == basename(w)) else { break };
        p.moves |= wrapper.name == "xargs";
        i += 1;
        while i < cmd.len() && cmd[i].starts_with('-') && !is_assignment(&cmd[i]) {
            let flag = cmd[i].as_str();
            i += 1;
            if flag == "--" {
                break;
            }
            if wrapper.name == "env" {
                let short = flag.strip_prefix('-').filter(|f| !f.starts_with('-'));
                if flag.starts_with("--chdir")
                    || short.is_some_and(|f| f.split('u').next().is_some_and(|f| f.contains('C')))
                {
                    p.moves = true;
                }
                if CLEAR_ENV.contains(&flag) {
                    p.clears_env = true;
                } else if let Some(name) = flag.strip_prefix("--unset=") {
                    p.unset.push(name);
                } else if flag == "-u" || flag == "--unset" {
                    if let Some(name) = cmd.get(i) {
                        p.unset.push(name);
                    }
                } else if let Some(name) = flag.strip_prefix("-u") {
                    p.unset.push(name);
                }
            }
            if wrapper.value_flags.contains(&flag) {
                i += 1;
            }
        }
        i = (i + wrapper.leading_words).min(cmd.len());
    }
    p.program = &cmd[i.min(cmd.len())..];
    p
}

/// A folder word as the shell would read it, from `pwd`: `~`, `$HOME` and `$PWD` expanded. `None` when it holds
/// anything else the shell would expand.
pub fn expand_dir(word: &str, pwd: &str) -> Option<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let word = match word.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
        Some(_) => return None,
        None => word.to_string(),
    };
    let word = word.replace("${HOME}", &home).replace("${PWD}", pwd);
    let word = replace_var(&replace_var(&word, "HOME", &home), "PWD", pwd);
    (!word.contains(['$', '`'])).then_some(word)
}

/// `$name` replaced where the name ends there (not `$HOMEDIR`).
fn replace_var(word: &str, name: &str, value: &str) -> String {
    let token = format!("${name}");
    let mut out = String::new();
    let mut rest = word;
    while let Some(at) = rest.find(&token) {
        let after = &rest[at + token.len()..];
        let ends = !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        out.push_str(&rest[..at]);
        out.push_str(if ends { value } else { &token });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The words from the program on.
pub fn program(cmd: &[String]) -> &[String] {
    prefix(cmd).program
}

/// The program's name and its arguments, or `None` for an empty command.
pub fn split_program(cmd: &[String]) -> Option<(&str, &[String])> {
    let p = program(cmd);
    p.split_first().map(|(head, rest)| (basename(head), rest))
}

/// The script a simple command hands to a shell: `bash -c '<script>'` (also `-lc`, `-ec`) or `eval <words>`.
pub fn inner_script(cmd: &[String]) -> Option<String> {
    let (prog, args) = split_program(cmd)?;
    if prog == "eval" {
        return Some(args.join(" "));
    }
    if !SHELLS.contains(&prog) {
        return None;
    }
    let flag = args.iter().position(|a| a.starts_with('-') && !a.starts_with("--") && a.contains('c'))?;
    args.get(flag + 1).cloned()
}

/// One simple command to check, and the domain whose `loom lock run` it runs under, if any.
#[derive(Debug, PartialEq, Eq)]
pub struct Simple {
    pub words: Vec<String>,
    pub locked: Option<String>,
}

/// Every simple command `line` runs: its own, the command inside each `loom … --` wrapper, and those of the
/// scripts it hands to `bash -c` or `eval`, parsed again.
pub fn expand(line: &str) -> Vec<Simple> {
    let mut out = Vec::new();
    expand_into(line, None, 0, &mut out);
    out
}

fn expand_into(line: &str, locked: Option<&str>, depth: usize, out: &mut Vec<Simple>) {
    for cmd in commands(line) {
        expand_simple(cmd, locked, depth, out);
    }
}

fn expand_simple(cmd: Vec<String>, locked: Option<&str>, depth: usize, out: &mut Vec<Simple>) {
    if depth > MAX_DEPTH {
        return;
    }
    let wrapped = lock_wrapped(&cmd).map(|(domain, inner)| (Some(domain.to_string()), inner.to_vec()));
    let wrapped = wrapped.or_else(|| loom_wrapped(&cmd).map(|inner| (None, inner.to_vec())));
    let script = inner_script(&cmd);
    out.push(Simple { words: cmd, locked: locked.map(str::to_string) });
    if let Some((domain, inner)) = wrapped {
        // Only `lock run` holds a lease for what it runs; `secret exec` and any other wrapper pass the outer one on.
        expand_simple(inner, domain.as_deref().or(locked), depth + 1, out);
    } else if let Some(script) = script {
        expand_into(&script, locked, depth + 1, out);
    }
}

/// A configured command pattern such as `mvn verify !-DskipTests`: the program, then words that must follow in
/// order, and `!word` flags none of the arguments may set (`!-DskipTests` excludes `-DskipTests` and
/// `-DskipTests=true`, not `-DskipTests=false`).
pub fn matches_pattern(cmd: &[String], pattern: &str) -> bool {
    let Some((prog, args)) = split_program(cmd) else { return false };
    let mut parts = pattern.split_whitespace();
    let Some(head) = parts.next() else { return false };
    // Both sides by basename, as `split_program` gives the command's (`./mvnw` patterns).
    if prog != basename(head) {
        return false;
    }
    let mut rest = args.iter();
    for part in parts {
        if let Some(banned) = part.strip_prefix('!') {
            let sets = |a: &String| {
                a == banned || a.strip_prefix(banned).and_then(|v| v.strip_prefix('=')).is_some_and(|v| v != "false")
            };
            if args.iter().any(sets) {
                return false;
            }
        } else if !rest.any(|a| a == part) {
            return false;
        }
    }
    true
}

const LOCK_VALUE_FLAGS: &[&str] = &["--ttl", "--wait"];

/// For `loom lock run [flags] <domain> [flags] -- <cmd>…`: the domain and the wrapped command.
pub fn lock_wrapped(cmd: &[String]) -> Option<(&str, &[String])> {
    let (prog, args) = split_program(cmd)?;
    if prog != "loom" {
        return None;
    }
    let dash = args.iter().position(|w| w == "--")?;
    let mut words = args[..dash].iter().filter(|a| *a != "--json");
    if words.next()? != "lock" || words.next()? != "run" {
        return None;
    }
    let mut domain = None;
    let mut skip = false;
    for w in words {
        if skip {
            skip = false;
        } else if LOCK_VALUE_FLAGS.contains(&w.as_str()) {
            skip = true;
        } else if !w.starts_with('-') {
            domain = Some(w.as_str());
            break;
        }
    }
    Some((domain?, &args[dash + 1..]))
}

/// For any `loom … -- <cmd>…` (`secret exec NAME --`, `lock run … --`, and whatever wrapper comes next): the command
/// after the first `--`, which every guard inspects as if it were typed on its own.
pub fn loom_wrapped(cmd: &[String]) -> Option<&[String]> {
    let (prog, args) = split_program(cmd)?;
    if prog != "loom" {
        return None;
    }
    let dash = args.iter().position(|w| w == "--")?;
    let inner = &args[dash + 1..];
    (!inner.is_empty()).then_some(inner)
}

/// A git invocation's subcommand and its arguments, past `-C dir` and `-c key=value`.
pub fn git_sub(cmd: &[String]) -> Option<(&str, &[String])> {
    let (prog, args) = split_program(cmd)?;
    if prog != "git" {
        return None;
    }
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-C" | "-c" | "--git-dir" | "--work-tree" => i += 2,
            a if a.starts_with('-') => i += 1,
            sub => return Some((sub, &args[i + 1..])),
        }
    }
    None
}

/// gh's flags that take no value; before a subcommand any other flag takes the next word, unless it is
/// `--flag=value` or a short flag with its value attached, as gh's command finder reads them.
const GH_BOOL_FLAGS: &[&str] = &["-h", "--help", "--version"];

/// A `gh <group> <sub>` invocation's subcommand and its arguments. Flags such as `-R/--repo` may stand
/// before the group or the subcommand (`gh pr -R owner/repo comment 7`); those lead the returned arguments.
pub fn gh_sub<'a>(cmd: &'a [String], group: &str) -> Option<(&'a str, Vec<String>)> {
    let (prog, args) = split_program(cmd)?;
    if prog != "gh" {
        return None;
    }
    let mut leading = Vec::new();
    let mut words = Vec::new();
    let mut i = 0;
    while words.len() < 2 {
        let a = args.get(i)?.as_str();
        if a.starts_with('-') && a != "-" {
            leading.push(a.to_string());
            let takes_value =
                !a.contains('=') && !GH_BOOL_FLAGS.contains(&a) && (a.starts_with("--") || a.chars().count() == 2);
            if takes_value && let Some(value) = args.get(i + 1) {
                leading.push(value.clone());
                i += 1;
            }
        } else {
            words.push(i);
        }
        i += 1;
    }
    if args[words[0]] != group {
        return None;
    }
    leading.extend_from_slice(&args[words[1] + 1..]);
    Some((args[words[1]].as_str(), leading))
}

pub fn gh_pr_sub(cmd: &[String]) -> Option<(&str, Vec<String>)> {
    gh_sub(cmd, "pr")
}

const API_VALUE_FLAGS: &[&str] = &[
    "-X",
    "--method",
    "-f",
    "-F",
    "--field",
    "--raw-field",
    "-H",
    "--header",
    "-q",
    "--jq",
    "-t",
    "--template",
    "--input",
    "-p",
    "--preview",
    "--hostname",
    "--cache",
];
const API_FIELD_FLAGS: &[&str] = &["-f", "-F", "--field", "--raw-field", "--input"];

/// A `gh api` call: its path (no host, no leading slash) and whether it writes (a method other than GET, or
/// fields with no method, which gh sends as POST).
#[derive(Debug, PartialEq, Eq)]
pub struct GhApi {
    pub path: String,
    pub writes: bool,
}

/// `cmd` read as a `gh api` call. A leading `-R <repo>` is read past, as `gh_sub` reads it: gh names an api call's
/// repository by its path or its directory, and `poll::essence` keeps the directory in that flag.
pub fn gh_api(cmd: &[String]) -> Option<GhApi> {
    let (prog, mut args) = split_program(cmd)?;
    if prog != "gh" {
        return None;
    }
    while let Some(skip) = match args.first().map(String::as_str) {
        Some("-R" | "--repo") => Some(2),
        Some(a) if a.starts_with("--repo=") => Some(1),
        _ => None,
    } {
        args = args.get(skip..)?;
    }
    if args.first().map(String::as_str) != Some("api") {
        return None;
    }
    let args = &args[1..];
    let mut method: Option<String> = None;
    let mut fields = false;
    let mut path = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-X" || a == "--method" {
            method = args.get(i + 1).cloned();
        } else if let Some(m) = a.strip_prefix("--method=").or_else(|| a.strip_prefix("-X").filter(|m| !m.is_empty())) {
            method = Some(m.to_string());
        }
        fields |= API_FIELD_FLAGS.contains(&a) || API_FIELD_FLAGS.iter().any(|f| a.starts_with(&format!("{f}=")));
        if API_VALUE_FLAGS.contains(&a) {
            i += 2;
            continue;
        }
        if !a.starts_with('-') && path.is_none() {
            path = Some(a.trim_start_matches("https://api.github.com").trim_start_matches('/').to_string());
        }
        i += 1;
    }
    let writes = method.map_or(fields, |m| !m.eq_ignore_ascii_case("GET"));
    Some(GhApi { path: path?, writes })
}

/// The PR or issue a `repos/<owner>/<repo>/(pulls|issues)/<n>…` path names. With gh's `{owner}/{repo}`
/// placeholders only the number is known.
pub fn api_pr(path: &str) -> Option<PrRef> {
    let segs: Vec<&str> = path.split(['?', '#']).next()?.split('/').collect();
    let ["repos", owner, name, "pulls" | "issues", n, ..] = segs.as_slice() else { return None };
    let number: u64 = n.parse().ok()?;
    let concrete = !owner.contains('{') && !name.contains('{');
    let repo = concrete.then(|| format!("{owner}/{name}"));
    let url = repo.as_ref().map(|r| format!("https://github.com/{r}/pull/{number}"));
    Some(PrRef { url, number: Some(number), repo })
}

/// The PR a `gh pr <sub>` names: a URL, or a number with the `-R/--repo` repository when given.
#[derive(Debug, PartialEq, Eq)]
pub struct PrRef {
    pub url: Option<String>,
    pub number: Option<u64>,
    pub repo: Option<String>,
}

/// A literal, unambiguous target of a review or a new PR comment.
pub fn pr_review_ref(sub: &str, args: &[String]) -> Option<PrRef> {
    let mut args = args.iter().map(String::as_str);
    let mut repo = None;
    let mut target = None;
    while let Some(arg) = args.next() {
        let flag = arg.split_once('=').map_or(arg, |(flag, _)| flag);
        match flag {
            "-R" | "--repo" if repo.is_none() => {
                repo = Some(arg.split_once('=').map(|(_, value)| value).or_else(|| args.next())?);
            }
            "-b" | "--body" | "-F" | "--body-file" => {
                if arg == flag {
                    args.next().filter(|value| *value == "-" || !value.starts_with('-'))?;
                }
            }
            "-a" | "--approve" | "-c" | "--comment" | "-r" | "--request-changes" if sub == "review" => (),
            _ if !arg.starts_with('-') && target.is_none() => target = Some(arg),
            _ => return None,
        }
    }
    let target = target?;
    let (repo, number) = if let Some(repo) = repo {
        let number: u64 = target.parse().ok()?;
        (repo.strip_prefix("github.com/")?.to_string(), number)
    } else {
        let (repo, number) = parse_pr_url(target)?;
        if target != format!("https://github.com/{repo}/pull/{number}") {
            return None;
        }
        (repo, number)
    };
    (number > 0).then(|| PrRef {
        url: Some(format!("https://github.com/{repo}/pull/{number}")),
        number: Some(number),
        repo: Some(repo),
    })
}

pub fn pr_ref(args: &[String]) -> Option<PrRef> {
    let mut repo = None;
    let mut number = None;
    let mut url = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-R" || a == "--repo" {
            repo = args.get(i + 1).cloned();
            i += 2;
            continue;
        }
        if let Some(r) = a.strip_prefix("--repo=") {
            repo = Some(r.to_string());
        } else if let Some((r, n)) = parse_pr_url(a) {
            url = Some(format!("https://github.com/{r}/pull/{n}"));
            number = Some(n);
            repo = Some(r);
        } else if number.is_none() && i > 0 && is_value_flag(&args[i - 1]) {
        } else if number.is_none() {
            number = a.strip_prefix('#').unwrap_or(a).parse().ok();
        }
        i += 1;
    }
    let number = number?;
    let repo = repo.map(|r| github_repo(&r));
    if url.is_none() {
        url = repo.as_ref().map(|r| format!("https://github.com/{r}/pull/{number}"));
    }
    Some(PrRef { url, number: Some(number), repo })
}

/// `owner/repo` for a `-R` value that names github.com itself (`github.com/owner/repo`, its URL); others as given.
fn github_repo(repo: &str) -> String {
    let bare = repo.strip_prefix("https://").unwrap_or(repo);
    bare.strip_prefix("github.com/").unwrap_or(repo).trim_end_matches('/').to_string()
}

fn is_value_flag(word: &str) -> bool {
    word.starts_with('-') && !word.contains('=')
}

/// `owner/repo` and the number of a `https://github.com/owner/repo/pull/N[...]` URL.
pub fn parse_pr_url(text: &str) -> Option<(String, u64)> {
    let rest = text.strip_prefix("https://github.com/")?;
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if parts.next()? != "pull" {
        return None;
    }
    let num: String = parts.next()?.chars().take_while(char::is_ascii_digit).collect();
    if owner.is_empty() || name.is_empty() {
        return None;
    }
    Some((format!("{owner}/{name}"), num.parse().ok()?))
}

/// Single-quotes `s` for a shell.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each command carries the separators around it, so a reader can tell `&&` from a pipe or a subshell.
    #[test]
    fn a_line_splits_into_commands_with_their_separators() {
        let p = pieces("cd a && cargo test 2>&1 | tail -5; (cd b) &");
        let around: Vec<(&str, &str, &str)> =
            p.iter().map(|p| (p.before.as_str(), p.words[0].as_str(), p.after.as_str())).collect();
        assert_eq!(around, [("", "cd", "&&"), ("&&", "cargo", "|"), ("|", "tail", ";("), (";(", "cd", ")&")]);
        assert_eq!(p[1].words, ["cargo", "test", "2>&1"], "a redirect's & is no separator");
        assert!(prefix(&["env".into(), "-C".into(), "../b".into(), "cargo".into()]).moves);
        assert!(prefix(&["env".into(), "--chdir=../b".into(), "cargo".into()]).moves);
        assert!(!prefix(&["env".into(), "-u".into(), "X".into(), "cargo".into()]).moves);
        assert!(prefix(&["xargs".into(), "cargo".into()]).moves);
    }

    fn words(line: &str) -> Vec<Vec<String>> {
        commands(line)
    }

    #[test]
    fn splits_simple_commands_and_keeps_quoted_text_whole() {
        let c = words(r#"cd /x && FOO=1 git commit -m "fix cargo test; again" | tee log; (make e2e)"#);
        assert_eq!(c.len(), 4);
        assert_eq!(c[1], ["FOO=1", "git", "commit", "-m", "fix cargo test; again"]);
        assert_eq!(c[3], ["make", "e2e"]);
    }

    #[test]
    fn program_skips_assignments_and_wrappers() {
        let c = &words("LOOM_DB=/tmp/x env -i time npx playwright test")[0];
        assert_eq!(split_program(c).unwrap().0, "playwright");
        let c = &words("./mvnw -q verify")[0];
        assert_eq!(split_program(c).unwrap().0, "mvnw");
    }

    #[test]
    fn patterns_need_the_words_in_order_and_none_of_the_banned() {
        let m = |line: &str, p: &str| matches_pattern(&words(line)[0], p);
        assert!(m("cargo test -p loom", "cargo test"));
        assert!(m("mvn -pl domains verify", "mvn verify !-DskipTests"));
        assert!(!m("mvn -DskipTests verify", "mvn verify !-DskipTests"));
        assert!(!m("echo cargo test", "cargo test"));
        assert!(!m("cargo build", "cargo test"));
        assert!(m("pnpm -C web build", "pnpm build"));
    }

    #[test]
    fn expand_reaches_into_shells_eval_and_locks() {
        let e = expand("loom lock run --ttl 1h heavy -- bash -c 'cargo test' && eval 'gh pr view 1'");
        let words: Vec<String> = e.iter().map(|s| s.words.join(" ")).collect();
        assert_eq!(
            words,
            [
                "loom lock run --ttl 1h heavy -- bash -c cargo test",
                "bash -c cargo test",
                "cargo test",
                "eval gh pr view 1",
                "gh pr view 1"
            ]
        );
        assert_eq!(e[2].locked.as_deref(), Some("heavy"));
        assert_eq!(e[4].locked, None);
    }

    #[test]
    fn a_redirects_ampersand_splits_no_command() {
        assert_eq!(words("cargo test 2>&1 | tail -5"), [vec!["cargo", "test", "2>&1"], vec!["tail", "-5"]]);
        assert_eq!(words("make e2e &>log && ls"), [vec!["make", "e2e", "&>log"], vec!["ls"]]);
        assert_eq!(words("sleep 1 & ls"), [vec!["sleep", "1"], vec!["ls"]], "a background `&` still ends one");
    }

    #[test]
    fn heredoc_bodies_are_skipped() {
        assert_eq!(words("cat > a <<EOF\nrm -rf /\nEOF\nls"), [vec!["cat", ">", "a"], vec!["ls"]]);
        assert_eq!(words("cat <<'X'\nx\nX"), [vec!["cat"]]);
    }

    #[test]
    fn wrappers_with_their_options() {
        for line in [
            "timeout 900 cargo test",
            "timeout -k 5 1h cargo test",
            "xargs -n 1 cargo test",
            "stdbuf -o L cargo test",
            "lockf -k /t/.lock cargo test",
            "lockf -t 30 /t/.lock cargo test",
            "flock -w 5 /t/.lock cargo test",
        ] {
            assert_eq!(split_program(&words(line)[0]).unwrap().0, "cargo", "{line}");
        }
    }

    #[test]
    fn lock_run_unwraps() {
        let c = &words("loom lock run heavy --ttl 1h -- cargo test")[0];
        let (domain, inner) = lock_wrapped(c).unwrap();
        assert_eq!(domain, "heavy");
        assert_eq!(inner, ["cargo", "test"]);
        assert!(lock_wrapped(&words("loom lock list")[0]).is_none());
        let c = &words("loom lock run --ttl 1h --wait 5m qa -- make e2e")[0];
        assert_eq!(lock_wrapped(c).unwrap().0, "qa");
    }

    #[test]
    fn pr_refs() {
        let args = |line: &str| words(line)[0][3..].to_vec();
        assert_eq!(
            pr_ref(&args("gh pr comment 42 -R acme/w -b hi")).unwrap().url.as_deref(),
            Some("https://github.com/acme/w/pull/42")
        );
        let r = pr_ref(&args("gh pr review https://github.com/acme/w/pull/7/files --approve")).unwrap();
        assert_eq!((r.repo.as_deref(), r.number), (Some("acme/w"), Some(7)));
        let r = pr_ref(&args("gh pr edit --title 12 9")).unwrap();
        assert_eq!((r.number, r.url), (Some(9), None));
        assert!(pr_ref(&args("gh pr comment -b hi")).is_none());
    }

    #[test]
    fn gh_api_method_and_target() {
        let api = |line: &str| gh_api(&words(line)[0]).unwrap();
        assert_eq!(api("gh api repos/a/b/pulls/7"), GhApi { path: "repos/a/b/pulls/7".into(), writes: false });
        assert!(api("gh api -XPATCH repos/a/b/pulls/7").writes);
        assert!(api("gh api https://api.github.com/repos/a/b/issues/7/comments -f body=x").writes);
        assert!(!api("gh api -X GET repos/a/b/issues -f state=open").writes);
        let pr = api_pr("repos/a/b/issues/7/comments").unwrap();
        assert_eq!((pr.url.as_deref(), pr.number), (Some("https://github.com/a/b/pull/7"), Some(7)));
        assert_eq!(api_pr("repos/{owner}/{repo}/pulls/9").unwrap().url, None);
        assert!(api_pr("repos/a/b/pulls/comments/123").is_none());
    }

    #[test]
    fn git_and_gh_subcommands() {
        let c = &words("git -C /x -c a=b commit -m m")[0];
        assert_eq!(git_sub(c).unwrap().0, "commit");
        let c = &words("gh pr merge 3 --squash")[0];
        assert_eq!(gh_pr_sub(c).unwrap().0, "merge");
        let sub = |line: &str| gh_pr_sub(&words(line)[0]).map(|(s, a)| (s.to_string(), a.join(" ")));
        let comment = Some(("comment".to_string(), "-R acme/w 7 -b x".to_string()));
        for line in [
            "gh pr -R acme/w comment 7 -b x",
            "gh -R acme/w pr comment 7 -b x",
            "gh pr --repo acme/w comment 7 -b x",
            "gh pr comment -R acme/w 7 -b x",
        ] {
            let got = sub(line).map(|(s, a)| (s, a.replace("--repo", "-R")));
            assert_eq!(got, comment, "{line}");
        }
        assert_eq!(sub("gh pr --repo=acme/w review 7").unwrap(), ("review".into(), "--repo=acme/w 7".into()));
        assert_eq!(sub("gh pr -Racme/w merge 7").unwrap().0, "merge");
        assert_eq!(sub("gh pr --help comment").unwrap().0, "comment");
        assert_eq!(sub("gh pr -R acme/w"), None);
        assert_eq!(sub("gh issue -R acme/w comment 7"), None);
    }

    #[test]
    fn a_review_target_must_be_literal_and_unambiguous() {
        let review = |line: &str| {
            let w = &words(line)[0];
            let (sub, args) = gh_pr_sub(w).unwrap();
            pr_review_ref(sub, &args).and_then(|p| p.url)
        };
        let url = Some("https://github.com/acme/acme-app/pull/7".to_string());
        assert_eq!(review("gh pr review 7 -R github.com/acme/acme-app --approve -b ok"), url);
        assert_eq!(review("gh pr comment https://github.com/acme/acme-app/pull/7 --body=ok"), url);
        assert_eq!(review("gh pr comment 7 --repo=github.com/acme/acme-app -b -"), url);
        for line in [
            "gh pr review 7 -R acme/acme-app --approve",
            "gh pr review 7 -R github.com/acme/acme-app -R github.com/acme/acme-web --approve",
            "gh pr review 7 8 -R github.com/acme/acme-app --approve",
            "gh pr comment 7 -R github.com/acme/acme-app -b --delete-last",
            "gh pr review 7 -Rgithub.com/acme/acme-app --approve",
            "gh pr comment 7 -R github.com/acme/acme-app --web",
            "gh pr comment 7 -R github.com/acme/acme-app --editor",
            "gh pr comment 7 -R github.com/acme/acme-app --edit-last -b x",
            "gh pr comment 7 -R github.com/acme/acme-app --delete-last --yes",
            "gh pr review https://github.com/acme/acme-app/pull/7/files --approve",
            "gh pr review 0 -R github.com/acme/acme-app --approve",
            "gh pr comment 7 -R github.com/acme/acme-app --approve",
        ] {
            assert_eq!(review(line), None, "{line}");
        }
    }

    #[test]
    fn a_repo_that_names_github_com_is_the_same_pr() {
        let pr = |line: &str| pr_ref(&gh_pr_sub(&words(line)[0]).unwrap().1).unwrap();
        for line in ["gh pr edit 7 -R github.com/acme/acme-app", "gh pr edit 7 --repo=https://github.com/acme/acme-app"]
        {
            let p = pr(line);
            assert_eq!(p.repo.as_deref(), Some("acme/acme-app"), "{line}");
            assert_eq!(p.url.as_deref(), Some("https://github.com/acme/acme-app/pull/7"), "{line}");
        }
    }

    #[test]
    fn quoting() {
        assert_eq!(quote("a'b"), r"'a'\''b'");
    }
}
