use serde_json::json;

use crate::domain::event::ty;
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{PrQuery, Reader, Tx};

use super::{Ctx, emit, need_work, new_id};

const FIELDS: [&str; 6] = ["Revision", "Environment", "Checks", "Result", "Evidence", "Accepted by"];
const AUDIT_FIELDS: [&str; 7] = ["Revision", "Change", "Data read", "First minute", "Rollback", "Result", "Audited by"];
const E2E_FIELDS: [&str; 6] = ["Revision", "PR", "Image", "Specs", "Result", "Run"];

/// A qa_verified body must be a filled-in templates/verification.md (exit 3 with the reasons);
/// `ok: false` records verified QA that failed, which sends the item back to in_progress.
/// The merged PRs on `work_id` that must reach QA (`needs_qa_deploy`) and whose merge commit has no passing
/// qa_deploy evidence: QA can't be verified on a revision that never reached QA. A PR a release took to prod, whose
/// prod checks passed, is past QA.
fn undeployed_merges(r: &dyn crate::store::Reader, ctx: &Ctx, work_id: &str) -> Result<Vec<Undeployed>> {
    let evidence = r.evidence(work_id)?;
    let mut out = Vec::new();
    let q = crate::store::PrQuery {
        work_id: Some(work_id.to_string()),
        states: vec![PrState::Merged],
        ..Default::default()
    };
    for pr in r.prs(&q)? {
        let Some(sha) = pr.merge_sha.as_deref() else { continue };
        if !needs_qa_deploy(ctx.cfg, &pr) || has_qa_deploy(&evidence, sha) {
            continue;
        }
        match super::proof::carrier_known(r, ctx.cfg, &pr)? {
            Some(true) => {}
            known => out.push((pr, known.is_none())),
        }
    }
    if !out.is_empty() {
        let past = crate::domain::project::past_qa(r, ctx.cfg, &need_work(r, work_id)?)?;
        out.retain(|(pr, _)| !past.contains(&pr.url));
    }
    let why = |pr: &Pr| crate::gh::heads::PrCommits::of(r, ctx.cfg, pr).and_then(|c| c.why_own_tip_unknown());
    Ok(out
        .into_iter()
        .map(|(pr, unknown)| Undeployed {
            label: format!("{}#{}", pr.repo.rsplit('/').next().unwrap_or(&pr.repo), pr.number),
            unread: if unknown { why(&pr) } else { None },
        })
        .collect())
}

/// A merged PR with no passing QA deploy; `unread` says why GitHub's commits couldn't be read when they would have
/// told whether it only carries changes merged (and deployed) elsewhere.
struct Undeployed {
    label: String,
    unread: Option<String>,
}

/// Why qa_verified evidence was refused for `undeployed`: GitHub's commits unread, else no QA deploy.
fn undeployed_refusal(undeployed: &[Undeployed]) -> Error {
    let labels: Vec<&str> = undeployed.iter().map(|u| u.label.as_str()).collect();
    let unread: Vec<String> =
        undeployed.iter().filter_map(|u| u.unread.as_ref().map(|why| format!("{}: {why}", u.label))).collect();
    let msg = if unread.is_empty() {
        format!(
            "qa_verified evidence was not stored: no passing QA deploy yet for {} (loom records it from the deploy \
             workflow on the merge commit; run `loom sync gh` once it has passed)",
            labels.join(", ")
        )
    } else {
        format!(
            "qa_verified evidence was not stored: loom couldn't read GitHub's commits to tell whether {} only carries \
             changes deployed through another PR ({}), and it has no passing QA deploy of its own; try again once \
             GitHub can be read",
            labels.join(", "),
            unread.join("; ")
        )
    };
    Error::refused(msg).with_details(json!({"undeployed": labels, "unread": unread}))
}

/// Whether a merged `pr` must reach QA before QA verified: its repo deploys to QA (`[deploy.repos]`) and it
/// changes more than the repo's `[deploy.no_qa]` paths.
pub fn needs_qa_deploy(cfg: &crate::config::Config, pr: &Pr) -> bool {
    let key = cfg.gh.resolve(&pr.repo).map(|(k, _)| k);
    cfg.deploy.needs_qa(key.as_deref(), &pr.detail.files, pr.detail.changed_files)
}

/// Whether `evidence` has a passing qa_deploy for the merge commit `sha`.
pub fn has_qa_deploy(evidence: &[Evidence], sha: &str) -> bool {
    evidence.iter().any(|e| {
        e.kind == EvidenceKind::QaDeploy
            && e.ok
            && e.revision.as_deref().is_some_and(|rev| rev.len() >= 7 && (sha.starts_with(rev) || rev.starts_with(sha)))
    })
}

