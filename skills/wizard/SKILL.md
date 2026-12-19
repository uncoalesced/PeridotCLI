---
name: wizard
description: Generate a safe interactive shell script walking a human through manual-only steps.
targets: both
---

# Human-Only Setup Wizard

Use only for steps an agent cannot perform itself (OAuth logins, cloud dashboard clicks, entering secrets):
1. Emit a self-contained script printing step N of M, exact URLs/commands, and clear confirmation checks.
2. Read secrets with echo disabled; never echo, log, or commit secret values.
3. Validate each step's side effect before advancing and support safe re-runs.
