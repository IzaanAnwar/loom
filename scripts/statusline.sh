#!/bin/bash
# Claude Code status line (settings statusLine command): model, context, session cost and tokens, and the rate
# limits, all from the stdin JSON.
input=$(cat)

fields=$(jq -r '
  def pct: if . == null then "" else (. | round | tostring) end;
  def at($f): if . == null then "" else (. | strflocaltime($f)) end;
  def tokens: if . == null or . == 0 then ""
    elif . >= 1000000 then "\((. / 100000 | floor) / 10)M"
    elif . >= 1000 then "\(. / 1000 | floor)k"
    else tostring end;
  [ (.model.display_name // .model.id // ""),
    (.effort.level // ""),
    (.context_window.used_percentage | pct),
    (if .cost.total_cost_usd == null then "" else (.cost.total_cost_usd * 100 | round / 100 | tostring) end),
    ((.context_window.total_input_tokens // 0) + (.context_window.total_output_tokens // 0) | tokens),
    (.rate_limits.five_hour.used_percentage | pct),
    (.rate_limits.five_hour.resets_at | at("%H:%M")),
    (.rate_limits.seven_day.used_percentage | pct),
    (.rate_limits.seven_day.resets_at | at("%a %H:%M"))
  ] | join("\u001f")' <<<"$input" 2>/dev/null) || fields=""
IFS=$'\x1f' read -r model effort ctx cost tokens five five_at week week_at <<<"$fields"

R=$'\e[0m'; DIM=$'\e[2m'; BOLD=$'\e[1m'
RED=$'\e[31m'; GREEN=$'\e[32m'; YELLOW=$'\e[33m'; MAGENTA=$'\e[35m'; CYAN=$'\e[36m'
level() { if (( $1 > 85 )); then printf %s "$RED"; elif (( $1 > 60 )); then printf %s "$YELLOW"; else printf %s "$GREEN"; fi; }

parts=()
[[ -n "$model" ]] && parts+=("${BOLD}${CYAN}${model}${R}${effort:+ ${MAGENTA}${effort}${R}}")
[[ -n "$ctx" ]] && parts+=("ctx $(level "$ctx")${ctx}%${R}")
[[ -n "$cost" ]] && parts+=("$(printf '$%.2f' "$cost")${tokens:+ ${DIM}${tokens} tok${R}}")
[[ -n "$five" ]] && parts+=("5h $(level "$five")${five}%${R}${five_at:+ ${DIM}↻${five_at}${R}}")
[[ -n "$week" ]] && parts+=("wk $(level "$week")${week}%${R}${week_at:+ ${DIM}↻${week_at}${R}}")

out=""
for p in "${parts[@]}"; do out+="${out:+ ${DIM}·${R} }${p}"; done
printf '%s' "$out"
