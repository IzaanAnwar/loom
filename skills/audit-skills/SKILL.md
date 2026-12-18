---
name: audit-skills
description: Audit the owner's agent skills from his real history and fix them. Runs `loom skills audit` (which skills are used, which he asked for and the agent did not use, which are followed by corrections or mistakes, which overlap, which no prompt reaches, what each costs in context, which are worth shipping in loom), proposes per skill to keep, update its description or rules, merge, archive, or make it an always-on rule, and applies only what the owner confirms in that run, recording each change in loom. Use when the owner asks to audit, clean up, prune or review his skills, asks why a skill is not used, or says a skill keeps making things worse.
---

# Audit the owner's skills

The numbers come from `loom skills audit`, never from your impression of the history. You read its evidence, propose, show, and change only what the owner confirms. You never delete a skill file.

## 1. Run the audit

```
loom skills audit                  # the sections below, as text
loom skills audit --json > /tmp/skills-audit.json   # every row
loom skills audit --since 2026-11-01
```

It reads loom's records read-only (`skill.invoked` events, his indexed prompts, mistakes, earlier changes), the Claude Code transcripts of every account, Codex sessions, and every installed skill: the owner's (`~/.claude/skills`, `~/.agents/skills`, `~/.codex/skills`), plugins', and projects'. It prints skill names, counts, dates and short masked quotes of the owner's prompts; nothing else from a transcript.

What each section means:
- **Asked for and not used**: a prompt of his asked for the skill (`/name` or `$name` in a sentence, "use the X skill", "run X", "do an X") and it did not come in within that turn or the next two. A name said in passing is not counted. Each case has its date, project and his words. "Loaded earlier in the session" means it may still have been in context: weigh those less.
- **Looks harmful**: in the turns the skill came into, his next prompt corrected the agent ("no, …", "that's wrong", "stop") at least twice as often as in other turns, or loom recorded at least twice the mistakes per session with it loaded. This is correlation: read the cases before you blame the skill. A skill used for hard work is corrected more because the work is hard.
- **Never invoked**: installed, no invocation in the history read. "No prompt matches its description" means its description shares no distinctive words with anything he asked: the model cannot pick it.
- **Overlaps**: `same_name` (two skills invoked by one name, often a user copy and a plugin's), `same_text` (two copies of one file), `description` (descriptions built from the same words, so they trigger on the same requests), and how often both came into one turn.
- A skill installed in more than one place (two Claude accounts, Codex) is one row; its other copies are listed, marked `(differs)` when their text is not the same. An edit must reach every copy.
- **Most used**, **Invoked but not installed now**, **Worth shipping in loom**, and **Changes from earlier audits** (each change's numbers before and after it).

## 2. Read the evidence

For every skill you will propose to change, open its SKILL.md and the cases. For overlaps, read both files side by side and quote the lines that conflict (one says springs, the other says no springs). For "asked and not used", read the skill's description and say why it did not match his words. For "looks harmful", read the rules the corrected turns followed.

## 3. Propose, per skill

One proposal each, with its evidence (the numbers and two or three cases):
- **keep**: used and helping; nothing to do.
- **update**: rewrite the description so it triggers on the words he actually uses (from his asks), or fix the rules that the corrections point at. Show the before and after text.
- **merge**: overlapping skills become one; say which survives and which lines move.
- **archive**: unused, or harmful even though it is a good skill. Archiving moves the folder to `skills-archive/` beside it with a note; it is restored with one command.
- **always on**: he keeps asking for it and it still is not used: its rule belongs in CLAUDE.md or a loom rule (`loom rule add`), not in a skill the model may skip.

Ask the owner with AskUserQuestion which proposals to apply (multiple choice, one option per proposal, the recommended first). Apply only the ones he picks, in this run.

## 4. Apply and record

- Archive: `loom skills archive <id> --why "<evidence in a sentence>"`. Restore: `loom skills restore <id> --why "..."`.
- Edit a SKILL.md in the owner's own folders directly, then record it: `loom skills record <id> --change update|merge|always_on|keep --why "..." --file <path>`.
- A plugin's skill (`plugin:name`) or a tool's bundled skill is not his to edit in place: an update made there is overwritten by the next plugin update. Say which file would change and where its source is; for loom's own skills, that is a PR to loom.
- Never delete a skill file, and never change a file outside the owner's folders without naming it first.

The next audit shows each recorded change with its numbers before and after, so you can tell whether it helped.

## 5. Skills worth shipping in loom

The audit lists skills used often, rarely corrected after, and not loom's own. For each it gives the author and licence, the private values in it (home paths, emails, names from the config, item ids) that must become settings, and the programs it needs. Propose the move to the owner with that list; move nothing before he has seen it. Third-party skills ship only when their licence allows it, credited in `THIRD_PARTY_NOTICES.md`.

End your report with what changed (each with its `loom skills record` or `archive` line), what he declined, and "Owner needed:".
