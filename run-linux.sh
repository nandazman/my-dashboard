#!/bin/sh
# Verify the Linux terminal and login flow before starting the browser dashboard.
set -eu
cd "$(dirname "$0")"

check_memory() {
    if ! awk '/^MemAvailable:/ { available = $2 } END { exit !(available > 4194304) }' /proc/meminfo; then
        echo 'Wait for more than 4 GiB of available RAM before building.' >&2
        exit 1
    fi
}

check_memory
cargo test --locked -j 1 --test server -- --test-threads=1
check_memory
cargo test --locked -j 1 --bins codex -- --test-threads=1
check_memory
exec cargo run --locked -j 1
