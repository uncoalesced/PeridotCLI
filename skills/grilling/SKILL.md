---
name: grilling
description: Relentless structured interview to resolve design unknowns before building.
targets: both
---

# Grilling

Stress-test a plan, design, or decision before writing code:

1. Read relevant repo files and existing `AGENTS.md` / ADRs first; never ask facts tools can discover.
2. Ask one tight decision branch at a time, stating a recommended default and the real trade-off.
3. Follow dependencies down the decision tree until every ambiguous edge case, error mode, and scope boundary is closed.
4. Summarize agreed decisions and remaining non-goals concisely, then ask for confirmation before building.
