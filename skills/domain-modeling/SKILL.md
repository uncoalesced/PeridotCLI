---
name: domain-modeling
description: Build and sharpen canonical domain terms, invariants, and ADRs.
targets: both
---

# Domain Modeling

1. Anchor naming in the repository's existing `GLOSSARY.md` / `AGENTS.md` / types.
2. Give each concept one name across code, tests, CLI flags, and docs; flag conflicting aliases.
3. Encode valid states and invariants directly in types/enums so invalid states cannot compile.
4. Record trade-offs behind hard-to-reverse boundaries as concise ADRs.
