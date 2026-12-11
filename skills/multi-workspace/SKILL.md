---
name: multi-workspace
description: Coordinate reads, searches, and edits cleanly across up to 32 attached workspace folders (`--add-dir` / `/workspace`).
targets: both
---

# Multi-Workspace Coordination

1. Check attached workspace roots (`/workspace` or `AGENTS.md` sections) before assuming a file lives under the primary `cwd`.
2. Use explicit paths when reading, grepping, or editing files inside secondary attached folders.
3. Keep cross-repo edits synchronized: verify shared interfaces/schemas in all affected folders and run tests in each modified project.
4. Never write outside attached workspace roots unless the user explicitly permits it.
