#!/bin/bash
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."

fail() {
  printf '%s\n' "$*" >&2
  exit 1
}

skip_frontend=0
unsigned=0
notarize_flag=0
out_dir="dist"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-frontend)
      skip_frontend=1
      shift
      ;;
    --unsigned)
      unsigned=1
      shift
      ;;
    --notarize)
      notarize_flag=1
      shift
      ;;
    --out-dir)
      [[ $# -ge 2 && -n "$2" ]] || fail "缺少 --out-dir 参数值。"
      out_dir="$2"
      shift 2
      ;;
    *)
      fail "用法: bash scripts/build-macos.sh [--skip-frontend] [--unsigned] [--notarize] [--out-dir <dir>]"
      ;;
  esac
done

[[ "$(uname -sm)" == "Darwin arm64" ]] || fail "请在 Apple Silicon Mac 上构建。"
export MACOSX_DEPLOYMENT_TARGET=14.0
desk=apps/desk/src-tauri
version=$(plutil -extract version raw "$desk/tauri.conf.json")
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "无效的版本号 $version"

if [[ "$unsigned" -eq 1 ]]; then
  [[ "$notarize_flag" -eq 0 ]] || fail "--unsigned 与 --notarize 不能同时使用。"
  identity="-"
  installer_identity=""
else
  identity="${APP_SIGN_IDENTITY:--}"
  installer_identity="${INSTALLER_SIGN_IDENTITY:-}"
fi
if [[ "$identity" == "-" ]]; then
  name="Insen-$version-arm64-unsigned.dmg"
else
  name="Insen-$version-arm64.dmg"
fi

notarize=0
if [[ "$notarize_flag" -eq 1 ]]; then
  [[ "$identity" != "-" ]] || fail "--notarize 需要非临时的 APP_SIGN_IDENTITY。"
  [[ -n "${APPLE_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" && -n "${APPLE_TEAM_ID:-}" ]] || \
    fail "--notarize 需要设置 APPLE_ID、APPLE_APP_PASSWORD 和 APPLE_TEAM_ID。"
  notarize=1
elif [[ "$unsigned" -eq 0 && "$identity" != "-" && -n "${APPLE_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" && -n "${APPLE_TEAM_ID:-}" ]]; then
  notarize=1
fi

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

if [[ "$skip_frontend" -eq 0 ]]; then
  pnpm -C apps/desk install --frozen-lockfile
  pnpm -C apps/desk build
fi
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
strip -x "$app/Contents/MacOS/insen-core" "$helper/Contents/MacOS/insen-desk"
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
    NSBluetoothAlwaysUsageDescription NSBluetoothPeripheralUsageDescription NSMicrophoneUsageDescription; do
  plutil -remove "$key" "$info"
done

links=$(otool -L "$app/Contents/MacOS/insen-core")
[[ "$links" != *WebKit.framework* ]] || fail "常驻进程不应链接 WebKit。"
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
if [[ -n "$installer_identity" ]]; then
  product+=(--sign "$installer_identity" --timestamp)
fi
productbuild "${product[@]}" "$app/Contents/Resources/InsenDriver.pkg"
sign_bundle "$app" "$version"

if [[ "$notarize" -eq 1 ]]; then
  ditto -c -k --keepParent "$app" "$work/Insen.zip"
  xcrun notarytool submit "$work/Insen.zip" \
    --apple-id "$APPLE_ID" --password "$APPLE_APP_PASSWORD" --team-id "$APPLE_TEAM_ID" --wait
  xcrun stapler staple "$app"
  xcrun stapler validate "$app"
fi

ln -s /Applications "$work/image/Applications"
hdiutil create -volname Insen -srcfolder "$work/image" -format UDZO "$work/$name"
if [[ "$identity" != "-" ]]; then
  codesign --sign "$identity" --timestamp "$work/$name"
fi
hdiutil verify "$work/$name"

if [[ "$notarize" -eq 1 ]]; then
  xcrun notarytool submit "$work/$name" \
    --apple-id "$APPLE_ID" --password "$APPLE_APP_PASSWORD" --team-id "$APPLE_TEAM_ID" --wait
  xcrun stapler staple "$work/$name"
  xcrun stapler validate "$work/$name"
fi

[[ ! -L "$out_dir" ]] || fail "$out_dir 是符号链接，已取消覆盖。"
mkdir -p "$out_dir"
for bundle in "$app" "$driver"; do
  old="$out_dir/${bundle##*/}"
  if [[ -e "$old" || -L "$old" ]]; then
    [[ ! -L "$old" && "$(plutil -extract CFBundleIdentifier raw "$old/Contents/Info.plist")" == \
      "$(plutil -extract CFBundleIdentifier raw "$bundle/Contents/Info.plist")" ]] ||
      fail "无法确认 $old 属于应声，已取消覆盖。"
  fi
done
rm -rf "$out_dir/Insen.app" "$out_dir/Insen.driver"
mv "$app" "$driver" "$work/$name" "$out_dir/"
node scripts/manifest.mjs --out-dir "$out_dir" --asset "$name"
printf '%s\n' "$out_dir/Insen.app" "$out_dir/Insen.driver" "$out_dir/$name"
