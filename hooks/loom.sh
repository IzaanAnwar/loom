#!/usr/bin/env bash
# Runs the loom binary: LOOM_BIN, else `loom` on PATH, else ~/.local/bin/loom (where `make install` puts it).
# Exits 127 when there is none.
# LOOM_FOUND_VIA tells `loom doctor` which way it was found (env, path or fallback).
if [[ -n "${LOOM_BIN:-}" ]]; then bin="$LOOM_BIN" via=env
else bin="$(command -v loom 2>/dev/null)" via=path; fi
[[ -z "$bin" && -x "$HOME/.local/bin/loom" ]] && bin="$HOME/.local/bin/loom" via=fallback
[[ -n "$bin" ]] || exit 127
LOOM_FOUND_VIA="$via" exec "$bin" "$@"
