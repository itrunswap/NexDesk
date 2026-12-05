# Twinsill Step 3：画质、真彩与滚动零模糊超越方案（对齐并超越 ToDesk 专业版）

> **文档定位**：本方案基于 Twinsill 已完成并签收的 Step 1 + Step 2（`nexdesk-transport` 自研 UDP+FEC+P0 抢占、Windows 零拷贝采集、MF D3D11VA 硬解直出）的真实代码现状编写，作为 **Step 3.1 / Step 3.2 两轮交付** 的唯一权威技术规格书。
> **核心目标**：在不牺牲已追平 ToDesk 专业版的操作流畅度前提下，彻底根治：
> 1. **快速滚动页面“先模糊、再慢慢清晰”**（根源：严格 CBR + 无 MaxQP 封顶 + 拥塞控制起步低/误砍码率）；
> 2. **色彩发灰与轻微色偏**（根源：全链路仍锁死在 `BT.601 Studio Range 16–235`）；
> 3. **动态画面文字彩边/红字发虚的像素级差距**（根源：视频管线锁死 `YUV 4:2:0` NV12，缺少动态 `YUV 4:4:4` 真彩硬件链路）。

---

## 1. 当前代码现状与根因审计（精确到源码）

| 现象 | 当前代码位置 | 现状实现 | 导致的体感缺陷 |
| :--- | :--- | :--- | :--- |
| **快速滚动先糊再慢慢清** | `native/windows/mf_h264.cpp:231-235` | 锁死 `eAVEncCommonRateControlMode_CBR`，未设置峰值突发、未设置 `CODECAPI_AVEncVideoMaxQp` 与合理 VBV 缓冲 | 静止后突然滚动时单帧信息量暴涨 10–30×，严格 CBR 被迫把单帧 QP 拉爆到 38–45，画面瞬间糊掉，停手后才靠后续 10–20 个 P 帧及 350 ms 后的 `still.rs` 静态帧补清 |
| **静止后突然滚动码率被误砍** | `crates/nexdesk-session/src/native_ice.rs:292`<br>`crates/nexdesk-transport/src/congestion.rs:161-185` | 中继起步仅 `5 Mbps`；每 1 秒才慢爬 `+15%`；且 `Overuse` 分支用 `self.target.min(rx_bps * 85%)` | 看静态网页时 `rx_bps` 只有 ~1 Mbps；突然滚动产生微突发排队触发 `Overuse` 时，`rx_bps * 85%` 会把 `target_bps` **一刀砍到 1 Mbps**，直接导致整段滚动持续发糊 |
| **色彩发灰、轻微色偏** | `native/windows/capture_surface.cpp:5-7`<br>`native/windows/mf_h264.cpp:293-295`<br>`apps/desktop/windows/runner/video_shader.h:56-58` | 强制使用 `BT.601 Studio (16–235)` 压缩 0–255 桌面 RGB | 先天损失 ~14% 灰阶精度（256→219 级），且 BT.601 矩阵与现代 sRGB/BT.709 显示器存在红绿权重偏差 |
| **动态文字彩边/红字发虚** | `native/windows/capture_surface.cpp:91`<br>`native/windows/mf_h264.cpp:263`<br>`native/windows/mf_decode.cpp:164-173` | 全程仅支持 `DXGI_FORMAT_NV12`（`4:2:0`）与 `Main_420_8` | 2×2 像素共用 1 份色度，ClearType 亚像素文字、深色 IDE 彩色代码与 1px UI 线在动态操作时无法达到像素级锐利 |
| **旧目录服务下 ID 连接被误禁 Native UDP** | `crates/nexdesk-session/src/pairing.rs:323-325` | `PairingScope::Legacy` 跳过 `NativeSessionKey::derive` | 若目录服未同步升级，两个新版客户端仍会误报 `RemoteUnsupported` 回退 WebRTC |

---

## 2. 两步交付总览（仅分 Step 3.1 + Step 3.2）

