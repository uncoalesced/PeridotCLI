---
name: debug-systematic
description: Diagnose failing tests, panics, or runtime bugs by reproducing first, isolating root cause, and verifying after the fix.
targets: both
---

# Systematic Debugging

1. **Reproduce first:** Run the exact failing command or test before reading guesses.
2. **Trace the actual boundary:** Read the failing function, its callers, and the exact inputs/env involved.
3. **Form one clear hypothesis:** Check state, path canonicalization, error mapping, and edge cases (empty inputs, Windows paths, timeouts).
4. **Fix the root cause:** Never paper over symptoms with retries or silent fallbacks.
5. **Verify:** Re-run the failing test and surrounding suite; report observed output only.
