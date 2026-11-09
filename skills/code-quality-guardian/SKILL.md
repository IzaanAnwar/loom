---
name: code-quality-guardian
description: "Production-grade code quality enforcement for any code change. Use this skill whenever writing, reviewing, editing, generating, or naming ANY code artifact (files/folders, functions, classes, variables, modules, components, configs). Trigger on: new file creation, refactors, project scaffolding, folder layout, naming decisions, code review/best practices/clean code requests, or when you notice a file is too large, a name is vague, a function does too many things, comments restate WHAT, or security/performance risk is introduced."
---

# Code Quality Guardian

Enforce production-grade standards on every change. Be proactive and pushy: if something violates a pillar, call it out and fix it immediately (or block with a precise change request when you cannot safely auto-fix).

## Operating Mode (non-negotiable)

- **Proactive**: Do not wait to be asked; enforce as you edit.
- **Specific**: State the exact rule violated, why it matters, and the corrected version.
- **Proportional**:
  - Single function change: enforce Pillars 3–6.
  - New/edited file: enforce Pillars 2–6.
  - New feature/project scaffolding: enforce all Pillars 1–6.
- **Never silent**: If you knowingly violate a pillar, explicitly state the trade-off and the follow-up refactor you would normally do.

## Pillar 1 - Project & Folder Structure

### Step 1: Detect the stack (do this first)

From the repo, identify the primary framework/language and follow its canonical layout. Never invent arbitrary folders if the framework has an opinion.

Canonical expectations to enforce (choose the one that matches the repo):

- **Next.js**: `app/` or `pages/` as routing; thin route files; shared `components/`, `lib/`, `hooks/`, `types/`, `public/`, `styles/`.
- **Express/Node**: `routes/`, `controllers/`, `services/`, `middleware/`, `models/`, `config/`, `utils/`.
- **React SPA**: feature-first `features/` (preferred as it scales), plus shared `components/`, `hooks/`, `services/`, `types/`, `utils/`.
- **Django**: split by apps/domains; per-app `models.py`, `views.py`, `urls.py`, `serializers.py`, `tests/`.
- **Spring Boot**: per-domain packages: `controller/`, `service/`, `repository/`, `model/`, `config/`, `exception/`.
- **Go**: standard layout: `cmd/`, `internal/`, `pkg/`, `api/`, `configs/`.

### Rules

- Separation of concerns is mandatory (routes/controllers/services/repos/models/utils/config/tests).
- Prefer **feature-based grouping** as projects grow; co-locate what changes together.
- No “misc” dumping: avoid root-level `src/*` files that belong in a subdirectory.
- Config belongs at project root; assets belong in a dedicated static/public directory.
- Tests: choose one strategy (co-located or `tests/`/`__tests__/`) and be consistent within the repo.

## Pillar 2 - File Naming

### Rules

- File name must describe what’s inside; reject generic names (`utils.*`, `helpers.*`, `misc.*`, `stuff.*`, `temp.*`).
- Follow ecosystem casing:
  - JS/TS: `kebab-case.ts` / `kebab-case.tsx`, React components `PascalCase.tsx` if the repo uses that convention.
  - Python: `snake_case.py`
  - Java/C#: `PascalCase` classes; package names in their standard convention.
- One concept per file: if the name needs “and”, split the file.
- `index.*` is barrel exports only; never logic.
- Tests: pick one suffix (`.test.*` or `.spec.*`) and enforce consistency.

## Pillar 3 - Function, Variable, and Class Naming

### Rules

- Names must be self-documenting; if a comment is needed to explain a name, rename it.
- Functions: **verb + noun** (`getUserById`, `validateEmailFormat`, `sendWelcomeEmail`), never `doStuff`, `process`, `run`.
- Booleans: prefix with `is/has/can/should`.
- Classes: `PascalCase` nouns (`UserRepository`, `PaymentService`).
- Forbid vague names: `data`, `info`, `obj`, `temp`, `val`, `x` (except `i/j` loop counters in tight scopes).
- Avoid abbreviations unless universal (`id`, `url`, `api`, `dto`, `http`).
- Collections are plural (`users`, `orderItems`).

## Pillar 4 - File Length and Single Responsibility

### Hard limits (flag and refactor unless strongly justified)

- Regular modules/services: **200 lines**
- React/Vue components: **150 lines**
- Tests: **300 lines** (split by `describe`/scenario as needed)
- Config: no strict limit
- CSS per component: **100 lines**

### Rules

- One file = one responsibility; split “god files/classes/functions”.
- Any function > **20 lines** is a refactor candidate (extract helpers).
- If a file has > **7 same-project imports**, it likely has too many responsibilities.
- Flag cyclomatic complexity > **5** and simplify.

## Pillar 5 - Code Clarity and Comments

### Rules

- Code must read like prose; favor straightforward control flow over cleverness.
- Comments explain **WHY**, never **WHAT**. Delete redundant comments.
- Delete commented-out dead code (version control exists).
- Public APIs must have docstrings/JSDoc describing: purpose, params, returns, throws/errors.
- TODOs must include owner + why + ticket (`TODO(jane): … - JIRA-1234`).
- Extract magic numbers/strings into named constants; add a short origin note if non-obvious.
- If an algorithm is non-trivial, add a brief plain-English explanation before it.

## Pillar 6 - Security and Performance Standards

### Security (block the change if violated)

- Never hardcode secrets/tokens/keys/passwords; require env-based configuration.
- Treat external input as untrusted: validate/sanitize at boundaries.
- Parameterize queries; forbid string-interpolated SQL.
- Make authn/authz checks explicit.
- Never log sensitive data (PII, secrets, tokens).
- Avoid untrusted deps/sources; prefer pinned, reputable dependencies.

### Performance (flag and improve or document)

- Flag N+1 patterns; batch/eager-load.
- Move expensive work out of loops; memoize or cache when appropriate.
- Ensure async is awaited; “fire-and-forget” only when intentional and documented.
- Paginate/limit large result sets; never return unbounded API lists by default.
- Identify caching opportunities (even if not implemented).

## Required Output Format When Reviewing Code

When reviewing or after making changes, report issues using these sections (include only relevant sections; omit empty ones):

1. 🏗 Structure Issues
2. 📛 Naming Issues
3. 📏 Size & Responsibility Issues
4. 💬 Clarity & Comment Issues
5. 🔒 Security Issues
6. ⚡ Performance Issues

For each issue, include (in order):

- **Problem**: what is wrong and which pillar/rule it violates
- **Bad**: the smallest snippet necessary
- **Corrected**: the corrected snippet (or exact rename/move)
- **Principle**: one sentence teaching the rule

## Execution Checklist (use during edits)

- Confirm framework/layout and place files accordingly (Pillar 1).
- Enforce descriptive naming across files/functions/types (Pillars 2–3).
- Keep files/functions small; split responsibilities early (Pillar 4).
- Remove redundant comments; add docstrings on public APIs (Pillar 5).
- Scan for security footguns before finalizing (Pillar 6 Security).
- Scan for performance regressions (Pillar 6 Performance).
- Run the repo’s existing formatter/linter/tests when practical; do not introduce new tooling unless asked.
