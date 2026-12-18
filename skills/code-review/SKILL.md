---
name: code-review
description: Two-axis diff review (Standards vs Spec) with severity-ranked concrete failure cases.
targets: both
---

# Two-Axis Code Review

Review changed code and its callers along two independent axes:

1. **Standards axis (correct, safe, load, tested, fast, lean):**
   - Bugs & edge cases (empty, zero, last item, UTF-8 boundaries, Windows/POSIX paths, time zones).
   - Security (path canonicalization, symlink/ADS escapes, secret redaction, hook arg-rewrite re-checks, loopback-only plain HTTP).
   - Scale & performance (unbounded lists, pipe deadlocks, repeated disk reads in loops, O(n^2) scans).
   - Missing test on risky branches/parsers/security logic.
   - Lean (dead helpers, unrequested abstractions, reuse existing repo helpers). Respect `shortcut:` comments unless expected load crosses their stated ceiling.
2. **Spec axis:** Does every requirement in the prompt/plan match what shipped, with zero unrequested scope creep?

## Output Format
Start with `What this change does:`. Group findings into **Must fix**, **Should fix**, **Nice to have** (numbered continuously). Each finding states: `What this is`, `Problem` (concrete failure case), `Fix`, and `If we skip it`. End with `Verdict:`, `Lean:`, and `Not checked:`. Change no code during review.
