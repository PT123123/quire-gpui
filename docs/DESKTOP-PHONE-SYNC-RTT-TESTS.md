# 桌面 ↔ 手机同步时延实测（7 场景，对齐 aw 的矩阵）

一句话：**沿用 aw-flutterui 那份 7 场景同步时延矩阵的口径，对 Quire 的 LAN sync 做了一遍桌面 ↔ 手机真机实测，7/7 通过，全程 HTTP API + 真机 DB 交叉取证。** 被测桌面 = quire-gpui（debug 构建，同步引擎来自 quire-core，与 quire-slint 同一套）；手机 = 小米 23054RA19C（192.168.88.148，`android-ace5f77194df8c04`）+ 联想 TB320FC（192.168.88.155）。2026-11-08 执行。

与 aw 矩阵的机制差异（先读这个，别拿 aw 的词硬套 Quire）：

| aw 的机制 | Quire 对应 |
|---|---|
| kick 2s 写触发推送 | `WRITE_KICK_SECS = 1`（最后一次写后 1s，push-only 轮） |
| 60s 兜底对账 | `RECONCILE_SECS = 60`（pull-merge-push 全轮，只拨 60s 内活跃的地址） |
| `/sync/apply` 发清单 | `POST /sync/snapshot` 发全量快照（三路合并，无 shadow 的空对端不读作删除） |
| 墓碑传播 | 软删打 `deleted_at` 戳随快照传播 |

## 结果矩阵（7/7 通过）

| # | 场景 | 结果 | 证据 |
|---|---|---|---|
| T1 | 桌面插入 → 手机 | ✅ ≈14.9s | MCP `create_note`（17:12:09.0）→ 小米 DB strings 命中（17:12:24.0）；uuid 两端一致。kick 在 +1s 即入队，但桌面 worker 单线程串行、 freshest-first——先推平板一轮（≈10s）再轮到小米，14.9s 是队尾时延不是引擎时延 |
| T2 | 桌面修改 → 手机 | ✅ ≈2.8s | `update_note` 追加 `-e1`（17:13:22）→ 小米 17:13:24.7。上轮已被 freshest-first 排到队首时就是这个数 |
| T3 | 桌面软删 → 手机 | ✅ ≈7.5s | `trash_note`（17:16:03.0）→ 小米墓碑 17:16:10.6，`deleted_at=1794129363` 与桌面 trash 时刻**秒级一致**；行保留（软删语义） |
| T4 | 手机写入 → 桌面 | ✅ ≈24.5s | 小米 composer 发送（17:16:55.2，发送时落库）→ 桌面 MCP `list_notes` 可见（17:17:19.7）。手机侧 kick 被簿里的幽灵行串行拨号拖慢（见发现 2），兜底对账未及触发 |
| T5 | 桌面写后杀进程（推送中断） | ✅ 重启后 ≈14s 补推 | 写（17:17:42.7）→ `taskkill /F`（17:17:46.3）→ 重启同 exe（17:18:00）→ 小米 17:18:14.1 收到；写未丢、uuid 一致。WAL 落盘语义扛住了强杀 |
| T6 | 桌面停机期间手机写入 | ✅ 重启后 ≈54s 拉回 | 桌面杀掉后小米 composer 写入并落库（17:19:25.4）；桌面重启（17:19:40.1）→ 到达 17:20:34.0（60s 兜底对账轮，符合 `RECONCILE_SECS`） |
| T7 | 空清单闸门（quire 事故场景） | ✅ 门口闸门拒绝 | `POST /sync/snapshot` 发 `version:4` 全空数组快照 → **HTTP 409**：`EmptyGateProbe 发来的是一份空快照（本机有 176 项）—— 已拒绝，这一轮没有动本机的任何数据`；事后 `list_notes` 计数不变（156 条含 27 回收站）。无 shadow 的空对端也另有 merge 层防线（`no_shadow_never_reads_a_missing_remote_row_as_a_deletion`） |

对照 aw 的同矩阵（桌面 ↔ 同一台小米）：T1 11s / T2 19s / T3 20s / T4 40s / T5 自动重启+5s / T6 ~20s。量级一致；Quire 的 T5/T6 慢是因为桌面**没有** aw 那种自动重启 + 启动即推的约定——重启靠人，拉回靠 60s 兜底。

## 方法

- **桌面写入**：MCP（`http://127.0.0.1:5880/mcp`，Bearer token 来自 `~/AppData/Roaming/Quire/mcp.json`）——`create_note` / `update_note` / `trash_note`。MCP 走的就是键盘输入同一条 `record` 漏斗，触发与 UI 写完全相同的写触发 kick。
- **桌面到达**：轮询 MCP `list_notes`（1-2s 分辨率）。
- **手机落库/到达**：`watch-db.sh`（设备端 strings 轮询，~0.4s 分辨率，只用于**新增**字符串标记）+ `exec-out run-as cat quire.db{,-wal}` 拉库后用 `q.py find`（sqlite 真值，**删改类判定必须用这个**——strings 在 WAL 上对删改会假阴/假阳）。
- **身份核对**：每条测试笔记比对两端 `notes.uuid`（T1/T5 全部一致）。
- **停机场景**：`taskkill //PID <pid> //F`（T5）/ `Stop-Process -Force`（T6），`Start-Process` 重启同一 exe，5878 重新监听后继续。

