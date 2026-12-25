//! LOOM-851 proofs: archiving a skill moves each install into `skills-archive/<key>/skills/` beside a `record.json` that
//! restore follows, never outside the account folder, never through a link, never replacing anything; restore brings
//! back exactly what its key's operation moved. The owner's hand-made archives restore only as `legacy`.
//! Unix only: loom moves skill folders through directory handles, which it has on macOS and Linux only.
#![cfg(unix)]

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use loom::clock::Ts;
use loom::skills::archive::{Plan, apply, list, plan, restore, restore_legacy};
use loom::skills::installed::{Root, Skill, claude_roots, discover};

use common::temp_dir;

struct Home {
    dir: PathBuf,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Home {
    fn new(name: &str) -> Home {
        Home { dir: temp_dir(name) }
    }

    fn account(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn skills_of(&self, account: &str) -> PathBuf {
        self.account(account).join("skills")
    }

    fn skills(&self) -> PathBuf {
        self.skills_of(".claude")
    }

    fn archive(&self) -> PathBuf {
        self.account(".claude").join("skills-archive")
    }

    /// A skill in `<account>/skills/<folder>` whose frontmatter says `name`.
    fn install_in(&self, account: &str, folder: &str, name: &str, body: &str) -> PathBuf {
        let dir = self.skills_of(account).join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\ndescription: d\n---\n{body}")).unwrap();
        dir
    }

    fn install(&self, folder: &str, name: &str, body: &str) -> PathBuf {
        self.install_in(".claude", folder, name, body)
    }

    fn roots(&self) -> Vec<Root> {
        self.roots_of(&[".claude", ".claude-second"])
    }

    fn roots_of(&self, accounts: &[&str]) -> Vec<Root> {
        accounts.iter().flat_map(|a| claude_roots(&self.account(a))).collect()
    }

    fn skill(&self, id: &str) -> Skill {
        discover(&self.roots()).into_iter().find(|s| s.id == id).unwrap_or_else(|| panic!("no skill {id}"))
    }

    fn plan(&self, id: &str) -> Plan {
        plan(&self.skill(id), &self.roots(), &BTreeSet::new()).unwrap()
    }

    /// Plans and applies an archive of `id`.
    fn archive_skill(&self, id: &str) -> Plan {
        let p = self.plan(id);
        apply(&p, "why", now()).unwrap();
        p
    }
}

fn now() -> Ts {
    "2026-12-18T09:00:00Z".parse().unwrap()
}

fn body(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("SKILL.md")).unwrap()
}

fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) {
    std::os::unix::fs::symlink(target, at).unwrap();
}

#[test]
fn a_frontmatter_name_never_becomes_a_path() {
    let home = Home::new("archive-name");
    home.install("evil", "../../escaped", "x\n");
    let p = home.archive_skill("../../escaped");
    assert_eq!(p.key, "evil", "the key is the folder's name");
    assert!(home.archive().join("evil/skills/evil/SKILL.md").is_file());
    assert!(!home.dir.join("escaped").exists() && !home.account(".claude").join("escaped").exists());
}

#[cfg(unix)]
#[test]
fn a_linked_archive_folder_is_refused_and_nothing_moves() {
    let home = Home::new("archive-link");
    let skill = home.install("quiet", "quiet", "x\n");
    let outside = home.dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    link(&outside, &home.archive());
    assert!(apply(&home.plan("quiet"), "why", now()).is_err());
    assert!(skill.join("SKILL.md").is_file(), "the skill stays where it was");
    assert_eq!(entries(&outside), 0, "nothing was written through the link");
}

#[cfg(unix)]
#[test]
fn a_link_put_in_after_the_plan_redirects_nothing() {
    let home = Home::new("archive-swap");
    let skill = home.install("quiet", "quiet", "x\n");
    std::fs::create_dir_all(home.archive()).unwrap();
    let p = home.plan("quiet");
    let outside = home.dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    link(&outside, &home.archive().join(&p.key));
    assert!(apply(&p, "why", now()).is_err(), "the entry the plan named is a link now");
    assert!(skill.join("SKILL.md").is_file() && entries(&outside) == 0);
}

