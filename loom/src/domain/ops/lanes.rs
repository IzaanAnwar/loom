//! `work decompose --suggest`: parallel lanes from file ownership in git history. Builders in parallel
//! collide on files, so a split is judged by the files each part touches: a plan's items name theirs (`paths`), or
//! the item's own text does (paths it names, words in file names); files that changed together in history stay in
//! one lane, and lanes that share a file, or whose files changed together, are flagged with the order to run them.
//! Read-only: it prints a plan to edit and `--propose`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::domain::input::{PlanFile, PlanFileItem};
use crate::domain::item_key::ItemKeys;
use crate::gh::glob::glob_match;

/// Two files are one lane once they changed together in this many commits.
const TOGETHER: usize = 2;
/// At most this many files inferred from an item's words.
const INFERRED: usize = 40;
/// More lanes than this is a split nobody runs; the smallest merge into the last.
const LANES_MAX: usize = 5;
/// Files listed per lane in the output (its globs cover the rest).
const FILES_SHOWN: usize = 12;
/// Generated or recorded files that say nothing about who owns what.
const NOISE: &[&str] = &[
    "**/testdata/**",
    "**/fixtures/**",
    "**/__snapshots__/**",
    "**/*.snap",
    "**/*.lock",
    "**/pnpm-lock.yaml",
    "**/package-lock.json",
    "**/go.sum",
    "**/*.min.js",
    "**/dist/**",
];

fn noise(f: &str) -> bool {
    NOISE.iter().any(|g| glob_match(g, f))
}
const FILLER: &[&str] = &[
    "the", "and", "for", "with", "from", "into", "that", "this", "when", "then", "than", "each", "every", "make",
    "should", "would", "work", "item", "loom", "page", "test", "tests", "file", "files", "code", "fix", "add",
];

/// One commit: its subject and the files it changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commit {
    pub subject: String,
    pub author: String,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Lane {
    pub key: String,
    pub title: String,
    pub files: Vec<String>,
    /// The globs a plan item for it would carry.
    pub paths: Vec<String>,
    /// Who changed its files most in the history read, most first.
    pub owners: Vec<String>,
    /// Items whose commits changed its files (`ITEM-n` in their subjects), newest first.
    pub items: Vec<String>,
    /// Open branches already changing its files.
    pub open: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Shared {
    pub a: String,
    pub b: String,
    pub files: Vec<String>,
    /// "run b after a (blocked_by), or merge them".
    pub advice: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Suggestion {
    pub work_id: String,
    pub repo: Option<String>,
    pub lanes: Vec<Lane>,
    /// Lanes that change the same file.
    pub shared: Vec<Shared>,
    /// Lanes whose files changed together in history without sharing one.
    pub coupled: Vec<Shared>,
    pub commits_read: usize,
    /// Where the lanes came from: the item's children, the files its PRs change, or its words.
    pub from: String,
    /// Builder slots free now, and whether the lanes fit them.
    pub free_slots: Option<u32>,
    pub fits: Option<String>,
    /// A plan.toml to edit and pass to `--propose`.
    pub plan: String,
}

/// What the suggestion reads.
pub struct Input<'a> {
    pub work_id: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub repo: Option<&'a str>,
    pub keys: &'a ItemKeys,
    /// Every tracked file of the repo.
    pub tree: &'a [String],
    /// Newest first.
    pub history: &'a [Commit],
    pub plan: Option<&'a PlanFile>,
    /// Open branches with the files they change: (label, files).
    pub open: &'a [(String, BTreeSet<String>)],
    /// The item's open children: (id, title, the files their PRs change).
    pub children: &'a [(String, String, Vec<String>)],
    /// The files the item's own PRs change.
    pub branch_files: &'a [String],
    pub free_slots: Option<u32>,
}

fn words(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.len() >= 4 && !FILLER.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()))
        .collect()
}

fn path_words(p: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for part in p.split(|c: char| !c.is_alphanumeric()) {
        let mut cur = String::new();
        for c in part.chars() {
            if c.is_uppercase() && !cur.is_empty() {
                out.insert(std::mem::take(&mut cur).to_lowercase());
            }
            cur.push(c);
        }
        if !cur.is_empty() {
            out.insert(cur.to_lowercase());
        }
    }
    out
}

