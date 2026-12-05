# Twinsill 桌面端 UI 全面重构与屏幕墙/设备管理/群控改造方案

> **配套高保真可交互原型**：[docs/ui-redesign-prototype.html](ui-redesign-prototype.html)（直接用浏览器打开即可点击体验全部页面、弹出层与交互状态）。
>
> 本文档面向 **Codex** 与工程团队，完整拆解 10 张参考图的每一项功能、按钮与交互，结合当前 Twinsill 源码（Rust + FFI + Flutter）做可行性与差距分析，并给出分阶段可执行的技术实现蓝图。

---

## 一、10 张参考图逐项功能、按钮与交互解析

整体采用 **左导航栏 + 右侧主内容区** 的单窗口工作台架构，视觉风格为 **暖白纸张底色 + 琥珀金强调色 + 柔和圆角卡片**。

### 1.1 左侧主导航栏（全局常驻，宽约 200px）
- **导航项（6 个）**：
  1. `屏幕墙`（含已开会话数量徽标）
  2. `设备`（含在线设备数量徽标）
  3. `远程协助`
  4. `传输`
  5. `问题反馈`
  6. `设置`
- **交互**：激活项使用暖米色圆角背景 + 左侧琥珀色竖条指示器；底部展示本机可被控状态（监听端口/目录在线状态）。

### 1.2 页面 1：屏幕墙（图 1 / 图 5 / 图 6 / 图 7）
- **顶部工具栏**：
  - 左侧：标题 `屏幕墙`、`已开 N` 徽标、每个已打开会话的快捷标签胶囊（含设备名、展开进单屏按钮 `⤢`、关闭按钮 `×`）。
  - 右侧：
    - `连接`：打开快速连接弹窗（支持选择设备或输入 IP/ID）；
    - `N 列 ⌄`（图 6）：弹出 2×4 网格选择器：`自动`、`2`、`3`、`4`、`5`、`6`、`7`、`8`；选择 `自动` 时单屏铺满画布（图 7）；
    - `同步 [开关] ⌄`：开启/关闭**多设备群控同步**（将键鼠输入同步广播给屏幕墙中勾选/全部活跃设备）；
    - `传文件`：跳转/触发向当前或全部活跃设备发文件；
    - `弹出独立窗口`：将当前选中屏幕拆分为独立 OS 窗口（无缝保留 Twinsill 现有多窗口能力）；
    - `全部断开`（电源图标）：一键断开屏幕墙内所有会话。
- **屏幕卡片（网格项）**：
  - 实时 WebRTC 原生纹理画面，选中态带琥珀金描边；
  - 右上角：静音/取消静音快捷按钮；
  - 左下角：设备名标签；
  - 右下角：`直连`/`中继` 路由标签、实时 `fps` 标签、`⚙` 设置快捷按钮；
  - 交互：单击选中并可直接轻控（或群控），双击卡片或点击标签 `⤢` 进入**单屏专注控制视图**。
- **配套移动端卡片（图 1 右侧）**：
  - 头部设备名 + `• 在线` 状态、缩略图 + `进入桌面 >` 主按钮、4 宫格快捷操作（`观看模式` / `文件传输` / `终端` / `更多`）、`快速启动`（常用远程程序快捷启动）、连接详情卡片（`线路` / `延迟` / `系统` / `版本`）。

### 1.3 单屏专注控制视图 + 两个核心弹出层（图 8 / 图 9）
- **顶部专注工具栏**：
  - 左侧：`← 返回`（回到屏幕墙）、设备名、`直连/中继` 徽标、**`187 fps | 1 ms ⌄`**（打开帧率与画质浮层）、**`⚙`**（打开分辨率与缩放/超级屏浮层）。
  - 右侧：切换显示器、打开远程终端、切换只读观看模式、`同步 [开关] ⌄`、`传文件`、断开。
- **帧率与画质浮层（图 9）**：
  - `帧率` 网格：`自动`、`30`、`60`、`90`、`120`、`144`、`240`、`360`、`500`；
  - `画质` 选项卡：`自动`、`省流量`、`自定义码率`（在 Twinsill 中建议保留 `文字清晰` 档位或作为画质选项之一）；
  - 底部提示：`分辨率和缩放在「超级屏」里设`。
