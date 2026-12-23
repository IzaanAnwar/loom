#!/usr/bin/env bash
# Run: tests/room-proof.sh (builds loom unless LOOM_BIN names a binary). The loom room's proof: two fake Claude Code
# sessions and one subagent talk through the real hooks (hooks/loom-hook.sh) and CLI on a scratch database, on the
# real clock. It checks delivery while busy and while idle, request/reply correlation, a subagent's own address, the
# handoff's claim transfer, a subagent's ask waking its idle parent (its say and a busy parent don't), delivery after a
# restart and the secret refusal, and prints the measured latencies.
# ROOM_PROOF_TRIALS (default 10) sets the trials per latency; ROOM_PROOF_GAP_MS (1000) the busy session's tool-call
# cadence; ROOM_PROOF_POLL_MS (1500) the hooks module's inbox poll.
# The sections above stand in for the hooks module with its own wake rule. ROOM_PROOF_LIVE=1 adds a real Claude Code
# (`claude` and `expect` on PATH, ROOM_PROOF_LIVE_CWD a folder Claude Code trusts, default the repo; two short Haiku turns)
# running this checkout's module on the scratch database: started fresh, then moved to another session by /resume,
# the way a restarted terminal comes back; an ask to the resumed idle session must wake it.
set -euo pipefail
r="$(cd "$(dirname "$0")/.." && pwd)"
t="$(mktemp -d)"; trap 'touch "$t/stop"; wait 2>/dev/null; rm -rf "$t"' EXIT
if [[ -z "${LOOM_BIN:-}" ]]; then
  (cd "$r/loom" && cargo build -q)
  LOOM_BIN="${CARGO_TARGET_DIR:-$r/loom/target}/debug/loom"
fi
source "$r/tests/scratch-store.sh"
export LOOM_BIN LOOM_DB="$t/loom.db" LOOM_CONFIG="$r/loom/fixtures/test-loom.toml"
unset LOOM_SESSION LOOM_AGENT LOOM_RUN LOOM_ACTOR LOOM_HOOKS LOOM_NOW
"$LOOM_BIN" doctor >/dev/null || true # hooks never create the database
never_asks_the_owner "$LOOM_DB"
TRIALS="${ROOM_PROOF_TRIALS:-10}" GAP_MS="${ROOM_PROOF_GAP_MS:-1000}" POLL_MS="${ROOM_PROOF_POLL_MS:-1500}"
H="$r/hooks/loom-hook.sh"
A=a0a0a0a0-1111-4000-8000-000000000001 B=b1b1b1b1-2222-4000-8000-000000000002 AG=c2c2c2c2c2c20001
ok() { echo "ok   $1"; }; bad() { echo "FAIL $1" >&2; exit 1; }
chk() { [[ "$2" == "$3" ]] && ok "$1" || bad "$1 (got '$2', want '$3')"; }
has() { grep -qF -- "$2" <<<"$3" && ok "$1" || bad "$1 (no '$2' in: $3)"; }
lacks() { grep -qF -- "$2" <<<"$3" && bad "$1 ('$2' in: $3)" || ok "$1"; }
now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time*1000'; }
secs() { perl -e "select(undef,undef,undef,$1)"; }
as() { local s="$1"; shift; LOOM_SESSION="$s" "$LOOM_BIN" "$@"; }
hook() { "$H" "$1"; }
ctx() { jq -r '.hookSpecificOutput.additionalContext // empty' 2>/dev/null || true; }
start() { jq -nc --arg s "$1" --arg c "$2" --arg how "${3:-startup}" '{session_id:$s, cwd:$c, source:$how, hook_event_name:"SessionStart"}' | hook session-start | ctx; }
prompt() { jq -nc --arg s "$1" '{session_id:$s, hook_event_name:"UserPromptSubmit", prompt:"go on"}' | hook context | ctx; }
tool() { jq -nc --arg s "$1" --arg a "${2:-}" '{session_id:$s, hook_event_name:"PostToolUse", tool_name:"Read", tool_input:{file_path:"/repo/x"}, tool_response:{}} + (if $a == "" then {} else {agent_id:$a} end)' | hook post-tool | ctx; }
stop() { jq -nc --arg s "$1" '{session_id:$s, hook_event_name:"Stop", stop_hook_active:false, last_assistant_message:"Needs you: none"}' | hook stop >/dev/null; }
stats() { sort -n | awk '{a[NR]=$1} END {if (NR==0) {print "n=0"; exit} m=a[int((NR+1)/2)]; p=a[int(NR*0.95+0.999)]; printf "n=%d median=%dms p95=%dms max=%dms\n", NR, m, p, a[NR]}'; }
ids() { grep -oE '^- M-[0-9]+' | sed 's/^- //' || true; }
sub() { LOOM_SESSION="$B" LOOM_AGENT="$AG" "$LOOM_BIN" "$@"; }
# The hooks module's own rule (wakeFor in hooks/loom-session.ts) on S's inbox: {seqs it wakes S for, ask: whether one
# is S's own subagent's request}. Args: session, busy (0|1), the last ask wake in ms (or empty).
WAKES='const [mod, sid, busy, at] = process.argv.slice(1); const m = await import(mod)
const items = m.parseInbox(require("fs").readFileSync(0, "utf8"))
const woke = m.wakeFor(items, { sessionId: sid, isBusy: busy === "1", firstSeen: new Map(), now: Date.now(), askWokeAt: at ? Number(at) : undefined })
console.log(JSON.stringify({ seqs: woke.map(i => i.seq), ask: woke.some(i => m.isOwnSubagentAsk(i, sid)) }))'
wakes() { as "$1" --json inbox --session "$1" | node --input-type=commonjs -e "(async () => { $WAKES })()" "$r/hooks/loom-session.ts" "$1" "$2" "${3:-}"; }
mkdir -p "$t/a" "$t/b"