/// Files of `tree` the text names outright, then those whose path words share the most with the text's words,
/// changed most often first, then the files that changed together with those.
fn named_files(text: &str, tree: &[String], churn: &BTreeMap<&str, usize>, history: &[Commit]) -> Vec<String> {
    let mut out: Vec<String> = tree.iter().filter(|f| f.contains('/') && text.contains(f.as_str())).cloned().collect();
    let ws = words(text);
    let mut scored: Vec<(usize, usize, &String)> = tree
        .iter()
        .filter(|f| !out.contains(f))
        .map(|f| (path_words(f).intersection(&ws).count(), churn.get(f.as_str()).copied().unwrap_or(0), f))
        .filter(|(n, _, _)| *n >= 2 || (*n == 1 && ws.len() <= 3))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(b.2)));
    out.extend(scored.into_iter().take(INFERRED).map(|(_, _, f)| f.clone()));
    let seeds = out.clone();
    for f in tree.iter().filter(|f| !seeds.contains(f)) {
        if out.len() < INFERRED && seeds.iter().any(|s| together(history, s, f) >= TOGETHER) {
            out.push(f.clone());
        }
    }
    out
}

fn together(history: &[Commit], a: &str, b: &str) -> usize {
    history.iter().filter(|c| c.files.iter().any(|f| f == a) && c.files.iter().any(|f| f == b)).count()
}

