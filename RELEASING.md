# 发布指南

应声当前仅分发 macOS 14+（Apple Silicon）DMG 安装包。Windows 设置端目前为离线偏好编辑，不提供自动更新器或安装器。

## 版本同步

发版前先同步以下 5 个文件中的 `X.Y.Z` 版本号，并更新两份 `Cargo.lock`（`apps/driver/Info.plist` 为驱动独立版本）：

- `Cargo.toml`
- `apps/desk/src-tauri/Cargo.toml`
- `apps/desk/src-tauri/tauri.conf.json`
- `apps/desk/package.json`
- `apps/core/Info.plist`

`release.yml` 在推送正式 `vX.Y.Z` 标签时会校验这 5 个文件与标签一致；若不一致会直接报错退出，避免在 CI 中修改清单破坏 `--locked` 构建。

## GitHub Secrets

| Secret | 用途 | 必填 |
| --- | --- | --- |
| `APPLE_SIGN_ID` | Developer ID Application 签名身份 | 正式签名必填 |
| `APPLE_CERT_P12_BASE64` | 签名证书 `.p12` 的 Base64 内容 | 正式签名必填 |
| `APPLE_CERT_PASSWORD` | `.p12` 证书密码 | 正式签名必填 |
| `APPLE_INSTALLER_SIGN_ID` | Developer ID Installer 签名身份（用于 `InsenDriver.pkg`） | 可选 |
| `APPLE_TEAM_ID` | Apple Team ID | 自动公证必填 |
| `APPLE_ID` | Apple ID 邮箱 | 自动公证必填 |
| `APPLE_APP_PASSWORD` | Apple 专用密码 | 自动公证必填 |

未配置签名凭据时，工作流自动退回临时签名并输出 `Insen-X.Y.Z-arm64-unsigned.dmg`（不公证）。临时钥匙串会在构建结束后通过 `if: always()` 步骤清理。

## 发布流程

1. 运行 `node scripts/check-public.mjs` 与 `bash scripts/check.sh`。
2. 提交版本变更后，推送 `vX.Y.Z` 标签触发 `.github/workflows/release.yml`；也可通过 `workflow_dispatch` 手动触发（留空 `tag` 时生成 `v<当前版本>-build.<run>` 预发布）。
3. 工作流完成构建、签名（如有凭据）、公证装订（如有凭据）、清理临时钥匙串，并在 `dist-release/` 生成：
   - 签名版：`Insen-X.Y.Z-arm64.dmg`；或未签名版：`Insen-X.Y.Z-arm64-unsigned.dmg`
   - `SHA256SUMS.txt`
   - `latest.json`
4. 发布后使用上一版本实机验证检查更新、断点续传、摘要校验、打开 DMG 及升级后收音正常。

## 产物与清单契约

`scripts/manifest.mjs` 输出 `SHA256SUMS.txt` 与统一 `platforms` 结构的 `latest.json`：

```json
{
  "version": "X.Y.Z",
  "tag": "vX.Y.Z",
  "pub_date": "2026-01-01T00:00:00.000Z",
  "notes": "...",
  "url": "https://github.com/Hxgh/insen/releases/tag/vX.Y.Z",
  "platforms": {
    "darwin-aarch64-dmg": {
      "url": "https://github.com/Hxgh/insen/releases/download/vX.Y.Z/Insen-X.Y.Z-arm64.dmg",
      "sha256": "<64 位小写十六进制>",
      "size": 1234567
    }
  }
}
```

未签名产物使用平台键 `darwin-aarch64-unsigned-dmg`。客户端校验规则：

- 优先读取 `latest.json`（兼容旧版 `{ tag_name, assets }` 格式），失败依次回退 GitHub Releases API 与 HTML `expanded_assets`。
- 具有真实 `TeamIdentifier` 的已签名客户端在三层解析中均拒绝 `-unsigned` 产物，并在打开 DMG 前核对签名与 `TeamIdentifier` 一致。
- 客户端不会自动替换 `Insen.app`；校验通过后仅打开 DMG，由用户确认停止收音并退出应声后手动拖入「应用程序」。

## 本地构建与参数

```sh
bash scripts/build-macos.sh [--skip-frontend] [--unsigned] [--notarize] [--out-dir <dir>]
```

- `--skip-frontend`：跳过 `pnpm install` 与前端构建（适合已在 `scripts/check.sh` 之后执行）。
- `--unsigned`：强制使用临时签名，输出 `Insen-X.Y.Z-arm64-unsigned.dmg`（与 `--notarize` 互斥）。
- `--notarize`：显式要求对 `Insen.app` 与 DMG 执行公证装订（未传时若同时设置了非临时 `APP_SIGN_IDENTITY`、`APPLE_ID`、`APPLE_APP_PASSWORD` 与 `APPLE_TEAM_ID` 也会自动公证）。
- `--out-dir <dir>`：指定输出目录（默认 `dist`）。

生成最终产物后校验：

```sh
cd dist && shasum -a 256 -c SHA256SUMS.txt
```