echo "# join"
out="$(start "$A" "$t/a")"
na="$(as "$A" --json room who | jq -r .me)"
has "a session joins the room with a name" "loom room: you are \"$na\"" "$out"
out="$(start "$B" "$t/b")"
has "the second sees the first" "\"$na\" idle" "$out"
as "$A" session name a-a0a0 >/dev/null
as "$B" session name b-b1b1 >/dev/null
jq -nc --arg s "$B" --arg a "$AG" '{session_id:$s, hook_event_name:"SubagentStart", agent_id:$a, agent_type:"general-purpose", cwd:"/repo"}' | hook subagent-start | ctx >"$t/sub"
has "a subagent is told its address" 'you are "b-b1b1/agent-1"' "$(cat "$t/sub")"
who="$(as "$A" --json room who)"
chk "the room lists both sessions and the subagent" "$(jq -r '[.members[].handle] | sort | join(",")' <<<"$who")" "a-a0a0,b-b1b1,b-b1b1/agent-1"

echo "# hook cost"
for _ in $(seq 20); do s=$(now_ms); tool "$B" >/dev/null; echo $(( $(now_ms) - s )); done | stats >"$t/hook-idle"
echo "post-tool hook, no mail: $(cat "$t/hook-idle")"

echo "# busy: delivered after the receiver's next tool call"
prompt "$B" >/dev/null
chk "the receiver is busy once its turn starts" "$(as "$A" --json room who | jq -r '.members[] | select(.handle=="b-b1b1") | .status')" busy
: >"$t/seen-busy"
( while [[ ! -e "$t/stop-busy" ]]; do
    out="$(tool "$B")"; at=$(now_ms)
    [[ -n "$out" ]] && { ids <<<"$out" | while read -r id; do echo "$id $at"; done >>"$t/seen-busy"; echo "$out" >>"$t/busy-ctx"; }
    secs "$(awk "BEGIN{print $GAP_MS/1000}")"
  done ) &
loop=$!
: >"$t/sent-busy"
for i in $(seq "$TRIALS"); do
  secs "$(awk "BEGIN{srand($i); print rand()*$GAP_MS/1000}")"
  s=$(now_ms); id="$(as "$A" --json room say --to b-b1b1 "busy trial $i" | jq -r .id)"; echo "$id $s" >>"$t/sent-busy"
