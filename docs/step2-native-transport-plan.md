# Twinsill Step 2：自研超低延迟传输与零拷贝原生媒体架构方案（NMP v1）

> 本文档为 **Step 2（桌面端脱离 WebRTC、对标 Parsec / Moonlight 超低延迟与高清晰度）** 的唯一权威设计与实施规范。
>
> 所有阶段（2.1 → 2.2 → 2.3 → 2.4）均基于当前仓库代码现状设计，保证向后兼容、可分阶段独立验收、可随时回退。

---

## 1. 背景与核心目标

### 1.1 当前已完成底座（Step 1 及之前已验收）
- **被控端（Windows）**：DXGI / WGC 事件驱动采集 + `ID3D11VideoContext1::VideoProcessorBlt` GPU 零拷贝转 NV12 + Media Foundation H.264 High（CABAC）/ AV1 硬编（无 2s 强制 IDR、无 1ms 轮询休眠），RTX 3060 实测 60Hz/100Hz 稳定跑满 60.00 / 99.96 FPS。
- **控制端（Windows / macOS）**：Windows `GpuSurfaceTexture`（DXGI 共享纹理）+ 单 Pass HLSL Shader（YUV→RGB + Catmull-Rom 9-tap 缩放 + AMD FidelityFX CAS 锐化，`render_ms` 0.06~0.30 ms）+ Latest-Frame-Wins 零乒乓唤醒；macOS `CVMetalTextureCache` + VideoToolbox `IOSurface` 直出。
- **交互与 UI**：三端系统光标形状实时同步；输入抢占打断 `still.rs` 静帧补传；HUD 实时媒体状态条；假开关已全部清理。

### 1.2 为什么还必须做 Step 2（WebRTC 的 4 个物理天花板）
1. **WebRTC Pacer 拖尾与保守 GCC**：点击/切屏产生 150~400 KB 突变帧时，`libwebrtc` 的发送平滑器会将其拉长到 30~80 ms 发出，产生明显“操作后卡顿半拍才变化”的粘滞感。
2. **缺少应用层前向纠错（FEC）**：Wi-Fi 或公网中继丢 1 个 RTP 包就必须等 `1~2 × RTT` 走 NACK 重传补齐，肉眼直接表现为操作停顿与跳帧。
3. **Windows 控制端被 `libwebrtc` 封闭解码工厂锁死**：`libwebrtc 0.4.2` 预编译二进制未暴露 Windows D3D11VA 硬解纹理直出、无法运行时切换「硬解优先」、不支持 **HEVC / AV1 真彩 4:4:4**，导致动态画面仍受 4:2:0 色度子采样与 CPU→GPU 二次上传限制。
4. **重型外部依赖**：`webrtc-sys` 下载解压数百 MB 二进制 SDK，拉慢编译并限制全链路定制。

### 1.3 关于“去掉 WebRTC”的架构决策（双引擎解耦 + Feature 隔离）
- **桌面端 ↔ 桌面端（Windows / macOS / Linux / 移动端）**：**100% 彻底脱离 WebRTC**，默认走自研 `Twinsill Media Protocol v1 (UDP + AEAD + RS-FEC + NACK)` + 原生硬件编解码零拷贝管线。
- **浏览器端（`apps/web`）与受限网络**：浏览器沙箱禁止裸 UDP 与 P2P 打洞，必须保留 WebRTC 作为浏览器兼容通道。
- **实现方式**：在 `nexdesk-media` 中抽象干净的会话传输接口，桌面端默认走自研引擎；将 `libwebrtc` 逐步收敛至 Cargo 可选 feature（`webrtc`），保证现有浏览器端与老版本客户端零破坏，未来若纯桌面部署可一键关闭 `webrtc` feature 彻底移除 WebRTC 依赖。

> **部署配置排查项**：[deploy/turnserver.conf](../deploy/turnserver.conf) 第 13 行当前为 `max-bps=4000000`（单连接限速 4 Mbps），会直接锁死所有中继会话的画质与大帧突发速度。建议在部署与 Step 2.3 中继压测时将其提升至 `30000000`（30 Mbps）或按服务器带宽配置。

---

## 2. 当前代码关键接口锚点（供实施时精确对接）

