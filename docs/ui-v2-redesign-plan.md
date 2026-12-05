# Twinsill Desktop UI v2 重构设计方案与工程规范

> **适用范围**：`apps/desktop`（Flutter Windows / macOS / Linux 桌面端；移动端 `lib/mobile/` 保持独立不受影响）
> **设计基调**：参考 shadcn/ui、Linear、Raycast 的现代专业桌面设计系统，**零第三方 UI 库依赖**，完全基于 Flutter 原生 Material 3 + `ThemeExtension` + 统一自研基础组件库实现。
> **核心目标**：在不破坏任何既有 Rust FFI 能力与业务流程的前提下，分两步完成视觉体系升级、多主题支持、基础组件封装、交互效率跃迁（`Ctrl+K / ⌘K`、磨砂 HUD）与旧 UI 债务清零。

---

## 一、现状盘点与重构原则

### 1.1 当前代码现状（`apps/desktop/lib/`）
- **依赖极其干净**：[pubspec.yaml](../apps/desktop/pubspec.yaml) 仅依赖 `flutter` SDK 与 `ffi`，无任何第三方 UI 框架包。**重构必须继续坚持零第三方 UI 依赖**。
- **当前主要问题**：
  1. **视觉气质与远控场景错位**：当前 [nexdesk_theme.dart](../apps/desktop/lib/ui/nexdesk_theme.dart) 为暖米纸色 + 琥珀棕（`#F7F4EE` / `#9A6314`），大圆角（`12/16px`），衬托多路深色远程画面与 4:4:4/FPS/RTT 诊断数据时层次偏软。
  2. **缺少统一的基础组件层**：按钮、徽章、卡片、输入框、表格行、开关、分段器散落在各页面里手写 `Container` / `FilledButton` / `OutlinedButton`，导致高度、圆角、边框、Hover 态、字号在各页面不一致。
  3. **多主题缺失**：仅依赖系统明暗切换，无内置主题切换器，也不持久化用户偏好的主题模式与色板，且独立会话窗口（`SessionWindowLaunch`）与主窗口外观缺乏统一传递。
  4. **旧设置弹窗曾与设置页并存**：此项已收口至 [SettingsPage](../apps/desktop/lib/settings/settings_page.dart)，由 [AppShell](../apps/desktop/lib/ui/app_shell.dart) 统一导航。
  5. **缺少高频快捷入口**：多机远控缺少 `Ctrl+K / ⌘K` 全局命令面板，屏幕墙卡片 HUD 视觉层次有待统一。

### 1.2 硬性工程规范（Codex 必须严格遵守）
1. **零第三方 UI 依赖**：严禁在 `pubspec.yaml` 中引入 `shadcn_ui`、`forui`、`fluent_ui`、`macos_ui` 等外部 UI 包。
2. **禁止页面硬编码视觉常量**：
   - 页面文件中**禁止直接写 `Color(0x...)`**（仅允许在 `ui/theme/` 与极端视频画布黑底 `Colors.black` 例外）；
   - 所有颜色、圆角、间距、阴影必须通过 `context.nd`（`ThemeExtension<NexDeskPalette>`）和 `NdRadius` / `NdSpace` 获取。
3. **严格 4px 栅格与紧凑桌面密度**：
   - 间距阶梯：`4 / 8 / 12 / 16 / 20 / 24`；
   - 圆角阶梯：`NdRadius.sm = 6`（按钮/输入框/导航项/徽章）、`NdRadius.md = 8`（浮层/凭据块/分段器）、`NdRadius.lg = 12`（卡片/屏幕墙卡片/弹窗）；
   - 边框统一 `1.0px` Hairline，禁止粗重阴影堆砌。
4. **等宽与表格数字规范**：
   - 设备 ID、IP:端口、密码、FPS、RTT、码率、进度百分比、文件大小必须启用 `fontFeatures: [FontFeature.tabularFigures()]`（封装为 `NdTextStyle.mono` / `NdTextStyle.tnum`），杜绝数字实时跳动引起布局抖动。
