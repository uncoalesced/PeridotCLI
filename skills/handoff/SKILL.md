---
name: handoff
description: Write a portable session handoff brief capturing exact state, gates, and next steps.
targets: both
disable-model-invocation: true
---

# Session Handoff

Create a new dated Markdown handoff (never overwrite older handoffs; never drop private notes in public repos):
1. Record repo, branch, commit SHA, open PRs, and any uncommitted files.
2. List completed work with exact verification commands and outputs observed.
3. Explicitly list `not tested` items, open blockers, and parking-lot findings outside scope.
4. End with ordered, concrete next steps a fresh session can execute immediately (pair cleanly with `/fork` or `/new`).