- **分辨率与缩放 / 超级屏浮层（图 8）**：
  - 顶栏状态：`已退出超级屏 · 对方原来的显示器 3840×2160` + 开关；
  - `分辨率`：两个大按钮（`跟随本机屏幕`、`对方原来的`）+ 6 个预设（`1280×720`、`1600×900`、`1920×1080`、`2560×1440`、`3840×2160`、`适配窗口`）+ 自定义宽高输入框 `[宽] × [高] [应用]`；
  - `缩放`（开启超级屏后可调）：`100%` ～ `400%`（10 档）；
  - 底部主按钮：`开启超级屏` / `退出超级屏`。

### 1.4 页面 2：设备管理（图 2）
- 顶部：`设备` + `• 在线 M / N` 徽标、刷新按钮、添加/连接设备按钮。
- **设备列表卡片（表格）**：列为 `名称`（含 `本机` 蓝标、`手机` / `局域网` 灰标）、`状态`（`• 在线` / `离线`）、`系统`、`版本`、`最后在线`、`操作`（点击连接加入屏幕墙、删除移除设备）。
- **底部「正在看这台电脑」卡片**：展示当前连入本机的活跃主控端芯片（如 `👁 Xiaomi 2311DRK48C | 直连 | 断开`），点击 `断开` 立即踢出该会话。

### 1.5 页面 3：远程协助（设备 ID / 局域网直连双模式等大双卡）
- **顶部栏**：标题 `远程协助` + 副标题；右上角提供**模式切换分段胶囊**：`🔗 设备 ID` ｜ `🖧 局域网直连`。点击切换时，**整个页面保持相同的对称双卡结构**（不弹独立模态框），并沿用 Twinsill `CON-02` 规范：分别保留两种模式的远端地址草稿、切换时清空尚未提交的密码。
- **左右双卡严格等宽、等高**（`1fr : 1fr`，底部主 CTA 按钮底部对齐）：
  - **左卡（本机被控信息）**：
    - 顶栏：图标 + 标题（设备 ID 模式：`别人用识别码连我`；局域网模式：`别人用局域网 IP 连我`）+ 接收总开关；
    - **左子卡（本机地址/识别码）**：
      - 设备 ID 模式显示 9 位识别码，局域网模式显示当前监听 IP 与端口（默认 `53980`，与 Twinsill 现有本机网卡监听逻辑对接）；
      - 内置 **复制按钮（📋）** 与 **眼睛按钮（👁）**；隐藏状态下仅对中间部分用 `***` 脱敏（如 `482 *** 357`、`192.***.***.105`），点击眼睛可在脱敏与完整显示间切换。
    - **右子卡（连接模式与密码）**：
      - 顶部为可点击下拉触发器：`连接模式-临时密码 ⌄` / `连接模式-安全密码 ⌄` / `连接模式-双密码 ⌄`，点击弹出 3 项菜单：
        1. `仅使用临时密码`
        2. `仅使用安全密码` + `🔑 修改`（打开设置安全密码弹窗）
        3. `使用临时密码和安全密码` + `🔑 修改`
      - 当选择「仅使用安全密码」时，内容区显示 `仅支持安全密码连接`；其余两种模式显示临时密码，并在右侧提供 **复制（📋）、换一个（↻）、眼睛（👁）** 三个操作图标；
      - 底部主 CTA 按钮：`📋 复制识别码和密码`（局域网模式下为 `📋 复制局域网地址和密码`；仅安全密码模式下只复制识别码/地址）；**不展示底部的「密码有效期」区块**。
  - **右卡（控制别人的电脑）**：
    - 设备 ID 模式：输入 `对方的识别码`（9 位数字）+ `连接密码`；
    - 局域网直连模式：输入 `对方局域网 IP`（支持 IPv4 与 `[IPv6]`）+ 独立 `端口`（默认 `53980`）+ `连接密码`；
    - 底部主 CTA 按钮：`🔗 连接`（校验通过后点亮，连接成功直接加入屏幕墙）。

