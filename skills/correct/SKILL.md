---
name: correct
description: Turn repeated mistakes into checks that make them impossible. Reads a repo's mistake classes in loom (`loom mistake classes`), names the layer that should have caught each one, fixes it there at the strongest level that works (architecture, then types, lint or CI, a test, a hook, and REVIEW.md, AGENTS.md or CLAUDE.md last), proves the new check fails on the class's real past mistake, and records the enforcement. Use when loom opens a "Make … impossible" item (the repeat rule), when a class leaks, when the owner flags a correction, or for a weekly pass over a repo. Mostly for code defects; not for one-off bugs.
---

# Make a repeated mistake impossible

A mistake that happened twice will happen again unless something stops it. A rule in a doc is the weakest stop: agents miss it. This skill replaces rules with checks.

Follow the repo's own `AGENTS.md`, `CLAUDE.md` and project skills. Use one commit per class.

## 1. Read the classes

```
loom mistake classes --repo <repo>
loom mistake list --class MC-n
loom mistake show MK-n
```

Work on the open classes, leaks first, then the ones with the most escapes. Read each mistake's facts: the files, the PR that caused it (`caused_by`), the run or review that caught it, the layer that caught it (`caught_at`), and the fix if one exists. Agents' notes are claims, not facts.

## 2. Name the layer that should have caught it

Each change passes the layers in loom.toml (`[[layer]]`): pre-PR, AI review, security review, CI, council, QA, release, prod. Pick the earliest layer that could have caught the class's mistakes and record it on each:

```
loom mistake note MK-n --should-catch-at <layer>
```

The board's Layers table then counts every later catch as that layer's leak. Put the new check in that layer.

## 3. Pick the strongest level that works

Try each level in this order. Take the first one that can hold the class:

1. **Architecture.** Give each piece of state one owner and one supported way to change it, and delete the old way. For example, one function hands out migration numbers, so no two branches pick one by hand.
2. **Type.** Make the bad state impossible to write: a newtype, an enum instead of a string, a constructor that checks.
3. **Lint or CI.** A check that fails the build. Its error message names the fix.
4. **Test.** It fails when the behaviour breaks, not when the internals change.
5. **Hook.** A loom hook that blocks or warns at the moment the mistake would happen.
6. **REVIEW.md, AGENTS.md, CLAUDE.md or a skill.** Last, and only when the class has repeated and a check has been shown not to work.

For a guard that keeps tripping (the board's Guards panel, "missing: build the lever"), the fix is usually a supported command for what agents keep trying, not another block.

A class that leaked already has a check that missed. The next one must be stronger: `loom mistake classes` shows the lowest level loom accepts.

## 4. Prove it

Run the new check against the class's real past mistake: check out the commit before the fix, revert the fix, or replay the input. The check must fail there and pass on the fixed code. Keep the command and its output. A check you didn't see fail proves nothing.

## 5. Record it

```
loom mistake class MC-n --enforced architecture|type|lint|test|hook|skill|doc --ref <commit|PR|file> --proven-by MK-n
```

A class that can no longer happen at all can be retired: `loom mistake class MC-n --retire`.

## 6. Report

For each class, give (each id with what it is in plain words next to it, never a bare id):

- the class and its evidence (`MK-n` ids and links);
- the layer that should have caught it, the level you chose and the check's ref;
- the proof: the command and the failing output on the past mistake;
- why each stronger level didn't work.

When the item came from the repeat rule, record the result on that item as usual (PR, review, evidence).