/// A merged PR newly linked to `to` brings the QA deploys its merge commit already has on the PR's other items
/// (LOOM-170): the deploy shipped every item the PR delivers, whichever was linked first.
pub fn share_qa_deploys(tx: &mut dyn Tx, ctx: &Ctx, pr: &Pr, to: &str) -> Result<Vec<String>> {
    let Some(merge) = pr.merge_sha.as_deref() else { return Ok(Vec::new()) };
    let mine = tx.evidence(to)?;
    let mut out = Vec::new();
    for other in pr.work_id.iter().chain(&pr.also_work).filter(|w| w.as_str() != to) {
        for e in tx.evidence(other)? {
            let rev = e.revision.clone().unwrap_or_default();
            let same = e.kind == EvidenceKind::QaDeploy && e.ok && has_qa_deploy(std::slice::from_ref(&e), merge);
            let held = mine.iter().any(|m| {
                m.kind == EvidenceKind::QaDeploy && m.reference == e.reference && m.revision.as_deref() == Some(&rev)
            });
            if !same || held || out.iter().any(|(r, f): &(Option<String>, String)| *r == e.reference && *f == rev) {
                continue;
            }
            let input = EvidenceAdd {
                work_id: to.to_string(),
                kind: EvidenceKind::QaDeploy,
                proof_n: None,
                revision: Some(rev.clone()),
                reference: e.reference.clone(),
                body_md: format!("{} (the QA deploy of {} on {other}, which {to} shares)", e.body_md.trim(), pr.url),
                ok: true,
                flags: vec![],
            };
            add(tx, ctx, &input)?;
            out.push((e.reference.clone(), rev));
        }
    }
    Ok(out.into_iter().map(|(_, r)| r).collect())
}

/// Reads, before the write, what adding `input` asks of GitHub's commits (a review's short ids, a QA verification's
/// carrier PRs): the write holds the lock and fetches nothing, so it then finds these answers. Only a speed-up: a
/// failure here leaves the write to refuse as it would.
pub fn warm(r: &dyn Reader, ctx: &Ctx, input: &EvidenceAdd) {
    match input.kind {
        EvidenceKind::Review => {
            let _ = short_review_ids(r, ctx.cfg, &input.work_id, input.reference.as_deref());
        }
        EvidenceKind::QaVerified if input.ok => {
            let _ = undeployed_merges(r, ctx, &input.work_id);
        }
        _ => {}
    }
}

/// What a passing review lacks that the merge gate requires of its body: while the first-principles rule is on for
/// its repo, a "First principles" section of its own words. Checked when it is recorded, so a review is refused then,
/// not at the merge.
pub fn review_lacks(
    r: &dyn Reader,
    cfg: &crate::config::Config,
    work: &Work,
    input: &EvidenceAdd,
) -> Result<Vec<String>> {
    use super::principles::{FIRST_PRINCIPLES, QUESTION, on, review_answers};
    if input.kind != EvidenceKind::Review || !input.ok {
        return Ok(Vec::new());
    }
    // The repos of the PRs it names, as the gate reads them; else its item's.
    let mut repos = Vec::new();
    for url in super::council::prs_in_ref(cfg, input.reference.as_deref()) {
        let known = r.pr(&url)?.map(|p| p.repo);
        repos.push(known.or_else(|| crate::gh::parse_pr_url(&url).ok().map(|(o, n, _)| format!("{o}/{n}"))));
    }
    if repos.is_empty() {
        repos.push(work.repo.clone());
    }
    let mut required = false;
    for repo in &repos {
        required |= on(r, cfg, FIRST_PRINCIPLES, repo.as_deref())?;
    }
    if !required || review_answers(&input.body_md) {
        return Ok(Vec::new());
    }
    Ok(vec![format!(
        "a \"First principles\" section (a `## First principles` heading or a `First principles:` line) that asks of the \
         change \"{QUESTION}\" and says what it settled for, in at least 12 words of its own"
    )])
}

