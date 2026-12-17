#!/bin/bash
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."

fail() {
  printf '%s\n' "$*" >&2
  exit 1
}

[[ "$(uname -sm)" == "Darwin arm64" ]] || fail "请在 Apple Silicon Mac 上构建。"
export MACOSX_DEPLOYMENT_TARGET=14.0
desk=apps/desk/src-tauri
version=$(plutil -extract version raw "$desk/tauri.conf.json")
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "无效的版本号 $version"
name="Insen-$version-arm64.dmg"
for manifest in Cargo.toml "$desk/Cargo.toml"; do
  [[ "$(awk -F'"' '/^version =/{print $2; exit}' "$manifest")" == "$version" ]] || fail "$manifest 版本不匹配"
done
for manifest in apps/desk/package.json apps/core/Info.plist; do
  key=version
  [[ "$manifest" != *.plist ]] || key=CFBundleShortVersionString
  [[ "$(plutil -extract "$key" raw "$manifest")" == "$version" ]] || fail "$manifest 版本不匹配"
done
driver_version=$(plutil -extract CFBundleShortVersionString raw apps/driver/Info.plist)
[[ "$driver_version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "无效的驱动版本号"

pnpm -C apps/desk install --frozen-lockfile
pnpm -C apps/desk build
cargo build --release --locked -p insen-core -p insen-driver
cargo build --release --features custom-protocol --locked --manifest-path "$desk/Cargo.toml"

work=$(mktemp -d "${TMPDIR:-/tmp}/insen-build.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
root="$work/root"
app="$work/image/Insen.app"
helper="$app/Contents/Helpers/InsenSettings.app"
driver="$root/Library/Audio/Plug-Ins/HAL/Insen.driver"
mkdir -p "$helper/Contents/MacOS" "$helper/Contents/Resources" "$driver/Contents/MacOS" \
  "$app/Contents/MacOS" "$app/Contents/Resources"
cp apps/core/Info.plist "$app/Contents/"
cp LICENSE THIRD_PARTY_NOTICES.md "$app/Contents/Resources/"
cp apps/driver/Info.plist "$driver/Contents/"
cp "${CARGO_TARGET_DIR:-target}/release/insen-core" "$app/Contents/MacOS/"
cp "${CARGO_TARGET_DIR:-target}/release/libinsen_driver.dylib" "$driver/Contents/MacOS/Insen"
cp "${CARGO_TARGET_DIR:-$desk/target}/release/insen-desk" "$helper/Contents/MacOS/"
for bundle in "$helper" "$app"; do
  cp "$desk/icons/icon.icns" "$bundle/Contents/Resources/"
done

# Only the resident process uses Bluetooth and the remote's voice button.
info="$helper/Contents/Info.plist"
cp "$app/Contents/Info.plist" "$info"
plutil -replace CFBundleIdentifier -string io.insen.settings "$info"
plutil -replace CFBundleExecutable -string insen-desk "$info"
plutil -replace CFBundleName -string 应声设置 "$info"
plutil -replace CFBundleDisplayName -string 应声设置 "$info"
for key in LSUIElement NSSupportsAutomaticTermination NSInputMonitoringUsageDescription \
    NSBluetoothAlwaysUsageDescription NSBluetoothPeripheralUsageDescription; do
  plutil -remove "$key" "$info"
done

links=$(otool -L "$app/Contents/MacOS/insen-core")
[[ "$links" != *WebKit.framework* ]] || fail "常驻进程不应链接 WebKit。"
identity="${APP_SIGN_IDENTITY:--}"
sign=(--force --sign "$identity")
if [[ "$identity" != "-" ]]; then
  sign+=(--options runtime --timestamp)
else
  sign+=(--timestamp=none)
fi
sign_bundle() {
  local bundle="$1" release="$2" info binary minos
  info="$bundle/Contents/Info.plist"
  plutil -replace CFBundleShortVersionString -string "$release" "$info"
  plutil -replace CFBundleVersion -string "$release" "$info"
  binary="$bundle/Contents/MacOS/$(plutil -extract CFBundleExecutable raw "$info")"
  [[ -x "$binary" && "$(lipo -archs "$binary")" == arm64 ]] || fail "需要 arm64 可执行文件 $binary"
  minos=$(xcrun vtool -show-build "$binary" | awk '$1 == "minos" {print $2}')
  [[ "$minos" == 14.0 ]] || fail "$binary 的最低系统版本为 $minos，应为 14.0。"
  codesign "${sign[@]}" "$bundle"
  codesign --verify --deep --strict "$bundle"
}
sign_bundle "$helper" "$version"
sign_bundle "$driver" "$driver_version"

pkgbuild --root "$root" --install-location / --ownership recommended \
  --component-plist scripts/components.plist --identifier io.insen.driver.pkg \
  --version "$driver_version" "$work/Driver.pkg"
product=(--distribution scripts/Distribution.xml --package-path "$work")
if [[ -n "${INSTALLER_SIGN_IDENTITY:-}" ]]; then
  product+=(--sign "$INSTALLER_SIGN_IDENTITY" --timestamp)
fi
productbuild "${product[@]}" "$app/Contents/Resources/InsenDriver.pkg"
sign_bundle "$app" "$version"
ln -s /Applications "$work/image/Applications"
hdiutil create -volname Insen -srcfolder "$work/image" -format UDZO "$work/$name"
if [[ "$identity" != "-" ]]; then
  codesign --sign "$identity" --timestamp "$work/$name"
fi
hdiutil verify "$work/$name"

[[ ! -L dist ]] || fail "dist 是符号链接，已取消覆盖。"
mkdir -p dist
for bundle in "$app" "$driver"; do
  old="dist/${bundle##*/}"
  if [[ -e "$old" || -L "$old" ]]; then
    [[ ! -L "$old" && "$(plutil -extract CFBundleIdentifier raw "$old/Contents/Info.plist")" == \
      "$(plutil -extract CFBundleIdentifier raw "$bundle/Contents/Info.plist")" ]] ||
      fail "无法确认 $old 属于应声，已取消覆盖。"
  fi
done
rm -rf dist/Insen.app dist/Insen.driver
mv "$app" "$driver" "$work/$name" dist/
node scripts/manifest.mjs
printf '%s\n' "dist/Insen.app" "dist/Insen.driver" "dist/$name"