| 模块 | 现有关键文件 | 复用的能力 / 对接点 |
|---|---|---|
| 配对与会话密钥 | `crates/nexdesk-session/src/pairing.rs` | `opaque-ke` + `ring` 强鉴权，产出高熵共享会话密钥（可直接 HKDF 派生 UDP 传输密钥，**0 额外握手 RTT**）。 |
| 会话协商 | `crates/nexdesk-session/src/lan.rs` | `DesktopOffer` / `DesktopAnswer`（均含 `#[serde(deny_unknown_fields)]`，扩展传输协商字段需保持与旧端兼容：默认不发送或经版本/作用域判定）。 |
| 目录信令与中继 | `apps/signaling/src/main.rs`、`crates/nexdesk-directory/src/lib.rs` | 已支持下发 `IceConfiguration`（STUN/TURN 服务器与短期鉴权凭据）及加密 Offer/Answer 转发。 |
| 宿主机采集与编码 | `native/windows/capture_surface.cpp`、`native/windows/mf_h264.cpp`、`crates/nexdesk-media/src/windows_capture.rs`、`crates/nexdesk-media/src/windows_h264.rs` | 已打通 DXGI/WGC GPU 零拷贝 NV12 池 + MF H.264 High / AV1 零拷贝硬编（`TransformEvents` 事件驱动唤醒）。 |
| 控制端渲染 | `apps/desktop/windows/runner/gpu_preview.cpp`、`apps/desktop/windows/runner/video_shader.h`、`apps/desktop/windows/runner/preview_texture.cpp`、`apps/desktop/macos/Runner/SessionPresentation.swift` | Windows 已具备 D3D11 单 Pass HLSL（NV12/I420/I422/I444 → RGB + Catmull-Rom + CAS）；macOS 已具备 `MacNativeVideoRenderer`（Metal 直出 `IOSurface`）。 |
| 桌面 FFI 与 HUD | `crates/nexdesk-ffi/src/desktop.rs`、`crates/nexdesk-ffi/src/preview.rs`、`apps/desktop/lib/session/session_media_status.dart` | 已有 `render_backend`、`capture_zero_copy`、`decode_ms`、`render_ms`、`h264_profile` 上报链路。 |

---

## 3. Twinsill Media Protocol v1（NMP v1）核心规范

### 3.1 密码学与防重放（`crates/nexdesk-transport/src/crypto.rs`）
- **依赖**：直接复用 workspace 的 `ring`（禁止引入新密码库，禁止 `unsafe`）。
- **密钥派生**：由外部鉴权层传入 32 字节主会话密钥 `master_key`、唯一 `session_id: u32`、角色 `Role::{Host, Controller}`：
  - 使用 `HKDF-SHA256` 分别派生：
    - `host_to_ctrl_key`（32B）+ `host_to_ctrl_nonce_prefix`（4B）
    - `ctrl_to_host_key`（32B）+ `ctrl_to_host_nonce_prefix`（4B）
- **加密算法**：`AEAD::CHACHA20_POLY1305`（桌面与 ARM 移动端全平台极速且抗侧信道）。
- **12 字节 Nonce 构造**：`nonce_prefix (4B) || packet_seq.to_be_bytes() (8B)`，发送序号从 `1` 严格单调递增，达到 `u64::MAX - 1024` 强制结束会话重新协商（永不回绕）。
- **防重放保护**：接收端维护 **256-bit 滑动位图窗口**（`max_seq: u64` + `[u64; 4]` 位图）：
  - `seq == 0` 或 `seq + 256 <= max_seq` 直接静默丢弃；
  - 窗口内已置位直接丢弃；
  - 仅在 AEAD 验签通过后才更新防重放窗口（防伪造大序号 DoS 攻击）。

### 3.2 定长二进制包头（`crates/nexdesk-transport/src/packet.rs`）
严格大端字节序，热路径零 JSON/Protobuf 序列化，单 UDP 报文总长 **`<= 1280` 字节**（适配 IPv4/IPv6、PPPoE、VPN 绝不分片）：

