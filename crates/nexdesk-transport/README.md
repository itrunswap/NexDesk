# NexDesk Media Protocol v1

本 crate 实现 [Step 2.1](../../docs/step2-native-transport-plan.md) 的 UDP 传输。调用方完成设备认证后，将 32 字节传输专用会话主密钥、双方约定的会话 ID、角色及可达 UDP 地址交给 `Endpoint::connect`。每次建立或恢复会话都使用新的密钥材料。调用方通过 `subscribe_stats` 接收目标码率变化，通过 `recv_keyframe_request` 响应关键帧请求。视频和音频载荷由调用方编码，可靠流按序收发有界的二进制记录。

## 线格式

- 包头是版本、包类型、标志、会话 ID、包序号，共 16 字节。包头作为 AEAD 附加数据。正文以 4 字节单调微秒计数开始，尾部是 16 字节鉴别标签。
- HKDF-SHA256 使用 `nexdesk/nmp/v1` 作为盐。两组 info 分别由 `host-to-controller`、`controller-to-host` 与 4 字节大端会话 ID 拼接而成。各扩展 36 字节，前 32 字节作为 AEAD 密钥，后 4 字节作为 Nonce 前缀。
- 以下字段采用大端字节序。视频分片使用方案定义的 16 字节子头，分片统一为 1160 字节，最后一个原始分片用零填充。单帧原始数据最多 2,088,000 字节，同时满足 1800 片和 2 MiB 两条约束。视频报文为 1212 字节。路径实际 MTU 由部署环境决定。

| 包类型 | 时间戳之后的正文 |
|---|---|
| HandshakePing / HandshakePong | Ping 正文为空。Pong 回显 Ping 的 4 字节时间戳 |
| InputUnreliable | 8 字节逻辑输入序号及输入数据。冗余副本共用逻辑序号，各自使用独立的 AEAD 包序号 |
| ReliableStream | 1 字节流 ID、4 字节记录序号及记录本体。流 ID 0–3 依次为键鼠控制、协作、文件、终端 |
| ControlFeedback | 重复的 TLV。1 字节类型、2 字节正文长度、正文 |
| AudioFrame | 一条由上层编码的音频帧 |
| VideoData / VideoFec | 视频子头及原始或校验分片。编码编号 1–3 依次为 H.264、HEVC、AV1。帧标志位 0、1 依次为关键帧和携带元数据 |

| 反馈类型 | TLV 正文 |
|---|---|
| 1 | 1 字节流 ID、4 字节累计确认序号、8 字节选择确认位图。位 0 对应累计确认后的第一条记录 |
| 2 | 4 字节帧 ID、2 字节原始分片数、缺片位图。每个字节从低位开始依序标记缺失分片 |
| 3 | 空正文，表示请求关键帧 |
| 4 | 最小 RTT 和平滑 RTT 各 4 字节，单向延迟梯度 2 字节有符号毫秒，丢包率 2 字节千分比，接收码率及 FEC 恢复分片数各 4 字节 |

## 本地验收

```sh
cargo fmt --all -- --check
cargo clippy --release -p nexdesk-transport --all-targets --locked -- -D warnings
cargo test --release -p nexdesk-transport --locked
cargo bench -p nexdesk-transport --bench udp_simulation --locked
```

UDP 代理在本机双向注入丢包和抖动。基准同时发送视频、输入和低优先级文件流，并分别记录 P0 入队至首次 UDP 发送的用时，以及输入提交至对端收件的用时。P0 分位数为当地直方图桶的上界。5% 丢包档向每个保留包独立加入 0–15 ms 抖动。

视频调度在大帧每 16 片插入微间隔，主动等待受 3 ms 总预算约束。实测速率、操作系统调度和更高优先级流量也会影响完整发包跨度，超出目标的次数计入 `video_send_budget_misses`。小于等于 64 KiB 的帧使用 0.5 ms 统计目标。