5. **原生窗口栏原则**：
   - Windows 主窗口使用 `36px` 融合标题栏。拖拽、缩放与贴靠仍由 Win32 处理。Windows 独立会话窗、macOS 和 Linux 使用系统原生标题栏。主窗口默认尺寸为 `1060 × 680`。
6. **业务零回退 & 测试契约保护**：
   - 不得删减既有真实业务能力（如双栏远程文件浏览、断点续传、15 秒物理分辨率确认/回滚、权限仲裁、静帧无损、代理凭据保存、脱敏导出等）；
   - 尽量保留现有测试使用的 `ValueKey`（如 `assist-password`、`assist-connect` 等）和可交互语义；若因 UI 收口（如移除 `settings_dialog.dart`）需同步调整对应测试，必须确保所有业务断言等价保留且 `flutter test` 全绿。
7. **局部刷新原则**：
   - 保持 `AppShell` 细粒度 `ListenableBuilder`（`_sidebarUpdates` / `_assistUpdates` / `_settingsUpdates` 等），新增主题切换使用独立 `ValueNotifier` / `ChangeNotifier`，避免无关子树重建。

---

## 二、目录结构规划

```text
apps/desktop/lib/ui/
├── theme/
│   ├── nd_tokens.dart          # 间距、圆角、字号、动效时长、等宽数字 TextStyle
│   ├── nd_palette.dart         # ThemeExtension<NexDeskPalette> + 3 套主题精确色板
│   ├── nd_theme.dart           # buildNexDeskTheme(NexDeskThemePreset, Brightness)
│   └── nd_theme_controller.dart# 主题状态管理 + WorkspacePreferences 持久化同步
├── components/
│   ├── nd_button.dart          # NdButton / NdIconButton（5 变体 × 3 尺寸）
│   ├── nd_badge.dart           # NdBadge（6 语义色 + 脉冲点）
│   ├── nd_card.dart            # NdCard / NdSectionCard（1px 边框 + 暗色顶部微高光）
│   ├── nd_input.dart           # NdInput / NdSearchInput / NdSelect
│   ├── nd_switch.dart          # NdSwitch（32×18 平滑开关）
│   ├── nd_segmented.dart       # NdSegmented<T>（分段选择器）
│   ├── nd_table.dart           # NdDataTable / NdTableRow（紧凑表格 + Hover 高亮）
│   ├── nd_glass_chip.dart      # NdGlassChip（屏幕墙与专注视图磨砂 HUD 标签/按钮）
│   ├── nd_modal.dart           # NdModal（统一弹窗头部/正文/底部操作栏）
│   ├── nd_toast.dart           # NdToastOverlay（右下角非阻塞轻提示栈）
│   ├── nd_command_palette.dart # Ctrl+K / ⌘K 全局命令面板
│   └── nd_components.dart      # 统一 barrel export
├── anchored_popover.dart       # 既有锚点浮层升级适配 NdPalette
├── app_shell.dart              # 主工作台壳（侧边栏 + 40px 顶栏 + 页面区 + 快捷键）
├── workspace_sidebar.dart      # 224px 侧边栏（品牌 + ⌘K 入口 + 分组导航 + 本机状态卡）
├── workspace_widgets.dart      # 兼容薄封装（逐步收敛至 components/）
└── nexdesk_theme.dart          # 兼容入口，转发至 theme/nd_theme.dart
```

---

## 三、多主题设计系统（`NexDeskPalette`）

### 3.1 支持的主题预设与外观模式
持久化到 `WorkspacePreferences`（复用既有 JSON Map，无需修改 Rust Schema）：
- `theme_preset`: `'obsidian'`（默认） | `'porcelain'` | `'warm_paper'`
- `theme_mode`: `'dark'`（默认） | `'light'` | `'system'`
- 说明：
  - 选择 **`obsidian` / `porcelain`** 时：暗色自动采用 **Obsidian Dark**，浅色自动采用 **Porcelain Light**（两套为互补姐妹主题）；
  - 选择 **`warm_paper`** 时：保留经典的暖纸/琥珀棕主题（含其暗色与浅色两套），兼顾习惯旧版视觉的用户；
  - 独立会话窗口（`SessionWindowLaunch`）在启动参数中附带当前 `theme_preset` 与 `theme_mode`，保证弹出的独立窗口与主窗口视觉完全一致。

