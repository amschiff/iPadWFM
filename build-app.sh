#!/bin/sh
# Build the optimized local-architecture executable and package a Finder app.
set -eu
cd "$(dirname "$0")"
cargo build --locked --release
app="target/iPad Wi-Fi Meter.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp assets/Meter.icns "$app/Contents/Resources/"
cp Info.plist "$app/Contents/"
/usr/libexec/PlistBuddy -c "Set :MeterBuildDate $(date +%F)" "$app/Contents/Info.plist"
cp target/release/ipad-wifi-meter "$app/Contents/MacOS/iPad Wi-Fi Meter"
# Ad hoc signing permits local use; distribution signing is a separate step.
codesign --force --sign - "$app"