#[cfg(unix)]
#[test]
fn a_linked_skills_folder_is_refused() {
    let home = Home::new("archive-linked-skills");
    let real = home.dir.join("dotfiles/skills");
    std::fs::create_dir_all(real.join("quiet")).unwrap();
    std::fs::write(real.join("quiet/SKILL.md"), "---\nname: quiet\n---\n").unwrap();
    std::fs::create_dir_all(home.account(".claude")).unwrap();
    link(&real, &home.skills());
    assert!(apply(&home.plan("quiet"), "why", now()).is_err());
    assert!(real.join("quiet/SKILL.md").is_file() && !home.archive().exists());
}

#[test]
fn restore_follows_the_record_never_the_note() {
    let home = Home::new("archive-note");
    let dir = home.install("quiet", "quiet", "x\n");
    home.archive_skill("quiet");
    let note = home.archive().join("quiet/ARCHIVED.md");
    std::fs::create_dir_all(home.dir.join("elsewhere")).unwrap();
    let elsewhere = home.dir.join("elsewhere/quiet");
    let text = std::fs::read_to_string(&note).unwrap();
    std::fs::write(&note, format!("{text}\nRestore: move this folder back to {}\n", elsewhere.display())).unwrap();
    restore("quiet", &home.roots()).unwrap();
    assert!(dir.join("SKILL.md").is_file() && !elsewhere.exists());
    assert!(restore("../quiet", &home.roots()).is_err(), "a key is one plain name");
}

#[test]
fn a_record_naming_another_place_is_refused() {
    let home = Home::new("archive-record");
    home.install("quiet", "quiet", "x\n");
    home.archive_skill("quiet");
    let record = home.archive().join("quiet/record.json");
    let text = std::fs::read_to_string(&record).unwrap();
    let edited = text.replace("\"quiet\"\n  ]", "\"../quiet\"\n  ]");
    assert_ne!(edited, text);
    std::fs::write(&record, edited).unwrap();
    assert!(restore("quiet", &home.roots()).is_err());
    assert!(home.archive().join("quiet/skills/quiet/SKILL.md").is_file(), "nothing moved");
}

#[test]
fn a_skills_own_archived_md_survives_archive_and_restore() {
    let home = Home::new("archive-own-note");
    let dir = home.install("quiet", "quiet", "x\n");
    std::fs::write(dir.join("ARCHIVED.md"), "the skill's own file\n").unwrap();
    home.archive_skill("quiet");
    let moved = home.archive().join("quiet/skills/quiet/ARCHIVED.md");
    assert_eq!(std::fs::read_to_string(moved).unwrap(), "the skill's own file\n");
    restore("quiet", &home.roots()).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("ARCHIVED.md")).unwrap(), "the skill's own file\n");
    assert!(!home.archive().join("quiet").exists(), "the archive entry goes once restored");
}

#[test]
fn archived_twice_each_entry_has_its_own_key_and_restore_takes_the_one_named() {
    let home = Home::new("archive-twice");
    home.install("quiet", "quiet", "old\n");
    assert_eq!(home.archive_skill("quiet").key, "quiet");
    let dir = home.install("quiet", "quiet", "new\n");
    assert_eq!(home.archive_skill("quiet").key, "quiet-2");
    let keys: Vec<String> = list(&home.roots()).into_iter().map(|e| e.key).collect();
    assert_eq!(keys, ["quiet", "quiet-2"]);
    restore("quiet-2", &home.roots()).unwrap();
    assert!(body(&dir).ends_with("new\n"), "the newer one came back");
    assert!(restore("quiet", &home.roots()).is_err(), "the older one would replace it");
    assert!(body(&home.archive().join("quiet/skills/quiet")).ends_with("old\n"));
}