### 3.2 `NexDeskPalette` 精确 Token 色表

| Token | Obsidian Dark（默认暗色） | Porcelain Light（清爽浅色） | Warm Paper（经典暖纸浅 / 暗） |
| :--- | :--- | :--- | :--- |
| `bgShell` | `#09090B` | `#FAFAFA` | `#F7F4EE` / `#171410` |
| `bgSidebar` | `#0C0C0F` | `#F4F4F5` | `#FDFBF7` / `#1C1813` |
| `bgSurface` | `#111114` | `#FAFAFA` | `#F4EFE6` / `#211D17` |
| `bgCard` | `#141418` | `#FFFFFF` | `#FFFFFF` / `#252019` |
| `bgElevated` | `#1A1A20` | `#FFFFFF` | `#FFFFFF` / `#2D261E` |
| `bgSubtle` | `#18181D` | `#F4F4F5` | `#F4EFE6` / `#2A241C` |
| `bgHover` | `rgba(255,255,255,0.055)` | `rgba(9,9,11,0.045)` | `rgba(34,29,22,0.045)` / `rgba(255,255,255,0.06)` |
| `bgActive` | `rgba(255,255,255,0.09)` | `rgba(9,9,11,0.08)` | `#F5EBD8` / `#3B2E1B` |
| `border` | `rgba(255,255,255,0.08)` | `#E4E4E7` | `#EAE3D7` / `#42372B` |
| `borderStrong` | `rgba(255,255,255,0.14)` | `#D4D4D8` | `#DFD5C5` / `#594B3D` |
| `text` | `#FAFAFA` | `#09090B` | `#221D16` / `#F5EEE4` |
| `textSecondary` | `#A1A1AA` | `#52525B` | `#6E655A` / `#C2B5A5` |
| `textMuted` | `#71717A` | `#71717A` | `#9C9286` / `#AFA294` |
| `primary` / `primaryFg` | `#FAFAFA` / `#09090B` | `#18181B` / `#FAFAFA` | `#9A6314` / `#FFFFFF` |
| `accent` / `accentHover` | `#3B82F6` / `#2563EB` | `#2563EB` / `#1D4ED8` | `#9A6314` / `#83520E` |
| `accentSoft` / `accentText` | `rgba(59,130,246,0.14)` / `#60A5FA` | `rgba(37,99,235,0.09)` / `#1D4ED8` | `#FBF4E6` / `#9A6314` |
| `green` / `greenText` | `#10B981` / `#34D399` | `#059669` / `#047857` | `#2F9E5B` / `#2F9E5B` |
| `amber` / `amberText` | `#F59E0B` / `#FBBF24` | `#D97706` / `#B45309` | `#D97706` / `#B45309` |
| `purple` / `purpleText` | `#8B5CF6` / `#A78BFA` | `#7C3AED` / `#6D28D9` | `#7C3AED` / `#6D28D9` |
| `danger` / `dangerText` | `#F43F5E` / `#FB7185` | `#E11D48` / `#BE123C` | `#D64545` / `#D64545` |

### 3.3 动效与排版规范
- **动效时长**：Hover / Press `120ms`（`Curves.easeOut`）、Switch / Segmented `150ms`（`Curves.easeOutCubic`）、Popover / Modal `120ms`（轻微淡入 + `4px` 位移）。
- **字号层级**：
  - 页面主标题使用 `18px w600`，卡片和分组标题使用 `14px w600`。
  - 正文、未选中的导航和列表使用 `13.5px w400`。选中的导航和按钮使用静态 `w500`。
  - 辅助说明使用 `12px w400`，表头使用 `11.5px w600`。
  - 大号设备代码使用主无衬线字体 `24px w400`，远程协助页使用 `26px`。字距为 `0.4px`，保留 `tabularFigures`。

#### 桌面发布字体