pub fn add(tx: &mut dyn Tx, ctx: &Ctx, input: &EvidenceAdd) -> Result<Evidence> {
    let work = need_work(tx, &input.work_id)?;
    if let Some(n) = input.proof_n
        && !tx.proofs(&input.work_id)?.iter().any(|p| p.n == n)
    {
        return Err(Error::usage(format!("{} has no proof {n}", input.work_id)));
    }
    let flags = flags(&input.flags)?;
    let mut revision = input.revision.clone();
    if input.kind == EvidenceKind::DeployAudit {
        let problems = audit_problems(&input.body_md);
        if !problems.is_empty() {
            return Err(template_refusal("Deploy audit", "templates/deploy-audit.md", AUDIT_TEMPLATE, problems));
        }
        // Only a commit SHA names a revision ("abc123→v0.3.40" was stored as one); else the
        // template's own Revision line, which the template check already holds to a SHA.
        revision = revision.filter(|r| is_sha(&r.trim().to_ascii_lowercase())).or_else(|| revision_of(&input.body_md));
    }
    if input.kind == EvidenceKind::PreMergeE2e {
        let problems = e2e_problems(&input.body_md);
        if !problems.is_empty() {
            return Err(template_refusal("Pre-merge E2E", "templates/pre-merge-e2e.md", E2E_TEMPLATE, problems));
        }
        revision = revision.or_else(|| revision_of(&input.body_md));
    }
    if input.kind == EvidenceKind::Review {
        // Every part a review lacks is said now, at once, not one at a time at the merge.
        let mut lacks = Vec::new();
        if revision.is_none() {
            let annotated = annotated_heads(input.reference.as_deref());
            if annotated.is_empty() && input.ok {
                lacks.push(
                    "the head it read: --revision <sha>, or --ref <pr>@<sha> (each PR of several: \
                     `app#519@<sha> domains#847@<sha>`); loom never assumes the PR's current head"
                        .to_string(),
                );
            }
            if let [(_, sha)] = annotated.as_slice() {
                revision = Some(sha.clone());
            }
        }
        lacks.extend(review_lacks(&*tx, ctx.cfg, &work, input)?);
        if !lacks.is_empty() {
            return Err(Error::usage(format!("the review is not recorded. It needs {}", lacks.join("; and "))));
        }
    }
    if input.kind == EvidenceKind::Review {
        short_review_ids(&*tx, ctx.cfg, &input.work_id, input.reference.as_deref())?;
    }
    if input.kind == EvidenceKind::QaVerified {
        let problems = verification_problems(&input.body_md);
        if !problems.is_empty() {
            return Err(template_refusal("qa_verified", "templates/verification.md", VERIFICATION_TEMPLATE, problems));
        }
        // The same commit ids `--revision` takes: any case, 7 to 40 characters, a short one widened to the full
        // commit loom knows on the item (26 Nov: a short id was refused here and accepted everywhere else).
        // Only a commit id names a revision ("abc123→v0.3.40"); else the template's Revision line.
        revision = revision
            .filter(|r| is_sha(&r.trim().to_ascii_lowercase()))
            .or_else(|| revision_of(&input.body_md))
            .map(|r| widen(&*tx, &input.work_id, &r))
            .transpose()?;
        if input.ok {
            let undeployed = undeployed_merges(tx, ctx, &input.work_id)?;
            if !undeployed.is_empty() {
                return Err(undeployed_refusal(&undeployed));
            }
        }
    }
    if let Some(rev) = revision.as_deref()
        && !matches!(
            input.kind,
            EvidenceKind::QaDeploy | EvidenceKind::QaVerified | EvidenceKind::Release | EvidenceKind::DeployAudit
        )
    {
        revision = Some(check_revision(&*tx, &input.work_id, rev)?);
    }
    let e = Evidence {
        id: new_id(ctx.now),
        work_id: input.work_id.clone(),
        run_id: ctx.run_id.clone(),
        proof_n: input.proof_n,
        kind: input.kind,
        revision,
        reference: input.reference.clone(),
        body_md: input.body_md.clone(),
        ok: input.ok,
        created_by: ctx.actor.id.clone(),
        created_at: ctx.now,
        flags,
    };
    tx.insert_evidence(&e)?;
    let ev = ctx.event(ty::EVIDENCE_ADDED).work(Some(&e.work_id)).subject(e.id.clone());
    let mut data = json!({"kind": e.kind, "proof_n": e.proof_n});
    if !e.flags.is_empty() {
        data["flags"] = json!(e.flags);
    }
    let ev = ev.outcome(if e.ok { "ok" } else { "fail" }).data(data);
    emit(tx, ctx, ev)?;
    if e.kind == EvidenceKind::Review || !e.flags.is_empty() {
        let q = PrQuery {
            work_id: Some(e.work_id.clone()),
            states: vec![PrState::Open, PrState::Draft],
            ..Default::default()
        };
        for p in tx.prs(&q)? {
            super::merge::settle(tx, ctx, &p.url)?;
        }
    }
    Ok(e)
}

