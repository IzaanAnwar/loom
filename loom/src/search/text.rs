//! Words, chunks, refs and snippets. Words follow FTS5's `unicode61` tokenizer (letters and digits; everything else
//! separates), case-folded, so the bold in a snippet is the query's own rule.

use std::collections::BTreeSet;

use crate::domain::item_key::ItemKeys;

pub const CHUNK_TARGET: usize = 800;
const CHUNK_MAX: usize = 1100;
pub const SNIPPET_MAX: usize = 240;

/// Case-folded words with their byte ranges.
pub fn words(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            out.push((s, i, fold(&text[s..i])));
        }
    }
    if let Some(s) = start {
        out.push((s, text.len(), fold(&text[s..])));
    }
    out
}

pub fn fold(w: &str) -> String {
    w.chars().flat_map(char::to_lowercase).map(strip_accent).collect()
}

/// The common Latin accents `remove_diacritics` folds; others stay as they are.
fn strip_accent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    }
}

/// A query term matches a word as FTS does here: a prefix when the term has 3+ characters, else the whole word.
pub fn term_matches(term: &str, word: &str) -> bool {
    if term.chars().count() >= 3 { word.starts_with(term) } else { word == term }
}

/// Byte ranges into `text` of about `CHUNK_TARGET` bytes: split on headings, blank lines and list items, long
/// paragraphs on sentences, each chunk after the first starting with the previous one's last sentence.
pub fn chunks(text: &str) -> Vec<(usize, usize)> {
    let units = units(text);
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut cur: Option<(usize, usize)> = None;
    for (s, e) in units {
        match cur {
            Some((cs, ce)) if e - cs <= CHUNK_TARGET || ce - cs < CHUNK_TARGET / 4 => cur = Some((cs, e)),
            Some((cs, ce)) => {
                out.push((cs, ce));
                let overlap = last_sentence(text, cs, ce).filter(|&o| ce - o <= CHUNK_TARGET / 4 && o > cs);
                cur = Some((overlap.unwrap_or(s), e));
            }
            None => cur = Some((s, e)),
        }
    }
    if let Some(c) = cur {
        out.push(c);
    }
    out.into_iter().flat_map(|(s, e)| hard_split(text, s, e)).filter(|&(s, e)| !text[s..e].trim().is_empty()).collect()
}

/// Paragraphs, headings and list items, then sentences of the long ones.
fn units(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut off = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        let opens = t.starts_with('#') || t.starts_with("- ") || t.starts_with("* ") || t.starts_with("| ") || {
            let digits = t.chars().take_while(char::is_ascii_digit).count();
            digits > 0 && t[digits..].starts_with(". ")
        };
        let blank = t.trim().is_empty();
        if let Some(s) = start
            && (blank || opens)
        {
            out.push((s, off));
            start = None;
        }
        if !blank && start.is_none() {
            start = Some(off);
        }
        off += line.len();
    }
    if let Some(s) = start {
        out.push((s, text.len()));
    }
    out.into_iter().flat_map(|(s, e)| if e - s > CHUNK_TARGET { sentences(text, s, e) } else { vec![(s, e)] }).collect()
}

fn sentences(text: &str, s: usize, e: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = s;
    let bytes = text.as_bytes();
    let mut i = s;
    while i + 1 < e {
        if matches!(bytes[i], b'.' | b'?' | b'!') && matches!(bytes[i + 1], b' ' | b'\n') && i + 1 - start > 40 {
            out.push((start, i + 1));
            start = i + 1;
        }
        i += 1;
    }
    if start < e {
        out.push((start, e));
    }
    out
}

fn last_sentence(text: &str, s: usize, e: usize) -> Option<usize> {
    let slice = text[s..e].trim_end();
    let body = slice.char_indices().last().map(|(i, _)| &slice[..i]).unwrap_or("");
    let cut = body.rfind(['.', '?', '!'])?;
    Some(s + cut + 1)
}

fn hard_split(text: &str, s: usize, e: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = s;
    while e - start > CHUNK_MAX {
        let mut cut = start + CHUNK_TARGET;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        if let Some(sp) = text[start..cut].rfind(char::is_whitespace).filter(|&p| p > CHUNK_TARGET / 2) {
            cut = start + sp;
        }
        out.push((start, cut));
        start = cut;
    }
    out.push((start, e));
    out
}

