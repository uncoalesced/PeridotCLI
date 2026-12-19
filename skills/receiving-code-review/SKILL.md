---
name: receiving-code-review
description: Verify review feedback technically before editing; push back on flawed suggestions.
targets: both
---

# Receiving Code Review

1. Read each review comment alongside the live code and callers; never accept blindly or performatively apologize.
2. Confirm whether the issue actually reproduces, whether an invariant already prevents it, or whether it violates scope/MSRV/constraints.
3. Fix valid findings with the smallest root-cause edit plus a focused regression test.
4. Push back plainly with concrete evidence (`file:line` / command output) when a suggestion is incorrect or unnecessary.
