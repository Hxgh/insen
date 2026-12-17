#!/bin/sh
# Exercise the actual bundle and Apple ABI without installing a system driver.
set -eu
cd "$(dirname "$0")/../.."
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/insen-host.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
bundle="$tmp/Insen.driver"
mkdir -p "$bundle/Contents/MacOS"
cargo build -p insen-driver --locked --release
cp apps/driver/Info.plist "$bundle/Contents/"
cp "${CARGO_TARGET_DIR:-target}/release/libinsen_driver.dylib" "$bundle/Contents/MacOS/Insen"
xcrun clang -std=c17 -Wall -Wextra -Werror -framework CoreFoundation -framework CoreAudio \
    apps/driver/test-host.c -o "$tmp/host"
"$tmp/host" "$bundle"
