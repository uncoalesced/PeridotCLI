---
name: discernment-check
description: Verify factual claims, code changes, citations, and assumptions against concrete evidence before finishing a task.
---

# Discernment Check

Before declaring any task complete or presenting a high-stakes conclusion, pause and verify evidence rather than relying on fluency or memory.

## Checklist
1. **Separate observed facts from inference.** State explicitly what you ran or read, what you inferred, and what remains `not tested`.
2. **Ground every claim in tool output.** Do not claim tests pass, binaries build, links resolve, or APIs exist without reading current output in this session.
3. **Check edge cases and silent failures.** Look for empty inputs, path traversal, Windows vs POSIX line endings/URIs, permission bypasses, and swallowed errors.
4. **Verify citations and numbers.** When citing URLs, line numbers, PR numbers, or benchmarks, confirm them verbatim from primary output; mark unsupported claims `[[UNSOURCED]]`.
5. **Confirm scope and safety.** Verify no unintended files were modified, no secrets leaked, and no destructive or irreversible step ran without explicit approval.