```mermaid
flowchart LR
    S31["Step 3.1（立竿见影）<br/>1. 滚动零模糊码控（VBR+MaxQP+拥塞防误砍）<br/>2. 全链路 BT.709 Full Range (0–255)<br/>3. Legacy 目录兼容 NativeSessionKey"]
    S32["Step 3.2（像素级超越）<br/>1. 真彩 YUV 4:4:4 能力协商与 UI 开关<br/>2. Windows 动态加载 NVENC/NVDEC 4:4:4 零拷贝<br/>3. Shader 4:4:4 + BT.709 Full 直出与 1:1 像素对齐"]
    S31 --> S32
```

- **Step 3.1**：不引入任何新外部 SDK，在现有 MF + D3D11 + `nexdesk-transport` 架构上完成**滚动零模糊码控 + 全链路 BT.709 Full Range + 旧目录兼容**。完成后即可打包实测，滚动模糊与色彩发灰问题应彻底消失。
- **Step 3.2**：在 Step 3.1 基础上，叠加 **Windows 动态加载 NVENC / NVDEC 硬件真彩 `YUV 4:4:4` 零拷贝管线**（无静态闭源 SDK 依赖，非 NVIDIA 卡或不支持 4:4:4 时自动无缝回退 Step 3.1 的 4:2:0 BT.709 Full），并完善 HUD/诊断显示与 1:1 像素对齐体验。

---

## 3. Step 3.1 详细技术规格：滚动零模糊 + BT.709 Full Range + 旧目录兼容

### 3.1 编码器低延迟突发码控（`native/windows/mf_h264.cpp`、`crates/nexdesk-media/src/windows_h264.rs`）

1. **码控模式从严格 `CBR` 升级为低延迟 `Peak-Constrained VBR`（带安全回退）**：
   - 在 `mf_h264.cpp` 的 `Configure()` 中优先配置：
     - `CODECAPI_AVEncCommonRateControlMode = eAVEncCommonRateControlMode_PeakConstrainedVBR`（若驱动拒绝，回退 `eAVEncCommonRateControlMode_CBR`）；
     - `CODECAPI_AVEncCommonMeanBitRate = bitrate_`；
     - `CODECAPI_AVEncCommonMaxBitRate = std::min<UINT32>(bitrate_ * 2, 80'000'000)`（允许滚动瞬间的 **2× 瞬时突发**，同时封顶不超过 80 Mbps，避免打爆 UDP 缓冲区）；
     - `CODECAPI_AVEncCommonBufferSize = std::max<UINT32>(bitrate_ / 8, 256 * 1024)`（约 1 秒 VBV 突发池，保证单帧滚动大帧有足够比特预算而不必拉爆 QP）；
     - `CODECAPI_AVEncVideoMaxQp`：根据当前画质预设封顶最大 QP（默认/高清 `Clear`/`Auto` 设 `28`，`Smooth` 设 `34`；同时设置 `CODECAPI_AVEncVideoMinQp = 12` 防止静止帧无意义浪费码率）；对 H.264/HEVC 需兼容 `VT_UI4` 与打包 `VT_UI8`（部分驱动如 Intel/AMD/NVIDIA 对 MaxQp 属性类型敏感，设置失败时静默忽略不得导致打开编码器失败）；
     - `CODECAPI_AVEncCommonQualityVsSpeed = 33`（偏向低延迟的同时保留足够运动搜索范围，避免快速滚动时运动估计退化）。
   - 动态调码率 `SetBitrate(uint32_t bitrate)` 时，同步更新 `CODECAPI_AVEncCommonMeanBitRate` 与 `CODECAPI_AVEncCommonMaxBitRate`（`min(bitrate * 2, 80 Mbps)`）。
2. **动态码率滞回优化（`crates/nexdesk-media/src/windows_h264.rs`）**：
   - 将当前 500ms / 10% 滞回调优：当码率上升超过 15% 时缩短响应间隔至 `250ms` 以便快速释放带宽；避免频繁重启 MFT（优先使用 `ICodecAPI` 在线热更新码率，仅在驱动不支持热更新时才重建）。

