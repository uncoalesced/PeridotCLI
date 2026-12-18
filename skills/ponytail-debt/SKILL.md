---
name: ponytail-debt
description: Scan workspace for shortcut: and ponytail: deferral markers via peridot debt.
targets: both
disable-model-invocation: true
---

# Ponytail Debt Ledger

Run `/debt` (or `peridot debt [--cd DIR] [--json]`). Reports every `<file>:<line>, <limit>, <upgrade>` comment, skips prose false positives like `keyboard shortcut`, and flags entries missing an upgrade trigger as `no-trigger`.
