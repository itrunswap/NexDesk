# Twinsill 审计复核遗留与回归整改清单

> 本文档面向后续自动化/人工整改（如 Codex），按优先级完整列出**本次修复新引入的回归/兼容问题**以及**复核发现的遗漏未修项**。每项均包含精确文件路径与行号、问题描述、根因分析、具体整改方案与验收标准。

---

## 一、本次修复新引入的回归与兼容风险（优先修复）

### [REG-01] [P1] `open_route` 存在无限流设备 ID 枚举漏洞

- **位置**：`apps/signaling/src/main.rs:556-569`
- **问题描述**：
  在 `open_route()` 中，`live.devices.get(&device).ok_or(StatusCode::NOT_FOUND)?`（L556-560）被放在了 `admit_lookup(&mut live.opens, source, &device, now)?`（L569）之前。
- **为什么会出现**：
  本次拆分 `live.opens` 与 `live.presence_queries` 限流时，为了避免不存在的设备占用限流配额，将 `admit_lookup` 下移到了设备查表之后。但这样导致未认证客户端向 `POST /api/v1/devices/{device}/session` 发起任意 9 位数字枚举时：离线设备直接返回 `404` 且完全不计入任何限流窗口，在线设备返回 `200` 或 `429`，等价于提供了一条无限速的在线设备探测 Oracle（`presence` 在 L599 则是先限流后查表）。
- **整改方案**：
  1. 在 `open_route()` 查表 `live.devices.get(&device)` **之前**先执行按 `source`（源 IP）与全局的速率限制；
  2. 为防止未认证者通过指定目标 `device` 锁死他人设备，可将 `admit_lookup` 拆分为两层：查表前执行 `source` 级别 + 全局级别限流；查表确认设备在线后再执行 `(source, device)` 级别与路由并发配额校验。
- **验收标准**：
  - 新增单元测试：同一源 IP 连续请求大量离线 `DeviceId` 的 `POST /api/v1/devices/{id}/session`，超过阈值后必须返回 `429 Too Many Requests` 而非无限返回 `404`。

---

### [REG-02] [P1] `ControllerProof` v2 仅单向兼容（新主控连旧被控直接报 `400`）

- **位置**：`crates/nexdesk-session/src/controller.rs:28-35, 50-61, 82-127`；`crates/nexdesk-session/src/lan.rs`
- **问题描述**：
  旧版主控端（不带 `version` 字段）连接新版被控端时，新版被控端将 `version: None` 视为 `Ok(None)` 并平滑降级为交互审批。但当**新版主控端**（已生成 `ControllerKey`）连接**旧版被控端**（v0.1.10 及以前）时，新主控无条件在 `ControllerProof` 中序列化 `"version": 2`。由于旧被控端的 `ControllerProof` 定义带有 `#[serde(deny_unknown_fields)]` 且无 `version` 字段，旧被控端会直接反序列化失败并返回 `400 Bad Request`，导致新客户端无法连接旧主机。
- **为什么会出现**：
  `ControllerProof` 升级到 v2（加入 `HostIdentity` 和 OPAQUE `session_key` 通道绑定）时只处理了服务端向后兼容旧客户端，未在握手前期协商或探测对端是否支持 v2 证明。
- **整改方案**（二选一，推荐方案 A）：
  - **方案 A（推荐，向后兼容）**：在 `LoginChallenge` 中增加可选字段 `#[serde(default, skip_serializing_if = "Option::is_none")] pub proof_version: Option<u8>`（新主机返回 `Some(2)`，旧主机不返回即 `None`）。新主控仅在 `challenge.proof_version == Some(2)` 时附带 v2 `ControllerProof`；当对端为旧主机（`None`）时省略 `controller_proof`（走交互审批），避免触发旧主机 `400` 拒绝。
  - **方案 B**：若明确不兼容旧主机，则需在 `docs/architecture.md` 和发行说明中明确标注破坏性升级，并考虑在 `lan.rs` 收到 `400` 时给出明确的版本不兼容错误码。
- **验收标准**：
  - 单元测试覆盖：新主控收到无 `proof_version` 的旧版 `LoginChallenge` 时，生成的 `DesktopOffer.controller_proof` 为 `None`（不触发旧版 `deny_unknown_fields`）；收到 `proof_version: Some(2)` 时正常签发并验证通过 v2 `ControllerProof`。