### 3.2 拥塞控制防误砍与快起播（`crates/nexdesk-transport/src/congestion.rs`、`crates/nexdesk-session/src/native_ice.rs`）

1. **提高起步码率（`crates/nexdesk-session/src/native_ice.rs:292`）**：
   - `EndpointConfig.initial_mbps`：`relayed` 从 `5` 提升到 **`12` Mbps**（已匹配新版 `coturn` 的 `max-bps=16000000` = 128 Mbps），`direct` 从 `12` 提升到 **`20` Mbps**（仍受用户画质上限 `cap` 约束）。
2. **修复静态转滚动时的 `rx_bps` 误砍 Bug（`crates/nexdesk-transport/src/congestion.rs:161-171`）**：
   - **当前问题**：静止看网页时 `rx_bps` 仅 0.5–1.5 Mbps；一旦滚动产生短暂排队（`owd_gradient_ms > 5` 触发 `Overuse`），`sample.rx_bps * 85 / 100` 会直接把 `target` 从 16 Mbps 暴砍到 1 Mbps！
   - **修复方案**：
     - 区分「持续拥塞」与「单帧微突发」：仅当 `sample.owd_gradient_ms > 8` 连续出现 `4` 个 50ms 窗口（200ms 持续排队）或 `sample.loss_rate_permille > 50` 时才触发 `Overuse`；
     - 退避计算改为 **有地板保护的乘性退避**：
       - 若 `sample.rx_bps` 处于应用受限区（即 `sample.rx_bps < self.target / 2`，典型于刚从静止进入滚动），禁止按低 `rx_bps` 暴砍，最多对 `self.target` 温和回退到 `self.target * 85 / 100`（且不低于 `4_000_000` bps，除非持续丢包 > 5% 才允许继续下探至 `MIN_BPS`）；
       - 若 `sample.rx_bps >= self.target / 2`（确实打满链路带宽），取 `(sample.rx_bps * 85 / 100).max(self.target * 75 / 100)`，平滑降速不陡崖。
3. **加快无丢包探测爬坡（`crates/nexdesk-transport/src/congestion.rs:172-185`）**：
   - 当 `sample.owd_gradient_ms <= 2 && sample.loss_rate_permille < 10` 时，爬坡周期从 `1000 ms` 缩短至 **`500 ms`**，每次提升 **`+20%`（最少 `+1 Mbps`）** 直到 `self.cap`，让网络恢复后 1–2 秒内迅速回到满画质码率。
4. **保持既有单元测试与弱网仿真全部通过**，并补充新单测覆盖「静态低 `rx_bps` 后突发滚动微突发不把 `target_bps` 砍到 1 Mbps」。

### 3.3 全链路色彩升级 `BT.709 Full Range (0–255)`（端到端严格对齐，兼容旧端）

> **铁律**：发送端采集转换矩阵、编码器 VUI/MediaType、传输帧标志、接收端 Shader/CPU 转换矩阵必须**四方严格一致**；任何一环不匹配都会导致发灰或过饱和！

1. **定义显式色彩枚举（跨 Rust / C ABI / Shader 统一）**：
   - `0` = `BT.601 Studio Range (16–235)`（旧版 / WebRTC / CPU fallback 默认兼容值）
   - `1` = `BT.709 Full Range (0–255)`（Step 3.1+ Native UDP 硬件链路默认）
2. **发送端（`native/windows/capture_surface.cpp` + `mf_h264.cpp`）**：
   - `CaptureSurface::Processor` 优先探测 `DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709`（通过 `CheckVideoProcessorFormatConversion(BGRA, kRgb, NV12, kYuv709Full, &supported)`）；若显卡驱动支持则使用 `BT.709 Full`（背景清屏黑电平同步改为 `{0.f, 128.f / 255.f, 128.f / 255.f, 1.f}`），否则自动回退 `kYuv601Studio` 并向 Rust 侧返回实际生效的 `color_space`（`0` 或 `1`）。
   - `mf_h264.cpp` 根据实际输入色域设置 `IMFMediaType`：
     - `BT.709 Full`：`MF_MT_VIDEO_NOMINAL_RANGE = MFNominalRange_0_255`、`MF_MT_YUV_MATRIX = MFVideoTransferMatrix_BT709`、`MF_MT_VIDEO_PRIMARIES = MFVideoPrimaries_BT709`、`MF_MT_TRANSFER_FUNCTION = MFVideoTransFunc_sRGB`；
     - `BT.601 Studio`：保持原有 `MFNominalRange_16_235` + `MFVideoTransferMatrix_BT601`。
