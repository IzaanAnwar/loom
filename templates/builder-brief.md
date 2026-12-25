Work: <PREFIX>-n
Kind: builder

# <PREFIX>-n: <the outcome, in one line>

Read first: `loom work show <PREFIX>-n` (the owner's words and the outcome), then the files below.

## Repo and branch
- Repo: <path> (base <branch> at <sha>); branch `<prefix>-n-short-outcome` in worktree <path>.
- One commit per item; the PR body says `Work: <PREFIX>-n`.

## Repo rules (they bind; a hook shows them at your first edit in the repo)
- Rules files: <AGENTS.md, CLAUDE.md, REVIEW.md, DESIGN.md: each one the repo has>.
- Project skills: <the .agents/skills and .claude/skills names that fit this change>.
- `loom review rules <repo dir> --path <file>...` prints what applies; paste its output here.

## The work
<what to build, what is already ruled out, what not to touch>

## Gates
<the tests, lint and checks that must pass, heavy ones under `loom lock run heavy --`>

## Report
End your final report with:
- **Rules:** any rule above you could not follow, and why. Leave it out when there is none.
- **Owner needed:** what waits on the owner, or None.