---

### [REG-03] [P2] `shell.rs` 退出时仍等待 8 秒背压发送，拖慢会话销毁 2 秒

- **位置**：`apps/agent/src/shell.rs:38-45, 85-99`；`apps/agent/src/desktop_session.rs:344-346`
- **问题描述**：
  当 `stopped` 已触发（会话结束/撤销）或输出通道因背压/断连退出主循环后，`shell.rs:43`（`Reply::Unavailable`）和 `shell.rs:88`（`Reply::Ended`）仍无条件调用 `send(&pipe, ...).await`，而 `send()` 内部使用带 **8 秒超时** 的 `pipe.send_wait(&packet)`。
- **为什么会出现**：
  本次修复将 `send()` 从非阻塞 `pipe.send()` 改为了异步背压 `pipe.send_wait()`，但未区分“正常输出流”与“终止通知帧”。当对端已断连或 SCTP 发送队列已满时，`send()` 会阻塞直到被 `desktop_session.rs:344-346` 的 2 秒 `timeout` 强杀，导致每次带 Shell 的会话关闭稳定卡顿 2 秒。
- **整改方案**：
  1. 在 `shell.rs:43` 与 `shell.rs:88` 发送终止通知前先检查 `if !*stopped.borrow()`；
  2. 对 `Reply::Unavailable` 与 `Reply::Ended` 等终止通知，改用非阻塞 `pipe.send(&packet)`（或极短超时如 `200ms`，且 `select!` 监听 `stopped.changed()`），且仅在成功发送 `Reply::Ended` 时再 `sleep(50ms)`。
- **验收标准**：
  - 当 `stopped` 触发或管道背压满载时，`serve()` 能在 `< 100ms` 内完成退出，不触发 `desktop_session.rs:344` 的 2 秒超时。

---

## 二、遗漏未修复的 P0 / P1 问题

### [P0-01] `nexdesk-signaling backup` 命令 100% 必然失败

- **位置**：`apps/signaling/src/store.rs:112-129`
- **问题描述**：
  `Registry::backup()` 先调用 `std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;`（L120-123）创建目标文件，随后立刻执行 `database.execute("VACUUM main INTO ?1", [path])`（L124）。
- **为什么会出现**：
  作者本意是防止覆盖已有备份文件，因此先用 `create_new(true)` 占位；但 SQLite 的 `VACUUM INTO` 明确规定目标路径**不得已存在**（哪怕是 0 字节空文件也会返回 `SQLITE_ERROR: output file already exists`），随后错误分支又把刚创建的文件删掉，导致 `backup` 命令每次必然失败。同时 `apps/signaling` 目前没有任何单元测试覆盖此函数。
- **整改方案**：
  1. 移除 L120-123 的 `OpenOptions::create_new` 预创建逻辑；
  2. 改为先检查 `if to.exists() { return Err(io::Error::new(io::ErrorKind::AlreadyExists, ...).into()); }`（或在目标同目录生成随机临时路径执行 `VACUUM main INTO`，成功后用硬链接/不覆盖方式提交，确保原子性且不覆盖已有文件）；
  3. 同步确保父目录存在或返回清晰错误。
- **验收标准**：
  - 在 `apps/signaling` 中新增单元测试：对真实临时 SQLite 数据库调用 `Registry::backup(&dest)` 断言成功，且备份出的数据库可正常打开并包含已注册设备数据；对已存在的 `dest` 再次调用应返回 `AlreadyExists` 且不破坏原文件。

---

### [P1-01] `DesktopState` 硬编码 `4096×4096` 上限，拒绝 5K / 6K / 8K 及超宽屏

- **位置**：`crates/nexdesk-session/src/control.rs:166-177`；`apps/agent/src/desktop_session.rs:534-535`
- **问题描述**：
  `DesktopState::valid()` 强制要求 `self.width <= 4096 && self.height <= 4096`，被控端 `desktop_session.rs:534-535` 也将尺寸 clamp 到 `4096`。
- **为什么会出现**：
  早期以 4K（3840×2160）作为上限假设，未考虑 5K（5120×2880，如 Apple Studio Display / iMac 5K）、6K（6016×3384，Pro Display XDR）、双屏拼接超宽屏（5120×1440 / 7680×2160）及 8K（7680×4320）显示器。超过 4096 的状态帧会被 `ControlMessage::unpack` 静默丢弃。
