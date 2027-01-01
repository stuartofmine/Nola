# RFC-002：Nola 公开发行版分布式中继与混合传输架构设计（Core 收敛修订版）

- **状态**：Draft（Core 收敛修订版）
- **基线兼容**：Nola 2.0.0（8-crate Rust 工作区，单一二进制 `nola`，SQLite `user_version = 2`）
- **关联文档**：[RFC-001：Nola Core 异构多端协同与编译验收运行时设计方案](rfc-001-heterogeneous-verify-runtime.md)
- **目标规模**：初期数千用户、数百并发连接、日均 50 GB 原始体量（经 P2P 混合分流、加密前压缩与 WebP 压图后，公网中继实耗降至数 GB/天）
- **基础设施底座**：Cloudflare Pages（`app.nola.top`）+ 3 台无状态独立中继（OCI 日本 × 2 + RackNerd 美国 × 1）+ Nola 内置 `nola-tailcat` P2P 数据面
- **新增服务器月成本**：`$0`

---

## 当前实现基线与演进边界

在落地本提案前，Nola 2.0.0 仓库中已具备以下跨网与异构协同底座，本 RFC 在此基础上做增量收敛，**不推翻现有四端契约与本地真相源模型**：

1. **`nola-tailcat` 可选 P2P 代理底座**：
   - Go 实现位于 `transport/tailcat/transport.go`（锁定上游 `tailcat` commit `e00cdde6ff78`，Go ≥ 1.27.2），桌面端 `crates/nola-app/src/web_server/tailcat.rs` 在启动前对其做 SHA-256 完整性校验；移动端具备可选 `gomobile` 绑定（`shared/apple/Protocol/NolaTailcatTransport.swift`、`apps/android/app/src/main/java/com/nola/data/remote/api/NolaTailcatTransport.kt`）。
   - 当前 `nola-tailcat` 的 Host 侧代理（`ServicePort = 5001` → `127.0.0.1:<web_port>`）强制校验非空 `AllowedClientKeys`（`nodekey:...`）白名单，且所有经由 `tailcat` 进入的请求必须通过 `--tailcat-ingress`（`localTrust: false`）执行正常令牌鉴权；在当前实现中，首次交换 `nodekey` 与授权仍依赖客户端可直达宿主机地址。
2. **异构验收运行时与 Worker 协议（RFC-001）**：
   - `crates/nola-app/src/verify_runtime.rs` 与 `crates/nola-app/src/cli/worker_cmd.rs` 已实现 8 位 SPAKE2 配对（`verify_runtime/pair_code.rs`）、Ed25519 挑战-响应、RFC 9180 HPKE 锁内存凭据委托（`verify_runtime/envelope.rs`）以及基于直连 HTTPS Pull（`/api/workers/*`）的任务租约与沙盒执行。
   - 当前尚未接入公网中继信令面，也尚未把 `nola-tailcat` 用于主控与远端 Worker 之间的 Git 快照/产物直连传输。
3. **本 RFC 的演进目标**：
   - 补齐**零配置公网穿透信令面**（3 台 Share-Nothing 无状态中继 + Cloudflare Pages 静态 PWA），让普通用户无需 VPN、无需公网 IP、无需账号即可扫码确认后经中继访问桌面宿主机，并让异构 Worker 在无直连私网条件下通过带外信令完成 `nola-tailcat` 的 `AllowClient` 握手与回退传输。
   - 所有会话阶段、实时流式状态、审批队列与控制面字段继续遵守 **Single Source of Truth in Rust Core**（`nola_engine::runtime` + `nola_app::runtime_state`），中继层仅作为端到端加密的传输管道。

---

## 一、设计目标与架构边界

### 1.1 核心目标

将 [RFC-001](rfc-001-heterogeneous-verify-runtime.md) 的私有网络方案升级为面向开源社区零配置公开发行的分布式混合传输架构：

- **普通用户零门槛**：桌面端执行命令或打开界面生成二维码，手机浏览器（或 Nola iOS/Android 客户端）扫码并核对邀请编号后确认连接，无需安装 VPN、无需注册账号、无需自购 VPS。
- **无单点高可用（Share-Nothing）且防脑裂**：3 台独立跨云中继互不耦合，任意 2 台宕机（含单一云商区域级故障）仍自动存活；桌面端三路并发空闲驻留，彻底消除跨网不对称丢包场景下的双端“各自连到不同中继”脑裂问题。
- **控制面与数据面物理分离**：轻量异步控制面走公网纯 Core NATS 中继（解决 NAT 穿透、弱网重连与状态快照追齐）；重型跨机 Git 快照与构建产物优先走内置 `nola-tailcat` P2P 直连（零中继流量），仅在 P2P 失败或 DERP 限速时按需懒上传至伴生加密 HTTP Blob 存储。
- **零知识与 100% 无状态多租户硬隔离**：`room_id` 直接绑定桌面端 Ed25519 公钥，Auth Callout 凭离线签名角色票据无状态签发最小权限 JWT（无需服务端数据库或 TOFU 缓存）；所有业务载荷与附件均在客户端加密前压缩并执行端到端加密（E2EE），中继节点不可读取源码、日志、审批或截图。
- **一套配置管三台**：3 台 VPS 运行完全一致的容器编排与配置文件，仅通过 2 行 `.env` 区分域名与公开参数。

