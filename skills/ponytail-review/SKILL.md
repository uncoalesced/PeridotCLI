---
name: ponytail-review
description: Plain-English diff review ranked by correct, safe, load, tested, fast, and lean.
targets: both
disable-model-invocation: true
---

# Ponytail Diff Review

Run `/ponytail review` (read-only). Read the diff, callers, callees, tests, and README; state assumed load. Report concrete failure cases only across **Must fix**, **Should fix**, and **Nice to have**, each with: `What this is`, `Problem`, `Fix`, `If we skip it`. Respect `shortcut:` comments unless load crosses their stated limit. End with `Verdict:`, `Lean:`, and `Not checked:`.