- **整改方案**：
  1. 在 `nexdesk-session/src/control.rs` 定义共享常量（如 `pub const MAX_DESKTOP_DIMENSION: u32 = 16_384;`），将 `DesktopState::valid()` 的宽高上限提升至 `16_384`；
  2. 同步更新 `apps/agent/src/desktop_session.rs:534-535` 使用同一常量（避免硬编码魔数重复）；
  3. 检查前端/FFI/Web 端是否有同步的 `4096` 硬编码限制（如有则一并放宽）。
- **验收标准**：
  - 单元测试验证 `5120×2880`、`6016×3384`、`7680×4320` 的 `DesktopState` 能正常通过 `pack`/`unpack` 与 `valid()`；超过 `16384` 仍被拒绝。

---

### [P1-02] `apps/cli/src/render.rs` 零尺寸帧导致除零或整数下溢 Panic

- **位置**：`apps/cli/src/render.rs:97, 139-146`
- **问题描述**：
  `Viewport::layout()`（L97）直接除以 `f64::from(height)`，`Layout::rgb()`（L141）直接计算 `frame.height - 1` 和 `frame.width - 1`，且未校验 `frame.rgba.len() >= width * height * 4`。
- **为什么会出现**：
  仅优化了 `sixel()` 的内存分配，未在渲染入口对异常或未初始化帧（`width == 0 || height == 0` 或缓冲长度不匹配）做前置守卫。
- **整改方案**：
  1. 在 `Viewport::layout()` 入口增加 `if width == 0 || height == 0 || cols == 0 || rows == 0 { return None; }`（或提前在 `Renderer::draw` 拦截空帧直接 `return Ok(())`）；
  2. 在 `Layout::rgb()` 中使用 `frame.width.checked_sub(1)` / `frame.height.checked_sub(1)` 并校验 `frame.rgba.len() >= (frame.width as usize).saturating_mul(frame.height as usize).saturating_mul(4)`，不合法时返回默认黑色 `(0, 0, 0)` 而非 panic。
- **验收标准**：
  - 新增单元测试：向 `Ansi` / `Kitty` / `Sixel` 传入 `0×0`、`0×100`、`100×0` 以及截断的 `rgba` 切片，均不 panic。

---

### [P1-03] 信令服务器仍存在未认证 TURN 凭据签发与 `RouteState::Starting` 缺少 RAII 清理

- **位置**：`apps/signaling/src/main.rs:171-184, 571, 689-734`
- **问题描述**：
  1. **未认证 TURN 凭据签发**：`open_route()`（L571）在客户端完成任何 OPAQUE 认证之前就签发有效期 1 小时的 HMAC-SHA1 TURN 凭据。只要知道任一在线 `DeviceId`（或无 `NEXDESK_ENROLLMENT_KEY` 时自行注册），即可领取 1 小时 TURN 转发权限。
  2. **`Starting` 状态路由缺少 RAII Guard**：`forward()` 在 L689-692 将路由置为 `RouteState::Starting` 后 `await` 主机回复（L720）。若 HTTP 客户端中途断开，Axum 取消 Future，L725-734 的清理代码不会执行，路由会占住 `MAX_SOURCE_DEVICE_ROUTES` / `MAX_DEVICE_ROUTES` 配额长达 10 秒。
- **为什么会出现**：
  本次虽把 `Starting` TTL 缩短到 10s，但未用 Rust `Drop` 守卫自动回滚；TURN 凭据仍沿用建路由即下发的早期流程。
- **整改方案**：
  1. 为 `forward()` 引入轻量 RAII `struct RouteGuard { service: Arc<Service>, route_id: String, active: bool }`：在 `step == "start"` 将路由置为 `Starting` 时创建，仅在成功转入 `Ready` 后将 `active = false`；`Drop` 时若 `active == true` 则从 `live.routes` 中移除该路由（仅当仍处于 `Starting` 状态）。
  2. 缩短未认证阶段下发的 TURN 凭据 TTL（例如从 `3600s` 降至 `600s`，与 `turnserver.conf` 的 `max-allocate-lifetime=600` 对齐），或将主控端 `ice` 凭据延后到 `pair/finish` 阶段随主机认证结果一同返回（注意兼容现有 Web/原生客户端接口，若保持协议不变则先缩短 TTL 并加强 per-source 配额）。