### 1.2 明确不做的事（Non-Goals）

- **不启用 NATS JetStream / Object Store，也不组 Raft 集群**：
  - 两台主力节点同属 OCI 日本，同云相关性故障会直接打掉 2/3 法定多数派导致集群不可写；跨洋 R=3 复制亦会迅速打穿 RackNerd 的 1 TB 月流量配额。
  - NATS Object Store 底层分块主题为 `$O.<bucket>.C.<random_nuid>`，不含房间前缀，**无法通过 NATS Subject ACL 实现房间级读写隔离**，且 JetStream 内存/磁盘索引会挤压 `1C1G` 兜底机内存。因此中继层运行**纯无状态 Core NATS**，降级大文件由伴生 HTTP Blob 服务按房间鉴权托管。
- **不为开源社区自建公共 DERP**：避免高带宽账单、滥用风控与证书运维负担；`nola-tailcat` 初次打洞握手复用 Tailscale 公共 DERP，打通后切 P2P，极端弱网按需回退自有中继的加密 HTTP Blob。
- **不引入用户账号体系与中心数据库**：不维护注册登录、MySQL/Redis 或永久聊天记录，状态真相源（Source of Truth）常驻用户本地桌面端 `nola-store`（SQLite `user_version = 2`）。
- **不在 `app.nola.top` 另造第二套前端状态机**：`app.nola.top` 是现有 `apps/web/frontend` 的静态构建产物，仅通过新增 `RelayTransport` 适配器承载加密后的标准 V2 协议帧。
- **不将高出向单价公有云纳入中继流量面**：避开高额公网出向带宽费用（按 50 GB/天测算约 `$130–$180/月`）。

---

## 二、总体拓扑与职责分工

### 2.1 四平面分层拓扑

| 架构平面 | 组件与域名 | 宿主机 | 核心职责与流量特征 |
| --- | --- | --- | --- |
| **前端入口面** | 静态 PWA（`app.nola.top`） | Cloudflare Pages（免费） | 托管 `apps/web/frontend` 静态单页应用，消灭网页入口单点；内嵌 `RelayTransport` 自动探活并连接最优存活中继 |
| **异步控制面（主）** | `r1.relay.nola.top` | OCI 日本 #1（10 TB/月出向） | 第 1 顺位主力中继，承接 99% 日常信令、房间状态快照、加密 WebP 缩略图与人工审批；伴生 `/blobs/` 加密临时存储 |
| **异步控制面（备）** | `r2.relay.nola.top` | OCI 日本 #2（10 TB/月出向） | 第 2 顺位同区热备，`r1` 故障或维护时 3–5 秒内无感接管 |
| **异步控制面（兜底）** | `r3.relay.nola.top` | RackNerd 美国（1C1G / 1 TB 双向） | 第 3 顺位跨云跨洲兜底，平时仅维持桌面端轻量空闲心跳（接近 0 流量），仅在两台 OCI 同时不可达时接管 |
| **跨机数据面** | Nola 内置 `nola-tailcat` | Mac 主控 ↔ Win11 / Linux 节点 | 机器间经 E2EE 交换临时 `nodekey` 后，通过 `tc...` 地址打洞直连拉取 Git 增量包与大日志，零中继流量 |
| **私有运维面** | 维护者私有 Tailnet | 维护者电脑 ↔ 3 台 VPS | 3 台 VPS 的 SSH（22）与 NATS 监控（8222）仅绑定 Tailscale 网卡，公网仅开放 80/443 |

---

## 三、核心通信协议：防脑裂多归属、混合传输与弱网优化

### 3.1 桌面多路驻留与原生客户端选路

中继之间不共享状态。桌面端在配置的各节点保持连接，手机和桌面只要能访问同一个节点就有机会会合。部署示例以三个节点为例，公有节点的实际地址和端口由 `nola-app/src/relay/nats_ws.rs` 的 `DEFAULT_PUBLIC_RELAYS` 定义。自托管的 `NOLA_RELAYS` 整组替换默认配置，接受 1 至 8 个地址。配置无效时禁用中继，禁止混合自托管节点和官方节点。

#### 原生客户端的首次连接和重连

1. Rust 本地代理在同一配对内并发连接候选节点。只把同一份加密的 `mobile.hello` 探测帧发往多条线路，共用序号和随机数，带上 `path_probe: true`。会话操作只发给胜出的线路。
2. 宿主机验证设备、房间和帧后，向每条收到同一探测的线路最多返回一次 `state.path`。回包携带对应的 `request_seq`，同一探测的回包缓存三秒。探测不改变已有业务回程，迟到的探测也不会把回复导向已关的连接。
3. 客户端采用第一条返回有效宿主机响应的线路，结束其他尝试。计时包含建连和双向传输。节点自身的健康检查无法证明宿主机在线。当前线路健康时继续复用，切换后按宿主机的会话快照、历史游标和待处理交互恢复页面。
4. 未带 `path_probe` 的握手仍返回 `state.snapshot`。新版客户端也接受旧宿主机的快照。旧宿主机只处理首先到达的一份探测，无法比较各条回程耗时。需要两端均升级才能比较完整往返时间。

