# Sourced by every shell test that runs the real loom on a scratch database. Such a database is born without owner
# proof, so nothing a test runs can ever show the person at this Mac the system's owner check (Touch ID).
export LOOM_OWNER_PROOF=off

# Stops the test unless the scratch database at $1 was born without owner proof.
never_asks_the_owner() {
  local mode
  mode="$(sqlite3 "$1" "select value from meta where key = 'owner.proof'" 2>/dev/null || true)"
  if [[ "$mode" != off ]]; then
    echo "refusing to run: $1 would ask this Mac's real owner check (it was not born with LOOM_OWNER_PROOF=off)" >&2
    exit 1
  fi
}