- **验收标准**：
  - 新增测试：在 `forward("start")` 等待主机回复期间 drop Future，验证该 `route_id` 被立即从 `live.routes` 中清除。

---

### [P1-04] `nexdesk-store` 缺少 WAL 模式、吞掉凭据库错误、未过滤过期可信设备

- **位置**：`crates/nexdesk-store/src/lib.rs:132-196, 288-290`；`crates/nexdesk-store/src/trusted.rs:107-111`
- **问题描述**：
  1. `Store::open_at()` 未开启 `PRAGMA journal_mode = WAL;`，多进程（Flutter 主进程 + `nexdesk-agent` 子进程）并发读写仍容易触发锁竞争；
  2. `Store::remembered()`（`lib.rs:288-290`）用 `let Ok(secret) = read_secret(...) else { return Ok(None); };` 静默吞掉了 OS Keyring 访问错误（而同类接口 `Store::directory_code()` 在 `directory.rs:62` 是正常向上返回 `Err` 的）；
  3. `Store::trusted_devices()`（`trusted.rs:107-111`）查询语句缺少 `WHERE expires_at > unixepoch()`，导致已过期的受信任设备仍展示在 UI 列表中，直到下次调用 `trust_controller()` 才被清理。
- **为什么会出现**：
  本次只修复了 SQLite 写锁跨 Keyring/Argon2 持有的问题（改用 `credentials.lock` 文件锁），遗漏了这 3 处存储一致性细节。
- **整改方案**：
  1. 在 `Store::open_at()` 中紧随 `busy_timeout` 后执行 `db.pragma_update(None, "journal_mode", "WAL")?;` 和 `db.pragma_update(None, "synchronous", "NORMAL")?;`；
  2. 将 `Store::remembered()` 改为返回 `read_secret(...)?`（仅当 `keyring::Error::NoEntry` 时返回 `Ok(None)`，与 `directory_code()` 保持一致，并确认调用方正确处理错误提示）；
  3. 在 `trusted_devices()` 的 SQL 查询中补充 `WHERE expires_at > unixepoch()`。
- **验收标准**：
  - 单元测试验证：`Store::open_at` 后 `PRAGMA journal_mode` 为 `wal`；插入一条 `expires_at <= unixepoch()` 的记录后 `trusted_devices()` 不返回该记录。

---

### [P1-05] Flutter 重连丢失已存密码状态 & 静默吞掉 `nexdesk-agent` `stderr`

- **位置**：
  - `apps/desktop/lib/lan/session_screen.dart:111`
  - `apps/desktop/lib/lan/host_controller.dart:655, 700`
- **问题描述**：
  1. `session_screen.dart:111` 执行 `_canUseSaved = password.remember;`：若用户本次使用**已保存密码**重连（`password.stored == true && password.remember == false`），会把 `_canUseSaved` 误覆盖为 `false`，导致下次再重连时“使用已保存密码”选项消失；反之，若用户输入新密码勾选 `remember: true` 但连接失败，`_canUseSaved` 在凭据落库前就被提前置为 `true`。
  2. `host_controller.dart:655` 用 `process.stderr.drain<void>().catchError(...)` 丢弃了被控子进程所有 `stderr` 输出，L700 的 `onError: (Object _) {}` 静默忽略了 `stdout` 流错误，导致 `nexdesk-agent` 崩溃/panic/启动异常时前端毫无诊断线索。
- **为什么会出现**：
  状态更新时机和字段语义混淆（把“本次是否勾选记住”当成了“本地是否存在已保存凭据”）；子进程 stderr 为防管道写满采用了 `drain()` 但未收集尾部诊断信息。
- **整改方案**：
  1. `session_screen.dart`：将 `_canUseSaved` 的更新改为仅在**连接成功**（状态进入 `STREAMING`）或显式忘记凭据后更新：`if (password.remember) _canUseSaved = true;`（使用已存密码或临时手动密码连接不应清除已有 `_canUseSaved`）；
  2. `host_controller.dart`：将 `process.stderr` 改为按行读取并保留最近 N 行（如 20 行，做长度上限与脱敏，不含密码）到环形缓冲；在子进程非 0 退出或 `stdout` 出现 `onError` 时，将最后一行可读摘要上报给诊断状态或拒绝挂起的 `_settings` completer。
