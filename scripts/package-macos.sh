#!/usr/bin/env bash
set -euo pipefail
[[ "$(uname -s)" == Darwin ]] || { echo "Build macOS packages on macOS." >&2; exit 1; }
cd "$(dirname "$0")/.."
cargo build --locked --profile dist -p wise-desktop
bundle="dist/Wise.app"
[[ ! -e "$bundle" ]] || { echo "Bundle already exists: $bundle" >&2; exit 1; }
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp target/dist/wise "$bundle/Contents/MacOS/Wise"
cat > "$bundle/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleName</key><string>Wise</string><key>CFBundleIdentifier</key><string>app.wise.desktop</string><key>CFBundleExecutable</key><string>Wise</string><key>CFBundleVersion</key><string>0.2.0</string><key>CFBundlePackageType</key><string>APPL</string><key>NSHighResolutionCapable</key><true/></dict></plist>
PLIST
cp LICENSE NOTICE THIRD_PARTY_NOTICES.md "$bundle/Contents/Resources/"
cp -R dependency-licenses "$bundle/Contents/Resources/"
printf 'Created %s (unsigned; signing and notarization require your distribution identity).\n' "$bundle"
