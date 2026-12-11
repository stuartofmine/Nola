> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../architecture/总体设计/VERSION_COMPATIBILITY.md)

# 长期记忆 v3 架构设计规范（四层记忆 × 混合 RRF 检索 × 双时间轴冲突消解）

> **状态**：已落地（Rust Core `nola-store` / `nola-modules` / `nola-engine` / `nola-app` + Web 记忆中心 9 语言）  
> **更新日期**：2026-12-11

---

## 1. 设计目标

1. **零外挂依赖的混合语义召回**：在单一 SQLite WAL 数据库（保持 `user_version = 2` 向下兼容）内同时运行 FTS5 BM25 与向量余弦检索，通过 RRF（Reciprocal Rank Fusion）融合排序。
2. **保护 KV Cache 前缀命中率**：L0 核心画像在会话初始化时冻结注入，会话内不漂移；每轮动态召回的记忆仅以 ephemeral tail reminder 挂载。
3. **不脏、不打架、可审计**：写入前硬拦截 API Key / 私钥 / OTP / 重置密码链接；事实变更走双时间轴 `SUPERSEDE`（保留可追溯历史链）；支持 Sleep-Time 后台整理去重与自动提炼核心画像。

---

## 2. 四层记忆与数据模型

```mermaid
flowchart TB
    L0["L0 · Core Profile（核心画像，≤ 400 tokens）<br/>pinned / core_profile 高置信偏好与身份"]
    L1["L1 · Semantic（语义事实 & 偏好）<br/>带 entity、valid_from_ms / valid_until_ms"]
    L2["L2 · Episodic（情景时间线）<br/>会话与任务摘要，按 30d 半衰期自然衰减"]
    L3["L3 · Procedural（工作流习惯）<br/>纠偏经验与固定做法，180d 慢衰减"]
    Store["SQLite WAL (user_version = 2)<br/>memory_items + memory_fts + memory_embeddings + module_records(memory_meta)"]
    L0 & L1 & L2 & L3 --> Store
```

- **增量向量表（`memory_embeddings`）**：`(memory_id PRIMARY KEY, model, dims, vector_blob BLOB, updated_at_ms)`。
  - 默认内置零依赖 128 维双语词项 + 字符 3-gram 特征哈希向量（`compute_local_semantic_embedding`），写入 `upsert_memory` 时自动生成；同时支持通过 `upsert_memory_embedding` 接入本地/云端稠密 Embedding 模型。
- **双时间轴与核心画像元数据（`MemoryMetadata`）**：
  - `entity`: 实体/项目归属（可选）
  - `valid_from_ms` / `valid_until_ms`: 事实生效与失效时间戳
  - `provenance.supersedes` / `superseded_by`: 冲突替换链（支持 `GET /api/memory/{id}/history` 追溯完整演变过程）
  - `core_profile`: 是否纳入 L0 常驻核心画像

---

## 3. 混合检索、冲突消解与安全边界

1. **混合检索（`Store::hybrid_search_memories_rrf` + `recall_scoped_memories`）**：
   - 同时执行 `memory_fts`（BM25）与 `memory_embeddings`（Cosine Similarity），通过 `RRF (k = 60)` 融合，再叠加时间衰减、访问强化（`access_count`）、`importance` 与作用域权重。
   - 自动过滤已 `superseded_by` 或 `valid_until_ms <= now` 的过期记忆；云端模型路由自动屏蔽 `sensitivity == Sensitive` 记忆。
2. **凭证硬过滤（`is_sensitive_credential_memory`）**：
   - 拦截 `sk-*`、`ghp_*`、`github_pat_*`、`AIza*`、`AKIA*`、PEM 私钥、中英文 OTP 验证码与密码重置 Token，绝不落入长期记忆。
3. **四态冲突消解（`consolidate_fact`）**：
   - `NOOP`：高重合完全重复，直接保留原条目。
   - `UPDATE`：补充同一事实的细节，原地更新并保留 `created_at_ms`。
   - `SUPERSEDE`：同标题/同槽位事实更新（如居住城市、偏好变化），写入新 ID 并自动把旧条目置为 `superseded_by = new_id` + `valid_until_ms = now`。
   - `ADD`：全新事实直接入库。
4. **Sleep-Time 整理（`MemoryWorker::run_sleep_consolidation`）**：
   - 补齐缺失的 `memory_embeddings` 向量；
   - 归并近重复活跃记忆；
   - 将高置信（`>= 0.85`）、高重要（`>= 0.75`）、高频访问（`>= 3`）的偏好/流程自动晋升至 L0 `core_profile`（上限 12 条）。

---

## 4. 新增规范接口（Additive HTTP API）

- `GET /api/memory/core-profile`：返回编译后的 L0 `<user_core_profile>` 文本及构成条目。
- `POST /api/memory/consolidate`：执行一次 Sleep-Time 记忆整理，返回 `{ backfilledEmbeddings, mergedDuplicates, promotedCoreProfile }`。
- `GET /api/memory/{id}/history`：返回指定记忆的完整双时间轴修订链。