3. **传输元数据透传（`crates/nexdesk-transport/src/packet.rs` / `video.rs`、`windows_h264.rs`、`windows_receive.rs`）**：
   - 复用 `VideoFlags` 预留位（或在 `AccessUnit` 20 字节头中利用兼容标志位，推荐使用 `VideoFlags` 新增 `bt709_full: bool` 位——旧端收到时默认 `false` 即 BT.601 Studio，零协议破坏、零额外字节开销）。
4. **接收端 FFI + GPU Shader + CPU 回退（`nexdesk_ffi.h`、`preview.rs`、`gpu_preview.cpp`、`video_shader.h`、`native_pixels.rs`、`windows_decode.rs`）**：
   - `NexDeskRenderFrame` 与 `NexDeskD3D11RenderFrame` 增加 `uint32_t color_space;`（或在 `layout` / 新增字段中显式传入，同步更新 `nexdesk_ffi.h`、`preview.rs`、`gpu_preview.cpp`、`preview_texture.cpp`）；
   - `gpu_preview.cpp` 的 `Constants` 利用现有 `uint3 padding` 之一改为 `uint colorSpace; uint2 padding;`（不改变 cbuffer 大小与对齐！）；
   - `video_shader.h` 在 `sampleVideo()` 中按 `colorSpace` 精确计算：
     - `colorSpace == 1`（**BT.709 Full Range 0–255**）：
       ```hlsl
       float l = y;
       float2 c = cbcr - (128.0 / 255.0);
       return saturate(l + float3(1.5748 * c.y, -0.187324 * c.x - 0.468124 * c.y, 1.8556 * c.x));
       ```
     - `colorSpace == 0`（**BT.601 Studio 16–235**）：保持现有公式不变。
   - `native_pixels.rs`（CPU fallback 的 `nv12_to_rgba`）同步支持 `bt709_full` 转换，确保 GPU 不可用时颜色依然完全一致。
   - `gpu_preview_test.cpp` 与 `mf_decode_test.cpp` 补充 BT.709 Full Range 端到端色准校验（纯黑 `0,0,0`、纯白 `255,255,255`、纯红/绿/蓝误差 ≤ ±2）。

### 3.4 兼容旧目录服务的 `PairingScope::Legacy` 密钥派生（`crates/nexdesk-session/src/pairing.rs`）

- 移除 `pairing.rs:323` 的 `(scope != PairingScope::Legacy)` 限制，允许已完成完整 OPAQUE 双向认证的 `Legacy` 作用域同样派生 `NativeSessionKey`（保持 `HKDF-SHA256` + `scope.context()` + `b"nexdesk/nmp/v1/master"` + `id` 严格域分离），补充单测验证。

---

## 4. Step 3.2 详细技术规格：Windows 真彩 `YUV 4:4:4` 硬件零拷贝管线 + 像素对齐体验

### 4.1 架构决策：为什么用动态加载 NVENC / NVDEC（而非 Media Foundation 4:4:4）？