#### 会话读取与接管

- `/api/` 和 `/api/mobile/` 共用 Core 的请求分类。目录、置顶查询、首次运行快照、历史、配置读取和已标记为只读的回复记录查询可以触发探测。等待变更的快照长轮询不会主动触发切线。
- 短请求已发出且连续约 900 毫秒没有应答，代理在当前线路确认宿主机是否仍可达。再等约 900 毫秒仍无响应，且所有未完成请求都可以安全地重新查询、都尚未收到响应内容时，才重新选路。重连后在原请求预算内至多重查一次。普通写操作和进行中的流式响应会阻止这次主动切换。
- 对接管申请 `acquire`，回包遗失后只用原接管密钥、宿主机标识和原请求指定的存储版本查询归属。仅当 `active` 和 `owned` 均为真才确认接管。禁止在新线路再次申请租约。
- Worker 只按序连接，避免并发订阅派发任务。浏览器使用独立的 `relayTransport.ts` 顺序选路。两者保留各自的空闲回切机制。

### 3.2 混合数据面：双向 `AllowClient` 的 `nola-tailcat` 优先 + 懒上传加密 HTTP Blob 降级

Mac 主控向远端 Win11 / Linux Worker 派发编译或验证任务时，必须遵守 `transport/tailcat/transport.go` 中 `AllowedClientKeys` 不可为空的安全铁律，采用**两阶段握手 + 懒降级**机制：

1. **阶段 1（带外信令交换 `nodekey`）**：
   - Mac 通过中继向 `nola.r.{room_id}.jobs.dispatch` 发布加密任务通告（含 `run_id`、`snapshot_oid`、沙盒策略与能力要求）。
   - Worker 认领任务时，在本地生成本次任务专属的临时 `nola-tailcat` 客户端密钥对，通过 E2EE `worker.claim` 上报 `tailcat_client_pubkey`（`nodekey:...`）。
2. **阶段 2（受限直连监听 + 懒降级元数据）**：
   - Mac 收到 `worker.claim` 后，将对方的 `nodekey:...` 注入白名单（`AllowedClientKeys = [worker_nodekey]`），本地拉起仅绑定本次 `run_id` Git 快照流的短生命周期 `nola-tailcat` 监听端（带独立一次性流鉴权令牌），并通过 E2EE 返回数据源描述：

```json
{
  "proto": 1,
  "run_id": "20261224-a1b2",
  "data_sources": [
    {
      "type": "tailcat",
      "addr": "tc...",
      "timeout_ms": 5000
    },
    {
      "type": "relay_blob_lazy",
      "blob_id": "b_20261224_a1b2",
      "max_bytes": 67108864
    }
  ]
}
```

3. **直连优先与按需懒上传降级**：
   - Worker 优先调用内置 `nola-tailcat` 连接 `tc...`，通过 `magicsock` 完成 UDP 打洞直连后直接拉取加密 Git 增量包，传输完毕 Mac 立即销毁该临时监听端。
   - **仅当** `5s` 内 `tailcat` 建连超时，或受对称 NAT 影响退回限速 DERP 且持续 `3s` 吞吐低于 `200 KB/s` 时，Worker 才向桌面端发送 E2EE `blob.request { run_id, blob_id }`。
   - Mac 收到 `blob.request` 后，用本次任务派生的一次性 `K_blob` 加密打包产物，执行 `PUT https://{active_relay}/blobs/{room_id}/{blob_id}` 懒上传（避免 P2P 成功时白白消耗中继带宽），再通知 Worker 凭 `blob_read_ticket` 执行 `GET` 拉取。

#### 执行电脑的问答与主机模型调用

`worker.pull` 使用与 [RFC-001](rfc-001-heterogeneous-verify-runtime.md) 一致的 `question_protocol` 可选协商。主机在 `job` 内确认版本后，Worker 可用 `worker.question` 提问及轮询。主机模型任务使用 `worker.model`，沿用直连的租约、模型选择和调用次数限制。两种 RPC 均沿用现有加密帧，无需升级中继服务器或更改手机协议。

中继签发 Worker 邀请只支持 `model_source: "host"`（省略时默认）和 `"worker"`。签发前拒绝显式传入的空值、未知来源和 `"delegated"`。旧版已签发的主机模型和执行电脑模型邀请继续有效，连接时不能切换已授权的来源。委托主机凭据需要直连 TLS 配对，旧版中继委托邀请需撤销后重新直连配对。

1. Worker 将请求发送至 `nola.r.{room_id}.results.{device_id}`，加密载荷含 `kind`、`req_id`、`worker_token`、`job_id` 及对应 HTTP 操作的请求字段。每次 RPC 都有独立的 `req_id`，同一问题的重试与轮询复用 `question_id`。
2. 主机验证角色、设备、主题和已配对的令牌及节点归属，再将业务字段交给同一套 Core 作业接口。主机向 `nola.r.{room_id}.jobs.{device_id}` 发送带原 `req_id` 的加密 `worker.reply`。问题和答复不写入公共唤醒通知或手机重放缓冲区。
3. Worker 等待模型时仍可续租。取消时本地代理及时移除等待中的请求，迟到响应被丢弃。主机根据真实租约终止已取消的工作。中继配对令牌只可用于对应的中继设备，不能当作直连授权。移动端本地代理及中继 HTTP 入口拒绝 Worker 专用路径。