/// Flags are snake_case words: `fails-without-fix` is `fails_without_fix`.
fn flags(given: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for f in given {
        let f = f.trim().to_ascii_lowercase().replace('-', "_");
        if f.is_empty() || f.len() > 40 || !f.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err(Error::usage(format!("a flag is a word such as fails_without_fix, not {f:?}")));
        }
        if !out.contains(&f) {
            out.push(f);
        }
    }
    if out.len() > 8 {
        return Err(Error::usage("at most 8 flags"));
    }
    Ok(out)
}

/// The `<pr>@<sha>` words of a review's ref: each PR it names with the head read.
pub fn annotated_heads(reference: Option<&str>) -> Vec<(String, String)> {
    reference
        .unwrap_or_default()
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter_map(|w| w.rsplit_once('@'))
        .filter(|(target, sha)| !target.is_empty() && is_sha(&sha.to_lowercase()))
        .map(|(target, sha)| (target.to_string(), sha.to_lowercase()))
        .collect()
}

/// The deploy audit template's rules (templates/deploy-audit.md): every field filled, Revision a SHA, and what was
/// read, what happens at deploy and the result described, not only linked.
pub fn audit_problems(body_md: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for name in AUDIT_FIELDS {
        match field(body_md, name) {
            Some(v) if !v.is_empty() && !is_placeholder(&v) => {}
            _ => problems.push(format!("'{name}:' is missing or still a template placeholder")),
        }
    }
    problems.extend(sha_problem(body_md, "the audited commit SHA"));
    problems.extend(described(body_md, &["Data read", "First minute", "Result"]));
    problems
}

/// The pre-merge E2E template's rules (templates/pre-merge-e2e.md): every field filled, Revision the PR head SHA, and
/// the specs and result described, not only linked.
pub fn e2e_problems(body_md: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for name in E2E_FIELDS {
        match field(body_md, name) {
            Some(v) if !v.is_empty() && !is_placeholder(&v) => {}
            _ => problems.push(format!("'{name}:' is missing or still a template placeholder")),
        }
    }
    problems.extend(sha_problem(body_md, "the PR head SHA that ran on QA"));
    problems.extend(described(body_md, &["Specs", "Result"]));
    problems
}

/// The SHA-looking words of a Revision value, lowercased: `abc1234`, `ABC1234`, `` `abc1234` (merge of #12) ``.
fn sha_words(v: &str) -> Vec<String> {
    v.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '`' | '"' | '\''))
        // A path (`/tmp/0123…`, `/tmp/run=3f9a2c1`) is never a revision, however hex its parts look: it is dropped
        // whole before `key=sha` words are split.
        .filter(|w| !w.contains('/'))
        .flat_map(|w| w.split('='))
        .map(|w| w.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_lowercase())
        .filter(|w| is_sha(w))
        .collect()
}

/// The commit a templated body's one Revision line names, as `--revision` takes it (7 to 40 hex characters, any
/// case): None unless the line holds exactly one.
pub fn revision_of(body_md: &str) -> Option<String> {
    let v = field(body_md, "Revision")?;
    match sha_words(&v).as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    }
}

fn sha_problem(body_md: &str, what: &str) -> Option<String> {
    let v = field(body_md, "Revision").filter(|v| !v.is_empty() && !is_placeholder(v))?;
    let shas = sha_words(&v).len();
    if shas == 1 {
        return None;
    }
    Some(match shas {
        0 | 1 => format!("'Revision:' must be {what}"),
        _ => format!(
            "'Revision:' must be {what}, one SHA: it holds {shas}. An item that shipped in several repos takes one \
             evidence per repo, each with that repo's deployed SHA (`--ref <repo>#<pr>`)"
        ),
    })
}