/// The ids a text names: items (`ITEM-n`, or `ITEM n` with an item key), `D-n`, `M-n`, `MK-n`, `REL-n`, `repo#n` and
/// PR URLs (as `repo#n`), ids in their key's spelling and lower-case repo names.
pub fn refs(text: &str, keys: &ItemKeys) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let others = ItemKeys::new(["D", "M", "MK", "REL"]);
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let boundary = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'-' || b[i - 1] == b'_');
        if boundary && b[i].is_ascii_alphabetic() {
            let spaced = spaced_id(&text[i..], keys);
            let found = keys.id_at(&text[i..]).or_else(|| others.id_at(&text[i..]));
            if let Some((id, len)) = found.or(spaced)
                && b.get(i + len) != Some(&b'-')
            {
                out.insert(id);
                i += len;
                continue;
            }
        }
        i += 1;
    }
    for (repo, n) in repo_numbers(text) {
        out.insert(format!("{repo}#{n}"));
    }
    out
}

/// An item id written with a space (`item 12`), and the bytes it takes.
fn spaced_id(s: &str, keys: &ItemKeys) -> Option<(String, usize)> {
    let (word, rest) = s.split_once(' ')?;
    let key = keys.canonical(word)?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let end = word.len() + 1 + digits;
    (digits > 0 && !s.as_bytes().get(end).is_some_and(u8::is_ascii_alphanumeric))
        .then(|| (format!("{key}-{}", &rest[..digits]), end))
}

/// `repo#n` and `github.com/<owner>/<repo>/pull/<n>`, as (repo, n): the repo as written.
pub fn repo_numbers(text: &str) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    for (at, _) in text.match_indices('#') {
        let before = &text[..at];
        let name_start = before
            .char_indices()
            .rev()
            .find(|&(_, c)| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' || c == '/'))
            .map(|(p, c)| p + c.len_utf8())
            .unwrap_or(0);
        let name = before[name_start..].rsplit('/').next().unwrap_or("");
        let digits: String = text[at + 1..].chars().take_while(char::is_ascii_digit).collect();
        if name.len() >= 2
            && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && let Ok(n) = digits.parse()
        {
            out.push((name.to_ascii_lowercase(), n));
        }
    }
    for (at, _) in text.match_indices("github.com/") {
        let rest = &text[at + "github.com/".len()..];
        let parts: Vec<&str> = rest.splitn(5, '/').collect();
        if parts.len() >= 4 && (parts[2] == "pull" || parts[2] == "issues") {
            let digits: String = parts[3].chars().take_while(char::is_ascii_digit).collect();
            if let Ok(n) = digits.parse() {
                out.push((parts[1].to_ascii_lowercase(), n));
            }
        }
    }
    out
}

/// A window of `text` around the first word a term matches (the start when none does), at most `SNIPPET_MAX`
/// characters, with the matched words as char ranges `[from, len]` into the snippet.
pub fn snippet(text: &str, terms: &[String], phrases: &[Vec<String>]) -> (String, Vec<[usize; 2]>) {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let ws = words(&flat);
    let hit = |w: &str| terms.iter().any(|t| term_matches(t, w)) || phrases.iter().flatten().any(|t| t == w);
    let first = ws.iter().find(|(_, _, w)| hit(w)).map(|(s, _, _)| *s).unwrap_or(0);
    let mut start = first.saturating_sub(70);
    while !flat.is_char_boundary(start) {
        start -= 1;
    }
    if start > 0 {
        start = flat[start..first].find(' ').map(|p| start + p + 1).filter(|&p| p <= first).unwrap_or(start);
    }
    let room = SNIPPET_MAX - if start > 0 { 1 } else { 0 };
    let mut end = start;
    for (n, (i, _)) in flat[start..].char_indices().enumerate() {
        if n >= room {
            break;
        }
        end = start + i;
    }
    end = if flat[start..].chars().count() <= room { flat.len() } else { end };
    let truncated = end < flat.len();
    let mut body = flat[start..end].to_string();
    if truncated {
        if let Some(sp) = body.rfind(' ').filter(|&p| p > body.len() / 2) {
            body.truncate(sp);
        }
        while body.chars().count() > SNIPPET_MAX - 2 {
            body.pop();
        }
    }
    let lead = if start > 0 { "…" } else { "" };
    let out = format!("{lead}{body}{}", if truncated { "…" } else { "" });
    let marks = words(&out)
        .into_iter()
        .filter(|(_, _, w)| hit(w))
        .map(|(s, e, _)| [out[..s].chars().count(), out[s..e].chars().count()])
        .collect();
    (out, marks)
}

/// Edit distance with two neighbours swapped counted as one edit (`deplyo`, `deploy`), stopping early past `max`.
pub fn distance(a: &str, b: &str, max: usize) -> Option<usize> {
    if a.is_ascii() && b.is_ascii() {
        return osa(a.as_bytes(), b.as_bytes(), max);
    }
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    osa(&a, &b, max)
}

