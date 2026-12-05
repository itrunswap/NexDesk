# 邻窗 Twinsill

<img src="apps/web/public/twinsill.svg" width="64" height="64" alt="邻窗 Twinsill 标志">

邻窗 Twinsill 是一款跨平台远程桌面。两台电脑可以通过局域网 IP 或九位设备 ID 连接。浏览器、手机、平板和独立 CLI 也可以通过同一目录服务控制电脑。

## 下载

当前版本为 **v0.1.14**。[发行页与 SHA-256 校验](https://github.com/itrunswap/Twinsill/releases/tag/v0.1.14)提供完整下载列表。

| 平台 | 发行资产 | 使用方式 |
| --- | --- | --- |
| Windows x64 | [桌面 ZIP](https://github.com/itrunswap/Twinsill/releases/download/v0.1.14/Twinsill-0.1.14-Desktop-Windows-x64.zip) | 完整解压后运行 `twinsill_desktop.exe` |
| macOS | [Apple Silicon](https://github.com/itrunswap/Twinsill/releases/download/v0.1.14/Twinsill-0.1.14-Desktop-macOS-arm64.zip) · [Intel](https://github.com/itrunswap/Twinsill/releases/download/v0.1.14/Twinsill-0.1.14-Desktop-macOS-x64.zip) | 解压后打开 `Twinsill.app`。[签名和系统权限](docs/build.md#macos) |
| Linux x64 | [桌面 tar.gz](https://github.com/itrunswap/Twinsill/releases/download/v0.1.14/Twinsill-0.1.14-Desktop-Linux-x64.tar.gz) | 完整解压后运行 `./twinsill_desktop` |
| Android ARM64 | [预览 APK](https://github.com/itrunswap/Twinsill/releases/download/v0.1.14/Twinsill-0.1.14-Android-ARM64-Preview.apk) | 使用预览签名，覆盖安装需要相同签名 |
| iOS / iPadOS | [未签名原生构建](https://github.com/itrunswap/Twinsill/releases/download/v0.1.14/Twinsill-0.1.14-iOS-Unsigned.zip) | 原生应用须使用 Apple 开发团队签名。可直接在 Safari 使用 HTTPS 服务 |
| Web | [静态包](https://github.com/itrunswap/Twinsill/releases/download/v0.1.14/Twinsill-0.1.14-Web.zip) | 与目录接口经同一个 HTTPS 来源提供 |
| 终端与 Pi | 桌面包自带 `twinsill-cli` · [Pi 扩展](https://github.com/itrunswap/Twinsill/releases/download/v0.1.14/Twinsill-0.1.14-Pi-Extension.tgz) | 用 `twinsill-cli view` 连接，或在 Pi 内运行 `/twinsill` |
| 自托管 | [Linux x64](https://github.com/itrunswap/Twinsill/releases/download/v0.1.14/Twinsill-0.1.14-SelfHost-Linux-x64.tar.gz) · [Windows x64](https://github.com/itrunswap/Twinsill/releases/download/v0.1.14/Twinsill-0.1.14-SelfHost-Windows-x64.zip) | 目录和 Web 界面随包附带 |

## 连接一台电脑

在被控电脑打开邻窗 Twinsill。默认服务地址是 [desk.zoukaixin.cn](https://desk.zoukaixin.cn)。也可以在「设置 → 网络与代理」更换自托管目录。

- **同一局域网**。在「远程协助」选择「局域网直连」。主控输入被控端显示的 IP、端口和对应密码，端口省略时使用 `53980`。这条路径独立于设备目录。
- **设备 ID**。两台电脑使用同一目录服务。主控输入被控端展示的九位 ID 和对应密码。浏览器或移动端打开同一个 HTTPS 服务，也可按 ID 连接。
- **桌面连接**。输入密码即可发起连接。应用会记录通过验证的设备身份，近期连接可直接使用已保存的密码。
- **被控授权**。在被控电脑的设置内选择接入方式，并为来访会话配置键鼠、剪贴板和文件等权限。
- **会话画质**。在「显示」菜单中调整画质、刷新率、屏幕分辨率和窗口适配。「连接与媒体统计」显示实际接收尺寸、帧率及连接路径。

阅读代码或表格时，可在「显示 → 画质调整」选择「原画」，再用「画面窗口适配 → 1:1 原始像素」检查解码画面的细节。实际画面仍取决于远端尺寸、网络带宽和双方协商的编解码能力。

桌面会话默认「适配窗口」。选择「原始像素（物理 1:1）」可以逐像素检查图像。在 2× Retina 屏上，1920 × 1080 的解码帧占 960 × 540 个逻辑点。Mac 适配窗口时对非整数倍放大使用高质量重采样。「提亮暗部」可在当前 Mac 会话中即时调整阴影可读性，默认关闭。

从 NexDesk 升级时使用[品牌升级说明](docs/build.md#从-nexdesk-升级)。设备身份、凭据和自托管配置继续使用原有兼容标识。

## 运行、构建与部署

| 指南 | 内容 |
| --- | --- |
| [各端运行与打包](docs/build.md) | Windows、macOS、Linux、Android、iOS、Web、CLI 和 Pi 的工具链与命令 |
| [自托管部署](docs/deployment.md) | 本机运行、Linux Docker Compose、Nginx 与 systemd、HTTPS、TURN、备份 |
| [技术架构](docs/architecture.md) | Rust 核心、Flutter 和 WebRTC、连接协议、权限及存储 |
| [功能清单](docs/features.md) · [桌面交互](docs/desktop-design.md) | 跨端能力、首页、会话操作及文件传输 |
| [工程规范](docs/engineering-standards.md) · [开发路线](docs/roadmap.md) | 代码规范、模块边界及里程碑 |
| [ID / 终端使用手册](docs/m4-m5.md) · [维护手册](docs/m6-m7.md) | 终端操作、移动端、设备授权和发布维护 |