- **验收标准**：
  - Flutter 单元测试覆盖：使用 `stored: true, remember: false` 重连后 `_canUseSaved` 仍为 `true`；子进程向 stderr 写入错误并异常退出时，`HostController` 能暴露错误状态且不会挂死 pending completer。

---

### [P1-06] Web 端全屏按钮文案不同步 & `Ctrl+Wheel` 无法传给远端

- **位置**：`apps/web/src/main.tsx:660`；`apps/web/src/surface.tsx:259`
- **问题描述**：
  1. `main.tsx:660` 在 JSX render 中直接读取 `document.fullscreenElement`，没有订阅 `fullscreenchange` 事件。用户按 `Esc` 退出全屏后组件不重渲染，按钮一直停留在 `"退出全屏"`。
  2. `surface.tsx:259` 遇到 `event.ctrlKey` 直接 `return`，导致在远程桌面内使用 `Ctrl+滚轮`（如缩放 IDE 字体/浏览器/设计图）被本地浏览器拦截缩放页面，无法转发给远端主机。
- **为什么会出现**：
  全屏状态未纳入 React state；滚轮事件未对 `ctrlKey` 场景调用 `preventDefault()` 并转发。
- **整改方案**：
  1. `main.tsx`：新增 `const [fullscreen, setFullscreen] = useState(false)`，在 `useEffect` 中监听 `document.addEventListener("fullscreenchange", ...)` 同步 `Boolean(document.fullscreenElement)`；
  2. `surface.tsx`：当处于远控激活态且非触控板双指捏合手势时（或按配置），在 `wheel` 处理中调用 `event.preventDefault()` 并将滚轮事件转发给远端（注意浏览器中 `wheel` 监听需 `{ passive: false }` 才能阻止页面缩放）。
- **验收标准**：
  - 触发 `fullscreenchange` 事件后按钮文案即时切换；`npm run lint` 与 `npm run build` 通过。

---

## 三、P2 遗漏项（防御深度、并发阻塞、边缘兼容与 CI 补齐）

### [P2-01] Tokio 异步工作线程中仍存在阻塞系统调用

- **位置**：
  - `apps/agent/src/collaboration.rs:38, 45, 91-93, 98, 102-106, 116, 121`（`Resolution::{modes, apply, confirm, rollback, tick, restore}` 及 `desktop.text`）
  - `apps/agent/src/desktop_session.rs:111, 125, 347`（`NativeInput::open`、`monitor_for_capture`、`Resolution::drop`）
  - `apps/agent/src/shell.rs:66`（`process.resize(size)`）
- **根因**：显示模式切换（`ChangeDisplaySettingsExW` / `CGDisplaySetDisplayMode` / XRandR）、显示器枚举与 `ResizePseudoConsole` 均为同步阻塞 OS 调用，在 Tokio worker 线程直接执行会阻塞同线程心跳与信令任务（违背 `docs/engineering-standards.md:18`）。
- **整改方案**：将 `monitor_for_capture`、`Resolution` 的显示枚举/切换/回滚（含 `drop`）、`NativeInput::open` 和 `pty.resize` 移至 `tokio::task::spawn_blocking`（注意 `Resolution` 跨线程所有权可用 `Arc<Mutex<...>>` 或专属阻塞线程消息队列）。

---

### [P2-02] OPAQUE `CONTEXT` 尚未做跨模式/协议版本域分离

- **位置**：`crates/nexdesk-session/src/pairing.rs:20, 358, 385-437`
- **根因**：M1/M2/M3/Directory 共用同一硬编码常量 `CONTEXT = b"nexdesk/lan/opaque/v1"`。虽然 Agent 侧已通过 `LoginRoute` 防止同一挑战跨路由提交，但密码学层面上不同模式派生的 `SignalKey` 仍未绑定模式标签。
- **整改方案**：在不破坏现有已保存 `ServerSetup` 的前提下，将模式/路由标签（如 `b"m2"` / `b"m3"` / `b"directory"`）混入 `SignalKey` 的 HKDF `info` 或 ChaCha20-Poly1305 AEAD 的 `AAD` 中（注意：修改前需同步评估与旧客户端及 `apps/web/wasm` 的版本兼容策略，建议随下一次协议次版本一起启用）。

---

### [P2-03] `apps/agent/src/file_service.rs` 编码前漏查 `shutdown` & `nexdesk-files` `hard_link`/TOCTOU

