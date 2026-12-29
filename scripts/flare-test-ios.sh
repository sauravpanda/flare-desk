#!/bin/sh
# Builds Flare Test for an iPhone or the Simulator: the same app under its own
# name and IDs, so that it can be installed beside Flare Desk, and with the share
# extension. Takes the options of `tauri ios build`. A build for a device needs
# the app group and app IDs in docs/phone-text.md, and lets Xcode change the
# Apple account: Tauri always passes -allowProvisioningUpdates.
set -eu
cd "$(dirname "$0")/.."
# Tauri writes the app's ID into this file. Put back what was there.
project=src-tauri/gen/apple/flare-desk.xcodeproj/project.pbxproj
before=$(mktemp)
cp "$project" "$before"
trap 'cp "$before" "$project"; rm -f "$before"' EXIT
trap 'exit 1' INT TERM
# The first is for Xcode (see project.yml), the second for Tauri.
TAURI_FLARE_BUILD=test npm run tauri ios build -- \
  --config '{"identifier":"com.flarellm.desk.test"}' "$@"
