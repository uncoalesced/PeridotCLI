---
name: ponytail-audit
description: Whole-repo quality audit capped at 20 concrete findings (read-only).
targets: both
disable-model-invocation: true
---

# Ponytail Repo Audit

Run `/ponytail audit` (read-only). Map entry points, config, deps, and tests; trace input, auth, data writes, shared state, and background jobs end-to-end. Cap at 20 concrete findings across **Must fix**, **Should fix**, and **Nice to have**, respecting `shortcut:` limits. End with `Verdict:`, `Lean:`, and `Not checked:`.
