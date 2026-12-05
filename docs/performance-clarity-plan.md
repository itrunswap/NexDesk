# Twinsill 画质清晰度、低延迟流畅度、光标同步与分辨率体验深度优化方案

> 本文档基于对当前 Twinsill 媒体管线（`crates/nexdesk-media`、`crates/nexdesk-ffi`、`apps/desktop`、`native/`）的逐行源码剖析，对标 ToDesk / 向日葵 / Parsec / RustDesk 等成熟远控方案，针对实测暴露的 4 大核心体验瓶颈给出根因定位与可落地的工程改造方案。

---

## 一、四大核心问题根因诊断

### 1. 清晰度问题：为什么「流畅」全糊、「高清/超清/原画/自动」毫无区别，且整体不如 ToDesk？

| 现象 | 源码根因定位 | 影响 |
| --- | --- | --- |
| **切换「流畅」后糊成马赛克** | `video_quality.dart:57` 将「流畅」设为 `StreamResolution.hd (720p)` + `Preset::Smooth (MaintainFramerate)` + `capture.rs:53` **强制关闭静帧无损**。1080p/2K 桌面先在采集端 `ARGBScale` 缩小到 720p，再做 4:2:0 色度抽样压缩，再被主控端窗口放大回 1080p，且 `MaintainFramerate` 允许 WebRTC 进一步降到 540p/360p。 | 文字笔画经过“缩小→4:2:0→有损压缩→放大”四重破坏，完全不可读。 |
| **「高清/超清/原画/自动」完全没区别** | 1. 若被控屏是 `1920×1080`，`高清(1080p)`/`超清(1440p)`/`原画(native)`/`自动(native)` 经 `source.fit()` 后的发送分辨率**全部都是 `1920×1080`**；<br>2. `peer.rs:325-328` 仅设置初始码率 `1.5 Mbps`（中继）/ `4 Mbps`（直连），未设置 `content_hint = detailed/text`、未设置 `min_bitrate` 或编码器 QP 上限。WebRTC 默认 GCC 对静态桌面不会主动拉高码率，4 个档位实际编码码率几乎完全一样！ | 切档位肉眼零差异，即使选「原画 (48 Mbps)」实际可能只跑 1.5–3 Mbps。 |
| **整体清晰度不如 ToDesk / 向日葵** | 1. **编码链路**：Windows 默认走 libwebrtc 内置软编（OpenH264）或普通 4:2:0，缺乏屏幕内容编码（SCC）与低 QP 策略；<br>2. **非整数倍缩放模糊**：默认「适应窗口」下窗口画布小于 1080p，触发小数倍重采样（`FilterQuality.high`）导致 1px 字体发虚；<br>3. **静帧无损（`still.rs`）触发太慢**：中继下限速 `125 KB/s`（一张 500KB 静帧要传 4 秒），且画面内光标稍微一动就重置计时器。 | 文字发虚、红蓝细字带彩边、页面切换后长时间模糊。 |

---

### 2. 操作卡顿/慢一拍：端到端多出了 60–140 ms 无谓延迟

拆解当前一次「点击 → 看到远端画面变化」的完整链路：

| 链路环节 | 当前实现 | 多出的延迟 | 行业标杆（ToDesk / Parsec） |
| --- | --- | --- | --- |
| 1. 鼠标节流 | `remote_surface.dart:224` 固定 `12ms` 节流 | +6～12 ms | 按屏幕刷新率（4～8ms）合并 |
| 2. 控制通道 | `nexdesk-control` 全走可靠有序 SCTP（丢包即队头阻塞） | 丢包时 +30～100 ms | 鼠标移动走**无序不可靠**通道，点击/按键走有序通道 |
| 3. 桌面采集 | `capture.rs` 定时 sleep 轮询抓取（30fps=33ms 间隔） | **+16～33 ms** | **事件驱动采集**（Windows WGC / DXGI 帧到达回调 0ms 触发） |
| 4. 转换与编码 | CPU BGRA → CPU `ARGBScale` → CPU `argb_to_nv12` → 软编/多拷贝 | **+15～40 ms** | **GPU 零拷贝硬件低延迟编码**（NVENC / AMF / QSV / VideoToolbox，零 B 帧，低延迟 preset） |
| 5. 接收抖动缓冲 | libwebrtc 默认面向视频会议平滑播放（缓冲 1–3 帧） | **+20～50 ms** | `jitter_buffer_min_delay = 0` + RTP `playout-delay (0, 0)`，到帧即解 |
| 6. 主控渲染 | `preview_texture.cpp:231` 用 Win32 `SetTimer(16ms)` 轮询 `sequence()` | **+8～20 ms** | 解码完成**事件回调直接推** `MarkTextureFrameAvailable()`（0ms 唤醒） |

---

### 3. 鼠标光标一直是普通箭头（不变小手 / 文本光标）

