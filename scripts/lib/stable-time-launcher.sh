#!/bin/sh
# StableTime still validates its client configuration in the ordinary user namespace.
set -eu

stable_time_root="$HOME/.local/share/stable-time"
client="$stable_time_root/current/stable-time"
config="$stable_time_root/client.json"

if [ "${AGENT_BROWSER_RUNTIME_HOST:-}" = 1 ] &&
   [ "$#" = 2 ] && [ "$1" = mcp ] && [ "$2" = "$config" ] &&
   [ "$(/usr/bin/stat -c %u /home)" = 65534 ]; then
    exec /usr/bin/systemd-run --user --quiet --wait --pipe --collect \
        -p NoNewPrivileges=yes "$client" "$@"
fi
exec "$client" "$@"