```text
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
| Ver=1 |  Type |             Flags (16 bit)                    |  <- AAD[0..4]
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                        Session ID (32 bit)                    |  <- AAD[4..8]
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                     Packet Seq High (32 bit)                  |  <- AAD[8..12]
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                     Packet Seq Low  (32 bit)                  |  <- AAD[12..16]
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|           Encrypted Payload (<= 1248 bytes)  ...              |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                  Poly1305 Auth Tag (16 bytes)                 |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

- `AAD` = 前 16 字节明文头（受 Poly1305 完整保护，篡改任一头部字段立即验签失败）。
- 载荷内前 4 字节为发送端单调时间戳 `send_ts_us: u32`（相对会话启动的微秒截断值，用于延迟梯度拥塞控制与 RTT 测量）。
- `PacketType` 枚举：
  - `0x01`: `HandshakePing` / `0x02`: `HandshakePong`（UDP 打洞与连通性保活 + RTT 采样）
  - `0x03`: `InputUnreliable`（鼠标移动：最新序号优先，丢弃乱序旧包）
  - `0x04`: `ReliableStream`（多路复用轻量可靠有序流：`stream_id` 区分控制/按键点击/协作/文件/终端）
  - `0x05`: `ControlFeedback`（合并携带 `StreamAck`、`VideoNack`、`KeyFrameRequest`、`ReceiverReport`）
  - `0x06`: `AudioFrame`（Opus 20ms 帧）
  - `0x07`: `VideoData`（视频数据分片）
  - `0x08`: `VideoFec`（Reed-Solomon 校验分片）

### 3.3 五级严格优先级调度器（`crates/nexdesk-transport/src/mux.rs`）
发送队列按严格优先级抢占，**任何时候键鼠操作绝不被大视频帧或文件传输堵住**：
1. **P0（最高优，立即插队）**：`InputUnreliable`（移动，丢包率 > 1% 时自动发 1 次冗余副本）+ `ReliableStream(stream=CONTROL_INPUT)`（点击/按键/释放，RTO 下限 15ms，快速重传）。
2. **P1**：`ControlFeedback`（ACK / NACK / KeyFrameRequest / Pong）。
3. **P2**：`AudioFrame`（Opus 音频帧，超 60ms 过期直接丢弃，绝不积压）。
4. **P3**：`VideoData` + `VideoFec`（视频分片）。
5. **P4（最低优，自动让路）**：`ReliableStream(COLLAB / FILES / SHELL)`，仅在 P0~P3 队列为空且单向排队延迟未升高时才占用剩余带宽。

### 3.4 视频分片、动态 RS-FEC 与零等待重组（`src/fec.rs`、`src/video.rs`）
- **FEC 算法库**：引入 `reed-solomon-simd`（纯 Rust，支持 AVX2 / SSSE3 / NEON 自动调度，零 C 依赖）。
- **分片参数**：
  - 视频子头（16B）：`frame_id: u32`、`codec: u8`、`frame_flags: u8`（KeyFrame / HasMetadata）、`data_shards: u16 (K)`、`fec_shards: u16 (M)`、`shard_index: u16`、`frame_len: u32`（总原始字节数，上限 2 MiB）。
  - 单分片载荷 `SHARD_PAYLOAD = 1160` 字节（满足 `16B AAD + 4B ts + 16B video_hdr + 1160B + 16B tag = 1212B <= 1280B`；若 `reed-solomon-simd` 要求偶数长度，1160 已是 64 字节对齐的偶数）。
  - 单帧支持 `K <= 1800`（> 2 MiB）；编码端按帧复用分片缓冲区，避免每帧重复分配大 `Vec`。
- **自适应冗余度 `M`**：
  - 局域网零丢包（`loss == 0`）：关键帧 `M = clamp(ceil(K * 0.10), 2, 32)`；普通 P 帧 `M = 0`（或开启低延迟抗抖动时 `M = 1`）。
  - 检测到丢包（`loss > 0`）：`ratio = clamp(loss * 2.5 + 0.05, 0.10, 0.30)`，`M = clamp(ceil(K * ratio), 1, min(K, 64))`；连续 3 秒零丢包后平滑回落。
- **微突发发送（无 WebRTC 式 Pacer 拖尾）**：
  - 小于 64 KB 的帧立即连续发完（耗时 < 0.5 ms）；
  - 超过 64 KB 的超大关键帧仅按每 16 包插入 200~400 µs 微间隔防止 OS Socket 缓冲溢出，总发送跨度严格控制在 **≤ 3 ms** 内。
- **接收端零等待重组与恢复**：
  - 最多同时追踪最近 **3 帧**（`frame_id` 滑窗）；
  - 只要收齐任意 `K` 个分片（含 Data + FEC），**0 ms 等待立刻还原并送出解码**；
  - 若更新的 **关键帧（IDR）** 完整到达，立即丢弃所有更早的残缺帧，绝不让旧帧拖慢画面；
  - 若超过 `max(12ms, 0.75 * rtt)` 仍差片且缺片数 `> M`：
    - 当 `rtt < 40ms` 且尚在帧截止时间内，发 1 次精准 `VideoNack` 补齐缺失的 `shard_index`；
    - 若帧已超时或连续丢帧，立刻发 `KeyFrameRequest`（150 ms 去抖防风暴）。

### 3.5 延迟敏感拥塞控制（`crates/nexdesk-transport/src/congestion.rs`）
- 接收端每收到 1 帧或每 50 ms 回传 `ReceiverReport`（包含 `min_rtt_us`、`srtt_us`、`owd_gradient_ms`、`loss_rate_permille`、`rx_bps`、`fec_recovered`）。
- 拥塞状态机（3 态：`Normal` / `Overuse` / `Recover`）：
  - **Overuse 触发**：连续 3 个采样窗口 `owd_gradient > +5ms`（路由器/中继队列开始积压）或丢包率 `> 5%` → 目标码率立即下调至 `max(min_bps, rx_bps * 0.85)`，并同步通知硬件编码器 `SetBitrate()`，防止 Bufferbloat；
  - **Normal 爬坡**：无排队延迟且丢包 `< 1%` 时，每秒按乘性增长 `+15%`（外加 `+500 kbps` 下限）快速恢复到用户设定的清晰度目标码率（比 WebRTC GCC 恢复快 3~5 倍）；
  - 严格遵守用户手动 `max_mbps` 上限与 `[1 Mbps, 80 Mbps]` 安全范围。

---

## 4. 分阶段实施路线与验收清单（2.1 → 2.2 → 2.3 → 2.4）

### Step 2.1：自研核心传输 crate（`crates/nexdesk-transport`）——【零侵入、先打牢底座】
- **范围**：新建 `crates/nexdesk-transport`（`#![forbid(unsafe_code)]`），不修改现有业务与 WebRTC 路径。
- **核心交付**：
  1. `crypto.rs`：HKDF-SHA256 双向密钥派生 + ChaCha20-Poly1305 + 256-bit 防重放滑窗。
  2. `packet.rs`：16B AAD 定长二进制包头编解码与 MTU 1280B 边界校验。
  3. `fec.rs` + `video.rs`：`reed-solomon-simd` 编解码、动态 `M` 计算、3 帧滑窗零等待重组、精准 NACK、IDR 去抖。
  4. `reliable.rs` + `mux.rs`：多路复用轻量 ARQ 可靠流 + P0~P4 五级严格优先级调度器。
  5. `congestion.rs`：延迟梯度拥塞控制器 + `TransportStats`。
  6. `endpoint.rs`：基于 `tokio::net::UdpSocket` 的异步收发端封装（提供清晰的高层通道 API：`send_video` / `recv_video`、`send_audio` / `recv_audio`、`send_input` / `recv_input`、`open_stream`）。
