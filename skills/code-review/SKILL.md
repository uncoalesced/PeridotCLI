---
name: code-review
description: Audit diffs or modules for correctness bugs, security boundaries, unnecessary duplication, and bloat.
targets: both
---

# Lean Code Review

Check every changed file along four axes:
1. **Correctness:** off-by-one, edge cases, error propagation, Windows path handling.
2. **Security:** path canonicalization under workspace root, secret-file guards, key redaction, loopback-only plain HTTP.
3. **Load & Performance:** avoid repeated disk hashes/reads inside loops; bound outputs.
4. **Simplicity:** no dead helpers, no duplicate functions, no unrequested abstractions.
