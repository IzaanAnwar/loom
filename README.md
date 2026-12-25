# <img src="desktop/brand/loom-mark.svg" alt="" width="64" height="64" align="absmiddle"> loom — agent-first delivery protocol

A lightweight, shared execution system for Claude Code, Codex, and human product engineers. **Pilot first; do not treat installation as enforcement.**

## How it works

**Lifecycle:** understand → plan → approve → create/assign → execute → integrate → verify → update. The plugin's always-on policy tells Claude when to use each skill, so nobody has to remember to invoke them. Planning adapts to the work: small fixes skip it, single-owner work gets one item, and only multi-owner work gets a parent item with children.

**Planning a feature (developer A).** Ask Claude for the feature in plain words, e.g. "Plan expiring-certificate alerts across acme-app and acme-notifier; Bob and Carol are available."
1. `plan-work` reads the code, the open work items and live runs in loom, and the open PRs.
2. It asks only the questions that would change the plan: acceptance, decisions only a human can make, who's available, and who owns integration.
3. It proposes a few work items. Each has one owner, a proof, and an "Owns / touches" area (domains), and real dependencies are "blocked by" links. The plan also has a first checkpoint that wires a thin end-to-end path through all the pieces early. Its evidence fits the work: a QA journey where QA exists, otherwise a contract or integration test.
4. It critiques its own breakdown, then shows a one-table plan.
5. After A approves (a loom decision), it creates the parent item and publishes the children with `loom work decompose --apply`, searching first so nothing is created twice.

**Picking up assigned work (developer B).** B tells their agent "work on <PREFIX>-42", or just "what's next?" (`loom next`).
1. `execute-work` reads the item, its parent, its siblings and their owners, and its blockers. If the blocking work hasn't left a stub or contract to build against, it doesn't start.
2. It starts a run on the item (a subagent prompt with `Work: <PREFIX>-42`, or `loom run start`), which moves it to `in_progress`, within capacity.
3. It fixes whatever it discovers is needed to finish, without asking. Before changing a sibling's "Owns / touches" area (a coordination boundary, not a lock), it checks active work: compatible changes get a heads-up, breaking ones need agreement first. It escalates big decisions (`loom decide ask`) and proposes unrelated ideas separately.
4. It opens a small PR from branch `<prefix>-42-...` with `Work: <PREFIX>-42`; the gh sync moves the item to `in_review`, and it stays there after the merge. Passing QA evidence (`loom evidence add --kind qa_verified`) moves it to `done`; `loom release record` marks it released to prod.
5. The integration owner exercises each checkpoint as soon as its items land.
6. `done` comes only from real evidence of the QA deploy and its checks.
7. If the plan changes, the agent edits the existing items and links; it doesn't pile on new ones.

## Contents
- `AGENTS.md`: the full organization contract (for Codex, and to reference from working repos).
- `loom/`: the `loom` work and run tracker (Rust, SQLite, a local web board). `loom/CONTRACT.md` is its CLI, API and event contract.
- `docs/`: `engineering-lessons.md` (working rules from real builds).
- `hooks/`: the hooks (`hooks.json`, calling `loom hook ...`; `codex-hooks.json` and `codex-wake.ts` for Codex), `core-policy.md` (the always-on digest of `AGENTS.md` for Claude Code) and `loom-session.ts`, the hooks module that wakes idle sessions with the owner's loom actions.
- `skills/plan-work`: adaptive questions and multi-developer work decomposition.
- `skills/review-work`: the review loop (an optional second-model reviewer from `[review.external]`, a fresh Claude reviewer by default); `skills/code-quality-guardian` and `skills/secure-code-guardian`: the quality and security lenses every change is held to.
- `scripts/check-neutral.sh`: fails when one company's org, product or owner name comes back into loom (CI and `make -C loom test`).
- `skills/review-work`: the review loop (up to 3 independent rounds, a fix plan if bugs remain, a fresh final review), the one-PR vs grouped-PR choice, and a database and architecture lens.
- `skills/execute-work`: autonomous execution, coordination, integration, evidence.
- `skills/loom-work`: work items, runs, decisions, evidence, locks and releases in loom.
- `skills/audit-skills`: audits the owner's skills from his history (`loom skills audit`: used, asked for and not used, mistakes recorded with it loaded, overlapping, never used, cost, worth shipping), proposes changes and applies the ones he confirms, recording each in loom.
- `.claude-plugin/plugin.json` and `.claude-plugin/marketplace.json`: Claude Code plugin packaging.
- `templates/`: work item (`checkpoint.md`, used for parents and items), prod release (`release.md`), PR, and QA-verification evidence templates.
- `scripts/merge-when-green.sh`: merges your own PR once loom says it is ready (its checks pass on a head that has the current base), you may merge it (`merge.agent_repos`) and no other live session claims it, then records the merge in loom; with a GitHub issue URL, closes that issue.
- `scripts/pr-metrics.sh`: read-only table of merged PRs (review rounds, CI failures, QA finds, issue-to-merge time), until the board's KPI page replaces it.
- `scripts/statusline.sh`: a status line command: model and effort, context used, session cost and tokens, and the 5-hour and weekly limits, all from Claude Code's input (no loom, no network).

