#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --locked --profile dist -p wise-desktop
version=$(sed -n "s/^version = \"\(.*\)\"/\1/p" Cargo.toml | head -1)
bundle="dist/wise-${version}-linux-$(uname -m)"
if [[ -e "$bundle" ]]; then
  echo "Bundle already exists: $bundle. Choose a new output directory or remove the previous generated bundle." >&2
  exit 1
fi
mkdir -p "$bundle/bin" "$bundle/share/applications" "$bundle/share/icons/hicolor/scalable/apps"
cp target/dist/wise "$bundle/bin/wise"
cp assets/wise.desktop "$bundle/share/applications/wise.desktop"
cp assets/wise.svg "$bundle/share/icons/hicolor/scalable/apps/wise.svg"
cp README.md LICENSE NOTICE THIRD_PARTY_NOTICES.md "$bundle/"
cp -R dependency-licenses docs "$bundle/"
tar -C dist -czf "$bundle.tar.gz" "$(basename "$bundle")"
printf 'Created %s.tar.gz\n' "$bundle"