### 3.3 带宽、压缩与移动端浏览器弱网优化

- **协议版本门禁**：握手首帧与业务信封统一携带 `proto: 1`。后续发生破坏性协议升级时，Auth Callout 可在鉴权期直接返回结构化升级提示。
- **加密前压缩（而非 WebSocket 层压缩）**：
  - 高熵 AES-256-GCM 密文几乎不可压缩，在 NATS WebSocket 层开启 `permessage-deflate` 会带来 0% 压缩率与每连接约 500 KB 的额外滑窗内存开销（在 `1C1G` 机器上易触发 OOM）。
  - 因此**强制关闭 NATS WebSocket 压缩**（`websocket { compression: false }`），改为在客户端**加密明文前**对大于 512 B 的 JSON/日志载荷执行 `zstd`（原生端）或 `deflate-raw`（Web `CompressionStream`）压缩，然后再执行 AES-256-GCM 加密。
- **截图强制 WebP 压缩**：Worker 抓屏通过非纯黑像素快检后，本地转为 WebP（质量 `75–80`），将 3–5 MB 原始 PNG 压至 `80–150 KB`，兼顾弱网秒开与带宽控制。
- **流式日志 200ms 攒批**：桌面端对编译输出与 LLM 流式 delta 做 `150–200ms` 本地合并发帧，将入站小包 PPS 压低 5–10 倍。
- **移动端浏览器专项加固**：
  - **邀请先核对，确认后再保存**。浏览器读取邀请时立即用 `history.replaceState` 清除地址栏中的片段，过期或格式错误的邀请也要清除。新邀请仅在内存中等待核对。用户确认且主机返回已认证的中继会话后，才更新当前标签页的 `sessionStorage`。取消或连接失败保留此前的会话，断开时清除配对信息。
  - **WebCrypto X25519 兼容性回退**：Safari 17.4 之前的 iOS 系统不支持 `SubtleCrypto` 原生 X25519，前端在检测到不支持时自动回退至轻量化 `@noble/curves/ed25519`（X25519）实现，保持与桌面端完全一致的密钥派生结果。
  - **iOS 锁屏保活预期管理**：iOS Safari 与 PWA 在锁屏约 30 秒后会被系统冻结 WebSocket；本架构明确采用**锁屏静默断连 + 解锁秒级重连并触发 `mobile.hello(last_seq)` 快照追齐**策略；若后续需要后台审批提醒，仅通过零载荷 Web Push 唤醒页面，不向推送网关传递任何业务明文。
- **传输层调优**：3 台 VPS 统一开启 Linux 内核 `BBR` 拥塞控制。

---

## 四、安全与多租户隔离架构（零账号 + 零知识 + 100% 无状态）

### 4.1 无状态房间身份、离线角色票据与防 MITM 端到端加密

为同时消除“服务端 TOFU 竞态”、“中继劫持公钥（MITM）”与“Worker 越权伪造手机审批”三类风险，本协议采用基于 Ed25519 的自证明房间身份：

1. **桌面端本地身份初始化**（持久化于本地加密 Vault，支持随时轮换/吊销）：
   - `desktop_sign_sk / desktop_sign_pk`：Ed25519 长期身份密钥对；
   - **`room_id`**：`Base32LowerNoPad(desktop_sign_pk)`（由身份公钥确定性导出，中继无需任何数据库即可验证房主签名）；
   - `desktop_kem_sk / desktop_kem_pk`：X25519 密钥交换公钥对。
2. **离线角色绑定能力票据（`cap_ticket`）**：
   - 生成手机配对二维码或 Worker 配对凭据时，桌面端离线签发结构化票据：
     `cap_ticket = Base64Url(payload) + "." + Base64Url(Ed25519Sign(desktop_sign_sk, payload))`
     其中 `payload = { v: 1, room_id, role: "mobile" | "worker", device_id, exp, epoch }`。
   - 同时生成一次性 256-bit 配对预共享密钥 **`pair_psk`**（**严禁发送给中继或 Auth Callout**，仅留在二维码 `#fragment` 或 Worker 配对输出中）。
3. **二维码配对载荷**（全部密参置于 `#` 之后，浏览器绝不向 Cloudflare Pages 发送 Fragment）：

```text
https://app.nola.top/#v=1&r={room_id}&ct={cap_ticket}&pk={desktop_kem_pk}&psk={pair_psk}&relays=default
```

