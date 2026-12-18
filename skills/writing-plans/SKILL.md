---
name: writing-plans
description: Write concise offline implementation plans with exact files and verification steps.
targets: both
---

# Writing Plans

Write plans that can execute deterministically without guesswork:
1. State goal, explicit non-goals, and any conflicting doc or design decisions requiring approval.
2. Break work into small ordered vertical slices with exact file paths, key structs/signatures, and edge cases.
3. Pair every slice with runnable verification commands and expected pass criteria.
4. Keep plans local in the repo/vault plan location; never require an external issue tracker.
