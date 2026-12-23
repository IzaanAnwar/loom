---
name: audit-skills
description: Audit the owner's agent skills from his real history and fix them. Runs `loom skills audit` (which skills are used, which he asked for and the agent did not use, which have more mistakes recorded with them loaded, which overlap, which are never used, what each costs in context, which are worth shipping in loom), proposes per skill to keep, update its description or rules, merge, archive, or make it an always-on rule, and applies only what the owner confirms in that run, recording each change in loom. Use when the owner asks to audit, clean up, prune or review his skills, asks why a skill is not used, or says a skill keeps making things worse.
---

# Audit the owner's skills

The numbers come from `loom skills audit`, never from your impression of the history. You read its evidence, propose, show, and change only what the owner confirms. You never delete a skill file.

## 1. Run the audit

```
loom skills audit                       # the sections below, as text
loom skills audit --json | jq '.skills[] | select(.flags | index("asked_not_used"))'   # rows, read from the pipe
loom skills audit --since 2026-11-01
```

Read the JSON from the pipe (or keep it in your context) rather than a file.

Transcripts hold whoever typed into them, so the audit reads only the folders the owner chose: `[skills] claude` (his Claude account folders, or a glob) and `[skills] codex` in loom.toml, or `--claude-dir` / `--codex-dir`. When the report starts "Read no transcripts", ask him which account folders are his (a `loom decide ask` with the folders as options) and pass them as flags for this run; setting `[skills]` is his.

Only sessions whose transcript sits in a chosen folder count; transcripts behind a link are not read. It reads those transcripts (a Skill call counts once its result came back without an error, as the skill of that name the session could see; a Codex read of a SKILL.md once the call's output holds a line of that skill's text that no other skill has, so a read thrown away or failed is no use, and a skill with no line of its own counts only when Codex attaches it), loom's database without changing anything on disk (a closed database as unchanging, a live one through its log with the shared-memory index read-only): its `skill.invoked` events for those sessions (one whose tool-use id the transcript holds is that call, not a second use; one without an id is left out), their mistakes and earlier changes; and the installed skills in the folders he chose: his accounts' and their plugins', `~/.codex/skills`, `~/.agents/skills`, and his `[skills] projects` (a folder a log names is never read). It prints skill ids, counts, dates and how many words a prompt had, never a word of what it said. A project is named only when it is one of his `[skills] projects` or `[gh]` repos, else `other`; every invoked name that is neither installed nor archived through loom counts in one `(not installed)` row. A skill archived through loom keeps its history: a read of its old folder still counts for it. A read of any other folder is no skill's.

