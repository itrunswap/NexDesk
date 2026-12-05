# Twinsill 会话「显示」级联菜单 & 独立窗口悬浮球统一重构方案

> **高保真可点击原型**：[docs/ui-redesign-prototype.html](ui-redesign-prototype.html)（打开后双击屏幕墙卡片进入「单屏专注视图」，即可同时体验顶栏 `显示 | fps ms ⌄` 级联菜单与左上角 `N` 独立窗口悬浮球菜单）。
>
> 本文档面向 **Codex**，基于当前仓库现状，将原本割裂的 3 套会话控制 UI（`FpsQualityPopover` + `DisplayScalePopover` + `FloatingSessionMenu`）重构为一套**结构统一、视觉清爽、两处完全复用的级联「显示」与悬浮控制菜单体系**。

---

## 一、现状问题与改造目标

| 现有实现（参考用户对比图 1–3） | 改造目标（参考用户目标图 4–6） |
| --- | --- |
| 1. `FpsQualityPopover` 与 `DisplayScalePopover` 拆成两个很长/很密的弹窗，且底部堆砌 7 行冗长诊断文字 | 合并为单一 **`SessionDisplayMenu`** 级联菜单（hover/点击向右展开子菜单），底部仅保留 1 行紧凑实时指标（如 `实收 1920×1080 · 60 fps · 12 ms`） |
| 2. 「超级屏预览」命名令人困惑，且与 `适配窗口`、`原始比例` 概念割裂 | 在 **`画面窗口适配 ▸`** 下直白提供 **`原始比例（物理 1:1）`** 与 **`自动适应窗口`**，告别「超级屏预览」歧义 |
| 3. 独立窗口的 `FloatingSessionMenu`（图 3）与屏幕墙专注顶栏风格、层级、功能完全不统一，且仍弹出旧模态框 | 独立窗口统一升级为**悬浮球 + 级联主菜单（图 4）**，其中 `显示 ▸` **100% 复用同一个 `SessionDisplayMenu` 组件** |

---

## 二、统一组件架构设计（Flutter）

### 2.1 共享核心组件：`apps/desktop/lib/session/`（新建或置于 `wall/` 供 `wall/` 与 `lan/` 共享）

```text
apps/desktop/lib/
├── session/
│   ├── session_display_controller.dart   # 抽象接口/适配器：统一封装 WallSession 与 LanSessionScreen 的画质、帧率、分辨率、窗口适配与高级开关
│   ├── cascading_menu.dart               # 通用暖色级联菜单基础组件（支持 Hover + Click 展开、边界防溢出、键盘 Esc 关闭）
│   ├── session_display_menu.dart         # 【核心复用】图4/5/6 的「显示」级联菜单（被屏幕墙专注顶栏 & 独立窗口悬浮球共同复用）
│   └── floating_control_menu.dart        # 【重构】图4 的独立窗口悬浮球 + 根菜单（顶栏 4 快捷图标 + 2 快捷卡片 + 控制▸ / 显示▸ / 文件传输 / 复制被控信息 / 结束远控）
```

> **关键原则**：禁止在 `FocusSessionView` 和 `LanSessionScreen` 中各写一套菜单。两者均通过 `SessionDisplayController` 适配器把各自的状态与回调注入同一个 `SessionDisplayMenu`。

---

## 三、「显示」级联菜单完整结构与现有后端映射

### 3.1 一级菜单项（`SessionDisplayMenu`，宽 `252px`）

| 菜单项 | 子菜单 / 控件 | 对应 Twinsill 现有能力与实现方式 |
| --- | --- | --- |
| **画质调整 ▸** | `流畅` / `高清` / `超清` / `原画` / `自动`（勾选当前项） | 复用 `VideoQuality` + `WorkspacePreferences.quality`：`流畅`→`smooth + 720p/6Mbps`、`高清`→`auto + 1080p/12Mbps`、`超清`→`clear + 1440p/24Mbps`、`原画`→`clear + source/48Mbps`、`自动`→`auto + source`（直接复用现有 `setQuality` RPC，记住单设备预设） |
| **画面刷新率 ▸** | `30Hz` / `60Hz` / `144Hz` / `240Hz` / `360Hz` | 复用 `VideoQuality.fps`（`30/60/144/240` 生效；`360Hz` 因当前 `VideoQuality.maxFps = 240` 保持诚实置灰标注 `上限 240Hz`） |
| **屏幕分辨率 ▸** | • `自适应当前显示器分辨率 (W×H)`<br>• `跟随被控分辨率 (W×H)`<br>• 分割线 + 主机实际支持的物理模式列表（可滚动，如 `1920×1080`、`1680×1050`、`1440×900`、`1366×768`、`1280×720` 等） | 复用 `SessionDisplayModes`（`nearest(monitor)` / `original` / `choices` 去重按分辨率降序取最高刷）与 15 秒可回滚确认条；无分辨率权限时清晰提示 `未授予物理分辨率权限` |
| **画面窗口适配 ▸** | • `原始比例（物理 1:1）`<br>• `自动适应窗口` | 直接调用 `setScale(SurfaceScale.original)`（物理 1:1 零插值最清晰）与 `setScale(SurfaceScale.fit)`，并写入单设备记忆预设 |
| *分割线* | | |
| **多屏幕显示-窗口模式** | Switch（开关） | 若被控端有多个显示器，开启时允许弹出辅助显示窗口或快速切换显示；单显示器时置灰提示 |
| **高动态范围 (HDR)** | Switch（`阶段 2` 置灰） | 诚实标注 `阶段 2` 禁用，避免虚假开关 |
| **真彩模式 (4:4:4)** | Switch（`阶段 2` 置灰） | 诚实标注 `阶段 2` 禁用（当前发送链路为 4:2:0） |
| **极速刷新模式** | Switch | 绑定 `WorkspacePreferences` 的 `fast_refresh`（实时同步保存偏好，后续接入 `CapturePacer` 低延迟模式） |
| *分割线* | | |
| **高级设置 ▸** | 见下表 3.2（9 项） | 见下表 3.2 |
| *紧凑底部信息行* | `实收 1920×1080 · 28 fps · 26 ms · 中继` | 取代原 7 行大段诊断文本；详细诊断仍保留在「会话工具 → 媒体诊断」中查看 |