## Install loom (one time per machine)
1. **Build and install:** the Rust toolchain (`brew install rustup && rustup-init -y`), then `make -C loom install` puts `loom` in `~/.local/bin` (keep it on PATH). On Windows (no WSL needed): install Rust with `rustup` and the Visual Studio C++ build tools, then `cargo install --path loom` and keep `%USERPROFILE%\.cargo\bin` on PATH; the board's token goes to the Credential Manager, and after installing a new loom start the board again (`loom ui`), since Windows can't swap a running program. The database is `~/.local/share/loom/loom.db` (`[store] path`), created on first use by a command (never by a hook); `LOOM_DB` points elsewhere (tests and trials). The config names the database, so terminals, `loom serve` and sessions must see the same HOME and XDG_CONFIG_HOME; `loom doctor` flags a second database, and `make install` refuses to start a fresh one while another exists and no config does (FORCE=1 overrides).
1. **Configure:** run `loom config init` in one of your clones. It writes `~/.config/loom/loom.toml` from `gh api user` (you), the `origin` remote (your org and repo) and the clone's parent (where clones live). Add the rest with `loom config set` (`gh.repos.<key>`, `team.members`, `deploy.repos.<key>`) or `loom config edit`; `loom config show` lists every value and where it comes from. loom talks to GitHub only through your own `gh` login and never stores a token.
2. **The board:** `loom ui` starts the local server if needed (127.0.0.1 only, with a token cookie) and opens the board. The home screen answers Needs me (decisions and gates from every session), Live now (sessions, subagents, teammates; stopped runs first with a resume command) and Up next, above the kanban with proof progress. Item pages show the lineage: issues, PRs, checks, reviews, deploys, tags and prod. While it runs, the server syncs GitHub every 2 minutes and right after a push, a PR or a merge; without it, the sessions' own tool calls start the same sync on that interval. A failing or stalled sync shows as a strip. `pnpm -C web demo` shows the same board on fixture data at http://localhost:5180.
3. **States** are derived from events: a run starts (`in_progress`), the PR opens and merges (`in_review`), passing QA evidence (`done`), a prod release (`released_in`). The owner overrides by dragging a card; agents can't set derived states.
4. **Capacity** has defaults in `loom/loom.toml`, changed in your config: 4 builders, 6 PRs and approvals awaiting the owner, 8 team reviews, a stop at 85% of the weekly usage window, exclusive `heavy` and `qa` locks, and advisory domains (billing, auth, schema).
5. **GitHub:** install `gh` and authenticate it (`gh auth status`). The server's gh sync reads every open PR of the configured repos once a minute; others' PRs show read-only. Repos whose engineers keep GitHub issues are synced read-only with `loom import gh-issues --repo <owner>/<repo>`.
6. **Branches and PRs:** `<prefix>-123-short-outcome` (lowercase, the id first) and `Work: <PREFIX>-123` in the PR body. A partial PR uses a branch without the id and `Part of <PREFIX>-123`.