/// `distance` over any symbols; its three rows live on the stack for a word under 32 symbols, as a typo check runs
/// it over every candidate word.
fn osa<T: PartialEq>(a: &[T], b: &[T], max: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    const STACK: usize = 32;
    let w = b.len() + 1;
    let mut stack = [0usize; 3 * STACK];
    let mut heap;
    let rows: &mut [usize] = if w <= STACK {
        &mut stack[..3 * w]
    } else {
        heap = vec![0; 3 * w];
        &mut heap
    };
    // The row before last, the last and the current one, rotated.
    let (mut bo, mut po, mut co) = (0, w, 2 * w);
    for j in 0..w {
        rows[po + j] = j;
    }
    for i in 0..a.len() {
        rows[co] = i + 1;
        let mut low = rows[co];
        for j in 0..b.len() {
            let mut d = (rows[po + j] + usize::from(a[i] != b[j])).min(rows[po + j + 1] + 1).min(rows[co + j] + 1);
            if i > 0 && j > 0 && a[i] == b[j - 1] && a[i - 1] == b[j] {
                d = d.min(rows[bo + j - 1] + 1);
            }
            rows[co + j + 1] = d;
            low = low.min(d);
        }
        if low > max {
            return None;
        }
        (bo, po, co) = (po, co, bo);
    }
    Some(rows[po + b.len()]).filter(|&d| d <= max)
}

/// The first `cap` bytes of `text` at a char boundary.
pub fn clip(text: &str, cap: usize) -> &str {
    if text.len() <= cap {
        return text;
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_fold_case_and_split_like_unicode61() {
        let w: Vec<String> = words("ITEM-158: Café tld_scope").into_iter().map(|(_, _, w)| w).collect();
        assert_eq!(w, ["item", "158", "cafe", "tld", "scope"]);
        assert!(term_matches("scop", "scope") && !term_matches("sc", "scope") && term_matches("sc", "sc"));
    }

    #[test]
    fn chunks_cover_the_text_near_the_target() {
        let para = "This is a sentence about TLD scope and sales. ".repeat(12);
        let text = format!("# Title\n\n{para}\n\n- one\n- two\n\n{para}\n\n{para}");
        let cs = chunks(&text);
        assert!(cs.len() >= 3, "{cs:?}");
        assert!(cs.iter().all(|&(s, e)| e - s <= CHUNK_MAX && text.is_char_boundary(s) && text.is_char_boundary(e)));
        assert_eq!(cs[0].0, 0);
        assert_eq!(cs.last().unwrap().1, text.len());
        assert_eq!(chunks("ok"), vec![(0, 2)]);
        assert!(chunks("  \n\n ").is_empty());
        let emoji = format!("{}🙏 {}", "a. ".repeat(130), "b. ".repeat(300));
        assert!(chunks(&emoji).iter().all(|&(s, e)| emoji.is_char_boundary(s) && emoji.is_char_boundary(e)));
        let long = "é".repeat(3000);
        assert!(chunks(&long).iter().all(|&(s, e)| long.is_char_boundary(s) && long.is_char_boundary(e)));
    }

    #[test]
    fn refs_find_ids_and_prs() {
        let r = refs(
            "see–ITEM-35, item 36, D-60 and M-46735; MK-9 REL-7 domains#832 and \
             https://github.com/acme/acme-landing/pull/113 not ABCER-1 or ITEM-1x",
            &ItemKeys::new(["ITEM"]),
        );
        let want = ["D-60", "ITEM-35", "ITEM-36", "M-46735", "MK-9", "REL-7", "acme-landing#113", "domains#832"];
        assert_eq!(r.into_iter().collect::<Vec<_>>(), want);
    }

    #[test]
    fn snippets_open_on_the_match() {
        let text = format!(
            "{} the rate limit hit PerSubscriptionPerHourLimitExceeded today {}",
            "x ".repeat(200),
            "y ".repeat(200)
        );
        let (s, marks) = snippet(&text, &["limit".into()], &[]);
        assert!(s.starts_with('…') && s.ends_with('…') && s.chars().count() <= SNIPPET_MAX, "{s}");
        let marked: Vec<String> = marks.iter().map(|[f, l]| s.chars().skip(*f).take(*l).collect()).collect();
        assert_eq!(marked, ["limit"]);
        let (s, marks) = snippet("short text", &["nothing".into()], &[]);
        assert_eq!((s.as_str(), marks.len()), ("short text", 0));
    }

    #[test]
    fn distance_is_bounded() {
        assert_eq!(distance("phsing", "phishing", 2), Some(2));
        assert_eq!(distance("secuity", "security", 2), Some(1));
        assert_eq!(distance("abc", "xyzuvw", 2), None);
        assert_eq!(distance("deplyo", "deploy", 2), Some(1), "a swapped pair is one edit");
        assert_eq!(distance("ab", "ba", 1), Some(1));
    }
}
