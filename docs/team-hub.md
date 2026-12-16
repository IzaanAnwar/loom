# The team hub

The hub is one small server (`loom hub serve`) that holds the team board, the team room and team insights. Each
laptop keeps its own loom and stays the source of truth; it links to the hub and sends only shared facts (item
stages, PRs, deploys, releases, owner questions, usage totals: see "What leaves a laptop"), never code, chats or
transcripts. Secrets and files
between people go end-to-end encrypted: the hub holds only ciphertext it can't open. If the hub is
down, laptops keep working and catch up later.

## What leaves a laptop

The hub is where people are given features and modules and where the team sees progress. A card (TEAM-n) is a
feature or one of its modules: its title, description, priority, target date, assignee, repo, Jira key and release
notes (deploy order across repos, say) are set on the hub. Assigning a card puts it on the assignee's laptop as an
item; the agents' items under it stay on that laptop and roll up. A card moves only by the facts below, never by
hand: Shaping (no item under it yet), Building, Waiting (on a person, an owner decision or something outside),
On QA (merged), Verified (QA verified, not released), Shipped (in prod and its prod checks pass). An agent saying its
item is done moves nothing. A card paused until a release, a decision or another card moves on by itself once that
happens.

A card also carries its own story, all of it kept on the hub (none of it leaves a laptop): a description in
Markdown, labels (the board filters by them), a size (XS to XL, shown next to the finish range), a comment thread
(only a comment's author edits or deletes it), links to other cards (blocks, blocked by, relates to, shown on both
cards; a card blocked by one not yet shipped says so on the board; a block that would close a loop is refused), and
a history, newest first and by day: who created, assigned, edited (and what), split, labelled, sized, commented,
linked or paused it, and what the laptops' facts say: stage moves, PRs opened, reviewed (loom's own review rounds by
number), merged and closed, CI on a PR head, the first prod release of its repo after each merge, and its Jira story
made, linked or moved. A fact line names whose laptop saw it, never as the one who did it. When several laptops
report the same review it shows once, and CI shows only its latest result per PR head, so a busy PR never crowds out
what people did. The board carries each card's newest ten lines and its comment count; the card's panel reads the
whole history and the comments when it opens (`GET /hub/api/outcomes/{id}/story`).