- **必须通过的验收测试**：
  - 加解密/篡改/重放/大序号跳跃边界单测；
  - `reed-solomon-simd` 对 1 KB ~ 512 KB 帧随机丢 `<= M` 片 100% 零重传还原单测；
  - P3 视频满载 + P4 文件传输下，P0 输入优先出队单测；
  - 本地 UDP 弱网仿真集成测试（内置可控丢包/抖动代理）：**0% 丢包、2% 丢包、5% 丢包 + 15ms 抖动**，验证 2%~5% 丢包下 FEC 有效恢复帧数、P0 输入延迟 P50/P95 < 2 ms、视频无死锁、码率正确收敛；
  - `cargo fmt --all -- --check`、`cargo clippy --release -p nexdesk-transport --all-targets --locked -- -D warnings`、`cargo test --release -p nexdesk-transport --locked` 全绿。

---

### Step 2.2：原生硬件解码零拷贝直出 + 裸流编解码器（Windows / macOS）
- **范围**：在 `native/` 与 `crates/nexdesk-media` 中新增绕开 `libwebrtc` 的原生编解码管线，直接对接 Step 2.1 的 `nexdesk-transport`。
- **核心交付**：
  1. **Windows MF 硬件解码零拷贝直出**（`native/windows/mf_decode.h`、`native/windows/mf_decode.cpp`）：
     - 使用 `MFTEnum2` + `IMFDXGIDeviceManager`（绑定与 `PreviewDevice` 同 LUID 的 D3D11 设备，开启 `D3D11_CREATE_DEVICE_VIDEO_SUPPORT` + `SetMultithreadProtected(TRUE)`）；
     - 支持 **H.264（含 High）**、**HEVC Main**、**AV1 Main** 硬件解码（开启 `CODECAPI_AVLowLatencyMode`）；
     - 解码输出直接通过 `IMFDXGIBuffer::GetResource` 取得显存 NV12 `ID3D11Texture2D`（零 CPU 回读！），复用共享/直通方式送入现有 `apps/desktop/windows/runner/gpu_preview.cpp` 的 HLSL Shader 完成 YUV→RGB + Catmull-Rom + CAS 锐化；
     - 驱动不支持或异常时自动安全回退到 CPU 解码（`openh264` / MF 软解），并解锁菜单中的 **「硬解优先」** 开关（Windows HUD 升级显示为 `GPU 纹理直出`）。
  2. **Windows MF 编码器扩展 HEVC**（`native/windows/mf_h264.cpp`）：
     - 复用已有零拷贝 DXGI 编码框架，新增 `MFVideoFormat_HEVC`（Main Profile）支持，与现有 H.264 High / AV1 共享 `TransformEvents` 事件唤醒与三级回退。
  3. **macOS VideoToolbox 裸流编解码**（`native/macos/vt_codec.m`）：
     - `VTCompressionSession`（`kVTCompressionPropertyKey_RealTime = true`、`AllowFrameReordering = false`）支持 H.264 High / HEVC；
     - `VTDecompressionSession` 直接输出 `IOSurface`-backed `CVPixelBuffer`，零拷贝喂给现有 `MacNativeVideoRenderer`（Metal Shader）。
  4. **音频低延迟 Opus**：封装标准 Opus 48 kHz / 20 ms 编解码直走 `nexdesk-transport` P2 通道。