4. **抗中继 MITM 的会话密钥派生与帧加密**：
   - 手机和浏览器先检查邀请格式与用途。浏览器在解析前从地址栏清除邀请片段。原生客户端在用户确认后由 Rust Core 校验票据及有效期，再尝试连接。屏幕显示 `device_id` 末六位并转成大写，供用户与主机对照。此编号不参与认证，也不接受它作为协作节点的八位配对码。用户确认之前不得发出配对请求。
   - 确认后，客户端在本地生成 X25519 密钥对 `(peer_kem_sk, peer_kem_pk)`，经中继发送 `peer_kem_pk` 与自身 `device_id`。桌面端验证首个消息帧后才绑定对端公钥。原生端按邀请将连接身份保存在安装实例的加密凭据库中，重启后沿用。浏览器在宿主机确认会话后才把连接写入当前标签页的会话存储。
   - 双方共同派生会话对称密钥：
     ```text
     shared_ecdh = X25519(my_kem_sk, peer_kem_pk)
     K_session   = HKDF-SHA256(
                     ikm  = shared_ecdh || pair_psk,
                     salt = desktop_sign_pk,
                     info = "nola-relay-e2ee-v1"
                   )
     ```
     由于中继不知道 `pair_psk`，即便中继在握手期间篡改 `peer_kem_pk` 也无法解出 `K_session`，彻底封堵中继 MITM。
   - 所有业务载荷均先压缩再使用 **AES-256-GCM** 加密，附加认证数据（AAD）严格绑定上下文防重放与跨主题重路由：
     ```text
     AAD = proto || room_id || sender_role || sender_device_id || nats_subject || monotonic_seq
     ```
   - 每个降级上传的 Blob 附件单独派生一次性密钥 `K_blob = HKDF-SHA256(K_session, salt = blob_id, info = "nola-blob-v1")`。
   - 桌面端轮换密钥或吊销单台设备时，仅需在本地递增 `epoch` 或移除对应 `device_id` 的会话密钥；旧设备即便仍持有未过期 `cap_ticket`，也无法解密新帧或通过桌面端业务层校验。

### 4.2 100% 无状态 NATS Auth Callout 与伴生 Blob 鉴权

每台 VPS 本地伴生 1 个极简 Go 服务 `auth-callout`（无任何数据库、Redis 或跨请求状态）：

- **NATS 建连鉴权流程**：
  1. 客户端在 NATS `CONNECT` 的 `auth_token` 中携带 `room_id`、`role` 与鉴权证明：
     - `desktop` 角色：使用 `desktop_sign_sk` 对 `(room_id, nonce, timestamp)` 签名（防重放窗口 ±60s）；
     - `mobile` / `worker` 角色：携带桌面端签发的 `cap_ticket`（校验未过期且 `ticket.room_id == room_id`）。
  2. `auth-callout` 仅需从 `room_id` 反解出 `desktop_sign_pk`（Ed25519 公钥），本地验签通过后，立即签发最小权限 NATS User JWT（TTL `1h`，到期自动无感续签）。
  3. 故障切换至 `r2`/`r3` 或中继重启时，**零状态依赖、零 TOFU 抢注窗口**。

| 客户端角色（`role`） | 允许 Publish 的主题 | 允许 Subscribe 的主题 | 安全边界 |
| --- | --- | --- | --- |
| `desktop` | `nola.r.{room_id}.state`, `nola.r.{room_id}.log`, `nola.r.{room_id}.jobs.>` | `nola.r.{room_id}.cmd`, `nola.r.{room_id}.approve`, `nola.r.{room_id}.results.>` | 仅限自身 `room_id`，不可订阅或发布其他房间 |
| `mobile` | `nola.r.{room_id}.cmd`, `nola.r.{room_id}.approve` | `nola.r.{room_id}.state`, `nola.r.{room_id}.log` | 禁止伪造桌面 `state`/`log` 与任务派发 |
| `worker` | `nola.r.{room_id}.results.>` | `nola.r.{room_id}.jobs.>` | **严禁发布 `.approve` 或 `.cmd`**，严禁窥探手机对话流 |

- **伴生加密 HTTP Blob 服务（`auth-callout` 内置 `:8081`）**：
  - 端点：`PUT /blobs/{room_id}/{blob_id}`（仅 `desktop` 与 `worker` 可写）、`GET /blobs/{room_id}/{blob_id}`（同房间有效签名/`cap_ticket` 可读）、`DELETE /blobs/{room_id}/{blob_id}`。
  - 硬护栏：单文件上限 **`64 MB`**、对象 TTL **`6h`**、单机磁盘总水位上限 **`8 GB`（LRU 自动淘汰）**；所有文件落地前已是客户端 AES-256-GCM 密文，中继无法解密。

### 4.3 纵深防御与免费额度护栏

- **宿主机 `nftables` 传输层限流**：标准 `caddy:2-alpine` 镜像不含第三方 `rate_limit` 插件，因此直接在 3 台 VPS 宿主机使用 `nftables` 对 TCP `443` 实施源 IP 并发连接数上限（如单 IP ≤ 32 并发）与新建速率限制（如 `20/sec burst 40`），防御 L4/L7 连接耗尽与带宽刷量。
- **防跨站 WebSocket 劫持（CSWSH）**：NATS 配置 `websocket { allowed_origins: ["https://app.nola.top"] }`（原生 CLI / App 不发送 `Origin` 头，不受影响；浏览器侧严禁第三方恶意网页建立中继连接）。
- **单机资源硬上限**：3 台容器显式设置 `mem_limit`（`nats` `512m`、`caddy` `128m`、`auth-callout` `128m`）与 `GOMEMLIMIT=450MiB`，确保 `1C1G` 的 RackNerd 兜底机在突发流量下平稳退避而非触发内核 OOM Killer。
- **严格隔离管理面**：SSH（22）与 NATS 监控（8222）仅绑定 Tailscale 虚拟网卡，公网防火墙仅放行 `80/tcp`（ACME 自动续签）与 `443/tcp`。

