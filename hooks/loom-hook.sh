#!/usr/bin/env bash
# Runs `loom hook [--runtime NAME] <event>` on the hook's stdin. Fails open: no loom binary, LOOM_HOOKS=off, or any
# loom failure prints nothing and exits 0, so only loom's own deny (printed as JSON, exit 0) ever stops a call.
[[ "${LOOM_HOOKS:-on}" == off ]] && exit 0
out="$("$(dirname "${BASH_SOURCE[0]}")/loom.sh" hook "$@" 2>/dev/null)" || exit 0
printf '%s' "$out"
