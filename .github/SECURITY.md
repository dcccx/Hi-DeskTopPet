# Security Policy / 安全策略

## Supported versions / 支持版本

| Version | Supported |
|---|---|
| 0.1.x (v1.0 line) | ✅ |
| < 0.1 | ❌ |

## Reporting a vulnerability / 报告安全问题

**Please do NOT open a public issue for security problems.**
请**不要**为安全问题提交公开 Issue。

- Use GitHub's private vulnerability reporting: repository **Security → Advisories → Report a vulnerability**.
- Or contact the maintainer privately (see the repository profile / commit author).
- Include: affected version, Windows version, reproduction steps, impact, and any proof-of-concept.
- We aim to acknowledge within 72 hours and will coordinate a fix and disclosure timeline with you.

请通过 GitHub 仓库的 **Security → Advisories → Report a vulnerability** 私下报告，或直接联系维护者；
附上版本、系统版本、复现步骤与影响说明。我们通常会在 72 小时内确认，并与你协调修复与披露时间。

## Scope / 范围

In scope（重点关注）：

- **Extension sandbox escape**：扩展脚本突破 Worker 沙箱访问 DOM / 网络 / 文件 / 进程；
- **Permission broker bypass**：未声明或未获批的宿主能力被调用、审批绕过、`allow_always` 越权；
- **Path traversal / symlink escape**：`.petpack` 解包、皮肤 / 小工具 / 扩展目录读写越界；
- **Remote code / content execution**：扩展包内 HTML / 脚本在宿主上下文执行、`bridge.render` 视图树注入；
- **Secret leakage**：API Key 明文落盘 / 进日志 / 暴露给渲染进程或扩展；
- **Agent guardrail bypass**：危险命令强制确认绕过、工作目录越界、`http_fetch` 白名单绕过。

Out of scope（不在范围）：

- 需要用户本机管理员权限或已能直接读写用户文件的攻击；
- 用户显式信任并安装了带 `shell:exec` / `fs:write:appdata` 等高风险权限扩展后的预期行为；
- 第三方模型服务商 / 操作系统 / WebView2 自身漏洞（请报给对应厂商）；
- 理论风险但没有可复现影响的报告。

## Security model summary / 安全模型摘要

- **Rust side is the trust boundary**: extension permission checks, approval windows, agent tool execution,
  filesystem/command/network limits and audit logging all live in Rust (`permissions.rs`, `agent.rs`,
  `extensions.rs`). The frontend only forwards requests.
- **Sandboxed Worker**: extension scripts run in a Web Worker with dangerous globals removed; the only host
  object is a frozen `bridge` with JSON-only messages. No DOM, no `fetch`, no `eval` into the host page.
- **Explicit permissions**: manifests must declare capabilities from a 14-item allowlist; `shell:exec` requires
  per-call confirmation; medium/high-risk calls go through the approval window (60 s timeout → deny) and are
  recorded in the audit log.
- **Package scanning**: `.petpack` / `.petwidget` imports reject path traversal, symlinks, Windows reserved names,
  size/count limits and unknown manifest fields before anything is written to disk.
- **AI / Agent**: API keys are encrypted with Windows DPAPI; tool execution is restricted to the current pet's
  folder (`pets/<petId>/`); dangerous operations are always confirmed; network access uses an explicit allowlist (or explicit
  global-access mode with blocklist priority).
- **Downloads**: link-based `.petpack` downloads only accept HTTPS from `github.com` / `*.githubusercontent.com`,
  follow at most 6 redirects, cap at 100 MB, and still go through the full preview + permission confirmation.

See `docs/04-EXTENSION-SYSTEM.md` and `docs/13-EXTENSION-SDK.md` for details.
