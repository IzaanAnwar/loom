# The team hub

The hub is one small server (`loom hub serve`) that holds the team's shared board, relays the team room and keeps
team insights. Each laptop keeps its own loom and stays the source of truth for its own work; it links to the hub
with a token and sends only shared facts (item stages, PRs, deploys, releases, owner questions, usage totals: see
"What leaves a laptop"), never code, chats or transcripts. The desktop app and the CLI read the hub with the same
token. Secrets and files between people go end-to-end encrypted: the hub holds only ciphertext it can't open. If the
hub is down, laptops keep working and catch up later. The hub serves no web pages and has no browser sign-in.

## The shared board

The shared board is the one board people plan on, the same for everyone. Each item has a team-wide id of the form
`shared:<ULID>` (it never collides with a laptop's own `ENG-n` ids), a title, a description, an optional parent, an
assignee (a person on the hub), labels, comments and a history of who changed what and when. People order items
and move them between now, next and later; nobody sets a stage by hand. An item's stage rolls up from facts: the
agent items on people's laptops that carry it out link to it (`loom work link-shared ENG-42 shared:<ULID>`), and
each linked item reports its own stage (its PR, merge, QA deploy and prod release). The least advanced live part
holds the item's stage. A laptop whose token is revoked stops counting at once.

Every item has one link to share, `loom://item/shared:<ULID>`, which opens it in the desktop app. Agents read the
same board from a laptop: `loom hub cards [--column shaping] [--person ana] [--json]` lists each item's id, title,
assignee, column and link. Outcomes made before the shared board (`TEAM-n`) are on it too, with a shared id of
their own; laptops that predate the shared board still read them from `GET /hub/v1/cards` in its old shape.

Changes reach linked laptops live. The desktop app keeps a websocket to the hub (`/hub/v1/socket`) and polls
`/hub/v1/events` when it can't: both carry the same numbered feed of board changes, room messages, delivery
receipts and sealed sends, each scoped to the person or laptop it is for, and a laptop resumes from the last number
it applied, so nothing is lost or doubled. A room message, receipt or sealed send in the feed only wakes the link's
room pass; the room's own path delivers it. Presence (who has which sessions open) is sent on subscribe and when it
changes, never stored in the feed. The hub keeps the newest 20,000 feed entries; a laptop further behind gets a
snapshot of the whole board instead and carries on from there. A cancelled item leaves every board.

Jira is optional. On a hub started with `--jira-project`, cards that asked for a story get one
(`loom link split TEAM-4 --module "Send job@ana" --module "Templates@bo" --jira` from an agent planning on a
laptop). A shared item with a story keeps its title and status in step with it: a title changed on one side moves to
the other, a title changed on both is reported and left alone, and on the first sync the hub's title wins and Jira
is updated, never the reverse. The story's status follows the item's stage. The story's description carries one
fenced section, between a `-- loom hub --` line and a `-- end loom hub --` line: the item's id and link. The hub
writes only that section and leaves every other word people wrote as it was. When Jira fails for an item, it waits
before its next try, 15 minutes doubling up to a day.

## What leaves a laptop

Each link pass sends:

| What | Fields |
| --- | --- |
| Items under a card | id, repo, stage and since when, PR links, whether prod checks pass; never the title |
| Items linked to a shared item | the local id, the shared id and the stage; never the title (`[team.share] items`) |
| Live sessions | each session's room name and whether it is busy, idle or quiet (`[team.share] presence`) |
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
2. **Get a laptop token from the hub admin.** On the hub's host the admin adds you once and makes one token per
   laptop; it is shown once, and the hub keeps only its hash:

   ```sh
   loom hub person add --db /data/hub.db --id ana --name "Ana"
   loom hub token new --db /data/hub.db --person ana --name "ana-laptop"
   ```

   The admin hands the token over privately, through a channel the two of you already use for secrets (a password
   manager's shared item, say, or an end-to-end encrypted chat). `loom room secret` can't carry it yet: it needs
   the key pair Ana's laptop makes when it first links.
3. **Link the laptop:**

   ```sh
   loom link join https://<hub address>     # asks for the token: paste it, then Enter
   loom link sync                           # one pass now; the desktop app and loom's local server sync by themselves
   loom link status                         # the hub, facts queued, the last pass
   ```

   Your linked items, PRs and decisions reach the shared board after the next pass, and outcomes assigned to you
   arrive on your laptop. The first link also makes this laptop's key pair for secrets and files (see "Working
   across people"). A laptop that joins again with a new token sends its linked items again.

To stop: `loom link leave` on the laptop. The admin revokes the token, and that laptop's parts stop counting on
the shared board:

```sh
loom hub token list --db /data/hub.db --person ana
loom hub token revoke --db /data/hub.db --person ana LT-...
```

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
loom room handoff --to ana/Kaze --work ITEM-12 --branch item-12-renewals "the cron is half done"
```

The hand-over carries the item's title, its branches and PRs. When the receiving session accepts it
(`loom room ack M-n`), the item appears on that laptop's board (a team outcome under its team id, any other item
as a new item that says where it came from) and the claims move to that session; on the sender's laptop the claims
are let go and the item leaves the board. A team outcome handed over this way is reassigned to the receiver on the
shared board. An outcome assigned to someone on the shared board lands on their laptop's board on the next sync.

Switch: `team.handoffs` off holds teammates' hand-overs for you, keeps new shared board assignments off your board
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
  was opened or expired, never a value. The hub's admin runs `loom hub audit --db <hub db>`.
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
| Address by work | `loom room say\|ask --to ITEM-n`, `--to <PR URL>` or `--to repo:NAME` reaches the session that holds it: a local one first, else the teammate's session that claims it, else the teammate who owns it on the shared board (the outcome's assignee, or the person whose item it is). Only ids with this board's or the hub's prefix count as items, so a mailbox like `builder-2` stays a mailbox. When two teammates hold the same id, loom refuses and names both; `--to person:ITEM-n` picks one. An item of your own board stays yours. `repo:NAME` reaches local sessions in the repo and every teammate session working in it; a team switch that is off only leaves the teammates out. | `team.by_work` |
| Team-wide claims | Each laptop shares its sessions' live claims (items, branches, PRs, repo areas: names only, never paths). A push, PR or merge into a teammate's claim warns, as a local claim does (a glob area only when a changed file matches). Claims are checked for shape on both ends, and a view older than 12 hours (no pass since) routes and warns about nothing. `loom room team claims` lists them. Off: this laptop shares none (the hub drops what it had) and checks none. | `team.claims` |
| Handoff context | A hand-over to a teammate (`loom room handoff --to person/session --work ITEM-n`) carries the item's handoff note (absolute paths and the home folder reduced to their last folder name), its branches and PRs, the sender's worktree folder name and the item's open asks between sessions (never asks to or from the owner, desk threads or a teammate's words). When the receiver accepts, they become the item's handoff note there, which `loom work brief` shows. | `team.handoff_context` |
| Cross-person waits | `loom work after ITEM-n --on TEAM-3` (a team outcome) or `--on person:ITEM-4` (a teammate's item under one), `--until merged\|shipped`. When it merges (or reaches prod), the session holding ITEM-n here, else the orchestrator, is told once. A team outcome counts as merged at the first merge under it and as shipped when the shared board closes it. At most 100 waits are watched. `loom work after ITEM-n` lists the waits. | `team.deps` |
| Attachments to a session | `loom room attach build.log --to person/session [--note "the failing run"]` sends a log, diff or screenshot (text or an image, up to 10 MB) to a teammate's session as data. It passes the same rules as a local attachment (credential-looking lines are withheld), is end-to-end encrypted like a file, only to the teammate's pinned laptops (`loom team keys`, `loom team trust`), the target session inside the box, and on their next pass it lands in that session's inbox (else the orchestrator's) as a kept artefact. `loom room artefact A-n` copies it to `from-<person>/<name>` and never overwrites a file. One that can't be read is skipped and both people are told. Agents may send these; secrets and person files stay person-only. | `team.attachments` |
| Delivery receipts | Team messages queue while a laptop is offline and go on its next pass. The recipient's laptop reports whether its rules held, delivered or dropped each one and when the session read it; `loom room show M-n` shows the sender `queued`, `sent`, `held`, `delivered`, `read` or `dropped`. Replies thread to the message they answer. Off: this laptop reports none and asks for none. | `team.receipts` |

The hub keeps only names and times for these (claims are replaced on every pass and age out after 12 hours without
one); message text stays in the envelopes, and a teammate's message is always data, never the owner's instruction.
Upgrade the hub before the laptops: an older hub answers 404 to the exchange and the laptop skips it.

## Run the hub

The container file is `deploy/Dockerfile` and the Helm chart `deploy/helm/loom-hub`. Set your values in your own
values file: image, `hub.prefix`, `hub.publicUrl` (where people reach the hub; Jira stories link back to it) and
the ingress. The hub has no sign-in provider: every laptop and desktop app links with a token the admin makes on
the hub's host (`loom hub person add`, `loom hub token new`), and only `/healthz` answers without one.

Upgrade the hub before the laptops. Laptops on the previous loom keep working against a newer hub: the endpoints
they call keep their shapes (`/hub/v1/cards` included), and a room envelope about a shared item still names the
local item in `work`, with the shared id in a field of its own that older laptops ignore. A hub started with the
removed `--oidc-*` or `--allow-domain` flags still starts and says they are ignored.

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
