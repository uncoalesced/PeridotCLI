---
name: refactor-lean
description: Simplify duplicated or overly complex modules without changing public behavior or introducing abstractions prematurely.
targets: both
---

# Lean Refactoring

1. **Establish safety net:** Run existing tests before touching code.
2. **Remove duplication:** Merge identical helpers or data-driven variants into one clean function.
3. **Flatten nesting:** Use early returns and small single-purpose helpers.
4. **Cut dead weight:** Delete unused imports, uncalled helpers, and speculative flags.
5. **Re-verify:** Confirm every test passes with zero new compiler warnings.
