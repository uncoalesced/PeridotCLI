---
name: doc-coauthoring
description: Draft and refine technical specs, ADRs, READMEs, and runbooks in three clear passes.
targets: both
---

# Technical Documentation Co-Authoring

1. **Context pass:** Identify the exact audience (maintainers, contributors, or end users), gather constraints from code (`Cargo.toml`, CLI help, error messages), and verify every path and flag exists in the repo.
2. **Structure pass:** Build a crisp outline covering goal, prerequisites, runnable examples, edge cases/failure modes, and recovery steps. Keep standalone docs free of conversational filler.
3. **Verification pass:**
   - Re-check every command, path, env var, and default setting against the source code.
   - Strip AI boilerplate words, promotional adjectives, and Unicode em dashes (`\u2014`).
   - Walk through each section from a first-time reader's viewpoint to catch missing prerequisites.