---

## 五、统一部署与运维规范（一套配置管三台）

3 台 VPS 共用同一套编排与配置文件，仅 `.env` 中域名与机密参数不同。

### 5.1 节点差异文件（`.env`）

```env
# r1: r1.relay.nola.top | r2: r2.relay.nola.top | r3: r3.relay.nola.top
RELAY_DOMAIN=r1.relay.nola.top
ACME_EMAIL=ops@nola.top

# 三台可共用或各自独立生成的 NATS Operator/Account 签发密钥（非用户业务密钥）
NATS_ISSUER_PUBKEY=AXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX
NATS_ISSUER_SEED=SAXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX
AUTH_SVC_PASS=change_me_high_entropy_32bytes_hex
```

### 5.2 容器编排（`docker-compose.yml`）

```yaml
services:
  caddy:
    image: caddy:2-alpine
    restart: unless-stopped
    mem_limit: 128m
    ports:
      - "80:80"
      - "443:443"
    environment:
      - RELAY_DOMAIN=${RELAY_DOMAIN}
      - ACME_EMAIL=${ACME_EMAIL}
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy_data:/data
      - caddy_config:/config
    depends_on:
      - nats
      - auth-callout

  nats:
    image: nats:2.10-alpine
    restart: unless-stopped
    mem_limit: 512m
    environment:
      - GOMEMLIMIT=450MiB
      - AUTH_SVC_PASS=${AUTH_SVC_PASS}
      - NATS_ISSUER_PUBKEY=${NATS_ISSUER_PUBKEY}
    command: ["-c", "/etc/nats/nats-server.conf"]
    volumes:
      - ./nats-server.conf:/etc/nats/nats-server.conf:ro
    ports:
      # 仅绑定本机回环，供 Tailscale 运维面抓取 /varz /connz
      - "127.0.0.1:8222:8222"

  auth-callout:
    image: ghcr.io/stuartofmine/nola-relay-auth:v1
    restart: unless-stopped
    mem_limit: 128m
    environment:
      - GOMEMLIMIT=96MiB
      - NATS_URL=nats://auth_svc:${AUTH_SVC_PASS}@nats:4222
      - NATS_ISSUER_SEED=${NATS_ISSUER_SEED}
      - BLOB_LISTEN=:8081
      - BLOB_DIR=/var/lib/nola-blobs
      - BLOB_MAX_FILE_BYTES=67108864
      - BLOB_MAX_TOTAL_BYTES=8589934592
      - BLOB_TTL_SECONDS=21600
    volumes:
      - relay_blobs:/var/lib/nola-blobs
    depends_on:
      - nats

volumes:
  caddy_data:
  caddy_config:
  relay_blobs:
```

### 5.3 反向代理配置（`Caddyfile`）

```caddyfile
{
    email {$ACME_EMAIL}
}

{$RELAY_DOMAIN} {
    # 1. NATS WebSocket 控制面入口
    handle /ws {
        reverse_proxy nats:8080 {
            flush_interval -1
        }
    }

    # 2. 伴生加密临时 Blob 存储（仅 P2P 降级时按需使用）
    handle /blobs/* {
        request_body {
            max_size 64MB
        }
        reverse_proxy auth-callout:8081
    }

    # 3. 轻量健康探针（供桌面端与 PWA 探活）
    handle /healthz {
        respond "ok" 200
    }

    handle {
        respond 404
    }
}
```

### 5.4 纯无状态 Core NATS 配置（`nats-server.conf`）

```hcl
port: 4222
http_port: 8222
max_payload: 4MB
max_connections: 4096
write_deadline: "10s"

# 纯无状态 Core NATS：不启用 JetStream，杜绝 1C1G 内存膨胀与 Object Store 隔离缺陷
websocket {
    port: 8080
    no_tls: true
    # 客户端已在 AES-256-GCM 加密前完成压缩，关闭 WS 层压缩以省内存与 CPU
    compression: false
    allowed_origins: ["https://app.nola.top"]
}

accounts {
    SYS: {}
    AUTH_SYS: {
        users: [
            { user: "auth_svc", password: $AUTH_SVC_PASS }
        ]
    }
    NOLA_USERS: {
        # 所有用户房间隔离由 Auth Callout 签发的最小权限 JWT 动态控制
    }
}

system_account: SYS

authorization {
    auth_callout {
        issuer: $NATS_ISSUER_PUBKEY
        auth_users: ["auth_svc"]
        account: AUTH_SYS
    }
}
```

### 5.5 宿主机初始化与三机同步发布

每台 VPS 首次初始化开启 BBR 与 `nftables` 443 限流：

```bash
# 1. 开启 BBR 拥塞控制
cat <<'EOF' | sudo tee /etc/sysctl.d/99-nola-relay.conf
net.core.default_qdisc = fq
net.ipv4.tcp_congestion_control = bbr
EOF
sudo sysctl --system

# 2. 宿主机 nftables 443 连接与新建速率护栏（示例核心规则）
sudo nft add table inet nola_guard
sudo nft 'add chain inet nola_guard input { type filter hook input priority 0; policy accept; }'
sudo nft 'add rule inet nola_guard input tcp dport 443 ct state new meter per_ip_rate { ip saddr limit rate over 20/second burst 40 packets } drop'
sudo nft 'add rule inet nola_guard input tcp dport 443 ct count over 32 drop'
```