/// A lowercase commit SHA, 7 to 40 hex characters.
pub fn is_sha(v: &str) -> bool {
    (7..=40).contains(&v.len()) && v.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

fn described(body_md: &str, names: &[&str]) -> Vec<String> {
    let mut problems = Vec::new();
    for name in names {
        let v = field(body_md, name).unwrap_or_default();
        let words: String =
            v.split_whitespace().map(without_url).flat_map(str::chars).filter(|c| !c.is_ascii_punctuation()).collect();
        if words.is_empty() {
            problems.push(format!("'{name}:' must describe what was checked and observed, not only link to it"));
        }
    }
    problems
}

/// The value of the first line starting with `<name>:`, trimmed, and the lines under it up to a blank line or the
/// next template field (`Checks:` and `Result:` often hold a list).
fn field(body: &str, name: &str) -> Option<String> {
    let mut lines = body.lines();
    let first = lines.by_ref().find_map(|l| label_rest(l, name))?.trim();
    // A revision is one line: a "Revision note:" or any line under it is never a second commit (26 Nov).
    if name == "Revision" {
        return Some(first.to_string());
    }
    let mut value: Vec<&str> = if first.is_empty() { vec![] } else { vec![first] };
    let mut rest = lines.peekable();
    while first.is_empty() && value.is_empty() && rest.next_if(|l| l.trim().is_empty()).is_some() {}
    for l in rest {
        if l.trim().is_empty() || is_label(l) {
            break;
        }
        value.push(l.trim());
    }
    Some(value.join("\n"))
}

fn is_label(line: &str) -> bool {
    FIELDS.iter().chain(&AUDIT_FIELDS).chain(&E2E_FIELDS).any(|f| label_rest(line, f).is_some())
}

/// What follows `<name>:` on a line that starts with it; Also `<name> (a note):`, as in "Evidence (files
/// and links):", which was refused as a missing Evidence line. "Revision note:" is no Revision line.
fn label_rest<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(name)?;
    if let Some(r) = rest.strip_prefix(':') {
        return Some(r);
    }
    let inner = rest.strip_prefix(" (")?;
    let close = inner.find(')')?;
    inner[close + 1..].strip_prefix(':')
}

/// Each template field of a body with the line it starts on (1-based), for `evidence add --dry-run`.
pub fn field_lines(kind: EvidenceKind, body: &str) -> Vec<(&'static str, Option<usize>, Option<String>)> {
    let names: &[&'static str] = match kind {
        EvidenceKind::DeployAudit => &AUDIT_FIELDS,
        EvidenceKind::PreMergeE2e => &E2E_FIELDS,
        _ => &FIELDS,
    };
    names
        .iter()
        .map(|name| {
            let line = body.lines().position(|l| label_rest(l, name).is_some()).map(|i| i + 1);
            (*name, line, field(body, name))
        })
        .collect()
}

/// The problems a templated evidence body would be refused for, without recording it (`--dry-run`); none
/// for a kind that takes no template.
pub fn template_problems(kind: EvidenceKind, body: &str) -> Vec<String> {
    match kind {
        EvidenceKind::QaVerified => verification_problems(body),
        EvidenceKind::DeployAudit => audit_problems(body),
        EvidenceKind::PreMergeE2e => e2e_problems(body),
        _ => Vec::new(),
    }
}

const VERIFICATION_TEMPLATE: &str = include_str!("../../../../templates/verification.md");
const AUDIT_TEMPLATE: &str = include_str!("../../../../templates/deploy-audit.md");
const E2E_TEMPLATE: &str = include_str!("../../../../templates/pre-merge-e2e.md");

/// A refusal of a templated evidence body that lists the problems and prints the template to fill in.
fn template_refusal(what: &str, file: &str, template: &str, problems: Vec<String>) -> Error {
    let msg = format!(
        "{what} evidence was not stored: {}.\nFill in {file} (every field; a field may run over several lines):\n{template}",
        problems.join("; ")
    );
    Error::refused(msg).with_details(json!({"problems": problems, "template": file}))
}

/// A URL runs to the next space.
fn without_url(word: &str) -> &str {
    let cut = [word.find("http://"), word.find("https://")].into_iter().flatten().min();
    &word[..cut.unwrap_or(word.len())]
}

fn is_placeholder(v: &str) -> bool {
    v.starts_with('<') && v.ends_with('>')
}

/// The owner's own QA check as a filled-in `templates/verification.md`, accepted by `by`. Without a revision it is
/// the item's newest merge; with none known it is refused, as the template needs the commit that was checked.
pub fn owner_check(r: &dyn Reader, check: &crate::contract::QaArgs, by: &str) -> Result<String> {
    let revision = match check.revision.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some(given) => given.to_string(),
        None => newest_merge(r, &check.id)?.ok_or_else(|| {
            Error::usage(format!("{} has no merged commit loom knows: give the commit you checked", check.id))
        })?,
    };
    let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let links = one_line(&check.links);
    let mut body = format!(
        "Revision: {revision}\nEnvironment: {}\nChecks: {}\nResult: {}\nEvidence: {}\nAccepted by: {by}\n",
        one_line(&check.environment),
        one_line(&check.checks),
        one_line(&check.result),
        if links.is_empty() { "manual acceptance by the owner in the app".to_string() } else { links },
    );
    if !check.notes.trim().is_empty() {
        body.push_str(&format!("\n{}\n", check.notes.trim()));
    }
    Ok(body)
}