### 3.2 「高级设置 ▸」二级级联菜单（图 6，宽 `256px`）

| 菜单项 | 控件 | 后端 / 偏好映射 |
| --- | --- | --- |
| `固定帧率` | Switch | `WorkspacePreferences.fixed_fps`（待接入 `CapturePacer`） |
| `渲染加速` | Switch | `WorkspacePreferences.render_acceleration`（待接入渲染开关） |
| `垂直同步` | Switch | 新增 `WorkspacePreferences.vsync`（默认关，同步写入 `nexdesk-store` 校验白名单） |
| `硬编优先` | Switch | 联动 `DesktopSettings.softwareEncoding` 取反（已接通） |
| `硬解优先` | Switch | `WorkspacePreferences.prefer_hw_decode` |
| `智能无损` | Switch（`阶段 2` 置灰） | 诚实标注 `阶段 2` 禁用 |
| `锐化调整 ▸` | 三级浮层滑块 `0%–300%`（步进 10%） | 联动 `WorkspacePreferences.sharpen`（`0..=300`） |
| `带宽限制 ▸` | 三级列表：`无限制` / `1,3,5,10,20,30,40,50 Mbps` | 立即调用 `setQuality(quality.withCaps(maxMbps: ...))` 生效并记忆 |
| `根据被控分辨率缩放鼠标大小` | Switch | `WorkspacePreferences.scale_cursor` |

---

## 四、两处入口的接入与旧代码清理

### 4.1 屏幕墙专注顶栏（`apps/desktop/lib/wall/focus_session_view.dart`）
- 将原本并排的两个按钮 `FpsQualityPopover` + `DisplayScalePopover` 合并为一个清爽的锚定按钮：
  - **`🖥 显示 | 28 fps · 26 ms ⌄`** → 点击打开 `SessionDisplayMenu`（同时在打开菜单前调用 `_release()` 释放按键）。
- 保留右侧快捷按钮：显示器切换、只读观看、群控同步、传文件、全屏、弹出独立窗口、断开连接。
- 15 秒分辨率回滚确认条（`_previewBar`）保持不变。

### 4.2 独立会话窗口悬浮球（`apps/desktop/lib/lan/floating_session_menu.dart` & `session_screen.dart`）
- 将原本固定在右上角、展开后样式杂乱的旧面板，升级为**可拖拽琥珀金悬浮球（`N`）+ 图 4 风格级联根菜单**：
  - 顶部 4 图标栏：切换显示器（`1✓`）｜系统声音静音/音量｜最小化｜全屏；
  - 2 个快捷状态卡：`被控本地外放`（阶段 2）｜`隐私屏 & 虚拟屏`（阶段 2）；
  - 菜单项：`控制 ▸`（暂停控制/只读、发送 `Ctrl+Alt+Del`、输入文本、剪贴板同步）、**`显示 ▸`**（直接复用 `SessionDisplayMenu`）、`文件传输`（打开 `FilePanel`）、`复制被控信息`（复制脱敏 ID/路由/尺寸/帧率）、`结束远控`（确认断开）。
- **清理旧代码**：删除不再使用的 `fps_quality_popover.dart`、`display_scale_popover.dart` 及 `session_quality_dialog.dart`（如已无引用），避免两套画质 UI 并存。

---

## 五、给 Codex 的验证标准

1. **视觉与交互**：
   - 屏幕墙专注顶栏点击 `显示 | fps · ms ⌄` 可展开完整级联菜单，所有子菜单（画质/刷新率/分辨率/窗口适配/高级设置/锐化/带宽）在屏幕左右边界均自动防溢出，按 `Esc` 或点击外部关闭并释放按键；
   - 独立会话窗口悬浮球展开后的 `显示 ▸` 与专注顶栏完全一致且共享同一组件；
   - `原始比例（物理 1:1）` 与 `自动适应窗口` 切换后立即更新 `RemoteSurface.scale` 并记忆到单设备预设；
   - 选择物理分辨率仍完整触发 15 秒可回滚确认条。
2. **自动化检查**：
   ```bash
   cargo fmt --all -- --check
   cargo clippy --release --workspace --exclude nexdesk-browser-core --all-targets --locked -- -D warnings
   cargo test --release --workspace --exclude nexdesk-browser-core --locked
   cd apps/desktop
   dart format --output=none --set-exit-if-changed lib test test_support
   flutter analyze --no-pub
   flutter test --no-pub
   ```
   并在 `wall_redesign_test.dart` 与 `floating_session_menu_test.dart` 补齐对新 `SessionDisplayMenu`（5 档画质、刷新率、分辨率列表、窗口适配、高级设置子菜单）及独立窗口悬浮球菜单的单元测试。