done
secs "$(awk "BEGIN{print 2*$GAP_MS/1000 + 0.5}")"; touch "$t/stop-busy"; wait "$loop"
join <(sort "$t/sent-busy") <(sort "$t/seen-busy") | awk '{print $3-$2}' >"$t/lat-busy"
chk "every busy trial was seen mid-turn, once" "$(wc -l <"$t/lat-busy" | tr -d ' ')/$(sort -u "$t/seen-busy" | wc -l | tr -d ' ')" "$TRIALS/$TRIALS"
has "mid-turn delivery frames agents' words as data" "not the owner's instructions" "$(cat "$t/busy-ctx")"
busy="$(stats <"$t/lat-busy")"; echo "send → seen while busy (tool call every ${GAP_MS}ms): $busy"

echo "# idle: the hooks module's inbox poll wakes the session"
stop "$B"
chk "the receiver is idle once its turn stops" "$(as "$A" --json room who | jq -r '.members[] | select(.handle=="b-b1b1") | .status')" idle
: >"$t/seen-idle"
# The hooks module: every POLL_MS it lists `loom inbox`; on a message for the main agent it submits a prompt, whose
# hook shows the message. The poll runs on its own timer, so a message waits for the next tick.
( while [[ ! -e "$t/stop-idle" ]]; do
    if [[ "$(wakes "$B" 0 | jq '.seqs | length')" -gt 0 ]]; then
      out="$(prompt "$B")"; at=$(now_ms); stop "$B"
      ids <<<"$out" | while read -r id; do echo "$id $at"; done >>"$t/seen-idle"
    fi
    secs "$(awk "BEGIN{print $POLL_MS/1000}")"
  done ) &
loop=$!
: >"$t/sent-idle"
for i in $(seq "$TRIALS"); do
  secs "$(awk "BEGIN{srand(100+$i); print 0.5 + rand()*$POLL_MS/1000}")"
  s=$(now_ms); id="$(as "$A" --json room say --to b-b1b1 "idle trial $i" | jq -r .id)"; echo "$id $s" >>"$t/sent-idle"
done
secs "$(awk "BEGIN{print 2*$POLL_MS/1000 + 0.5}")"; touch "$t/stop-idle"; wait "$loop"
join <(sort "$t/sent-idle") <(sort "$t/seen-idle") | awk '{print $3-$2}' >"$t/lat-idle"
chk "every idle trial woke the session, once" "$(wc -l <"$t/lat-idle" | tr -d ' ')/$(sort -u "$t/seen-idle" | wc -l | tr -d ' ')" "$TRIALS/$TRIALS"
idle="$(stats <"$t/lat-idle")"; echo "send → seen while idle (poll every ${POLL_MS}ms): $idle"

echo "# request and reply"
prompt "$B" >/dev/null
: >"$t/rtt"
for i in 1 2 3; do
  ( s=$(now_ms); out="$(as "$A" --json room ask --to b-b1b1 "question $i" --by 10m --wait --timeout 30s)"; echo "$i $(( $(now_ms) - s )) $(jq -r '.asked.id + " " + .reply.reply_to + " " + .reply.text' <<<"$out")" >>"$t/rtt" ) &
done
answered=0
until [[ $answered -ge 3 ]]; do
  out="$(tool "$B")"
  # Answer in the reverse of arrival, so a reply can only find its asker by its id.
  for id in $(ids <<<"$out" | tail -r); do
    q="$(as "$B" --json room show "$id" | jq -r .message.text)"
    as "$B" room reply --to "$id" "answer to $q" >/dev/null; answered=$((answered + 1))
  done
  secs "$(awk "BEGIN{print $GAP_MS/1000}")"
done
wait
chk "three concurrent asks got three replies" "$(wc -l <"$t/rtt" | tr -d ' ')" 3
while read -r i ms asked re text; do
  chk "ask $i: the reply answers its own request ($asked)" "$re $text" "$asked answer to question $i"
done <"$t/rtt"
rtt="$(awk '{print $2}' "$t/rtt" | stats)"; echo "ask --wait → reply (busy receiver): $rtt"
lacks "a reply the asker waited for isn't shown again" "answer to question" "$(prompt "$A")"