/// The merge commit of the item's most recently merged PR.
fn newest_merge(r: &dyn Reader, work_id: &str) -> Result<Option<String>> {
    let q =
        crate::store::PrQuery { work_id: Some(work_id.into()), states: vec![PrState::Merged], ..Default::default() };
    Ok(r.prs(&q)?.into_iter().filter(|p| p.merge_sha.is_some()).max_by_key(|p| p.merged_at).and_then(|p| p.merge_sha))
}

/// The verification template's format rules: every field filled, no placeholder, Revision a commit SHA,
/// Checks and Result more than links. The problems, empty when the body passes.
pub fn verification_problems(body_md: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for name in FIELDS {
        match field(body_md, name) {
            Some(v) if !v.is_empty() && !is_placeholder(&v) => {}
            _ => problems.push(format!("'{name}:' is missing or still a template placeholder")),
        }
    }
    problems.extend(sha_problem(body_md, "the deployed commit SHA"));
    problems.extend(described(body_md, &["Checks", "Result"]));
    problems
}

/// The commits loom knows for an item: its PRs' heads and merges, the commits sync read on them, and the commits
/// its sessions made on its branch. Newest last.
fn known_commits(r: &dyn Reader, work_id: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for p in r.prs(&crate::store::PrQuery { work_id: Some(work_id.into()), ..Default::default() })? {
        out.extend(p.merge_sha);
        out.extend(p.head_sha);
    }
    let q = crate::store::EventQuery {
        work_id: Some(work_id.into()),
        kinds: vec![ty::COMMIT_SEEN.into(), ty::GIT_COMMIT.into()],
        limit: Some(500),
        newest_first: true,
        ..Default::default()
    };
    for e in r.events(&q)? {
        let sha = e
            .data
            .get("sha")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .or_else(|| (e.kind == ty::GIT_COMMIT).then(|| e.subject.clone()).flatten());
        out.extend(sha.filter(|s| s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit())));
    }
    Ok(out)
}

/// Each short `<pr>@<sha>` in a review's ref must name a commit loom knows: one of the item's, or the head or merge
/// of the PR it names. A short id loom can't widen is refused: it says which head was read no better than a guess,
/// and a git that resolved it could read it as a ref. The full 40-character id always goes. (A short revision is
/// held to `revision_known`, and the gate widens one only from heads it saw.)
fn short_review_ids(r: &dyn Reader, cfg: &crate::config::Config, work_id: &str, reference: Option<&str>) -> Result<()> {
    let known = known_commits(r, work_id)?;
    for (target, sha) in annotated_heads(reference) {
        if crate::gh::heads::is_full(&sha) || known.iter().any(|k| same_commit(k, &sha)) {
            continue;
        }
        let pr = super::proof::pr_url(cfg, &target).map(|u| r.pr(&u)).transpose()?.flatten();
        let theirs = pr.iter().flat_map(|p| [p.head_sha.as_deref(), p.merge_sha.as_deref()]).flatten();
        if theirs.into_iter().any(|k| same_commit(k, &sha)) {
            continue;
        }
        return Err(Error::refused(format!(
            "{sha} is a short commit id loom doesn't know for this review: give the full 40-character head you read \
             (`gh pr view <n> --json headRefOid`)"
        ))
        .with_details(json!({"unknown_revision": sha})));
    }
    Ok(())
}

fn same_commit(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    a == b || (a.len().min(b.len()) >= 7 && (a.starts_with(&b) || b.starts_with(&a)))
}

/// Whether `rev` is a commit loom knows on the item (or it knows none, so nothing can be checked).
pub fn revision_known(r: &dyn Reader, work_id: &str, rev: &str) -> Result<bool> {
    let known = known_commits(r, work_id)?;
    Ok(known.is_empty() || known.iter().any(|k| same_commit(k, rev.trim())))
}

/// A deployed revision as `--revision` writes it: lowercased, and a short id that names one commit loom knows on the
/// item comes back as the full one. A commit loom doesn't know stays as given (QA may run a commit no PR names).
fn widen(r: &dyn Reader, work_id: &str, rev: &str) -> Result<String> {
    let rev = rev.trim().to_ascii_lowercase();
    if !is_sha(&rev) {
        return Err(Error::usage(format!("--revision takes a commit SHA (7 to 40 hex characters), not {rev:?}")));
    }
    let known = known_commits(r, work_id)?;
    Ok(known.iter().filter(|k| same_commit(k, &rev)).max_by_key(|k| k.len()).map(|k| k.to_lowercase()).unwrap_or(rev))
}

