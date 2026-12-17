#!/bin/bash
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin

if [[ "$EUID" != 0 ]]; then
  echo "请先退出应声，再运行 sudo scripts/uninstall-macos.sh。" >&2
  exit 1
fi

app=/Applications/Insen.app
driver=/Library/Audio/Plug-Ins/HAL/Insen.driver
check_bundle() {
  local bundle="$1" expected="$2"
  [[ -e "$bundle" || -L "$bundle" ]] || return 0
  if [[ -L "$bundle" || ! -d "$bundle" ||
        "$(plutil -extract CFBundleIdentifier raw "$bundle/Contents/Info.plist")" != "$expected" ]]; then
    echo "无法确认 $bundle 属于应声，已取消卸载。" >&2
    exit 1
  fi
}

# Validate every installed bundle before removing anything. Keep user settings.
check_bundle "$app" io.insen.app
check_bundle "$app/Contents/Helpers/InsenSettings.app" io.insen.settings
check_bundle "$driver" io.insen.driver
rm -rf "$app" "$driver"
for receipt in io.insen.pkg io.insen.driver.pkg; do
  if pkgutil --pkg-info "$receipt" >/dev/null 2>&1; then
    pkgutil --forget "$receipt"
  fi
done
echo "已卸载应声并保留个人设置。请重启 Mac 以移除虚拟麦克风。"