echo "# a subagent has its own address"
id="$(as "$A" --json room ask --to b-b1b1/general-purpose "subagent, which file?" | jq -r .id)"
lacks "its session's main agent doesn't get it" "$id" "$(tool "$B")"
out="$(tool "$B" "$AG")"
has "the subagent gets it after its tool call" "$id" "$out"
LOOM_SESSION="$B" LOOM_AGENT="$AG" "$LOOM_BIN" room reply --to "$id" "hooks/loom-hook.sh" >/dev/null
has "its reply reaches the other session directly" "from \"b-b1b1/agent-1\"" "$(prompt "$A")"
LOOM_SESSION="$B" LOOM_AGENT="$AG" "$LOOM_BIN" room say --to parent "halfway" >/dev/null
has "it speaks to its own session" "halfway" "$(tool "$B")"

echo "# a subagent's ask wakes its idle parent; its say and a busy parent don't"
stop "$B"
gap_ms="$(node --input-type=module -e 'console.log((await import(process.argv[1])).ASK_WAKE_GAP_MS)' "$r/hooks/loom-session.ts")"
sid="$(sub --json room say --to parent "fyi: tests are running" | jq -r .id)"
quiet=0; for _ in 1 2 3; do [[ "$(wakes "$B" 0 | jq '.seqs | length')" -eq 0 ]] && quiet=$((quiet + 1)); secs "$(awk "BEGIN{print $POLL_MS/1000}")"; done
chk "a subagent's say doesn't wake its idle parent (3 polls)" "$quiet" 3
has "the say is shown after the parent's next tool call" "$sid" "$(tool "$B")"
aid="$(sub --json room ask --to parent "which branch?" | jq -r .id)"
quiet=0; for _ in 1 2 3; do [[ "$(wakes "$B" 1 | jq '.seqs | length')" -eq 0 ]] && quiet=$((quiet + 1)); secs "$(awk "BEGIN{print $POLL_MS/1000}")"; done
chk "a subagent's ask doesn't wake its busy parent (3 polls)" "$quiet" 3
has "the busy parent gets the ask after its next tool call" "$aid" "$(tool "$B")"
as "$B" room reply --to "$aid" "main" >/dev/null
stop "$B"
for i in 1 2 3; do sub room ask --to parent "burst $i" >/dev/null; done
chk "a burst of 3 asks is one wake" "$(wakes "$B" 0 | jq -c '[(.seqs | length), .ask]')" "[3,true]"
for id in $(ids <<<"$(prompt "$B")"); do as "$B" room reply --to "$id" "ok" >/dev/null; done
stop "$B"
: >"$t/seen-ask"
# The module's poll for the parent, as above, now with the ask gap: on a wake the parent reads the asks and answers.
( last=""; while [[ ! -e "$t/stop-ask" ]]; do
    w="$(wakes "$B" 0 "$last")"
    if [[ "$(jq '.seqs | length' <<<"$w")" -gt 0 ]]; then
      at=$(now_ms); [[ "$(jq .ask <<<"$w")" == true ]] && last=$at
      out="$(prompt "$B")"
      for id in $(ids <<<"$out"); do echo "$id $at" >>"$t/seen-ask"; as "$B" room reply --to "$id" "answer:$id" >/dev/null; done
      stop "$B"
    fi
    secs "$(awk "BEGIN{print $POLL_MS/1000}")"
  done ) &
loop=$!
: >"$t/ask-idle"
for i in $(seq "$TRIALS"); do
  secs "$(awk "BEGIN{srand(200+$i); print $gap_ms/1000 + rand()*$POLL_MS/1000}")"
  s=$(now_ms); out="$(sub --json room ask --to parent "idle ask $i" --wait --timeout 30s)"
  echo "$(jq -r .asked.id <<<"$out") $s $(( $(now_ms) - s )) $(jq -r '.reply.reply_to + "=" + .reply.text' <<<"$out")" >>"$t/ask-idle"
done
touch "$t/stop-ask"; wait "$loop"
chk "every subagent ask woke its idle parent and got its own reply" \
  "$(awk '$4 == $1 "=answer:" $1 {n++} END {print n+0}' "$t/ask-idle")/$(wc -l <"$t/seen-ask" | tr -d ' ')" "$TRIALS/$TRIALS"
