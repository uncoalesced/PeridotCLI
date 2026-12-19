---
name: ponytail
description: Apply built-in minimal-code engineering discipline (default ultra, /ponytail).
targets: both
---

# Ponytail Engineering Mode

Built directly into Peridot CLI (`crates/agent/src/ponytail.rs`, default `ultra`):
- Use `/ponytail [off|lite|full|ultra|review|audit]` or say `stop ponytail` / `normal mode` to switch off.
- Six-rung ladder: skip unasked features -> reuse existing codebase helpers -> stdlib/platform -> installed deps -> one clear line -> minimum working code.
- Bug fixes: grep every caller first, fix root cause once in shared code.
- Never cut trust-boundary validation, data-loss prevention, security, accessibility, hardware calibration, or explicit user requirements.
- Mark deliberate simplifications as `shortcut: <the limit>, <when to upgrade>`.
- End replies with 1-2 lines naming what you skipped, did not check, and any risk.