- **位置**：
  - `apps/agent/src/file_service.rs:58`
  - `crates/nexdesk-files/src/transfer.rs:188-211`
- **根因与整改**：
  1. `file_service.rs:58` 补充 `|| self.shutdown.has_changed().unwrap_or(true)`，与 L24/L45/L71 保持一致，避免关机时多余编码。
  2. `transfer.rs:201` 的 `Conflict::KeepBoth` / `Conflict::Skip` 依赖 `parent.hard_link(...)`，在 FAT32/exFAT/SMB 等不支持硬链接的文件系统上会失败。建议在 `hard_link` 返回 `ErrorKind::Unsupported` 时提供安全的受控回退策略（检查目标不存在后 `rename`）或在错误类型中明确区分不支持的文件系统。

---

### [P2-04] 认证令牌摘要比对未使用常量时间比较

- **位置**：`apps/agent/src/desktop_host.rs:300`；`apps/agent/src/server.rs:534`
- **根因与整改**：`resume.digest != token_digest(token)` 与 `sha256(&supplied) != *expected` 使用普通 `!=`，建议替换为已引入的 `ring::constant_time::verify_slices_are_equal(...).is_err()`。

---

### [P2-05] Unix 远程 Shell `setsid()` 进程树逃逸

- **位置**：`apps/agent/src/shell_unix.rs:37-49`
- **根因与整改**：`ProcessScope::terminate()` 仅终止 `-self.0` 及 `getsid(pid) == self.0` 的进程，远端执行 `setsid` / `nohup` 会脱离会话 ID 逃逸。在 Linux 上可评估为子进程设置 `PR_SET_PDEATHSIG` 或借助子进程监控/cgroup 回收；至少应在 `docs/architecture.md` 和 `docs/m4-m5.md` 中明确记录 Unix/macOS 下的已知边界限制。

---

### [P2-06] Windows MF H.264 两个小边界问题

- **位置**：`native/windows/mf_h264.cpp:210-217`；`crates/nexdesk-media/src/windows_h264.rs:75-108`
- **根因与整改**：
  1. `mf_h264.cpp:215` 在 `MF_E_TRANSFORM_STREAM_CHANGE` 后直接重调用手建的 `SetType(true)`，部分硬件 MFT 要求先 `GetOutputAvailableType(output_id_, 0, &type)` 再 `SetOutputType`；建议先尝试 `GetOutputAvailableType`，失败再回退 `SetType(true)`。
  2. `windows_h264.rs:75-108` 在 4 次重试均 `consumed == false` 丢弃当前帧时，先前消费的 `force_keyframe` 标志会丢失；建议在 `!consumed && force_keyframe` 时把关键帧请求写回 `source`（或保留到本地 `pending_keyframe` 标志直到真正送入编码器）。

---

### [P2-07] CI 检查脚本两处小遗漏

- **位置**：`.github/workflows/checks.yml:43, 50-74`
- **根因与整改**：
  1. `checks.yml:43` 的 `dart format --output=none --set-exit-if-changed lib test` 遗漏了 `test_support` 目录（与 `docs/engineering-standards.md:59` 保持一致，改为 `lib test test_support`）；
  2. `checks.yml` 的 `web` job（或新增轻量 job）补充 `extensions/pi` 的 `npm ci && npm run check`，防止 Pi 扩展 TypeScript 类型回归。

---

## 四、整改后统一验证清单

完成上述整改后，请按顺序执行以下验证：

```bash
# 1. Rust 格式、Clippy 与单元测试（重点包含新增的 signaling backup / rate-limit / control 5K / render 0-dim / store WAL 测试）
cargo fmt --all -- --check
cargo clippy --release --workspace --exclude nexdesk-browser-core --all-targets --locked -- -D warnings
cargo test --release --workspace --exclude nexdesk-browser-core --locked

# 2. 若修改了 crates/nexdesk-session，必须重新构建 WebAssembly 并检查 Web 端
bash tools/m4/build-web.sh
cd apps/web && npm run lint && npm run format && npm run build

# 3. Pi 扩展类型检查
cd extensions/pi && npm run check

# 4. Flutter 桌面端检查
cd apps/desktop
dart format --output=none --set-exit-if-changed lib test test_support
flutter analyze --no-pub
flutter test --no-pub
```
