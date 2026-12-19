-- loom hub (LOOM-561): the team layer's own database. It holds only shared copies of what laptops chose to send, so it
-- can be rebuilt from them; each laptop's loom.db stays the source of truth. Never transcripts, code or secrets.

-- People sign in with an OpenID Connect provider; `issuer` + `subject` is who they are there.
CREATE TABLE IF NOT EXISTS person (
  id          TEXT PRIMARY KEY,           -- their loom id, the `[self] id` on their laptop
  name        TEXT,
  email       TEXT,
  issuer      TEXT,
  subject     TEXT,
  created_at  TEXT NOT NULL,
  UNIQUE (issuer, subject)
);

-- A laptop's token: only its SHA-256 is kept. Revoked tokens stay for the record.
CREATE TABLE IF NOT EXISTS laptop_token (
  id           TEXT PRIMARY KEY,          -- LT-<ulid>
  person_id    TEXT NOT NULL REFERENCES person (id),
  name         TEXT NOT NULL,
  hash         TEXT NOT NULL UNIQUE,
  created_at   TEXT NOT NULL,
  last_used_at TEXT,
  revoked_at   TEXT
);
CREATE INDEX IF NOT EXISTS laptop_token_person ON laptop_token (person_id);

-- A browser's signed-in session on the team board: the cookie's SHA-256.
CREATE TABLE IF NOT EXISTS web_session (
  hash        TEXT PRIMARY KEY,
  person_id   TEXT NOT NULL REFERENCES person (id),
  expires_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS web_session_expiry ON web_session (expires_at);

-- An OpenID sign-in in flight: the state and nonce the provider must send back, once.
CREATE TABLE IF NOT EXISTS login_state (
  state       TEXT PRIMARY KEY,
  nonce       TEXT NOT NULL,
  verifier    TEXT NOT NULL,
  expires_at  TEXT NOT NULL
);

-- Team room envelopes (`team::Envelope`), once per id, in arrival order: `seq` is the pull cursor.
CREATE TABLE IF NOT EXISTS envelope (
  seq          INTEGER PRIMARY KEY AUTOINCREMENT,
  id           TEXT NOT NULL UNIQUE,
  from_person  TEXT NOT NULL,
  to_person    TEXT NOT NULL,
  body         TEXT NOT NULL,             -- the envelope as JSON
  at           TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS envelope_to ON envelope (to_person, seq);

-- Shared facts, once per id (the laptop's event id): what a PR, a merge, CI, a QA deploy, a prod release, an owner
-- answer or a local item's stage says, with only the fields the laptop's outbound rules let out.
CREATE TABLE IF NOT EXISTS fact (
  seq          INTEGER PRIMARY KEY AUTOINCREMENT,
  id           TEXT NOT NULL UNIQUE,
  person_id    TEXT NOT NULL,
  kind         TEXT NOT NULL,
  outcome_id   TEXT,                      -- the team outcome it rolls up into
  work_id      TEXT,                      -- the laptop's own item
  repo         TEXT,
  at           TEXT NOT NULL,
  data         TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS fact_outcome ON fact (outcome_id, seq);
CREATE INDEX IF NOT EXISTS fact_kind_at ON fact (kind, at);
CREATE INDEX IF NOT EXISTS fact_person_at ON fact (person_id, at);
-- LOOM-632: a teammate's waits on an item look up its facts by person and item.
CREATE INDEX IF NOT EXISTS fact_person_work ON fact (person_id, work_id);

-- F-69, F-74, F-75: the current state each outcome rolls up from, kept as facts arrive and rebuilt from `fact` on
-- open when it is older than `projection.version` (or by `loom hub rebuild`). Each laptop item's newest stage and
-- when it last left (a tombstone: a stage older than the leave never brings it back), and each owner question's
-- newest ask and answer (an ask older than the answer never reopens it). Facts apply in any order.
CREATE TABLE IF NOT EXISTS outcome_item (
  outcome_id   TEXT NOT NULL,
  person_id    TEXT NOT NULL,
  work_id      TEXT NOT NULL,
  repo         TEXT,
  stage        TEXT,
  since        TEXT,
  stage_seq    INTEGER,                   -- the stage fact's arrival: two stages at one time order by it
  prs          TEXT NOT NULL DEFAULT '[]',
  left_at      TEXT,
  PRIMARY KEY (outcome_id, person_id, work_id)
);
CREATE TABLE IF NOT EXISTS outcome_decision (
  outcome_id   TEXT NOT NULL,
  person_id    TEXT NOT NULL,
  decision     TEXT NOT NULL,
  asked_at     TEXT,
  answered_at  TEXT,
  PRIMARY KEY (outcome_id, person_id, decision)
);

-- Outcomes people assign to people on the team board. The id is the same on every board (`<prefix>-<num>`).
CREATE TABLE IF NOT EXISTS outcome (
  id           TEXT PRIMARY KEY,
  num          INTEGER NOT NULL UNIQUE,
  title        TEXT NOT NULL,
  repo         TEXT,
  assignee_id  TEXT,
  created_by   TEXT NOT NULL,
  created_at   TEXT NOT NULL,
  assigned_at  TEXT,
  jira_key     TEXT,
  jira_status  TEXT,
  closed_at    TEXT,
  ended        TEXT,                      -- 'closed' (done without shipping) or 'cancelled', set by a person
  end_reason   TEXT,
  ended_by     TEXT
);
CREATE INDEX IF NOT EXISTS outcome_assignee ON outcome (assignee_id, closed_at);

-- Team-wide reservations taken when a branch is cut: a migration number or a repo area, one holder at a time.
CREATE TABLE IF NOT EXISTS reservation (
  kind         TEXT NOT NULL CHECK (kind IN ('migration', 'area')),
  repo         TEXT NOT NULL,
  key          TEXT NOT NULL,
  person_id    TEXT NOT NULL,
  branch       TEXT,
  at           TEXT NOT NULL,
  PRIMARY KEY (kind, repo, key)
);
CREATE INDEX IF NOT EXISTS reservation_person ON reservation (person_id);

-- LOOM-632: each laptop's X25519 public key, beside its token, and whether that laptop takes secrets and files now
-- (its owner's switches). A revoked token's key is never handed out.
CREATE TABLE IF NOT EXISTS laptop_key (
  token_id     TEXT PRIMARY KEY REFERENCES laptop_token (id),
  person_id    TEXT NOT NULL,
  public_key   TEXT NOT NULL,
  secrets      INTEGER NOT NULL,
  files        INTEGER NOT NULL,
  updated_at   TEXT NOT NULL,
  attachments  INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS laptop_key_person ON laptop_key (person_id);

-- LOOM-632: secrets and files sent end to end: one row per recipient laptop, ciphertext only (sealed on the sender's
-- laptop for that laptop's key). Taking one copy deletes every copy of the send; anything untaken goes after 24h.
CREATE TABLE IF NOT EXISTS sealed (
  send_id      TEXT NOT NULL,
  to_token     TEXT NOT NULL,
  to_person    TEXT NOT NULL,
  from_person  TEXT NOT NULL,
  from_key     TEXT NOT NULL,
  kind         TEXT NOT NULL CHECK (kind IN ('secret', 'file', 'attachment')),
  label        TEXT NOT NULL,
  name         TEXT,
  size         INTEGER NOT NULL,
  nonce        TEXT NOT NULL,
  ciphertext   TEXT NOT NULL,
  created_at   TEXT NOT NULL,
  expires_at   TEXT NOT NULL,
  PRIMARY KEY (send_id, to_token)
);
CREATE INDEX IF NOT EXISTS sealed_to ON sealed (to_token, created_at);
CREATE INDEX IF NOT EXISTS sealed_expiry ON sealed (expires_at);

-- LOOM-632: who sent what label to whom and when, and when it was taken or expired; never a value or a file.
CREATE TABLE IF NOT EXISTS sealed_audit (
  send_id      TEXT PRIMARY KEY,
  kind         TEXT NOT NULL,
  label        TEXT NOT NULL,
  from_person  TEXT NOT NULL,
  to_person    TEXT NOT NULL,
  size         INTEGER NOT NULL,
  sent_at      TEXT NOT NULL,
  taken_at     TEXT,
  expired_at   TEXT,
  withdrawn_at TEXT                       -- its sender took it back (a send that failed part way)
);
CREATE INDEX IF NOT EXISTS sealed_audit_sent ON sealed_audit (sent_at);

-- LOOM-632: each laptop's live claims (a session's item, branch, PR or repo area), replaced whole on every link pass,
-- so teammates' agents see them; a laptop that stops passing drops out after the claim TTL.
CREATE TABLE IF NOT EXISTS team_claim (
  token_id     TEXT NOT NULL,
  person_id    TEXT NOT NULL,
  session      TEXT,
  kind         TEXT NOT NULL,
  key          TEXT NOT NULL,
  repo         TEXT,
  at           TEXT NOT NULL,
  put_at       TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS team_claim_token ON team_claim (token_id);
CREATE INDEX IF NOT EXISTS team_claim_put ON team_claim (put_at);

-- LOOM-632: how far each envelope got on its recipient's laptop, as that laptop reports it; read by its sender.
CREATE TABLE IF NOT EXISTS envelope_receipt (
  id           TEXT PRIMARY KEY REFERENCES envelope (id),
  from_person  TEXT NOT NULL,
  state        TEXT NOT NULL,
  session      TEXT,
  at           TEXT NOT NULL
);

-- LOOM-638: the hub's own fields of a card (an outcome): its feature, words, priority, date, release notes and what
-- it is paused for. The outcome row keeps id, title, repo, assignee and Jira; this row only adds to it.
CREATE TABLE IF NOT EXISTS card (
  id            TEXT PRIMARY KEY REFERENCES outcome (id),
  parent_id     TEXT,
  description   TEXT NOT NULL DEFAULT '',
  priority      TEXT NOT NULL DEFAULT 'none',
  target_date   TEXT,
  release_notes TEXT NOT NULL DEFAULT '',
  pause         TEXT,                     -- JSON: kind, ref, until, text, since, by
  -- LOOM-646 (added by `SqliteHub::open` on older hubs): a size, and the card's Jira story as the hub keeps it:
  -- asked for (the sync makes it), made by the hub, the cross-link text last written to the fenced hub section
  -- of its description (the hub never touches the rest), and its back-off after Jira failures.
  estimate      TEXT,
  jira_want     INTEGER NOT NULL DEFAULT 0,
  jira_made     INTEGER NOT NULL DEFAULT 0,
  jira_note     TEXT,
  jira_tries    INTEGER NOT NULL DEFAULT 0,
  jira_retry_at TEXT
);
CREATE INDEX IF NOT EXISTS card_parent ON card (parent_id);

-- LOOM-646: a card's labels (lowercase), filtered on the board.
CREATE TABLE IF NOT EXISTS card_label (
  card_id      TEXT NOT NULL,
  label        TEXT NOT NULL,
  PRIMARY KEY (card_id, label)
);

-- LOOM-646: comments on a card. Only their author edits or deletes one; a deleted one keeps its row, without words.
CREATE TABLE IF NOT EXISTS card_comment (
  id           TEXT PRIMARY KEY,          -- CC-<ulid>
  card_id      TEXT NOT NULL,
  by_person    TEXT NOT NULL,
  at           TEXT NOT NULL,
  body         TEXT NOT NULL,
  edited_at    TEXT,
  deleted_at   TEXT
);
CREATE INDEX IF NOT EXISTS card_comment_card ON card_comment (card_id, at);

-- LOOM-646: links between cards, shown on both: `from_id` blocks `to_id`, or the two relate (stored once per pair).
CREATE TABLE IF NOT EXISTS card_link (
  from_id      TEXT NOT NULL,
  to_id        TEXT NOT NULL,
  kind         TEXT NOT NULL CHECK (kind IN ('blocks', 'relates')),
  by_person    TEXT NOT NULL,
  at           TEXT NOT NULL,
  PRIMARY KEY (from_id, to_id)
);
CREATE INDEX IF NOT EXISTS card_link_to ON card_link (to_id);

-- LOOM-638: what people did to a card on the hub (created, assigned, edited, split, paused, resumed), for its history.
CREATE TABLE IF NOT EXISTS card_event (
  seq          INTEGER PRIMARY KEY AUTOINCREMENT,
  card_id      TEXT NOT NULL,
  at           TEXT NOT NULL,
  by_person    TEXT,
  kind         TEXT NOT NULL,
  text         TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS card_event_card ON card_event (card_id, seq);

-- LOOM-638: projections rebuilt from `fact` like `outcome_item`. Each laptop item's newest stage under a card or
-- under none (other work keeps its title), each owner question's text and times, and each laptop's newest
-- snapshot of one thing (a card's forecast and waits, its sessions, a repo's CI, a day's usage per model).
CREATE TABLE IF NOT EXISTS person_item (
  person_id    TEXT NOT NULL,
  work_id      TEXT NOT NULL,
  outcome_id   TEXT,
  repo         TEXT,
  stage        TEXT NOT NULL,
  since        TEXT NOT NULL,
  stage_seq    INTEGER NOT NULL,
  title        TEXT,
  root         INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (person_id, work_id)
);
CREATE TABLE IF NOT EXISTS person_decision (
  person_id    TEXT NOT NULL,
  decision     TEXT NOT NULL,
  outcome_id   TEXT,
  text         TEXT,
  product      TEXT,
  asked_at     TEXT,
  answered_at  TEXT,
  PRIMARY KEY (person_id, decision)
);
CREATE TABLE IF NOT EXISTS snapshot (
  person_id    TEXT NOT NULL,
  kind         TEXT NOT NULL,
  key          TEXT NOT NULL,
  at           TEXT NOT NULL,
  seq          INTEGER NOT NULL,
  data         TEXT NOT NULL,
  PRIMARY KEY (person_id, kind, key)
);
-- One kind's rows (every card snapshot, every usage day) without a scan of the others.
CREATE INDEX IF NOT EXISTS snapshot_kind ON snapshot (kind, person_id, key);

CREATE TABLE IF NOT EXISTS hub_meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

-- Native shared ids wrap the existing outcome and card, so linked Jira stories keep their identity.
CREATE TABLE IF NOT EXISTS desktop_item (
  id          TEXT PRIMARY KEY,
  outcome_id  TEXT NOT NULL UNIQUE REFERENCES outcome (id),
  horizon     TEXT NOT NULL CHECK (horizon IN ('now', 'next', 'later')),
  rank        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS desktop_part (
  token_id    TEXT NOT NULL REFERENCES laptop_token (id),
  local_id    TEXT NOT NULL,              -- the item's first id on its laptop
  item_id     TEXT NOT NULL REFERENCES desktop_item (id),
  stage       TEXT NOT NULL,
  label       TEXT,                       -- what its laptop shows it as after `loom work rekey`; added to older hubs
  PRIMARY KEY (token_id, local_id)
);
CREATE INDEX IF NOT EXISTS desktop_part_item ON desktop_part (item_id);

CREATE TABLE IF NOT EXISTS desktop_history (
  seq         INTEGER PRIMARY KEY,
  item_id     TEXT NOT NULL REFERENCES desktop_item (id),
  field       TEXT NOT NULL,
  old         TEXT NOT NULL,
  new         TEXT NOT NULL,
  actor       TEXT NOT NULL,
  at          TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS desktop_history_item ON desktop_history (item_id, seq);

-- A shared item someone archived: it leaves the board for the Archive page until restored.
CREATE TABLE IF NOT EXISTS desktop_archive (
  item_id     TEXT PRIMARY KEY REFERENCES desktop_item (id),
  at          TEXT NOT NULL,
  actor       TEXT NOT NULL
);

-- All recipients have their own cursor over one durable sequence. Sealed entries reference
-- their existing expiry-controlled copy without keeping an additional copy of ciphertext.
CREATE TABLE IF NOT EXISTS desktop_feed (
  seq         INTEGER PRIMARY KEY AUTOINCREMENT,
  kind        TEXT NOT NULL,
  ref         TEXT NOT NULL,
  person     TEXT,
  token      TEXT,
  detail     TEXT
);
-- Laptops read the feed by its sequence (the primary key) and filter person and token on the rows they see.
DROP INDEX IF EXISTS desktop_feed_person;
DROP INDEX IF EXISTS desktop_feed_token;

CREATE TRIGGER IF NOT EXISTS desktop_chat AFTER INSERT ON envelope BEGIN
  INSERT INTO desktop_feed (kind, ref, person) VALUES ('chat', new.id, new.to_person);
END;

CREATE TRIGGER IF NOT EXISTS desktop_sealed AFTER INSERT ON sealed BEGIN
  INSERT INTO desktop_feed (kind, ref, token) VALUES ('sealed', new.send_id, new.to_token);
END;

CREATE TRIGGER IF NOT EXISTS desktop_receipt_insert AFTER INSERT ON envelope_receipt BEGIN
  INSERT INTO desktop_feed (kind, ref, person, detail)
    SELECT 'receipt', new.id, from_person, json_object('person', new.from_person, 'status', new.state, 'at', new.at)
    FROM envelope WHERE id = new.id AND new.state IN ('delivered', 'read');
END;

CREATE TRIGGER IF NOT EXISTS desktop_receipt_update AFTER UPDATE ON envelope_receipt WHEN old.state != new.state BEGIN
  INSERT INTO desktop_feed (kind, ref, person, detail)
    SELECT 'receipt', new.id, from_person, json_object('person', new.from_person, 'status', new.state, 'at', new.at)
    FROM envelope WHERE id = new.id AND new.state IN ('delivered', 'read');
END;

CREATE TRIGGER IF NOT EXISTS desktop_outcome_edit AFTER UPDATE OF title, assignee_id ON outcome
WHEN old.title != new.title OR old.assignee_id IS NOT new.assignee_id BEGIN
  INSERT INTO desktop_feed (kind, ref)
    SELECT 'change', id FROM desktop_item WHERE outcome_id = new.id;
END;

-- A shared item changes when a fact moves a legacy part, when it ends or closes, and when a laptop's token is
-- revoked (its parts stop counting).
CREATE TRIGGER IF NOT EXISTS desktop_outcome_end AFTER UPDATE OF ended, closed_at ON outcome
WHEN old.ended IS NOT new.ended OR old.closed_at IS NOT new.closed_at BEGIN
  INSERT INTO desktop_feed (kind, ref)
    SELECT 'change', id FROM desktop_item WHERE outcome_id = new.id;
END;

CREATE TRIGGER IF NOT EXISTS desktop_fact_insert AFTER INSERT ON outcome_item BEGIN
  INSERT INTO desktop_feed (kind, ref)
    SELECT 'change', id FROM desktop_item WHERE outcome_id = new.outcome_id;
END;

CREATE TRIGGER IF NOT EXISTS desktop_fact_update AFTER UPDATE ON outcome_item
WHEN old.stage IS NOT new.stage OR old.since IS NOT new.since OR old.left_at IS NOT new.left_at BEGIN
  INSERT INTO desktop_feed (kind, ref)
    SELECT 'change', id FROM desktop_item WHERE outcome_id = new.outcome_id;
END;

CREATE TRIGGER IF NOT EXISTS desktop_token_revoked AFTER UPDATE OF revoked_at ON laptop_token
WHEN old.revoked_at IS NULL AND new.revoked_at IS NOT NULL BEGIN
  INSERT INTO desktop_feed (kind, ref)
    SELECT DISTINCT 'change', item_id FROM desktop_part WHERE token_id = new.id;
END;

-- The latest presence per laptop. It is sent to subscribers as a snapshot, never kept in the feed.
CREATE TABLE IF NOT EXISTS desktop_presence (
  token      TEXT PRIMARY KEY REFERENCES laptop_token (id),
  sessions   TEXT NOT NULL,
  at         TEXT NOT NULL
);