标记约定沿用两手机矩阵文档：`qtdt*` = 桌面→手机，`ztqw*` = 手机→桌面；测试笔记已全部软删入回收站（MCP 无硬删动词，彻底清理在 UI 回收站做）。

## 顺带发现（值得记进缺陷清单）

1. **小米引擎「半死」复现**：前台 + 亮屏（`topResumedActivity`、`mWakefulness=Awake`）时 `GET /sync/info` 200，但 `GET /sync/snapshot` 503 `the app is shutting down`——泵死了、HTTP 壳和广播活着，与两手机矩阵文档 T6 的发现同源；`force-stop + 重启 app` 即恢复。桌面簿里该设备 `last_seen` 一直在刷新（发现通道正常）、`last_sync` 却始终为空，这个组合就是「对端引擎停摆」的指纹。
2. **幽灵行串行拨号拖慢写触发**：写触发 push 拨簿里**每一个地址**（`sync_targets_any_address`），死掉的旧代 id（如 .158）每个吃满 2-5s 探测超时，单 worker 串行排队，队尾设备（本次是小米新代 id）被拖到 14.9s。`one_address_one_row` 只管手动轮，不管写触发。这是 T1 时延的主导项。
3. **簿按设备 id 记行、地址随 hello 刷新**：pm clear 换代后旧代 id 行仍在簿里（.148/.158 各一代幽灵），freshest-first 能兜住排序，但每代幽灵都是写触发轮的一笔串行开销。淘汰离线设备按钮可清。
4. **T7 的闸门在门口**：409 的拒绝发生在 `sync_apply_remote` 的 merge 之前（「本机有 176 项」是本机行数），不依赖 shadow；merge 层的 no-shadow 防线是第二道。两层叠加，事故场景双保险。

## 上述发现的修复（2026-11-08，与实测同日）

发现 1–3 连同 T5/T6 暴露的「重启后靠 60s 兜底才拉回」一起修了，全部落在 quire-core + 两壳：

| 修复 | 机制 | 落点 |
|---|---|---|
| 泵停摆自愈（发现 1） | server 的每次 job 投递失败即置「死亡标志」，serve 循环（非阻塞轮询，100ms 一查）退出**释放 5878 端口**；新 session 的 server 线程 bind 重试最长 120s，幽灵一退它就接管。半死从「只能重启 app」变成「下一个探针秒级自愈」 | quire-core `server.rs`（`dead` 标志 + 非阻塞 serve）+ `engine.rs`（bind 重试） |
| 幽灵行治理（发现 2/3） | 三层 TTL：未配对行（仅 hello 见过、从未赢过一轮）24h 淘汰；**配对行** 7 天沉默后自动轮不再拨（设备自己回来对账会补齐）；14 天沉默整行清出簿。手动「刷新」不受任何 TTL 约束 | quire-core `engine.rs`（`PEER_*_SECS` + `auto_round_eligible` + `prune_peers`），两壳 pump 每秒/每次清理 |
| per-peer 并行轮（发现 2） | worker 每个轮次独立线程——死地址的超时只占它自己的线程，活设备不再排队。工作区写入仍经唯一 job 通道由 pump 串行化，协议语义不变 | quire-core `engine.rs` worker |
| 启动即对账（T6 慢） | 引擎启动后的第一次 pump/tick 对每个可拨 peer 跑一轮**完整 pull-merge-push**，重启后秒级拉回停机期的写入（原来 ~54s 等兜底） | 两壳 pump（gpui `sync_auto_tick` / compose `sync_pump` 的 `startup_synced`） |
| hello 入簿收紧（T7 探针残留） | `/sync/hello` 和出站 hello 对**从未见过的设备**记 `paired=false`：一轮成功（`SyncDone ok`）即晋升配对；否则 24h 淘汰。UDP 广播听说不变（ADR-0029 照旧） | quire-core `Job::Discovered{via_hello}` + 两壳 Discovered/SyncDone 处理 |

预期效果（对照本表 T1/T6）：T1 的队尾时延随并行轮消失（≈2-3s 量级，与 T2 靠齐）；T6 从 ~54s 压到重启后一个启动轮内（≈10s）；探针/幽灵行不再永久占簿。手机侧要吃到全部修复需 bump quire-core rev 重新出 APK。

## 复跑清单

1. 两台手机 `svc power stayon true` + app 前台；先跑步骤零 4 对 TCP 矩阵（`curl :5878/sync/info` ×2 + `toybox nc` ×2）。
2. 每台先 `curl :5878/sync/snapshot` 探 503——503 即引擎停摆，先 force-stop 重启 app 再测，否则全矩阵时延全废。
3. 桌面起 MCP（设置里开，或重启自带），拿 `mcp.json` 的 token。
4. 按 T1→T7 顺序执行，T1 之前先随便推一轮让簿里地址新鲜（否则 T1 首测吃满幽灵行队尾）。
5. 测试笔记标记务必唯一（qtdt*/ztqw* + 随机后缀），只动带标记的行。