#[test]
fn two_skills_of_one_folder_name_in_two_accounts_get_two_keys() {
    let home = Home::new("archive-two-accounts");
    let first = home.install_in(".claude", "demo", "demo", "first\n");
    std::fs::create_dir_all(home.skills_of(".claude-second")).unwrap();
    home.archive_skill("demo");
    let second = home.install_in(".claude-second", "demo", "demo", "second\n");
    let p = home.archive_skill("demo");
    assert_eq!(p.key, "demo-2", "the key is free in every chosen account's archive");
    restore("demo", &home.roots()).unwrap();
    assert!(body(&first).ends_with("first\n") && !second.exists(), "only the first operation's install came back");
}

#[test]
fn a_note_left_by_hand_holds_its_key() {
    let home = Home::new("archive-stray-note");
    home.install("quiet", "quiet", "x\n");
    std::fs::create_dir_all(home.archive()).unwrap();
    std::fs::write(home.archive().join("quiet.ARCHIVED.md"), "stray\n").unwrap();
    assert_eq!(home.archive_skill("quiet").key, "quiet-2");
    assert_eq!(std::fs::read_to_string(home.archive().join("quiet.ARCHIVED.md")).unwrap(), "stray\n");
}

#[cfg(unix)]
#[test]
fn every_install_moves_and_a_plan_moves_none() {
    let home = Home::new("archive-installs");
    let dir = home.install("quiet", "quiet", "x\n");
    let second = home.skills_of(".claude-second");
    std::fs::create_dir_all(&second).unwrap();
    link(&dir, &second.join("quiet"));
    let skill = home.skill("quiet");
    assert_eq!(skill.copies.len(), 1, "a second path to the same file is a second install");
    let p = home.plan("quiet");
    assert_eq!(p.moves().len(), 2);
    assert!(dir.is_dir() && second.join("quiet").is_symlink() && !home.archive().exists(), "a plan moves nothing");
    apply(&p, "why", now()).unwrap();
    assert!(!dir.exists() && std::fs::symlink_metadata(second.join("quiet")).is_err(), "neither install is left");
    restore("quiet", &home.roots()).unwrap();
    assert!(dir.join("SKILL.md").is_file() && second.join("quiet").is_symlink());
}

#[cfg(unix)]
#[test]
fn a_folder_and_a_link_to_it_in_one_skills_folder_archive_together() {
    let home = Home::new("archive-same-root");
    let dir = home.install("quiet", "quiet", "x\n");
    link(&dir, &home.skills().join("quiet-link"));
    let p = home.archive_skill("quiet");
    assert_eq!(p.groups.len(), 1);
    assert_eq!(p.groups[0].folders, ["quiet", "quiet-link"]);
    assert!(!dir.exists() && std::fs::symlink_metadata(home.skills().join("quiet-link")).is_err());
    restore(&p.key, &home.roots()).unwrap();
    assert!(dir.join("SKILL.md").is_file() && home.skills().join("quiet-link").is_symlink());
}

#[test]
fn the_owners_hand_made_archive_restores_only_as_legacy_into_its_skills_folder() {
    let home = Home::new("archive-by-hand");
    let archived = home.archive().join("blog");
    std::fs::create_dir_all(&archived).unwrap();
    std::fs::create_dir_all(home.skills()).unwrap();
    std::fs::create_dir_all(home.dir.join("elsewhere")).unwrap();
    std::fs::write(archived.join("SKILL.md"), "---\nname: blog\n---\n").unwrap();
    let note = format!(
        "# Archived 2026-12-18\n\nNot used since 29 Oct (skill audit); keep the rest.\n\
         Restore: move this folder back to {}\n",
        home.dir.join("elsewhere/blog").display()
    );
    std::fs::write(home.archive().join("blog.ARCHIVED.md"), &note).unwrap();
    let found = list(&home.roots());
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].key.as_str(), found[0].why.as_str(), found[0].legacy),
        ("blog", "Not used since 29 Oct (skill audit); keep the rest.", true)
    );
    assert!(restore("blog", &home.roots()).is_err(), "no record loom wrote");
    restore_legacy("blog", &home.roots()).unwrap();
    assert!(home.skills().join("blog/SKILL.md").is_file() && !archived.exists());
    assert!(!home.dir.join("elsewhere/blog").exists(), "the note's prose names no destination");
    assert_eq!(std::fs::read_to_string(home.archive().join("blog.ARCHIVED.md")).unwrap(), note, "his note stays");
}