- **验收标准**：
  - MSVC 原生测试验证 `mf_decode.cpp` D3D11VA 硬解直出纹理 + `gpu_preview.cpp` 渲染全绿；
  - 本地环回跑通「DXGI 零拷贝采集 → MF 硬编 → `nexdesk-transport` → MF D3D11VA 硬解 → HLSL Shader」，全程 **0 经过 `libwebrtc`**，RTX 3060 实测 `decode_ms` + `render_ms` + 端到端延迟显著低于 WebRTC 基线。

---

### Step 2.3：会话协商、NAT 打洞 / TURN UDP 中继与双引擎业务切换
- **范围**：将 `nexdesk-transport` + 原生编解码管线正式接入 `nexdesk-session`、`nexdesk-media`、`apps/agent`、`crates/nexdesk-ffi`、`apps/desktop`。
- **核心交付**：
  1. **向后兼容协议协商**：
     - 扩展 `DesktopOffer` / `DesktopAnswer`（或在加密信令载荷中通过可选字段/作用域协商）宣告 `native_transport: { version: 1, candidates: [...], codecs: ["hevc", "h264", "av1"] }`；
     - 老客户端或浏览器端（`apps/web`）不携带该字段时，自动无缝走现有 WebRTC 路径，零破坏。
  2. **三模连通性（LAN / STUN 打洞 / TURN UDP 中继）**：
     - **局域网直连（`m2`/`m3`）**：双方交换本机 UDP 监听端口，直接发 `HandshakePing`/`Pong` 1 RTT 建立连接；
     - **跨网 P2P 打洞（`m4`）**：复用 `apps/signaling` 下发的 STUN 地址获取公网映射，双方并发双向 UDP 打洞，择优选择最低 RTT 直连路径；
     - **对称 NAT 中继兜底**：复用现有 coturn TURN 服务器，实现轻量 **TURN UDP Allocation + ChannelBind + ChannelData**（4 字节极简中继头，直接承载 `nexdesk-transport` 加密 UDP 报文，零需额外部署新中继服务）。
  3. **全业务通道迁移**：
     - `control` / `pointer` / `collaboration` / `files` / `shell` / `audio` / `video` 全部映射到 `nexdesk-transport` 的 P0~P4 优先级通道；
     - 保留 `still.rs` 作为 4:2:0 下的静止无损增强（待 Step 2.4 启用 4:4:4 时自动停用）。
  4. **HUD 与诊断升级**：
     - `SessionMediaStatus` 清晰展示：`UDP·FEC 直连` / `UDP·FEC 中继` / `WebRTC`、`H.264 High / HEVC / AV1`、`采集零拷贝`、`GPU 纹理直出`、`FEC 恢复数`、`解码 ms`、`渲染 ms`、`RTT`。
