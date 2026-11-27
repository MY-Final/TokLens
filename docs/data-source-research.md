# 数据来源调研：十四个本地 AI 编程客户端

本文记录 TokLens 分阶段调研工作的**实际结果**：十四个客户端（分阶段补充）在本机（Windows）落地的本地用量数据来源、文件格式、
可获取字段、口径与限制。所有结论均来自本机真实数据的只读检查，未联网核实官方文档。
另有 Antigravity 的调研与接入记录，见文末；它已计入上述客户端集合（共十四个）。

## 0. 调研方法与合规说明

- 环境：Windows，`%USERPROFILE%`；客户端版本：Codex CLI `0.162.0-alpha.17.2`、Claude Code `2.1.294`、OpenCode `1.18.35`。
- 读取方式：全部**只读**。JSONL 用流式逐行解析；SQLite 使用 `file:<path>?mode=ro` 只读打开（不写、不建表、不 checkpoint WAL）。
- 数据处理：只提取**元数据与数值字段**（时间戳、标识、模型名、token 计数、成本）。正文、提示词、工具输出、
  会话标题、账号凭据一律不读取、不保存、不输出。路径在本文中脱敏为 `%USERPROFILE%`。
- 本文出现的会话标识一律截断为前 8 位。
- 原始数据未被修改（未写入、未移动、未删除任何客户端文件）。

证据统计（本次实测）：

| 数据源                                                   | 文件数                       | 体量        | 覆盖时间                 |
| -------------------------------------------------------- | ---------------------------- | ----------- | ------------------------ |
| `%USERPROFILE%\.codex\sessions`                          | 353 个 rollout JSONL         | 988.5 MB    | 2026-05-24 .. 2026-10-11 |
| `%USERPROFILE%\.codex\archived_sessions`                 | 24 个 rollout JSONL          | 8.5 MB      | 同上区间                 |
| `%USERPROFILE%\.codex\state_5.sqlite`                    | 1 个 SQLite                  | 2.8 MB      | 356 个线程               |
| `%USERPROFILE%\.claude\projects`                         | 103 个文件（72 个 `.jsonl`） | 30.9 MB     | 2026-06-05 .. 2026-10-08 |
| `%USERPROFILE%\.local\share\opencode\opencode.db`        | 1 个 SQLite（WAL）           | 1 186 MB    | 2026-08-10 .. 2026-10-09 |
| `%USERPROFILE%\.gemini\antigravity{,-cli}\conversations` | 7 个会话 SQLite（WAL）       | 单库 < 4 MB | 2026-11-25 .. 2026-11-27 |

## 1. 结论摘要

| 客户端      | 首选数据源                                             | 格式                             | 请求级 token 明细                                                    | 会话级聚合                                                | 项目维度                                                          | 成本                                  |
| ----------- | ------------------------------------------------------ | -------------------------------- | -------------------------------------------------------------------- | --------------------------------------------------------- | ----------------------------------------------------------------- | ------------------------------------- |
| Codex       | `state_5.sqlite` → `threads`；明细回落到 rollout JSONL | SQLite + JSONL（append-only）    | 有（`token_usage_record`，0.153.0+；更早为 `event_msg.token_count`） | 有（`tokens_used`，且 JSONL 有累计 `thread_token_usage`） | 有（`cwd`、`git_branch`、`git_origin_url`）                       | 无，需自建价格表                      |
| Claude Code | `projects/**/*.jsonl`                                  | JSONL（append-only，含重复写入） | 有（`message.usage.*`）                                              | 无聚合表（需自行聚合；`.claude.json` 仅"最后一次会话"）   | 有（每行 `cwd`、`gitBranch`；目录名是 cwd 变形）                  | 无（仅 `.claude.json` 的 `lastCost`） |
| OpenCode    | `opencode.db`                                          | SQLite（WAL）                    | 有（`message.data.tokens.*`）                                        | 有（`session` / `session_v2` 的 token 列与 `cost`）       | 有（`project.worktree`、`session.directory`、`message.path.cwd`） | 有（`cost`，客户端自算）              |

三个客户端都记录了**输入、输出、缓存读取**；**缓存写入**只有 Codex 与 Claude Code 有字段（OpenCode 本机数据全为 0）。
`请求级明细`都能拿到，但**去重口径差异很大**（见第 5 节），这是后续实现中最关键的一处风险。

## 2. Codex

### 2.1 数据路径

| 路径                                                                                    | 作用                | 说明                                                                                                                             |
| --------------------------------------------------------------------------------------- | ------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| `%USERPROFILE%\.codex\sessions\<年>\<月>\<日>\rollout-<ISO时间>-<thread_id>.jsonl`      | 主会话流水          | 353 个文件，988.5 MB，单文件最大 67.7 MB，最小 23.6 KB                                                                           |
| `%USERPROFILE%\.codex\sessions\...\rollout-<时间>-<thread_id>_<parent_thread_id>.jsonl` | 续接会话流水        | 文件名含两个 id；`session_meta.history_base.thread_id` 指向父线程                                                                |
| `%USERPROFILE%\.codex\archived_sessions\**\rollout-*.jsonl`                             | 归档会话            | 24 个文件，格式与 sessions 相同                                                                                                  |
| `%USERPROFILE%\.codex\state_5.sqlite`                                                   | 线程索引/聚合       | 表 `threads`（356 行），含 `tokens_used`、`model`、`cwd`、`git_branch`、`archived`、`cli_version`                                |
| `%USERPROFILE%\.codex\thread_history_1.sqlite`                                          | 投影（turn 时间线） | 表 `thread_turns`（1409 行，含 `started_at`/`completed_at`/`duration_ms`）、`thread_items`（38 399 行，含正文 JSON，**不使用**） |
| `%USERPROFILE%\.codex\session_index.jsonl`                                              | 轻量索引            | 仅 `{id, thread_name, updated_at}`，无 token 字段（`thread_name` 属正文，不使用）                                                |
| `%USERPROFILE%\.codex\logs_2.sqlite`                                                    | 运行日志            | `logs.feedback_log_body` 含自由文本，**不使用**                                                                                  |
| `%USERPROFILE%\.codex\history.jsonl`                                                    | 提示词历史          | `{session_id, ts, text}`，`text` 是提示词正文，**不使用**                                                                        |

### 2.2 证据（实测数字）

- 377 个 rollout 文件、19 379 条 `token_usage_record`、32 787 条 `event_msg.token_count`，解析错误 0。
- 行类型分布：`response_item` 107 513、`event_msg` 89 870、`token_usage_record` 19 360、`turn_context` 2 518、
  `world_state` 1 138、`session_meta` 413、`compacted` 119、`retained_context` 16。
- `threads` 表：356 行（327 未归档 / 29 已归档），`tokens_used` 合计 5 330 876 848，29 行 `tokens_used = 0`。
- 字段覆盖：
  easoning_output_tokens 与 cache_write_input_tokens 在 19 360/19 360 条记录中存在。
- token 合计（261 个含新格式的文件）：input 3 453 701 489、output 15 125 645、cached_input 3 338 992 199、cache_write 676 664、
  easoning_output 5 847 260、 otal 3 468 827 134；仅含旧格式的文件需另走 legacy 路径，故以上为下限。
- 累计单调性：`thread_token_usage.total_tokens` 在同一文件内**无下降**（0 处违例），可用于取"线程最终值"。
- 口径校验：19 379 条记录中 `input_tokens + output_tokens == total_tokens` **全部成立**；
  `cached_input_tokens <= input_tokens`、`reasoning_output_tokens <= output_tokens` 全部成立。

### 2.3 记录结构（`token_usage_record`，0.153.0+）

```text
{ "timestamp": ISO8601, "ordinal": n, "type": "token_usage_record",
  "payload": { "thread_id", "turn_id", "session_id", "root_turn_id", "response_id",
    "usage":               { input_tokens, cached_input_tokens, cache_write_input_tokens, output_tokens, reasoning_output_tokens, total_tokens },
    "turn_token_usage":    { 同上 6 个字段 },
    "thread_token_usage":  { 同上 6 个字段 } } }
```

旧格式（0.151.x 及更早，本机 80 个文件仅此路径）：

```text
{ "type": "event_msg",
  "payload": { "type": "token_count",
    "info": { "last_token_usage": {6 个字段}, "total_token_usage": {6 个字段}, "model_context_window": n } } }
```

`session_meta` 提供 `session_id`、`id`(=thread_id)、`timestamp`、`cwd`、`cli_version`、`originator`、`source`、
`base_instructions.provenance.model`、`git.{branch, commit_hash, repository_url}`；
`turn_context` 提供逐轮 `model`、`effort`、`cwd`、`workspace_roots`、`current_date`、`timezone`。

### 2.4 字段映射

