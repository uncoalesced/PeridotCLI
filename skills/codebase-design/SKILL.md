---
name: codebase-design
description: Design deep modules with narrow interfaces, clear seams, and high testability.
targets: both
---

# Deep Module Design

1. Prefer deep modules: small public surface hiding substantial implementation complexity.
2. Avoid shallow wrapper functions, pass-through layers, or speculative abstractions with one caller.
3. Place seams at real boundaries (filesystem, network, subprocess, clock) so logic stays easy to test without brittle mocks.
4. Keep error types explicit and push validation to trust boundaries.