- **验收标准**：
  - Rust / MSVC / Flutter 全量测试全绿；
  - 真实双机 / 环回对比测试（含 0% / 2% / 5% 丢包与 TURN 中继）：验证桌面端默认命中 `UDP·FEC`、零卡顿、浏览器端（`apps/web`）回退 WebRTC 依然正常连接。

---

### Step 2.4：解锁真彩 4:4:4 + 可选彻底移除 WebRTC 依赖
- **核心交付**：
  1. 在 `native/windows/mf_h264.cpp` / `mf_decode.cpp`（或 NVENC/QSV 扩展）与 macOS VideoToolbox 中接入 **HEVC Main 4:4:4**（及可用时的 AV1 4:4:4），解锁菜单中的 **「真彩模式 (4:4:4)」** 开关，命中 4:4:4 时自动关闭 `still.rs` 整屏补传。
  2. 将 `crates/nexdesk-media` 中所有 `libwebrtc` / `webrtc-sys` 代码隔离到 Cargo feature `webrtc` 下（默认桌面端构建可选择 `--no-default-features` 零 WebRTC 编译；完整构建含 Web 兼容时开启 `webrtc`）。
- **验收标准**：
  - 4:4:4 模式下滚动彩色细字无色度模糊；
  - `cargo check --no-default-features -p nexdesk-media` 在完全不链接 `libwebrtc` 的情况下编译通过。

#### Windows Native UDP 协商及构建

- 发送端按配置和 D3D11-aware MF 编码器探测结果排序，接收端只声明能以 D3D11VA 打开的高级格式。双方在已认证的 SDP 扩展内取交集。当前 HEVC Main 和 AV1 Main 走 NV12 4:2:0，任一端无法启用对应硬件，或驱动在实际尺寸下拒绝运行时，优先在当前 Native UDP 会话切到 H.264。H.264 先尝试 GPU 硬编，再尝试 CPU NV12 输入及 MF 软件编码。
- 文字档根据实际分辨率、帧率和手动上限计算码率，拥塞控制仍可压低目标码率。画质切换后对 GPU 路径也请求更新关键帧。4:2:0 继续支持低优先级的 RGB 静帧补偿，交互抑制和极速模式会暂停补传。端到端 4:4:4 仍需独立的采集表面、MFT 输出和渲染验收。
- 局域网 ICE 检查节拍缩短为 25 ms。本机硬解探测、局域网候选与 WebRTC 后备描述可并行准备，远端身份确认后才发送媒体请求。广域网候选仍使用授权后的 STUN/TURN 配置。远端显示器列表尚未建立时，首个画质请求直接读取正在共享的显示器刷新率。
- 默认构建含 WebRTC。`--no-default-features` 的 Windows Agent、FFI 和 CLI 使用相同的 Native UDP 协议，纯 Native 握手在已认证的 SDP 信令载体中只声明 Native UDP。Step 2.4 的默认构建与纯 Native 构建可双向互连。编译及打包步骤见[Windows 纯 Native UDP 版](build.md#windows-纯-native-udp-版)。

---

## 5. 工程红线与质量约束（所有子阶段通用）

1. **安全红线**：新传输层 crate `crates/nexdesk-transport` 必须 `#![forbid(unsafe_code)]`；所有未验签报文禁止分配大内存或修改状态；严禁明文传输任何输入/像素/凭据；密钥使用 `zeroize`。
2. **内存与并发红线**：C++/ObjC 原生解码/编码器不得出现悬空指针与 COM/D3D11 跨线程无锁访问；所有 GPU 纹理与异步回调必须使用独立 ref-counted 租约，退出时先 drain 回调再释放设备。
3. **回退与兼容红线**：任何硬件能力（D3D11VA 硬解、HEVC/AV1、UDP 打洞）不可用时必须无感降级，不得崩溃；浏览器端（`apps/web`）与旧桌面端协议向后兼容；若改动 `crates/nexdesk-session` 共享协议类型，必须同步重建 `apps/web/public/core` WASM 产物。
4. **验证红线**：每个子阶段完成后必须执行 `cargo fmt`、`cargo clippy -D warnings`、`cargo test`、对应 MSVC 原生测试、`dart format`、`flutter analyze`、`flutter test` 及实机量化验收。
