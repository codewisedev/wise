#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
prefix="${1:-$HOME/.local}"
cargo build --locked --release -p wise-desktop
install -Dm755 target/release/wise "$prefix/bin/wise"
install -Dm644 assets/wise.desktop "$prefix/share/applications/wise.desktop"
install -Dm644 assets/wise.svg "$prefix/share/icons/hicolor/scalable/apps/wise.svg"
printf 'Installed Wise in %s. Ensure %s/bin is on PATH.\n' "$prefix" "$prefix"