### Owner proof
Owner acts typed in a terminal (full access, the vault, `session work-as`, Jira writes) ask the system to confirm it is you, once per command. On macOS and Linux a process without a terminal, such as an agent's shell, is refused before any prompt; on Windows an agent's process can still make the Windows Hello prompt appear (it can't pass it without you). The board always works instead, proven by its sign-in.

| System | What loom asks | Setup |
|---|---|---|
| macOS | Touch ID or the Mac password | none |
| Windows | Windows Hello: fingerprint, face or PIN | Windows Hello set up in Settings, Accounts, Sign-in options |
| Linux under WSL | Windows Hello, through Windows PowerShell at `/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe` | Windows Hello set up on the Windows side; the C drive at the default `/mnt/c` |
| Linux | your system password prompt (polkit asks for your own password; in a terminal without a desktop prompt, it asks in the terminal) | polkit installed, then once: `sudo install -m 0644 loom/owner-proof/org.loom.owner-proof.policy /usr/share/polkit-1/actions/` |

Without the check (not set up, cancelled, timed out, or another system) the act is refused, nothing is done, and the message points to the board. loom runs on macOS, Linux and Windows, natively or under WSL.

Where Windows and Linux are weaker than macOS (kept as built, D-1102):
- **The Linux terminal prompt is weaker than Touch ID.** Without a desktop prompt, polkit asks for your password in the terminal. A program that holds that terminal (an agent running loom under `script`, say) can type the password itself if it knows it. A Mac's dialog can't be typed into by a program. A polkit rule that says yes without asking (some systems let the admin group do anything) also lets the check pass with no prompt at all.
- **The board's token is easier to read on Windows and Linux.** On macOS the Keychain asks before any other program reads it. The Windows Credential Manager and the Linux Secret Service don't: any program running as you can read the token, and with it act as you on the board. loom's hooks stop an agent's direct reads, not a script it writes and runs.
- **Search reads every Claude account folder on the laptop** (`[search] accounts`, default `~/.claude*`): if two people share one login, each sees the other's prompts in search, labelled as their own. To search only yours: stop the board (`loom serve`), set `accounts = ""` (no account folders) and point `[search] transcripts` at your own folder's `projects/*` (the default is `~/.claude/projects/*`), run `loom search reindex`, then start the board again.

## Claude Code distribution

Install from Claude Code:
```
/plugin marketplace add <owner>/<this repo>
/plugin install loom@loom
```
To roll it out to everyone, an org admin adds this to managed settings (server-managed settings, MDM, or `managed-settings.json`). A private fork needs GitHub access on each engineer's machine.
The plugin was renamed to `loom`. A config dir with it installed under an older name (`[plugin] legacy` in the config) moves with `loom plugin update`: it adds the `loom` marketplace from the old one's source and installs `loom@loom`, then disables the old plugin: new sessions load only `loom`, and running sessions keep the old hooks because its files stay. A session that still loads both runs only loom's hooks (the old plugin's `loom hook` calls stand down while `loom@loom` is installed in that config dir). Once every session there has restarted, remove the old one as `loom plugin status` says.
```json
{
  "extraKnownMarketplaces": {
    "loom": { "source": { "source": "github", "repo": "<owner>/<this repo>" } }
  },
  "enabledPlugins": { "loom@loom": true }
}
```
Bump `version` in both `.claude-plugin/plugin.json` and `.claude-plugin/marketplace.json` whenever skills, hooks or scripts change, so installed copies update.

### What is distributed, what is enforced, what stays in each repo

**Centrally distributed by the plugin:**
- **Core policy, always on.** `hooks/core-policy.md` (about 1.6 KB; a test caps it) is injected by a `SessionStart` hook when a session starts, after `/clear`, and after compaction. It is not re-injected on resume, because the conversation already contains it. It is a short digest of `AGENTS.md` that points to the skills; keep the two in sync.
  - Claude Code does **not** load a plugin's root `CLAUDE.md` or `AGENTS.md`, and the plugin manifest has no instructions field. A hook is the supported route. A skill can't do this job, because skills load only when invoked.
- **Skills** (`plan-work`, `execute-work`, `review-work`, `loom-work`). Loaded on demand. The policy tells Claude when to use them, so engineers don't have to remember.
- **The scripts and templates**, which the skills reference inside the installed plugin. The `loom` binary is installed separately (Install loom above).

**Actually enforced:**
- **Only by managed settings.** Managed `enabledPlugins` keeps the plugin, and so the policy hook, switched on: users can't disable it, and it is exempt from `allowManagedHooksOnly`.
  - Sessions started with `--bare` or `--safe-mode` load no plugins or hooks.
  - Without managed settings, the plugin is opt-in per engineer.
- **The policy itself is guidance, not enforcement.** Claude treats it as context.
  - `loom evidence add --kind qa_verified` refuses an incomplete evidence file, `loom gate check` an open gate, and the PreToolUse hook a raw `gh pr merge` or an unwrapped heavy run; all only where loom and the hooks are installed.
  - Hard gates (required reviews, CI checks, deploy permissions, branch protection) must live in GitHub and your CI/CD.

**Repository-specific (not replaced by the plugin):**
- **Each repo's own instructions.** `CLAUDE.md`, `AGENTS.md` (Claude Code reads `AGENTS.md` itself when a repo has no `CLAUDE.md`) and `.claude/` settings load as usual. The policy says to follow them where they are stricter or more specific.
  - Tested with a repo `CLAUDE.md` and with an `AGENTS.md`-only repo: both were read alongside the policy.
- **Each repo's workflow.** Branching, deployment, QA environments, invariants and test commands belong in that repo's instructions.
- **Don't print `AGENTS.md` from a hook** in a working repo. Claude already reads it, so the hook would add a second copy.

### Owner attention hooks
- Enabled with the plugin (`/plugin install loom@loom`, then restart or `/reload-plugins`); they call `loom hook ...` and fail open when `loom` is missing.
- `SessionStart` adds the brief (at most 15 lines): the owner's rules, what the session owns, its open questions to the owner, stopped runs to resume and its messages. `UserPromptSubmit` adds only what is new since: owner items, owner notes and messages, at most about 4 KB of them.
- A question asked with AskUserQuestion goes to Needs you in the app instead of a pop-up. The agent carries on, and the answer arrives as a prompt in its session.
- Decisions are one table per machine, shared by every project and worktree: `loom decide ask|wait|answer|done|drop|list`. Subagents ask and wait themselves; the orchestrator lifts their "Owner needed:" items into its block.
- An owner action on the board (an answer, a comment, an edit, a move) reaches the asking session, or the item's live run, or the orchestrator (`loom session claim-orchestrator`), as one prompt within seconds; a dead session's actions show at the next session start.

### The loom room
Every session and subagent is in one room: `loom room who` (and the board's Room page) shows who is busy, idle or quiet, on what, and waiting on what. `loom room say|ask|reply|handoff|ack` sends typed messages; a busy member reads them after its next tool call (PostToolUse), an idle one is woken by the hooks module, `ask --wait` returns the matched reply, and an accepted handoff moves the item's claims. Credentials are refused (`loom room secret` asks the owner to paste one into a session). Proof: `tests/room-proof.sh`.

### Hooks module
`hooks/loom-session.ts` (listed under `modules` in `hooks/hooks.json`) has no UI; the board is loom's only interface. It does what the shell hooks can't: it polls `loom inbox` and sends the owner's board actions and room messages to an idle session as one prompt, sends a resume prompt after a turn that ended on an API error (with backoff) or a usage limit (after its reset), never to a session the process moved to with `/resume`, naming the subagents that stopped the same way with the SendMessage to send, binds a subagent to the item its `Work: <PREFIX>-n` line names (`loom run bind`), and records turn tokens (input, output, cache reads and writes, and the model) and the 5-hour and weekly usage windows (`loom usage`); an ended run is then counted exactly from its transcript (`loom usage count`). Test: `claude plugin test .`.
- **Enable:** install or update the plugin (`claude plugin marketplace update loom`, then `claude plugin update loom@loom`, or `loom plugin update` for every config dir) and restart. Hooks modules are early access in Claude Code: a session that does not load them still runs the shell hooks, and Home and Now show it as unreachable ("no wake module") with the fix.

## Codex distribution
**Codex sessions are room members like Claude Code ones** (Codex CLI 0.172+ with `hooks` on, its default). `loom plugin update` installs the plugin into the Codex home too (`.codex-plugin/plugin.json`, from the marketplace in `.agents/plugins/marketplace.json`). Codex runs a plugin's hooks only once you trust them: `/hooks` in the CLI, or Settings > Hooks in the app, once per plugin version. Then each Codex session runs the same `loom hook` entry points (`hooks/codex-hooks.json`): it joins the room with a name, shows what it is doing in `loom room who`, reads room messages and owner actions after its tool calls and with each prompt, and its shell commands act as that session (Codex sets `CODEX_THREAD_ID` in them). Its writes need loom's data directory writable from Codex's sandbox (`writable_roots`). Waking an idle session: `hooks/codex-wake.ts` (Node 24.2+ on PATH) runs beside each session with the hooks module's own wake rule and prompt, and submits through `codex queue`, which runs the prompt as the session's next turn; it ends with the session's Codex process.

In each working repository, include a short root `AGENTS.md` referencing the organization policy and relevant repo rules. Codex discovers repo skills under `.agents/skills/`; for a local pilot, install or symlink these skill directories there, or into `~/.agents/skills/`. Do not assume the central repo's root `AGENTS.md` is automatically loaded when working elsewhere. Codex can use the same `SKILL.md` content.

## Pilot
- Run `plan-work` on one *real, complex* checkpoint and a *small bug*. Verify questions are proportional.
- Assign two developers to independent workstreams; have each separate agent read the same work records. Test conflict detection and coordination.
- Run `execute-work` and record evidence with `loom evidence add`; check the item's state and trail on the board afterwards.
- Measure time from PR merge to QA-verified checkpoint; ensure the agent never labels deployed-only work as verified.
- Adjust the policy only for actual failure modes; avoid adding new roles, tools, or fields by default.

## Constraints
No automatic production deploys, mass item creation, unrestricted agent credentials, or autonomous overriding of financial/registry/compliance safeguards. This repo provides policy and helpers, **not** a complete GitHub webhook synchronization or QA verification engine. Those can be built when the pilot identifies specific needs.