### 1.6 页面 4：传输（图 4）
- 顶部：标题 `传输` + 副标题 `把文件拖进来，发给全部在线设备`；右侧 `打开接收文件夹`、`清空已完成`。
- 主区：大号虚线拖拽区 `拖文件到这里`，下方展示按目标设备分组/平铺的传输进度、SHA-256 校验状态与取消/重试操作（并保留入口可展开原有双栏文件浏览面板）。

### 1.7 页面 5：设置中心（左锚点 + 右侧单列分组卡片）
采用「左侧分类子导航（`显示与连接` / `键盘与鼠标` / `快捷键` / `安全设置` / `网络设置`）+ 右侧单列分组卡片」布局，每个分组包含**分组主标题 + 副标题 + 白色圆角设置卡片**，卡片内每行左文右控（下拉框 / 开关 / 滑块 / 快捷键胶囊 / 输入框）：

| 分组 | 设置项 | 选项 / 控件 | Twinsill 现有支持与落地方式 |
| --- | --- | --- | --- |
| **全局连接设置** | 默认远控界面展示 | `窗口模式` / `全屏模式` | **直接实现**（Flutter `FocusSessionView`/`SessionWindow` 启动态 + `nexdesk-store` 持久化） |
| | 记住上次连接预设 + `还原配置` | 开关 + 还原按钮 | **直接实现**（`nexdesk-store` 新增 `device_session_presets(mode, identity, json)` 表） |
| **常规设置** | 画质模式 | `自动` / `流畅` / `高清` / `超清` / `原画` | **直接实现**（映射到 `nexdesk-media/src/quality.rs` 预设 + 分辨率/码率梯队） |
| | 画面窗口适配 | `自动缩放` / `原始比例` | **直接实现**（复用现有「适配窗口」与「原始像素 1:1」） |
| | 画面刷新率 | `30Hz` / `60Hz` / `144Hz` / `160Hz` / `240Hz` | **直接实现**（传入 `max_fps`，`CapturePacer` 放宽上限；实际受显示器与硬件编码约束） |
| | 屏幕分辨率 | `跟随被控分辨率` / `自适应本机分辨率` | **直接实现**（复用现有 15s 可回滚物理分辨率事务，连接后自动匹配最接近本机的模式） |
| | 极速刷新模式 | 开 / 关 | **直接实现**（关闭静态帧降频与采集排队平滑，优先最低端到端延迟） |
| | 被控静音运行 | 开 / 关 | **阶段 2**（需 Windows WASAPI 静音本机输出但保留抓取 / macOS 虚拟音频路由） |
| | 本机播放被控声音 | 开 / 关 | **直接实现**（控制 `AudioOutput` 初始静音状态） |
| | 真彩模式（YUV 4:4:4） | 开 / 关 | **阶段 2**（解码端已支持 I444；发送端需新增 4:4:4 采集编码管线与 SDP 协商） |
| | 虚拟屏幕 | 开 / 关 | **阶段 2**（同「超级屏」，需 Windows IDD / macOS `CGVirtualDisplay` / Linux 虚拟输出） |
| **安全与交互** | 隐私屏 | 开 / 关 | **阶段 2**（需平台级屏幕遮蔽/虚拟显示切换，且必须保证断连/崩溃时自动恢复防黑屏锁死） |
| | 同步剪贴板 | 开 / 关 | **直接实现**（控制默认 `Capabilities::CLIPBOARD` 与剪贴板同步开关） |
| | 缩放鼠标 | 开 / 关 | **直接实现**（控制端指针绘制随画面缩放比例调整） |
| **高级设置** | 固定帧率 | 开 / 关 | **直接实现**（`CapturePacer` 禁用静止画面降频，恒定按目标帧率推送） |
| | 渲染加速 | 开 / 关 | **直接实现**（控制端 GPU 原生纹理 vs 软件帧绘制开关） |
| | 硬编优先 / 硬解优先 | 开 / 关（两项独立） | **直接实现**（传入 `nexdesk-media/src/peer.rs` 控制编解码器优先级与软件回退） |
| | 带宽限制 | `无限制` / `1,3,5,10,20,30,40,50 Mbps` | **直接实现**（直接映射到现有 `max_bitrate_kbps`） |
| | 智能无损 | 开 / 关 | **阶段 2**（静止画面检测后触发高保真/近无损关键帧补帧） |
| | 锐化调整 | `0%–300%` 滑块 | **直接实现**（将现有 `crates/nexdesk-media/src/text_detail.rs` 的亮度笔画增强改为可调强度 `sharpen_percent: u16`） |
| **键盘 / 鼠标 / 快捷键** | 键盘设置 | 转发系统组合键、跨平台 Command↔Ctrl 映射、Unicode 输入法直传 | **直接实现**（`RemoteSurface` 输入管线 + `nexdesk-store` 配置） |
| | 鼠标设置 | 滚轮速度（`50%–200%`）、反转滚轮、交换左右键 | **直接实现**（`RemoteSurface` 指针事件映射） |
| | 快捷键设置 | 全屏切换、返回屏幕墙、发送 `Ctrl+Alt+Del`、切换群控同步、切换显示器 | **直接实现**（Flutter `Shortcuts` / 焦点按键捕获 + 可持久化热键配置） |
| **安全设置** | 控制本设备时的验证方式 | `仅使用临时密码` / `仅使用安全密码` / `使用临时密码和安全密码` | **直接实现**（与「远程协助」页联动，共用 `PasswordMode` 与系统凭据库） |
| | 保存历史连接密码 | 开 / 关 | **直接实现**（控制 `ConnectDialog` / `AssistPage` 是否允许并默认保存连接密码至 OS Keyring） |
| **网络设置** | 网络代理 | 开关 + 代理 IP、端口、用户名、密码 | **直接实现（信令层）**：接入 `reqwest` + `tokio-tungstenite` 的 HTTP/SOCKS5 代理；**安全红线**：代理密码必须存 OS Keyring（禁止明文落 SQLite）。注意 WebRTC UDP 媒体流不走普通 HTTP 代理，需配合 `turns://` TCP/TLS 中继穿透。 |

