#!/usr/bin/env bash
# Real Chrome and Remote View's AT-SPI adapter in a disposable desktop.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${AGENT_BROWSER_REMOTE_VIEW_ACCESSIBILITY_HELPER:?Set this to Remote View tools/desktop_accessibility.py}"
[[ -r "$AGENT_BROWSER_REMOTE_VIEW_ACCESSIBILITY_HELPER" ]]
export AGENT_BROWSER_REMOTE_VIEW_ACCESSIBILITY_HELPER
space=$(mktemp -d)
trap 'rm -rf -- "$space"' EXIT
scripts/ci/cargo-safe.sh test --manifest-path cli/Cargo.toml --bin agent-browser --no-run --message-format=json > "$space/build.jsonl"
bin=$(python3 - "$space/build.jsonl" <<'PY'
import json, sys
for line in open(sys.argv[1]):
    record = json.loads(line)
    if record.get("reason") == "compiler-artifact" and record["target"]["name"] == "agent-browser" and record["profile"]["test"]:
        print(record["executable"])
        break
else:
    raise SystemExit("Cargo did not report the CLI test executable")
PY
)
mkdir -p "$space"/{home,config,state,cache,data,runtime}
chmod 700 "$space/runtime"
export HOME="$space/home" XDG_CONFIG_HOME="$space/config" XDG_STATE_HOME="$space/state" XDG_CACHE_HOME="$space/cache" XDG_DATA_HOME="$space/data" XDG_RUNTIME_DIR="$space/runtime"
export AGENT_BROWSER_HOME="$HOME/.agent-browser" RUST_MIN_STACK=16777216
unset AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE
dbus-run-session -- xvfb-run -a bash -eu -o pipefail -c '
    space=$1
    openbox >/dev/null 2>&1 &
    wm=$!
    export AGENT_BROWSER_NATIVE_TAB_FIXTURE_BLOCK_FILE="$space/blocked"
    python3 scripts/fixtures/native-tab-expiry-owner.py --owner-helper "$AGENT_BROWSER_REMOTE_VIEW_ACCESSIBILITY_HELPER" --origin-file "$space/origin" --block-file "$AGENT_BROWSER_NATIVE_TAB_FIXTURE_BLOCK_FILE" &
    provider=$!
    trap "kill $provider $wm 2>/dev/null || true" EXIT
    for _ in {1..100}; do
        [[ -s "$space/origin" ]] && break
        sleep 0.05
    done
    AGENT_BROWSER_REMOTE_VIEW_ORIGIN=$(cat "$space/origin")
    export AGENT_BROWSER_REMOTE_VIEW_ORIGIN
    "$2" workspace_native_tab_expiry --test-threads=1 --ignored --nocapture
' fixture "$space" "$bin"