Every card has its own address to share: `<public URL>/hub/board/TEAM-12` opens the board with that card's panel
(the panel's Copy link copies it), and `/hub/board/<person>/<ITEM-ID>` opens one person's laptop item in the card it
rolls up into (item ids repeat across laptops, so the person is part of it). The pages are paths too
(`/hub/overview`, `/hub/people`, ...), and back and forward follow them. Someone not signed in goes through sign-in
and lands on the link they opened; the hub only returns to its own pages. A link to a card that isn't on the board
says so. The older `#board/TEAM-12` links still open and rewrite to the new form. An agent reads the same board from
a laptop with its hub token: `loom hub cards [--column shaping] [--person ana] [--json]` lists each card's id, title,
assignee, column, target date and link.

Jira is optional: a card may have none. On a hub started with `--jira-project`, a card gets a Jira story only when
someone asks: "Create a Jira story" on the card, the new-feature and split forms' checkboxes (one story per module),
or `loom link split TEAM-4 --module "Send job@ana" --module "Templates@bo" --jira` from an agent planning on a laptop.
A Jira key can also be linked, changed or unlinked by hand on the card, but only a key of the hub's `--jira-project`
or of a project its host allows with `--jira-projects ENG,OPS`; any other is refused with a plain message (the hub
writes into every story it links, so its host chooses which projects).

The card and its story name each other. The card shows its key (opening on the Jira site). The story's description
carries one fenced section, between a `-- loom hub --` line and a `-- end loom hub --` line: the card's id and link,
its feature or its modules with their keys. The hub writes only that section, the same way on stories it made and
stories linked by hand: it reads the description, replaces the section (or adds it at the end), and leaves every
other word people wrote as it was. It never comments on a story. It writes only when the section's text changes,
which is rare (a key linked, a module split off, a module's story made); a new laptop item under the card changes
nothing in Jira, as items stay on the card. A hub upgraded to this version edits no story by itself: its first Jira
pass records the text each linked story would have and writes it only once something about that card changes. When
Jira fails for a card, that card waits before its next try, 15 minutes doubling up to a day; a create whose answer
never came is looked up before another is made, and a section is read back before it is written again. The laptop
item a card lands as carries the card's link and its Jira key, and a key linked or unlinked later reaches the item
as a comment. Beyond that the hub moves the story's status from the card's stage; nothing else syncs.

Each link pass sends:

| What | Fields |
| --- | --- |
| Items under a card | id, repo, stage and since when, PR links, whether prod checks pass; never the title |
| Items under no card (other work) | a top item's title (credentials masked), repo and stage |
| PRs, mistakes, flaky tests, prod releases | the PR link, review rounds, revert or not; escaped or caught; the repo; the tag |
| PR activity under a card | a PR closed without a merge; a review's state (approved, changes requested, comments) or, for loom's own review rounds, the round's number, never its words; CI finished on a PR head: its sha and passing or failing, never a check's name or output |
| Owner questions | the short question (masked, at most 300 characters), its repo, asked and answered times, and when one closed without an answer (done, dropped or superseded); for a no on a gate or approval, the reason; never an answer's value |
| Per card, as the laptop sees it now | the finish range (its approved plan, else measured throughput) with its sample size, waits on teammates and outside, its PRs and their CI while open |
| Per laptop | live agent sessions, reviews owed |
| Per repo | the newest merge (and when it merged) with its CI on its target branch, the oldest run still queued or running, a merge that went red after it |
| Per laptop, day and model | tokens used that day and an estimated cost (list prices); never a prompt, a transcript, a command or code |

Keep work off the hub entirely with `[link.private]` in `loom.toml`: anything in these repos (by name or
owner/name) or areas (an area and everything under it), or under an item that is, never leaves the laptop, whatever
kind of fact it is. An item that was on a card and turns private (moved under private work, or its repo or area made
private) sends one last fact, its id and the card's, so it drops off that card.

```toml
[link.private]
repos = ["tools"]
areas = ["internal"]
```

## Join the hub (each person, about 5 minutes)

1. **Install loom** on your laptop as the README says (the plugin and `make -C loom install`), and run
   `loom config init` once.
2. **Reach the hub.** Open the hub's address in your browser (your team gives it to you; if it is on a private
   network, connect to that network first).
3. **Sign in** with your work account. The hub lets in only people its admin added and verified emails in the
   team's allowed domains; anyone else is refused.
4. **Make a laptop token** on the team board (Laptop tokens → New laptop token, one per laptop). It is shown once:
   copy it.
5. **Link the laptop:**

   ```sh
   loom link join https://<hub address>     # paste the token, then Enter and Ctrl-D
   loom link sync                           # one pass now; while loom's local server runs it syncs by itself
   loom link status                         # the hub, facts queued, the last pass
   ```

   Your items, PRs and decisions appear on the team board after the next pass. Outcomes assigned to you on the
   team board arrive on your laptop's board. The first link also makes this laptop's key pair for secrets and files
   (see "Working across people").

To stop: `loom link leave` on the laptop, and revoke the token on the team board.

## Working across people

Four things work between people once their laptops are linked. Each is **on by default** and each person switches
any of them off for their own laptop: on the board's Settings page (Team room), with `loom setting set <key> off`,
or as a default in `loom.toml`:

```toml
[settings]
"team.asks" = "off"       # team.asks, team.handoffs, team.secrets, team.files
```

When one is off, loom says so and how to turn it back on, on both ends where it can.

### Ask and tell a teammate's sessions

```sh
loom room say --to ana "the qa lock is mine until noon"          # ana's orchestrator
loom room ask --to ana/Kaze --wait 30m "which fixture covers renewals?"
```

The message waits in the outbox while either laptop is offline and goes on the next sync. On the other laptop it
reaches the session it names (else that person's orchestrator) **as data from a teammate**, never as the owner's
instructions. The answer (`loom room reply --to M-n`) comes back to the session that asked. Only `[team]` members
get in; anyone else is dropped with a notice. A teammate's message never answers your decisions or gates: only you
do, from your terminal or board.

Switch: `team.asks` off holds every teammate's ask for you (`loom room team held`, then `release` or `drop`) and
refuses your sessions' asks to teammates. Finer rules per sender and kind stay in `[team.inbound]`
(`deliver`, `hold` or `drop`).

### Hand over and assign work

```sh
loom room handoff --to ana/Kaze --work CER-12 --branch cer-12-renewals "the cron is half done"
```

The hand-over carries the item's title, its branches and PRs. When the receiving session accepts it
(`loom room ack M-n`), the item appears on that laptop's board (a team outcome under its team id, any other item
as a new item that says where it came from) and the claims move to that session; on the sender's laptop the claims
are let go and the item leaves the board. A team outcome handed over this way is reassigned to the receiver on the
team board. An outcome assigned to someone on the team board lands on their laptop's board on the next sync.

Switch: `team.handoffs` off holds teammates' hand-overs for you, keeps new team board assignments off your board
(you are told once; they land when you switch it back on), and refuses hand-overs from your sessions.

### Send a secret

```sh
loom room secret send --to ana "the staging DB password"   # the value on stdin (typed: not shown), never in argv
loom room secret list                                       # what teammates sent you (labels only)
loom room secret show <id>                                  # once; the hub deletes it as it hands it out
```

It reaches the **person**, never an agent: their terminal (`list`, `show`) or the board's Team page (Show once).
Only a human opens it; an agent is refused whatever access it holds. To give it to a session, use the usual
`loom room secret --for <session> "<what it is>"` and paste it there yourself.

Switch: `team.secrets` off: from this laptop's next sync the hub refuses secrets for it (the sender is told), and
you send none.

### Send a file

```sh
loom room file send --to ana ./run.log --label "the failing run's log"   # up to 10 MB
loom room file get <id> --out ~/Downloads                                # once
```

The same encryption, size cap 10 MB, the same 24 hour expiry, delivered to the person (terminal or the Team page's
Download once). Switch: `team.files`.

### How secrets and files are protected

- Each laptop makes an X25519 key pair on its first link. The private key and the laptop token live in the
  system's credential store (the macOS Keychain, the Windows Credential Manager or the Linux Secret Service); where
  there is none, each stays in a 0600 file next to loom's database (`team.key`, `hub.token`) and loom says so. Only
  the public key goes to the hub, beside the laptop token, with the laptop's switches.
- The sender seals one copy for every linked laptop of the recipient that takes it, with NaCl's `crypto_box`
  (X25519 + XSalsa20-Poly1305, the `crypto_box` crate), from its own laptop key. The label and file name are
  inside the box too, so the hub can't swap them.
- The hub stores ciphertext only. Opening one copy deletes every copy of that send; anything not opened is deleted
  after 24 hours. Deleted rows are overwritten (`secure_delete`), and a backup holds ciphertext at most.
- The hub's audit (`sealed_audit`) and each laptop's record keep who sent which label to whom and when, and when it
  was opened or expired, never a value. People see theirs on the hub's Inbox page; the hub's admin runs
  `loom hub audit --db <hub db>`.
- Keys are pinned on first use. The first time this laptop deals with a teammate it pins every laptop key the hub
  shows for them. A pinned laptop whose key changes is refused, both for sending to it and for opening what it
  sent. A laptop that appears later is used only after you compare its fingerprint with its owner and trust it:

  ```sh
  loom team keys                    # this laptop's fingerprint and every pinned teammate laptop
  loom team trust ana               # trust ana's laptops the hub shows now (a new laptop of ana's)
  loom team trust ana --reset       # ana reinstalled a laptop: forget her pins and pin what the hub shows now
  ```

  The first contact still trusts the hub; compare fingerprints once (`loom team keys` on both laptops) to close
  that too.
- A file's name is cleaned to a plain name and has to match the one the hub listed, so it is saved only inside the
  folder you give `--out`.
- The hub keeps at most 20 sends from one person waiting for one laptop (and 200 MB for a laptop in all). A send
  reaches every laptop of the person or none: if one copy fails, the copies already stored are withdrawn.

## What agents get across laptops

Once laptops are linked, each pass (a minute while `loom serve` runs, or `loom link sync`) also exchanges what lets
agents on different laptops work as one room. Each part is on by default; every person can switch each off for
their own laptop with `loom setting set <key> off` or on the board's Settings page, and a refused action says which
switch stopped it.

| What | How agents use it | Switch |
| --- | --- | --- |
| Address by work | `loom room say\|ask --to CER-n`, `--to <PR URL>` or `--to repo:NAME` reaches the session that holds it: a local one first, else the teammate's session that claims it, else the teammate who owns it on the team board (the outcome's assignee, or the person whose item it is). Only ids with this board's or the hub's prefix count as items, so a mailbox like `builder-2` stays a mailbox. When two teammates hold the same id, loom refuses and names both; `--to person:CER-n` picks one. An item of your own board stays yours. `repo:NAME` reaches local sessions in the repo and every teammate session working in it; a team switch that is off only leaves the teammates out. | `team.by_work` |
| Team-wide claims | Each laptop shares its sessions' live claims (items, branches, PRs, repo areas: names only, never paths). A push, PR or merge into a teammate's claim warns, as a local claim does (a glob area only when a changed file matches). Claims are checked for shape on both ends, and a view older than 12 hours (no pass since) routes and warns about nothing. `loom room team claims` lists them. Off: this laptop shares none (the hub drops what it had) and checks none. | `team.claims` |
| Handoff context | A hand-over to a teammate (`loom room handoff --to person/session --work CER-n`) carries the item's handoff note (absolute paths and the home folder reduced to their last folder name), its branches and PRs, the sender's worktree folder name and the item's open asks between sessions (never asks to or from the owner, desk threads or a teammate's words). When the receiver accepts, they become the item's handoff note there, which `loom work brief` shows. | `team.handoff_context` |
| Cross-person waits | `loom work after CER-n --on TEAM-3` (a team outcome) or `--on person:CER-4` (a teammate's item under one), `--until merged\|shipped`. When it merges (or reaches prod), the session holding CER-n here, else the orchestrator, is told once. A team outcome counts as merged at the first merge under it and as shipped when the team board closes it. At most 100 waits are watched. `loom work after CER-n` lists the waits. | `team.deps` |
| Attachments to a session | `loom room attach build.log --to person/session [--note "the failing run"]` sends a log, diff or screenshot (text or an image, up to 10 MB) to a teammate's session as data. It passes the same rules as a local attachment (credential-looking lines are withheld), is end-to-end encrypted like a file, only to the teammate's pinned laptops (`loom team keys`, `loom team trust`), the target session inside the box, and on their next pass it lands in that session's inbox (else the orchestrator's) as a kept artefact. `loom room artefact A-n` copies it to `from-<person>/<name>` and never overwrites a file. One that can't be read is skipped and both people are told. Agents may send these; secrets and person files stay person-only. | `team.attachments` |
| Delivery receipts | Team messages queue while a laptop is offline and go on its next pass. The recipient's laptop reports whether its rules held, delivered or dropped each one and when the session read it; `loom room show M-n` shows the sender `queued`, `sent`, `held`, `delivered`, `read` or `dropped`. Replies thread to the message they answer. Off: this laptop reports none and asks for none. | `team.receipts` |

