//! CER-851 proofs: archiving a skill moves each install to `skills-archive/<key>` with a `<key>.ARCHIVED.md` beside
//! it (the owner's own layout), never outside the skills folders, never through a link, never replacing anything;
//! restore brings back exactly the entry its key names, only into the skills folder beside the archive.

mod common;

use std::path::{Path, PathBuf};

use loom::clock::Ts;
use loom::skills::archive::{archive, list, restore};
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

    fn skills(&self) -> PathBuf {
        self.account(".claude").join("skills")
    }

    fn archive(&self) -> PathBuf {
        self.account(".claude").join("skills-archive")
    }

    /// A skill in `.claude/skills/<folder>` whose frontmatter says `name`.
    fn install(&self, folder: &str, name: &str, body: &str) -> PathBuf {
        let dir = self.skills().join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\ndescription: d\n---\n{body}")).unwrap();
        dir
    }

    fn roots(&self) -> Vec<Root> {
        [".claude", ".claude-second"].iter().flat_map(|a| claude_roots(&self.account(a))).collect()
    }

    fn skill(&self, id: &str) -> Skill {
        discover(&self.roots()).into_iter().find(|s| s.id == id).unwrap_or_else(|| panic!("no skill {id}"))
    }
}

fn now() -> Ts {
    "2026-12-18T09:00:00Z".parse().unwrap()
}

fn body(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("SKILL.md")).unwrap()
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) {
    std::os::unix::fs::symlink(target, at).unwrap();
}

#[test]
fn a_frontmatter_name_never_becomes_a_path() {
    let home = Home::new("archive-name");
    home.install("evil", "../../escaped", "x\n");
    let done = archive(&home.skill("../../escaped"), "why", now(), false).unwrap();
    assert_eq!(done.key, "evil", "the key is the folder's name");
    assert!(home.archive().join("evil/SKILL.md").is_file());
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
    assert!(archive(&home.skill("quiet"), "why", now(), false).is_err());
    assert!(skill.join("SKILL.md").is_file(), "the skill stays where it was");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing was written through the link");
}

#[test]
fn restore_goes_back_only_into_the_skills_folder_beside_the_archive() {
    let home = Home::new("archive-note");
    home.install("quiet", "quiet", "x\n");
    archive(&home.skill("quiet"), "why", now(), false).unwrap();
    let note = home.archive().join("quiet.ARCHIVED.md");
    let text = std::fs::read_to_string(&note).unwrap();
    std::fs::create_dir_all(home.dir.join("elsewhere")).unwrap();
    let elsewhere = home.dir.join("elsewhere/quiet").display().to_string();
    let edited = text.replace(&home.skills().join("quiet").display().to_string(), &elsewhere);
    assert_ne!(edited, text);
    std::fs::write(&note, edited).unwrap();
    assert!(restore("quiet", &home.roots()).is_err(), "a note naming another place is refused");
    assert!(home.archive().join("quiet/SKILL.md").is_file() && !home.dir.join("elsewhere/quiet").exists());
    assert!(restore("../quiet", &home.roots()).is_err(), "a key is one plain name");
}

#[test]
fn a_skills_own_archived_md_survives_archive_and_restore() {
    let home = Home::new("archive-own-note");
    let dir = home.install("quiet", "quiet", "x\n");
    std::fs::write(dir.join("ARCHIVED.md"), "the skill's own file\n").unwrap();
    archive(&home.skill("quiet"), "why", now(), false).unwrap();
    assert_eq!(std::fs::read_to_string(home.archive().join("quiet/ARCHIVED.md")).unwrap(), "the skill's own file\n");
    restore("quiet", &home.roots()).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("ARCHIVED.md")).unwrap(), "the skill's own file\n");
    assert!(!home.archive().join("quiet.ARCHIVED.md").exists(), "the archive's note goes once restored");
}

#[test]
fn archived_twice_each_entry_has_its_own_key_and_restore_takes_the_one_named() {
    let home = Home::new("archive-twice");
    home.install("quiet", "quiet", "old\n");
    assert_eq!(archive(&home.skill("quiet"), "first", now(), false).unwrap().key, "quiet");
    let dir = home.install("quiet", "quiet", "new\n");
    assert_eq!(archive(&home.skill("quiet"), "second", now(), false).unwrap().key, "quiet-2");
    let keys: Vec<String> = list(&home.roots()).into_iter().map(|e| e.key).collect();
    assert_eq!(keys, ["quiet", "quiet-2"]);
    restore("quiet-2", &home.roots()).unwrap();
    assert!(body(&dir).ends_with("new\n"), "the newer one came back");
    assert!(restore("quiet", &home.roots()).is_err(), "the older one would replace it");
    assert!(body(&home.archive().join("quiet")).ends_with("old\n"));
}

#[test]
fn a_note_left_by_an_interrupted_archive_holds_its_key() {
    let home = Home::new("archive-stray-note");
    home.install("quiet", "quiet", "x\n");
    std::fs::create_dir_all(home.archive()).unwrap();
    std::fs::write(home.archive().join("quiet.ARCHIVED.md"), "stray\n").unwrap();
    assert_eq!(archive(&home.skill("quiet"), "why", now(), false).unwrap().key, "quiet-2");
    assert_eq!(std::fs::read_to_string(home.archive().join("quiet.ARCHIVED.md")).unwrap(), "stray\n");
}

#[cfg(unix)]
#[test]
fn every_install_moves_and_a_dry_run_moves_none() {
    let home = Home::new("archive-installs");
    let dir = home.install("quiet", "quiet", "x\n");
    let second = home.account(".claude-second").join("skills");
    std::fs::create_dir_all(&second).unwrap();
    link(&dir, &second.join("quiet"));
    let skill = home.skill("quiet");
    assert_eq!(skill.copies.len(), 1, "a second path to the same file is a second install");
    let plan = archive(&skill, "why", now(), true).unwrap();
    assert_eq!(plan.moved.len(), 2);
    assert!(dir.is_dir() && second.join("quiet").is_symlink() && !home.archive().exists(), "a dry run moves nothing");
    archive(&skill, "why", now(), false).unwrap();
    assert!(!dir.exists() && std::fs::symlink_metadata(second.join("quiet")).is_err(), "neither install is left");
    restore("quiet", &home.roots()).unwrap();
    assert!(dir.join("SKILL.md").is_file() && second.join("quiet").is_symlink());
}

#[test]
fn the_owners_hand_made_archive_restores() {
    let home = Home::new("archive-by-hand");
    let archived = home.archive().join("blog");
    std::fs::create_dir_all(&archived).unwrap();
    std::fs::create_dir_all(home.skills()).unwrap();
    std::fs::write(archived.join("SKILL.md"), "---\nname: blog\n---\n").unwrap();
    let back = home.skills().join("blog");
    let note = format!(
        "# Archived 2026-12-18\n\nNot used since 29 Oct (skill audit); keep the rest.\n\
         Restore: move this folder back to {}\n",
        back.display()
    );
    std::fs::write(home.archive().join("blog.ARCHIVED.md"), note).unwrap();
    let entries = list(&home.roots());
    assert_eq!(entries.len(), 1);
    assert_eq!(
        (entries[0].key.as_str(), entries[0].why.as_str()),
        ("blog", "Not used since 29 Oct (skill audit); keep the rest.")
    );
    restore("blog", &home.roots()).unwrap();
    assert!(back.join("SKILL.md").is_file() && !archived.exists());
}
