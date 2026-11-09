#!/usr/bin/env bash
# Runs the loom binary: LOOM_BIN, else `loom` on PATH, else ~/.local/bin/loom (where `make install` puts it).
# Exits 127 when there is none.
bin="${LOOM_BIN:-$(command -v loom 2>/dev/null)}"
[[ -z "$bin" && -x "$HOME/.local/bin/loom" ]] && bin="$HOME/.local/bin/loom"
[[ -n "$bin" ]] || exit 127
exec "$bin" "$@"