- 微软 Media Foundation 的 H.264/HEVC MFT 在 Windows 上**普遍只支持 4:2:0（NV12）输入/输出**，无法稳定开启 4:4:4；
- 商业顶级方案（ToDesk 专业版、Parsec、Moonlight/Sunshine）在 Windows 上实现硬件 `YUV 4:4:4` 的标准路线是：
  - **编码端**：动态加载驱动自带的 **`nvEncodeAPI64.dll`**（NVIDIA 全系 Maxwell/Pascal/Turing/Ampere/Ada/Blackwell 显卡驱动均内置，**无需安装 CUDA Toolkit，无需静态链接闭源 SDK**），输入 D3D11 纹理，直接输出 **HEVC 4:4:4 (`NV_ENC_BUFFER_FORMAT_AYUV` 或 `YUV444`)** / **H.264 High 4:4:4 Predictive**，并开启：
    - `NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY`（零 B 帧、零前瞻、单帧即出）；
    - `NV_ENC_PARAMS_RC_VBR` + `maxBitRate = 2× averageBitRate` + `enableMaxQP`（≤26）；
    - `enableAQ = 1`（空间自适应量化，自动为文字边缘和细线倾斜码率，效果极佳！）；
    - `chromaFormatIDC = 3`（4:4:4）+ `videoFullRangeFlag = 1` + `colourMatrix = 1`（BT.709 Full Range）。
  - **解码端**：动态加载驱动自带的 **`nvcuda.dll` + `nvcuvid.dll`**（同样由 NVIDIA 显卡驱动内置，无需安装 CUDA Toolkit！），支持 **HEVC 4:4:4 硬件解码**（Turing RTX 20 / Ampere RTX 30 / Ada RTX 40 / Blackwell RTX 50 均原生支持 HEVC 4:4:4 硬解！），通过 **CUDA ↔ D3D11 Interop**（`cuGraphicsD3D11RegisterResource` + `cuMemcpy2DAsync` 设备内显存拷贝到 3 个 `R8_UNORM` 或 `AYUV` 纹理，**全程在 GPU 显存内完成、0 次 CPU 拷贝**）直接交给 `gpu_preview.cpp` 渲染！
  - **优雅降级（100% 兼容非 NVIDIA 显卡）**：
    - 在 AMD / Intel 显卡、或较老不支持 HEVC 4:4:4 硬解的显卡上，运行时能力探测自动返回 `chroma_444 = false`，**零报错平滑回退到 Step 3.1 的 `4:2:0 + BT.709 Full Range + Peak-Constrained VBR + 静态无损帧`**，保证任何机器都能稳定运行。

### 4.2 色彩转换与 4:4:4 GPU 着色器（零 CPU 开销）

1. **编码端 BGRA → 4:4:4（GPU Compute / Pixel Shader）**：
   - 在 `native/windows/capture_surface.cpp`（或新增 `native/windows/nvenc_444.cpp`）中，用一段 ~30 行的 D3D11 Pixel/Compute Shader 将采集到的 `DXGI_FORMAT_B8G8R8A8_UNORM` 直接在 GPU 上转换为 `DXGI_FORMAT_AYUV`（单纹理 4:4:4，打包 `V, U, Y, A`，采用精确 **BT.709 Full Range** 矩阵）或 3 平面 `R8_UNORM`（Y/U/V）送入 NVENC `NvEncRegisterResource(NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX)`，全程零拷贝、耗时 < 0.15 ms。
2. **解码端 4:4:4 → BGRA 零拷贝渲染（`apps/desktop/windows/runner/gpu_preview.cpp` + `video_shader.h`）**：
   - `NexDeskD3D11RenderFrame` 新增字段或支持 `pixel_format`：
     - `0` = `NV12`（现有 `Texture2DArray` 切片直通，4:2:0）
     - `1` = `AYUV`（单张 `DXGI_FORMAT_AYUV` 4:4:4 纹理，按 `DXGI_FORMAT_R8G8B8A8_UNORM` 创建 1 个 SRV，`sample.b = Y, sample.g = U, sample.r = V`）或 3-plane `I444` D3D11 纹理（Y/U/V 三个 `R8_UNORM` 纹理指针直绑 `t0/t1/t2`，复用 `video_shader.h` 已有的 `layout == 3`！）。
   - `video_shader.h` 结合 Step 3.1 的 `colorSpace == 1`（BT.709 Full Range），单次 Draw Call 完成 **4:4:4 YUV → RGB + Catmull-Rom 缩放 + 可选 CAS 锐化**，直接输出共享 BGRA 表面给 Flutter！

### 4.3 能力协商、协议标志与 UI/诊断闭环