---

## 二、可行性与现有 Twinsill 架构差距深度分析

**结论：完全可以按图改造，约 90% 的视觉与核心交互可在现有 Rust + Flutter 架构上高质量落地；剩余约 10%（主要是“超级屏”虚拟显示器驱动与 500fps 硬件极限）受操作系统底层机制约束，建议分阶段优雅实现。**

| 目标能力 | 现有 Twinsill 支持度 | 差距与改造方式 |
| --- | --- | --- |
| 暖色极简主题 + 6 项左侧导航工作台 | **完全可行（纯 Flutter）** | 重写 `apps/desktop/lib/ui/nexdesk_theme.dart` 并拆分 998 行的 `home_screen.dart` 为模块化工作台壳。 |
| 屏幕墙多路同屏 + 列数切换 + 单屏专注切换 | **高可行（需轻改 FFI）** | 当前 `crates/nexdesk-ffi/src/preview.rs:25` 硬编码 `MAX_VIEWERS = 4`，且 `ConnectDialog` 强制开独立窗口。改为将 `MAX_VIEWERS` 提升至 `16`，主窗口内直接渲染多个 `Texture(textureId)`，同时保留“弹出独立窗口”按钮复用 `SessionWindow`。 |
| 群控同步（`同步` 开关） | **高可行（新增广播层）** | 在 Flutter 侧维护 `WallController` 的活跃 `viewer` 集合与同步开关；开启同步时，将 `RemoteSurface` 的归一化鼠标坐标与 HID 键码同时调用 `native.sendAction(viewerId, ...)` 广播至所有开启同步且拥有 `Grant::Control` 的会话。 |
| 帧率与画质弹出层 | **已具备 85%** | `nexdesk-media/src/quality.rs` 与 `collaboration.rs` 已支持预设、帧率上限与自定义码率上限。需扩展帧率预设列表（支持 `自动/30/60/90/120/144/240`，`CapturePacer` 放宽最小帧间隔），并将弹窗改为图 9 的轻量化 Popover。 |
| 设备管理表 + 「正在看这台电脑」 | **已具备 80%** | `nexdesk-store` 已有近期连接与在线探测，`HostController` 已有 `activeViewers` 与 `kick`。**缺失**：局域网自动发现（mDNS / UDP 广播）与设备 OS/版本号元数据上报（可在 `DevicePresence` 或 LAN 发现包中补充 `os`、`version` 字段）。 |
| 远程协助（双模式等大双卡 + 临时/安全密码模式） | **已具备 80%** | 9 位 ID、LAN IP/端口、6 位临时访问码、轮换与复制均已存在。**需扩展**：在 `nexdesk-store` 与 `apps/agent` 中增加 `PasswordMode`（`TempOnly` / `SecurityOnly` / `TempAndSecurity`）与独立存于系统凭据库的安全密码 OPAQUE 记录（LAN 与 ID 模式各自独立，匹配 `CON-05`）。 |
| 拖拽文件发给全部在线设备 | **已具备 75%** | `crates/nexdesk-ffi/src/file_transfer.rs` 与 `apps/agent/src/file_service.rs` 已实现完整的安全文件传输。需在 Flutter 端引入拖拽接收（如桌面原生拖放频道或 `desktop_drop`）并封装并发派发器，将拖入文件推送到所有活跃 `viewer` 的默认接收目录。 |
| **「超级屏」（虚拟显示器 + 100%–400% 缩放）** | **⚠️ 平台受限（分期）** | 当前 `Resolution` 仅支持修改**已有物理显示器**支持的分辨率，无法无中生有创建虚拟显示器或独立改 DPI 缩放。<br>**阶段 1**：先用现有物理分辨率切换（15s 回滚事务）+ 本地窗口适配/缩放实现图 8 完整交互，「开启超级屏」先作为“独占适配分辨率模式”或灰度能力；<br>**阶段 2**：Windows 接入 Indirect Display Driver（IDD）、macOS 接入 `CGVirtualDisplay`、Linux 接入 XRandR/Wayland 虚拟输出。 |
| **500 fps** | **⚠️ 硬件/编码受限** | 受限于显示器刷新率、DXGI/SCKit 采集回调与 WebRTC 编码器吞吐，常规局域网可达 60–144/240 fps。UI 可提供档位，但实际帧率受硬件上限约束（统计胶囊如实显示实际解码 FPS）。 |

