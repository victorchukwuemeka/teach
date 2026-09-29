#!/usr/bin/env bash
# Launch teach with credentials read from the .env files where they already live.
#
# Why this exists: the keys are not secrets the user has to remember or paste.
# They are sitting in two .env files belonging to two sibling projects, and
# requiring a manual `export` before every run is how a working setup gets
# reported as "it doesn't work".
#
# Neither key is printed, and neither is required to be present -- see the
# "partial" handling below, because one dead provider should not stop the app.
#
# Usage:
#   ./run.sh                 normal: hold Ctrl+Alt+Space, overlay held 20s
#   ./run.sh --once 5        one pass, overlay held 5s (good for screenshots)
#   ./run.sh --once 5 "ask:what does this error mean?"
#                            one pass with a question about the screen

set -euo pipefail
cd "$(dirname "$0")"

# Read one key out of a .env file without sourcing the file (which would also
# export whatever else is in it) and without echoing the value.
key_from() {
    local file=$1 name=$2
    [ -r "$file" ] || return 0
    local v
    v=$(grep -m1 "^${name}=" "$file" 2>/dev/null | cut -d= -f2- | tr -d '"'\''[:space:]') || true
    [ -n "$v" ] && printf '%s' "$v"
}

VIVID_API_KEY=${VIVID_API_KEY:-$(key_from ../cms/bot-service/.env VIVID_API_KEY)}
OPENROUTER_API_KEY=${OPENROUTER_API_KEY:-$(key_from ../vivid/packages/agent-runtime/.env OPENROUTER_API_KEY)}
export VIVID_API_KEY OPENROUTER_API_KEY

# An already-exported key always wins, so CI and one-off overrides still work.

if [ -n "${VIVID_API_KEY:-}" ]; then
    echo "primary   vivid  (from ${VIVID_API_KEY_OVERRIDE:-cms .env})"
else
    echo "primary   mock   (no VIVID_API_KEY found -- nothing real to see)" >&2
fi

if [ -n "${OPENROUTER_API_KEY:-}" ]; then
    echo "fallback  openrouter free models (only used if the primary refuses)"
else
    echo "fallback  none   (no OPENROUTER_API_KEY found)" >&2
fi

if [ -z "${VIVID_API_KEY:-}" ] && [ -z "${OPENROUTER_API_KEY:-}" ]; then
    cat >&2 <<'EOF'

No credentials found anywhere. teach needs a model to read the screen with, and
with none of the above it will run against the mock reasoner, which ignores the
image and says so. Fix by setting either variable in the environment:

    VIVID_API_KEY=...         ./run.sh
    OPENROUTER_API_KEY=...    ./run.sh
EOF
    exit 1
fi

exec cargo run --release -q -p teach-overlay -- "$@"