| 目标字段   | 来源                                                                   | 等级     | 备注                                                                                   |
| ---------- | ---------------------------------------------------------------------- | -------- | -------------------------------------------------------------------------------------- |
| 会话 ID    | `payload.thread_id`（= `session_meta.id`）/ `payload.session_id`       | measured | 二者不同：356 线程 vs 192 个 `session_id`，**thread 粒度更细**；续接会产生新 thread_id |
| 时间       | 行级 `timestamp`、`state_5.threads.created_at_ms/updated_at_ms`        | measured | JSONL 为 ISO8601（UTC，`Z`）；SQLite 为毫秒时间戳                                      |
| 模型       | `turn_context.model`、`threads.model`                                  | measured | 记录的是本次运行实际使用的模型                                                         |
| 项目       | `turn_context.cwd`、`threads.cwd`、`payload.git.branch/repository_url` | measured | cwd 可直接映射到项目；`projects` 表另有 12 条项目记录                                  |
| 输入 token | `usage.input_tokens`（累计：`thread_token_usage.input_tokens`）        | measured | **已包含** `cached_input_tokens`（子集，不可相加）                                     |
| 输出 token | `usage.output_tokens`                                                  | measured | **已包含** `reasoning_output_tokens`（子集，不可相加）                                 |
| 缓存读取   | `usage.cached_input_tokens`                                            | measured | 命中缓存的输入部分                                                                     |
| 缓存写入   | `usage.cache_write_input_tokens`                                       | measured | 本机 19 385 条中 119 条非 0（合计 676 664），字段可用但命中很少                        |
| 推理 token | `usage.reasoning_output_tokens`                                        | measured | 输出子集，可单独展示                                                                   |
| 成本       | ——                                                                     | 不可得   | 客户端不记录价格；需 TokLens 内置价格表推导                                            |

### 2.5 限制与风险

1. **格式分界**：`token_usage_record` 自 `cli_version 0.153.0` 起出现；0.151.x 及更早只有 `event_msg.token_count`。
   本机 353 个文件（`sessions`）中：27 个只有新格式、74 个只有旧格式、252 个两者都有。解析必须双路径。
2. **两套记录同时存在时的关系（2026-10-11 补充实测，重要）**：同一文件里两套记录并非总是镜像关系。
   - 新格式窗口内的每条请求，旧格式会写一条数值相同的镜像事件；这些镜像必须丢弃，否则同一请求会被计两次。
   - 新格式开始之前的历史在混合文件里**只以旧格式存在**（本机 81 个混合文件出现了这种前缀），必须保留为明细。
   - 两个累计计数器起点不同：`thread_token_usage.total_tokens` 可能只覆盖新格式窗口（实测某线程仅 2,545,710），
     而 `total_token_usage` 覆盖整条旧格式链（同线程 34,754,480）。**线程总量必须取两者的最大值**，
     既不能相加，也不能固定偏向新格式。按最大值的口径与 Codex 自身 `state_5.sqlite` 的 `threads.tokens_used`
     对账：309 个有数据的线程中 307 个完全一致，剩余差值合计 331,155（0.006%）。
3. **续接会话**：8 个文件的 `history_base.thread_id != payload.id`，其 `thread_token_usage` 含继承的父线程累计值；
   本机这 8 个父线程都不在 `threads` 表中（未发现重复计数），但**一旦父线程仍存在同表，按行相加会重复计数**。
   必须按 thread_id 取"最终累计值"，禁止把多文件相加。
4. **`tokens_used` 存在滞后**：当前活跃线程 SQLite 值 4 799 144 vs JSONL 最终累计 4 941 884（差 142 740）；
   其余 7 个已完成线程两者完全一致。结论：SQLite 适合快速列表/筛选，精确值以 JSONL 累计计数器（见上一条）为准。
5. **体量大**：1 GB JSONL 全量解析约 8~10 秒（本机 Node 流式）；UI 首次扫描需异步 + 缓存。
6. **同目录存在敏感内容**：`thread_history_1.sqlite`、`logs_2.sqlite`、`history.jsonl`、`session_index.jsonl(thread_name)`
   含正文/提示词，采集实现必须严格限定到上述字段白名单。
7. **SQLite 为活跃 WAL 库**：必须以只读方式打开；`threads` 表另有 `title`/`preview`/`first_user_message` 等正文字段，禁止读取。

## 3. Claude Code

### 3.1 数据路径

| 路径                                                                            | 作用         | 说明                                                                                                                                                                                                                                                                                                |
| ------------------------------------------------------------------------------- | ------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `%USERPROFILE%\.claude\projects\<cwd 变形>\<sessionId>.jsonl`                   | 主会话转录   | 目录名是 cwd 的字符替换形式（如 `D--Repos-RuoYi-Vue`），不保证可逆；每行带 `cwd`，应以行内 `cwd` 为准                                                                                                                                                                                               |
| `%USERPROFILE%\.claude\projects\<cwd 变形>\<sessionId>\subagents\agent-*.jsonl` | 子代理转录   | 每个 Task 子代理一个文件，`isSidechain=true`；与主文件**无 message.id 重叠**                                                                                                                                                                                                                        |
| `%USERPROFILE%\.claude\projects\...\subagents\agent-*.meta.json`                | 子代理元数据 | 小文件（约 140 B）                                                                                                                                                                                                                                                                                  |
| `%USERPROFILE%\.claude.json`                                                    | 全局状态     | 含每个项目的 `lastTotalInputTokens`、`lastTotalOutputTokens`、`lastTotalCacheReadInputTokens`、`lastTotalCacheCreationInputTokens`、`lastCost`、`lastSessionId`、`lastModelUsage`（**仅最后一次会话**）；同文件含 `userID`、`machineID`、`mcpServers`，部分项目条目含提示词历史，**必须白名单读取** |
| `%USERPROFILE%\.claude\history.jsonl`                                           | 提示词历史   | `{display, pastedContents, timestamp, project, sessionId}`，`display`/`pastedContents` 属正文，**不使用**                                                                                                                                                                                           |
| `%USERPROFILE%\.claude\settings.json`                                           | 配置         | 仅 `env` 键，可能含凭据，**不读取值**                                                                                                                                                                                                                                                               |
| `%USERPROFILE%\.claude\{debug,backups,file-history,jobs,teams,plugins}`         | 辅助数据     | 与用量统计无关                                                                                                                                                                                                                                                                                      |
| `%USERPROFILE%\.claude\cache\`                                                  | 无用量缓存   | 仅有 `changelog.md` 等，无 `stats-cache.json`                                                                                                                                                                                                                                                       |

### 3.2 证据（实测数字）

- 72 个 `.jsonl`（14 个主目录 + 子代理目录），39 个唯一 `sessionId`；解析错误 0。
- `assistant` 行 4 956 条且**全部**含 `message.usage`；`user` 行 2 645 条；`isSidechain` 真 1 172 / 假 3 784（与文件位置一致：主文件全为 false，子代理文件全为 true）。
- **重复写入**：同一 `(sessionId, message.id)` 最多出现 15 次；本机 1 735 个唯一消息对应 4 956 行，即 1 531 个键被重复写入。
  抽样 218 个重复键，`(input, output, cache_read)` 值在重复之间**完全一致**（说明是重复落盘，而非流式增量）。
- 去重后合计：`input 32 817 400`、`output 1 172 759`、`cache_read 189 724 162`、`cache_creation 626 365`；
  其中主转录 `input 30 475 975 / output 899 067 / cache_read 176 526 850 / cache_creation 626 365`，
  子代理 `input 2 341 425 / output 273 692 / cache_read 13 197 312 / cache_creation 0`。
- 版本跨度 `2.1.161 .. 2.1.294`；模型值含 `deepseek-v4-flash`、`claude-sonnet-5`、`claude-opus-5`、`<synthetic>` 等（代理/自定义模型名）。
- `usage.cache_creation.ephemeral_5m_input_tokens` / `ephemeral_1h_input_tokens` 在 136 行非 0；`usage.iterations` 仅 3 行非空。

### 3.3 记录结构（`type = "assistant"`）

```text
{ "type": "assistant", "uuid", "parentUuid", "sessionId", "timestamp", "cwd", "gitBranch",
  "version", "userType", "isSidechain", "message": {
      "id", "model", "stop_reason", "type",
      "usage": { "input_tokens", "output_tokens", "cache_read_input_tokens", "cache_creation_input_tokens",
                 "service_tier", "speed", "inference_geo",
                 "cache_creation": { "ephemeral_5m_input_tokens", "ephemeral_1h_input_tokens" },
                 "server_tool_use": { "web_fetch_requests", "web_search_requests" },
                 "iterations": [ ... ] } } }
