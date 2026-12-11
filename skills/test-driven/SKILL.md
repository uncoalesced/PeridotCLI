---
name: test-driven
description: Build features or bug fixes test-first: write a failing regression test, implement the minimal fix, and verify green.
targets: both
---

# Test-Driven Development

1. **Red:** Write a focused unit or integration test that reproduces the missing behavior or bug. Run it and observe the expected failure.
2. **Green:** Write the smallest, cleanest implementation that makes the test pass.
3. **Refactor:** Remove duplication and keep edge-case guards intact.
4. **Verify:** Run the full test suite (`cargo test` / test runner) and confirm zero warnings and zero skipped assertions.
