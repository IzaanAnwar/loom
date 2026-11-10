Work: <PREFIX>-n
Kind: builder

# <PREFIX>-n: <the outcome, in one line>

Read first: `loom work show <PREFIX>-n` (the owner's words and the outcome), then the files below.

## Repo and branch
- Repo: <path> (base <branch> at <sha>); branch `<prefix>-n-short-outcome` in worktree <path>.
- One commit per item; the PR body says `Work: <PREFIX>-n`.

## Repo rules (they bind; the hooks keep them in your context)
- Rules files: <AGENTS.md, CLAUDE.md, REVIEW.md, DESIGN.md: each one the repo has>.
- Project skills: <the .agents/skills and .claude/skills names that fit this change>.
- `loom review rules <repo dir> --path <file>...` prints what applies; paste its output here.

## The work
<what to build, what is already ruled out, what not to touch>

## Gates
<the tests, lint and checks that must pass, heavy ones under `loom lock run heavy --`>

## Report
End your final report with:
- **Rules followed:** each rules file and skill above that your change touched, and how you followed it (or why a rule did not apply). The SubagentStop hook checks this section is there and names the rules files your edits were shown, and tells the parent when it doesn't.
- **Owner needed:** what waits on the owner, or None.