---

## 三、Design Tokens 视觉规范（对应 `nexdesk_theme.dart`）

```dart
// apps/desktop/lib/ui/nexdesk_theme.dart 目标色板（亮色模式）
class NexDeskTokens {
  static const bgApp        = Color(0xFFF7F4EE); // 暖纸主背景
  static const bgSidebar    = Color(0xFFFDFBF7); // 左侧导航底色
  static const bgCard       = Color(0xFFFFFFFF); // 卡片纯白
  static const bgSubtle     = Color(0xFFF4EFE6); // 输入框/次级底色
  static const bgPillActive = Color(0xFFF5EBD8); // 导航/选项选中底色
  static const border       = Color(0xFFEAE3D7); // 卡片细边框
  static const borderStrong = Color(0xFFDFD5C5); // 浮层/按钮边框
  static const accent       = Color(0xFF9A6314); // 琥珀主色（CTA/选中文字）
  static const accentHover  = Color(0xFF83520E); // 主按钮悬停
  static const accentBorder = Color(0xFFD9A754); // 活跃屏幕金边/浮层选中边
  static const textPrimary  = Color(0xFF221D16); // 主文字（暖深棕黑）
  static const textMuted    = Color(0xFF6E655A); // 副标题/说明文字
  static const textFaint    = Color(0xFF9C9286); // 占位符/弱提示
  static const onlineGreen  = Color(0xFF2F9E5B); // 在线绿点
  static const selfBlue     = Color(0xFF2F6FE4); // 本机标签蓝
  static const danger       = Color(0xFFD64545); // 断开/删除红

  static const radiusSm = 8.0;
  static const radiusMd = 12.0;
  static const radiusLg = 16.0;
}
```
> 暗色模式同步按暖炭灰系（`#171410` 底、`#211D17` 卡片、`#D9A754` 琥珀强调）提供对应 Token，保证现有明暗主题切换不退化。

