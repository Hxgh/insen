# 贡献与发布

在 Apple Silicon Mac 上运行 `bash scripts/check.sh`，覆盖前端构建、Rust 格式、测试、Clippy 和 HAL 临时宿主。实机验证见 [验收清单](docs/PRODUCT.md)。报告问题请附 macOS、应声版本、遥控器型号和复现步骤，移除设备标识和个人内容。

## 来源核对

提交前记录第三方代码、图形、字体和参考资料的出处及许可。协议兼容测试请使用自己采集并可公开的数据或自行构造的样本。对照 [来源说明](THIRD_PARTY_NOTICES.md) 复核 GPL 实现与品牌素材，不能确认权利时先排除相关内容。分发前整理实际链接和打包依赖的许可文本。

## macOS 发布

1. 同步根 Cargo.toml、设置端 Cargo.toml、package.json、tauri.conf.json、核心 Info.plist 和两份锁文件。驱动独立版本。
2. 使用 Developer ID Application 和 Installer 身份执行 `bash scripts/build-macos.sh`。CI 默认产物使用临时签名，只用于测试。签名凭据留在本地钥匙串。
3. 完成公证、装订和 Gatekeeper 验证（或在设置 `APP_SIGN_IDENTITY`、`APPLE_ID`、`APPLE_APP_PASSWORD`、`APPLE_TEAM_ID` 后使用 `--notarize`），确认新装、升级及关闭设置后收音正常。最终 DMG 有变化时，设置 `RELEASE_NOTES` 后运行 `node scripts/manifest.mjs`，再在 `dist` 目录运行 `shasum -a 256 -c SHA256SUMS.txt` 校验。
4. 正式 GitHub Release 使用 `vX.Y.Z` 标签（见 [发布指南](RELEASING.md)），上传 `Insen-X.Y.Z-arm64.dmg`（或临时签名测试版的 `-unsigned.dmg`）、`SHA256SUMS.txt` 和统一 `platforms` 结构的 `latest.json`。客户端优先读取清单，失败依次回退 GitHub Releases API 与 HTML `expanded_assets`；已签名客户端严格拒绝 `-unsigned` 产物并在打开 DMG 前核对签名与 `TeamIdentifier`。发布后用上一版测试更新。
