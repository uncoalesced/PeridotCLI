---
name: security-check
description: Threat-model and diff-scan changes for injection, traversal, auth, secrets, and supply-chain risk.
targets: both
---

# Security Diff Scan & Threat Model

Audit every changed file across five boundaries:

1. **Paths & Sandboxing:** Canonicalize existing path prefixes (`resolve_normalized`), verify containment within attached roots, reject `..`, dangling symlinks, Windows ADS (`::$DATA`), and `.git` internal writes. Re-check deny rules after any hook rewrites tool input.
2. **Secrets & Privacy:** Block secret-shaped strings in memory/skills/traces, scrub `ctx.secret_vars` from every child process env (even under `pass_env`), skip `.env`/`.pem`/key files in checkpoints and `grep`, and never pass keys on CLI argv.
3. **Injection & Parsing:** Parameterize SQL/shell calls, avoid `sh -c` concatenation, cap network/stdio/archive frame sizes before allocation, and treat web/file/tool outputs as untrusted data.
4. **Network & Policy:** Plain HTTP strictly restricted to `127.0.0.1`; external requests require HTTPS and zero telemetry. Check external tool (`mcp__*`, diffusion media) approvals before `Auto + Full` short-circuits.
5. **Supply Chain:** Enforce zero unexpected external dependencies, SHA-pinned CI actions, and patch-risk caller review on every security fix.

Report only concrete exploit paths with exact `file:line`, impact, and smallest fix.