---

## 四、Flutter 桌面端重构目录与组件树

将原 `apps/desktop/lib/home/home_screen.dart`（998 行）彻底拆解为清晰的壳层 + 6 大页面模块：

```text
apps/desktop/lib/
├── ui/
│   ├── nexdesk_theme.dart          # 暖纸琥珀色系 ThemeData & NexDeskTokens
│   ├── app_shell.dart              # 左导航栏(204px) + 右主区工作台壳 + 来访审批弹窗路由
│   └── widgets/
│       ├── warm_switch.dart        # 统一琥珀拨动开关
│       ├── pill_badge.dart         # 统一胶囊徽标（在线/本机/直连/FPS）
│       └── anchored_popover.dart   # 轻量锚定浮层（列数/帧率画质/超级屏复用）
├── wall/                           # 【新增】屏幕墙与单屏专注模块
│   ├── wall_controller.dart        # ChangeNotifier：多路 Viewer 生命周期、列数、焦点、群控同步
│   ├── wall_page.dart              # 屏幕墙顶部栏 + 多列网格 + 空白引导态
│   ├── screen_tile.dart            # 单个实时 Texture 卡片（静音/名称/直连/FPS/齿轮）
│   ├── focus_session_view.dart     # 单屏专注控制视图（复用 RemoteSurface + 顶部专注栏）
│   ├── column_picker_popover.dart  # 图6：自动/2..8 列选择器
│   ├── fps_quality_popover.dart    # 图9：帧率 + 画质 + 自定义码率浮层
│   └── display_scale_popover.dart  # 图8：分辨率 + 缩放 + 超级屏浮层
├── devices/                        # 【新增】设备管理模块
│   ├── devices_page.dart           # 图2：设备列表表格 + 「正在看这台电脑」卡片
│   └── lan_discovery.dart          # 局域网自动发现设备数据对接
├── assist/                         # 【新增】远程协助模块
│   ├── assist_page.dart            # 设备ID / 局域网直连双模式等大双卡（内置 *** 脱敏与复制）
│   └── connection_mode_menu.dart   # 连接模式下拉（仅临时密码 / 仅安全密码 / 双密码 + 修改安全密码弹窗）
├── transfer/                       # 【新增】全局文件传输模块
│   └── transfer_page.dart          # 图4：全局拖放群发区 + 传输队列 + 打开双栏文件面板入口
├── settings/
│   ├── settings_page.dart          # 内嵌式设置页（替代原纯弹窗 SettingsDialog）
│   └── feedback_page.dart          # 问题反馈与脱敏诊断导出页
└── lan/                            # 保留底层 FFI/HostController/RemoteSurface/SessionWindow
```

---

## 五、Rust / FFI / Agent / Store 配套后端改造清单

1. **多路并发会话上限扩展（`crates/nexdesk-ffi`）**：
   - `crates/nexdesk-ffi/src/preview.rs:25`：将 `MAX_VIEWERS` 从 `4` 提升至 `16`（同时按实际屏幕墙渲染需要优化非焦点小卡片的纹理采样/帧率节流，避免 8 路 4K 同时解码打满 CPU/GPU）。
   - `crates/nexdesk-ffi/src/desktop.rs`：在 `nexdesk_m2_info` 返回的 JSON 中确保包含 `rtt_ms`、`route`（`"direct"`/`"relay"`）、`decode_fps`、`os`、`app_version`，供屏幕墙卡片与专注栏直接展示。
2. **连接密码模式与安全密码（`crates/nexdesk-store` + `apps/agent`）**：
   - 新增枚举 `PasswordMode { TempOnly, SecurityOnly, TempAndSecurity }`（LAN 与 ID 模式各自独立保存），安全密码对应的 OPAQUE `ServerSetup` 独立存入 OS Keyring；
   - `apps/agent/src/desktop_host.rs`：按当前 `PasswordMode` 路由 OPAQUE 认证（`TempOnly` 仅校验临时密码，`SecurityOnly` 仅校验安全密码，`TempAndSecurity` 允许任一密码通过）。