- **根因**：当前协议与平台层**完全未实现远端光标形状同步**。远端光标被直接渲染进视频帧或被隐藏，主控端 `RemoteSurface` 始终显示系统默认箭头光标，导致悬停超链接、文本输入框、窗口缩放边框时完全没有宿主机手感。

---

### 4. 屏幕分辨率显示「未授予物理分辨率权限」（图 1）

- **根因**：不是没实现！[session_permissions.dart:7,33](file:///e:/workspace/myself/NexDesk/apps/desktop/lib/connection/session_permissions.dart#L7) 中主控端默认发起连接权限是 `SessionPermissions.everyday`（`capabilities = 35 = AUDIO(1) + CLIPBOARD(2) + TEXT(32)`），**默认未勾选 `DISPLAY(16)`**。即便被控端默认 `incoming = full (63)` 允许改分辨率，协商交集后仍无该权限，因此菜单灰显提示「未授予物理分辨率权限」。

---

## 二、全面优化方案（对标 ToDesk / Parsec 体验）

### 优化模块 A：端到端低延迟管线改造（把 100ms+ 压到 20–40ms）

#### A1. 消除主控端 16ms 轮询渲染（立竿见影，预计直降 8–20ms）
- **改动位置**：`crates/nexdesk-ffi/src/preview.rs` + 三端原生 Runner（`windows/runner/preview_texture.cpp`、`macos/Runner/MainFlutterWindow.swift`、`linux/runner/preview_texture.cc`）
- **方案**：
  - 在 `nexdesk-ffi` 新增注册回调接口 `nexdesk_m1_set_frame_callback(viewer, fn_ptr, user_data)`；
  - 当解码线程写入新 `PixelFrame` 到 `Viewer.latest` 时，立即调用回调：
    - Windows：`PostMessageW(hwnd, WM_APP_FRAME_READY, viewer, 0)` → UI 线程收到立刻调用 `MarkTextureFrameAvailable(texture_id)`，彻底删除 `SetTimer(..., 16)`；
    - macOS：`dispatch_async(dispatch_get_main_queue(), ^{ registry.textureFrameAvailable(id) })`，删除 16ms `Timer`；
    - Linux：`g_idle_add` 通知 `fl_texture_registrar_mark_texture_frame_available`，删除 16ms timeout。

#### A2. WebRTC 零缓冲低延迟配置（直降 20–50ms）
- **改动位置**：`crates/nexdesk-media/src/peer.rs`
- **方案**：
  1. 视频发送轨显式设置 **`content_hint = Detailed`（高清晰/文本）或 `Motion`（流畅）**，让 WebRTC 启用屏幕内容编码（Screen Content Coding）参数而非摄像头人像参数；
  2. 接收端为视频 `RtpReceiver` 设置 **`jitter_buffer_min_delay = 0.0`**（若 `libwebrtc 0.4.2` 未暴露，可通过 SDP 协商 `a=extmap:... playout-delay` 或在 `webrtc-sys` 层注入 `0ms` playout delay）；
  3. 发送端编码参数确保禁用 B 帧、优先使用低延迟硬件编码器（Windows 上把现有 `mf_h264.cpp` 从旧 640×360 限制解放为**支持任意 1080p/2K/4K 动态分辨率 + `CODECAPI_AVLowLatencyMode = TRUE` + `CODECAPI_AVEncCommonQualityVsSpeed`**，或集成 D3D11 NVENC/AMF/QSV）。

#### A3. Windows / macOS 事件驱动采集（直降 10–25ms）
- **改动位置**：`crates/nexdesk-media/src/capture.rs`、`desktop_capture.rs`
- **方案**：
  - 放弃「固定 sleep 33ms 再去 poll」的旧循环，改为**脏矩形/新帧到达驱动**：Windows DXGI `AcquireNextFrame(timeout)` / WGC `FrameArrived` 回调一有画面变化立即进入编码提交；画面无变化时不空转占 CPU，画面一动 **< 2ms** 发出第一帧！

#### A4. 鼠标移动拆分独立无序通道 + 降低节流间隔
- **改动位置**：`crates/nexdesk-media/src/channel.rs`、`crates/nexdesk-session/src/control.rs`、`apps/desktop/lib/lan/remote_surface.dart`
- **方案**：
  - `remote_surface.dart:224` 将鼠标移动节流从 `12ms` 降至 `4ms`（对齐 240Hz/144Hz 屏幕体感）；
  - 为纯 `ActionKind::Move` 增加 `ordered: false, maxRetransmits: 0` 的低时延 DataChannel（与 `docs/architecture.md:110` 保持一致），按键/点击继续走可靠有序通道，彻底消灭弱网/中继下的输入队头阻塞。

---

### 优化模块 B：画质档位与清晰度彻底重构（让 5 档真正拉开差异并追平 ToDesk）

#### B1. 重新定义 5 档画质参数（不再把「流畅」硬压到 720p 糊掉！）
| 档位 | 目标场景 | 分辨率策略 | 码率下限 / 上限（1080p 基准） | 编码模式 & 静帧无损 |
| --- | --- | --- | --- | --- |
| **流畅** | 弱网/省流/视频拖动 | **保留原屏分辨率（或最高 1080p，绝不强压 720p！）** | `min: 1.5 Mbps / max: 6 Mbps` | `Motion` + 低延迟，允许弱网动态降分辨率，关闭静帧无损 |
| **自动（推荐）** | 日常办公 | 原屏分辨率（最高 2K） | `min: 3 Mbps / max: 16 Mbps` | `Detailed`，启用静帧无损（中继限速提至 `500 KB/s`，局域网 `2 MB/s`） |
| **高清** | 网页/文档 | 原屏分辨率（最高 1080p/2K） | `min: 4 Mbps / max: 16 Mbps` | `Detailed` + 轻度锐化（80%）+ 静帧无损 |
| **超清** | 代码/表格/设计 | 原屏分辨率（最高 4K） | `min: 8 Mbps / max: 32 Mbps` | `Detailed` + 清晰笔画增强（120%）+ 低 QP + 快速静帧无损 |
| **原画** | 极致无损体验 | 原屏 100% 像素 | `min: 15 Mbps / max: 60 Mbps` | `Detailed` + **优先 YUV 4:4:4（阶段 2）或极低 QP + 极速静帧无损（80ms 触发，单帧上限放宽至 2 MiB）** |

> **关键修复**：
> 1. 在 `Quality::apply`（`crates/nexdesk-media/src/quality.rs:155`）中同时配置 **`min_bitrate`**（在有界网络允许下避免 WebRTC 长期停在 1.5 Mbps 低码率）与 **`start_bitrate_bps`**（直连初始 8 Mbps、中继初始 4 Mbps）；
> 2. 调整 `still.rs` 的 `StillDetector`：**将采集端光标与画面分离**（配合模块 C），避免移动鼠标就重置静止计时，并把中继静帧速率从 `125 KB/s` 提升至 `500 KB/s`（局域网 `2–4 MB/s`），让静止页面在 **0.2–0.5 秒内瞬间变无损原图**！
> 3. **主控端默认显示策略优化**：当窗口画布与远端分辨率接近（例如全屏或 1:1 窗口）时优先点对点渲染；在非整数缩放时，Windows/Linux 也引入类似 macOS 的 **高质量 Lanczos / Bicubic 缩放着色器**（替代模糊的线性插值），并把「原始比例（物理 1:1）」作为清晰办公推荐选项。

#### B2. 进阶（阶段 2）：真彩模式 YUV 4:4:4
- 当前解码端（`crates/nexdesk-media/src/sdr.rs`）**已经支持 I444 转换**，只差发送端！
- 方案：选用支持 4:4:4 的 H.264 High 4:4:4 Profile（软编 x264/OpenH264 或 NVENC 4:4:4）或 AV1 4:4:4，在「原画」或开启「真彩模式」时协商 4:4:4，彻底消除彩色小字色度模糊。

---

### 优化模块 C：远端鼠标光标形状实时同步（1:1 宿主机手感）

#### 架构设计（极低带宽、0 延迟跟手）
1. **被控端光标采集（`crates/nexdesk-platform/src/cursor*.rs`）**：
   - **Windows**：每帧采集或独立 30Hz 轻量检测 `GetCursorInfo()`，将 `hCursor` 与系统内置标准光标句柄比对（`IDC_ARROW` / `IDC_IBEAM` / `IDC_HAND` / `IDC_WAIT` / `IDC_CROSS` / `IDC_SIZENWSE` / `IDC_SIZENESW` / `IDC_SIZEWE` / `IDC_SIZENS` / `IDC_SIZEALL` / `IDC_NO` / `IDC_APPSTARTING`）。
   - **macOS**：`NSCursor.currentSystemCursor` 映射到同套标准枚举。
   - **Linux X11**：`XFixesGetCursorImage` 获取光标名/位图并按 serial 去重。
   - 同时关闭桌面采集帧中的光标绘制（避免远端视频里画一个延迟光标 + 本地再画一个光标造成“双光标重影”）。
2. **协议扩展（`crates/nexdesk-session/src/control.rs`）**：
   - 在 `DesktopState` 或新增轻量 `ControlMessage::Cursor { kind: u8, visible: bool, hash: u64, rgba?: Vec<u8>, hot_x, hot_y }`：
     - 95% 场景为 12 种标准系统光标，仅需发送 **2 字节**（`kind` + `visible`），几乎零带宽；
     - 仅当自定义光标（如 PS 画笔、游戏准星）且 `hash` 变化时，才发送小尺寸 RGBA（≤ 64×64）并缓存。
3. **主控端渲染（`apps/desktop/lib/lan/remote_surface.dart`）**：
   - `MouseRegion(cursor: _mapCursor(widget.cursorKind))` 直接映射到 Flutter 原生 `SystemMouseCursors.basic / text / click / resizeLeftRight / resizeUpDown / forbidden / wait / move / none`！
   - 效果：鼠标移动到链接秒变小手、移到代码/输入框秒变 `I` 型光标、移到窗口边缘秒变双向拉伸箭头，且 **100% 本地 0 延迟跟手**！

---

### 优化模块 D：物理分辨率权限默认打通（解决图 1）

- **改动位置**：`apps/desktop/lib/connection/session_permissions.dart`、`apps/desktop/lib/session/session_display_menu.dart`
- **方案**：
  1. 将主控端默认申请权限 `SessionPermissions.everyday` 从 `35`（`AUDIO | CLIPBOARD | TEXT`）调整为 **`51`**（`AUDIO | CLIPBOARD | DISPLAY | TEXT`），默认即包含物理分辨率权限（被控端默认 `incoming = full (63)` 已允许，双方立刻生效）；
  2. 在 `SessionDisplayMenu` 的「屏幕分辨率」子菜单中，如果确实因被控端策略未授权，除提示「未授予物理分辨率权限」外，提供清晰的引导说明（或“向被控端申请分辨率权限”按钮），不再让用户误以为该功能未实现。

---

## 三、推荐实施优先级（投入产出比最高顺序）

| 阶段 | 核心内容 | 预期体感提升 |
| --- | --- | --- |
| **Phase 1（立竿见影，1–2 天）** | 1. **主控端事件推送替代 16ms 渲染定时器**（A1）<br>2. **重做 5 档画质（流畅不压 720p + 拉开码率/QP 差异 + 提速静帧无损）**（B1）<br>3. **物理分辨率权限默认勾选 `DISPLAY(16)`**（D）<br>4. **鼠标节流 12ms→4ms + 独立无序指针通道**（A4） | 延迟直降 **30–50ms**；流畅不再糊；5 档画质差异立刻可见；分辨率列表立刻可用。 |
| **Phase 2（手感质变，2–3 天）** | 1. **远端光标形状实时同步 + 视频隐藏远端光标**（C）<br>2. **WebRTC `content_hint` + 0ms jitter buffer + Windows 全分辨率 MF H.264 硬编**（A2）<br>3. **事件驱动桌面采集（WGC / DXGI）**（A3） | 光标秒变小手/输入光标（0 延迟跟手）；整体延迟压至 **25–45ms**，清晰度与跟手度全面逼近 ToDesk。 |
| **Phase 3（旗舰画质）** | **真彩模式 YUV 4:4:4 发送管线 + 虚拟显示器驱动（IDD / CGVirtualDisplay）** | 设计稿/红蓝代码小字达到 100% 原生显示器的无损锐利度。 |

## 四、GPU 媒体路径与统计

- Windows 采集和 Media Foundation 硬编使用同一 D3D11 设备。采集线程将最新 BGRA 表面保存在 GPU 内，用视频处理器转换到有界 NV12 池。编码器释放输入样本后才可重用槽位。静止至少 100 ms 且有无损预算时按场景读取一次 BGRA。采集或 MFT 拒绝 GPU 表面时继续走原生 CPU NV12。DXGI/WGC 或 MFT 都无法使用时，旧版桌面采集与 WebRTC 软件编码负责出画。
- Windows Flutter 渲染加速上传解码器的原始平面，在 D3D11 内转换色彩、双三次缩放和对比度自适应锐化。共享纹理完成写入后才交给 Flutter。设备和纹理初始化失败、设备丢失或栅栏超时时切回像素纹理。macOS 可用时从 VideoToolbox 的 NV12 IOSurface 直接进入 Metal，同一遍绘制完成颜色和缩放，其他帧由兼容路径处理。
- Windows 的 AV1 Main 硬编由 Media Foundation 实际探测，驱动不支持时使用 WebRTC 的 AV1 软件路径。HEVC Main 需要现有 WebRTC 工厂提供硬件编码，并且对端 SDP 接受 Main 4:2:0。条件不足时协商 H.264 或旧端支持的 VP8。真彩 4:4:4、Windows 解码器到 GPU 的直通、独立垂直同步设置需要相应解码工厂或 Flutter 呈现接口。
- `zero_copy` 表示采集像素到编码器输入始终留在 GPU。Windows 主控端的「GPU 渲染（上传）」意味着解码输出仍要传到显存。`decode_ms` 是 WebRTC 累计解码时间的每帧均值。`render_ms` 来自 GPU 时间戳，涵盖原生绘制过程。H.264 Profile 从实际 SPS 提取。
