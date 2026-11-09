#!/usr/bin/env bash
# Run: tests/statusline.test.sh.
set -euo pipefail
r="$(cd "$(dirname "$0")/.." && pwd)"
S="$r/scripts/statusline.sh"
ok() { echo "ok   $1"; }; bad() { echo "FAIL $1" >&2; exit 1; }
has() { grep -qF -- "$2" <<<"$3" && ok "$1" || bad "$1 (no '$2' in '$3')"; }
lacks() { grep -qF -- "$2" <<<"$3" && bad "$1 ('$2' in '$3')" || ok "$1"; }
plain() { sed $'s/\x1b\\[[0-9;]*m//g'; }
in='{"model":{"display_name":"Opus 5.5"},"effort":{"level":"high"},"context_window":{"used_percentage":64.4,"total_input_tokens":1180000,"total_output_tokens":52000},"cost":{"total_cost_usd":4.127},"rate_limits":{"five_hour":{"used_percentage":42,"resets_at":1762101000},"seven_day":{"used_percentage":91,"resets_at":1762500000}},"workspace":{"current_dir":"/Users/owner/Work/acme"}}'

out="$("$S" <<<"$in")"
line="$(plain <<<"$out")"
has "model and effort first" "Opus 5.5 high · ctx 64% · " "$line"
has "session cost and tokens" "\$4.13 1.2M tok" "$line"
has "5h limit with its reset" "5h 42% ↻" "$line"
has "weekly limit" "wk 91% ↻" "$line"
has "a limit past 85% is red" $'\e[31m91%' "$out"
lacks "no directory" "acme" "$line"
lacks "no loom counts" "needs you" "$line"
lacks "no PR counts" "PRs" "$line"

line="$("$S" <<<'{"model":{"display_name":"Sonnet"},"cost":{"total_cost_usd":0.4},"context_window":{"total_input_tokens":900,"total_output_tokens":0}}' | plain)"
[[ "$line" == 'Sonnet · $0.40 900 tok' ]] && ok "only what the input has" || bad "only what the input has ('$line')"
"$S" <<<'not json' >/dev/null
ok "bad input prints without failing"

start=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
for _ in 1 2 3 4 5 6 7 8 9 10; do "$S" <<<"$in" >/dev/null; done
ms=$(perl -MTime::HiRes=time -e "printf '%d', (time - $start) * 1000 / 10")
(( ms <= 50 )) && ok "fast (${ms} ms a run)" || bad "slow (${ms} ms a run)"
echo "all passed"