/// Files grouped by co-change: one group per connected set.
fn clusters(files: &[String], history: &[Commit]) -> Vec<Vec<String>> {
    let mut parent: Vec<usize> = (0..files.len()).collect();
    fn find(p: &mut [usize], i: usize) -> usize {
        let mut i = i;
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for i in 0..files.len() {
        for j in i + 1..files.len() {
            if together(history, &files[i], &files[j]) >= TOGETHER {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for (i, f) in files.iter().enumerate() {
        let root = find(&mut parent, i);
        groups.entry(root).or_default().push(f.clone());
    }
    let mut by_dir: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut out = Vec::new();
    for g in groups.into_values() {
        if g.len() == 1 {
            by_dir.entry(dir(&g[0])).or_default().extend(g);
        } else {
            out.push(g);
        }
    }
    out.extend(by_dir.into_values());
    out.iter_mut().for_each(|g| g.sort());
    out.sort();
    out
}

fn dir(f: &str) -> String {
    f.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default()
}

/// The shortest set of directory globs covering `files`.
fn globs(files: &[String]) -> Vec<String> {
    let dirs: BTreeSet<String> = files.iter().map(|f| dir(f)).collect();
    let mut out: Vec<String> = Vec::new();
    for d in dirs {
        if out.iter().any(|g| d.starts_with(g.trim_end_matches("/**")) && g.ends_with("/**")) {
            continue;
        }
        out.push(if d.is_empty() { "*".to_string() } else { format!("{d}/**") });
    }
    out
}

fn common_dir(files: &[String]) -> String {
    let mut parts: Option<Vec<&str>> = None;
    for f in files {
        let p: Vec<&str> = f.split('/').collect();
        let p = &p[..p.len().saturating_sub(1)];
        parts = Some(match parts {
            None => p.to_vec(),
            Some(cur) => cur.iter().zip(p).take_while(|(a, b)| a == b).map(|(a, _)| *a).collect(),
        });
    }
    let d = parts.unwrap_or_default().join("/");
    if d.is_empty() { files.first().map(|f| dir(f)).unwrap_or_default() } else { d }
}

fn ownership(files: &[String], history: &[Commit], keys: &ItemKeys) -> (Vec<String>, Vec<String>) {
    let mut authors: BTreeMap<String, usize> = BTreeMap::new();
    let mut items: Vec<String> = Vec::new();
    for c in history.iter().filter(|c| c.files.iter().any(|f| files.contains(f))) {
        *authors.entry(c.author.clone()).or_default() += 1;
        for id in crate::gh::link::work_from_title(&c.subject, keys) {
            if !items.contains(&id) {
                items.push(id);
            }
        }
    }
    let mut by: Vec<(String, usize)> = authors.into_iter().collect();
    by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    (by.into_iter().take(3).map(|(a, _)| a).collect(), items.into_iter().take(5).collect())
}

pub fn suggest(i: &Input) -> Suggestion {
    let mut churn: BTreeMap<&str, usize> = BTreeMap::new();
    for c in i.history {
        for f in &c.files {
            *churn.entry(f.as_str()).or_default() += 1;
        }
    }
    let raw: Vec<(String, String, Vec<String>, Vec<String>)> = match i.plan {
        Some(plan) => plan
            .items
            .iter()
            .map(|it: &PlanFileItem| {
                let files: Vec<String> = if it.paths.is_empty() {
                    named_files(&format!("{} {}", it.title, it.body), i.tree, &churn, i.history)
                } else {
                    i.tree.iter().filter(|f| it.paths.iter().any(|g| glob_match(g, f))).cloned().collect()
                };
                let paths = if it.paths.is_empty() { globs(&files) } else { it.paths.clone() };
                (it.key.clone(), it.title.clone(), files, paths)
            })
            .collect(),
        None if !i.children.is_empty() => i
            .children
            .iter()
            .map(|(id, title, files)| {
                let files: Vec<String> = match files.is_empty() {
                    true => named_files(title, i.tree, &churn, i.history),
                    false => files.clone(),
                };
                let files: Vec<String> = files.into_iter().filter(|f| !noise(f)).collect();
                (id.clone(), title.clone(), files.clone(), globs(&files))
            })
            .collect(),
        None => {
            let files: Vec<String> = match i.branch_files.is_empty() {
                true => named_files(&format!("{} {}", i.title, i.body), i.tree, &churn, i.history),
                false => i.branch_files.to_vec(),
            };
            let files: Vec<String> = files.into_iter().filter(|f| !noise(f)).collect();
            clusters(&files, i.history)
                .into_iter()
                .enumerate()
                .map(|(n, g)| {
                    let title = format!("{}: {}", i.title, common_dir(&g));
                    let paths = globs(&g);
                    (format!("lane-{}", n + 1), title, g, paths)
                })
                .collect()
        }
    };
    let raw = capped(raw, i.title);
    let lanes: Vec<Lane> = raw
        .into_iter()
        .map(|(key, title, files, paths)| {
            let (owners, items) = ownership(&files, i.history, i.keys);
            let open =
                i.open.iter().filter(|(_, fs)| files.iter().any(|f| fs.contains(f))).map(|(l, _)| l.clone()).collect();
            Lane { key, title, files, paths, owners, items, open }
        })
        .collect();
    let mut shared = Vec::new();
    let mut coupled = Vec::new();
    for (x, a) in lanes.iter().enumerate() {
        for b in &lanes[x + 1..] {
            let both: Vec<String> = a.files.iter().filter(|f| b.files.contains(f)).cloned().collect();
            if !both.is_empty() {
                let advice = format!("run {} after {} (blocked_by), or make them one lane", b.key, a.key);
                shared.push(Shared { a: a.key.clone(), b: b.key.clone(), files: both, advice });
                continue;
            }
            let pairs: Vec<String> = a
                .files
                .iter()
                .flat_map(|fa| {
                    b.files
                        .iter()
                        .filter(move |fb| together(i.history, fa, fb) >= 1)
                        .map(move |fb| format!("{fa} + {fb}"))
                })
                .take(3)
                .collect();
            if !pairs.is_empty() {
                let advice = format!("{} and {} changed together before: agree the interface first", a.key, b.key);
                coupled.push(Shared { a: a.key.clone(), b: b.key.clone(), files: pairs, advice });
            }
        }
    }
    let plan = plan_text(i, &lanes, &shared);
    let from = match (i.plan.is_some(), !i.children.is_empty(), !i.branch_files.is_empty()) {
        (true, _, _) => "the plan's items",
        (_, true, _) => "its children",
        (_, _, true) => "the files its PRs change",
        _ => "the files its title and body name",
    };
    let fits = i.free_slots.map(|free| {
        let n = lanes.len() as u32;
        let after = shared.len() as u32;
        let parallel = n.saturating_sub(after);
        match parallel <= free {
            true => format!("{n} lanes, {parallel} at once: they fit the {free} free builder slots now"),
            false => {
                format!("{n} lanes, {parallel} at once: {free} builder slots are free, so {} wait", parallel - free)
            }
        }
    });
    let mut lanes = lanes;
    for l in &mut lanes {
        l.files.truncate(FILES_SHOWN);
    }
    Suggestion {
        work_id: i.work_id.to_string(),
        repo: i.repo.map(str::to_string),
        lanes,
        shared,
        coupled,
        commits_read: i.history.len(),
        from: from.to_string(),
        free_slots: i.free_slots,
        fits,
        plan,
    }
}

type RawLane = (String, String, Vec<String>, Vec<String>);

/// At most `LANES_MAX` lanes: the largest stay, the rest join one lane.
fn capped(mut raw: Vec<RawLane>, title: &str) -> Vec<RawLane> {
    raw.retain(|(_, _, files, paths)| !files.is_empty() || !paths.is_empty());
    if raw.len() <= LANES_MAX {
        return raw;
    }
    raw.sort_by_key(|(_, _, files, _)| std::cmp::Reverse(files.len()));
    let rest = raw.split_off(LANES_MAX - 1);
    let mut files: Vec<String> = rest.iter().flat_map(|r| r.2.clone()).collect();
    files.sort();
    files.dedup();
    let paths = globs(&files);
    raw.push((format!("lane-{LANES_MAX}"), format!("{title}: the rest"), files, paths));
    raw
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn plan_text(i: &Input, lanes: &[Lane], shared: &[Shared]) -> String {
    let mut out = String::new();
    for l in lanes {
        let original = i.plan.and_then(|p| p.items.iter().find(|it| it.key == l.key));
        let mut blocked: Vec<String> = original.map(|o| o.blocked_by.clone()).unwrap_or_default();
        for s in shared.iter().filter(|s| s.b == l.key) {
            if !blocked.contains(&s.a) {
                blocked.push(s.a.clone());
            }
        }
        out.push_str("[[item]]\n");
        out.push_str(&format!("key = {}\ntitle = {}\n", quote(&l.key), quote(&l.title)));
        if let Some(r) = original.and_then(|o| o.repo.as_deref()).or(i.repo) {
            out.push_str(&format!("repo = {}\n", quote(r)));
        }
        let ty = original.and_then(|o| o.kind).map_or("feature".to_string(), |k| k.to_string());
        out.push_str(&format!("type = {}\n", quote(&ty)));
        let list = |v: &[String]| v.iter().map(|x| quote(x)).collect::<Vec<_>>().join(", ");
        out.push_str(&format!("paths = [{}]\n", list(&l.paths)));
        if !blocked.is_empty() {
            out.push_str(&format!("blocked_by = [{}]\n", list(&blocked)));
        }
        let proofs = original.map(|o| o.proofs.clone()).unwrap_or_default();
        out.push_str(&format!("proofs = [{}]\n\n", list(&proofs)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn c(subject: &str, files: &[&str]) -> Commit {
        Commit { subject: subject.into(), author: "owner".into(), files: s(files) }
    }

    #[test]
    fn lanes_from_co_change_and_shared_files_flagged() {
        let tree = s(&[
            "web/src/routes/search/ResultTabs.svelte",
            "web/src/routes/search/SearchPage.svelte",
            "loom/src/search/query.rs",
            "loom/src/search/engine.rs",
            "loom/src/domain/ops/claim.rs",
        ]);
        let history = vec![
            c(
                "ITEM-158: search tabs",
                &["web/src/routes/search/ResultTabs.svelte", "web/src/routes/search/SearchPage.svelte"],
            ),
            c(
                "ITEM-159: tabs again",
                &["web/src/routes/search/ResultTabs.svelte", "web/src/routes/search/SearchPage.svelte"],
            ),
            c("ITEM-158: query", &["loom/src/search/query.rs", "loom/src/search/engine.rs"]),
            c("ITEM-160: query engine", &["loom/src/search/query.rs", "loom/src/search/engine.rs"]),
        ];
        let open =
            vec![("app#9 item-159-tabs".to_string(), ["web/src/routes/search/ResultTabs.svelte".to_string()].into())];
        let i = Input {
            work_id: "ITEM-300",
            title: "Search tabs and query engine",
            body: "",
            repo: Some("acme-engineering"),
            keys: &ItemKeys::new(["ITEM"]),
            tree: &tree,
            history: &history,
            plan: None,
            open: &open,
            children: &[],
            branch_files: &[],
            free_slots: None,
        };
        let got = suggest(&i);
        assert_eq!(got.lanes.len(), 2, "{:?}", got.lanes);
        assert!(got.lanes.iter().all(|l| l.files.len() == 2));
        let web = got.lanes.iter().find(|l| l.files[0].starts_with("web/")).unwrap();
        assert_eq!(web.paths, vec!["web/src/routes/search/**"]);
        assert_eq!(web.items, vec!["ITEM-158", "ITEM-159"]);
        assert_eq!(web.open, vec!["app#9 item-159-tabs"]);
        assert!(got.shared.is_empty() && got.coupled.is_empty());
        assert!(got.plan.contains("paths = [\"web/src/routes/search/**\"]"), "{}", got.plan);

        let plan: PlanFile = toml::from_str(
            "[[item]]\nkey = \"tabs\"\ntitle = \"Tabs\"\npaths = [\"web/**\"]\n\n[[item]]\nkey = \"page\"\ntitle = \"Page\"\npaths = [\"web/src/routes/search/SearchPage.svelte\", \"loom/src/search/**\"]\n",
        )
        .unwrap();
        let got = suggest(&Input { plan: Some(&plan), ..i });
        assert_eq!(got.shared.len(), 1);
        assert_eq!(got.shared[0].files, vec!["web/src/routes/search/SearchPage.svelte"]);
        assert!(got.plan.contains("key = \"page\"\ntitle = \"Page\"\nrepo = \"acme-engineering\"\ntype = \"feature\"\npaths = [\"web/src/routes/search/SearchPage.svelte\", \"loom/src/search/**\"]\nblocked_by = [\"tabs\"]"), "{}", got.plan);
        let reparsed: PlanFile = toml::from_str(&got.plan).unwrap();
        assert_eq!(reparsed.items.len(), 2, "the printed plan parses");
    }

    #[test]
    fn coupled_lanes_without_a_shared_file() {
        let tree = s(&["a/x.rs", "b/y.rs"]);
        let history = vec![c("one", &["a/x.rs", "b/y.rs"])];
        let plan: PlanFile =
            toml::from_str("[[item]]\nkey = \"a\"\ntitle = \"A\"\npaths = [\"a/**\"]\n[[item]]\nkey = \"b\"\ntitle = \"B\"\npaths = [\"b/**\"]\n").unwrap();
        let i = Input {
            work_id: "ITEM-1",
            title: "t",
            body: "",
            repo: None,
            keys: &ItemKeys::new(["ITEM"]),
            tree: &tree,
            history: &history,
            plan: Some(&plan),
            open: &[],
            children: &[],
            branch_files: &[],
            free_slots: None,
        };
        let got = suggest(&i);
        assert!(got.shared.is_empty());
        assert_eq!(got.coupled[0].files, vec!["a/x.rs + b/y.rs"]);
    }

    #[test]
    fn lanes_come_from_children_capped_at_five_without_noise_and_say_if_they_fit() {
        let children: Vec<(String, String, Vec<String>)> = (1..=7)
            .map(|n| {
                let files = s(&[&format!("src/part{n}/a.rs"), &format!("src/part{n}/testdata/big.json")]);
                (format!("ITEM-{n}"), format!("Part {n}"), files)
            })
            .collect();
        let i = Input {
            work_id: "ITEM-100",
            title: "Epic",
            body: "",
            repo: None,
            keys: &ItemKeys::new(["ITEM"]),
            tree: &[],
            history: &[],
            plan: None,
            open: &[],
            children: &children,
            branch_files: &[],
            free_slots: Some(3),
        };
        let got = suggest(&i);
        assert_eq!(got.lanes.len(), LANES_MAX);
        assert_eq!(got.from, "its children");
        assert!(got.lanes.iter().all(|l| l.files.iter().all(|f| !f.contains("testdata"))), "{:?}", got.lanes);
        assert_eq!(got.lanes.last().unwrap().title, "Epic: the rest");
        assert_eq!(got.fits.as_deref(), Some("5 lanes, 5 at once: 3 builder slots are free, so 2 wait"));
        assert!(serde_json::to_string(&got).unwrap().len() < 2048);
    }
}