```

其他行类型：`user`（2 645 行）、`system`、`queue-operation`、`attachment`、`ai-title`、`custom-title`、`last-prompt`、`mode`。
这些行不含 token 用量，但 `mode`/`system`/`attachment` 可用于辅助时间线。

### 3.4 字段映射

| 目标字段   | 来源                                                                               | 等级                                               | 备注                                                   |
| ---------- | ---------------------------------------------------------------------------------- | -------------------------------------------------- | ------------------------------------------------------ |
| 会话 ID    | `sessionId`（行级）                                                                | measured                                           | 主文件与子代理文件共享同一 `sessionId`                 |
| 请求标识   | `message.id`                                                                       | measured                                           | 去重主键（配合 `sessionId`）                           |
| 时间       | `timestamp`（ISO8601，UTC `Z`）                                                    | measured                                           | 每条 assistant 记录一个时间点                          |
| 模型       | `message.model`                                                                    | measured                                           | 含代理模型名与 `<synthetic>`（合成消息，需过滤或标记） |
| 项目       | `cwd`（推荐）、`gitBranch`；目录名为辅助                                           | measured                                           | 目录名不可靠可逆，行内 `cwd` 才是准值                  |
| 输入 token | `message.usage.input_tokens`                                                       | measured                                           | 与缓存读取/写入**不重叠**（Anthropic 语义）            |
| 输出 token | `message.usage.output_tokens`                                                      | measured                                           | 与 input 不重叠                                        |
| 缓存读取   | `message.usage.cache_read_input_tokens`                                            | measured                                           | 独立字段                                               |
| 缓存写入   | `message.usage.cache_creation_input_tokens`（细分见 `cache_creation.ephemeral_*`） | measured                                           | 本机 5m/1h 细分仅 136 行非 0                           |
| 子代理用量 | 同字段，来自 `subagents/agent-*.jsonl`                                             | measured                                           | 需与主转录合并统计，但注意按会话区分                   |
| 成本       | ——                                                                                 | 不可得（除 `.claude.json` 的 `lastCost` 单会话值） | 需价格表推导                                           |

### 3.5 限制与风险

1. **重复写入必须去重**：不去重会把本机总量高估约 2.9 倍（4 956 行 → 1 735 条唯一消息）。
2. **无会话级聚合表**：`session`/`sessionId` 级指标需自行聚合；`.claude.json` 只有"最后一次会话"的快照，不能当历史。
3. **子代理用量在独立文件**：只读主转录会漏掉约 7% 的输入与 23% 的输出（本机比例）。
4. **正文无处不在**：`user`/`assistant` 行的 `message.content`、`history.jsonl`、部分项目配置都含正文，必须字段白名单化。
5. **可能存在自动清理**：`%USERPROFILE%\.claude\.last-cleanup` 记录了 `2026-10-08T15:01:59Z` 的清理动作，
   本机最早会话为 2026-06-05。**历史深度是否受保留策略限制尚未确认**（需继续观察或查文档）。
6. **无成本字段**，且存在代理/自定义模型名（`deepseek-v4-flash` 等），价格表若只覆盖官方模型会大面积"未定价"。

## 4. OpenCode

### 4.1 数据路径

| 路径                                                                  | 作用                        | 说明                                                                        |
| --------------------------------------------------------------------- | --------------------------- | --------------------------------------------------------------------------- |
| `%USERPROFILE%\.local\share\opencode\opencode.db`                     | **主数据库**（SQLite，WAL） | 1 186 MB；`journal_mode=wal`；最后写入 2026-10-11                           |
| `%USERPROFILE%\.local\share\opencode\storage\session_diff\ses_*.json` | 会话 diff 占位              | 均为 2 B 空对象；旧 JSON 存储已迁移到 SQLite（`kv` 中有 `migration.v1-v2`） |
| `%USERPROFILE%\.local\share\opencode\log\*.log`                       | 运行日志（10.5 MB）         | 非统计必需                                                                  |
| `%USERPROFILE%\.local\share\opencode\snapshot\`                       | 文件快照（431 个文件）      | 与 token 统计无关                                                           |
| `%USERPROFILE%\.config\opencode\`                                     | 配置与插件                  | `auth.json` 等含凭据，**不读取**                                            |

数据库表（只读列出）：

| 表                                           | 行数         | 用途                                                                                                                                                                                                    |
| -------------------------------------------- | ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `session` / `session_v2`                     | 49 / 48      | 会话聚合：`tokens_input/output/reasoning/cache_read/cache_write`、`cost`、`model`、`version`、`parent_id`、`directory`、`time_created/updated/archived`                                                 |
| `message`                                    | 5 776        | 逐条消息 JSON（`data`）：`tokens.{input,output,reasoning,cache.read,cache.write,total}`、`cost`、`modelID`、`providerID`、`variant`、`mode`、`agent`、`time.created/completed`、`path.cwd/root`、`role` |
| `part`                                       | 23 141       | 内容片段（text/tool/step-start/step-finish/...），**不使用**                                                                                                                                            |
| `project` / `project_directory` / `worktree` | 21 / 18 / 17 | 项目维度：`worktree`、`vcs`、`time_active`                                                                                                                                                              |
| `session_message`                            | 5 807        | 会话事件流：`type`(assistant/user/system/compaction/synthetic/idle) + 自增 `seq`                                                                                                                        |
| `event` / `event_sequence`                   | 348 / 50     | 事件溯源（仅 2 个聚合），不可作为水位                                                                                                                                                                   |
| `credential` / `account` / `account_state`   | 3 / 0 / 0    | 凭据，**禁止读取**                                                                                                                                                                                      |

### 4.2 证据（实测数字）

- `session` 合计：`input 16 997 781`、`output 1 468 457`、`reasoning 1 006 064`、`cache_read 1 284 944 667`、`cache_write 0`、`cost 4.93`；
  `session_v2` 为 `16 697 113 / 1 455 035 / 1 006 083 / 1 284 178 075 / 0 / 4.93`。两表 47 行重叠且 token 值**完全一致**（0 行不一致）。
- 一致性：抽 8 个会话，`session.tokens_input/output/cache_read` 与 `message` 表按会话求和**逐字段完全相等**；
  说明会话列是消息的物化聚合，二者不可相加。
- 口径校验：5 232 条消息含 `tokens.total`，`total == input + output + reasoning + cache.read` **全部成立**（0 处不一致）。
- 抽样 4 000 条消息：`message.data.tokens.cache.write` 全为 0；`cost` 仅 3 798 条 assistant 消息有值（0 ~ 0.0916）。
- `parent_id` 非空的会话 20/49（子代理/嵌套会话）；已归档 1 个。
- 版本列出现 `1.18.16 .. 1.18.34` 与 `2.0.22`；模型列是 JSON 字符串（`{"id","providerID","variant"}`），
  消息里旧格式为扁平 `modelID`/`providerID`，新格式为嵌套 `model.modelID`（本机 202 条）。

### 4.3 字段映射

| 目标字段   | 来源                                                                       | 等级                  | 备注                                        |
| ---------- | -------------------------------------------------------------------------- | --------------------- | ------------------------------------------- |
| 会话 ID    | `session.id`（`ses_*`），父会话 `parent_id`                                | measured              | 子会话需标记，避免与父会话混淆              |
| 消息 ID    | `message.id`                                                               | measured              | 请求级主键                                  |
| 时间       | `session.time_created/updated`、`message.data.time.created/completed`      | measured              | 毫秒时间戳；有真实耗时（可推导时长）        |
| 模型       | `session.model`（JSON）、`message.data.modelID` + `providerID` + `variant` | measured              | 需解析 JSON，兼容扁平/嵌套两种写法          |
| 项目       | `session.directory`、`project.worktree`、`message.data.path.cwd/root`      | measured              | `project` 表另有 `vcs`、`time_active`       |
| 输入 token | `session.tokens_input` / `message.data.tokens.input`                       | measured              | 与缓存读取不重叠（见 total 公式）           |
| 输出 token | `session.tokens_output` / `message.data.tokens.output`                     | measured              |                                             |
| 推理 token | `session.tokens_reasoning` / `message.data.tokens.reasoning`               | measured              | 独立字段，非 `output` 子集                  |
| 缓存读取   | `session.tokens_cache_read` / `message.data.tokens.cache.read`             | measured              | 本机占比最大（1.28 B）                      |
| 缓存写入   | `session.tokens_cache_write` / `message.data.tokens.cache.write`           | measured              | 本机全 0，需按客户端/供应商确认             |
| 成本       | `session.cost` / `message.data.cost`                                       | derived（客户端自算） | 客户端按 provider 价位计算，币种/精度需确认 |

### 4.4 限制与风险

1. **双表并存**：`session` 与 `session_v2` 在迁移期同时存在且内容基本一致，**绝对不能相加**；
   应"按 id 合并，优先 `session_v2`，缺失则回落到 `session`"（本机各有 1~2 行独有）。
2. **SQLite 活跃写入**：WAL 模式、应用运行时会持续写入；必须以只读打开，必要时先复制快照（需用户显式同意）再解析。
3. **`data` 是大 JSON**：`message.data`、`part.data`、`session_message.data` 内含正文，必须只取白名单字段。
4. **旧版 JSON 存储已迁移**：本机没有历史 JSON 存储可读；若目标机器是旧版本 OpenCode，需要额外适配 `storage/session|message|part` 目录结构（本机无样本，**未验证**）。
5. **`event` 表覆盖不全**（仅 2 个聚合），不能作为增量水位；应使用 `session.time_updated` 与 `message.time_updated`。

### 4.5 大库读取方式（2026-10-20）

本机 OpenCode 库已从 1 186 MB 增长到 **2 172 809 216 字节**（530 471 页 × 4 096，`session` 1 091 行、`session_v2` 1 029 行、`message` 44 634 行），`message.data` 大 JSON 是主要体积来源。
`rusqlite::deserialize_read_exact` 需要一次性 `sqlite3_malloc64` 整库镜像，而 SQLite 的 `SQLITE_MAX_ALLOCATION_SIZE` 为 2 147 483 391 字节，**超过该上限的库必然返回 `SQLITE_NOMEM`**（与机器内存是否充足无关，本机 63.7 GB 内存、22 GB 空闲时同样失败）。
改为客户端运行时就地只读打开（`file:...?mode=ro` 等价的只读标志），按需读取页面，峰值内存 2 078 MB → 75 MB。
只读连接在客户端未运行时（`-wal` / `-shm` 缺失）会自行创建这两个旁车文件，与"不在客户端目录落文件"的约束冲突，因此仅在客户端持有该库时使用，其余情况回退内存快照。
就地读取会像任何 SQLite 读者一样在共享内存索引里写一条读标记；主库与 WAL 逐字节不变。

### 4.6 消息表迁移（2026-10-20）

客户端自 2026-10-18 00:56（+08:00）起把请求明细写入 `session_message` 表，`message` 表冻结为迁移前的历史：
本机 `message` 表最后写入 2026-10-18 00:49:57、`session` 表 00:53:17，而 `session_message` 与 `session_v2` 持续写入。
`opencode.log` 中同一时刻执行了 `20261007190000_azure_cli_external_credential` 与 `20261010180456_project_time_archived`
两个 database migration，之后写入目标切换。只读旧表的采集器会从此漏掉全部新请求。

两表 id 空间一致，可安全并集（本机 `message` 4 105 行、`session_message` 3 293 行、交集 2 327 行，交集 token 值逐条相同）：
`message` 独有 1 778 行是迁移前历史，`session_message` 独有 966 行是迁移后新增。

| 字段     | `message`（旧）                                         | `session_message`（新）                                                                                |
| -------- | ------------------------------------------------------- | ------------------------------------------------------------------------------------------------------ |
| 消息种类 | `data.role`                                             | `type` 列：assistant / user / system / compaction / synthetic / idle / agent-switched / model-switched |
| 模型     | `data.modelID` + `data.providerID`（扁平）              | `data.model.id` + `data.model.providerID`（嵌套）                                                      |
| `tokens` | `{input,output,reasoning,cache.read,cache.write,total}` | `{input,output,reasoning,cache.read,cache.write}`，**没有 `total`**                                    |
| 时间     | `data.time.created/completed`                           | 同上，另有 `data.time.streamed`                                                                        |

- `total == input + output + reasoning + cache.read` 在新表同样成立（抽样比对旧表重叠行，`total` 逐条相等）。
- 2 870 条 assistant 中只有 2 条没有用量（进行中或失败重试）；`compaction` 是真实的模型调用，携带用量时同样计入（1 条）。
- `session_message.session_id` 全部命中 `session_v2.id`（57/57），明细能挂到会话上。
- 会话累计与明细求和的偏差：52/57 个会话逐条相等，其余 5 个合计偏差 0.52%（客户端累计快照与逐条求和的时点差）。

## 5. 字段可得性总结（十四个客户端；本节为初始 Codex / Claude Code / OpenCode 三客户端对照）

| 能力             | Codex                                                     | Claude Code                                          | OpenCode                             |
| ---------------- | --------------------------------------------------------- | ---------------------------------------------------- | ------------------------------------ |
| 请求级输入 token | 实测（`usage.input_tokens`，含缓存）                      | 实测（`usage.input_tokens`，不含缓存）               | 实测（`tokens.input`）               |
| 请求级输出 token | 实测（`usage.output_tokens`，含推理）                     | 实测（`usage.output_tokens`）                        | 实测（`tokens.output`，推理单列）    |
| 请求级缓存读取   | 实测（`cached_input_tokens`，**是 input 子集**）          | 实测（`cache_read_input_tokens`，独立）              | 实测（`cache.read`，独立）           |
| 请求级缓存写入   | 实测（`cache_write_input_tokens`，本机仅 119 条非 0）     | 实测（`cache_creation_input_tokens`，含 5m/1h 细分） | 实测（`cache.write`，本机 0）        |
| 会话级累计       | 实测（`thread_token_usage` 累计 + `threads.tokens_used`） | 需自行聚合                                           | 实测（`session.tokens_*`）           |
| 模型             | 实测（含 effort）                                         | 实测                                                 | 实测（含 provider/variant）          |
| 项目             | 实测（cwd + git 信息）                                    | 实测（cwd + gitBranch）                              | 实测（directory + project.worktree） |
| 成本             | **不可得**                                                | **不可得**（仅 `.claude.json` 单会话 `lastCost`）    | 实测（客户端自算，币种待确认）       |
| 请求耗时         | 可推导（`turn_context` + 事件时序）                       | 可推导（相邻 timestamp 差）                          | 实测（`time.created/completed`）     |
| 消息正文         | 有（**不采集**）                                          | 有（**不采集**）                                     | 有（**不采集**）                     |

可靠推导 vs 不可得：

- **可靠推导**：会话时长（`thread_turns.duration_ms` / `time.created~completed` / 相邻事件间隔）；成本（价格表 × token，须标注为 `derived`，且必须能提示"未定价模型"）；缓存命中率（`cache_read ÷ (input + cache_read)`，仅在口径澄清后）。
- **不可得**：客户端计费的真实现金金额（除 OpenCode 自算值）；超出本地记录范围的请求（含被客户端清理的历史）；被代理/中转改写后的真实供应商用量。

## 6. 历史导入、增量同步、去重、升级兼容评估

### 6.1 历史导入

- 一次性全量扫描：Codex 约 1 GB JSONL（本机 8~10 s 流式解析）——建议**优先走 `state_5.sqlite.threads` 快速填充列表**，
  再按需对单线程解析 JSONL 取精确值；Claude Code 31 MB（亚秒级，直接全量）；OpenCode 直接查询 SQLite 聚合列（最快）。
- 导入必须幂等：以唯一键 upsert，重复执行不产生新记录。
- 导入上限应可见：UI 需要展示"扫描到的客户端/会话/未解析记录数"，而不是静默丢弃。

### 6.2 增量同步

| 客户端      | 增量依据                                                        | 说明                                                                                                                            |
| ----------- | --------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| Codex       | 文件 `mtime + size`，文件内按 `ordinal` / 字节偏移续读          | rollout 为 append-only；`thread_history_1.thread_history_projection_state` 里 `next_rollout_byte_offset` 证明客户端也采用该策略 |
| Claude Code | 文件 `mtime + size`，按行续读；`(sessionId, message.id)` upsert | 同一 message 会被重复写入，不能只按行号追加                                                                                     |
| OpenCode    | `session.time_updated` / `message.time_updated`（毫秒）         | SQLite 可直接增量查询；表 `event` 不完整，不要依赖                                                                              |

### 6.3 去重（最关键）

| 客户端      | 唯一键                              | 取值规则                                                             | 反例（会造成重复计数）                                              |
| ----------- | ----------------------------------- | -------------------------------------------------------------------- | ------------------------------------------------------------------- |
| Codex       | `thread_id`（+ `response_id` 明细） | 每线程取"最终累计 `thread_token_usage`"；请求级按 `response_id` 去重 | 多文件相加；把 `total_token_usage` 与 `token_usage_record` 同时累加 |
| Claude Code | `(sessionId, message.id)`           | 重复出现时保留任意一条（值一致）                                     | 按行累加（本机高估 ~2.9 倍）                                        |
| OpenCode    | `message.id`                        | 以 `message` 明细为事实源，`session.tokens_*` 作为聚合缓存           | `session` + `session_v2` 相加；session 列与 message 求和相加        |

### 6.4 升级兼容

- **Codex**：`token_usage_record`（≥0.153.0）与 `event_msg.token_count`（≤0.151.x）双路径解析；两者字段名相同，可复用同一映射；
  需容忍新行类型（`world_state`、`retained_context`、`compacted`）与新增字段。
- **Claude Code**：23 个版本共存的字段稳定（`message.usage.*` 一直在）；新增 `cache_creation.ephemeral_*`、`iterations[]`、
  `<synthetic>` 模型值，应按"未知字段忽略、未知模型标记"处理。
- **OpenCode**：`session` → `session_v2` 迁移 + 模型字段扁平→嵌套，需要"并表 + 双写法解析"；
  表结构由 `migration` 表（48 条迁移记录）驱动，读取方应做列存在性检测（`PRAGMA table_info`）而不是硬编码。
- 通用建议：解析层只依赖白名单字段，字段缺失按"缺失"处理并在 UI 显示"未解析/未识别"计数。

## 7. 无法确认 / 待验证事项

1. Codex `threads.tokens_used` 对**活跃线程**存在滞后（本机差 142 740），需确认是写入节流还是口径差异；
   若要用 SQLite 出精确值，必须做一次"活跃线程回落到 JSONL"的处理。
2. Codex 续接会话（`history_base`）在"父线程仍存在"的场景是否会重复计数——本机 8 例父线程均已不在 `threads` 表中，无法证伪。
3. Claude Code 的历史保留策略：`.last-cleanup` 存在，但**清理周期与是否删除转录文件未确认**（无法从本机数据判定）。
4. Claude Code `usage.iterations` 语义（仅 3 条非空）未确认，暂不纳入口径。
5. OpenCode `cost` 的币种与定价来源未确认（`providerID` 含自建中转，如 `kuncode`、`chain888`、`opencode-go`）。
6. OpenCode 旧版本（JSON `storage/` 结构）的样本在本机不存在，兼容方案未经验证。
7. 三个客户端在本机都通过**第三方中转/代理**使用自定义模型名（`deepseek-flash`、`mimo-v2.5-pro` 等），
   官方价格表无法覆盖；成本口径与价格表来源必须由项目显式决策（见 `docs/data-metrics.md` E3）。
8. 以上结论均为本机单机实测（3 个客户端的当前版本），**未与官方文档交叉验证**，也未覆盖 macOS/Linux 的路径差异。

## 8. 建议的下一步（仍不写采集代码）

1. 先定义归一化映射与去重键（对应 `docs/architecture.md` 第 4 节），并把本文第 6.3 节的唯一键写入 `docs/data-metrics.md`。
2. 决策读取策略：Codex "SQLite 快路径 + JSONL 精确值"、Claude Code "JSONL 全量去重"、OpenCode "SQLite 直查"。
3. 定义 fixture 规范：从上述结构派生**手工构造**的去敏样本（禁止复制真实会话），覆盖旧/新格式、续接会话、重复写入、缺失字段。
4. 决策成本口径：价格表来源、自定义/中转模型的"未定价"表现、币种与精度（`docs/data-metrics.md` 第 5、7 节）。
5. 明确隐私边界：实现时只允许读取本文列出的白名单字段，禁止读取 `thread_items`、`part`、`message.content`、`history.jsonl`、`*.json` 凭据。

## 9. DSH 补充调研（2026-10-11）

用户确认 DSH 指 deepseek-hermes。本机 `~/.dsh/sessions` 存在 8 份 `session.jsonl.zstd` 与 4 份 `session.v4.jsonl.zstd`；版本化文件是正式迁移后日志，先前误认为备份导致漏采。
核对本机 deepseek-harness 源码：`session-persistence-jsonl/src/format.ts` 定义 header / 文件布局，
`zstd.ts` 定义串联 checksummed Zstandard 帧；`core/session/src/types.ts` 定义 v0 / seq / time / seedLength；
`llm-deepseek/src/translate.ts` 表明 inputTokens 已扣除缓存命中、outputTokens 为 completion_tokens（含 reasoning）。
按客户端 token-meter 规则对 assistant/chunk 的早期 usage 与 assistant/message 的最终 usage 按 turn / step 替换；不统计打包文本 / 推理 chunk、标题 / 搜索插件的额外 LLM 调用。
该范围与已持久化核心请求日志一致，不能宣称覆盖 DSH 所有插件调用。token-meter 的客户端无关投影契约与 pi-ai 适配器也已核对；SQLite 后端未验证，未知持久化格式拒绝提交。
检查只输出字段形态与聚合数值，不输出会话正文、标题、系统提示词或凭据；未修改任何源文件。
旧版三客户端对账数字及缺失情况见 `data-model.md` 第 10 节。

再次核对已安装 DSH 源码（`D:/Apps/IDEs/DSH/deepseek-harness`）：`core/session/src/types.ts` 当前格式版本为 4；
`session-persistence-jsonl/src/format.ts` 定义 v0 无版本前缀、v1 起使用 `session.vN`，不应忽略较新代。
v0-to-v1 codec 保留 seedLength；v1-to-v2 codec 改为 isSeeded 与 inherited end-seed，v2-to-v3 / v3-to-v4 保持此物理边界。
`llm/token-meter/src/usage-projection.ts` 确认 v2–v4 内嵌 stream usage / assistant/attempt、最终 usage 优先与 retry-started 独立尝试。
用户确认公司电脑未统计文件为 `session.v4.jsonl.zstd`；仅确认格式，尚未访问其公司数据或对账会话数。

## Kimi Code — 本机数据与客户端契约（2026-10-11）

只读检查用户指定 `.kimi-code`：2 份会话 state 与 2 份 agent wire（协议 1.4 / 1.5）。
另有插件 state，仅含 enabled，不属于会话，按目录形状排除。
现代 state version 2 含 id / cwd / 毫秒时间；旧版无 id，workDir / ISO UTC 时间，
客户端迁移逻辑回退到完整 session_* 目录名。根目录由客户端 `KIMI_CODE_HOME` 配置覆盖。

证据来自已安装 kimi.exe 内嵌 JavaScript 的 provider adapter、addUsage、usageTotal、record 与 migration 代码，
只检索字段/函数契约，未运行客户端命令、未输出正文或凭据。
OpenAI adapter 的 inputOther = promptTokens - cached；Anthropic adapter 的 inputOther 与缓存字段独立。
usageTotal = inputOther + output + inputCacheRead + inputCacheCreation；record 默认 session scope，
turn scope 也计入会话累计，故 `usage.record` 是增量而非累计；相同 usage 值不可内容去重。
`token_counting.measured` / `turn_recorded` 是上下文长度，服务端镜像不重复扫描。

独立只读脚本与内存库导入对账：2 会话、2 usage、普通输入 31,422、输出 925、缓存读取 28,800、
缓存写入 0、规范总量 61,147；另一个会话无 usage，保留未知。没有未识别行。
这些是本次采样结果，不是固定 fixture；自动测试仅使用合成数据。

## Kimi Code — 当前版本 1.1 协议与工作目录摘要（2026-10-20）

客户端已把配置与会话迁到 `~/.kimi`（旧版是 `~/.kimi-code`），根目录按 `KIMI_CODE_HOME` > `~/.kimi/sessions` > `~/.kimi-code/sessions` 解析，优先用真实存在 `sessions` 的那个。
会话布局变为 `<工作目录摘要>/<会话 id>/wire.jsonl`，**没有** `state.json`，也没有旧版的 `agents/<agent>/` 分层。
每行是 `{"timestamp": 秒(小数), "message": {"type": ..., "payload": {...}}}`，顶层没有 `type`；协议头是 `{"type":"metadata","protocol_version":"1.1"}`。
用量在 `message.payload.token_usage`，键名是下划线形式 `input_other` / `output` / `input_cache_read` / `input_cache_creation`（1.4 / 1.5 是驼峰），语义不变：四个互不重叠的桶。
每条用量带 `payload.message_id`（形如 `chatcmpl-…`）作为去重键；数值是每次请求的增量（缓存读取在一轮内随前缀增长而变大，跨轮不累加）。
**1.1 不落盘模型**，也不记录项目路径；工作目录名是 `kimi.json` 里 `work_dirs[].path` 的 MD5 摘要，据此反查项目路径（4 个工作目录全部命中），摘要对不上时项目保持未知。
`context*.jsonl` 是会话正文与上下文长度估计（`token_count` 单调递增），不是用量来源，不读取。
本机只读样本：13 个会话目录、1 070 条用量，`input_other` 9 554 658、`output` 353 619、`input_cache_read` 87 865 280、`input_cache_creation` 0，规范总量 97 773 557，与逐条求和完全一致。
已知非用量消息类型：ContentPart / StepBegin / StatusUpdate / ToolCall / ToolResult / TurnBegin / ToolCallPart / ApprovalRequest / ApprovalResponse / StepInterrupted / CompactionBegin / CompactionEnd。

## Pi Desktop — 版本 3 会话文件（2026-10-20）

会话迁到 `~/.pi/agent/sessions`（旧版是 `~/.pi-desktop/sessions`），根目录按 `PI_DESKTOP_SESSIONS_DIR` > `~/.pi/agent/sessions` > `~/.pi-desktop/sessions` 解析。
文件头变成 `{"type":"session","version":3,"id":...,"timestamp":"ISO","cwd":...}`（旧版是 `schema:1` + `sessionId` + `createdAt`）。
消息行是 `{"type":"message","id":...,"parentId":...,"timestamp":纪元毫秒整数,"message":{"role","model","usage":{...}}}`，**时间戳是整数毫秒**（旧版是 ISO 字符串）。
用量键名也不同：`input` / `output` / `cacheRead` / `cacheWrite` / `reasoning` / `totalTokens`，`totalTokens = input + output + cacheRead + cacheWrite` 成立，推理是输出的子集。
`model_change` / `thinking_level_change` 事件不携带用量。
本机只读样本：1 个会话、13 条 assistant 用量，input 64 609、output 5 967（含推理 2 890）、cacheRead 260 224、cacheWrite 0、客户端总量 330 800，与四桶求和一致。

## MiMoCode — SQLite 与去重（2026-10-11）

本机用户指定 ~/.local/share/mimocode/mimocode.db 包含 session / message / part；
只读 schema 和 SQL JSON 投影确认 message.data.tokens 独立字段：input、output、reasoning、cache.read、cache.write、可选 total。
635 个 assistant 中 613 条有 total，全部满足 total = 五个桶之和；cache.read > input 出现 583 次，reasoning > output 出现 60 次。
已安装 Xiaomi MiMo app.asar/out/main/node.mjs 的 getUsage 函数确认 input 预先扣除缓存，output 预先扣除 reasoning；cache.write 独立计入。
MIMOCODE_DB 的绝对/相对覆盖与 XDG data 根同样由该模块确认。这里只检索安装源码中的字段契约，不执行客户端、不输出正文或凭据。

导入标记 claude_import 中 3 个会话的 message_ids 对应 17 个 assistant 副本；external_import 为空。
仅排除登记的导入消息，不因会话曾导入而丢弃其后续本地请求；纯导入会话不计入 MiMo。
独立只读 SQL 与采集器对账：14 个本地会话、618 个请求、input 3,581,156、output 198,576、
reasoning 25,596、cache.read 65,200,832、cache.write 0，总量 69,006,160。全库（含导入）会得到 70,582,900，差值来自外部副本。
MiMo cost 是 getUsage 按价格表计算，当前不作为客户端实测费用导入。

## Pi Desktop — schema 1 与物理操作账本（2026-10-11）

用户指定 ~/.pi-desktop/sessions 有一份 schema 1 JSONL：session header、message 行，统计来自 assistant.meta.usage。
本机 16 个 assistant operation，input 26,490、output（含推理）7,062、reasoning 1,843、cacheRead 320,896、cacheWrite 未提供。
全部满足 total = input + output + cacheRead + cacheWrite，总量 354,448；归一化普通 output 为 5,219，不重复加 reasoning。
一条未含 cacheRead，schema 中可选缓存字段按 native ledger 默认 0；不读取 blocks、system meta 中的 messageJson。

源码依据：[vastsa/PI-Desktop](https://github.com/vastsa/PI-Desktop/tree/f24984d69667243c4e763b7009e07015be6677d1)，
核对 packages/agent-runtime/src/agent-messages.ts（usageFromPi / usageToPi）、request-usage.ts、
packages/shared/src/message-usage.ts（addUsage）和 crates/host-core/src/sessions/usage.rs。
operationId 是物理请求，operations 是原子账本，父 aggregate 不得与子请求再相加；完整总量优先，legacy 未归属残差仍可加。
usageOrigin 当前约定 pi / legacy；costStatus 明确 reported / estimated / unknown，本机全部为 estimated，当前不导入 cost。
LobeHub XiaomiMiMo 对应小米品牌；其 Pi 标识为 Inflection AI，Pi Desktop 使用本地通用终端图标避免错标。
这些数字是本机只读时点快照；自动回归使用合成 fixture，无真实会话正文进入仓库。

## WorkBuddy — 5.2.6 输出事件用量（2026-10-12）

只读本机安装的 WorkBuddy 5.2.6 CLI 打包代码与 ~/.workbuddy/projects JSONL 的字段形状、数值；不保存或输出正文、凭据及真实事件 / 会话 ID。WorkBuddy 的 app-instance 将 WORKBUDDY_CONFIG_DIR 同时传给内部 CODEBUDDY_CONFIG_DIR，默认 ~/.workbuddy；TokLens 只尊重 WorkBuddy 自己的配置路径。

客户端 transformItemForSaveAsync 将 providerData.usage 经 normalizeUsageFormat 转成 message.usage；input item processor 只把一次 raw response 的 usage 挂在最后一个输出 item，随后累加到会话。getTotalUsage 遍历携带 usage 的历史项，不按对话轮次 ID 去重。

本机 30 个日志、781 个携带 usage 的原生输出事件：所有 totalTokens == inputTokens + outputTokens；规范 cached_tokens 来自 inputTokensDetails，reasoning_tokens 来自 outputTokensDetails。message.usage 镜像省略为零的缓存字段，故优先读 provider details 中的显式零。10 条记录 reasoning 超出 output，必须标为异常，不能改写原生总量。providerData.messageId 在 7 组事件复用且用量不同，conversationRequestId / traceId 跨多次调用复用；原生 item id 唯一，是本轮请求标识证据。

总原生输入 67,498,728、输出 458,995、客户端总量 67,957,723，message.usage 的缓存读取合计 24,698,540；此处只记录字段研究时的聚合计数，验收对账另记。session_usage.used / size 为上下文占用，不读取为消耗；usage-log.json 为技能 / MCP 活跃记录，不是 Token 账本。rawUsage.prompt_cache_miss_tokens 不是缓存创建计数，credit 非费用币种，均不导入。正文、工具输出、blobs、账号及心跳文件不纳入统计。

验收对账（2026-10-12）：通过 pnpm tauri dev 开启 WorkBuddy 并手动同步，导入 30 个会话 / 30 个文件 / 781 个请求，无法解析为 0。独立只读脚本按原生 (sessionId, id) 核对全部 781 条的时间、客户端总量及缓存 / 推理扣除后的分项，781/781 一致，客户端总量 67,957,723；无正文、真实标识或路径进入提交。采集开关在已有设置中显式开启，其他来源选择保留。

## Copilot CLI（2026-10-12）

本机安装包版本 1.0.91，默认 ~/.copilot；客户端尊重 COPILOT_HOME。session-store.db schema_version=8；sessions 有 3 行，assistant_usage_events 有 0 行。
只查询 sessions(id,cwd,created_at,updated_at) 和 assistant_usage_events(id,session_id,agent_id,parent_tool_call_id,model,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,reasoning_tokens,created_at)。不读取 summary、turns 正文、配置、账户、token_details_json、FTS 内容或工具输出。
安装包 app.js 的 FJt 原生用量适配将 inputTokensUncached 定义为 inputTokens − cacheReadTokens − cacheWriteTokens；tokenDetails 存在时 input 类为未缓存输入，显示输入为其加两种缓存。reasoning 是输出明细。统计当前依赖用量表规范数字列；混合模型 token_details_json 细粒度计费归属不展开，模型取行级 model，不使用计费模型替代。
三个 JSONL 会话各有一次 user.message / assistant.turn_start / session.error，没有成功调用用量；shutdown.modelMetrics 为空。currentTokens / systemTokens / conversationTokens / toolDefinitionsTokens 是上下文占用，不能纳入累计用量。JSONL 不与数据库镜像相加。
本机正数 Token 样本缺失，暂不能做正数实测对账；合成测试覆盖缓存、推理、零、缺失、溢出、负数、跨日、WAL 修正、幂等、旧格式和隐私。

### Copilot Agent Host 本机补充实测（2026-10-12）

已实测确认：CLI 的 `~/.copilot/session-store.db` 与 VS Code `%APPDATA%/Code/agentSessionData/*/session.db` 是两套 SQLite 存储；前者3个会话 / 0条 assistant_usage_events，SDK session-state 中还有一个未登记在前者的 Agent Host 会话。workspace client_name=vscode-agent-host；不能靠 producer=copilot-agent 区分 CLI 与 Host。
后者通过 session_metadata.defaultChatProviderData.sdkSessionId 关联 SDK ID；外层会话 ID 不同。3个 turns.event_id 全部对应 SDK user.message.id，3个 vscode.modelCall.apiCallId 全部对应 assistant.message.data.apiCallId；modelCall.eventId 和 SDK turnId 不能替代关联键。
已实测确认：SDK 有10个独立模型调用，Host库只持久化3个轮级用量。turnTokenTotals 合计 input314042 / output3372 / cached0；顶层最后调用合计98680 /2353。安装包累加器按模型分别累加 inputTokens/cacheReadTokens/outputTokens，证实顶层并非整轮总量。
已实测确认：globalStorage/agent-host.db 是会话目录（sessions 与 sessions_v2 为镜像），无用量计数；github.copilot-chat/session-store.db 为旧会话索引；agentSessionData 的 backing / migration 目录不等同独立会话。采集仅选择明确的 SDK 关联与用量，不用目录数量当会话数量。
推测待验证：非零 cachedTokens 与输入的包含关系、cost 的金额单位、不同客户端版本 / 非默认 Code 目录契约。当前采集不推断这些值；普通 workspace chatSessions 需要独立格式验证，未纳入本次修复。源数据库、事件含正文，解析只使用白名单字段，研究输出及仓库无正文样本。

| 数据源                      | 路径                                                                     | 可获取指标                                                       | 是否含正文          | 本次采集用途                   |
| --------------------------- | ------------------------------------------------------------------------ | ---------------------------------------------------------------- | ------------------- | ------------------------------ |
| Copilot CLI 索引 / 用量库   | `%USERPROFILE%/.copilot/session-store.db`（或 COPILOT_HOME）             | session / request / token / model / time；本机用量表为空         | 是，非白名单表 / 列 | 兼容既有 CLI 用量              |
| SDK 事件                    | `%USERPROFILE%/.copilot/session-state/*/events.jsonl`                    | session / apiCallId / model / ISO time；本机 Host 事件没有 usage | 是                  | 调用身份、模型、时间；跳过正文 |
| VS Code Agent Host 轮级用量 | `%APPDATA%/Code/agentSessionData/*/session.db`                           | 整轮 token；最后调用 token；SDK 关联                             | 是，草稿 / 编辑等表 | 关联 SDK，整轮与请求分别统计   |
| Agent Host 会话目录         | `%APPDATA%/Code/User/globalStorage/agent-host.db`                        | provider / session / 毫秒 time；无 token                         | 含标题等私密元数据  | 不作为用量来源                 |
| 旧 Copilot Chat 索引        | `%APPDATA%/Code/User/globalStorage/github.copilot-chat/session-store.db` | session / turn；本机无新用量表                                   | 是                  | 本次不采集                     |
| 普通 VS Code Chat 历史      | `%APPDATA%/Code/User/workspaceStorage/*/chatSessions/`                   | 部分 promptTokens / outputTokens 元数据；尚未核定完整口径        | 是                  | 待独立验证，不纳入本次修复     |

落地验证（2026-10-12）：TokLens 本机库已导入4个 Copilot 会话，3个旧会话用量未知；Host 会话整轮317414 Token。10条调用中3条有独立 Token，总和101033，其余7条为 NULL。桌面请求视图同样显示10条调用、101033已知 Token与7条未知，未把轮级聚合重复入请求表。

## Gemini CLI — journal 与字段关系（2026-10-13）

本机安装 @google/gemini-cli 0.63.0；只读安装bundle/chunk-RWBXO4OP.js契约与 ~/.gemini/tmp 项目日志元数据，不执行客户端、不输出正文。Storage.homedir(252011)、getGlobalGeminiDir(253177)说明GEMINI_CLI_HOME替代home后追加.gemini，GEMINI_DIR是常量并非环境配置；项目slug契约位于253037/253111，统计可直接发现tmp目录，无需重造slug。
日志回放契约：286299的$set.messages为全量替换，pushMessage同id替换整记录；286250–286268的$rewindTo删除目标及后续，目标未找到则清空。$set不能按新请求相加。项目路径来自directories或已核实.project_root，仅存项目元数据。排除antigravity；subagent元数据标旁链，不保存提示词。
recordMessageTokens(286643–286655)把prompt/candidates/cachedContent/thoughts/toolUse/total原样写input/output/cached/thoughts/tool/total；287027恢复metrics用prompt−cached，证明缓存含于输入。thoughts为独立输出，tool无已验证非零关系，不映射cache_write。
时点样本：10日志、28最终gemini记录，21次同ID全记录替换、11次$set.messages；input554736/output4196/thoughts15541/cached0/tool0/total574473，22条thoughts大于output。总量与原生total求和一致；非零cached关系来自安装契约，不能声称本机正样本验证。旧.json和sandbox-exec数据根未纳入。

## Grok CLI — 权威用量快照（2026-10-13）

本机版本1.0.50（version.json元数据）；grok.exe内嵌Paths文档明确GROK_HOME覆盖配置根，默认~/.grok。只读sessions/<编码cwd>/<会话>/usage.json、summary.json的身份/cwd/UTC时间，不读chat_history、reasoning密文、events、updates、prompt_context或账号信息。
安装exe用量展示字符串明确Input tokens包含cached、Output tokens包含reasoning；本机1会话/3轮/9次modelCalls，三个轮级total均等于input+output，且有正缓存/正推理子集。session与turns六计数合计对应：input233668/output3959/cacheRead142848/cacheCreation0/reasoning2202/total237627。规范input90820/output1757，与缓存、推理求和为237627。
cacheCreation无正样本，headless projector的独立cache creation语义不能直接套usage.json，暂unknown且不计入总量。costUsdTicks未交叉验证，本次不采集、不换算。
请求表每轮一条、键turnNumber，不把modelCalls展开为9条；会话total采用权威session值不叠加turns。endedAt是轮级记账发生时间，source_ref标timeBasis=turnEndedAt；不称单次调用开始。原生UTC时间含纳秒Z/+00:00，只确定性截断到毫秒。多会话关系未本机验证，覆盖不满足对应条件则partial。

## MCode — runtime-state 请求账本（2026-10-13）

只读已安装MCode app.asar内的代码契约及runtime-state.sqlite白名单；不读取原始raw/record_json、正文、费用或revision文件。dist/main/modules/local-runtime/data-dir.js:150–179、@mavis/config/dist/config.js:359–360确认MINIMAX_DATA_DIR > MAVIS_DATA_DIR > ~/.minimax；数据库为v2/sqlite/runtime-state.sqlite。
@mavis/local-runtime-v2/dist/infra/db/schema/usage.js:3–17确认id主键、model可NULL、五整数桶且无total列；usage/pi-usage.js:86–105原样写桶，119–121客户端缺失时存0，但TokLens遇NULL/缺列保持未知。@mavis/local-runtime/dist/usage/api.js:72–89明确input/cacheRead/cacheWrite独立及四桶total。
缓存正样本：主库17请求中16条cache_read>input；全部reasoning/cache_write为0，17模型均NULL。reasoning的非零包含关系未确认，不能把hasUsage的五桶“是否非空”判断冒充total契约；非零/缺失reasoning时output与total未知。
主库时点统计：1会话/17请求，input61869/output5675/cache_read814226/cache_write0/reasoning0，四桶881770。usage/repo/drizzle.js:132–136的fresh/goal summary total=input+output+reasoning、排除缓存，67544与TokLens差814226是已解释口径差，不是重复计数。
当时WAL非空，上述仅immutable主库研究值；最终运行对账使用collectors/sqlite_snapshot.rs校验已提交WAL内存镜像。SQLite账本无需正文activeRevision/generation，不复制多代历史、不回读正文补NULL模型。源主库/WAL/SHM只读，测试全部合成。

## Cline — 会话清单与逐轮明细（2026-10-20）

本机安装 Cline 4.1.25（VS Code 扩展 `saoudrizwan.claude-dev-4.1.25`，`dist/extension.js`）。只读 `~/.cline/data/sessions/<sessionId>/` 下的会话清单与消息文件，以及安装包内的目录解析与用量换算契约；不读会话正文、系统提示词、工具参数与 `db/sessions.db` 的正文列。
目录解析（安装包内 `nv()` / `dL()` / `xJ()`）：`CLINE_SESSION_DATA_DIR` > `CLINE_DATA_DIR/sessions` > `CLINE_DIR/data/sessions` > `~/.cline/data/sessions`；SQLite 索引在 `CLINE_DB_DATA_DIR`（默认 `<data>/db`），只含会话索引与父子关系，没有独立 Token 账本，因此不作为用量来源。
清单 `<sessionId>.json`：`session_id`、`started_at` / `ended_at`（UTC `Z`）、`provider`、`model`、`cwd` / `workspace_root`，以及 `metadata.usage`（`inputTokens` / `outputTokens` / `cacheReadTokens` / `cacheWriteTokens`）与 `metadata.aggregateUsage`（含子代理）。
消息文件 `<sessionId>.messages.json`（格式版本 1，`sdk/packages/core/docs/messages-contract-v1.md`）：每轮只有**最后一条 assistant 消息**带 `metrics`（`inputTokens` / `outputTokens` / `cacheReadTokens` / `cacheWriteTokens` / `cost`）与 `modelInfo.id`；`origin.parentThreadId` 给出父子会话；`agent` 取 `lead` / `subagent` / `teammate`。
字段关系（安装包证据）：客户端用 `tokensIn = inputTokens − cacheRead − cacheWrite` 生成旧口径汇总，说明缓存读写都在 `inputTokens` 内；换算输出时先扣掉推理再写盘（`outputTokens: Math.max(0, v.outputTokens − b)`），且不落盘独立推理计数，所以 `outputTokens` 是不含推理的文本输出。`inputTokenDetails` 同样把 `noCache` / `cacheRead` / `cacheWrite` 列为 `inputTokens.total` 的分项。
聚合语义（安装包证据）：`usage` 为会话自身累计值，`aggregateUsage = usage + 各子代理用量`，子代理另有独立会话目录；因此统计只用 `usage`，绝不再叠加 `aggregateUsage`。
时点样本（1 会话 / 10 条用量记录，模型 `cline-free/minimax-m3.1-flash`）：客户端 input167871（含 cacheRead142776、cacheWrite0）、output3460；逐条求和与清单累计值完全一致。归一化后未缓存 input25095、cache_read142776、cache_write0、output3460，规范总量 171331 = 客户端 input + output。
限制：一条用量明细对应一轮调用而非单次 HTTP 请求，重试与同轮多次模型调用无法逐次拆开；落盘格式不含推理计数，客户端也不自报总量；本机没有子代理与非零缓存写入样本，相关关系尚未本机验证。

## Antigravity — 会话 SQLite 与内嵌 protobuf 用量（2026-11-27，已接入）

本机安装 Antigravity 44.9.1，语言服务器为 `resources\bin\language_server.exe`（208 MB，Go 构建）。只读该二进制内嵌的 FileDescriptorProto 与 `%USERPROFILE%\.gemini\antigravity`、`%USERPROFILE%\.gemini\antigravity-cli` 下的会话库元数据；不执行客户端、不读取正文、不联网。二进制中存在 `ANTIGRAVITY_GEMINI_DIR`、`ANTIGRAVITY_APP_DATA_DIR` 等环境变量名，语义尚未验证；默认路径来自本机实测。

数据布局：每个会话一个 `conversations\<conversationId>.db`（SQLite + WAL，单库最大约 3.4 MB），本机 7 个库均有生成记录；`conversation_summaries.db` 存放标题、预览与全文索引（FTS 列含 user_body / agent_body），属于标题与正文字段，不接入；`brain\<id>` 是会话工作区文件；`antigravity-cli\implicit\*.pb` 是加密的内联补全记录（首字节不是 protobuf、gzip 或 zstd 魔数，无法解析）。CLI 的 `conversations` 本机为空，但目录结构与 IDE 相同。

每个会话库的关键表：`trajectory_meta`（trajectory_id、cascade_id、trajectory_type、source）、`steps`（idx、step_type、status、metadata、step_payload 等）、`gen_metadata`（idx、data）与 `trajectory_metadata_blob`（id、data）。`step_payload`、`render_info`、`task_details` 与 `brain` 下的文件均为正文，不读取。

从 language_server.exe 内嵌描述符解析出的字段（消息 / 字段号）：

- `CortexStepGeneratorMetadata`（`gen_metadata.data`）：1 chat_model、2 step_indices、3 planner_config、4 execution_id、5 error、8 mendel_experiment_ids、9 prompt_debug_str、10 has_ever_used_non_google_model、11 sensitivity_level。
- `ChatModelMetadata`：1 system_prompt、3 model（枚举）、4 usage、5 model_cost、9 chat_start_metadata、11 time_to_first_token、12 streaming_duration、19 response_model、21 model_display_name、22 response_model_full。
- `ModelUsageStats`：1 model、2 input_tokens、3 output_tokens、4 cache_write_tokens、5 cache_read_tokens、6 api_provider、7 message_id、8 response_header、9 thinking_output_tokens、10 response_output_tokens、11 response_id、12 provider_assigned_message_id、13 service_tier。
- `CortexStepMetadata`：1 created_at、6 viewable_at、7 finished_generating_at、8 completed_at、9 model_usage、11 generator_model、12 execution_id、32 started_at、26 internal_metadata。
- `CortexTrajectoryMetadata`：2 created_at、5 parent_conversation_id、6 root_conversation_id、7 workspace_uris（`file:///` URI）、17 nesting_depth、18 project_id。

