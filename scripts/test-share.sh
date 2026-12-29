#!/bin/sh
# Tests what the iPhone share extension makes of texts, PDFs and pages. Its code
# for that needs no iPhone, so this compiles it for the Mac. Writes only to a
# temporary folder.
set -eu
cd "$(dirname "$0")/.."
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
share=src-tauri/gen/apple/ShareToFlare
xcrun swiftc -swift-version 5 -o "$folder/test" \
  "$share/SharedText.swift" "$share/Inbox.swift" scripts/test-share/main.swift
"$folder/test" "$folder"
