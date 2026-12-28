# 来源与许可

应声的原创代码采用 [MIT](LICENSE)。以下项目及其商标、素材和第三方依赖保留各自的许可和权利。

- [无线麦 SayAll](https://github.com/HD838A/remote-mic-app/tree/cc567f01ad4f50051e61ae55b81c18e847bbf806) 的 macOS 代码采用 GPL-3.0-only。开发中对照了 ATVV 会话、HID 用法、Fn 触发、默认键位和遥控器照片。应声使用 Rust、Tauri 和独立 HAL 插件。请勿把上游源码、驱动、照片或专有品牌图标放入 MIT 发行包。上游另有 [品牌许可](https://github.com/HD838A/remote-mic-app/blob/cc567f01ad4f50051e61ae55b81c18e847bbf806/LOGO-LICENSE.md)。
- [Fesen](https://github.com/Hxgh/fesen) 的界面令牌、窗口布局和更新交互为设计参考，[Tauri Kit](https://github.com/Hxgh/tauri-kit) 提供 `apps/desk/src/kit` 与 `apps/desk/src-tauri/src/kit` 中的前端主题/布局/设置面板模块及窗口、生命周期、更新解析与平台辅助模块。两者均适用下方 MIT 条款（随附于 `apps/desk/src/kit/LICENSE` 与 `apps/desk/src-tauri/src/kit/LICENSE`）。
- 小米、Xiaomi、NFC 标识和输入法名称仅用于标明设备或兼容性。2 Pro 的交互示意图根据[小米官方产品页](https://www.mi.com/xiaomi-bluetooth-remote-2-pro)的外形和尺寸独立绘制，不分发官网照片。应声由社区独立维护。商标权由相应权利人保留。
- Rust 和前端依赖分别由根目录及设置端 Cargo.lock、pnpm-lock.yaml 固定。分发时须随附实际引入的第三方许可文本。

## 更新验签

[minisign-verify](https://crates.io/crates/minisign-verify)（MIT）和 [base64](https://crates.io/crates/base64)（MIT 或 Apache-2.0，此处选 MIT）适用下方 MIT 条款。

Copyright (c) 2019-2026 Frank Denis

Copyright (c) 2025 Alice Maz, Marshall Pierce

## Fesen

MIT License

Copyright (c) 2026 Fesen contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