请求粒度：`steps.step_type = 15` 是模型生成步，`status = 3` 为 DONE；`gen_metadata` 一行对应一次生成，`step_indices` 的首项即该生成步。本机 259 条生成记录与 259 个已完成生成步一一对应，`gen_metadata` 与 `steps.metadata.model_usage` 的分桶数值 259/259 完全一致（同一数据的两份副本）；另有 1 个 `status = 8`（GENERATING）的生成步尚无 usage，应在完成后由下一次同步纳入。其余步类型（14、101、132、17）不含 model_usage。采集只取一份：`gen_metadata` 取模型名与用量，`steps` 取 created_at / viewable_at / status，按 step 索引关联，禁止两表相加。`execution_id` 在同库重复出现 2–22 次，不能作为请求键；请求键为 `(conversation_id, step_index)`。

Token 关系（本机样本）：`output_tokens = thinking_output_tokens + response_output_tokens`，259/259 成立。`input_tokens` 不包含 `cache_read_tokens`：把 `ChatStartMetadata.context_window_metadata.estimated_tokens_used` 与 `input + cache_read` 对比，相关系数 0.995、恒定高约 0.6 万（上下文开销），与 `input` 单独对比没有该关系；据此推断 input 为未命中缓存的输入，cache_read 独立，但客户端未给出字段注释，接入时应把该关系记为未经官方契约确认。`cache_write_tokens` 本机全为 0，与 input 的关系未获正样本，不能把 0 当作缺失。客户端不落盘 total，`total_tokens` 只能由分桶求和（derived_from_buckets）；`model_cost` 在 259 条样本中均未出现，`ChatModelMetadata` 的 credit 字段是点数而非现金金额，本机没有可导入的费用值。