1. **能力协商（`crates/nexdesk-session/src/transport.rs`、`native_ice.rs`）**：
   - 在 `NativeCandidates` 中增加可选字段（向后兼容旧版 JSON）：
     ```rust
     #[serde(default, skip_serializing_if = "std::ops::Not::not")]
     pub chroma_444: bool,
     ```
   - 仅当**主控端探测到 4:4:4 硬件解码可用**且**被控端探测到 4:4:4 硬件编码可用**且用户未关闭真彩模式时，双方协商启用 `chroma_444 = true`（首选 `hevc` 4:4:4）。
   - 若运行中 4:4:4 编解码器初始化或首帧失败，复用 Step 2.4 的回退通道安全降级到 4:2:0（`BT.709 Full`）而不中断会话。
2. **传输帧标志（`crates/nexdesk-transport/src/video.rs`）**：
   - `VideoFlags` 携带 `chroma_444: bool` 与 `bt709_full: bool`，接收端据此无歧义打开对应解码器与 Shader 色域。
3. **前端设置与诊断可视化（`apps/desktop`）**：
   - 在画质菜单/设置中提供「**真彩 4:4:4**」开关（默认在「高清/超清/原画/自动」开启，在「流畅」模式关闭以省流）；
   - 顶部 HUD 与「连接与媒体统计」清晰展示：
     - 编码格式：`HEVC 4:4:4 硬编` / `H.264 High 硬编`
     - 色彩空间：`BT.709 全色域` / `BT.601 标准`
     - 渲染：`GPU 纹理直出`
   - 当窗口处于非 1:1 缩放（如 93.4% 重采样）时，在缩放/比例菜单中提供一键「**1:1 原始像素**」切换，消除非整数倍缩放带来的文字发软。

---

## 5. 验收标准与实机对比基准（RTX 3060 1080p@60/100Hz）

### Step 3.1 验收门槛
1. **滚动零模糊验证**：在原生测试中构造「60 帧静止 → 30 帧全屏高对比度小字每帧平移 48px 模拟快速滚动」序列，对比改造前 CBR vs 改造后 Peak-Constrained VBR + MaxQP：
   - 滚动期间每帧 PSNR / 边缘清晰度无断崖下跌，单帧编码延迟 P95 ≤ 4 ms；
   - 拥塞控制单测验证：静止低 `rx_bps`（1 Mbps）后发生短暂微突发，`target_bps` 不会被砍到 1 Mbps。
2. **色彩精度验证**：`gpu_preview_test.exe` + `mf_decode_test.exe` 验证 BT.709 Full Range 下纯黑/纯白/红/绿/蓝端到端 RGB 误差 ≤ ±2（对比改造前 BT.601 Studio）。
3. **兼容回归**：默认 feature、`--no-default-features`、`cargo fmt`、`nexdesk-transport`、`nexdesk-session`、`desktop_transport` 与 Flutter 诊断测试全绿。

### Step 3.2 验收门槛
1. **RTX 3060 真彩 4:4:4 零拷贝原生测试**：新增 `native/windows/nvenc_444_test.cpp`（无 NV 卡时优雅跳过），验证：
   - D3D11 BGRA → GPU Shader → NVENC HEVC 4:4:4（BT.709 Full）→ NVDEC 4:4:4 硬解 → D3D11 零拷贝 → `gpu_preview` 全链路跑通；
   - **1px 红底白字 / 黑底红字 / ClearType 彩色细线**的色度边缘误差显著优于 4:2:0（接近无损），且编码 + 解码 + 渲染总耗时 P50 ≤ 6 ms；
   - 动态加载机制验证：不引入任何编译期 CUDA/NVENC 静态库依赖，无 `nvEncodeAPI64.dll` / `nvcuvid.dll` 时干净回退 MF 4:2:0。
2. **端到端协商与 UI 测试**：验证双端 4:4:4 协商成功时 HUD 显示 `HEVC 4:4:4 硬编 · BT.709 全色域 · GPU 纹理直出`，单端不支持时自动回退 4:2:0 且零报错。