#[test]
fn a_restore_keeps_the_record_while_anything_else_is_in_the_entry() {
    let home = Home::new("archive-kept");
    let dir = home.install("quiet", "quiet", "x\n");
    home.archive_skill("quiet");
    let entry = home.archive().join("quiet");
    std::fs::write(entry.join("skills/notes.txt"), "his own file\n").unwrap();
    let r = restore("quiet", &home.roots()).unwrap();
    assert!(dir.join("SKILL.md").is_file(), "the skill came back");
    assert_eq!(r.kept.len(), 1);
    assert!(entry.join("record.json").is_file() && entry.join("skills/notes.txt").is_file(), "nothing was deleted");
    let found = list(&home.roots());
    assert_eq!((found.len(), found[0].incomplete), (1, true), "listed until it is finished");
    std::fs::remove_file(entry.join("skills/notes.txt")).unwrap();
    let r = restore("quiet", &home.roots()).unwrap();
    assert!(r.moved.is_empty() && r.kept.is_empty() && !entry.exists(), "the second restore finishes it");
}

#[test]
fn archives_of_two_operations_under_one_key_are_not_restored_as_one() {
    let home = Home::new("archive-two-ops");
    let first = home.install_in(".claude", "demo", "demo", "first\n");
    let one = plan(&home.skill("demo"), &home.roots_of(&[".claude"]), &BTreeSet::new()).unwrap();
    apply(&one, "why", now()).unwrap();
    home.install_in(".claude-second", "demo", "demo", "second\n");
    let roots = home.roots_of(&[".claude-second"]);
    let skill = discover(&roots).into_iter().find(|s| s.id == "demo").unwrap();
    let two = plan(&skill, &roots, &BTreeSet::new()).unwrap();
    assert_eq!(two.key, "demo", "chosen apart, the first archive was out of sight");
    apply(&two, "why", "2026-12-19T09:00:00Z".parse().unwrap()).unwrap();
    assert!(restore("demo", &home.roots()).is_err(), "two operations' installs are not one restore");
    assert!(!first.exists(), "nothing moved");
    home.install_in(".claude-third", "demo", "demo", "third\n");
    let roots = home.roots_of(&[".claude-third"]);
    let skill = discover(&roots).into_iter().find(|s| s.id == "demo").unwrap();
    let used = BTreeSet::from(["demo".to_string()]);
    assert_eq!(plan(&skill, &roots, &used).unwrap().key, "demo-2", "a key loom recorded is not given again");
}

#[cfg(unix)]
#[test]
fn archive_and_restore_name_the_same_resolved_paths() {
    let home = Home::new("archive-resolved");
    let real = home.account("dotfiles-claude");
    std::fs::create_dir_all(real.join("skills/quiet")).unwrap();
    std::fs::write(real.join("skills/quiet/SKILL.md"), "---\nname: quiet\n---\n").unwrap();
    link(&real, &home.account(".claude"));
    let p = home.plan("quiet");
    let moves = p.moves();
    apply(&p, "why", now()).unwrap();
    let r = restore(&p.key, &home.roots()).unwrap();
    assert_eq!((moves[0].from.clone(), moves[0].to.clone()), (r.moved[0].to.clone(), r.moved[0].from.clone()));
    assert!(moves[0].from.starts_with(std::fs::canonicalize(&real).unwrap()));
}

#[cfg(not(unix))]
#[test]
fn archive_and_restore_are_refused_without_directory_handles() {
    let home = Home::new("archive-no-handles");
    let dir = home.install("quiet", "quiet", "x\n");
    assert!(apply(&home.plan("quiet"), "why", now()).is_err());
    assert!(restore("quiet", &home.roots()).is_err() && dir.join("SKILL.md").is_file());
}
