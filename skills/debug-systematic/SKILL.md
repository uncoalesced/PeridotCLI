---
name: debug-systematic
description: Root-cause debugging loop: reproduce, trace, isolate, instrument, fix once, and verify.
targets: both
---

# Systematic Debugging

1. **Reproduce first:** Run the exact failing command or test and read the full error from the root frame upward.
2. **Minimize:** Strip unrelated inputs/state to obtain the smallest deterministic reproducer.
3. **Trace backwards to origin:** Inspect callers, inputs, path canonicalization, env vars, and shared helpers rather than patching downstream symptoms.
4. **Instrument one hypothesis at a time:** If two blind fixes fail, add minimal temporary logging/assertions to falsify competing hypotheses, then remove probes.
5. **Condition-based waiting:** For flaky/timing bugs, replace arbitrary sleeps with polled predicates, bounded timeouts, and isolated temp dirs.
6. **Fix once & defend:** Fix the root cause in shared code, add a boundary guard where invalid state entered, and leave a regression test.
7. **Verify:** Re-run the failing test and surrounding suite; report exact observed output.
