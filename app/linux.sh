#!/bin/sh
set -eu

app=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
if [ "${1:-}" = --install ]; then
    entries="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    mkdir -p "$entries"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    # Desktop Exec values undergo both string and argument unescaping.
    launcher=$(printf '%s' "$app/linux.sh" | sed 's/\\/\\\\\\\\/g; s/["$`]/\\\\&/g; s/%/%%/g')
    icon=$(printf '%s' "$app/icons/icon.png" | sed 's/\\/\\\\/g')
    cat >"$tmp/agent-dashboard-app.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Agent Dashboard
Comment=Manage Codex, Claude Code and opencode sessions
Exec="$launcher"
Icon=$icon
Terminal=false
Categories=Development;
EOF
    desktop-file-install --dir="$entries" "$tmp/agent-dashboard-app.desktop"
    test -s "$entries/agent-dashboard-app.desktop"
    exit 0
fi

notify() {
    echo "$1" >&2
    notify-send 'Agent Dashboard' "$1" 2>/dev/null || :
}

enough_memory() {
    awk '/^MemAvailable:/ { available = $2 } END { exit !(available > 4194304) }' /proc/meminfo
}

stop_build() {
    /usr/bin/kill -TERM -- "-$pid" 2>/dev/null || :
    wait "$pid" || :
    if [ "$#" -gt 0 ]; then notify "$1"; fi
    exit 1
}

export PATH="$HOME/.local/bin:$HOME/.bun/bin:$HOME/.cargo/bin:$PATH"
server="$app/../target/debug/agent-dashboard-rs"
export AGENT_DASHBOARD_SERVER="${AGENT_DASHBOARD_SERVER:-$server}"
if [ "$AGENT_DASHBOARD_SERVER" = "$server" ] && [ ! -x "$server" ]; then
    low='Build paused. Free more than 4 GiB of RAM, then reopen Agent Dashboard.'
    enough_memory || { notify "$low"; exit 1; }
    notify 'Building the dashboard server. The window will open when it is ready.'
    # Keep Cargo and rustc in their own process group so a cancelled build leaves no compiler running.
    CARGO_PROFILE_DEV_DEBUG=0 setsid cargo build --locked -j 1 --manifest-path "$app/../Cargo.toml" &
    pid=$!
    trap stop_build HUP INT TERM
    while kill -0 "$pid" 2>/dev/null; do
        enough_memory || stop_build "$low"
        sleep 5
    done
    trap - HUP INT TERM
    wait "$pid" || { notify 'Build failed. Run app/linux.sh in a terminal for details.'; exit 1; }
fi

# The GTK launcher hosts the interactive desktop sprite.
set -- /usr/bin/python3 -B "$app/linux.py" "$@"

deps="$app/target/linux-deps/usr"
if [ -d "$deps/lib/webkit2gtk-4.1" ] && ! pkg-config --exists webkit2gtk-4.1; then
    # WebKit needs device access including /dev/urandom in the local runtime.
    exec bwrap --bind / / --dev-bind /dev /dev --overlay-src /usr --overlay-src "$deps" --ro-overlay /usr -- "$@"
fi
if ! pkg-config --exists webkit2gtk-4.1; then
    notify 'WebKitGTK 4.1 is missing. Install webkit2gtk-4.1 and restart Agent Dashboard.'
    exit 1
fi
exec "$@"
