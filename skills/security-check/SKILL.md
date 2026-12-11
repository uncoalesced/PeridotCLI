---
name: security-check
description: Audit changes for path traversal, secret exposure, command injection, and unsafe network endpoints.
targets: both
---

# Security & Boundary Check

Verify every changed file against these invariants:
1. **Paths:** Canonicalize user/model-supplied paths and verify containment inside attached workspace roots (`..` and symlink escape checks).
2. **Secrets:** Never log, print, write to config, or pass API keys on command lines; redact keys in error strings and scrub them from child environments.
3. **Network:** Plain HTTP restricted to `127.0.0.1`; external requests require `https://` and zero background telemetry.
4. **File guards:** Secret files (`.env`, `*.pem`, `*.key`, `id_rsa*`) stay gated by approval and excluded from `grep` / `pmem` pointers.
