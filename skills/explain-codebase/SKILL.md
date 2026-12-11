---
name: explain-codebase
description: Map an unfamiliar repository quickly using `pmem` recall, targeted `find`/`grep`, and symbol-level reads.
targets: both
---

# Codebase Walkthrough

1. Start with `recall` (or `ls` / `find`) to get the module layout and entrypoints instead of reading every file whole.
2. Read only the relevant functions/structs for the data flow you need to explain.
3. Ground every statement in exact observed file paths, line numbers, and symbol names.
4. Summarize: **Entrypoints -> Core Flow -> Storage/State -> External Boundaries**.