三机经 Tailscale 私有运维面一键同步更新：

```bash
#!/usr/bin/env bash
set -euo pipefail
for host in relay-r1 relay-r2 relay-r3; do
  echo "==> Deploying to ${host}"
  rsync -avz --exclude='.env' ./relay-deploy/ "${host}:/opt/nola-relay/"
  ssh "${host}" "cd /opt/nola-relay && docker compose pull && docker compose up -d --remove-orphans"
done
```

---

## 六、与执行运行时（RFC-001）及四端契约的边界对接

本提案严格遵守 Nola 2.0.0 既有 Rust Core 架构与四端契约，**不引入旧原型命名**（如 `NOLA_APPROVALS`、`nola.jobs.*` 全局无隔离主题或 Python `ToolGuard.check_path`）：

| 层次 | 权威归属（Nola 2.0.0 真实模块） | 与 RFC-002 中继层的边界 |
| --- | --- | --- |
| **会话状态与审批队列** | `nola_engine::runtime`（`ConversationRuntime`、`InteractionHub`）与 `nola_app::runtime_state` | 中继层只透传 E2EE 加密后的标准 V2 `runtime-snapshot`、SSE 增量与 `InteractionHub` 决议，不做任何业务状态聚合 |
| **补丁审计与派生门禁** | `nola_engine::audit_git_patch`、`SpawnGatekeeper`、`crates/nola-tools/src/runtime_manager.rs`（`RuntimeManager`） | Worker 返回的补丁与产物仍全部交由桌面端 Rust Core 审计、落盘至专用沙盒并按 [RFC-001](rfc-001-heterogeneous-verify-runtime.md) 走审批流 |
| **异构 Worker 协议** | `crates/nola-app/src/verify_runtime.rs`、`crates/nola-app/src/cli/worker_cmd.rs` | 中继支持主机和执行电脑模型，沿用租约与 Seatbelt/Bubblewrap/`srt-win` 隔离语义。HPKE 委托只支持直连 HTTPS 配对 |
| **P2P 传输控制** | `transport/tailcat/transport.go`、`crates/nola-app/src/web_server/tailcat.rs`、`tailcat_client.rs` | 扩展短生命周期单流监听接口以支持按 `run_id` 动态注入单次 `AllowedClientKeys`（`nodekey:...`），不放松白名单与 `--tailcat-ingress` 约束 |
| **Web / 移动端适配器** | `apps/web/frontend`、`shared/apple/`、`apps/android/` | 新增统一 `RelayTransport` 适配器对接 `app.nola.top` 与原生端，解码层继续复用四端契约锁步模型 |

---

## 七、容量评估、运维暗坑与公开发行验收门槛（DoD）

### 7.1 容量与成本测算

- **OCI 日本 #1 / #2（主力与热备）**：单节点 10 TB/月免费出向，合计 20 TB/月；在 `nola-tailcat` 承接 90%+ 跨机 Git/产物流量、截图 WebP 压缩（~100 KB/张）、文本载荷加密前压缩的条件下，初期数千活跃用户日均中继实耗约 `1–3 GB/天`（< 100 GB/月），余量超过 100 倍。
- **RackNerd 美国（1C1G / 1 TB 双向兜底）**：纯 Core NATS + `GOMEMLIMIT=450MiB` + 关闭 WS 压缩下，500 并发空闲桌面连接仅占 ~60 MB RSS，可稳定作为跨洲灾备节点。

### 7.2 已知运维暗坑与规避清单

1. **Docker 环境变量漏透传**：`nats-server.conf` 中的 `$AUTH_SVC_PASS` 与 `$NATS_ISSUER_PUBKEY` 必须在 `docker-compose.yml` 的 `nats.environment` 显式声明，否则 `nats-server` 启动期直接报错退出。
2. **密文二次压缩**：严禁重新打开 NATS `websocket { compression: true }`，否则 `1C1G` 节点在高并发下极易 OOM。
3. **OCI 宿主机默认防火墙**：OCI Ubuntu/Oracle Linux 镜像默认带 `iptables REJECT` 规则，初始化时需在放行 `80/443` 的同时确保与 `nftables` 规则不冲突。
4. **Cloudflare Pages 缓存与 CSP**：`app.nola.top` 的 CSP `connect-src` 必须明确白名单 `wss://r1.relay.nola.top`、`wss://r2.relay.nola.top`、`wss://r3.relay.nola.top`（以及自托管模式下的用户配置源），且不缓存含版本门禁的入口清单。

### 7.3 公开发行验收门槛（真实环境 E2E DoD）

公开发行前必须在真实三节点中继 + 真实 Mac/Win11/Linux + 真实手机浏览器/App 环境中全部通过以下 6 项验收（遵循项目真实环境 E2E 铁律，禁止仅用 mock 传输替代）：