3. **局域网设备自动发现（`apps/agent` + `crates/nexdesk-ffi`）**：
   - 新增轻量局域网发现服务（UDP 多播/广播或 mDNS `_nexdesk._tcp.local.`），仅广播脱敏元数据：`device_name`、`lan_port`、`os`、`version`、`identity_prefix`（绝不广播密码或私钥）；
   - 通过 `nexdesk_m2_local` 新增 `discover_lan` 操作，供 Flutter `devices_page.dart` 合并展示“同一网络下的在线设备”。
4. **群控同步输入广播（Flutter `WallController`）**：
   - 无需改动底层协议：当 `WallController.syncEnabled == true` 时，`RemoteSurface` 产生的归一化指针/键盘事件遍历 `wallController.syncTargets`（仅限已获 `Grant::Control` 的会话）批量调用 FFI 发送；失焦/关闭同步时向所有目标发送 `ActionKind::Release` 防止粘键。
5. **高帧率预设支持（`crates/nexdesk-media`）**：
   - `crates/nexdesk-media/src/quality.rs` 与 `capture.rs`：允许 `max_fps` 覆盖 `30 / 60 / 90 / 120 / 144 / 240`（`0` 表示自动跟随采集源），保持编码码率上限按帧率与分辨率合理缩放。
6. **多设备文件群发（Flutter `TransferPage` + `NativeCollaboration`）**：
   - 复用现有 `nexdesk_m3_request` 的 `file_upload` 命令，在 `TransferPage` 中对选中的在线会话并行或限流队列派发上传任务，并聚合展示各设备的实时进度与 SHA-256 校验结果。
7. **完整设置持久化与媒体/网络参数贯通（`crates/nexdesk-store` + `crates/nexdesk-media` + `crates/nexdesk-directory`）**：
   - `crates/nexdesk-store`：通过带 `user_version` 的迁移扩展 `DesktopPreferences`（覆盖默认展示模式、记住单设备预设表 `device_session_presets`、画质/缩放/刷新率/分辨率策略/极速刷新/播放声音/剪贴板/缩放鼠标/固定帧率/渲染加速/硬编硬解优先/带宽限制/锐化 `0..=300`/键鼠快捷键/保存历史密码/代理主机与端口）；**代理认证密码**与**安全密码**均存入 OS Keyring，禁止明文写入 SQLite。
   - `crates/nexdesk-media`：将 `text_detail.rs` 现有笔画增强升级为支持 `sharpen_percent: u16`（`0..=300`）；`CapturePacer` 支持 `fixed_fps` 与 `ultra_low_latency`（极速刷新）标志；`peer.rs` 接收 `prefer_hw_encode` / `prefer_hw_decode`。
   - `crates/nexdesk-directory` & `apps/agent/src/directory_host.rs`：启用代理时为 `reqwest::Client` 与 `tokio-tungstenite` 配置 HTTP/SOCKS5 代理。

---

## 六、给 Codex 的分阶段执行路线与验收标准

建议让 Codex 按以下 **4 个独立里程碑** 顺序提交，每阶段完成后运行全套质量检查：