woke="$(join <(sort "$t/ask-idle") <(sort "$t/seen-ask") | awk '{print $NF-$2}' | stats)"
askrtt="$(awk '{print $3}' "$t/ask-idle" | stats)"
echo "subagent ask → idle parent woken (poll every ${POLL_MS}ms): $woke"
echo "subagent ask --wait → reply (idle parent): $askrtt"

echo "# handoff moves the claims"
w="$(as "$A" --json work new "Room proof item" --repo acme-engineering --type chore | jq -r .work.id)"
pr=https://github.com/acme/acme-engineering/pull/9137
as "$A" session claim work "$w" >/dev/null; as "$A" session claim branch item-9137-proof >/dev/null; as "$A" session claim pr "$pr" >/dev/null
chk "before: the PR is A's" "$(as "$B" --json session owner pr "$pr" | jq -r .session_id)" "$A"
chk "before: B can't take it" "$(as "$B" session claim pr "$pr" >/dev/null 2>&1; echo $?)" 3
hid="$(as "$A" --json room handoff --to b-b1b1 --work "$w" --branch item-9137-proof --pr "$pr" --ledger /tmp/ledger.md "yours: rebase then merge" | jq -r .id)"
has "the handoff arrives with how to accept it" "loom room ack $hid" "$(tool "$B")"
s=$(now_ms); out="$(as "$B" --json room ack "$hid")"; ack_ms=$(( $(now_ms) - s ))
chk "the accept moved the item, branch and PR" "$(jq -r '.transfer.moved | map(.kind) | sort | join(",")' <<<"$out")" "branch,pr,work"
for k in "work $w" "branch item-9137-proof" "pr $pr"; do
  chk "after: $k is B's" "$(as "$A" --json session owner $k | jq -r .session_id)" "$B"
done
chk "a second accept is refused" "$(as "$B" room ack "$hid" >/dev/null 2>&1; echo $?)" 3
has "the sender hears it was accepted" "accepted $w" "$(prompt "$A")"
echo "handoff accept (3 claims, one transaction): ${ack_ms}ms"

echo "# delivery after a restart"
jq -nc --arg s "$B" '{session_id:$s, hook_event_name:"SessionEnd", reason:"other"}' | hook session-end >/dev/null
rid="$(as "$A" --json room say --to b-b1b1 "for after your restart" | jq -r .id)"
out="$(start "$B" "$t/b" resume)"
has "the restarted session's start brief carries it" "for after your restart" "$out"
lacks "and it isn't shown twice" "$rid" "$(prompt "$B")"

echo "# secrets"
chk "a credential is refused" "$(as "$A" room say --to b-b1b1 "QA password: Hunter22!x" >/dev/null 2>&1; echo $?)" 3
has "the refusal points at the owner path" "loom room secret" "$(as "$A" room say --to b-b1b1 "token=ab12CD34ef56" 2>&1 || true)"
out="$(as "$A" --json room secret --for b-b1b1 "the QA DB password" --why "QA migration check")"
chk "the owner is asked to paste it (a command decision)" "$(jq -r .decision.kind <<<"$out")" command
has "the receiving session hears it is coming" "paste the QA DB password into this session" "$(tool "$B")"

live="not run (ROOM_PROOF_LIVE=1)"
if [[ "${ROOM_PROOF_LIVE:-}" == 1 ]]; then
  echo "# live: a real Claude Code, resumed inside its process, is woken by an ask"
  cwd="${ROOM_PROOF_LIVE_CWD:-$r}"
  # An interactive --plugin-dir session lays its editor types in the plugin folder; take away what it adds.
  [[ -e "$r/tsconfig.json" ]] && had_tsconfig=1 || had_tsconfig=0
  cc() { (cd "$cwd" && env -u CLAUDECODE -u CLAUDE_CODE_SESSION_ID -u CLAUDE_CODE_CHILD_SESSION -u CLAUDE_CODE_ENTRYPOINT \
    -u CLAUDE_CODE_MESSAGING_SOCKET -u CLAUDE_CODE_MESSAGING_TOKEN -u CLAUDE_PID claude --model haiku --plugin-dir "$r" "$@"); }
  S0="$(cc -p "Reply with just: ok" --output-format json </dev/null | jq -r .session_id)"
  [[ "$S0" =~ ^[0-9a-f-]{36}$ ]] && ok "a session to resume ($S0)" || bad "no session to resume (got '$S0')"
  cat >"$t/live.exp" <<EXP
