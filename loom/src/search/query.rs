//! Query understanding, always visible: an exact id is a jump, quotes are a required phrase, `type:` `repo:` `in:`
//! `by:` `since:` `is:` are filters, and a time word or a person's name next to other words becomes a chip the
//! owner can remove. Question filler is dropped from the words.

use std::time::Duration;

use serde::Serialize;
use time::Weekday;

use super::model::Kind;
use super::sources::Repos;
use super::text::{self, fold};
use crate::clock::Ts;
use crate::domain::item_key::ItemKeys;

const FILLER: [&str; 34] = [
    "what", "did", "we", "about", "the", "a", "an", "is", "was", "were", "are", "of", "to", "for", "how", "where",
    "when", "which", "who", "do", "does", "have", "has", "i", "me", "my", "you", "it", "that", "this", "say", "said",
    "and", "or",
];

/// The people and sessions a word can name.
#[derive(Clone, Debug, Default)]
pub struct Names {
    /// (word, actor id, label)
    pub people: Vec<(String, String, String)>,
    /// (lower-case name, session id)
    pub sessions: Vec<(String, String)>,
    pub repos: Repos,
    /// The keys item ids are read with.
    pub keys: ItemKeys,
    /// The key a bare number (`535`) is read with: `[work] prefix`.
    pub work_prefix: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Chip {
    pub kind: &'static str,
    pub value: String,
    pub label: String,
    /// The query text it came from; removing the chip removes it.
    pub token: String,
    /// Inferred from a time word or a name, not typed as a filter.
    pub auto: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Parsed {
    /// Case-folded words of the lexical leg (filler and ids out).
    pub terms: Vec<String>,
    /// Quoted phrases, each as its words.
    pub phrases: Vec<Vec<String>>,
    pub dropped: Vec<String>,
    /// Ids the query names: they boost docs that mention them.
    pub ids: Vec<String>,
    /// The query is exactly this id or name.
    pub jump: Option<String>,
    /// A bare number names a decision (`jump`) or, when there is none, this item.
    #[serde(skip)]
    pub alt_jump: Option<String>,
    pub chips: Vec<Chip>,
    #[serde(skip)]
    pub kinds: Vec<String>,
    #[serde(skip)]
    pub repo: Option<String>,
    #[serde(skip)]
    pub work: Option<String>,
    #[serde(skip)]
    pub by: Vec<String>,
    #[serde(skip)]
    pub since: Option<Ts>,
    #[serde(skip)]
    pub is: Option<String>,
    /// The words the meaning leg embeds: the query without its filters, time words and names.
    #[serde(skip)]
    pub meaning: String,
}

impl Parsed {
    pub fn has_words(&self) -> bool {
        !self.terms.is_empty() || !self.phrases.is_empty()
    }

    /// Each term and phrase as an FTS5 expression: a term from 3 characters is a prefix.
    pub fn parts(&self) -> Vec<String> {
        let mut parts: Vec<String> = self
            .terms
            .iter()
            .map(|t| if t.chars().count() >= 3 { format!("\"{t}\"*") } else { format!("\"{t}\"") })
            .collect();
        parts.extend(self.phrases.iter().filter(|p| !p.is_empty()).map(|p| format!("\"{}\"", p.join(" "))));
        parts
    }

    /// The FTS5 expression of a chunk with every term and phrase.
    pub fn fts(&self) -> Option<String> {
        let parts = self.parts();
        (!parts.is_empty()).then(|| parts.join(" AND "))
    }

    /// Chunks with any of them: the rows that hold every term across their chunks are ranked by these.
    pub fn fts_any(&self) -> Option<String> {
        let parts = self.parts();
        (!parts.is_empty()).then(|| parts.join(" OR "))
    }
}

/// `type:` values to doc kinds.
pub fn kinds_for(t: &str) -> Vec<Kind> {
    use Kind::*;
    match t.trim_end_matches('s') {
        "item" | "work" => vec![Item, Handoff, Comment, Evidence],
        "handoff" => vec![Handoff],
        "comment" => vec![Comment],
        "evidence" => vec![Evidence],
        "decision" => vec![Decision],
        "pr" => vec![Pr, Commit],
        "commit" => vec![Commit],
        "message" | "msg" | "room" => vec![Message],
        "session" | "moment" => vec![Session, Prompt, Answer, Report, Mistake],
        "prompt" => vec![Prompt],
        "answer" => vec![Answer],
        "report" => vec![Report],
        "mistake" => vec![Mistake],
        "doc" => vec![Doc],
        _ => Vec::new(),
    }
}

fn split(q: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in q.chars() {
        match c {
            '"' | '“' | '”' => {
                if quoted || !cur.is_empty() {
                    out.push((std::mem::take(&mut cur), quoted));
                }
                quoted = !quoted;
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push((std::mem::take(&mut cur), false));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push((cur, quoted));
    }
    out
}

fn day_start(t: Ts) -> Ts {
    Ts::from_unix_ms(t.unix_ms() - t.unix_ms().rem_euclid(86_400_000))
}

fn weekday_of(t: Ts) -> Weekday {
    // 1970-01-01 was a Thursday.
    let days = t.unix_ms().div_euclid(86_400_000);
    let mut d = Weekday::Thursday;
    for _ in 0..days.rem_euclid(7) {
        d = d.next();
    }
    d
}

fn days_ago(now: Ts, n: i64) -> Ts {
    day_start(now).minus(Duration::from_secs(86_400 * n as u64))
}

/// `today`, `yesterday`, a weekday, `this week` / `last week` (UTC days, weeks from Monday).
fn time_word(words: &[String], i: usize, now: Ts) -> Option<(Ts, usize, String)> {
    let w = words[i].to_lowercase();
    let next = words.get(i + 1).map(|s| s.to_lowercase());
    let since_monday = weekday_of(now).number_days_from_monday() as i64;
    match (w.as_str(), next.as_deref()) {
        ("today", _) => Some((day_start(now), 1, "today".into())),
        ("yesterday", _) => Some((days_ago(now, 1), 1, "yesterday".into())),
        ("this", Some("week")) => Some((days_ago(now, since_monday), 2, "this week".into())),
        ("last", Some("week")) => Some((days_ago(now, since_monday + 7), 2, "last week".into())),
        (d, _) => {
            let days = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
            let n = days.iter().position(|x| *x == d)? as i64;
            let back = (since_monday - n).rem_euclid(7);
            Some((days_ago(now, back), 1, d[..1].to_uppercase() + &d[1..]))
        }
    }
}

/// `7d`, `12h`, `2w` back from now, or a date.
pub fn since_value(v: &str, now: Ts) -> Option<Ts> {
    let (n, unit) = v.split_at(v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len()));
    if let Ok(n) = n.parse::<u64>() {
        let secs = match unit {
            "h" => 3600,
            "d" | "" => 86_400,
            "w" => 7 * 86_400,
            _ => return None,
        };
        return Some(now.minus(Duration::from_secs(n * secs)));
    }
    format!("{v}T00:00:00Z").parse().ok().or_else(|| v.parse().ok())
}

/// The id `w` is exactly: `ITEM-35` (also `item 35`, `item35`), `D-60`, `M-46735`, `MK-35`, `REL-7`, `repo#n`, a PR
/// URL, a sha of 7+ hex characters.
pub fn exact_id(w: &str, names: &Names) -> Option<String> {
    id_of(w, names, 1)
}

/// A word inside a longer query names a decision or message typed without its dash (`d535`, `m46735`) only
/// with three or more digits: `m1`, `m2`, `d2` there are words (chip names, sizes), not message 1 or decision 2.
/// `rel7` and `mk12` stay ids.
const DASHLESS_DIGITS_IN_TEXT: usize = 3;

/// `exact_id`, where an id typed without its dash needs at least `dashless_digits` digits.
fn id_of(w: &str, names: &Names, dashless_digits: usize) -> Option<String> {
    let w = w.trim().trim_end_matches(['.', ',', '?']);
    let upper = w.to_ascii_uppercase();
    let compact: String = upper.split_whitespace().collect::<Vec<_>>().join("-");
    for key in names.keys.keys() {
        if let Some(n) = compact.strip_prefix(&key.to_ascii_uppercase()).map(|r| r.trim_start_matches('-'))
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
        {
            return Some(format!("{key}-{n}"));
        }
    }
    for p in ["MK", "REL", "D", "M"] {
        if let Some(n) = compact.strip_prefix(&format!("{p}-"))
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
        {
            return Some(format!("{p}-{n}"));
        }
        // Typed without the dash (`d535`, `D535`). A `d` and seven or more digits stays a sha.
        if let Some(n) = compact.strip_prefix(p)
            && n.len() >= if matches!(p, "D" | "M") { dashless_digits.max(1) } else { 1 }
            && n.chars().all(|c| c.is_ascii_digit())
            && (p != "D" || n.len() <= 5)
        {
            return Some(format!("{p}-{n}"));
        }
    }
    if let [(repo, n)] = text::repo_numbers(w).as_slice()
        && (w.contains("github.com/") || !w.contains(char::is_whitespace))
    {
        let name = names.repos.name(repo)?;
        return Some(format!("{name}#{n}"));
    }
    let hex = w.len() >= 7 && w.len() <= 40 && w.chars().all(|c| c.is_ascii_hexdigit());
    if hex && w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| c.is_ascii_alphabetic()) {
        return Some(w.to_ascii_lowercase());
    }
    None
}

pub fn parse(q: &str, now: Ts, names: &Names) -> Parsed {
    let mut p = Parsed::default();
    let q = q.trim();
    if let Some(id) = exact_id(q, names) {
        p.jump = Some(id.clone());
        p.ids.push(id);
        return p;
    }
    // A bare number (`535`) is the decision D-535, else the item with that number. It is also a
    // word, so `404` or `2026` finds the text holding it: after the id when one has the number, alone when none does.
    if !q.is_empty() && q.len() <= 6 && q.chars().all(|c| c.is_ascii_digit()) {
        let n = q.trim_start_matches('0');
        let n = if n.is_empty() { "0" } else { n };
        let (decision, item) = (format!("D-{n}"), format!("{}-{n}", names.work_prefix));
        p.ids = vec![decision.clone(), item.clone()];
        p.jump = Some(decision);
        p.alt_jump = Some(item);
        p.terms.push(q.to_string());
        p.meaning = q.to_string();
        return p;
    }
    let lower = q.to_lowercase();
    if let Some((_, sid)) = names.sessions.iter().find(|(n, _)| *n == lower) {
        p.jump = Some(sid.clone());
        p.ids.push(sid.clone());
        return p;
    }
    let parts = split(q);
    let plain: Vec<String> = parts.iter().filter(|(_, quoted)| !quoted).map(|(w, _)| w.clone()).collect();
    let has_other = |skip: &str| plain.iter().any(|w| !w.eq_ignore_ascii_case(skip));
    let mut i = 0;
    let mut words: Vec<String> = Vec::new();
    let mut meaning: Vec<String> = Vec::new();
    for (w, quoted) in &parts {
        if *quoted {
            let ws: Vec<String> = text::words(w).into_iter().map(|(_, _, w)| w).collect();
            if !ws.is_empty() {
                p.phrases.push(ws);
            }
            continue;
        }
        words.push(w.clone());
    }
    while i < words.len() {
        let w = &words[i];
        if let Some((key, value)) = w.split_once(':')
            && !value.is_empty()
            && let Some(chip) = filter(key, value, now, names, &mut p)
        {
            p.chips.push(Chip { token: w.clone(), auto: false, ..chip });
            i += 1;
            continue;
        }
        let digits = if parts.len() > 1 { DASHLESS_DIGITS_IN_TEXT } else { 1 };
        if let Some(id) = id_of(w, names, digits) {
            p.ids.push(id);
            meaning.push(w.clone());
            i += 1;
            continue;
        }
        if let Some((since, n, label)) = time_word(&words, i, now).filter(|_| words.len() > 1) {
            p.since = Some(since);
            let token = words[i..i + n].join(" ");
            p.chips.push(Chip { kind: "since", value: since.to_string(), label, token, auto: true });
            i += n;
            continue;
        }
        let lw = fold(w);
        if has_other(w) {
            if let Some((_, id, label)) = names.people.iter().find(|(word, _, _)| *word == lw) {
                p.by.push(id.clone());
                p.chips.push(Chip {
                    kind: "by",
                    value: id.clone(),
                    label: label.clone(),
                    token: w.clone(),
                    auto: true,
                });
                i += 1;
                continue;
            }
            if let Some((_, sid)) = names.sessions.iter().find(|(n, _)| *n == lw) {
                p.by.push(sid.clone());
                p.chips.push(Chip { kind: "by", value: sid.clone(), label: w.clone(), token: w.clone(), auto: true });
                i += 1;
                continue;
            }
        }
        meaning.push(w.clone());
        for (_, _, t) in text::words(w) {
            if FILLER.contains(&t.as_str()) && words.len() > 1 {
                p.dropped.push(t);
                continue;
            }
            let t = stem(&t);
            if !p.terms.contains(&t) {
                p.terms.push(t);
            }
        }
        i += 1;
    }
    p.meaning = meaning.join(" ");
    p
}

/// Plural, `-ed` and `-ing` endings come off before the prefix match, so `releases` finds `release` and `crashed`
/// finds `crash`; the stem keeps at least 4 characters. Not a stemmer: only the query is trimmed.
pub fn stem(t: &str) -> String {
    let n = t.chars().count();
    let cut = |suffix: &str| -> Option<String> {
        let s = t.strip_suffix(suffix)?;
        (s.chars().count() >= 4 && s.chars().all(|c| c.is_alphabetic())).then(|| s.to_string())
    };
    if n < 5 || t.ends_with("ss") {
        return t.to_string();
    }
    cut("ies").or_else(|| cut("ing")).or_else(|| cut("ed")).or_else(|| cut("s")).unwrap_or_else(|| t.to_string())
}

fn filter(key: &str, value: &str, now: Ts, names: &Names, p: &mut Parsed) -> Option<Chip> {
    let chip = |kind: &'static str, value: String, label: String| Chip {
        kind,
        value,
        label,
        token: String::new(),
        auto: false,
    };
    match key.to_ascii_lowercase().as_str() {
        "type" => {
            let ks = kinds_for(&value.to_ascii_lowercase());
            if ks.is_empty() {
                return None;
            }
            p.kinds.extend(ks.iter().map(|k| k.as_str().to_string()));
            Some(chip("type", value.to_string(), value.to_string()))
        }
        "repo" => {
            let name = names.repos.name(value).unwrap_or_else(|| value.to_ascii_lowercase());
            p.repo = Some(name.clone());
            Some(chip("repo", name, value.to_string()))
        }
        "in" => {
            let id = exact_id(value, names)?;
            p.work = Some(id.clone());
            Some(chip("in", id.clone(), id))
        }
        "by" => {
            let lw = fold(value);
            let id = names
                .people
                .iter()
                .find(|(w, _, _)| *w == lw)
                .map(|(_, id, _)| id.clone())
                .or_else(|| names.sessions.iter().find(|(n, _)| *n == lw).map(|(_, s)| s.clone()))
                .unwrap_or_else(|| value.to_string());
            p.by.push(id.clone());
            Some(chip("by", id, value.to_string()))
        }
        "since" => {
            let since = since_value(value, now)?;
            p.since = Some(since);
            Some(chip("since", since.to_string(), value.to_string()))
        }
        "is" => {
            p.is = Some(value.to_ascii_lowercase());
            Some(chip("is", value.to_ascii_lowercase(), value.to_string()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, TEST_CONFIG};

    fn names() -> Names {
        let cfg = Config::parse(TEST_CONFIG, "test").unwrap();
        Names {
            people: vec![("cy".into(), "cy".into(), "Cy".into())],
            sessions: vec![("sora".into(), "522a6d20-b0f6".into())],
            repos: Repos::new(&cfg),
            keys: ItemKeys::new(["ITEM"]),
            work_prefix: "ITEM".into(),
        }
    }

    fn now() -> Ts {
        "2026-11-07T10:00:00.000Z".parse().unwrap()
    }

    #[test]
    fn ids_jump() {
        let n = names();
        for (q, want) in [
            ("ITEM-35", "ITEM-35"),
            ("item 35", "ITEM-35"),
            ("item35", "ITEM-35"),
            ("D-60", "D-60"),
            ("m-46735", "M-46735"),
            ("MK-35", "MK-35"),
            ("REL-7", "REL-7"),
            ("domains#832", "acme-domains#832"),
            ("https://github.com/acme/acme-landing/pull/113", "acme-landing#113"),
            ("b3fa61a", "b3fa61a"),
            ("Sora", "522a6d20-b0f6"),
        ] {
            assert_eq!(parse(q, now(), &n).jump.as_deref(), Some(want), "{q}");
        }
        assert_eq!(parse("deadbeefcafe", now(), &n).jump, None, "no digit: a word");
        assert_eq!(parse("tld scope", now(), &n).jump, None);
    }

    /// Inside a longer query an id typed without its dash needs three digits; `m1`, `m2`, `d2` stay words.
    #[test]
    fn short_dashless_tokens_inside_a_query_stay_words() {
        let n = names();
        let p = parse("m1 or m2 build speed", now(), &n);
        assert!(p.ids.is_empty(), "{:?}", p.ids);
        assert!(p.terms.contains(&"m1".to_string()) && p.terms.contains(&"m2".to_string()), "{:?}", p.terms);
        assert!(parse("d2 audit", now(), &n).ids.is_empty());
        assert_eq!(parse("rel7 notes", now(), &n).ids, ["REL-7"], "release and mistake numbers are small");
        assert!(parse("m1 \"build speed\"", now(), &n).ids.is_empty(), "a phrase makes it a longer query too");
        assert_eq!(parse("why d535 waits", now(), &n).ids, ["D-535"]);
        assert_eq!(parse("m46735 reply", now(), &n).ids, ["M-46735"]);
        assert_eq!(parse("D-2 audit", now(), &n).ids, ["D-2"], "with the dash it is the decision");
        assert_eq!(parse("d2", now(), &n).jump.as_deref(), Some("D-2"), "alone it still opens the decision");
    }

    /// A bare number names the decision, else the item, and is also a word for the text holding it.
    #[test]
    fn a_bare_number_is_an_id_and_a_word() {
        let p = parse("0404", now(), &names());
        assert_eq!((p.jump.as_deref(), p.alt_jump.as_deref()), (Some("D-404"), Some("ITEM-404")));
        assert_eq!(p.terms, ["0404"]);
        assert_eq!(parse("2026", now(), &names()).terms, ["2026"]);
    }

    #[test]
    fn words_quotes_filters_and_chips() {
        let n = names();
        let p = parse("what did cy say about dnssec yesterday", now(), &n);
        assert_eq!(p.terms, ["dnssec"]);
        assert_eq!(p.by, ["cy"]);
        assert_eq!(p.since.unwrap().to_string(), "2026-11-06T00:00:00.000Z");
        let kinds: Vec<(&str, bool)> = p.chips.iter().map(|c| (c.kind, c.auto)).collect();
        assert_eq!(kinds, [("by", true), ("since", true)]);

        let p = parse("\"PerSubscriptionPerHourLimitExceeded\" type:items repo:domains since:7d", now(), &n);
        assert_eq!(p.phrases, [vec!["persubscriptionperhourlimitexceeded".to_string()]]);
        assert!(p.terms.is_empty());
        assert!(p.kinds.contains(&"handoff".to_string()));
        assert_eq!(p.repo.as_deref(), Some("acme-domains"));
        assert_eq!(p.since.unwrap().to_string(), "2026-10-31T10:00:00.000Z");
        assert_eq!(p.fts().unwrap(), "\"persubscriptionperhourlimitexceeded\"");

        let p = parse("ITEM-35 handoff on landing", now(), &n);
        assert_eq!(
            (p.ids.as_slice(), p.terms.as_slice()),
            (&["ITEM-35".to_string()][..], &["handoff".to_string(), "on".into(), "land".into()][..])
        );
        assert_eq!(p.fts().unwrap(), "\"handoff\"* AND \"on\" AND \"land\"*");
        assert_eq!(parse("yesterday", now(), &n).terms, ["yesterday"], "alone, a time word is a word");
        assert_eq!(
            parse("releases crashed building policies pass rises", now(), &n).terms,
            ["release", "crash", "build", "polic", "pass", "rise"]
        );
        assert_eq!(parse("thursday notes", now(), &n).since.unwrap().to_string(), "2026-11-05T00:00:00.000Z");
        assert_eq!(parse("saturday notes", now(), &n).since.unwrap().to_string(), "2026-11-07T00:00:00.000Z");
    }
}