时点样本（7 个会话库、259 次生成，2026-11-25 01:45 .. 2026-11-27 08:29 UTC）：input2795702、output270131（thinking102794 + response167337）、cache_read35157862、cache_write0。模型按 `response_model` / `model_display_name` 区分：`gemini-4-hydrogen`（High / Medium）、`gemini-4-hydrogen-tiered-high`、`gemini-4-neon`（High / Medium）；`generator_model` 是 codeium 枚举（1525 / 1526 / 1530 / 1532 / 1533），枚举名是占位符，不作为显示名。

幂等与增量：沿用现有 `replace_client_snapshot` 全量快照，每个会话库登记为 `SourceFileKind::Sqlite`；扫描前后用 `sqlite_snapshot::signature` 校验主库与 WAL 指纹，源变化即放弃本次提交，读取失败的文件保留历史数据。当前 7 个库、单库不足 4 MB，全量重扫成本可接受；会话被删除时随快照消失，符合现有客户端语义。若未来库数量增长，可按文件指纹跳过未变化会话，但不改变去重键。

隐私与限制：只读 `trajectory_metadata_blob` 的 created_at / workspace_uris / parent_conversation_id / nesting_depth / project_id，`steps` 的 idx / step_type / status / metadata 白名单（1、6、7、9、11、12），以及 `gen_metadata` 的 chat_model 数值与模型名字段；`system_prompt`、`prompt_debug_str`、`step_payload`、`conversation_summaries` 的标题 / 预览 / FTS 列、`brain` 与 `implicit` 均不读取。`implicit` 的内联补全记录是加密二进制，无法统计；若其计费，Antigravity 总量会低估。CLI 本机无会话样本，两个根共用同一 schema；macOS / Linux 路径未验证。`@lobehub/icons` 5.23.0 已包含 `Antigravity` 图标。

接入结果：客户端标识 `antigravity`，口径 `antigravity.generation.v1`，采集器 `collectors/antigravity/{discovery,protobuf,parser,sync,tests}.rs` 与 `usage/normalize/antigravity.rs`，同时扫描 IDE 与 CLI 两个会话根。`protobuf` 只解出已登记字段，未知字段跳过，长度或计数越界即计为无法解析；会话总量由分桶换算，无法解析的生成记录使会话总量保持未知。未新增表、迁移、依赖或权限，费用换算继续不做。2026-11-27 关系核对时 287 个生成步中 `cache_read > input` 268 条、`output == thinking + response` 286/286 条；随后只读探针 7 个库 / 295 个生成步，0 条无法解析，规范总量 44932493（input2984686 + output208659 + reasoning119634 + cache_read41619514，cache_write0）。`cache_write` 正样本仍为 0；`implicit` 加密记录未统计。
