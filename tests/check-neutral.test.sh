#!/usr/bin/env bash
# Run: tests/check-neutral.test.sh. The neutral-name check passes a clean tree and fails a planted name.
set -euo pipefail
r="$(cd "$(dirname "$0")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
ok() { echo "ok   $1"; }; bad() { echo "FAIL $1" >&2; exit 1; }
git -C "$t" init -q
mkdir -p "$t/loom/src" "$t/scripts"
cp "$r/scripts/check-neutral.sh" "$r/scripts/neutral-names.txt" "$t/scripts/"
echo 'fn main() {}' >"$t/loom/src/main.rs"
git -C "$t" add -A
"$t/scripts/check-neutral.sh" "$t" >/dev/null 2>&1 && ok "a clean tree passes" || bad "a clean tree passes"
name="sea""ionl-dev"
echo "const ORG: &str = \"$name\";" >"$t/loom/src/org.rs"
out="$("$t/scripts/check-neutral.sh" "$t" 2>&1)" && bad "a planted name in a new file fails" || ok "a planted name in a new file fails"
grep -q 'loom/src/org.rs:1:' <<<"$out" && ok "the hit names its file and line" || bad "the hit names its file and line ($out)"
rm "$t/loom/src/org.rs"
echo "// by $(echo "I""ZAAN" | tr 'A-Z' 'a-z')" >>"$t/loom/src/main.rs"
"$t/scripts/check-neutral.sh" "$t" >/dev/null 2>&1 && bad "a tracked file's change fails, any case" || ok "a tracked file's change fails, any case"
echo "Cert""Ping" >"$t/loom/src/main.rs"
"$t/scripts/check-neutral.sh" "$t" >/dev/null 2>&1 && bad "the product name fails" || ok "the product name fails"
echo "tag b""toc-v1" >"$t/loom/src/main.rs"
"$t/scripts/check-neutral.sh" "$t" >/dev/null 2>&1 && bad "the old tag prefix fails" || ok "the old tag prefix fails"
echo "she s""ai: so" >"$t/loom/src/main.rs"
"$t/scripts/check-neutral.sh" "$t" >/dev/null 2>&1 && bad "a teammate's name fails" || ok "a teammate's name fails"
echo "Work: C""ER-12" >"$t/loom/src/main.rs"
"$t/scripts/check-neutral.sh" "$t" >/dev/null 2>&1 && bad "the old item key fails" || ok "the old item key fails"
printf '%s\n' 'let s = "\nC''ER-42";' >"$t/loom/src/main.rs"
"$t/scripts/check-neutral.sh" "$t" >/dev/null 2>&1 && bad "the old key after an escape fails" || ok "the old key after an escape fails"
printf '%s\n' 'let s = "\tc''er-42";' >"$t/loom/src/main.rs"
"$t/scripts/check-neutral.sh" "$t" >/dev/null 2>&1 && bad "the old key after a tab escape fails" || ok "the old key after a tab escape fails"
echo "it said so" >"$t/loom/src/main.rs"
"$t/scripts/check-neutral.sh" "$t" >/dev/null 2>&1 && ok "a word containing it passes" || bad "a word containing it passes"
"$r/scripts/check-neutral.sh" >/dev/null && ok "this repo passes" || bad "this repo passes"