桌面端内嵌 Inter 4.1 和 HarmonyOS Sans SC 2.400。两套字体均包含官方静态 400、500、600 字重。西文与数字使用 Inter，中文使用 HarmonyOS Sans SC，缺字时回退到平台字体。来源及许可随应用打包。[字体许可](../apps/desktop/assets/fonts/LICENSE.txt)

如果需要替换中文字体，可将合法获得的 MiSans 静态字重放入 `apps/desktop/assets/fonts/`，在 `pubspec.yaml` 中以 `family: MiSans` 注册后重建应用。使用 MiSans 时应按官方要求在应用内注明。[官方下载](https://hyperos.mi.com/font/download) · [使用说明](https://hyperos.mi.com/font/faq)

---

## 四、统一组件库封装规范（`lib/ui/components/`）

每个基础组件必须支持**键盘焦点圈（`borderFocus` + 3px `accentSoft` 光环）、Hover/Pressed 状态、禁用态（0.42 透明度 + 禁止光标）与深浅主题自动响应**：

1. **`NdButton` & `NdIconButton`**：
   - `variant`: `primary`（高对比黑白主按钮）、`accent`（强调蓝，用于“立即连接”等核心 CTA）、`secondary`（默认描边卡片按钮）、`ghost`（无边框透明按钮）、`danger`（红字危险按钮，Hover 出浅红底）
   - `size`: `sm`（高 `28px`）、`md`（高 `32px`，默认）、`lg`（高 `36px`）
   - 支持 `icon`、`trailing`、`active`（激活蓝边态）、`loading`（内联 13px 进度圈，防重复点击）。
2. **`NdBadge`**：
   - `tone`: `neutral` / `green` / `blue` / `purple` / `amber` / `danger`；高 `20px`，圆角 `5px`，`1px` 半透明同色边框；可选 `dot: true`（在线脉冲圆点）与 `mono: true`。
3. **`NdCard`**：
   - 圆角 `12px`，`1px` `border` 边框，暗色模式下带顶部微弱 `1px` 内高光；提供 `padding`、`clipBehavior`、`header` 可选槽位。
4. **`NdInput` & `NdSelect`**：
   - 统一高度 `32px`（单行），圆角 `6px`，聚焦时边框变 `accent` 并显示柔和外圈；支持 `prefixIcon`、`suffix`（显示/隐藏密码、清除、复制）、`mono: true`、`errorText`。
5. **`NdSwitch`**：
   - 定制 `32×18px` 胶囊开关（`14px` 白色滑块 + `160ms` 平滑位移动画），替代 Material 默认过大的 `Switch`。
6. **`NdSegmented<T>`**：
   - 轨道内边距 `3px`，圆角 `8px`，选中滑块 `bgCard` + 轻微阴影；用于 **设备 ID / 局域网直连切换**、**设备筛选（全部/在线/局域网/已信任）**、**外观模式切换**。
7. **`NdDataTable`**：
   - 统一表头（`bgSubtle` 底色、`11.5px` `textMuted`）、`1px` 行分隔线、行 Hover 态（`bgHover`），适配设备列表与文件传输任务列表。
8. **`NdGlassChip`**：
   - 专为远程桌面视频画面之上设计的暗色半透明磨砂标签/按钮（`rgba(9,9,11,0.74)` + `1px rgba(255,255,255,0.14)` + `BackdropFilter(sigmaX: 10, sigmaY: 10)`），**不受浅色主题影响**，确保压在任意亮/暗远程画面上都清晰可读。
9. **`NdModal` & `NdToastOverlay`**：
   - `NdModal`：统一 `modal-head`（标题 + 徽章/关闭按钮）、`modal-body`、`modal-foot`（`bgSubtle` 浅底 + 右对齐按钮组），用于来访审批弹窗、安全密码弹窗、快速连接弹窗。
   - `NdToastOverlay`：替代底部刺眼的 Material `SnackBar`，在右下角以紧凑卡片栈展示轻提示（自动 2.6 秒消失，不遮挡底部状态栏）。
10. **`NdCommandPalette`（`Ctrl+K` / `⌘K`）**：
    - 全局快捷键唤起，支持实时搜索：
      - 在线/近期/局域网设备（回车直接连接并加入屏幕墙）；
      - 直接输入 9 位设备 ID 或局域网 IP 快速发起连接；
      - 快捷跳转 6 大页面、一键切换深浅主题、开关本机被控状态。

---

## 五、全页面改造规格（保留 100% 真实业务）

| 页面 / 模块 | 核心改造点 | 必须保留的真实业务能力 |
| :--- | :--- | :--- |
| **AppShell & Sidebar** | `224px` 左侧栏：品牌 Logo + 版本号、`⌘K` 搜索触发条、分组导航（工作台：屏幕墙/设备/远程协助/文件传输；系统：设置/诊断与反馈）、底部紧凑**本机可被控状态卡**（含开关 + 本机识别码 + 在线脉冲点）；顶部 `40px` 面包屑 + 主题一键切换按钮。 | 侧边栏活跃路数/设备数/传输数实时角标；最小化/托盘行为；系统原生标题栏（不画双窗口控制按钮）。 |
| **屏幕墙 (`WallPage` & `ScreenTile`)** | 顶栏收敛为：标题 + 活跃数徽章 + 会话快捷标签（支持单点选中/双击进入专注/关闭）+ 右侧操作组（连接设备、列数浮层、群控同步胶囊、传文件、弹出独立窗、全部断开）；每个 `ScreenTile` 使用 `NdGlassChip` 磨砂 HUD（左上设备名、右上静音、左下传输引擎/编解码、右下 FPS·RTT + 控制按钮）。 | 完整保留 `WallController`、`SynchronizedInput` 群控权限仲裁、多路并发会话、拖拽/独立窗口弹出。 |
| **单屏专注视图 & 独立会话窗** | `FocusSessionView` 与 `LanSessionScreen` 共享统一顶栏风格（`44px` 深色半透明控制条）：返回屏幕墙、设备名、路径徽章、**画质/FPS/4:4:4 浮层按钮**、**分辨率/1:1 像素浮层按钮**、切屏、终端、只读、CAD、文件、断开；底部极简状态条。 | 15 秒物理分辨率修改确认与自动回滚、只读模式释放键鼠、系统音频控制、文字锐化与 4:4:4/静帧无损协商、`SessionController` 共享状态机。 |
| **设备管理 (`DevicesPage`)** | 搜索框 + `NdSegmented` 筛选（全部/在线/局域网发现/已信任）+ `NdDataTable` 列表（OS 图标、设备名 + LAN/已信任徽章、在线状态、系统与引擎、延迟/路径、一键连接按钮）；底部独立卡片展示**正在访问本机**的入站主控会话与一键踢出。 | 保留 `DeviceHistory`、`LanDiscovery`（UDP 53981 刷新）、记住密码与可信设备标记、入站访问撤销。 |
| **远程协助 (`AssistPage`)** | 顶栏右侧 `NdSegmented` 切换 **设备 ID / 局域网直连**；下方等高双列 `NdCard`：左卡本机共享开关 + 双凭据子块（识别码/LAN 地址脱敏与复制 + 临时/安全/双密码模式下拉与轮换）+ 一键复制；右卡输入对方地址/端口/密码 + 记住密码勾选 + 蓝色 `accent` 主按钮。 | 保留所有现有 `ValueKey`（`assist-password`、`assist-connect` 等）、切换模式自动清空未提交密码、安全密码确认弹窗、`TargetValidator` 实时校验。 |
| **文件传输 (`TransferPage`)** | 保留左侧/顶部设备切换与双栏远程目录浏览器，视觉统一迁移至 `NdCard`、`NdDataTable`、细进度条（`6px` 圆角轨 + SHA-256 校验徽章）与拖拽上传热区，不再退化为纯静态上传列表。 | 保留 `FilePanel` 双栏浏览、目录递归、冲突策略、断点续传、SHA-256 校验、批量发送队列。 |
| **设置中心 (`SettingsPage`)** | 左固定 `184px` 分类导航（**外观与主题**、显示与画质、键鼠与快捷键、安全与授权、网络与代理）+ 右侧 `maxWidth: 760` `NdCard` 表单行；**彻底删除 `settings_dialog.dart` 及其在 `app_shell.dart` 中的旧入口**。 | 保留全部既有设置项（画质/帧率/码率上限/4:4:4/锐化、快捷键录制与滚轮速度、4 种接入审批策略与 TrustedOnly 联动关闭远程终端、自托管目录/LAN 端口/代理与系统凭据库密码保存）。 |
| **诊断与反馈 (`FeedbackPage`)** | 顶部 3 列核心指标卡（传输引擎、硬件媒体管线、目录/连接状态）+ 下方等宽字体脱敏事件流卡片 + 一键导出脱敏诊断包按钮。 | 保留现有严格脱敏白名单（不导出密码、私钥、剪贴板与画面）及本地目录导出逻辑。 |

---

## 六、两步渐进式重构计划

### Step 1：设计系统底座 + 组件库 + AppShell + ⌘K 命令面板 + 单一设置中心
- **范围**：
  1. 新建 `lib/ui/theme/`（`nd_tokens.dart`、`nd_palette.dart`、`nd_theme.dart`、`nd_theme_controller.dart`），实现 Obsidian Dark / Porcelain Light / Warm Paper 三套主题与 `dark / light / system` 模式，接入 `WorkspacePreferences` 持久化与 `main.dart`（含独立会话窗口启动参数透传）。
  2. 新建 `lib/ui/components/` 全套基础组件（`NdButton`、`NdBadge`、`NdCard`、`NdInput`、`NdSelect`、`NdSwitch`、`NdSegmented`、`NdDataTable`、`NdGlassChip`、`NdModal`、`NdToastOverlay`、`NdCommandPalette`），并让 `anchored_popover.dart` 适配 `NexDeskPalette`。
  3. 重构 `AppShell`、`WorkspaceSidebar`（含 `⌘K` 触发器与底部本机状态卡）、顶部 `40px` 面包屑与主题快捷切换、注册全局 `Ctrl+K / ⌘K` 快捷键。
  4. 重构 `SettingsPage`（新增“外观与主题”分区，升级全部控件至 `Nd*` 组件），**彻底删除 `apps/desktop/lib/connection/settings_dialog.dart` 并移除旧入口**，同步更新依赖 `SettingsDialog` 的测试到 `SettingsPage`。
- **验收**：
  - `flutter analyze` 0 警告；
  - 新增基础组件、多主题切换与持久化、`Ctrl+K` 命令面板单元测试；
  - 既有全部 `flutter test`（与更新后的设置测试）通过。

### Step 2：全部业务页面与弹窗全面迁移至 v2 视觉与交互体系
- **范围**：
  1. **屏幕墙与专注模式**：升级 `WallPage`、`ScreenTile`（磨砂玻璃 HUD）、`FocusSessionView`、`LanSessionScreen`、`SessionDisplayMenu`、`ColumnPickerPopover`、`SyncPopover` 至 v2 风格与 `NdGlassChip` / `NdPopover`，进一步收口独立会话窗与屏幕墙专注视图的共用工具条组件。
  2. **设备与远程协助**：升级 `DevicesPage`（`NdSegmented` 筛选 + `NdDataTable` + 底部入站访客卡）、`AssistPage`（等高双卡 + `NdSegmented` ID/LAN + 密码模式浮层）。
  3. **文件传输与诊断**：升级 `TransferPage`、`FilePanel`、`FeedbackPage`（3 列指标卡 + 等宽日志流）。
  4. **统一弹窗体系**：将 `ConnectionApprovalDialog`、`ConnectDialog`、`QuickConnectDialog`、`TemporaryPasswordDialog` 全部迁移至 `NdModal`；统一全应用提示语走 `NdToastOverlay`。
- **验收**：
  - 全量 `apps/desktop/lib/`（除 `lib/mobile/` 与 `lib/ui/theme/` 外）无残留硬编码旧暖纸色值；
  - `flutter analyze` 0 警告；
  - 完整 `flutter test` 全绿（含明暗主题与三套预设渲染无溢出/断言错误）。
