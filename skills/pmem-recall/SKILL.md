---
name: pmem-recall
description: Use project memory (`recall` and `memory_write`) before reading whole files or after architectural decisions.
targets: both
---

# Project Memory (`pmem`)

1. Start unfamiliar tasks with `recall` (`path`, `query`, or `topic`) to get freshness-checked modules, facts, and indexed symbol outlines in ~1,600 tokens.
2. When writing `.pmd` modules with `memory_write`:
   - Include exact `file:line` pointers inside the workspace.
   - Never reference secret files (`.env`, `*.pem`, `id_rsa`, etc.).
   - Keep sections concise and verify line numbers with `read` or `grep`.