What each section means:
- **Asked for and not used**: a prompt of his asked for the skill explicitly (`/name`, `/plugin:name` or `$name` anywhere in it, or "use the X skill" / "use X skill"; not with "don't", "not", "never" or "no" within the two words before it in its clause) and it did not come in within that turn or the next two. Every ask in a prompt counts, each skill once. `/plugin:name` is answered only by that plugin's skill; a bare name means the skill of that name the session could see (its account's, its project's, or Codex's shared `~/.agents`). A name said in passing is not counted. Each case has its date, project and the prompt's length; to see what he wrote, open that session yourself. "Loaded earlier in the session" means it may still have been in context: weigh those less.
- **Looks harmful**: loom recorded at least three mistakes with the skill loaded, and at least twice as many per session as in the sessions that could have loaded it (the same accounts, its projects, for a Codex skill the Codex sessions) and never did (at least three of those to compare with). Only mistakes whose recorded `loaded` list holds the skill count against it. Both sample sizes and each mistake's date, project and kind are printed. This is correlation: read the cases before you blame the skill. A skill used for hard work sees more mistakes because the work is hard.
- **Never invoked**: installed, no invocation in the history read. That is all it says: why it was not picked is for you to find in its description and his prompts.
- **Same text under several ids**: copies of one file under different ids (a Codex skill and a plugin's, say) are one skill: a read of either counts for the copy read, the group is listed once with its members and their uses together, and a member that was never used itself is flagged `copy_in_use` while any member is used. Never propose archiving a member of a used group; to drop the duplicate, say which copy stays and why.
- **Overlaps**: `same_name` (two skills invoked by one name, often a user copy and a plugin's), `description` (descriptions that share at least five distinctive words, two fifths of the shorter one, listed; read both to see whether they compete), and how often both came into one turn.
- A skill installed in more than one place (two Claude accounts, Codex) is one row; its other copies are listed, marked `(differs)` when their text is not the same. An edit must reach every copy.
- **Most used**, **Invoked but not installed now**, **Worth shipping in loom**, and **Changes from earlier audits** (each change's numbers before and after it).

## 2. Read the evidence

For every skill you will propose to change, open its SKILL.md and the cases. For overlaps, read both files side by side and quote the lines that conflict (one says springs, the other says no springs). For "asked and not used", find the prompt in that session (`loom search`, or the transcript) and say why the skill's description did not match his words; quote them to him only in your reply, never into a file or loom record. For "looks harmful", open each listed mistake (`loom mistake show <id>`) and read the rules of the skill it had loaded.

## 3. Propose, per skill

One proposal each, with its evidence (the numbers and two or three cases):
- **keep**: used and helping; nothing to do.
- **update**: rewrite the description so it triggers on the words he actually uses (from his asks), or fix the rules that the recorded mistakes point at. Show the before and after text.
- **merge**: overlapping skills become one; say which survives and which lines move.
- **archive**: `unused` (not `copy_in_use`), or harmful even though it is a good skill. Archiving moves every install into `skills-archive/<key>/` beside its skills folder with a record of what moved; it is restored with one command.
- **always on**: he keeps asking for it and it still is not used: its rule belongs in CLAUDE.md or a loom rule (`loom rule add`), not in a skill the model may skip.

Before asking, record the decision in loom so it waits on the board too, with one option per proposal and its exact command:

```
loom decide ask "Skill audit <date>, from <your session>: which changes to apply" \
  "Which of these skill changes should I apply?" "Each applies only what you pick; nothing is deleted" \
  --situation "<numbers behind the proposals>" --work <the item this audit runs under, ITEM-n> \
  --option "Archive quiet-tool" --does "moves <folders the dry run listed> (plan 3f2a9c01d4e5b6a7)" \
  --option "Update alpha-review's description" --does "<before -> after, then loom skills record ...>"
```

For each archive, run `loom skills archive <id> --why "..." --dry-run` first and put the folders it lists and its plan hash in the option: every install of the skill moves (each Claude account, Codex, a second link), under one key.

Show the "Needs you" block with that decision, then ask with AskUserQuestion (multiple choice, one option per proposal, the recommended first). Record his picks with `loom decide answer <D-n> "<the options he picked>"`. Apply only those, in this run, then `loom decide done <D-n>`.

## 4. Apply and record

- Archive: `loom skills archive <id> --why "<evidence in a sentence>" --expect <hash>`, with the hash of the dry run he approved. If an install was added or removed since, the plan's hash differs and the archive is refused (exit 3) with nothing moved: dry-run again and ask again. It prints the key (the folder's name, `-2` and on when any chosen account's archive holds it). Each account's installs move to `skills-archive/<key>/skills/` beside its skills folder, with `record.json` (what moved; restore follows it) and `ARCHIVED.md` (when and why, for him to read). `loom skills archived` lists them; `loom skills restore <key> --why "..."` brings back every install archived under that key. An entry he archived by hand (`skills-archive/<name>` beside `<name>.ARCHIVED.md`) is listed as legacy and restored with `--legacy` into the `skills/<name>` beside it; his note stays. An entry an interrupted archive or restore left (`incomplete` in `archived`) keeps its record; `restore <key>` finishes it once whatever blocked it is cleared, and an entry that still holds other files is kept, record included. Archive and restore run on macOS and Linux only. A dated folder of old skills with no note is not an archive entry: restore those by hand.
- Edit a SKILL.md in the owner's own folders directly, then record it: `loom skills record <id> --change update|merge|always_on|keep --why "..." --file <path>`.
- A plugin's skill (`plugin:name`) or a tool's bundled skill is not his to edit in place: an update made there is overwritten by the next plugin update. Say which file would change and where its source is; for loom's own skills, that is a PR to loom.
- Never delete a skill file, and never change a file outside the owner's folders without naming it first.

The next audit shows each recorded change with its numbers before and after, so you can tell whether it helped.

## 5. Skills worth shipping in loom

The audit lists skills used often, not flagged harmful, and not loom's own. For each it gives the author and licence, the private values in it (home paths, emails, names from the config, item ids) that must become settings, and the programs it needs. Propose the move to the owner with that list; move nothing before he has seen it. Third-party skills ship only when their licence allows it, credited in `THIRD_PARTY_NOTICES.md`: the audit allows only an exact permissive SPDX id the skill or its plugin declares; a LICENSE file alone is for the owner to read and confirm.

End your report with what changed (each with its `loom skills record` or `archive` line), what he declined, and "Owner needed:".