/// A revision must be a commit SHA and, when loom knows any, a commit of the item's PR or branch; refused with the
/// nearest match. A short SHA comes back as the full one it names.
pub fn check_revision(r: &dyn Reader, work_id: &str, rev: &str) -> Result<String> {
    let rev = rev.trim().to_lowercase();
    let rev = rev.as_str();
    if !is_sha(rev) {
        return Err(Error::usage(format!("--revision takes a commit SHA (7 to 40 hex characters), not {rev:?}")));
    }
    let known = known_commits(r, work_id)?;
    if known.is_empty() {
        return Ok(rev.to_string());
    }
    if let Some(full) = known.iter().filter(|k| same_commit(k, rev)).max_by_key(|k| k.len()) {
        return Ok(if full.len() > rev.len() { full.to_lowercase() } else { rev.to_string() });
    }
    let common =
        |k: &String| k.to_lowercase().chars().zip(rev.to_lowercase().chars()).take_while(|(a, b)| a == b).count();
    let nearest = known.iter().max_by_key(|k| common(k)).cloned().unwrap_or_default();
    Err(Error::refused(format!(
        "{rev} is not a commit of {work_id}'s PRs or branch as loom knows them, even after syncing them; the nearest \
         is {}. Record the head you checked (`gh pr view <n> --json headRefOid`)",
        &nearest[..nearest.len().min(12)]
    ))
    .with_details(json!({"unknown_revision": rev})))
}

/// Records new evidence in place of a wrong entry on the same item: the old row stays, marked superseded, and reads
/// skip it. Evidence is never deleted.
pub fn supersede(tx: &mut dyn Tx, ctx: &Ctx, old: &str, input: &EvidenceAdd) -> Result<Evidence> {
    let prev = tx.evidence_item(old)?.ok_or_else(|| Error::not_found("evidence", old))?;
    if prev.work_id != input.work_id {
        return Err(Error::usage(format!("{old} is evidence on {}, not {}", prev.work_id, input.work_id)));
    }
    let e = add(tx, ctx, input)?;
    if !tx.supersede_evidence(&prev.id, &e.id)? {
        return Err(Error::refused(format!("{old} was already superseded")));
    }
    let ev = ctx.event(ty::EVIDENCE_SUPERSEDED).work(Some(&e.work_id)).subject(prev.id.clone());
    emit(tx, ctx, ev.data(json!({"by": e.id, "kind": prev.kind, "revision": prev.revision})))?;
    Ok(e)
}

#[cfg(test)]
mod tests {
    use super::{audit_problems, e2e_problems, field_lines, template_problems, verification_problems};
    use crate::domain::model::EvidenceKind;

    #[test]
    fn pre_merge_e2e_template() {
        let template = include_str!("../../../../templates/pre-merge-e2e.md");
        assert_eq!(e2e_problems(template).len(), 6);
        let good = "Revision: 5195192bbbb\nPR: app#519\nImage: app:5195192\nSpecs: email-security specs on rel-chromium\n\
                    Result: 14 passed\nRun: https://github.com/o/app/actions/runs/1\n";
        assert!(e2e_problems(good).is_empty(), "{:?}", e2e_problems(good));
        let linked = good.replace("Result: 14 passed", "Result: https://x/y");
        assert_eq!(
            e2e_problems(&linked),
            vec!["'Result:' must describe what was checked and observed, not only link to it"]
        );
    }

    #[test]
    fn deploy_audit_template() {
        let template = include_str!("../../../../templates/deploy-audit.md");
        assert_eq!(audit_problems(template).len(), 7);
        let good = "Revision: 9f8e7d6\nChange: V140 adds a column\nData read: 0 rows in pending_orders\n\
                    First minute: the backfill job reads 0 rows\nRollback: drop the column\nResult: safe\nAudited by: owner\n";
        assert!(audit_problems(good).is_empty());
        let linked = good.replace("0 rows in pending_orders", "https://example.test/q");
        assert_eq!(audit_problems(&linked).len(), 1);
    }

    const GOOD: &str = "Revision: 3f9a2c1\nEnvironment: QA\nChecks: ran the alert job\nResult: one email arrived\n\
                        Evidence: https://example.test/run/1\nAccepted by: owner\n";

