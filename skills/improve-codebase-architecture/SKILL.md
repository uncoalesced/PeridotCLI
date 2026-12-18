---
name: improve-codebase-architecture
description: Audit repo modules for deepening opportunities and concrete simplification.
targets: both
disable-model-invocation: true
---

# Improve Codebase Architecture

1. Survey entrypoints, crate/package boundaries, and duplicated helpers using `find`, `grep`, and `recall`.
2. Identify high-friction shallow layers, cyclic dependencies, or near-duplicate files that always change together.
3. Rank the top 3-5 deepening candidates with concrete before/after interface sketches, test impact, and blast radius.
4. Do not refactor until the user selects which candidate to pursue.
