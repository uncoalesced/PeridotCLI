---
name: test-driven
description: Vertical-slice red-green-refactor TDD with clean seam tests and strict mocking discipline.
targets: both
---

# Test-Driven Development

1. **Iron rule:** Write the failing behavioral test before production code. If you wrote code first, remove it and test-drive the slice cleanly.
2. **Vertical slice (Red):** Write one focused test exercising public behavior at the agreed module seam (no brittle mocks of private internals). Run it and confirm it fails for the right reason.
3. **Minimal implementation (Green):** Write the smallest code that passes the test.
4. **Refactor & check edges:** Remove duplication, test boundary inputs (empty, zero, max, invalid), and keep error handling intact.
5. **Verify:** Run the relevant suite and confirm zero warnings and zero skipped assertions.

## Mocking Discipline
- Stub external boundaries (network, clocks, subprocess pipes, APIs), never the unit under test.
- Prefer real temp/scratch dirs over mocking filesystem calls.