    #[test]
    fn a_filled_template_passes() {
        assert!(verification_problems(GOOD).is_empty());
    }

    /// A field may hold a list on the lines under it.
    #[test]
    fn a_field_runs_over_several_lines() {
        let multi = "Revision: 3f9a2c1\nEnvironment: QA\nChecks:\n- ran the alert job\n- opened the page\n\
                     Result:\n\n  one email arrived\n  and the page shows it\nEvidence: https://example.test/run/1\n\
                     Accepted by: owner\n";
        assert!(verification_problems(multi).is_empty(), "{:?}", verification_problems(multi));
        assert_eq!(super::field(multi, "Checks").unwrap(), "- ran the alert job\n- opened the page");
        assert_eq!(super::field(multi, "Result").unwrap(), "one email arrived\nand the page shows it");
        let empty = GOOD.replace("Result: one email arrived", "Result:");
        assert_eq!(verification_problems(&empty)[0], "'Result:' is missing or still a template placeholder");
    }

    /// Two repos' SHAs in one file get told to record one evidence per repo.
    #[test]
    fn two_shas_in_one_revision_say_one_evidence_per_repo() {
        let two = GOOD.replace("Revision: 3f9a2c1", "Revision: cm=3f9a2c1, app=9e8d7c6");
        let p = verification_problems(&two);
        assert!(p.len() == 1 && p[0].contains("one evidence per repo"), "{p:?}");
    }

    // "Evidence (files and links):" is the Evidence line; the dry run names each field's line.
    #[test]
    fn a_label_with_a_note_in_brackets_counts_and_the_dry_run_names_lines() {
        let body = GOOD.replace("Evidence:", "Evidence (files and links):");
        assert_eq!(verification_problems(&body), Vec::<String>::new());
        let lines = field_lines(EvidenceKind::QaVerified, &body);
        assert_eq!(lines[0], ("Revision", Some(1), Some("3f9a2c1".to_string())));
        assert_eq!(lines.iter().find(|l| l.0 == "Evidence").unwrap().1, Some(5));
        let missing = GOOD.replace("Accepted by: owner\n", "");
        assert_eq!(field_lines(EvidenceKind::QaVerified, &missing).last().unwrap().1, None);
        assert_eq!(template_problems(EvidenceKind::Review, "anything"), Vec::<String>::new());
    }

    #[test]
    fn template_refusals() {
        let template = include_str!("../../../../templates/verification.md");
        assert_eq!(verification_problems(template).len(), 6);
        let bad_sha = GOOD.replace("3f9a2c1", "main");
        assert_eq!(verification_problems(&bad_sha), vec!["'Revision:' must be the deployed commit SHA"]);
        let links_only = GOOD.replace("ran the alert job", "https://example.test/x");
        assert_eq!(
            verification_problems(&links_only),
            vec!["'Checks:' must describe what was checked and observed, not only link to it"]
        );
        let missing = GOOD.replace("Accepted by: owner\n", "");
        assert_eq!(verification_problems(&missing), vec!["'Accepted by:' is missing or still a template placeholder"]);
        let wrapped = GOOD.replace("one email arrived", "(https://example.test/x)");
        assert_eq!(verification_problems(&wrapped).len(), 1);
        let upper = GOOD.replace("3f9a2c1", "3F9A2C1");
        assert!(verification_problems(&upper).is_empty(), "any case, as --revision takes it");
    }

    /// 26 Nov: qa_verified refused a short id the other commands take, and read a "Revision note:" line under the
    /// Revision as a second commit. The Revision is its one line, and one commit id on it in any case.
    #[test]
    fn the_revision_is_one_line_with_one_commit_id() {
        let noted = GOOD.replace("Revision: 3f9a2c1\n", "Revision: 3f9a2c1\nRevision note: was 9e8d7c6 before the fix\n");
        assert!(verification_problems(&noted).is_empty(), "{:?}", verification_problems(&noted));
        assert_eq!(super::revision_of(&noted).as_deref(), Some("3f9a2c1"));
        let ticked = GOOD.replace("Revision: 3f9a2c1", "Revision: `3F9A2C1` (the merge of #12)");
        assert!(verification_problems(&ticked).is_empty(), "{:?}", verification_problems(&ticked));
        assert_eq!(super::revision_of(&ticked).as_deref(), Some("3f9a2c1"));
        let two = GOOD.replace("Revision: 3f9a2c1", "Revision: 3f9a2c1 9e8d7c6");
        assert_eq!(super::revision_of(&two), None);
    }
}