1. **不对称跨网验证**。桌面端接入多个中继，手机只能访问其中一个共用节点。要求五秒内连通并恢复快照和审批。另设首选中继在线但宿主机不可达、仅回程慢两种条件，核对原生客户端的业务请求确实走最快返回有效应答的线路。
2. **故障切换与恢复验证**。停用当前线路并单独验证回程静默。确认短读在原调用内完成，接管只签发一次，错误宿主机、错误存储版本和其他设备的租约均不能通过归属确认。原生客户端在节点恢复后保持现有健康线路，浏览器和 Worker 另验空闲回切。
3. **零知识与跨房间/跨角色越权拒绝验证**：
   - 使用有效 `worker` 票据尝试向 `nola.r.{room_id}.approve` 或其他 `room_id` 发布/订阅，NATS 必须在协议层直接拒绝；
   - 在中继抓包确认所有 NATS 帧与 `/blobs/` 落地文件均为高熵密文，且篡改握手期 `peer_kem_pk` 会导致 `AES-256-GCM` 认证失败（防 MITM）。
4. **双向 `AllowClient` `nola-tailcat` 直连与懒降级验证**：
   - 正常 NAT 下 Mac ↔ Worker 通过 `worker.claim` 交换 `nodekey` 后经 `tc...` 直连拉取 Git 快照，验证中继 `/blobs/` 写入量为 `0 B`；
   - 人为阻断 UDP/限速 DERP（< 200 KB/s 持续 3 秒），验证 Worker 自动触发 `blob.request`，Mac 懒上传加密包至 `/blobs/{room_id}/{blob_id}`，Worker 成功拉取并完成编译验证，6h TTL 或显式清理后文件自动回收。
5. **移动端浏览器安全与弱网体验验证**：在真实 iOS Safari（含深/浅色模式与锁屏 60 秒后解锁场景）验证扫码后 URL `#fragment` 立即被清除、解锁后自动追齐快照与 WebP 缩略图、审批决议幂等落盘。
6. **`1C1G` 兜底节点内存与限流压测**：在 RackNerd 1C1G 同规格环境模拟 500 并发连接 + 持续 200ms 攒批流式日志 + 单 IP 突发建连冲击，验证 `nats` 常驻内存稳定在 `< 350 MiB`、`nftables` 正确拦截超限连接且正常房间不受影响。

### 7.4 本地验证从邀请到实际操作

在仓库根目录构建真实服务、Web 和两个 Go 工具。脚本使用隔离数据库、临时工作区和回环中继。浏览器测试需要 Chrome，可用 Pillow 和 zxing-cpp 读取截图上的二维码。macOS 也可使用系统 Vision。手机测试需要 Cairo 与 CairoSVG 来渲染主机签发的二维码。

```sh
cargo build --locked -p nola-app --bin nola
npm --prefix apps/web/frontend run build
./transport/relay/build-relay.sh
./transport/tailcat/build-helper.sh
python3 scripts/real_relay_hybrid_e2e.py
python3 scripts/real_ios_pairing_e2e.py --expired --appearance light
python3 scripts/real_ios_pairing_e2e.py --from-mac --appearance dark
python3 scripts/real_android_pairing_e2e.py
python3 scripts/real_android_pairing_e2e.py --camera
```

- 浏览器测试在亮暗主题下从主机页面截图识码。取消时主机没有绑定设备，确认后手机布局中的浏览器能新建会话。脚本从主机 Core 快照读取同一份草稿，检查刷新、断开和撤销。
- iOS 脚本创建一次性模拟器，从系统相册选图，验证误选协作码、核对、重启和移除。Android 脚本使用带历史会话夹具、相册为空的专用 API 35 AVD 的只读覆盖层，另用临时系统用户检查全新安装入口。手机端都要检查签发邀请的电脑是否收到对应设备的回执。
- iOS 默认使用最新的已安装模拟器运行时。需要复测指定系统时可加 `--ios-version 26.5`。每次都创建独立的临时设备，避免把邀请导入日常使用的相册。
- iOS 的 `--expired` 会额外等待一张真实的五分钟邀请自然过期，验证手机能区分过期、误扫协作码和有效的手机邀请。
- iOS 的 `--from-mac` 会启动 Mac 连接页，用 Vision 解码亮暗主题的窗口，将暗色窗口原图导入一次性 iPhone 的相册。手机确认连接并重启后，由同一台 Mac 检查设备绑定回执并撤销。含有效邀请的窗口图片只经私有临时目录传递，不进入测试报告。已用 `-configuration Test` 构建时，可分别通过 `--xctestrun` 和 `--mac-xctestrun` 传入当前 iOS 和 Mac 的测试计划，复用对应产物。
- Android 的 `--camera` 测试另需 `grpcio-tools` 和带 Toren1BD 虚拟场景的 Android SDK Emulator。测试将真实邀请放在模拟器的虚拟墙面，通过应用内 CameraX 识别，并核对确认前后主机上的设备状态。测试用完即撤销邀请。已构建本地中继时，`./scripts/run_real_e2e_suite.sh` 的 Mac 阶段会验证离线时不显示二维码，连通后用 Vision 识别亮暗主题下的窗口画面。
- 本地结果只覆盖这些测试环境。正式验收还需在真实设备上用摄像头对准电脑屏幕扫描，使用已部署的静态站点和公网中继跨网连接，并完成 7.3 节的实机、故障和容量检查。记录结果时不要保留邀请二维码、链接、访问令牌或含凭据的系统相册截图。