| 阶段 | 任务范围 | 验收标准 |
| --- | --- | --- |
| **M-UI1：视觉体系与主工作台壳** | 重写 `nexdesk_theme.dart`（暖纸琥珀色系）；创建 `app_shell.dart`（6 项左侧导航）；拆分并实现 `assist_page.dart`（图 3/10）、`devices_page.dart`（图 2）、`settings_page.dart`、`feedback_page.dart`；保留现有 `HostController` 与 `SessionWindow` 完整可用。 | `flutter analyze` 与 `flutter test` 全绿；桌面端可完成 ID/LAN 连接、审批、踢出、密码显隐/复制/轮换。 |
| **M-UI2：内嵌屏幕墙 + 单屏专注 + 两大浮层** | `MAX_VIEWERS` 提至 `16`；实现 `wall_controller.dart`、`wall_page.dart`、`screen_tile.dart`、`focus_session_view.dart`、`column_picker_popover.dart`（图 6/7）、`fps_quality_popover.dart`（图 9）、`display_scale_popover.dart`（图 8，先对接物理分辨率+本地缩放）；保留“弹出独立窗口”按钮。 | 可在主窗口同时打开 ≥2 台远端画面并切换 `自动/2/3/4` 列，双击进单屏专注态并实时调帧率/画质/分辨率，返回屏幕墙不断连。 |
| **M-UI3：群控同步 + 传输页 + 临时/安全密码模式** | 实现屏幕墙 `同步` 群控广播与失焦全量 `Release`；实现 `transfer_page.dart` 拖拽群发与进度列表（图 4）；后端落地 `PasswordMode`（`仅临时密码 / 仅安全密码 / 双密码`）与安全密码修改。 | 开启同步后键鼠可同时控制 2 台远端设备且失焦无粘键；拖入文件可分发给在线设备；三种密码模式切换与安全密码认证均验证通过。 |
| **M-UI4：局域网自动发现 + 超级屏虚拟显示（进阶）** | 实现局域网设备自动发现并合入 `devices_page.dart`；分平台评估并接入虚拟显示器驱动（Windows IDD / macOS `CGVirtualDisplay`）以解锁真实「超级屏」与独立 DPI 缩放。 | 同局域网两台 Twinsill 无需手动输 IP 即可在「设备」页自动出现并一键连接。 |

### M-UI3 实现约定

- **群控同步** 从已选中的屏幕卡片或单屏专注视图发出。每个目标使用自己已授权的显示器和输入代次。失焦、切换目标、停止同步或权限变化时释放键鼠。独立窗口接管的会话退出墙内同步。
- **文件群发** 拖入或选取本机文件后确认接收设备。队列最多同时向三台设备发送，每台设备一次处理一项。文件进入对方授权的共享根目录，重名保留两份。完成状态沿用原有 SHA-256 校验，双栏文件浏览继续使用它自己的本机目录。
- **密码模式** ID 和局域网各自保存模式。SQLite 的新增表只保存模式和凭据索引。主机的安全密码以独立的 OPAQUE 注册记录存入系统凭据库，设备指纹沿用既有身份。旧记录默认为仅临时密码。安全密码需要支持新版凭据选择的桌面主控端，旧版主控端可以在仅临时密码或双密码模式下继续使用临时密码。
- **网络代理** 工作台保存协议、地址、端口和账号，认证密码单独写入系统凭据库。代理作用于 ID 目录请求和主机信令 WebSocket。保存后重新注册信令，现有媒体会话继续运行。局域网直连与 WebRTC 媒体按原路由工作。

### M-UI4 局域网自动发现

- 设备页打开时立即查询，随后每 6 秒刷新。当前探测结果按 IP 和端口并入列表，保留已有别名、分组和凭据。未再次应答的发现项在下一次刷新后消失，近期记录仍可用于手动连接。
- 查询发往本机私有 IPv4 接口的实际子网广播地址，使用 UDP 53981 和一次性查询随机数。被控端只在对应 LAN 接收已启用且 TCP 监听生效时应答。通过应答的源 IP 与上报的 TCP 端口组成连接地址。
- 查询不携带设备信息。应答只携带本次运行的匿名名称、系统类型、版本和监听端口。报文采用固定长度，应答与查询等长。密码、私钥、完整设备指纹、设备 ID 和系统主机名均不进入报文。发现结果只用于列出连接入口，身份与密码在原有配对流程中验证。
- 可以在「设置 → 网络设置」关闭自动发现，局域网直连仍可使用。发现需要同一可广播的私有 IPv4 子网以及 UDP 53981 能够通行。macOS 本地网络权限可在系统隐私设置中管理。[Apple 本地网络隐私说明](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)

### 每阶段统一验证命令
```bash
cargo fmt --all -- --check
cargo clippy --release --workspace --exclude nexdesk-browser-core --all-targets --locked -- -D warnings
cargo test --release --workspace --exclude nexdesk-browser-core --locked
cd apps/desktop && dart format --output=none --set-exit-if-changed lib test test_support && flutter analyze --no-pub && flutter test --no-pub
```
