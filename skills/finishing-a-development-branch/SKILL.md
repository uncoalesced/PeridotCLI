---
name: finishing-a-development-branch
description: Close out a branch cleanly: verify gates, review diff, prepare PR, leave merge to user.
targets: both
---

# Finishing a Development Branch

1. Run the repository's full test, build, and hygiene gates; report exact results.
2. Inspect `git status` and `git diff --stat` to confirm zero stray files, secrets, or unrequested edits.
3. Offer the clean choice: open a PR (default, never auto-merge), keep the branch as-is, or discard only with explicit confirmation.
4. Never push tags, force-push, or merge PRs without explicit user approval.