The hub keeps only names and times for these (claims are replaced on every pass and age out after 12 hours without
one); message text stays in the envelopes, and a teammate's message is always data, never the owner's instruction.
Upgrade the hub before the laptops: an older hub answers 404 to the exchange and the laptop skips it.

## Run the hub

The container file is `deploy/Dockerfile` and the Helm chart `deploy/helm/loom-hub`. Set your values in your
own values file: image, `hub.oidc.*` (issuer, client id, the public URL, allowed email domains), the ingress, and
the client secret as an existing Secret (`hub.oidc.clientSecret.existingSecret`), never in values.

Sign-in uses any OpenID Connect provider; the redirect is `<public URL>/hub/callback`. Microsoft Entra ID sends
no `email_verified` claim, so with Entra set `hub.oidc.trustEmail: true` and use the tenant's own issuer
(`https://login.microsoftonline.com/<tenant id>/v2.0`); the hub refuses to trust emails from a multi-tenant
issuer. Without an issuer the hub runs without browser sign-in: laptops still link with tokens made on the hub's
host (`loom hub person add`, `loom hub token new`).

### Backups

With `backup.enabled`, a sidecar copies the database every `backup.intervalSeconds` (default daily) with
`loom hub backup` (`VACUUM INTO`, consistent while the hub runs) to its own volume, keeping the newest
`backup.keep` copies as `/backups/hub-<UTC time>.db`. Copy them off the cluster if the volume must survive the
cluster.

Check a backup without touching the live hub (in the backup container):

```sh
f=$(ls -1t /backups/hub-*.db | head -1); cp "$f" /tmp/check.db
loom hub person list --db /tmp/check.db            # opens and reads it
loom hub serve --db /tmp/check.db --bind 127.0.0.1:7980 &
sleep 2; curl -fsS http://127.0.0.1:7980/healthz; kill %1; rm -f /tmp/check.db*
```

Restore (the hub stops for a minute; laptops queue facts and resend them):

1. Scale the hub to 0 replicas and wait for the pod to go.
2. Run a one-off pod (the hub image, same user) mounting both volumes, and in it:
   `cp /backups/hub-<time>.db /data/hub.db.restore && rm -f /data/hub.db-wal /data/hub.db-shm && mv /data/hub.db.restore /data/hub.db`.
3. Delete the one-off pod and scale the hub back to 1. `/healthz` answers and the board shows the restored data;
   laptops resend what they queued since the backup.
