> **兼容基线：Nola 2.0.0（统一 8-crate Rust 工作区与 `nola` 二进制；SQLite `user_version = 2`）。应用发布版本独立管理。此前 v1 数据格式不承诺兼容或自动转换；当前实现明确拒绝 `user_version = 1`，且不得删除、重建或静默改写原数据库。后续版本须维护已发布接口与数据兼容；破坏性变更必须有明确版本协商、升级说明和回归验收。数据库迁移必须可验证、可回滚并保护原始数据。外部服务协议沿用各自版本。**

# Security Policy

## Supported versions

Security fixes are applied to the default branch and the latest release line.

| Version | Supported |
|---|---|
| Latest `main` | ✅ |
| Older branches | ❌ |

## Reporting a vulnerability

Please do **not** open public issues for security vulnerabilities.

Use GitHub's private vulnerability reporting (Security Advisories) for this repository.  
If private reporting is unavailable, contact maintainers through private GitHub channels.

When reporting, include:

1. Affected component and version/commit
2. Reproduction steps or proof of concept
3. Impact assessment
4. Suggested mitigation (if available)

We will acknowledge reports as soon as possible and coordinate disclosure after a fix is prepared.