set timeout 120
spawn -noecho env -u CLAUDECODE -u CLAUDE_CODE_SESSION_ID -u CLAUDE_CODE_CHILD_SESSION -u CLAUDE_CODE_ENTRYPOINT -u CLAUDE_CODE_MESSAGING_SOCKET -u CLAUDE_CODE_MESSAGING_TOKEN -u CLAUDE_PID claude --model haiku --plugin-dir $r --debug-file $t/live-debug.log
expect -timeout 6 -re "Quick.{0,12}safety" { exit 3 } timeout {}
sleep 4
send "/resume $S0"
sleep 1
send "\r"
while {![file exists $t/stop-live] && ![file exists $t/stop]} { expect -timeout 1 eof { exit } timeout {} }
send "\x03"; sleep 1; send "\x04"; sleep 1; send "\x04"
expect -timeout 10 eof
EXP
  (cd "$cwd" && expect "$t/live.exp" >"$t/live.out" 2>&1; echo $? >"$t/live.exit") &
  loop=$!
  for _ in $(seq 60); do
    [[ -e "$t/live.exit" ]] && break
    [[ "$(as "$A" --json room who | jq -r --arg s "$S0" '.members[] | select(.session_id == $s) | .status' 2>/dev/null)" == idle ]] && break
    secs 0.5
  done
  [[ "$(cat "$t/live.exit" 2>/dev/null)" == 3 ]] && bad "Claude Code asks to trust $cwd; set ROOM_PROOF_LIVE_CWD to a folder it trusts"
  chk "the resumed session is in the room, idle" "$(as "$A" --json room who | jq -r --arg s "$S0" '.members[] | select(.session_id == $s) | .status')" idle
  secs 3
  s=$(now_ms); lid="$(as "$A" --json room ask --to "$S0" "Reply to this with: pong" --by 10m | jq -r .id)"
  seen=""
  for _ in $(seq 60); do
    seen="$(as "$A" --json room show "$lid" | jq -r '.receipts[0].seen_at // empty')"; [[ -n "$seen" ]] && break
    secs 0.5
  done
  ms=$(( $(now_ms) - s ))
  touch "$t/stop-live"; wait "$loop" || true
  [[ "$had_tsconfig" == 1 ]] || rm -f "$r/tsconfig.json"
  kept="${TMPDIR:-/tmp}/room-proof-live-debug.log"
  [[ -n "$seen" ]] && ok "the ask woke the resumed idle session (${ms}ms)" || { cp "$t/live-debug.log" "$kept"; bad "the ask never woke the resumed session (debug log: $kept)"; }
  live="${ms}ms, a real session resumed inside its process (one trial)"
fi

cat <<EOF

## loom room proof ($(date -u +%Y-%m-%dT%H:%MZ), $TRIALS trials each)
| What | loom room | Built-in SendMessage (as documented) |
|---|---|---|
| Busy receiver, send → seen | $busy (tool call every ${GAP_MS}ms) | "at its next tool round": the same bound |
| Idle receiver, send → seen | $idle (inbox poll every ${POLL_MS}ms) | an idle teammate wakes on a message |
| Live Claude Code after /resume, ask → seen | $live | n/a |
| Subagent of another session | addressed by handle, answers anyone directly | a subagent reports to its parent, one hop |
| Subagent ask → idle parent woken | $woke; its say and a busy parent don't wake, a burst is one wake | a subagent's message waits for the parent |
| Subagent ask --wait → reply, idle parent | $askrtt (the parent answers at once) | n/a |
| ask --wait → correlated reply | $rtt, 3 concurrent asks, each matched by its id | free text, no request/reply link |
| Handoff accept | ${ack_ms}ms, 3 claims moved in one transaction, a second accept refused | no claims |
| After a restart | in the start brief, once | gone with the session |
| A credential in a message | refused; \`loom room secret\` asks the owner to paste it | not checked |
| post-tool hook cost, no mail | $(cat "$t/hook-idle") | n/a |
EOF
